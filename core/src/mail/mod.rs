//! Mail read contract shared by local storage and host adapters. Folder and
//! per-folder header queries and cached body metadata are available. HTML and
//! inline resources remain behind the host-isolated body protocol.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub mod action_detect;
pub mod action_items;
pub mod attachment_risk;
pub mod body_source;
pub mod calendar;
pub mod category;
pub(crate) mod compatibility;
pub(crate) mod encoded_word;
pub mod filename;
pub mod header_insights;
pub(crate) mod mbox;
mod move_recovery;
pub use move_recovery::*;
pub mod preview;
pub mod print;
pub mod subscriptions;
pub use subscriptions::*;
pub mod render;
pub mod tags;
pub mod unsubscribe;
pub mod verification_code;

pub use body_source::{
    BODY_TOKEN_LIFETIME, BodySource, DARK_BODY_CSS, body_dark_css, prune_body_tokens,
    render_body_css,
};
pub use category::{
    ArchiveInboxCategoryRequest, CategoryAutoRule, CategoryGroup, CategoryIcon,
    CategoryUnreadCounts, CategoryUnreadItem, CreateMailCategoryRequest, ListMailCategoriesRequest,
    MAX_CATEGORY_AUTO_RULE_ACCOUNTS, MAX_CATEGORY_AUTO_RULE_ITEM_CHARS,
    MAX_CATEGORY_AUTO_RULE_ITEMS, MAX_CATEGORY_BATCH, MAX_CATEGORY_ID_CHARS,
    MAX_CATEGORY_NAME_CHARS, MAX_MAIL_CATEGORIES, MailCategory, MailCategoryDef,
    NEWSLETTERS_CATEGORY_ID, NOTIFICATIONS_CATEGORY_ID, PERSONAL_CATEGORY_ID,
    PreviousEmailCategoryOverride, ReorderMailCategoriesRequest, RestoreEmailsCategoryRequest,
    SetEmailsCategoryOutcome, SetEmailsCategoryRequest, UpdateMailCategoryRequest,
};
pub use header_insights::{
    AuthCheckResult, AuthMechanismStatus, DeliveryHop, EmailHeaderInsights, EmailOriginInsight,
    MAX_RAW_HEADER_BYTES, MailAuthSummary, OriginSourceKind, SenderDateInfo,
};
pub use tags::{
    CreateMailTagRequest, MAX_TAG_BATCH, MAX_TAG_NAME_CHARS, MailTag, ReorderMailTagsRequest,
    SetEmailTagsOutcome, SetEmailTagsRequest, TAG_PRESET_COLORS, UpdateMailTagRequest,
};
pub use unsubscribe::EmailUnsubscribe;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum FolderRole {
    Inbox,
    Sent,
    Drafts,
    Archive,
    Junk,
    Trash,
    Other,
}

impl FolderRole {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Sent => "sent",
            Self::Drafts => "drafts",
            Self::Archive => "archive",
            Self::Junk => "junk",
            Self::Trash => "trash",
            Self::Other => "other",
        }
    }

    pub const fn from_db_str(value: &str) -> Option<Self> {
        match value.as_bytes() {
            b"inbox" => Some(Self::Inbox),
            b"sent" => Some(Self::Sent),
            b"drafts" => Some(Self::Drafts),
            b"archive" => Some(Self::Archive),
            b"junk" => Some(Self::Junk),
            b"trash" => Some(Self::Trash),
            b"other" => Some(Self::Other),
            _ => None,
        }
    }
}

/// Scope for marking cached unread messages read in a single atomic operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum MarkReadScope {
    #[serde(rename_all = "camelCase")]
    Folder { folder_id: String },
    #[serde(rename_all = "camelCase")]
    Account { account_id: String },
    #[serde(rename_all = "camelCase")]
    Archived { account_id: Option<String> },
    #[serde(rename_all = "camelCase")]
    SetAside { account_id: Option<String> },
    #[serde(rename_all = "camelCase")]
    UnifiedRole { role: FolderRole },
    #[serde(rename_all = "camelCase")]
    InboxCategory {
        category: MailCategory,
        account_id: Option<String>,
        #[serde(default)]
        #[ts(as = "Option<bool>", optional)]
        focused_only: bool,
    },
    #[serde(rename_all = "camelCase")]
    Tag { tag_id: String },
}

/// Result of a scope-level mark-all-as-read operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MarkScopeReadOutcome {
    #[ts(type = "number")]
    pub changed_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MigrateLocalArchivesOutcome {
    #[ts(type = "number")]
    pub moved_count: u32,
    #[ts(type = "number")]
    pub remaining_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub account_id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub role: FolderRole,
    /// `remote` for server folders; `local` for the local container.
    pub origin: FolderOrigin,
    /// `false` for IMAP `\Noselect` containers that only group child folders.
    pub selectable: bool,
    /// Whether a successful STATUS has supplied these counts. Unknown is not zero.
    pub counts_known: bool,
    /// Server unread count; for an inbox minus the locally archived unread mail.
    #[ts(type = "number")]
    pub unread_count: u32,
    #[ts(type = "number")]
    pub total_count: u32,
    /// Locally archived messages of this inbox (0 for other folders).
    #[ts(type = "number")]
    pub archived_count: u32,
    /// Locally archived unread messages of this inbox (0 for other folders).
    #[ts(type = "number")]
    pub archived_unread_count: u32,
    /// Actively snoozed messages of this inbox (`None` when 0 or non-inbox).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub snoozed_count: Option<u32>,
    /// Actively snoozed unread messages of this inbox (`None` when 0 or non-inbox).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub snoozed_unread_count: Option<u32>,
    /// Locally set-aside messages of this inbox (`None` when 0 or non-inbox).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub set_aside_count: Option<u32>,
    /// Locally set-aside unread messages of this inbox (`None` when 0 or non-inbox).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub set_aside_unread_count: Option<u32>,
    /// `true` when child folders cannot be created under this folder (such as
    /// IMAP `\NoInferiors`, flat servers without a hierarchy delimiter, Trash,
    /// or provider-managed root containers).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub no_inferiors: bool,
    /// `true` when a `FolderRole::Other` folder is provider-managed and must
    /// not be renamed or deleted (for example Gmail's `[Gmail]` container).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub system_protected: bool,
    /// `true` when the server marks this folder as a virtual summary view
    /// (`\All`, `\Flagged`, `\Important`), so its unread count must not be
    /// added to parent or account totals or shown as a folder unread badge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub virtual_summary: bool,
    /// `true` when this remote folder is tagged `\All` / `\AllMail`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub all_mail: bool,
    /// `true` when this remote folder is the account's resolved server-archive
    /// destination (the active selectable `role == 'archive'` folder, or `\All`
    /// on providers such as Gmail).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub server_archive_target: bool,
    /// `true` when the folder is a virtual mirror (`\Flagged`, `\Important`)
    /// skipped during automatic background polling and synced on demand when
    /// opened directly.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub on_demand_sync: bool,
    /// `true` when this folder's effective `role` comes from a user-configured
    /// special-folder override rather than server auto-detection.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub role_overridden: bool,
    /// Zero-based position in the sidebar's Pinned section (`None` when not pinned).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub pinned_position: Option<u32>,
    /// Optional custom display label in the sidebar's Pinned section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pinned_alias: Option<String>,
    /// `true` when hidden from the sidebar's default folder tree.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub hidden: bool,
    /// `true` when automatic background sync is paused by the user (still syncs on demand when opened).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub sync_paused: bool,
    /// `true` when the user asked MailX to keep the folder's bodies available offline.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub keep_offline: bool,
    /// Optional zero-based local display order among siblings under the same parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub sort_order: Option<u32>,
}

