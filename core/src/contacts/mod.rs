//! Local-first contacts, address books, contact groups, and vCard 3.0/4.0 codecs
//! (see `docs/architecture/contacts.md`).

pub mod vcard;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Built-in default local address book seeded by migration 0073.
pub const LOCAL_DEFAULT_BOOK_ID: &str = "local-default";

/// Limits enforced on contact inputs and vCard imports.
pub const MAX_CONTACT_DISPLAY_NAME_CHARS: usize = 120;
pub const MAX_CONTACT_FIELD_CHARS: usize = 160;
pub const MAX_CONTACT_NOTES_CHARS: usize = 4_000;
pub const MAX_CONTACT_EMAILS: usize = 16;
pub const MAX_CONTACT_EMAIL_LABEL_CHARS: usize = 40;
pub const MAX_CONTACT_GROUP_NAME_CHARS: usize = 80;
pub const MAX_VCARD_IMPORT_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_VCARD_IMPORT_CARDS: usize = 5_000;
pub const MAX_VCARD_EXTRA_BYTES: usize = 16 * 1024;
pub const MAX_CORRESPONDENT_ADDRESSES: usize = 32;

/// Origin of a contact record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ContactSource {
    #[default]
    Manual,
    AutoSent,
    Import,
    Remote,
}

impl ContactSource {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::AutoSent => "auto_sent",
            Self::Import => "import",
            Self::Remote => "remote",
        }
    }

    pub fn from_db_str(raw: &str) -> Option<Self> {
        match raw {
            "manual" => Some(Self::Manual),
            "auto_sent" => Some(Self::AutoSent),
            "import" => Some(Self::Import),
            "remote" => Some(Self::Remote),
            _ => None,
        }
    }
}

/// One email binding attached to a contact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContactEmail {
    /// Normalized ASCII-lowercased exact email address.
    pub address: String,
    /// Optional short label (`work`, `personal`, `other`, or custom).
    #[serde(default)]
    pub label: String,
    pub is_primary: bool,
}

/// Input item for creating or updating one email binding on a contact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContactEmailInput {
    pub address: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub is_primary: bool,
}

/// A saved contact in MailX.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Contact {
    pub id: String,
    pub book_id: String,
    pub display_name: String,
    pub emails: Vec<ContactEmail>,
    pub company: String,
    pub title: String,
    pub phone: String,
    pub notes: String,
    pub is_starred: bool,
    pub source: ContactSource,
    pub group_ids: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Request payload to create (`id = None`) or update (`id = Some(...)`) a contact.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UpsertContactInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub id: Option<String>,
    pub display_name: String,
    pub emails: Vec<ContactEmailInput>,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub is_starred: bool,
    #[serde(default)]
    pub group_ids: Vec<String>,
}

/// A user-defined contact group (also usable as a mailing list in Compose).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContactGroup {
    pub id: String,
    pub book_id: String,
    pub name: String,
    #[ts(type = "number")]
    pub sort_order: i32,
    #[ts(type = "number")]
    pub member_count: u32,
    pub member_contact_ids: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Request payload to create (`id = None`) or update (`id = Some(...)`) a contact group.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UpsertContactGroupInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub id: Option<String>,
    pub name: String,
    /// When `Some`, replaces the group's membership with these contact IDs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub member_contact_ids: Option<Vec<String>>,
}

/// An automatically discovered correspondent aggregated from cached mail and outbox,
/// not yet saved as a formal contact and not suppressed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollectedContact {
    /// ASCII-lowercased email address.
    pub address: String,
    /// Newest non-empty display name seen in correspondence, if any.
    pub name: Option<String>,
    #[ts(type = "number")]
    pub sent_count: u32,
    #[ts(type = "number")]
    pub received_count: u32,
    /// RFC 3339 timestamp of the newest exchange with this address.
    pub last_interaction_at: String,
}

/// Summary returned by `contacts_import_vcard`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VcardImportResult {
    #[ts(type = "number")]
    pub imported: u32,
    #[ts(type = "number")]
    pub updated: u32,
    #[ts(type = "number")]
    pub skipped: u32,
}

/// Output returned by `contacts_export_vcard`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VcardExportResult {
    pub vcard_text: String,
    #[ts(type = "number")]
    pub count: u32,
}
