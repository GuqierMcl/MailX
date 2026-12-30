//! Time-flow reminders (`mail_snooze`, `mail_watch_reply`, `reminders_list`,
//! `reminders_dismiss`) and calendar / action-item tools (`calendar_items_list`,
//! `action_item_set_status`), shared by MCP and the built-in agent.
use std::collections::HashSet;

use chrono::{DateTime, Duration, NaiveDate, SecondsFormat, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::context::{AccountScope, Action, Audience, Principal};
use super::error::{ToolError, ToolErrorCode};
use super::mail::Address;
use super::spec::{Annotations, AudiencePolicy, ToolCall, ToolSpec, Tools};
use super::trusted::{PreviousActionItemStatus, RemindersDismissUndo};
use crate::MailChangeSource;
use crate::mail::action_items::{ActionItemKind, ActionItemSource, ActionItemStatus};
use crate::storage::action_items::CalendarQueryParams;
use crate::storage::reply_watches::{
    ParsedToolReminderId, ToolReminderKindRow, parse_tool_reminder_id,
};

pub const MAX_REMINDER_BATCH: usize = 50;
pub const MAX_ACTION_ITEM_BATCH: usize = 20;
const MAX_ID_CHARS: usize = 128;
const MAX_REMINDER_ID_CHARS: usize = 512;
const MIN_FUTURE_SECONDS: i64 = 60;
const MAX_FUTURE_DAYS: i64 = 366;

fn source(call: &ToolCall<'_>) -> MailChangeSource {
    match call.ctx.principal {
        Principal::BuiltinAgent { .. } => MailChangeSource::Ai,
        Principal::LocalMcp { .. } => MailChangeSource::Mcp,
    }
}

/// Validates a future reminder timestamp for `mail_snooze` / `mail_watch_reply`.
/// Requires an explicit RFC 3339 timezone offset (`Z` or `±HH:MM`), at least
/// 1 minute in the future and at most 366 days ahead.
pub(crate) fn validate_future_rfc3339(raw: &str, field: &str) -> Result<String, ToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(ToolError::invalid(
            field,
            "expected RFC 3339 timestamp with timezone offset",
        ));
    }
    let parsed = DateTime::parse_from_rfc3339(trimmed).map_err(|_| {
        ToolError::invalid(field, "expected RFC 3339 timestamp with timezone offset")
    })?;
    let utc = parsed.with_timezone(&Utc);
    let now = Utc::now();
    if utc < now + Duration::seconds(MIN_FUTURE_SECONDS) {
        return Err(ToolError::invalid(
            field,
            "timestamp must be at least 1 minute in the future",
        ));
    }
    if utc > now + Duration::days(MAX_FUTURE_DAYS) {
        return Err(ToolError::invalid(
            field,
            "timestamp must be within 366 days from now",
        ));
    }
    Ok(utc.to_rfc3339_opts(SecondsFormat::Millis, true))
}

fn validate_filter_date_or_rfc3339(raw: &str, field: &str) -> Result<String, ToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(ToolError::invalid(
            field,
            "expected RFC 3339 timestamp or YYYY-MM-DD date",
        ));
    }
    if trimmed.len() == 10 && NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").is_ok() {
        return Ok(trimmed.to_owned());
    }
    DateTime::parse_from_rfc3339(trimmed)
        .map_err(|_| ToolError::invalid(field, "expected RFC 3339 timestamp or YYYY-MM-DD date"))?;
    Ok(trimmed.to_owned())
}

fn validate_received_after(raw: &str, field: &str) -> Result<String, ToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(ToolError::invalid(
            field,
            "expected RFC 3339 timestamp or YYYY-MM-DD date",
        ));
    }
    if trimmed.len() == 10
        && let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        && let Some(dt) = date.and_hms_opt(0, 0, 0)
    {
        return Ok(dt.and_utc().to_rfc3339_opts(SecondsFormat::Millis, true));
    }
    let parsed = DateTime::parse_from_rfc3339(trimmed)
        .map_err(|_| ToolError::invalid(field, "expected RFC 3339 timestamp or YYYY-MM-DD date"))?;
    Ok(parsed
        .with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Millis, true))
}

