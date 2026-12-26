//! The read-only mail overview behind the Now page (now-page.md section 4).
//!
//! Everything here is computed locally from what is already stored: no body
//! is downloaded and nothing leaves the device. Drafts, the outbox, sync
//! problems and per-folder unread counts reach hosts through their own APIs
//! and are not repeated here.
use std::fmt;

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub use self::activity::{DayActivity, OverviewActivity, OverviewContact, TodayActivity};
use super::MailxCore;
use crate::{
    AppError,
    accounts::{
        AccountService,
        messages::{OverviewScope, TopSender, normalized_time},
        validate_uuid,
    },
    mail::{
        AttachmentSummary, BodyState, CategoryUnreadCounts, EmailSummary, EmailUnsubscribe,
        MailAddress,
        action_items::DetectedActionItem,
        verification_code::{self, Detection},
    },
};

/// Newest new messages listed with their counts.
pub const OVERVIEW_LATEST: u32 = 5;
/// How far back a verification code is shown.
pub const OVERVIEW_CODE_MINUTES: i64 = 15;
/// Most verification codes listed.
pub const OVERVIEW_CODES: usize = 3;
/// Most verification-code candidates listed.
pub const OVERVIEW_CODE_CANDIDATES: usize = 5;
/// Most recent messages a code is searched in; bounds the detector work.
const CODE_CANDIDATES: u32 = 50;
/// How far back attachments are listed.
pub const OVERVIEW_ATTACHMENT_DAYS: i64 = 7;
/// Most messages with attachments listed.
pub const OVERVIEW_ATTACHMENTS: u32 = 5;
/// Most senders listed in `newMail.senders` and in `unreadSenders`.
pub const OVERVIEW_SENDERS: u32 = 5;
/// Fewest unread messages that make a sender worth listing in `unreadSenders`.
pub const OVERVIEW_UNREAD_SENDER_MIN: u32 = 3;
/// Most unread main-list messages returned in `focusedUnread`.
pub const OVERVIEW_FOCUSED_UNREAD: u32 = 6;
/// Most awakened snoozed messages returned in `snoozes.awakened`.
pub const OVERVIEW_AWAKENED_SNOOZES: u32 = 5;
/// Most pending calendar events and tasks returned in `actionItems`.
pub const OVERVIEW_ACTION_ITEMS: usize = 6;
/// Most awaiting-reply inbox messages returned in `awaitingReplies`.
pub const OVERVIEW_AWAITING_REPLIES: u32 = 5;
/// Lookback window in days for action items and awaiting-reply candidates.
pub const OVERVIEW_WORKFLOW_DAYS: i64 = 14;
/// Forward window in days for upcoming calendar events in `actionItems`.
pub const OVERVIEW_UPCOMING_EVENT_DAYS: i64 = 7;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailOverviewQuery {
    /// RFC 3339; the last time the user looked at the Now page. `None` asks
    /// for no new-mail section: `newMail` is then empty. The caller decides
    /// what to send on first use (for example the start of today).
    pub since: Option<String>,
    /// RFC 3339; exactly fourteen strictly ascending instants, each the start
    /// of a local day, the last one the start of today and not in the future.
    /// Day `i` runs to the next start, the last day to now. Omitted or `null`
    /// asks for no activity section.
    #[serde(default)]
    #[ts(optional)]
    pub day_starts: Option<Vec<String>>,
    /// Omitted or null includes all accounts. An empty selection includes none.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub account_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailOverview {
    pub new_mail: NewMailOverview,
    /// Starred unread messages, in the Starred view's scope.
    pub starred_unread: u32,
    /// Unread inbox messages from priority senders.
    #[serde(default)]
    #[ts(as = "Option<u32>", optional)]
    pub priority_unread: u32,
    /// Up to six newest unread inbox messages belonging to the Focused Inbox main list.
    #[serde(default)]
    #[ts(as = "Option<Vec<EmailSummary>>", optional)]
    pub focused_unread: Vec<EmailSummary>,
    /// Unread counts of folded non-main-list inbox messages (`notifications`, `newsletters`).
    #[serde(default)]
    #[ts(as = "Option<CategoryUnreadCounts>", optional)]
    pub category_unread: CategoryUnreadCounts,
    /// Dynamic unread counts across all enabled folded inbox categories (built-in and custom).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crate::mail::CategoryUnreadItem>>", optional)]
    pub category_unreads: Vec<crate::mail::CategoryUnreadItem>,
    /// Senders with at least three unread messages in the unified inbox
    /// (locally archived mail left out), most unread first, then the most
    /// recent; at most five.
    pub unread_senders: Vec<OverviewSender>,
    /// Newest first, at most three, from the last fifteen minutes.
    pub verification_codes: Vec<OverviewCode>,
    /// Inbox messages from the same fifteen minutes whose subject looks like
    /// a verification mail but that have no code here yet (no preview, no
    /// downloaded body, or none found). Newest first, at most five. Hosts
    /// hand them to the shared verification-code recognizer, which may
    /// download the body; one counts as a code only once it answers.
    pub code_candidates: Vec<CodeCandidate>,
    /// Newest first, at most five inbox messages from the last seven days.
    pub recent_attachments: Vec<RecentAttachment>,
    /// Awakened snoozed messages awaiting acknowledgement and today's upcoming snooze summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub snoozes: Option<OverviewSnoozes>,
    /// Up to six pending calendar invitations (`.ics`) and extracted action items from recent inbox mail.
    #[serde(default)]
    #[ts(as = "Option<Vec<OverviewActionItem>>", optional)]
    pub action_items: Vec<OverviewActionItem>,
    /// Up to five recent read personal messages addressed directly to the user with no reply yet.
    #[serde(default)]
    #[ts(as = "Option<Vec<AwaitingReplyItem>>", optional)]
    pub awaiting_replies: Vec<AwaitingReplyItem>,
    /// Received, sent and contact statistics of the last two weeks; present
    /// only when the query sent `dayStarts`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub activity: Option<OverviewActivity>,
    /// RFC 3339; the core's clock when the overview was computed. The code
    /// and attachment windows end here, and so does the last activity day.
    pub generated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NewMailOverview {
    pub total: u32,
    /// Only accounts with new mail, ordered by account id.
    pub accounts: Vec<AccountMailCount>,
    /// The newest five, newest first.
    pub latest: Vec<EmailSummary>,
    /// The senders of that new mail by lowercased address, in the scope of
    /// `total`: most messages first, then the most recent, at most five.
    /// Empty without `since`.
    pub senders: Vec<OverviewSender>,
}

/// A sender and how many messages of a group came from them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OverviewSender {
    /// Lowercased.
    pub address: String,
    /// The most recent non-empty display name among the counted messages.
    /// Untrusted text.
    pub name: Option<String>,
    pub count: u32,
    /// Validated `List-Unsubscribe` targets from the newest matching message
    /// that carries them, when available in SQLite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unsubscribe: Option<EmailUnsubscribe>,
    /// Owning account id of a recent matching message (preferring the one that
    /// carries `unsubscribe`), used when opening a `mailto:` unsubscribe draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sample_account_id: Option<String>,
}

