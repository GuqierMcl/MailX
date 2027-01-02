//! What the assistant exchanges with its host: run requests, snapshots and
//! events. Tool summaries are structured and independent of the model's
//! wording; raw tool output never appears here.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    DraftOrigin, ErrorCode, MailAddress,
    settings::{SummaryLanguage, SummaryStyle},
};

/// Longest chat message accepted, in characters.
pub const MAX_MESSAGE_CHARS: usize = 20_000;
/// Most selected emails a chat message can be about.
pub const MAX_CONTEXT_EMAILS: usize = 20;

/// Which assistant module a run or consent request belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AssistantPurpose {
    /// Interactive chat with tool use.
    #[default]
    Chat,
    /// Summaries (Now one-liner, email summaries), action-item extraction and compose assist.
    Summary,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartRun {
    pub kind: RunKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RunKind {
    /// The one or two sentences on the Now page. `since` and `dayStarts` are
    /// the overview query (`MailOverviewQuery`); the core computes the
    /// overview itself, so the interface sends no mail facts.
    NowSummary {
        since: Option<String>,
        #[serde(default)]
        #[ts(optional)]
        day_starts: Option<Vec<String>>,
        /// Optional profile/account scope. Omitted or null includes all
        /// assistant-visible accounts.
        #[serde(default)]
        #[ts(optional = nullable)]
        account_ids: Option<Vec<String>>,
        /// Skip the cached answer and ask the model again (the refresh
        /// button); the new answer replaces the cached one.
        #[serde(default)]
        fresh: bool,
        /// What today is on the user's calendar, when it is something: the
        /// interface works it out the same way as for the preset line. A closed
        /// list, never free text, so it cannot carry anything into the prompt.
        #[serde(default)]
        #[ts(optional)]
        occasion: Option<Occasion>,
    },
    /// On-demand structured 3–5 bullet briefing on the Now page with inline
    /// `mailx://email/<id>` citations; uses only local overview metadata (never
    /// bodies, attachments, verification codes, or excluded accounts).
    NowBriefing {
        since: Option<String>,
        #[serde(default)]
        #[ts(optional)]
        day_starts: Option<Vec<String>>,
        /// Optional profile/account scope. Omitted or null includes all
        /// assistant-visible accounts.
        #[serde(default)]
        #[ts(optional = nullable)]
        account_ids: Option<Vec<String>>,
        /// Skip the cached briefing and ask the model again.
        #[serde(default)]
        fresh: bool,
        #[serde(default)]
        #[ts(optional)]
        occasion: Option<Occasion>,
    },
    /// One user message in a conversation; `conversationId` `None` opens a
    /// new conversation.
    Chat {
        #[serde(default)]
        #[ts(optional)]
        conversation_id: Option<String>,
        message: String,
        /// What the user is looking at as they write. The core reads it
        /// itself, within the assistant's accounts, for this run only.
        #[serde(default)]
        #[ts(optional)]
        context: Option<ChatContext>,
        /// Answer the conversation's last user message again in place of its
        /// last reply; `message` must be empty and `conversationId` set. Only
        /// a reply whose tool calls all read (`Conflict` otherwise).
        #[serde(default)]
        #[ts(optional)]
        regenerate: Option<bool>,
        /// Go on with the reply that was cut off (stopped, or at the output
        /// limit); `message` must be empty and `conversationId` set. The
        /// model is told to continue from where it stopped; no user message
        /// is added.
        #[serde(default)]
        #[ts(optional)]
        continuation: Option<bool>,
        /// Reword an earlier message: the `edit`-th user message of the
        /// conversation (from 0) becomes `message`, and it and everything
        /// after it are replaced. Needs `conversationId`; nothing after it
        /// may have changed mail (`Conflict` otherwise).
        #[serde(default)]
        #[ts(optional)]
        edit: Option<u32>,
        /// Client's IANA time zone (e.g. `Asia/Shanghai`), used so relative
        /// date queries map to the user's local calendar day.
        #[serde(default)]
        #[ts(optional)]
        time_zone: Option<String>,
    },
    /// A summary of one email for the reader (`docs/architecture/ai-chat-ui.md`
    /// section 5.2). The core reads the email itself, within the assistant's
    /// accounts; its body must be on this device. A summary already made for
    /// the same body, style and language is answered from the local cache as
    /// `completed` at once, unless `fresh`.
    EmailSummary {
        email_id: String,
        #[serde(default)]
        #[ts(optional)]
        style: Option<SummaryStyle>,
        #[serde(default)]
        #[ts(optional)]
        language: Option<SummaryLanguage>,
        /// Skip the cached summary and ask the model again; the new one
        /// replaces it.
        #[serde(default)]
        #[ts(optional)]
        fresh: Option<bool>,
    },
    /// Writing help in the composer (`docs/architecture/ai-chat-ui.md`
    /// section 5.3): one model call without tools about one draft. The core
    /// reads the draft and the email it answers itself; `task` carries the
    /// user's own words. The answer is Markdown for the editor to preview;
    /// nothing is written to the draft.
    ComposeAssist { draft_id: String, task: ComposeTask },
    /// Extract calendar events and tasks from one email
    /// (`docs/architecture/action-items.md` §2.3).
    ExtractActionItems {
        email_id: String,
        #[serde(default)]
        #[ts(optional)]
        time_zone: Option<String>,
        #[serde(default)]
        #[ts(optional)]
        fresh: Option<bool>,
    },
}

/// Longest text a compose task takes, in characters.
pub const MAX_COMPOSE_TEXT_CHARS: usize = 20_000;
/// Longest instruction a compose task takes, in characters.
pub const MAX_COMPOSE_INSTRUCTION_CHARS: usize = 2_000;

/// What the composer asks for. `text` is the user's own words as Markdown:
/// the selection, or everything they wrote above the quoted original.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ComposeTask {
    /// Write the body from an instruction. `language` is a translation target
    /// code; omitted, the model follows the email answered, else the
    /// instruction.
    Draft {
        instruction: String,
        #[serde(default)]
        #[ts(optional)]
        language: Option<String>,
    },
    Rewrite {
        text: String,
        style: RewriteStyle,
    },
    /// Spelling, grammar and punctuation only.
    Proofread {
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RewriteStyle {
    Polish,
    Formal,
    Friendly,
    Concise,
    Expand,
    /// Into a translation target language.
    Translate {
        code: String,
    },
    /// The user's own request.
    Custom {
        instruction: String,
    },
}

/// Whether the composer can offer writing help now. Read without consent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ComposeAssistState {
    /// The assistant is on and a model is usable.
    pub usable: bool,
    /// The user agreed to send mail content to that model's connection.
    pub consented: bool,
    /// The connection's name, for the consent question.
    pub service: String,
}

/// A summary kept on this device for an email whose body has not changed
/// since.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CachedEmailSummary {
    pub style: SummaryStyle,
    /// A translation target code, or `original` for the email's own language.
    pub language: String,
    /// Untrusted model output; shown as Markdown without raw HTML.
    pub text: String,
    /// RFC 3339 UTC with milliseconds.
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CachedEmailActionItems {
    pub items: Vec<crate::mail::action_items::DetectedActionItem>,
    /// RFC 3339 UTC with milliseconds.
    pub updated_at: String,
}

/// What a chat message is about: the mail or draft on screen. Only ids travel;
/// the core reads the content through the tool layer, so the account scope
/// applies and the interface cannot put text into the prompt.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ChatContext {
    /// The email open in the reader.
    Email { email_id: String },
    /// Emails selected in the list, 1 to [`MAX_CONTEXT_EMAILS`].
    Emails { email_ids: Vec<String> },
    /// The draft being written or previewed.
    Draft { draft_id: String },
}