fn validate_email_ids(ids: &[String], field: &str) -> Result<(), ToolError> {
    if ids.is_empty() || ids.len() > MAX_REMINDER_BATCH {
        return Err(ToolError::invalid(
            field,
            "between 1 and 50 email ids are required",
        ));
    }
    let mut seen = HashSet::with_capacity(ids.len());
    for id in ids {
        if id.trim().is_empty()
            || id.chars().count() > MAX_ID_CHARS
            || id.chars().any(char::is_control)
            || !seen.insert(id.as_str())
        {
            return Err(ToolError::invalid(field, "invalid or duplicate email id"));
        }
    }
    Ok(())
}

fn scoped_account_list(
    call: &ToolCall<'_>,
    account_id: Option<&str>,
) -> Result<Option<Vec<String>>, ToolError> {
    if let Some(acct_id) = account_id {
        if acct_id.trim().is_empty()
            || acct_id.chars().count() > MAX_ID_CHARS
            || acct_id.chars().any(char::is_control)
        {
            return Err(ToolError::invalid("accountId", "invalid account id"));
        }
        call.require_account(acct_id)?;
        call.note_resource(acct_id);
        return Ok(Some(vec![acct_id.to_owned()]));
    }
    Ok(match &call.ctx.grant.accounts {
        AccountScope::All => None,
        AccountScope::Only(ids) => Some(ids.to_vec()),
    })
}

