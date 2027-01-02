//! Data a tool call produces for the trusted host UI only. Tool output goes
//! to the model (or an MCP client); this never does.
use crate::mail::action_items::ActionItemStatus;

/// A message's flags before a flag change, so the UI can restore them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviousFlags {
    pub email_id: String,
    pub is_read: bool,
    pub is_starred: bool,
}

/// Inverse tag operations for one message, so the UI can undo a `mail_tags` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviousEmailTags {
    pub undo_version: String,
    pub email_id: String,
    pub add_tag_ids: Vec<String>,
    pub remove_tag_ids: Vec<String>,
}

/// Prior local action-item tracking status before an `action_item_set_status` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviousActionItemStatus {
    pub email_id: String,
    pub item_id: String,
    pub status: ActionItemStatus,
}

/// Combined undo tokens/ids produced by `reminders_dismiss`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemindersDismissUndo {
    pub snooze_token: Option<String>,
    pub watch_reply_token: Option<String>,
    pub awaiting_reply_email_ids: Vec<String>,
    pub affected_email_ids: Vec<String>,
}

/// Undo handle for `mail_move`. Remote server moves carry `batch_id` +
/// `undo_until` so `undo_move` cancels before server execution; immediate
/// local-to-local moves leave `batch_id` empty and undo by moving back to
/// `source_folder_id` when every moved message came from the same local folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveUndo {
    pub batch_id: Option<String>,
    pub undo_until: Option<String>,
    pub email_ids: Vec<String>,
    pub source_folder_id: Option<String>,
}

/// Side results of one call, from [`Tools::call_traced`](super::Tools::call_traced).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustedOutput {
    /// One-use token of `undo_archive` for an archive or unarchive call that
    /// changed something.
    pub archive_undo_token: Option<String>,
    /// Sampled email ids affected by a category-based `mail_archive` call (when
    /// the caller did not pass explicit `emailIds`), for chat step chips.
    pub archive_email_ids: Vec<String>,
    /// One-use token of `undo_email_set_aside` for a `mail_set_aside` call that
    /// changed something.
    pub set_aside_undo_token: Option<String>,
    /// One-use token of `undo_email_snooze` for a `mail_snooze` call that
    /// changed something.
    pub snooze_undo_token: Option<String>,
    /// One-use token of `undo_email_watch_reply` for a `mail_watch_reply` call
    /// that changed something.
    pub watch_reply_undo_token: Option<String>,
    /// Undo receipt for `reminders_dismiss` (awakened snooze cues, reply watches,
    /// and/or passive awaiting-reply dismissals).
    pub reminders_dismiss_undo: Option<RemindersDismissUndo>,
    /// Undo receipt for `mail_move` (queued server move batch or local reverse move).
    pub move_undo: Option<MoveUndo>,
    /// For `mail_flags`: the flags of each checked message before the
    /// call (messages that were not changed are included).
    pub previous_flags: Vec<PreviousFlags>,
    /// For `mail_tags`: inverse tag edits for each message whose tags changed.
    pub tag_restores: Vec<PreviousEmailTags>,
    /// For `mail_set_category`: prior per-message manual category overrides so
    /// the host UI can restore them with one click.
    pub category_restores: Vec<crate::PreviousEmailCategoryOverride>,
    /// For `action_item_set_status`: prior status of each item whose status changed.
    pub action_item_restores: Vec<PreviousActionItemStatus>,
}
