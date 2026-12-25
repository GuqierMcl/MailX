//! Local-first contacts, address books, contact groups, and vCard 3.0/4.0 codecs
//! (see `docs/architecture/contacts.md`).

pub mod csv;
pub mod org;
pub mod pinyin_match;
pub mod signature_extract;
pub mod vcard;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::mail::{AttachmentSummary, EmailSummary, MailAddress};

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

/// Ranking order for [`CollectedContact`] queries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum CollectedContactSort {
    /// Ranks sent correspondents first by weighted interaction frequency (`sent * 3 + received`).
    #[default]
    Frequency,
    /// Ranks sent correspondents first by `last_sent_at DESC`, filling remaining slots with
    /// received-only correspondents by `last_received_at DESC`.
    Recent,
}

/// A correspondent aggregated from cached mail and outbox, excluding own,
/// noreply, blocked, and suppressed addresses (and saved contacts unless
/// explicitly included).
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
    /// RFC 3339 timestamp of the newest message sent to this address, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub last_sent_at: Option<String>,
    /// RFC 3339 timestamp of the newest message received from this address, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub last_received_at: Option<String>,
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

/// Request payload to merge one or more source contacts into a target contact.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MergeContactsInput {
    pub target_id: String,
    pub source_ids: Vec<String>,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub primary_address: Option<String>,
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
}

/// Summary returned by `contacts_import_csv`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CsvImportResult {
    #[ts(type = "number")]
    pub imported: u32,
    #[ts(type = "number")]
    pub updated: u32,
    #[ts(type = "number")]
    pub skipped: u32,
}

/// Output returned by `contacts_export_csv`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CsvExportResult {
    pub csv_text: String,
    #[ts(type = "number")]
    pub count: u32,
}

/// Aggregated interaction metrics for one email address across visible local mail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContactInteractionStats {
    pub address: String,
    #[ts(type = "number")]
    pub sent_count: u32,
    #[ts(type = "number")]
    pub received_count: u32,
    pub last_interaction_at: String,
}

/// One cached non-inline attachment exchanged with a correspondent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CorrespondentAttachment {
    pub email_id: String,
    pub account_id: String,
    pub attachment: AttachmentSummary,
    pub subject: String,
    pub from: MailAddress,
    pub received_at: String,
    pub is_outbound: bool,
}

/// Cached non-inline attachments plus count of uncached attachment-bearing emails.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CorrespondentAttachmentsPage {
    pub items: Vec<CorrespondentAttachment>,
    #[ts(type = "number")]
    pub uncached_message_count: u32,
}

/// Another saved or frequently contacted person in the same company or corporate domain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OrganizationPeer {
    pub contact_id: Option<String>,
    pub display_name: String,
    pub address: String,
    pub company: String,
    pub title: String,
    pub is_saved: bool,
}

/// Role of a participant on the anchor email.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ContextParticipantRole {
    From,
    To,
    Cc,
}

/// One deduplicated participant on an email, enriched with saved contact metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContextParticipant {
    pub key: String,
    pub contact_id: Option<String>,
    pub display_name: String,
    pub primary_address: String,
    pub addresses: Vec<String>,
    pub role: ContextParticipantRole,
    pub is_self: bool,
    pub is_starred: bool,
    pub is_priority: bool,
    pub company: String,
    pub title: String,
    pub notes: String,
}

/// Anchor-email context snapshot for the reader's Context Inspector (#379).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailContextSnapshot {
    pub anchor_email_id: String,
    pub focus_address: Option<String>,
    pub focus_name: Option<String>,
    pub participants: Vec<ContextParticipant>,
    pub co_recipient_emails: Vec<EmailSummary>,
    pub from_correspondent: Vec<EmailSummary>,
    pub to_correspondent: Vec<EmailSummary>,
    pub shared_attachments: Vec<CorrespondentAttachment>,
    pub same_org_peers: Vec<OrganizationPeer>,
}

/// Structured profile fields extracted from a correspondent's recent email signature.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedContactProfile {
    pub display_name: Option<String>,
    pub company: Option<String>,
    pub title: Option<String>,
    pub phone: Option<String>,
    pub source_email_id: Option<String>,
    pub source_received_at: Option<String>,
}

/// Outcome of a manual AI contact signature extraction request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AiContactSignatureResult {
    pub needs_consent: bool,
    pub profile: Option<ExtractedContactProfile>,
}
