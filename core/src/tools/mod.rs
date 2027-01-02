//! The transport-agnostic tool layer shared by the local MCP adapter and the
//! built-in agent (ADR 0004, `docs/architecture/agent-tools.md`).
//!
//! Hosts build a [`RequestContext`] from what they know (who is connected and
//! what the user granted) and call [`Tools::call`]; tool input can never
//! widen that context. Calls block on storage like [`crate::MailxCore`], so
//! async hosts must run them in `spawn_blocking`. Nothing here depends on
//! Tauri, Axum, a UI or an MCP crate.
mod accounts;
mod attachments;
mod audit;
pub(crate) mod context;
mod discovery;
pub(crate) mod drafts;
mod error;
mod help;
mod mail;
pub(crate) mod organize;
mod paging;
pub(crate) mod reminders;
pub(crate) mod rules;
mod sending;
mod spec;
#[cfg(test)]
mod tests;
mod trusted;
mod ui;

pub use accounts::{AccountInfo, ListAccountsInput, ListAccountsOutput, SyncStatus};
pub use attachments::{
    AddDraftAttachmentInput, AddDraftAttachmentOutput, ReadAttachmentEncoding,
    ReadAttachmentFormat, ReadEmailAttachmentInput, ReadEmailAttachmentOutput,
    RemoveDraftAttachmentInput, RemoveDraftAttachmentOutput, SaveEmailAttachmentInput,
    SaveEmailAttachmentOutput,
};
pub use audit::{McpActivityEntry, McpActivityLog, NoAudit, ToolAudit, ToolCallRecord};
pub use context::{
    AccountScope, Action, Audience, Grant, Principal, RequestContext, resolve_mcp_account_scope,
};
pub use discovery::{ContactsInput, ContactsOutput, ConversationInput, ConversationOutput};
pub use drafts::{
    CreateDraftInput, CreateDraftOutput, DeleteDraftInput, DeleteDraftOutput, DraftIdInput,
    ListDraftsInput, ListDraftsOutput, ReadDraftOutput, SaveTemplateInput, SaveTemplateOutput,
    UpdateDraftInput, UpdateDraftOutput,
};
pub use error::{ToolError, ToolErrorCode};
pub use help::{HelpEntry, HelpInput, HelpOutput};
pub use mail::{
    Address, AttachmentInfo, EmailHit, EmailTagInfo, HitSegment, ReadEmailInput, ReadEmailOutput,
    Recipients, SearchEmailsInput, SearchEmailsOutput,
};
pub use organize::{
    ArchiveEmailsInput, ArchiveEmailsOutput, CategorySummary, ListCategoriesInput,
    ListCategoriesOutput, ListTagsInput, ListTagsOutput, SetEmailFlagsInput, SetEmailFlagsOutput,
    SetMailCategoryInput, SetMailCategoryOutput, SetMailTagsInput, SetMailTagsOutput, TagSummary,
    ToolCategoryAutoRule, ToolCategoryAutoRuleInput, ToolCategoryIcon, UndoBatchKind,
    UndoMailInput, UndoMailOutput, UpsertCategoryInput, UpsertCategoryOutput,
};
pub use reminders::{
    ActionItemTargetInput, DismissRemindersInput, DismissRemindersOutput, ListCalendarItemsInput,
    ListCalendarItemsOutput, ListRemindersInput, ListRemindersOutput, SetActionItemStatusInput,
    SetActionItemStatusOutput, SnoozeEmailsInput, SnoozeEmailsOutput, ToolActionItemStatus,
    ToolCalendarItem, ToolCalendarItemKind, ToolCalendarItemKindFilter, ToolCalendarItemSource,
    ToolCalendarItemStatusFilter, ToolReminderItem, ToolReminderKind, ToolReminderKindFilter,
    ToolReminderStateFilter, WatchReplyInput, WatchReplyOutput,
};
pub use rules::{
    DeleteRuleOutput, ListRulesInput, ListRulesOutput, PreviewRuleInput, PreviewRuleOutput,
    PreviewRuleSample, RuleIdInput, RunRuleInput, RunRuleOutput, ToolMailRule,
    ToolRuleActionsInput, ToolRuleActionsOut, ToolRuleCondition, ToolRuleDraftInput,
    ToolRuleMatchMode, ToolRuleTextOp, UpsertRuleInput, UpsertRuleOutput,
};
pub use sending::{
    ListOutboxInput, ListOutboxOutput, OutboxFailure, OutboxIdInput, OutboxInfo, SendAction,
    SendEmailInput,
};
pub use spec::{Annotations, AudiencePolicy, ToolCall, ToolDescriptor, ToolSpec, Tools};
pub use trusted::{
    PreviousActionItemStatus, PreviousEmailTags, PreviousFlags, RemindersDismissUndo, TrustedOutput,
};
pub use ui::{ShowEmailInput, ShowEmailOutput};