impl From<TopSender> for OverviewSender {
    fn from(group: TopSender) -> Self {
        Self {
            address: group.address,
            name: group.name,
            count: group.count,
            unsubscribe: group.unsubscribe,
            sample_account_id: group.sample_account_id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountMailCount {
    pub account_id: String,
    pub count: u32,
}

/// A verification code found in a recent inbox message. Debug output hides
/// the code so it never reaches a log.
#[derive(Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OverviewCode {
    pub email_id: String,
    pub account_id: String,
    pub folder_id: String,
    pub from: MailAddress,
    pub code: String,
    /// RFC 3339.
    pub received_at: String,
    /// The stored body state, so hosts can key the shared verification-code
    /// status (which reads the full body) to the same message version.
    pub body_state: BodyState,
}

/// A recent inbox message that may carry a verification code. The subject is
/// left out: hosts need only the identity, the sender and the body state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CodeCandidate {
    pub email_id: String,
    pub account_id: String,
    pub folder_id: String,
    pub from: MailAddress,
    /// RFC 3339.
    pub received_at: String,
    /// The stored body state, as in [`OverviewCode`].
    pub body_state: BodyState,
}

impl fmt::Debug for OverviewCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OverviewCode")
            .field("email_id", &self.email_id)
            .field("account_id", &self.account_id)
            .field("code", &"[redacted]")
            .field("received_at", &self.received_at)
            .field("body_state", &self.body_state)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecentAttachment {
    pub email: EmailSummary,
    /// Names of the non-inline attachments, known once the body has been
    /// downloaded; empty before that. Untrusted text from the sender.
    pub file_names: Vec<String>,
    /// Metadata of the non-inline attachments (`id`, `filename`, `mimeType`,
    /// `size`), known once the body has been downloaded; empty before that.
    #[serde(default)]
    #[ts(as = "Option<Vec<AttachmentSummary>>", optional)]
    pub attachments: Vec<AttachmentSummary>,
}

/// Awakened snoozed messages, overdue watched sent messages, and upcoming reminder counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OverviewSnoozes {
    pub awakened: Vec<EmailSummary>,
    pub due_today_count: u32,
    pub active_count: u32,
    pub next_due_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<EmailSummary>>", optional)]
    pub overdue_watches: Vec<EmailSummary>,
    #[serde(default)]
    #[ts(as = "Option<u32>", optional)]
    pub active_watch_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_watch_due_at: Option<String>,
}