/// A holiday or solar term the Now page knows (`frontend/src/features/now/calendar.ts`);
/// the ids are the same. Solar terms are only sent for Chinese interfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Occasion {
    NewYear,
    SpringFestival,
    Lantern,
    DragonBoat,
    Qixi,
    MidAutumn,
    Xiaohan,
    Dahan,
    Lichun,
    Yushui,
    Jingzhe,
    Chunfen,
    Qingming,
    Guyu,
    Lixia,
    Xiaoman,
    Mangzhong,
    Xiazhi,
    Xiaoshu,
    Dashu,
    Liqiu,
    Chushu,
    Bailu,
    Qiufen,
    Hanlu,
    Shuangjiang,
    Lidong,
    Xiaoxue,
    Daxue,
    Dongzhi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum RunKindTag {
    NowSummary,
    NowBriefing,
    Chat,
    EmailSummary,
    ComposeAssist,
    ExtractActionItems,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum RunState {
    /// The user has not agreed to send mail content to the model's
    /// connection. Nothing was sent; consent, then start again.
    AwaitingConsent,
    Running,
    /// Paused until the main window answers a confirmation request.
    AwaitingConfirmation,
    Completed,
    Failed,
    Canceled,
}

impl RunState {
    /// Counts against the limit of simultaneous runs.
    pub fn active(self) -> bool {
        matches!(self, Self::Running | Self::AwaitingConfirmation)
    }

    /// Nothing more will happen to the run.
    pub fn finished(self) -> bool {
        !self.active()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum FinishedReason {
    /// The model gave its answer.
    Stop,
    /// The turn limit was reached; the user may continue.
    Limit,
    /// The model's output limit cut the answer off.
    Length,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ToolStatus {
    Running,
    Done,
    Failed,
    /// Not run: the user declined, the confirmation timed out, or the same
    /// call was already declined in this run.
    Denied,
}

/// A short, model-independent account of one tool call for the interface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ToolActivitySummary {
    /// Not finished yet.
    Pending,
    /// A search or list that found `count` items.
    Found { count: u32 },
    /// Emails the model read.
    Read { email_ids: Vec<String> },
    /// `count` emails were changed (flags, archive). `undo` is what the
    /// trusted UI needs to take the change back; it is never shown to the
    /// model.
    Changed {
        count: u32,
        email_ids: Vec<String>,
        undo: Option<ToolUndo>,
    },
    /// A draft was created or changed.
    Draft { draft_id: String, subject: String },
    /// A send was queued, or a queued send changed.
    Outbox { outbox_id: String },
    /// Finished; nothing more to say.
    Done,
    /// Not run, see [`ToolStatus::Denied`].
    Denied,
    /// The tool's stable error code.
    Error { code: String },
}

/// How the UI takes back an organize call, through commands it already has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ToolUndo {
    /// The one-use token for `undo_email_archive`; it expires with the
    /// core's receipt (ten minutes) and after any later change to the same
    /// mail.
    Archive { token: String },
    /// The one-use token for `undo_email_set_aside`.
    SetAside { token: String },
    /// The one-use token for `undo_email_snooze`.
    Snooze { token: String },
    /// The one-use token for `undo_email_watch_reply`.
    WatchReply { token: String },
    /// Combined undo handles for `reminders_dismiss`.
    RemindersDismiss {
        snooze_token: Option<String>,
        watch_reply_token: Option<String>,
        awaiting_reply_email_ids: Vec<String>,
    },
    /// Flags before the call, for the existing flag command. A field is
    /// `None` when the call did not change it.
    Flags { restore: Vec<FlagRestore> },
    /// Inverse local tag operations for each email changed by `mail_tags`.
    Tags { restore: Vec<TagRestore> },
    /// Prior per-message manual category overrides for each email changed by `mail_set_category`.
    Category {
        restore: Vec<crate::PreviousEmailCategoryOverride>,
    },
    /// Prior local tracking statuses for each item changed by `action_item_set_status`.
    ActionItems {
        restore: Vec<ActionItemStatusRestore>,
    },
    /// Undo handle for `mail_move`: cancels a queued remote move (`batch_id`)
    /// before `undo_until`, or moves immediate local-folder messages back to
    /// `source_folder_id` when all moved items came from a single folder.
    Move {
        batch_id: Option<String>,
        undo_until: Option<String>,
        email_ids: Vec<String>,
        source_folder_id: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ActionItemStatusRestore {
    pub email_id: String,
    pub item_id: String,
    pub status: crate::mail::action_items::ActionItemStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FlagRestore {
    pub email_id: String,
    pub is_read: Option<bool>,
    pub is_starred: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TagRestore {
    #[serde(default)]
    #[ts(optional)]
    pub undo_version: Option<String>,
    pub email_id: String,
    pub add_tag_ids: Vec<String>,
    pub remove_tag_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolActivity {
    pub call_id: String,
    pub name: String,
    pub status: ToolStatus,
    pub summary: ToolActivitySummary,
}

/// One stretch of the model's thinking in a run. A reply can have several
/// (one per model turn, e.g. before and after a tool call).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunReasoning {
    /// The readable reasoning so far; empty when the server only sent
    /// redacted thinking.
    pub text: String,
    /// RFC 3339 UTC with milliseconds.
    pub started_at: String,
    /// `None` while it is still going.
    #[ts(type = "number | null")]
    pub duration_ms: Option<u64>,
    /// Where in `text` of the snapshot it began, in UTF-16 code units.
    pub text_offset: u32,
    /// How many of the run's `tools` began before it.
    pub tools_before: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunSnapshot {
    pub run_id: String,
    pub kind: RunKindTag,
    pub state: RunState,
    /// Everything the model has written so far.
    pub text: String,
    pub tools: Vec<ToolActivity>,
    /// The model's thinking, in order.
    pub reasoning: Vec<RunReasoning>,
    /// Whether this run may use tools. `false` for a chat on a model known to
    /// lack tool calling (it can only answer from the conversation) and for
    /// Now summaries; `true` for every other chat.
    pub tools_available: bool,
    /// `true` once earlier conversation context was automatically condensed
    /// during this run to stay within the model's context window.
    pub compacted: bool,
    pub error: Option<ErrorCode>,
    pub finished_reason: Option<FinishedReason>,
    /// When the run ended (`completed`, `failed` or `canceled`), RFC 3339 UTC
    /// with milliseconds; `None` while it is going. A Now summary answered
    /// from the cache carries the time its text was first generated.
    pub completed_at: Option<String>,
    /// The `seq` of the last event this snapshot includes; later events
    /// continue from it.
    #[ts(type = "number")]
    pub seq: u64,
    /// Set for chats.
    pub conversation_id: Option<String>,
    /// The question the run waits on; set exactly while `state` is
    /// `awaitingConfirmation`.
    pub pending: Option<PendingConfirmation>,
}

/// A tool call waiting for the user's answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PendingConfirmation {
    pub request_id: String,
    pub call_id: String,
    pub request: ConfirmationRequest,
}

/// What kind of step needs the user. The labels follow the settings
/// categories in `docs/architecture/ai-permissions.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConfirmAction {
    /// `outbox_send`, including a retry.
    Send,
    CancelSend,
    Organize,
    /// Creating a draft, or changing one the assistant created.
    AiDraft,
    /// Changing a draft the user (or MCP) created.
    UserDraft,
    /// Creating, updating, deleting, or running an incoming mail rule.
    Rule,
    /// Creating or updating an inbox category.
    Category,
    /// Creating or updating a reusable email template.
    Template,
}

/// Why a send deserves a second look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConfirmWarning {
    /// Some recipient never appears on mail of this account in the local
    /// cache.
    NewRecipient,
    /// Some recipient is not on any mail the assistant read or searched in
    /// this run.
    NotInConversation,
    HasAttachments,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmAttachment {
    pub file_name: String,
    #[ts(type = "number")]
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OrganizeChange {
    Archive,
    ArchiveCategory {
        category_id: crate::MailCategory,
        category_name: String,
        capped: bool,
    },
    Unarchive,
    SetAside,
    UnsetAside,
    /// Only the flags the call sets are present.
    Flags {
        is_read: Option<bool>,
        is_starred: Option<bool>,
    },
    Tags {
        add: Vec<String>,
        remove: Vec<String>,
    },
    SetCategory {
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        category_id: Option<crate::MailCategory>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        category_name: Option<String>,
    },
    Snooze {
        /// Normalized UTC RFC 3339 wake time, or `None` when unsnoozing.
        until: Option<String>,
    },
    WatchReply {
        /// Normalized UTC RFC 3339 follow-up deadline, or `None` when canceling watch.
        due_at: Option<String>,
    },
    DismissReminders,
    ActionItemStatus {
        status: crate::mail::action_items::ActionItemStatus,
        item_count: u32,
    },
    Move {
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        account_name: Option<String>,
        account_address: String,
        source_folder: String,
        target_folder: String,
    },
    SaveToLocal {
        target_folder: String,
    },
    CreateFolder {
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        account_name: Option<String>,
        account_address: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        parent_folder: Option<String>,
        folder_name: String,
        is_local: bool,
    },
    Refresh,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConfirmDraftChange {
    Create,
    /// Names of the fields the call replaces: `to`, `cc`, `bcc`, `subject`,
    /// `body`.
    Update {
        fields: Vec<String>,
    },
    Delete,
    AttachmentAdded {
        file_name: String,
    },
    AttachmentRemoved {
        file_name: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConfirmRuleChange {
    Create,
    Update,
    Delete,
    Run,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConfirmRuleWarning {
    MoveToTrash,
    MuteNotification,
    SkipInbox,
    GlobalAllAccounts,
    GlobalAffectsExcludedAccounts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConfirmCategoryChange {
    Create,
    Update,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConfirmCategoryWarning {
    MuteNotification,
    FoldInFocused,
    DisablesCategory,
    GlobalAffectsExcludedAccounts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConfirmTemplateChange {
    Create,
    Update,
    FromDraft,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmRuleActions {
    pub tag_names: Vec<String>,
    pub new_tag_names: Vec<String>,
    pub skip_inbox: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub folder_name: Option<String>,
    pub mark_read: bool,
    pub mark_starred: bool,
    pub mute_notification: bool,
    pub move_to_trash: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub category_id: Option<crate::MailCategory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub category_name: Option<String>,
    pub stop_processing: bool,
}

/// The facts a confirmation card shows. Built by the core from current data;
/// nothing in it is text the model wrote about its own action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConfirmationDetails {
    /// A draft about to be queued for sending.
    Send {
        account_name: String,
        account_address: String,
        to: Vec<MailAddress>,
        cc: Vec<MailAddress>,
        bcc: Vec<MailAddress>,
        subject: String,
        /// The first characters of the plain-text body.
        body_preview: String,
        attachments: Vec<ConfirmAttachment>,
        warnings: Vec<ConfirmWarning>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        scheduled_at: Option<String>,
    },
    /// A queued send: retried now (`retry`) or canceled.
    Outbox {
        retry: bool,
        sender_address: String,
        subject: String,
        /// The first few recipients; `recipientCount` counts all.
        recipients: Vec<String>,
        recipient_count: u32,
    },
    Organize {
        change: OrganizeChange,
        /// Emails the call targets that exist and are in scope.
        count: u32,
        /// Subjects of up to five of them.
        subjects: Vec<String>,
    },
    Draft {
        subject: String,
        origin: DraftOrigin,
        change: ConfirmDraftChange,
        /// Explicit `to` recipients supplied on `draft_create` or as overrides
        /// on `draft_reply`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        to: Vec<String>,
        /// Explicit `cc` recipients supplied on `draft_create` or as overrides
        /// on `draft_reply`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        cc: Vec<String>,
        /// Explicit `bcc` recipients supplied on `draft_create` or as overrides
        /// on `draft_reply`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        bcc: Vec<String>,
    },
    Rule {
        change: ConfirmRuleChange,
        rule_name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        scope_account_name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        scope_account_address: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        match_mode: Option<crate::MailRuleMatchMode>,
        conditions: Vec<crate::MailRuleCondition>,
        actions: ConfirmRuleActions,
        preview_matched: u32,
        preview_actionable: u32,
        preview_capped: bool,
        preview_subjects: Vec<String>,
        can_run_now: bool,
        warnings: Vec<ConfirmRuleWarning>,
    },
    Category {
        change: ConfirmCategoryChange,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        category_id: Option<crate::MailCategory>,
        name: String,
        icon: crate::CategoryIcon,
        color: String,
        enabled: bool,
        fold_in_focused: bool,
        mute_notifications: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        auto_rule_senders: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        auto_rule_keywords: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        scope_accounts: Vec<String>,
        warnings: Vec<ConfirmCategoryWarning>,
    },
    Template {
        change: ConfirmTemplateChange,
        name: String,
        subject: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        to: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        cc: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        bcc: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        variables: Vec<String>,
        body_preview: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        source_draft_subject: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmationRequest {
    pub action: ConfirmAction,
    /// The tool id, e.g. `outbox_send`.
    pub tool: String,
    pub details: ConfirmationDetails,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AssistantEvent {
    pub run_id: String,
    /// Increases by one per event of a run, starting at 1.
    #[ts(type = "number")]
    pub seq: u64,
    pub kind: AssistantEventKind,
    /// The draft of a compose run, for the host to route the event to that
    /// draft's window; never sent to the interface.
    #[serde(skip)]
    #[ts(skip)]
    pub draft_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AssistantEventKind {
    State {
        state: RunState,
    },
    Text {
        delta: String,
    },
    /// Thinking text. The first event of a `segment` (numbered from 0 in the
    /// run) opens it where the reply stands now; `delta` may be empty.
    Reasoning {
        segment: u32,
        delta: String,
    },
    /// The thinking stretch ended (text, a tool call or the end of the model
    /// turn followed).
    ReasoningEnd {
        segment: u32,
        #[ts(type = "number")]
        duration_ms: u64,
    },
    Tool {
        call_id: String,
        name: String,
        status: ToolStatus,
        summary: ToolActivitySummary,
    },
    /// The run paused for the user; answer with `respond`. Follows the
    /// `awaitingConfirmation` state event.
    Confirm {
        request_id: String,
        call_id: String,
        request: Box<ConfirmationRequest>,
    },
    /// Earlier conversation turns or tool outputs were automatically condensed
    /// during this run to fit within the model's context window.
    Compacted,
    Finished {
        reason: FinishedReason,
    },
    Failed {
        code: ErrorCode,
    },
}

// ------------------------------------------------------- saved conversations

/// Page size of `list_conversations` when none is given, and its maximum.
pub const DEFAULT_CONVERSATION_PAGE: u32 = 50;
pub const MAX_CONVERSATION_PAGE: u32 = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConversationSummary {
    pub id: String,
    /// The first user message, shortened.
    pub title: String,
    /// RFC 3339 UTC with milliseconds: when the last turn was saved.
    pub updated_at: String,
    /// Messages the user sent.
    pub message_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConversationList {
    /// Newest first.
    pub items: Vec<ConversationSummary>,
    /// Pass back as `cursor` for the next page; `None` at the end.
    pub next_cursor: Option<String>,
}

/// How a saved reply ended. A reply cut off by a restart is `canceled`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TurnState {
    Completed,
    Failed,
    Canceled,
}

/// What the user answered to a confirmation (or did not).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConfirmOutcome {
    Approved,
    Denied,
    /// Nobody answered in time; counts as declined.
    Expired,
}

/// A tool call of a saved reply. `textOffset` is where in the reply's text the
/// call began, in UTF-16 code units (what `String.length` counts), so the
/// interface can place it between the same words as it did live.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnTool {
    pub call_id: String,
    pub name: String,
    pub status: ToolStatus,
    /// Never carries undo data: `changed.undo` is always `null`.
    pub summary: ToolActivitySummary,
    pub text_offset: u32,
}

/// A confirmation the user answered, as one line. The details card is not
/// kept. The call it belonged to is in `tools` under the same `callId`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnConfirmation {
    pub call_id: String,
    pub tool: String,
    pub action: ConfirmAction,
    pub outcome: ConfirmOutcome,
    pub text_offset: u32,
}

/// A thinking stretch of a saved reply, placed like [`ChatTurnTool`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnReasoning {
    /// Empty when the server only sent redacted thinking.
    pub text: String,
    #[ts(type = "number")]
    pub duration_ms: u64,
    pub text_offset: u32,
    /// How many of the reply's `tools` began before it.
    pub tools_before: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(
    tag = "role",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChatTurn {
    User {
        text: String,
        /// RFC 3339 UTC with milliseconds.
        at: String,
    },
    /// Everything the assistant wrote and did in answer to one user message.
    Assistant {
        text: String,
        tools: Vec<ChatTurnTool>,
        reasoning: Vec<ChatTurnReasoning>,
        confirmations: Vec<ChatTurnConfirmation>,
        state: TurnState,
        /// Set when `state` is `completed`.
        finished_reason: Option<FinishedReason>,
        /// Set when `state` is `failed`.
        error: Option<ErrorCode>,
        /// `true` when earlier context was automatically condensed on this turn.
        #[serde(default)]
        compacted: bool,
        at: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConversationDetail {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub turns: Vec<ChatTurn>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConversationChange {
    /// A turn was saved (the conversation is new or moved up the list).
    Saved,
    Deleted,
    /// Every saved conversation was deleted, or an account's were removed.
    Cleared,
}

/// Saved conversations changed; lists refetch. `conversationId` is `None`
/// for `cleared`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ConversationsChanged {
    pub conversation_id: Option<String>,
    pub change: ConversationChange,
}