/// Partial update to a folder's local sidebar preferences.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FolderPreferencePatch {
    pub folder_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pinned: Option<bool>,
    /// `Some("")` (or whitespace) clears the alias; non-empty sets a trimmed 1..=120 char alias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pinned_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub hidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sync_paused: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub keep_offline: Option<bool>,
}

/// Lifecycle phase of a folder's offline body queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum FolderOfflinePhase {
    /// Nothing is pending for this folder.
    Idle,
    /// Messages are being downloaded into the local body cache.
    Downloading,
    /// The queue is waiting for a condition to clear or a backoff delay to pass.
    Paused,
    /// Every known message is offline-ready or permanently skipped.
    Complete,
}

/// Why a folder's offline queue is paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OfflinePauseReason {
    /// Automatic background sync is paused for this folder (`sync_paused = 1`).
    SyncPaused,
    /// The account is offline or a network transfer failed; retried with backoff.
    Network,
    /// Sign-in expired or a credential is missing; resumes after re-authentication.
    Authentication,
    /// Provider security policy paused this account's mail access.
    ProviderPolicy,
    /// A protocol error; retried with backoff.
    Protocol,
    /// Local storage is temporarily unavailable; retried with backoff.
    Storage,
}

/// Count of messages permanently skipped offline for one controlled reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OfflineFailureCount {
    pub code: BodyFailureCode,
    #[ts(type = "number")]
    pub count: u32,
}

/// Per-folder offline download state, used by folder list snapshots and live events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderOfflineStatus {
    pub folder_id: String,
    pub account_id: String,
    pub keep_offline: bool,
    /// True when this folder is only participating because of the global
    /// `offlineWindow` setting (not an explicit per-folder `keep_offline` or
    /// one-shot download). Hidden from the sidebar folder tree.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub window_only: bool,
    pub phase: FolderOfflinePhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pause_reason: Option<OfflinePauseReason>,
    /// Messages whose complete RFC 5322 payload is stored locally.
    #[ts(type = "number")]
    pub done: u32,
    /// Known linked messages in the folder considered for offline download.
    #[ts(type = "number")]
    pub total: u32,
    /// Messages permanently skipped (oversized, corrupt, or stale).
    #[ts(type = "number")]
    pub failed: u32,
    /// Bytes of complete bodies kept for offline use in this folder.
    #[ts(type = "number")]
    pub bytes: u64,
    /// Known bytes of distinct pending full-message requests in this snapshot.
    #[ts(type = "number")]
    pub estimated_bytes: u64,
    #[serde(default)]
    #[ts(as = "Option<u32>", optional)]
    pub fetch_positions: u32,
    #[serde(default)]
    #[ts(as = "Option<u32>", optional)]
    pub network_requests: u32,
    #[serde(default)]
    #[ts(as = "Option<u32>", optional)]
    pub unknown_size_requests: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<OfflineFailureCount>>", optional)]
    pub failure_reasons: Vec<OfflineFailureCount>,
}

/// Throttled offline download progress for one account's folders.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OfflineDownload {
    pub account_id: String,
    pub folders: Vec<FolderOfflineStatus>,
    /// Message IDs newly cached/pinned since the previous event for this account.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub cached_email_ids: Vec<String>,
}

/// Offline storage used by one folder, listed in settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderOfflineStorage {
    pub folder_id: String,
    pub account_id: String,
    pub folder_name: String,
    pub account_name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub keep_offline: bool,
    #[ts(type = "number")]
    pub bytes: u64,
    #[ts(type = "number")]
    pub messages: u32,
}

/// Total offline cache usage across all folders.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OfflineStorageSummary {
    #[ts(type = "number")]
    pub total_bytes: u64,
    #[ts(type = "number")]
    pub total_messages: u32,
    pub folders: Vec<FolderOfflineStorage>,
}

/// Pre-download estimate for one folder, shown before starting a large download.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderOfflineEstimate {
    pub folder_id: String,
    pub account_id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub keep_offline: bool,
    #[ts(type = "number")]
    pub total: u32,
    #[ts(type = "number")]
    pub ready: u32,
    #[ts(type = "number")]
    pub pending: u32,
    #[ts(type = "number")]
    pub failed: u32,
    #[ts(type = "number")]
    pub estimated_bytes: u64,
    #[serde(default)]
    #[ts(as = "Option<u32>", optional)]
    pub fetch_positions: u32,
    #[serde(default)]
    #[ts(as = "Option<u32>", optional)]
    pub network_requests: u32,
    #[serde(default)]
    #[ts(as = "Option<u32>", optional)]
    pub unknown_size_requests: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<OfflineFailureCount>>", optional)]
    pub failure_reasons: Vec<OfflineFailureCount>,
    /// Free space on the volume that holds the local data directory, when known.
    #[ts(type = "number | null")]
    pub disk_free_bytes: Option<u64>,
    /// `false` when the folder still has unsynced remote history to backfill.
    pub history_complete: bool,
}

/// Kind of long-running folder transfer operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum FolderTransferKind {
    Export,
    Backup,
}

/// Lifecycle phase of a folder `.mbox` export or backup-to-local job.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum FolderTransferPhase {
    Preparing,
    Downloading,
    Writing,
    Complete,
    Cancelled,
    Failed,
}