/// One pending calendar event or extracted task linked to its source inbox message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OverviewActionItem {
    pub email: EmailSummary,
    pub item: DetectedActionItem,
}

/// A read personal inbox message waiting for the user's reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AwaitingReplyItem {
    pub email: EmailSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub draft_id: Option<String>,
}

impl MailxCore {
    /// Which of `addresses` the account has any cached mail from or to
    /// (sender, To, Cc, or a local Sent copy's recipients, Bcc included).
    /// Case-insensitive; the answer is lowercased.
    pub(crate) fn known_correspondents(
        &self,
        account_id: &str,
        addresses: &[String],
    ) -> Result<Vec<String>, AppError> {
        let lowered: Vec<String> = addresses.iter().map(|a| a.to_lowercase()).collect();
        self.read_accounts()?
            .known_correspondents(account_id, &lowered)
    }

    /// The Now page's local statistics. Read-only, bounded and cheap enough
    /// to run after every sync event; the time windows use the core's clock.
    pub fn mail_overview(&self, query: &MailOverviewQuery) -> Result<MailOverview, AppError> {
        let now = Utc::now();
        let (since, day_starts) = validate(query, now)?;
        if let Some(ids) = &query.account_ids {
            for id in ids {
                validate_uuid(id, "accountIds")?;
            }
        }
        let scope = OverviewScope::new(query.account_ids.as_deref())?;
        overview_at(
            &*self.read_accounts()?,
            since.as_deref(),
            day_starts.as_deref(),
            now,
            &scope,
        )
    }
}

/// The normalized `since` and day starts.
type Validated = (Option<String>, Option<Vec<String>>);

fn validate(query: &MailOverviewQuery, now: DateTime<Utc>) -> Result<Validated, AppError> {
    let since = query
        .since
        .as_deref()
        .map(|since| normalized_time(since, "since"))
        .transpose()?;
    let day_starts = query
        .day_starts
        .as_deref()
        .map(|starts| activity::validate_day_starts(starts, now))
        .transpose()?;
    Ok((since, day_starts))
}

