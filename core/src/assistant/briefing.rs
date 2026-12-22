//! On-demand structured Now briefing: formats local overview metadata into a
//! bounded `<briefing_facts>` prompt with exact email IDs for `mailx://email/<id>`
//! citations. Never includes message bodies, attachment contents, verification
//! codes, or accounts excluded from the assistant.
use std::fmt::Write as _;

use chrono::{DateTime, Utc};

use crate::{MailOverview, Occasion, mail::action_items::ActionItemKind};

use super::summary::{
    MAX_SENDER_CHARS, MAX_SUBJECT_CHARS, clip,
    moment::{self, Moment},
};

/// Maximum output tokens for a Now briefing (covers thinking models too).
pub(crate) const BRIEFING_OUTPUT_CAP: u32 = 4096;
const MAX_WHEN_CHARS: usize = 40;

fn sender_label(name: Option<&str>, address: &str) -> String {
    let raw = name
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(address);
    clip(raw, MAX_SENDER_CHARS)
}

pub(crate) fn build_input(
    overview: &MailOverview,
    hidden: &[String],
    since: Option<&str>,
    occasion: Option<Occasion>,
) -> String {
    let visible = |account_id: &str| !hidden.iter().any(|id| id == account_id);
    let mut text = String::from("<briefing_facts>\n");
    let moment = overview
        .activity
        .as_ref()
        .and_then(|activity| activity.days.last())
        .and_then(|today| Moment::derive(&today.start, &overview.generated_at));
    if let Some(moment) = &moment {
        let _ = writeln!(text, "{}", moment.fact());
    }
    if let Some(occasion) = occasion {
        let _ = writeln!(text, "{}", moment::occasion_fact(occasion));
    }
    if let Some(since) = since {
        let away = DateTime::parse_from_rfc3339(since)
            .ok()
            .zip(DateTime::parse_from_rfc3339(&overview.generated_at).ok())
            .map(|(s, n)| n.with_timezone(&Utc) - s.with_timezone(&Utc));
        if let Some(gap) = away {
            let _ = writeln!(text, "The user last looked {}", moment::ago(gap));
        }
        let new_total: u32 = overview
            .new_mail
            .accounts
            .iter()
            .filter(|count| visible(&count.account_id))
            .map(|count| count.count)
            .sum();
        let _ = writeln!(text, "New mail since the user last looked: {new_total}");
    }
    if let Some(snoozes) = &overview.snoozes {
        let awakened: Vec<_> = snoozes
            .awakened
            .iter()
            .filter(|mail| visible(&mail.account_id))
            .collect();
        if !awakened.is_empty() {
            text.push_str("Awakened snoozed reminders (untrusted text):\n");
            for mail in awakened {
                let _ = writeln!(
                    text,
                    "- id=\"{}\" from=\"{}\" subject=\"{}\"",
                    mail.id,
                    sender_label(mail.from.name.as_deref(), &mail.from.address),
                    clip(&mail.subject, MAX_SUBJECT_CHARS),
                );
            }
        }
        if hidden.is_empty() && snoozes.active_count > 0 {
            let _ = writeln!(
                text,
                "Upcoming snoozes: {} total ({} due today)",
                snoozes.active_count, snoozes.due_today_count,
            );
        }
    }
    let actions: Vec<_> = overview
        .action_items
        .iter()
        .filter(|entry| visible(&entry.email.account_id))
        .collect();
    if !actions.is_empty() {
        text.push_str("Pending calendar events and tasks (untrusted text):\n");
        for entry in actions {
            let kind = match entry.item.kind {
                ActionItemKind::Event => "event",
                ActionItemKind::Task => "task",
            };
            let when = clip(
                entry.item.start_at.as_deref().unwrap_or("unscheduled"),
                MAX_WHEN_CHARS,
            );
            let _ = writeln!(
                text,
                "- kind={kind} when=\"{when}\" title=\"{}\" id=\"{}\" from=\"{}\" subject=\"{}\"",
                clip(&entry.item.title, MAX_SUBJECT_CHARS),
                entry.email.id,
                sender_label(entry.email.from.name.as_deref(), &entry.email.from.address),
                clip(&entry.email.subject, MAX_SUBJECT_CHARS),
            );
        }
    }
    let replies: Vec<_> = overview
        .awaiting_replies
        .iter()
        .filter(|entry| visible(&entry.email.account_id))
        .collect();
    if !replies.is_empty() {
        text.push_str("Read personal messages awaiting a reply (untrusted text):\n");
        for entry in replies {
            let draft_note = if entry.draft_id.is_some() {
                " has_reply_draft=true"
            } else {
                ""
            };
            let _ = writeln!(
                text,
                "- id=\"{}\" from=\"{}\" subject=\"{}\"{draft_note}",
                entry.email.id,
                sender_label(entry.email.from.name.as_deref(), &entry.email.from.address),
                clip(&entry.email.subject, MAX_SUBJECT_CHARS),
            );
        }
    }
    let focused: Vec<_> = overview
        .focused_unread
        .iter()
        .filter(|mail| visible(&mail.account_id))
        .collect();
    if !focused.is_empty() {
        text.push_str("Focused unread inbox mail (untrusted text):\n");
        for mail in focused {
            let priority = if mail.is_priority {
                " priority=true"
            } else {
                ""
            };
            let _ = writeln!(
                text,
                "- id=\"{}\" from=\"{}\" subject=\"{}\"{priority}",
                mail.id,
                sender_label(mail.from.name.as_deref(), &mail.from.address),
                clip(&mail.subject, MAX_SUBJECT_CHARS),
            );
        }
    } else {
        let latest: Vec<_> = overview
            .new_mail
            .latest
            .iter()
            .filter(|mail| visible(&mail.account_id))
            .collect();
        if !latest.is_empty() {
            text.push_str("Newest mail (untrusted text):\n");
            for mail in latest {
                let _ = writeln!(
                    text,
                    "- id=\"{}\" from=\"{}\" subject=\"{}\"",
                    mail.id,
                    sender_label(mail.from.name.as_deref(), &mail.from.address),
                    clip(&mail.subject, MAX_SUBJECT_CHARS),
                );
            }
        }
    }
    let attachments: Vec<_> = overview
        .recent_attachments
        .iter()
        .filter(|item| visible(&item.email.account_id))
        .collect();
    if !attachments.is_empty() {
        let _ = writeln!(
            text,
            "Inbox messages with attachments in the last 7 days (up to 5 listed): {}",
            attachments.len()
        );
    }
    if hidden.is_empty() {
        if overview.priority_unread > 0 {
            let _ = writeln!(
                text,
                "Priority unread messages: {}",
                overview.priority_unread
            );
        }
        if overview.starred_unread > 0 {
            let _ = writeln!(text, "Starred unread messages: {}", overview.starred_unread);
        }
        if !overview.unread_senders.is_empty() {
            let top = &overview.unread_senders[0];
            let _ = writeln!(
                text,
                "Top unread sender for cleanup (untrusted text): \"{}\" ({} unread)",
                sender_label(top.name.as_deref(), &top.address),
                top.count,
            );
        }
        if let Some(activity) = &overview.activity {
            let _ = writeln!(
                text,
                "Today: {} received ({} unread); last 7 days: {} received, {} sent",
                activity.today.received,
                activity.today.unread,
                activity.received_last_week,
                activity.sent_last_week,
            );
        }
    }
    text.push_str("</briefing_facts>");
    text
}