/// Progress snapshot emitted for an active folder export or local backup job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderTransferProgress {
    pub job_id: String,
    pub folder_id: String,
    pub kind: FolderTransferKind,
    pub phase: FolderTransferPhase,
    #[ts(type = "number")]
    pub done: u32,
    #[ts(type = "number")]
    pub total: u32,
    #[ts(type = "number")]
    pub skipped: u32,
    #[ts(type = "number")]
    pub bytes: u64,
}

/// Terminal state of `folders_export_mbox`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum FolderExportStatus {
    /// Desktop host wrote the `.mbox` file to the user-selected destination.
    Saved,
    /// Shared/web host ensured fetchable bodies are ready locally so the host
    /// can stream the `.mbox` archive from its download endpoint.
    Ready,
    /// The user cancelled the save dialog or the running export.
    Cancelled,
}

/// Result of exporting a local or remote folder as mboxrd.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderExportOutcome {
    pub status: FolderExportStatus,
    pub filename: String,
    #[ts(type = "number")]
    pub total_count: u32,
    #[ts(type = "number")]
    pub exported_count: u32,
    #[ts(type = "number")]
    pub skipped_count: u32,
    #[ts(type = "number")]
    pub bytes_written: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<OfflineFailureCount>>", optional)]
    pub failure_reasons: Vec<OfflineFailureCount>,
}

/// Terminal state of `folders_backup_to_local`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum FolderBackupStatus {
    Complete,
    Cancelled,
}

/// Result of backing up a remote folder into a newly created local folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderBackupOutcome {
    pub status: FolderBackupStatus,
    /// Target local folder created for this backup (`None` if cancelled before any batch committed).
    pub target_folder: Option<Folder>,
    #[ts(type = "number")]
    pub total_count: u32,
    #[ts(type = "number")]
    pub backed_up_count: u32,
    #[ts(type = "number")]
    pub skipped_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<OfflineFailureCount>>", optional)]
    pub failure_reasons: Vec<OfflineFailureCount>,
}

/// One overridable special folder role (`archive`, `sent`, `drafts`, `junk`,
/// `trash`) on an account, showing both its manual override and auto-detected
/// server folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderRoleEntry {
    pub role: FolderRole,
    pub override_folder_id: Option<String>,
    pub detected_folder_id: Option<String>,
    pub effective_folder_id: Option<String>,
}

/// All overridable special folder roles for one account's active mailbox source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountFolderRoles {
    pub account_id: String,
    pub roles: Vec<FolderRoleEntry>,
}

/// How messages inside a deleted folder should be handled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum DeleteFolderStrategy {
    /// Move all messages in the folder subtree into Trash before deleting the
    /// folder (or remove only the label on providers that preserve messages).
    MoveToTrash,
    /// Permanently delete the folder subtree and all messages inside it.
    Permanent,
}

/// Outcome of deleting a local or remote folder and its descendants.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderDeletion {
    pub folder_id: String,
    /// All deleted folder ids in the subtree, including `folder_id`.
    pub deleted_folder_ids: Vec<String>,
    /// Messages moved into Trash before removing the folder (0 for permanent
    /// deletion or providers whose folder delete preserves messages).
    #[ts(type = "number")]
    pub moved_messages: u32,
    pub trash_folder_id: Option<String>,
}

/// Outcome of emptying a Trash or Junk folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderEmptyOutcome {
    pub folder_id: String,
    #[ts(type = "number")]
    pub deleted_count: u32,
}

/// What saving copies of messages into a local folder produced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LocalFolderSave {
    /// The new messages in the local folder, in input order.
    pub copied_ids: Vec<String>,
    /// The scheduled deletion of the originals, when the user asked for it.
    pub deletion: Option<EmailDeletion>,
    /// The copies committed but the requested deletion could not be scheduled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub deletion_failed: bool,
}

/// What an `.eml` / mbox import did. The batch can be undone as a whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LocalImportReport {
    pub batch_id: String,
    pub folder_id: String,
    #[ts(type = "number")]
    pub imported: u32,
    #[ts(type = "number")]
    pub duplicates: u32,
    #[ts(type = "number")]
    pub failed: u32,
}

/// What deleting a local folder left behind: its mail is recoverable from the
/// container's Trash until the user empties it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LocalFolderDeletion {
    pub folder_id: String,
    /// Present messages moved into Trash (their ids and bodies are unchanged).
    #[ts(type = "number")]
    pub moved_messages: u32,
    pub trash_folder_id: String,
}

/// A deletion MailX has accepted but not yet carried out on the server. The
/// messages are hidden already; until `undo_until` passes the user can take
/// it back with the batch id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailDeletion {
    pub batch_id: String,
    /// RFC 3339, UTC.
    pub undo_until: String,
    /// `true` when the messages are expunged for good instead of going to
    /// Trash (they were in Trash, or the account has none).
    pub permanent: bool,
    /// Ids skipped by a `partial` request, in input order; always empty
    /// otherwise.
    pub skipped_ids: Vec<String>,
}

/// A move to another folder of the same account: the emails show in the
/// target folder at once. A server move waits for `undo_until` and can be
/// taken back with the batch id; a move into a local folder is already done
/// and has nothing to take back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailMove {
    pub batch_id: String,
    /// RFC 3339, UTC. For a local move this is the moment it was carried out.
    pub undo_until: String,
    /// Whether `undo_move` can still take the move back. False for a move
    /// into a local folder, which happened at once.
    pub undoable: bool,
    /// How many restored messages the server no longer holds a copy of. They
    /// are back in the inbox on this device only.
    #[ts(type = "number")]
    pub server_copies_gone: u32,
    /// Ids skipped by a `partial` request, in input order; always empty
    /// otherwise.
    pub skipped_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailAddress {
    pub name: Option<String>,
    pub address: String,
}

/// Whether the message body is available locally.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum BodyState {
    Missing,
    Fetching,
    Ready,
    Failed,
}

/// Whether the list excerpt has been fetched. A full body download always wins:
/// `ready` can come from a partial fetch, `failed` means there was nothing to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PreviewState {
    Missing,
    Ready,
    Failed,
}

/// Controlled reasons only; server text and local paths are never persisted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum BodyFailureCode {
    TooLarge,
    Corrupt,
    Parse,
    Stale,
    Network,
    Authentication,
    ProviderPolicy,
    Protocol,
    Storage,
}

/// Retryability classification of a [`BodyFailureCode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BodyFailureKind {
    /// Permanent failure (such as exceeding `MAX_MESSAGE_BYTES`); never auto-retry.
    Permanent,
    /// Folder generation changed and the stored message row is stale; never retry on this row.
    Stale,
    /// Transient failure; eligible for on-demand retry once conditions recover.
    Transient,
}