fn timestamp(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The overview as of `now`; `since` and `day_starts` are already validated.
pub(crate) fn overview_at(
    service: &AccountService,
    since: Option<&str>,
    day_starts: Option<&[String]>,
    now: DateTime<Utc>,
    scope: &OverviewScope<'_>,
) -> Result<MailOverview, AppError> {
    let new_mail = match since {
        None => NewMailOverview::default(),
        Some(since) => {
            let (counts, latest) = service.overview_new_mail(scope, since, OVERVIEW_LATEST)?;
            NewMailOverview {
                total: counts
                    .iter()
                    .fold(0u32, |sum, (_, count)| sum.saturating_add(*count)),
                accounts: counts
                    .into_iter()
                    .map(|(account_id, count)| AccountMailCount { account_id, count })
                    .collect(),
                latest,
                senders: service
                    .overview_new_senders(scope, since, OVERVIEW_SENDERS)?
                    .into_iter()
                    .map(Into::into)
                    .collect(),
            }
        }
    };
    let code_since = timestamp(now - Duration::minutes(OVERVIEW_CODE_MINUTES));
    let sources = service.overview_code_sources(
        scope,
        &code_since,
        CODE_CANDIDATES,
        verification_code::MAX_TEXT_BYTES,
    )?;
    let mut verification_codes = Vec::new();
    let mut code_candidates = Vec::new();
    for source in sources {
        // Oversized bodies, ambiguous and missing codes and detector errors
        // are all skipped without a trace.
        let found = source.text.as_deref().and_then(|text| {
            match verification_code::detect(&source.subject, text) {
                Ok(Detection::Found { candidate }) => Some(candidate.code),
                _ => None,
            }
        });
        match found {
            Some(code) if verification_codes.len() < OVERVIEW_CODES => {
                verification_codes.push(OverviewCode {
                    email_id: source.email_id,
                    account_id: source.account_id,
                    folder_id: source.folder_id,
                    from: source.from,
                    code,
                    received_at: source.received_at,
                    body_state: source.body_state,
                });
            }
            Some(_) => {}
            None if code_candidates.len() < OVERVIEW_CODE_CANDIDATES
                && verification_code::is_candidate_subject(&source.subject) =>
            {
                code_candidates.push(CodeCandidate {
                    email_id: source.email_id,
                    account_id: source.account_id,
                    folder_id: source.folder_id,
                    from: source.from,
                    received_at: source.received_at,
                    body_state: source.body_state,
                });
            }
            None => {}
        }
    }
    let attachment_since = timestamp(now - Duration::days(OVERVIEW_ATTACHMENT_DAYS));
    let recent_attachments = service
        .overview_attachments(scope, &attachment_since, OVERVIEW_ATTACHMENTS)?
        .into_iter()
        .map(|(email, attachments)| {
            let file_names = attachments
                .iter()
                .filter(|att| !att.filename.is_empty())
                .map(|att| att.filename.clone())
                .collect();
            RecentAttachment {
                email,
                file_names,
                attachments,
            }
        })
        .collect();
    let today_start_dt = day_starts
        .and_then(|starts| starts.last())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| now - Duration::hours(12));
    let today_end_dt = today_start_dt + Duration::days(1);
    let today_end = timestamp(today_end_dt);
    let upcoming_end_dt = today_start_dt + Duration::days(OVERVIEW_UPCOMING_EVENT_DAYS);
    let workflow_since = timestamp(now - Duration::days(OVERVIEW_WORKFLOW_DAYS));

    let snooze_rows = service.overview_snoozes(scope, &today_end, OVERVIEW_AWAKENED_SNOOZES)?;
    let snoozes = if snooze_rows.awakened.is_empty()
        && snooze_rows.active_count == 0
        && snooze_rows.overdue_watches.is_empty()
        && snooze_rows.active_watch_count == 0
    {
        None
    } else {
        Some(OverviewSnoozes {
            awakened: snooze_rows.awakened,
            due_today_count: snooze_rows.due_today_count,
            active_count: snooze_rows.active_count,
            next_due_at: snooze_rows.next_due_at,
            overdue_watches: snooze_rows.overdue_watches,
            active_watch_count: snooze_rows.active_watch_count,
            next_watch_due_at: snooze_rows.next_watch_due_at,
        })
    };
    let action_items = service
        .overview_action_items(
            scope,
            &workflow_since,
            today_start_dt,
            today_end_dt,
            upcoming_end_dt,
            OVERVIEW_ACTION_ITEMS,
        )?
        .into_iter()
        .map(|(email, item)| OverviewActionItem { email, item })
        .collect();
    let awaiting_replies = service
        .overview_awaiting_replies(scope, &workflow_since, OVERVIEW_AWAITING_REPLIES)?
        .into_iter()
        .map(|(email, draft_id)| AwaitingReplyItem { email, draft_id })
        .collect();

    let (category_unread, category_unreads) =
        service.overview_category_unread(scope, &code_since)?;

    Ok(MailOverview {
        new_mail,
        starred_unread: service.overview_starred_unread(scope)?,
        priority_unread: service.overview_priority_unread(scope)?,
        focused_unread: service.overview_focused_unread(
            scope,
            &code_since,
            OVERVIEW_FOCUSED_UNREAD,
        )?,
        category_unread,
        category_unreads,
        unread_senders: service
            .overview_unread_senders(scope, OVERVIEW_UNREAD_SENDER_MIN, OVERVIEW_SENDERS)?
            .into_iter()
            .map(Into::into)
            .collect(),
        verification_codes,
        code_candidates,
        recent_attachments,
        snoozes,
        action_items,
        awaiting_replies,
        activity: day_starts
            .map(|starts| activity::activity_at(service, starts, now, scope))
            .transpose()?,
        generated_at: timestamp(now),
    })
}

mod activity;
#[cfg(test)]
mod tests;