// ------------------------------------------------------------------ reminders

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ToolReminderKind {
    Snooze,
    WatchReply,
    AwaitingReply,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ToolReminderKindFilter {
    Snooze,
    WatchReply,
    AwaitingReply,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ToolReminderStateFilter {
    Due,
    Upcoming,
    All,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListRemindersInput {
    /// Optional account id from `accounts_list` to narrow results.
    pub account_id: Option<String>,
    /// Filter by reminder kind (`snooze`, `watchReply`, `awaitingReply`, or `all`). Defaults to `all`.
    pub kind: Option<ToolReminderKindFilter>,
    /// Filter by state (`due`, `upcoming`, or `all`). Passive `awaitingReply` items count as `due`. Defaults to `all`.
    pub state: Option<ToolReminderStateFilter>,
    /// Maximum items to return (1..=50, default 50).
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolReminderItem {
    /// Stable reminder id for `reminders_dismiss` (`snooze:...`, `watchReply:...`, or `awaitingReply:<emailId>`).
    pub reminder_id: String,
    pub kind: ToolReminderKind,
    pub is_due: bool,
    /// RFC 3339 timestamp when the reminder fires/fired (or email `receivedAt` for passive `awaitingReply`).
    pub due_at: String,
    pub email_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    pub account_id: String,
    pub account_name: String,
    pub counterpart: Address,
    pub additional_recipients: u32,
    pub subject: String,
    pub message_at: String,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListRemindersOutput {
    pub items: Vec<ToolReminderItem>,
    /// Currently due explicit reminders (`snooze` + `watchReply`) in permitted accounts.
    pub due_count: u32,
    /// Future scheduled explicit reminders (`snooze` + `watchReply`) in permitted accounts.
    pub upcoming_count: u32,
    /// Passive 14-day incoming Inbox emails awaiting your reply (`awaitingReply`) in permitted accounts.
    pub awaiting_reply_count: u32,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnoozeEmailsInput {
    /// One to 50 distinct visible Inbox message ids.
    #[schemars(length(min = 1, max = 50))]
    pub email_ids: Vec<String>,
    /// Future RFC 3339 timestamp with explicit timezone offset (at least 1 minute ahead, at most 366 days).
    /// Omit to cancel snooze and return messages to Inbox immediately.
    pub snoozed_until: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SnoozeEmailsOutput {
    pub processed_count: u32,
    pub changed_count: u32,
    /// Normalized UTC RFC 3339 wake time; omitted when unsnoozed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WatchReplyInput {
    /// One to 50 distinct outgoing / own-sent message ids (`messages.id` or `local-sent:<outboxId>`).
    #[schemars(length(min = 1, max = 50))]
    pub email_ids: Vec<String>,
    /// Future RFC 3339 timestamp with explicit timezone offset (at least 1 minute ahead, at most 366 days).
    /// Omit to cancel watch-for-reply tracking.
    pub due_at: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WatchReplyOutput {
    pub processed_count: u32,
    pub changed_count: u32,
    /// Normalized UTC RFC 3339 follow-up deadline; omitted when canceled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_at: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DismissRemindersInput {
    /// Reminder ids from `reminders_list` (`snooze:...`, `watchReply:...`, or `awaitingReply:<emailId>`).
    pub reminder_ids: Option<Vec<String>>,
    /// Message ids whose due snooze cue, reply watch, or passive awaiting-reply reminder should be dismissed.
    pub email_ids: Option<Vec<String>>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DismissRemindersOutput {
    pub changed_count: u32,
}

// ------------------------------------------------------------ calendar & tasks

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ToolCalendarItemKind {
    Event,
    Task,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ToolCalendarItemKindFilter {
    Event,
    Task,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ToolCalendarItemSource {
    Ics,
    Rule,
    Ai,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ToolActionItemStatus {
    Pending,
    Added,
    Dismissed,
}

impl From<ActionItemStatus> for ToolActionItemStatus {
    fn from(value: ActionItemStatus) -> Self {
        match value {
            ActionItemStatus::Pending => Self::Pending,
            ActionItemStatus::Added => Self::Added,
            ActionItemStatus::Dismissed => Self::Dismissed,
        }
    }
}

impl From<ToolActionItemStatus> for ActionItemStatus {
    fn from(value: ToolActionItemStatus) -> Self {
        match value {
            ToolActionItemStatus::Pending => Self::Pending,
            ToolActionItemStatus::Added => Self::Added,
            ToolActionItemStatus::Dismissed => Self::Dismissed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ToolCalendarItemStatusFilter {
    Pending,
    Added,
    Dismissed,
    All,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListCalendarItemsInput {
    /// Optional single message id to inspect all its L0/L1/L2 events and tasks.
    pub email_id: Option<String>,
    /// Optional account id from `accounts_list` to narrow cross-email results.
    pub account_id: Option<String>,
    /// Filter by item kind (`event`, `task`, or `all`). Defaults to `all`.
    pub kind: Option<ToolCalendarItemKindFilter>,
    /// Filter by MailX local tracking status (`pending`, `added`, `dismissed`, or `all`). Defaults to `pending`.
    pub status: Option<ToolCalendarItemStatusFilter>,
    /// Include past events whose end/start time is earlier than now. Defaults to `false`.
    pub include_past: Option<bool>,
    /// Include locally archived Inbox mail and non-trash/junk/drafts/sent folders. Defaults to `true`.
    pub include_archived: Option<bool>,
    /// Keep only items ending on or after this RFC 3339 timestamp or `YYYY-MM-DD` date.
    pub start_after: Option<String>,
    /// Keep only items starting on or before this RFC 3339 timestamp or `YYYY-MM-DD` date.
    pub start_before: Option<String>,
    /// Cross-email lower bound on message `receivedAt` (RFC 3339 or `YYYY-MM-DD`). Defaults to 30 days ago.
    pub received_after: Option<String>,
    /// Maximum items to return (1..=50, default 30).
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolCalendarItem {
    pub email_id: String,
    pub account_id: String,
    pub email_subject: String,
    pub from: Address,
    pub received_at: String,
    /// Stable item id for `action_item_set_status`.
    pub item_id: String,
    pub kind: ToolCalendarItemKind,
    pub source: ToolCalendarItemSource,
    pub status: ToolActionItemStatus,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_at: Option<String>,
    pub all_day: bool,
    /// True when an `.ics` calendar invite was cancelled via `METHOD:CANCEL` (only returned when `status` is `all`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_text: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListCalendarItemsOutput {
    pub items: Vec<ToolCalendarItem>,
    /// Number of locally cached message bodies scanned for L0 `.ics` / L1 rules in this call.
    pub scanned_bodies: u32,
    /// True when the per-call L0/L1 body scan cap (100 messages) was reached.
    pub body_scan_capped: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionItemTargetInput {
    pub email_id: String,
    /// Stable `itemId` from `calendar_items_list`.
    pub item_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetActionItemStatusInput {
    /// One to 20 `(emailId, itemId)` pairs from `calendar_items_list`.
    #[schemars(length(min = 1, max = 20))]
    pub items: Vec<ActionItemTargetInput>,
    /// Target MailX local tracking status (`pending`, `added`, or `dismissed`).
    /// Updates MailX's local state only; never writes to external or OS calendars.
    pub status: ToolActionItemStatus,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetActionItemStatusOutput {
    pub processed_count: u32,
    pub changed_count: u32,
    pub status: ToolActionItemStatus,
}

// --------------------------------------------------------------- registration

pub(super) fn register(tools: &mut Tools) {
    let list_reminders_spec = ToolSpec::new::<ListRemindersInput, ListRemindersOutput>(
        "reminders_list",
        "List reminders and follow-ups",
        "Lists due and upcoming snoozes, watch-for-reply reminders on your sent mail, and passive awaiting-your-reply Inbox mail.",
        Annotations::READ_ONLY,
    )
    .requires(&[Action::MailRead])
    .visible_to(Audience::BuiltinAgent, AudiencePolicy::BUILTIN_AGENT)
    .visible_to(Audience::Mcp, AudiencePolicy::DEFAULT);
    tools.register(list_reminders_spec, reminders_list);

    let snooze_spec = ToolSpec::new::<SnoozeEmailsInput, SnoozeEmailsOutput>(
        "mail_snooze",
        "Snooze or unsnooze inbox mail",
        "Locally hides 1 to 50 Inbox messages until a future RFC 3339 time with timezone offset, or returns them to Inbox when snoozedUntil is omitted.",
        Annotations::LOCAL_ARCHIVE,
    )
    .requires(&[Action::MailOrganize])
    .visible_to(Audience::BuiltinAgent, AudiencePolicy::BUILTIN_AGENT)
    .visible_to(Audience::Mcp, AudiencePolicy::DEFAULT);
    tools.register(snooze_spec, mail_snooze);

    let watch_spec = ToolSpec::new::<WatchReplyInput, WatchReplyOutput>(
        "mail_watch_reply",
        "Watch sent mail for a reply",
        "Sets or cancels a local follow-up reminder on 1 to 50 of your own sent messages if no reply arrives by dueAt (RFC 3339 with offset; omit dueAt to cancel).",
        Annotations::LOCAL_ARCHIVE,
    )
    .requires(&[Action::MailOrganize])
    .visible_to(Audience::BuiltinAgent, AudiencePolicy::BUILTIN_AGENT)
    .visible_to(Audience::Mcp, AudiencePolicy::DEFAULT);
    tools.register(watch_spec, mail_watch_reply);

    let dismiss_spec = ToolSpec::new::<DismissRemindersInput, DismissRemindersOutput>(
        "reminders_dismiss",
        "Dismiss due reminders",
        "Dismisses awakened snooze cues, reply watches, or passive awaiting-your-reply reminders by reminderIds or emailIds.",
        Annotations::LOCAL_ARCHIVE,
    )
    .requires(&[Action::MailOrganize])
    .visible_to(Audience::BuiltinAgent, AudiencePolicy::BUILTIN_AGENT)
    .visible_to(Audience::Mcp, AudiencePolicy::DEFAULT);
    tools.register(dismiss_spec, reminders_dismiss);

    let calendar_spec = ToolSpec::new::<ListCalendarItemsInput, ListCalendarItemsOutput>(
        "calendar_items_list",
        "List calendar events and tasks from mail",
        "Read-only query across local .ics invites, cached AI extractions, and bounded local date/task detection in MailX.",
        Annotations::READ_ONLY,
    )
    .requires(&[Action::MailRead])
    .visible_to(Audience::BuiltinAgent, AudiencePolicy::BUILTIN_AGENT)
    .visible_to(Audience::Mcp, AudiencePolicy::DEFAULT);
    tools.register(calendar_spec, calendar_items_list);

    let action_status_spec = ToolSpec::new::<SetActionItemStatusInput, SetActionItemStatusOutput>(
        "action_item_set_status",
        "Update local calendar/task item status",
        "Updates MailX's local tracking status (pending, added, dismissed) for 1 to 20 events or tasks; never writes to external system calendars.",
        Annotations::LOCAL_ARCHIVE,
    )
    .requires(&[Action::MailOrganize])
    .visible_to(Audience::BuiltinAgent, AudiencePolicy::BUILTIN_AGENT)
    .visible_to(Audience::Mcp, AudiencePolicy::DEFAULT);
    tools.register(action_status_spec, action_item_set_status);
}

// ------------------------------------------------------------------- handlers

fn reminders_list(
    call: &ToolCall<'_>,
    input: ListRemindersInput,
) -> Result<ListRemindersOutput, ToolError> {
    let scoped_accounts = scoped_account_list(call, input.account_id.as_deref())?;
    let limit = match input.limit {
        Some(0) | Some(51..) => {
            return Err(ToolError::invalid(
                "limit",
                "limit must be between 1 and 50",
            ));
        }
        Some(n) => n as usize,
        None => MAX_REMINDER_BATCH,
    };
    let kind = match input.kind.unwrap_or(ToolReminderKindFilter::All) {
        ToolReminderKindFilter::Snooze => Some(ToolReminderKindRow::Snooze),
        ToolReminderKindFilter::WatchReply => Some(ToolReminderKindRow::WatchReply),
        ToolReminderKindFilter::AwaitingReply => Some(ToolReminderKindRow::AwaitingReply),
        ToolReminderKindFilter::All => None,
    };
    let state_due = match input.state.unwrap_or(ToolReminderStateFilter::All) {
        ToolReminderStateFilter::Due => Some(true),
        ToolReminderStateFilter::Upcoming => Some(false),
        ToolReminderStateFilter::All => None,
    };
    let result =
        call.core
            .list_tool_reminders(scoped_accounts.as_deref(), kind, state_due, limit)?;
    for row in &result.items {
        call.note_resource(&row.account_id);
        call.note_resource(&row.email_id);
    }
    let items = result
        .items
        .into_iter()
        .map(|row| ToolReminderItem {
            reminder_id: row.id,
            kind: match row.kind {
                ToolReminderKindRow::Snooze => ToolReminderKind::Snooze,
                ToolReminderKindRow::WatchReply => ToolReminderKind::WatchReply,
                ToolReminderKindRow::AwaitingReply => ToolReminderKind::AwaitingReply,
            },
            is_due: row.is_due,
            due_at: row.due_at,
            email_id: row.email_id,
            conversation_id: row.conversation_id,
            account_id: row.account_id,
            account_name: row.account_name,
            counterpart: Address::from(row.counterpart),
            additional_recipients: row.additional_recipients,
            subject: row.subject,
            message_at: row.message_at,
        })
        .collect();
    Ok(ListRemindersOutput {
        items,
        due_count: result.due_count,
        upcoming_count: result.upcoming_count,
        awaiting_reply_count: result.awaiting_reply_count,
    })
}

fn mail_snooze(
    call: &ToolCall<'_>,
    input: SnoozeEmailsInput,
) -> Result<SnoozeEmailsOutput, ToolError> {
    validate_email_ids(&input.email_ids, "emailIds")?;
    let normalized_until = input
        .snoozed_until
        .as_deref()
        .map(|raw| validate_future_rfc3339(raw, "snoozedUntil"))
        .transpose()?;
    for id in &input.email_ids {
        call.note_resource(id);
        let mail = call.core.email_summary(id)?;
        call.require_account(&mail.account_id)?;
        call.note_resource(&mail.account_id);
    }
    let outcome = call.core.change_email_snooze(
        &input.email_ids,
        normalized_until.as_deref(),
        source(call),
    )?;
    call.keep_snooze_undo(outcome.undo_token);
    Ok(SnoozeEmailsOutput {
        processed_count: outcome.processed_count,
        changed_count: outcome.changed_count,
        snoozed_until: normalized_until,
    })
}

fn mail_watch_reply(
    call: &ToolCall<'_>,
    input: WatchReplyInput,
) -> Result<WatchReplyOutput, ToolError> {
    validate_email_ids(&input.email_ids, "emailIds")?;
    let normalized_due = input
        .due_at
        .as_deref()
        .map(|raw| validate_future_rfc3339(raw, "dueAt"))
        .transpose()?;
    for id in &input.email_ids {
        call.note_resource(id);
        let (account_id, _) = call.core.watchable_email_account_id(id)?;
        call.require_account(&account_id)?;
        call.note_resource(&account_id);
    }
    let outcome = call.core.change_email_watch_reply_partial(
        &input.email_ids,
        normalized_due.as_deref(),
        false,
        source(call),
    )?;
    call.keep_watch_reply_undo(outcome.undo_token);
    Ok(WatchReplyOutput {
        processed_count: outcome.processed_count,
        changed_count: outcome.changed_count,
        due_at: normalized_due,
    })
}

fn reminders_dismiss(
    call: &ToolCall<'_>,
    input: DismissRemindersInput,
) -> Result<DismissRemindersOutput, ToolError> {
    let reminder_ids = input.reminder_ids.unwrap_or_default();
    let email_ids = input.email_ids.unwrap_or_default();
    let total = reminder_ids.len().saturating_add(email_ids.len());
    if total == 0 || total > MAX_REMINDER_BATCH {
        return Err(ToolError::invalid(
            "input",
            "between 1 and 50 reminderIds/emailIds are required",
        ));
    }

    let mut seen_reminders = HashSet::with_capacity(reminder_ids.len());
    for id in &reminder_ids {
        if id.trim().is_empty()
            || id.chars().count() > MAX_REMINDER_ID_CHARS
            || id.chars().any(char::is_control)
            || !seen_reminders.insert(id.as_str())
        {
            return Err(ToolError::invalid(
                "reminderIds",
                "invalid or duplicate reminder id",
            ));
        }
        let parsed = parse_tool_reminder_id(id)
            .ok_or_else(|| ToolError::invalid("reminderIds", "invalid reminder id format"))?;
        match parsed {
            ParsedToolReminderId::Snooze { account_id, .. }
            | ParsedToolReminderId::WatchReply { account_id, .. } => {
                call.require_account(account_id)?;
                call.note_resource(account_id);
            }
            ParsedToolReminderId::AwaitingReply { email_id } => {
                let (account_id, _) = call.core.watchable_email_account_id(email_id)?;
                call.require_account(&account_id)?;
                call.note_resource(&account_id);
                call.note_resource(email_id);
            }
        }
    }

    if !email_ids.is_empty() {
        validate_email_ids(&email_ids, "emailIds")?;
        for id in &email_ids {
            let (account_id, _) = call.core.watchable_email_account_id(id)?;
            call.require_account(&account_id)?;
            call.note_resource(&account_id);
            call.note_resource(id);
        }
    }

    let outcome = call
        .core
        .dismiss_reminders_with_undo(&reminder_ids, &email_ids, source(call))?;
    if outcome.snooze_undo_token.is_some()
        || outcome.watch_reply_undo_token.is_some()
        || !outcome.awaiting_reply_email_ids.is_empty()
    {
        call.keep_reminders_dismiss_undo(RemindersDismissUndo {
            snooze_token: outcome.snooze_undo_token,
            watch_reply_token: outcome.watch_reply_undo_token,
            awaiting_reply_email_ids: outcome.awaiting_reply_email_ids,
            affected_email_ids: outcome.email_ids,
        });
    }
    Ok(DismissRemindersOutput {
        changed_count: outcome.changed_count,
    })
}

fn calendar_items_list(
    call: &ToolCall<'_>,
    input: ListCalendarItemsInput,
) -> Result<ListCalendarItemsOutput, ToolError> {
    let scoped_accounts = scoped_account_list(call, input.account_id.as_deref())?;
    let email_id = match input.email_id.as_deref() {
        Some(raw) => {
            if raw.trim().is_empty()
                || raw.chars().count() > MAX_ID_CHARS
                || raw.chars().any(char::is_control)
            {
                return Err(ToolError::invalid("emailId", "invalid email id"));
            }
            call.note_resource(raw);
            Some(raw.to_owned())
        }
        None => None,
    };
    let limit = match input.limit {
        Some(0) | Some(51..) => {
            return Err(ToolError::invalid(
                "limit",
                "limit must be between 1 and 50",
            ));
        }
        Some(n) => n as usize,
        None => 30,
    };
    let start_after = input
        .start_after
        .as_deref()
        .map(|raw| validate_filter_date_or_rfc3339(raw, "startAfter"))
        .transpose()?;
    let start_before = input
        .start_before
        .as_deref()
        .map(|raw| validate_filter_date_or_rfc3339(raw, "startBefore"))
        .transpose()?;
    let received_after = input
        .received_after
        .as_deref()
        .map(|raw| validate_received_after(raw, "receivedAfter"))
        .transpose()?;

    let kind = match input.kind.unwrap_or(ToolCalendarItemKindFilter::All) {
        ToolCalendarItemKindFilter::Event => Some(ActionItemKind::Event),
        ToolCalendarItemKindFilter::Task => Some(ActionItemKind::Task),
        ToolCalendarItemKindFilter::All => None,
    };
    let status = match input
        .status
        .unwrap_or(ToolCalendarItemStatusFilter::Pending)
    {
        ToolCalendarItemStatusFilter::Pending => Some(ActionItemStatus::Pending),
        ToolCalendarItemStatusFilter::Added => Some(ActionItemStatus::Added),
        ToolCalendarItemStatusFilter::Dismissed => Some(ActionItemStatus::Dismissed),
        ToolCalendarItemStatusFilter::All => None,
    };

    let outcome = call.core.query_calendar_items(&CalendarQueryParams {
        email_id,
        account_ids: scoped_accounts,
        kind,
        status,
        include_past: input.include_past.unwrap_or(false),
        include_archived: input.include_archived.unwrap_or(true),
        start_after,
        start_before,
        received_after,
        limit,
    })?;

    for entry in &outcome.items {
        call.note_resource(&entry.account_id);
        call.note_resource(&entry.email_id);
    }

    let items = outcome
        .items
        .into_iter()
        .map(|entry| ToolCalendarItem {
            email_id: entry.email_id,
            account_id: entry.account_id,
            email_subject: entry.email_subject,
            from: Address::from(entry.from),
            received_at: entry.received_at,
            item_id: entry.item.id,
            kind: match entry.item.kind {
                ActionItemKind::Event => ToolCalendarItemKind::Event,
                ActionItemKind::Task => ToolCalendarItemKind::Task,
            },
            source: match entry.item.source {
                ActionItemSource::Ics => ToolCalendarItemSource::Ics,
                ActionItemSource::Rule => ToolCalendarItemSource::Rule,
                ActionItemSource::Ai => ToolCalendarItemSource::Ai,
            },
            status: entry.item.status.into(),
            title: entry.item.title,
            start_at: entry.item.start_at,
            end_at: entry.item.end_at,
            all_day: entry.item.all_day,
            cancelled: entry.item.cancelled,
            location: entry.item.location,
            url: entry.item.url,
            notes: entry.item.notes,
            matched_text: entry.item.matched_text,
        })
        .collect();

    Ok(ListCalendarItemsOutput {
        items,
        scanned_bodies: outcome.scanned_bodies,
        body_scan_capped: outcome.body_scan_capped,
    })
}

fn action_item_set_status(
    call: &ToolCall<'_>,
    input: SetActionItemStatusInput,
) -> Result<SetActionItemStatusOutput, ToolError> {
    if input.items.is_empty() || input.items.len() > MAX_ACTION_ITEM_BATCH {
        return Err(ToolError::invalid(
            "items",
            "between 1 and 20 items are required",
        ));
    }
    let mut pairs: Vec<(String, String)> = Vec::with_capacity(input.items.len());
    let mut seen: HashSet<(&str, &str)> = HashSet::with_capacity(input.items.len());
    let mut checked_emails: HashSet<String> = HashSet::new();
    let mut account_ids: Vec<String> = Vec::new();
    for target in &input.items {
        if target.email_id.trim().is_empty()
            || target.email_id.chars().count() > MAX_ID_CHARS
            || target.email_id.chars().any(char::is_control)
        {
            return Err(ToolError::invalid("items", "invalid emailId"));
        }
        if target.item_id.trim().is_empty()
            || target.item_id.len() > MAX_ID_CHARS
            || target.item_id.chars().any(char::is_control)
        {
            return Err(ToolError::invalid("items", "invalid itemId"));
        }
        if !seen.insert((target.email_id.as_str(), target.item_id.as_str())) {
            continue;
        }
        if checked_emails.insert(target.email_id.clone()) {
            let mail = call.core.email_summary(&target.email_id)?;
            call.require_account(&mail.account_id)?;
            call.note_resource(&mail.account_id);
            call.note_resource(&target.email_id);
            if !account_ids.contains(&mail.account_id) {
                account_ids.push(mail.account_id);
            }
        }
        pairs.push((target.email_id.clone(), target.item_id.clone()));
    }
    if pairs.is_empty() {
        return Err(ToolError::new(ToolErrorCode::InvalidInput));
    }

    let target_status: ActionItemStatus = input.status.into();
    let (processed_count, changed_count, restores) = call
        .core
        .set_action_items_status_with_restores(&pairs, target_status, account_ids, source(call))?;
    if !restores.is_empty() {
        call.keep_action_item_restores(
            restores
                .into_iter()
                .map(|r| PreviousActionItemStatus {
                    email_id: r.email_id,
                    item_id: r.item_id,
                    status: r.status,
                })
                .collect(),
        );
    }
    Ok(SetActionItemStatusOutput {
        processed_count,
        changed_count,
        status: input.status,
    })
}