impl BodyFailureCode {
    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "tooLarge" => Some(Self::TooLarge),
            "corrupt" => Some(Self::Corrupt),
            "parse" => Some(Self::Parse),
            "stale" => Some(Self::Stale),
            "network" => Some(Self::Network),
            "authentication" => Some(Self::Authentication),
            "providerPolicy" => Some(Self::ProviderPolicy),
            "protocol" => Some(Self::Protocol),
            "storage" => Some(Self::Storage),
            _ => None,
        }
    }

    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::TooLarge => "tooLarge",
            Self::Corrupt => "corrupt",
            Self::Parse => "parse",
            Self::Stale => "stale",
            Self::Network => "network",
            Self::Authentication => "authentication",
            Self::ProviderPolicy => "providerPolicy",
            Self::Protocol => "protocol",
            Self::Storage => "storage",
        }
    }

    pub const fn kind(self) -> BodyFailureKind {
        match self {
            Self::TooLarge | Self::Corrupt | Self::Parse => BodyFailureKind::Permanent,
            Self::Stale => BodyFailureKind::Stale,
            Self::Network
            | Self::Authentication
            | Self::ProviderPolicy
            | Self::Protocol
            | Self::Storage => BodyFailureKind::Transient,
        }
    }

    pub const fn is_retryable(self) -> bool {
        matches!(self.kind(), BodyFailureKind::Transient)
    }
}

/// Derived read-only offline availability of a message.
///
/// Never persisted as a database column: computed from `(body_state, body_failure, sync_link_state)`.
/// Display truncation (`EmailBody.truncated`) never degrades `OfflineReady` because
/// `BlobStore` always stores the complete raw RFC 5322 MIME payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OfflineState {
    OfflineReady,
    HeadersOnly,
    BodyUnavailable,
}

/// Origin of a folder (`folders.origin`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum FolderOrigin {
    Remote,
    Local,
}

impl FolderOrigin {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Remote => "remote",
            Self::Local => "local",
        }
    }

    pub(crate) fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "remote" => Some(Self::Remote),
            "local" => Some(Self::Local),
            _ => None,
        }
    }
}

/// Relationship between a local `messages` row and a remote server copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SyncLinkState {
    Linked,
    Detached,
    LocalOnly,
}

impl SyncLinkState {
    pub(crate) fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "linked" => Some(Self::Linked),
            "detached" => Some(Self::Detached),
            "local_only" => Some(Self::LocalOnly),
            _ => None,
        }
    }
}

/// Local retention ownership of a message body (`authoritative > pinned > cache`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum BodyRetention {
    Cache,
    Pinned,
    Authoritative,
}

impl BodyRetention {
    pub(crate) fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "cache" => Some(Self::Cache),
            "pinned" => Some(Self::Pinned),
            "authoritative" => Some(Self::Authoritative),
            _ => None,
        }
    }
}

impl OfflineState {
    /// Computes `(offline_state, local_only_unready_anomaly)` according to §4.3.
    /// A partial body cache (`is_partial = true`) has readable body text/HTML
    /// but defers large attachments, so it is not `OfflineReady` until the
    /// complete RFC 5322 MIME payload is stored locally.
    pub(crate) const fn derive(
        body_state: BodyState,
        is_partial: bool,
        body_failure: Option<BodyFailureCode>,
        sync_link_state: SyncLinkState,
    ) -> (Self, bool) {
        if matches!(body_state, BodyState::Ready) {
            if !is_partial {
                return (Self::OfflineReady, false);
            }
            return match sync_link_state {
                SyncLinkState::Linked => (Self::HeadersOnly, false),
                SyncLinkState::Detached => (Self::BodyUnavailable, false),
                SyncLinkState::LocalOnly => (Self::BodyUnavailable, true),
            };
        }
        if matches!(sync_link_state, SyncLinkState::LocalOnly) {
            return (Self::BodyUnavailable, true);
        }
        if let Some(failure) = body_failure
            && !failure.is_retryable()
            && !matches!(failure, BodyFailureCode::Parse)
        {
            return (Self::BodyUnavailable, false);
        }
        match sync_link_state {
            SyncLinkState::Detached | SyncLinkState::LocalOnly => (Self::BodyUnavailable, false),
            SyncLinkState::Linked => (Self::HeadersOnly, false),
        }
    }
}

/// Opaque folder UID generation.
///
/// IMAP servers assign a per-folder `UIDVALIDITY` (including `0` on some
/// servers). Non-UID backends (EWS, POP3) and local folders use the fixed
/// [`PROXY_GENERATION`] (`1`) paired with monotonically allocated local UIDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Generation(u32);

/// Fixed proxy generation for non-UID protocols (EWS, POP3) and local folders.
///
/// `0` is intentionally avoided because real IMAP servers can report `UIDVALIDITY 0`.
pub const PROXY_GENERATION: Generation = Generation(1);

impl Generation {
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    pub const fn get(self) -> u32 {
        self.0
    }

    pub const fn proxy() -> Self {
        PROXY_GENERATION
    }
}

impl From<u32> for Generation {
    fn from(raw: u32) -> Self {
        Self(raw)
    }
}

impl From<Generation> for u32 {
    fn from(generation: Generation) -> Self {
        generation.0
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailSummary {
    pub id: String,
    pub account_id: String,
    pub folder_id: String,
    pub subject: String,
    pub from: MailAddress,
    /// Leading recipients for Sent-style rows (at most three) and the total.
    pub to: EmailRecipients,
    /// Short plain-text excerpt for list rows, never HTML.
    pub preview: String,
    /// RFC 3339 timestamp.
    pub received_at: String,
    pub is_read: bool,
    pub is_starred: bool,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub is_replied: bool,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub is_forwarded: bool,
    pub has_attachment: bool,
    pub body_state: BodyState,
    pub preview_state: PreviewState,
    /// Derived offline availability (`offlineReady | headersOnly | bodyUnavailable`).
    pub offline_state: OfflineState,
    /// Local read or star changes not yet confirmed by the server. A queued
    /// folder move is not included, so the desktop still auto-marks a moved
    /// message read when it is opened.
    pub pending_changes: bool,
    /// A copy of an accepted send kept only on this device (`local-sent:` ids).
    pub local_only: bool,
    /// Archived on this device only (inbox messages; the server still has it in INBOX).
    pub archived: bool,
    /// Parked on this device only in Set Aside (inbox messages; timeless reference).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub set_aside: bool,
    /// When actively snoozed, the RFC 3339 timestamp when the reminder is due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snoozed_until: Option<String>,
    /// When a snoozed message has woken back into the inbox, the RFC 3339 wake timestamp
    /// used to place it at the top of Today without changing `received_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snooze_awakened_at: Option<String>,
    /// True while a woken snoozed message still awaits the user's attention (local-only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snooze_pending: Option<bool>,
    /// When actively watching a sent message for a reply (not yet overdue), the RFC 3339 deadline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub watch_reply_until: Option<String>,
    /// When a watched sent message passed its deadline without a reply, the RFC 3339 overdue timestamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub watch_reply_overdue_at: Option<String>,
    /// True while an overdue watched sent message awaits user follow-up or dismissal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub watch_reply_pending: Option<bool>,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub is_priority: bool,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub is_blocked: bool,
    #[serde(default)]
    #[ts(as = "Option<MailCategory>", optional)]
    pub category: MailCategory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub category_group: Option<CategoryGroup>,
    /// Local user tags attached to this message, ordered by tag `sort_order`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub tag_ids: Vec<String>,
    /// A server folder move of this message is queued and not yet confirmed.
    /// Internal only: never sent to the frontend; MCP folds it into its own
    /// `pendingChanges`.
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) pending_move: bool,
    /// Plain-text excerpt around a full-text hit in the body or attachment
    /// names; `None` when there is no text search or the hit is only in the
    /// subject or people.
    pub match_snippet: Option<Vec<SnippetSegment>>,
    /// Set when this row stands for every message of an aggregated sender in
    /// the list (see [`EmailListQuery::group_senders`]); the row itself is
    /// that sender's newest message in scope.
    pub sender_group: Option<SenderGroup>,
    /// Set when this row stands for a collapsed conversation in the list
    /// (see [`EmailListQuery::group_conversations`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_group: Option<ThreadGroup>,
}

/// One participant in a collapsed conversation list row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadParticipant {
    pub name: Option<String>,
    pub address: String,
    pub is_self: bool,
    pub has_unread: bool,
}

/// Metadata for a conversation collapsed into one list row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGroup {
    pub conversation_id: String,
    /// Total deduplicated messages in the conversation (matching `mail_conversation`).
    #[ts(type = "number")]
    pub total: u32,
    /// Unread messages of this conversation within the current list scope.
    #[ts(type = "number")]
    pub unread: u32,
    /// Ordered distinct participants (up to 4) for rendering the participant chain.
    pub participants: Vec<ThreadParticipant>,
    /// Total distinct participants in the conversation.
    #[ts(type = "number")]
    pub participant_count: u32,
    /// Newest external (non-own) participant, used for the row avatar in non-Sent views.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub counterpart: Option<MailAddress>,
    /// Visible messages of this conversation within the current list query's scope (newest first).
    pub members: Vec<SelectedEmail>,
    /// Deduplicated Sent-folder or local-sent siblings of this conversation that
    /// are outside the current list query's `members` (newest first).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<SelectedEmail>>", optional)]
    pub sent_members: Vec<SelectedEmail>,
}

/// A sender whose messages are collapsed into one list row. Counts cover the
/// messages that pass every filter of the query, across all accounts in scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SenderGroup {
    /// Exact subject for a multi-message subject row within this sender rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subject: Option<String>,
    /// Normalized (ASCII lowercase) sender address.
    pub address: String,
    /// Trimmed sender display name when scoped to `(address + senderName)`;
    /// `None` for address-wide rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_name: Option<String>,
    /// Effective display title (`customName` -> rule `senderName` ->
    /// single-sender `from_name`, or `address` when multi-sender).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    /// User-defined custom display name for this group, if set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub custom_name: Option<String>,
    #[ts(type = "number")]
    pub total: u32,
    #[ts(type = "number")]
    pub unread: u32,
}

/// An aggregated sender, as listed in the contact settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContactAggregation {
    /// Split this rule by non-empty exact subject. Off for existing rules.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub group_by_subject: bool,
    /// True when this rule exempts the sender from automatic sender grouping.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub exempt: bool,
    /// Normalized (ASCII lowercase) sender address.
    pub address: String,
    /// Display name of the newest visible message matching this rule.
    pub name: Option<String>,
    /// Trimmed sender display name when scoped to `(address + senderName)`;
    /// `None` for address-wide rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_name: Option<String>,
    /// User-defined custom display name, if set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub custom_name: Option<String>,
    /// Effective display title (`customName` -> `senderName` -> single-sender
    /// `name`, or `address` when multi-sender).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    /// True when the underlying `address` has multiple distinct non-empty sender names.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub multi_sender_address: bool,
    /// Visible messages matching this rule in every account, outside junk and trash.
    #[ts(type = "number")]
    pub message_count: u32,
    pub latest_received_at: Option<String>,
    pub created_at: String,
}

/// Lightweight snapshot of a contact aggregation rule returned for single-step undo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SavedContactAggregation {
    /// Split this rule by non-empty exact subject. Off for existing rules.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub group_by_subject: bool,
    /// True when the saved rule was an automatic-grouping exemption.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub exempt: bool,
    /// Normalized (ASCII lowercase) sender address.
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub custom_name: Option<String>,
}

/// Inspection summary for a sender address before choosing aggregation or contact-view scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContactSenderPreview {
    /// Normalized (ASCII lowercase) sender address.
    pub address: String,
    /// Up to five recent distinct non-empty display names seen on this address.
    pub distinct_sender_names: Vec<String>,
    /// Total distinct non-empty display names seen on this address (capped at 50).
    #[ts(type = "number")]
    pub distinct_sender_count: u32,
    /// True when the address has multiple senders, existing sub-sender rules,
    /// or matches a shared notification relay address with an individual sender name.
    pub is_shared_address: bool,
    /// Count of existing sub-sender (`address + senderName`) aggregation rules on this address.
    #[ts(type = "number")]
    pub existing_sub_rule_count: u32,
    /// True if an address-wide aggregation rule currently exists on this address.
    pub has_address_rule: bool,
}

/// Global priority, local block, category override, and main-list flags for one exact sender address.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SenderRuleState {
    pub is_priority: bool,
    pub is_blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub category_override: Option<MailCategory>,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub show_in_main_list: bool,
}

/// A sender rule stored on this device, enriched with recent visible message counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SenderRule {
    /// Normalized (ASCII lowercase) exact sender address.
    pub address: String,
    /// Display name of the newest visible message from this address outside junk and trash.
    pub name: Option<String>,
    pub is_priority: bool,
    pub is_blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub category_override: Option<MailCategory>,
    #[serde(default)]
    #[ts(as = "Option<MailCategory>", optional)]
    pub detected_category: MailCategory,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub show_in_main_list: bool,
    /// Visible messages from this address in every account outside junk and trash.
    #[ts(type = "number")]
    pub message_count: u32,
    pub latest_received_at: Option<String>,
    pub updated_at: String,
}

/// Configured sender rules together with the user's own addresses that cannot be blocked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SenderRulesSnapshot {
    pub rules: Vec<SenderRule>,
    /// Normalized (ASCII lowercase) addresses belonging to the user's accounts or aliases.
    pub own_addresses: Vec<String>,
}

/// A recipient address (or contact group) offered while typing in the composer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContactSuggestion {
    /// Display name: saved contact display name, group name, or newest mail display name.
    pub name: Option<String>,
    /// UTF-16 `[start, end)` code-unit span in `name` matched by the query, when `name` matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name_match: Option<[u32; 2]>,
    /// ASCII-lowercased address (empty for contact-group suggestions).
    pub address: String,
    /// Saved contact ID when backed by a formal contact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub contact_id: Option<String>,
    /// Contact group ID when this suggestion expands a mailing group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub group_id: Option<String>,
    /// Primary email addresses of members when `group_id` is set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<MailAddress>>", optional)]
    pub group_members: Vec<MailAddress>,
    /// True when this entry comes from a saved contact (rather than mail history).
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub is_saved: bool,
}

/// One run of a search snippet; `hit` marks the matched text. Plain text only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SnippetSegment {
    pub text: String,
    pub hit: bool,
}

/// First recipients of a message and how many there are in total.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailRecipients {
    /// At most three addresses.
    pub addresses: Vec<MailAddress>,
    #[ts(type = "number")]
    pub total: u32,
}

/// Prefix of the ids of local Sent copies (sending.md section 9.2).
pub const LOCAL_SENT_PREFIX: &str = "local-sent:";

/// The most messages one "select all" returns, matching the batch action limit.
pub const MAX_SELECTION: u32 = 500;

/// The most ids one list query may keep past its read filter.
pub const MAX_KEEP_IDS: usize = 500;

/// Which locally archived inbox messages a list contains. This is the local
/// archive, not the server's `FolderRole::Archive` folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveScope {
    /// Hide archived messages (inbox views).
    Exclude,
    /// Only archived messages (the archived views).
    Only,
    /// Both; archived rows carry `archived: true`.
    Include,
}

/// Which locally snoozed inbox messages a list contains.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SnoozeScope {
    /// Hide actively snoozed messages (inbox views); awakened messages appear at top.
    Exclude,
    /// Only actively snoozed messages, ordered ascending by due time.
    Only,
    /// Both; snoozed rows carry `snoozedUntil`.
    Include,
}

/// Which locally set-aside inbox messages a list contains.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SetAsideScope {
    /// Hide set-aside messages (inbox views).
    Exclude,
    /// Only set-aside messages (the Set Aside view).
    Only,
    /// Both; set-aside rows carry `setAside: true`.
    Include,
}

/// Source kind of a persistent user reminder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ReminderKind {
    Snooze,
    WatchReply,
}

/// Filter tabs for the unified "Reminders & Follow-ups" view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ReminderViewFilter {
    All,
    Due,
    Snoozed,
    Watching,
}

/// One persistent reminder item surfaced in the Titlebar, Top-Center banner,
/// and OS notifications.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReminderItem {
    /// Stable reminder identifier (`snooze:<account_id>:<archive_key>` or `watchReply:<account_id>:<archive_key>`).
    pub id: String,
    pub kind: ReminderKind,
    pub account_id: String,
    pub account_name: String,
    /// Current message id to open (`messages.id` or `local-sent:<outbox_id>`).
    pub email_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub conversation_id: Option<String>,
    /// Counterpart to display: sender for Snooze; primary recipient for WatchReply.
    pub counterpart: MailAddress,
    #[serde(default)]
    #[ts(as = "Option<u32>", optional)]
    pub additional_recipients: u32,
    pub subject: String,
    /// Original message timestamp (`received_at` or `sent_at` / `accepted_at`).
    pub message_at: String,
    /// Scheduled deadline while upcoming, or wake/overdue timestamp once due.
    pub due_at: String,
    /// True when due/overdue and awaiting user attention; false when upcoming.
    pub is_due: bool,
    /// Whether the underlying message is already read (always true for sent watches;
    /// used by Web badge calculation to avoid double-counting unread awakened snoozes).
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub is_read: bool,
}

/// Per-account counts powering the dynamic "Reminders & Follow-ups" sidebar entry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountReminderCounts {
    pub account_id: String,
    #[ts(type = "number")]
    pub due_count: u32,
    #[ts(type = "number")]
    pub upcoming_count: u32,
}

/// Authoritative snapshot of currently due reminders and upcoming counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RemindersSnapshot {
    pub due: Vec<ReminderItem>,
    #[ts(type = "number")]
    pub upcoming_count: u32,
    pub accounts: Vec<AccountReminderCounts>,
}

/// Which locally blocked senders' messages a list contains.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum BlockedScope {
    /// Hide blocked senders' messages (default for ordinary views and text search).
    Exclude,
    /// Only blocked senders' messages (the Blocked view).
    Only,
    /// Include both blocked and non-blocked senders' messages (default in Junk/Trash).
    Include,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct EmailListQuery {
    /// `None` searches every account.
    pub account_ids: Option<Vec<String>>,
    pub folder_id: Option<String>,
    /// Matches folders with this role in every selected account, e.g. a unified inbox.
    pub folder_role: Option<FolderRole>,
    /// Folders with these roles are left out, e.g. junk and trash in the
    /// Starred view. Only narrows the result; an explicit `folder_role` is
    /// not affected by it. Empty (the default) excludes nothing.
    pub exclude_folder_roles: Vec<FolderRole>,
    /// `None` hides archived messages, except in a text search, which finds them.
    pub archive: Option<ArchiveScope>,
    /// When `Some(true)`, lists the resolved server-archive folder of each scoped
    /// account (and on `\All` accounts excludes messages still present in Inbox,
    /// Sent, Drafts, Trash, or Junk).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub server_archive: Option<bool>,
    #[doc(hidden)]
    #[serde(skip)]
    #[ts(skip)]
    pub resolved_server_archive_folder_ids: Option<Vec<String>>,
    #[doc(hidden)]
    #[serde(skip)]
    #[ts(skip)]
    pub resolved_all_mail_archive_folder_ids: Vec<String>,
    /// `None` hides actively snoozed messages, except in a text search, which finds them.
    #[serde(default)]
    #[ts(optional)]
    pub snooze: Option<SnoozeScope>,
    /// `None` hides set-aside messages, except in a text search, which finds them.
    #[serde(default)]
    #[ts(optional)]
    pub set_aside: Option<SetAsideScope>,
    /// When true on an Inbox query, also resurface overdue watched Sent messages at top of Inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub include_overdue_watches: Option<bool>,
    /// Unified "Reminders & Follow-ups" list filter (`all`, `due`, `snoozed`, `watching`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reminder_filter: Option<ReminderViewFilter>,
    pub text: Option<String>,
    /// Sender display name or email substring/keyword search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub from_query: Option<String>,
    /// Recipient (`To` / `Cc`) display name or email substring/keyword search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub to_query: Option<String>,
    /// Keyword search restricted to the message subject.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub subject_query: Option<String>,
    /// Keyword search restricted to the cached body text / preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub body_query: Option<String>,
    /// Keyword search restricted to attachment filenames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub attachment_query: Option<String>,
    pub unread: Option<bool>,
    /// Messages that pass the `unread` filter whatever their read state, so
    /// mail opened from an Unread view stays listed after it is read. Every
    /// other filter still applies. At most [`MAX_KEEP_IDS`].
    pub keep_ids: Vec<String>,
    /// Match the local desired star state, including pending server writes.
    pub starred: Option<bool>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub priority: Option<bool>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub blocked: Option<BlockedScope>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub category: Option<MailCategory>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub focused_inbox: Option<bool>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub tag_id: Option<String>,
    /// Multi-tag AND filter used when combining tag filters in search.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub tag_ids: Vec<String>,
    pub has_attachment: Option<bool>,
    /// Only messages from this sender address (case-insensitive). Local Sent
    /// copies match on the account's own address.
    pub from_address: Option<String>,
    /// Optional sender display name filter paired with `from_address` (trimmed,
    /// ASCII case-insensitive). Rejected when `from_address` is `None`.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub from_sender_name: Option<String>,
    /// Exact subject within a from_address scope (case sensitive).
    #[serde(default)]
    #[ts(optional = nullable)]
    pub exact_subject: Option<String>,
    /// Select unread single rows without changing the original grouping scope.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub select_unread_only: Option<bool>,
    /// Bidirectional correspondence filter: matches messages received from OR sent
    /// to any of these normalized email addresses (including local Sent copies).
    /// Mutually exclusive with `from_address` / `from_sender_name`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub correspondent_addresses: Vec<String>,
    /// Collapse messages of aggregated senders into one row each. Ignored in
    /// a text search and together with `from_address`.
    pub group_senders: bool,
    /// Automatically collapse non-exempt senders with two or more in-scope
    /// messages into one `SenderGroup` row when `group_senders` is active.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub auto_group_senders: bool,
    /// Collapse messages sharing a conversation into one row each. Ignored in
    /// search, exact-subject, snoozed, blocked, junk, and trash views.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub group_conversations: bool,
    pub received_after: Option<String>,
    pub received_before: Option<String>,
    #[ts(type = "number | null")]
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

impl EmailListQuery {
    /// Returns true when any full-text or field-scoped search text is present.
    pub fn has_text_or_field_queries(&self) -> bool {
        [
            self.text.as_deref(),
            self.from_query.as_deref(),
            self.to_query.as_deref(),
            self.subject_query.as_deref(),
            self.body_query.as_deref(),
            self.attachment_query.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|value| !value.trim().is_empty())
    }
}

/// How much of the queried range is cached locally, so empty or short results
/// are not mistaken for the server having no mail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub headers_complete: bool,
    /// At least one matching selectable folder exceeded the per-round UID limit.
    pub window_capped: bool,
    pub bodies_complete: bool,
    /// True when every matching selectable folder has synced all available history.
    pub history_reached_end: bool,
    /// Messages in scope whose body text is in the local search index.
    #[ts(type = "number")]
    pub indexed_bodies: u64,
    pub synced_after: Option<String>,
    pub synced_before: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailPage {
    pub items: Vec<EmailSummary>,
    pub next_cursor: Option<String>,
    pub coverage: Coverage,
}

/// The locally known messages of one conversation, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConversationPage {
    pub messages: Vec<EmailSummary>,
    /// True when local headers might be incomplete (some older messages may be missing).
    pub possibly_incomplete: bool,
}

/// One message of a "select all": just enough to decide which batch actions
/// apply and whether deleting needs confirmation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SelectedEmail {
    pub id: String,
    pub account_id: String,
    pub folder_id: String,
    pub is_read: bool,
    pub is_starred: bool,
    pub archived: bool,
    pub local_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub set_aside: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snoozed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub watching_reply: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub tag_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_address: Option<String>,
}

/// The first messages of a list query, in list order; `truncated` says more
/// matched than were returned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailSelection {
    pub items: Vec<SelectedEmail>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentSummary {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    #[ts(type = "number")]
    pub size: u64,
    pub is_inline: bool,
}

/// Safe reading metadata. HTML is served only by the isolated body protocol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailBody {
    pub text: Option<String>,
    pub has_html: bool,
    pub truncated: bool,
    pub remote_images_blocked: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailDetail {
    pub summary: EmailSummary,
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    /// The alias that received the message, when one matched its headers.
    pub received_as: Option<String>,
    pub reply_to: Vec<MailAddress>,
    /// `None` until `summary.body_state` is `ready`.
    pub body: Option<EmailBody>,
    pub body_failure: Option<BodyFailureCode>,
    pub attachments: Vec<AttachmentSummary>,
    /// Validated `List-Unsubscribe` targets when the message provides one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unsubscribe: Option<EmailUnsubscribe>,
}

/// Maximum number of incoming mail automation rules.
pub const MAX_MAIL_RULES: usize = 200;
/// Maximum character length of a rule's display name.
pub const MAX_RULE_NAME_CHARS: usize = 80;
/// Maximum conditions in a single rule.
pub const MAX_RULE_CONDITIONS: usize = 16;
/// Maximum keyword chips in a single text condition.
pub const MAX_RULE_CONDITION_VALUES: usize = 20;
/// Maximum character length of a single keyword chip.
pub const MAX_RULE_VALUE_CHARS: usize = 120;
/// Maximum existing inbox messages modified by one manual rule run.
pub const MAX_MANUAL_RULE_BATCH: usize = 500;

/// How multiple conditions inside one incoming mail rule combine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum MailRuleMatchMode {
    All,
    Any,
}

impl MailRuleMatchMode {
    pub(crate) fn as_db_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Any => "any",
        }
    }

    pub(crate) fn from_db_str(raw: &str) -> Option<Self> {
        match raw {
            "all" => Some(Self::All),
            "any" => Some(Self::Any),
            _ => None,
        }
    }
}

/// Text comparison operator for header-based rule conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum MailRuleTextOp {
    Contains,
    NotContains,
    Equals,
    DomainEquals,
    StartsWith,
    EndsWith,
}

/// One pure-header predicate inside an incoming mail rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "field", rename_all = "camelCase")]
pub enum MailRuleCondition {
    From {
        op: MailRuleTextOp,
        values: Vec<String>,
    },
    Recipient {
        op: MailRuleTextOp,
        values: Vec<String>,
    },
    Subject {
        op: MailRuleTextOp,
        values: Vec<String>,
    },
    Attachment {
        #[serde(rename = "hasAttachment")]
        has_attachment: bool,
    },
}

/// Composable actions executed when an incoming mail rule matches.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailRuleActions {
    #[serde(default)]
    pub tag_ids: Vec<String>,
    #[serde(default)]
    pub skip_inbox: bool,
    #[serde(default)]
    pub move_to_folder_id: Option<String>,
    #[serde(default)]
    pub mark_read: bool,
    #[serde(default)]
    pub mark_starred: bool,
    #[serde(default)]
    pub mute_notification: bool,
    #[serde(default)]
    pub move_to_trash: bool,
    #[serde(default)]
    pub set_category: Option<MailCategory>,
}

/// Stored incoming mail automation rule returned to hosts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub sort_order: i32,
    pub account_id: Option<String>,
    pub match_mode: MailRuleMatchMode,
    pub conditions: Vec<MailRuleCondition>,
    pub actions: MailRuleActions,
    pub stop_processing: bool,
    pub hit_count: u32,
    pub last_hit_at: Option<String>,
    /// Populated when a synced remote folder target has not appeared on this device yet.
    pub unresolved_folder_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Create or update payload for an incoming mail rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UpsertMailRuleRequest {
    pub id: Option<String>,
    pub name: String,
    pub enabled: bool,
    pub account_id: Option<String>,
    pub match_mode: MailRuleMatchMode,
    pub conditions: Vec<MailRuleCondition>,
    pub actions: MailRuleActions,
    pub stop_processing: bool,
    /// When updating a synced rule whose remote folder has not appeared on this
    /// device yet, setting this to `true` preserves `move_to_folder_remote_name`.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub keep_unresolved_folder: bool,
}

/// Reorders all incoming mail rules by ascending execution priority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReorderMailRulesRequest {
    pub rule_ids: Vec<String>,
}

/// Preview or execute one saved rule (by `rule_id`) or unsaved `draft` against existing Inbox mail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunMailRuleRequest {
    pub rule_id: Option<String>,
    pub draft: Option<UpsertMailRuleRequest>,
    #[serde(default)]
    pub include_archived: bool,
}

/// One sample message returned by a rule dry-run preview.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailRulePreviewSample {
    pub id: String,
    pub account_id: String,
    pub from: MailAddress,
    pub subject: String,
    pub received_at: String,
}

/// Dry-run preview result before running a rule over existing Inbox messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailRulePreview {
    pub total_matched: u32,
    pub actionable_count: u32,
    pub capped: bool,
    pub samples: Vec<MailRulePreviewSample>,
}

/// Result of manually running a rule over existing Inbox messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailRuleRunOutcome {
    pub matched_count: u32,
    pub applied_count: u32,
    pub capped: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_generation_matches_ews_and_avoids_zero() {
        assert_eq!(PROXY_GENERATION, Generation::new(1));
        assert_eq!(PROXY_GENERATION.get(), 1);
        assert_eq!(Generation::proxy(), PROXY_GENERATION);
        assert_eq!(PROXY_GENERATION.get(), crate::storage::ews::UID_VALIDITY);
        assert_ne!(PROXY_GENERATION, Generation::new(0));
        assert_eq!(u32::from(Generation::from(42)), 42);
    }

    #[test]
    fn body_failure_classification_covers_all_existing_variants() {
        assert_eq!(BodyFailureCode::TooLarge.kind(), BodyFailureKind::Permanent);
        assert!(!BodyFailureCode::TooLarge.is_retryable());
        assert_eq!(BodyFailureCode::Corrupt.kind(), BodyFailureKind::Permanent);
        assert!(!BodyFailureCode::Corrupt.is_retryable());
        assert_eq!(BodyFailureCode::Parse.kind(), BodyFailureKind::Permanent);
        assert!(!BodyFailureCode::Parse.is_retryable());
        assert_eq!(
            BodyFailureCode::from_db_str("parse"),
            Some(BodyFailureCode::Parse)
        );
        assert_eq!(BodyFailureCode::Parse.as_db_str(), "parse");
        assert_eq!(
            OfflineState::derive(
                BodyState::Failed,
                false,
                Some(BodyFailureCode::Parse),
                SyncLinkState::Linked,
            ),
            (OfflineState::HeadersOnly, false)
        );
        assert_eq!(
            OfflineState::derive(
                BodyState::Failed,
                false,
                Some(BodyFailureCode::Parse),
                SyncLinkState::Detached,
            ),
            (OfflineState::BodyUnavailable, false)
        );

        assert_eq!(BodyFailureCode::Stale.kind(), BodyFailureKind::Stale);
        assert!(!BodyFailureCode::Stale.is_retryable());

        for transient in [
            BodyFailureCode::Network,
            BodyFailureCode::Authentication,
            BodyFailureCode::ProviderPolicy,
            BodyFailureCode::Protocol,
            BodyFailureCode::Storage,
        ] {
            assert_eq!(transient.kind(), BodyFailureKind::Transient);
            assert!(transient.is_retryable());
        }
    }
}

/// Per-attempt metadata from the MIME transport. The body worker owns
/// scheduling, including credential renewal and source-wide backoff.
#[derive(Default)]
pub(crate) struct MimeAttempt {
    pub retry_after: Option<std::time::Duration>,
    pub refresh_auth: bool,
}
