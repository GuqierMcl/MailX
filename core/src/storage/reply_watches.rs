//! Local-only "Watch for Reply" follow-up state and unified reminder queries.
//!
//! Mirroring `message_snoozes` and `message_tags`, each watch is keyed by
//! `(account_id, mailbox_source_id, archive_key)` where `archive_key` is
//! `'m:' || Message-ID` (or `'o:' || outbox_id` / `'i:' || message_id` when no
//! Message-ID header exists). This lets a watch attached at compose/send time
//! survive `outbox` -> `local-sent:` -> server `Sent` reconciliation and
//! `UIDVALIDITY` resets seamlessly.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};

use super::Storage;
use super::archives::{ArchiveEffects, ArchiveKey, MAX_ARCHIVE_BATCH};
use super::messages::OverviewScope;
use super::snoozes::SnoozeEntry;
use crate::error::{AppError, ErrorCode};
use crate::mail::{
    AccountReminderCounts, LOCAL_SENT_PREFIX, MailAddress, ReminderItem, ReminderKind,
    RemindersSnapshot,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredReplyWatch {
    pub(crate) watched_at: String,
    pub(crate) due_at: Option<String>,
    pub(crate) overdue_at: Option<String>,
    pub(crate) notified_at: Option<String>,
    pub(crate) reminder_dismissed: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct ReplyWatchEntry {
    pub(crate) key: ArchiveKey,
    pub(crate) before: Option<StoredReplyWatch>,
    pub(crate) after: Option<StoredReplyWatch>,
}

#[derive(Clone, Debug)]
pub(crate) struct ReplyWatchChange {
    pub(crate) processed_count: u32,
    pub(crate) skipped_ids: Vec<String>,
    pub(crate) touched_keys: BTreeSet<ArchiveKey>,
    pub(crate) entries: Vec<ReplyWatchEntry>,
    pub(crate) effects: ArchiveEffects,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReplyWatchLookup {
    pub(crate) due_at: Option<String>,
    pub(crate) overdue_at: Option<String>,
    pub(crate) reminder_dismissed: bool,
}

pub(crate) fn reminder_id(kind: ReminderKind, account_id: &str, archive_key: &str) -> String {
    let prefix = match kind {
        ReminderKind::Snooze => "snooze",
        ReminderKind::WatchReply => "watchReply",
    };
    format!("{prefix}:{account_id}:{archive_key}")
}

pub(crate) fn parse_reminder_id(id: &str) -> Option<(ReminderKind, &str, &str)> {
    let (kind, rest) = if let Some(rest) = id.strip_prefix("snooze:") {
        (ReminderKind::Snooze, rest)
    } else if let Some(rest) = id.strip_prefix("watchReply:") {
        (ReminderKind::WatchReply, rest)
    } else {
        return None;
    };
    let (account_id, archive_key) = rest.split_once(':')?;
    if account_id.is_empty() || archive_key.is_empty() {
        return None;
    }
    Some((kind, account_id, archive_key))
}

pub(crate) enum ParsedToolReminderId<'a> {
    Snooze {
        account_id: &'a str,
        archive_key: &'a str,
    },
    WatchReply {
        account_id: &'a str,
        archive_key: &'a str,
    },
    AwaitingReply {
        email_id: &'a str,
    },
}

pub(crate) fn parse_tool_reminder_id(id: &str) -> Option<ParsedToolReminderId<'_>> {
    if let Some(email_id) = id.strip_prefix("awaitingReply:") {
        if email_id.is_empty() || email_id.len() > 128 {
            return None;
        }
        return Some(ParsedToolReminderId::AwaitingReply { email_id });
    }
    let (kind, account_id, archive_key) = parse_reminder_id(id)?;
    match kind {
        ReminderKind::Snooze => Some(ParsedToolReminderId::Snooze {
            account_id,
            archive_key,
        }),
        ReminderKind::WatchReply => Some(ParsedToolReminderId::WatchReply {
            account_id,
            archive_key,
        }),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolReminderKindRow {
    Snooze,
    WatchReply,
    AwaitingReply,
}

#[derive(Clone, Debug)]
pub(crate) struct ToolReminderRow {
    pub(crate) id: String,
    pub(crate) kind: ToolReminderKindRow,
    pub(crate) is_due: bool,
    pub(crate) due_at: String,
    pub(crate) email_id: String,
    pub(crate) conversation_id: Option<String>,
    pub(crate) account_id: String,
    pub(crate) account_name: String,
    pub(crate) counterpart: MailAddress,
    pub(crate) additional_recipients: u32,
    pub(crate) subject: String,
    pub(crate) message_at: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ToolRemindersResult {
    pub(crate) items: Vec<ToolReminderRow>,
    pub(crate) due_count: u32,
    pub(crate) upcoming_count: u32,
    pub(crate) awaiting_reply_count: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DismissRemindersCapture {
    pub(crate) changed_count: u32,
    pub(crate) effects: ArchiveEffects,
    pub(crate) touched_snooze_keys: BTreeSet<ArchiveKey>,
    pub(crate) snooze_entries: Vec<SnoozeEntry>,
    pub(crate) touched_watch_keys: BTreeSet<ArchiveKey>,
    pub(crate) watch_entries: Vec<ReplyWatchEntry>,
    pub(crate) awaiting_reply_email_ids: Vec<String>,
}

fn parse_primary_recipient(json: &str) -> (MailAddress, u32) {
    if let Ok(addresses) = serde_json::from_str::<Vec<MailAddress>>(json)
        && let Some(first) = addresses.first()
    {
        let extra = addresses.len().saturating_sub(1) as u32;
        return (first.clone(), extra);
    }
    if let Ok(strings) = serde_json::from_str::<Vec<String>>(json)
        && let Some(first) = strings.first()
    {
        let extra = strings.len().saturating_sub(1) as u32;
        return (
            MailAddress {
                name: None,
                address: first.clone(),
            },
            extra,
        );
    }
    (
        MailAddress {
            name: None,
            address: String::new(),
        },
        0,
    )
}

fn extract_message_id_tokens(header: Option<&str>) -> Vec<String> {
    let Some(raw) = header else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some(start) = rest.find('<') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            break;
        };
        let token = after[..end].trim();
        if !token.is_empty() {
            out.push(token.to_owned());
        }
        rest = &after[end + 1..];
    }
    if out.is_empty() {
        for part in raw.split_whitespace() {
            let trimmed = part.trim_matches(|c| c == '<' || c == '>' || c == ',' || c == ';');
            if trimmed.contains('@') {
                out.push(trimmed.to_owned());
            }
        }
    }
    out
}

/// Resolves a watchable outgoing message id (`local-sent:<outbox_id>` or a
/// synced Sent / own-sent `messages.id`) into its canonical `(account_id, source_id, key)`.
pub(super) fn watchable_key(
    tx: &Transaction<'_>,
    email_id: &str,
) -> Result<Option<ArchiveKey>, AppError> {
    if let Some(outbox_id) = email_id.strip_prefix(LOCAL_SENT_PREFIX) {
        let mut stmt = tx.prepare_cached(
            "SELECT o.account_id, a.mailbox_source_id,
                    CASE WHEN trim(o.message_id, '<>') <> ''
                         THEN 'm:' || trim(o.message_id, '<>')
                         ELSE 'o:' || o.id END
             FROM outbox o
             JOIN accounts a ON a.id = o.account_id
             WHERE o.id = ?1 AND o.state IN ('queued', 'sending', 'accepted')",
        )?;
        return stmt
            .query_row([outbox_id], |r| {
                Ok(ArchiveKey {
                    account_id: r.get(0)?,
                    source_id: r.get(1)?,
                    key: r.get(2)?,
                })
            })
            .optional()
            .map_err(AppError::from);
    }
    let mut stmt = tx.prepare_cached(
        "SELECT m.account_id, m.mailbox_source_id,
                CASE WHEN COALESCE(m.message_id_header, '') <> ''
                     THEN 'm:' || m.message_id_header ELSE 'i:' || m.id END
         FROM messages m
         JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
              AND f.mailbox_source_id = m.mailbox_source_id
         WHERE m.id = ?1 AND m.remote_state = 'present' AND f.selectable = 1
           AND f.role NOT IN ('drafts', 'trash', 'junk')
           AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
           AND (
               f.role = 'sent'
               OR lower(m.from_address) = lower(a.email_address)
               OR EXISTS (
                   SELECT 1 FROM sender_identities si
                   WHERE si.account_id = m.account_id
                     AND lower(si.address) = lower(m.from_address)
               )
           )",
    )?;
    stmt.query_row([email_id], |r| {
        Ok(ArchiveKey {
            account_id: r.get(0)?,
            source_id: r.get(1)?,
            key: r.get(2)?,
        })
    })
    .optional()
    .map_err(AppError::from)
}

pub(super) fn stored(
    tx: &Transaction<'_>,
    key: &ArchiveKey,
) -> Result<Option<StoredReplyWatch>, AppError> {
    let mut stmt = tx.prepare_cached(
        "SELECT watched_at, due_at, overdue_at, notified_at, reminder_dismissed
         FROM message_reply_watches
         WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
    )?;
    Ok(stmt
        .query_row(params![key.account_id, key.source_id, key.key], |r| {
            Ok(StoredReplyWatch {
                watched_at: r.get(0)?,
                due_at: r.get(1)?,
                overdue_at: r.get(2)?,
                notified_at: r.get(3)?,
                reminder_dismissed: r.get::<_, i64>(4)? != 0,
            })
        })
        .optional()?)
}

pub(super) fn write_watch(
    tx: &Transaction<'_>,
    key: &ArchiveKey,
    value: Option<&StoredReplyWatch>,
) -> Result<(), AppError> {
    if let Some(value) = value {
        tx.prepare_cached(
            "INSERT INTO message_reply_watches
                (account_id, mailbox_source_id, archive_key, watched_at, due_at, overdue_at, notified_at, reminder_dismissed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(account_id, mailbox_source_id, archive_key) DO UPDATE SET
                watched_at = excluded.watched_at,
                due_at = excluded.due_at,
                overdue_at = excluded.overdue_at,
                notified_at = excluded.notified_at,
                reminder_dismissed = excluded.reminder_dismissed",
        )?
        .execute(params![
            key.account_id,
            key.source_id,
            key.key,
            value.watched_at,
            value.due_at,
            value.overdue_at,
            value.notified_at,
            i64::from(value.reminder_dismissed),
        ])?;
    } else {
        tx.prepare_cached(
            "DELETE FROM message_reply_watches
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
        )?
        .execute(params![key.account_id, key.source_id, key.key])?;
    }
    Ok(())
}

/// Inserts or updates a watch when queueing an outgoing send in `outbox`.
pub(super) fn upsert_for_outbox_in_tx(
    tx: &Transaction<'_>,
    account_id: &str,
    message_id: &str,
    outbox_id: &str,
    watched_at: &str,
    due_at: &str,
) -> Result<(), AppError> {
    let source_id: Option<String> = tx
        .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
        .query_row([account_id], |r| r.get(0))
        .optional()?;
    let Some(source_id) = source_id else {
        return Ok(());
    };
    let trimmed = message_id.trim_matches(|c| c == '<' || c == '>').trim();
    let archive_key = if !trimmed.is_empty() {
        format!("m:{trimmed}")
    } else {
        format!("o:{outbox_id}")
    };
    let key = ArchiveKey {
        account_id: account_id.to_owned(),
        source_id,
        key: archive_key,
    };
    write_watch(
        tx,
        &key,
        Some(&StoredReplyWatch {
            watched_at: watched_at.to_owned(),
            due_at: Some(due_at.to_owned()),
            overdue_at: None,
            notified_at: None,
            reminder_dismissed: false,
        }),
    )
}

/// Removes an outbox item's reply watch when canceled/failed/removed and no
/// present server message shares its Message-ID key.
pub(super) fn clear_orphaned_for_outbox(
    tx: &Transaction<'_>,
    account_id: &str,
    message_id: &str,
    outbox_id: &str,
) -> Result<(), AppError> {
    let source_id: Option<String> = tx
        .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
        .query_row([account_id], |r| r.get(0))
        .optional()?;
    let Some(source_id) = source_id else {
        return Ok(());
    };
    let trimmed = message_id.trim_matches(|c| c == '<' || c == '>').trim();
    if !trimmed.is_empty() {
        let has_server_copy: bool = tx
            .prepare_cached(
                "SELECT EXISTS (
                    SELECT 1 FROM messages m
                    JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                         AND f.mailbox_source_id = m.mailbox_source_id
                    WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                      AND m.message_id_header = ?3
                      AND m.remote_state = 'present' AND f.selectable = 1
                      AND f.role NOT IN ('drafts', 'trash', 'junk')
                      AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                )",
            )?
            .query_row(params![account_id, source_id, trimmed], |r| r.get(0))?;
        if !has_server_copy {
            tx.prepare_cached(
                "DELETE FROM message_reply_watches
                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
            )?
            .execute(params![account_id, source_id, format!("m:{trimmed}")])?;
        }
    } else {
        tx.prepare_cached(
            "DELETE FROM message_reply_watches
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
        )?
        .execute(params![account_id, source_id, format!("o:{outbox_id}")])?;
    }
    Ok(())
}

/// Clears a message's reply watch when no remaining present copy (server or
/// accepted local Sent copy) shares its key.
pub(super) fn clear_orphaned_for_message(
    tx: &Transaction<'_>,
    message_id: &str,
) -> Result<(), AppError> {
    let key: Option<(String, String, Option<String>)> = tx
        .prepare_cached(
            "SELECT account_id, mailbox_source_id, message_id_header FROM messages WHERE id = ?1",
        )?
        .query_row([message_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    let Some((account_id, source_id, header)) = key else {
        return Ok(());
    };
    let header_non_empty = header.as_deref().filter(|h| !h.is_empty());
    let archive_key = match header_non_empty {
        Some(h) => format!("m:{h}"),
        None => format!("i:{message_id}"),
    };
    let still_present: bool = if let Some(h) = header_non_empty {
        tx.prepare_cached(
            "SELECT EXISTS (
                SELECT 1 FROM messages m
                JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                     AND f.mailbox_source_id = m.mailbox_source_id
                WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                  AND m.message_id_header = ?3
                  AND m.remote_state = 'present' AND f.selectable = 1
                  AND f.role NOT IN ('drafts', 'trash', 'junk')
                  AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
             ) OR EXISTS (
                SELECT 1 FROM outbox o
                WHERE o.account_id = ?1 AND o.state IN ('queued', 'sending', 'accepted')
                  AND o.server_copy_message_id IS NULL
                  AND trim(o.message_id, '<>') = ?3
             )",
        )?
        .query_row(params![account_id, source_id, h], |r| r.get(0))?
    } else {
        tx.prepare_cached(
            "SELECT EXISTS (
                SELECT 1 FROM messages m
                JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                     AND f.mailbox_source_id = m.mailbox_source_id
                WHERE m.id = ?1 AND m.account_id = ?2 AND m.mailbox_source_id = ?3
                  AND COALESCE(m.message_id_header, '') = ''
                  AND m.remote_state = 'present' AND f.selectable = 1
                  AND f.role NOT IN ('drafts', 'trash', 'junk')
                  AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
             )",
        )?
        .query_row(params![message_id, account_id, source_id], |r| r.get(0))?
    };
    if !still_present {
        tx.prepare_cached(
            "DELETE FROM message_reply_watches
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
        )?
        .execute(params![account_id, source_id, archive_key])?;
    }
    Ok(())
}

/// Auto-resolves active or overdue reply watches when a newer non-self message
/// arrives in the same conversation or references the watched Message-ID via
/// `In-Reply-To` / `References`.
pub(super) fn resolve_on_incoming_reply(
    tx: &Transaction<'_>,
    account_id: &str,
    conversation_id: &str,
    new_message_id: &str,
    new_received_at: &str,
) -> Result<usize, AppError> {
    let has_watches: bool = tx
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM message_reply_watches WHERE account_id = ?1)",
        )?
        .query_row([account_id], |r| r.get(0))?;
    if !has_watches {
        return Ok(0);
    }

    let incoming: Option<(String, Option<String>, Option<String>)> = tx
        .prepare_cached(
            "SELECT m.from_address, m.in_reply_to, m.references_header
             FROM messages m
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                  AND f.mailbox_source_id = m.mailbox_source_id
             WHERE m.id = ?1 AND m.account_id = ?2
               AND m.remote_state = 'present' AND f.selectable = 1
               AND f.role NOT IN ('junk', 'trash', 'drafts', 'sent')
               AND lower(m.from_address) <> lower(a.email_address)
               AND NOT EXISTS (
                   SELECT 1 FROM sender_identities si
                   WHERE si.account_id = m.account_id
                     AND lower(si.address) = lower(m.from_address)
               )",
        )?
        .query_row(params![new_message_id, account_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let Some((_from, in_reply_to, references_header)) = incoming else {
        return Ok(0);
    };

    let mut deleted = tx
        .prepare_cached(
            "DELETE FROM message_reply_watches
             WHERE account_id = ?1 AND watched_at <= ?4
               AND (
                   (mailbox_source_id, archive_key) IN (
                       SELECT m.mailbox_source_id,
                              CASE WHEN COALESCE(m.message_id_header, '') <> ''
                                   THEN 'm:' || m.message_id_header ELSE 'i:' || m.id END
                       FROM messages m
                       JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                       WHERE m.account_id = ?1 AND m.conversation_id = ?2 AND m.id <> ?3
                   )
                   OR (mailbox_source_id, archive_key) IN (
                       SELECT a.mailbox_source_id,
                              CASE WHEN trim(o.message_id, '<>') <> ''
                                   THEN 'm:' || trim(o.message_id, '<>') ELSE 'o:' || o.id END
                       FROM outbox o
                       JOIN accounts a ON a.id = o.account_id
                       WHERE o.account_id = ?1 AND o.conversation_id = ?2
                   )
               )",
        )?
        .execute(params![
            account_id,
            conversation_id,
            new_message_id,
            new_received_at
        ])?;

    let mut ref_keys = HashSet::new();
    for token in extract_message_id_tokens(in_reply_to.as_deref()) {
        ref_keys.insert(format!("m:{token}"));
    }
    for token in extract_message_id_tokens(references_header.as_deref()) {
        ref_keys.insert(format!("m:{token}"));
    }
    if !ref_keys.is_empty() {
        let mut stmt = tx.prepare_cached(
            "DELETE FROM message_reply_watches
             WHERE account_id = ?1 AND archive_key = ?2 AND watched_at <= ?3",
        )?;
        for key in ref_keys {
            deleted += stmt.execute(params![account_id, key, new_received_at])?;
        }
    }
    Ok(deleted)
}

/// Auto-closes pending snooze reminders on replied-to inbox messages and overdue
/// reply watches on the same thread when the user sends a reply/follow-up.
/// Returns `true` when at least one snooze or watch reminder was resolved.
pub(super) fn resolve_on_user_reply_in_tx(
    tx: &rusqlite::Connection,
    account_id: &str,
    new_message_id: &str,
    conversation_id: Option<&str>,
    in_reply_to: Option<&str>,
    references_header: Option<&str>,
) -> Result<bool, AppError> {
    let trimmed_new = new_message_id.trim_matches(|c| c == '<' || c == '>').trim();
    let new_key = format!("m:{trimmed_new}");
    let mut changed = 0usize;

    if let Some(cid) = conversation_id.filter(|s| !s.is_empty()) {
        // Acknowledge any awakened snooze reminders on this conversation.
        changed += tx
            .prepare_cached(
                "UPDATE message_snoozes SET reminder_dismissed = 1
                 WHERE account_id = ?1 AND snoozed_until IS NULL AND reminder_dismissed = 0
                   AND (mailbox_source_id, archive_key) IN (
                       SELECT m.mailbox_source_id,
                              CASE WHEN COALESCE(m.message_id_header, '') <> ''
                                   THEN 'm:' || m.message_id_header ELSE 'i:' || m.id END
                       FROM messages m
                       JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                       WHERE m.account_id = ?1 AND m.conversation_id = ?2
                   )",
            )?
            .execute(params![account_id, cid])?;

        // Clear any overdue reply watches on earlier messages in this conversation.
        changed += tx
            .prepare_cached(
                "DELETE FROM message_reply_watches
                 WHERE account_id = ?1 AND due_at IS NULL AND overdue_at IS NOT NULL
                   AND archive_key <> ?3
                   AND (
                       (mailbox_source_id, archive_key) IN (
                           SELECT m.mailbox_source_id,
                                  CASE WHEN COALESCE(m.message_id_header, '') <> ''
                                       THEN 'm:' || m.message_id_header ELSE 'i:' || m.id END
                           FROM messages m
                           JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                           WHERE m.account_id = ?1 AND m.conversation_id = ?2
                       )
                       OR (mailbox_source_id, archive_key) IN (
                           SELECT a.mailbox_source_id,
                                  CASE WHEN trim(o.message_id, '<>') <> ''
                                       THEN 'm:' || trim(o.message_id, '<>') ELSE 'o:' || o.id END
                           FROM outbox o
                           JOIN accounts a ON a.id = o.account_id
                           WHERE o.account_id = ?1 AND o.conversation_id = ?2
                       )
                   )",
            )?
            .execute(params![account_id, cid, new_key])?;
    }

    let mut ref_keys = HashSet::new();
    for token in extract_message_id_tokens(in_reply_to) {
        ref_keys.insert(format!("m:{token}"));
    }
    for token in extract_message_id_tokens(references_header) {
        ref_keys.insert(format!("m:{token}"));
    }
    for key in ref_keys {
        if key == new_key {
            continue;
        }
        changed += tx
            .prepare_cached(
                "UPDATE message_snoozes SET reminder_dismissed = 1
                 WHERE account_id = ?1 AND archive_key = ?2
                   AND snoozed_until IS NULL AND reminder_dismissed = 0",
            )?
            .execute(params![account_id, key])?;
        changed += tx
            .prepare_cached(
                "DELETE FROM message_reply_watches
                 WHERE account_id = ?1 AND archive_key = ?2
                   AND due_at IS NULL AND overdue_at IS NOT NULL",
            )?
            .execute(params![account_id, key])?;
    }
    Ok(changed > 0)
}

fn collect_watch_effects(
    tx: &Transaction<'_>,
    key: &ArchiveKey,
    effects: &mut ArchiveEffects,
) -> Result<(), AppError> {
    if !effects.account_ids.contains(&key.account_id) {
        effects.account_ids.push(key.account_id.clone());
    }
    let mut found = 0u32;
    if let Some(header) = key.key.strip_prefix("m:") {
        if !header.is_empty() {
            let mut stmt = tx.prepare_cached(
                "SELECT m.id
                 FROM messages m
                 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                      AND f.mailbox_source_id = m.mailbox_source_id
                 WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                   AND m.message_id_header = ?3
                   AND m.remote_state = 'present' AND f.selectable = 1
                   AND f.role NOT IN ('drafts', 'trash', 'junk')
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                 ORDER BY m.id LIMIT 20",
            )?;
            let ids = stmt
                .query_map(params![key.account_id, key.source_id, header], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<Result<Vec<_>, _>>()?;
            for id in ids {
                found = found.saturating_add(1);
                if effects.email_ids.len() < 500 && !effects.email_ids.contains(&id) {
                    effects.email_ids.push(id);
                }
            }
            let mut outbox_stmt = tx.prepare_cached(
                "SELECT 'local-sent:' || o.id
                 FROM outbox o
                 WHERE o.account_id = ?1 AND o.state IN ('queued', 'sending', 'accepted')
                   AND o.server_copy_message_id IS NULL
                   AND trim(o.message_id, '<>') = ?2
                 ORDER BY o.id LIMIT 10",
            )?;
            let local_ids = outbox_stmt
                .query_map(params![key.account_id, header], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for id in local_ids {
                found = found.saturating_add(1);
                if effects.email_ids.len() < 500 && !effects.email_ids.contains(&id) {
                    effects.email_ids.push(id);
                }
            }
        }
    } else if let Some(msg_id) = key.key.strip_prefix("i:") {
        found = 1;
        let id = msg_id.to_owned();
        if effects.email_ids.len() < 500 && !effects.email_ids.contains(&id) {
            effects.email_ids.push(id);
        }
    } else if let Some(outbox_id) = key.key.strip_prefix("o:") {
        found = 1;
        let id = format!("{LOCAL_SENT_PREFIX}{outbox_id}");
        if effects.email_ids.len() < 500 && !effects.email_ids.contains(&id) {
            effects.email_ids.push(id);
        }
    }
    effects.changed_count = effects.changed_count.saturating_add(found.max(1));
    Ok(())
}

fn account_display_names(db: &rusqlite::Connection) -> Result<HashMap<String, String>, AppError> {
    let mut stmt = db.prepare_cached("SELECT id, display_name, email_address FROM accounts")?;
    let rows = stmt
        .query_map([], |r| {
            let id: String = r.get(0)?;
            let display_name: String = r.get(1)?;
            let email: String = r.get(2)?;
            let label = if display_name.trim().is_empty() {
                email
            } else {
                display_name
            };
            Ok((id, label))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows.into_iter().collect())
}

fn resolve_snooze_reminder_item(
    db: &rusqlite::Connection,
    account_names: &HashMap<String, String>,
    account_id: &str,
    source_id: &str,
    archive_key: &str,
    due_at: &str,
    is_due: bool,
) -> Result<Option<ReminderItem>, AppError> {
    type SnoozeMessageRow = (
        String,
        Option<String>,
        Option<String>,
        String,
        String,
        String,
        bool,
    );
    let row: Option<SnoozeMessageRow> = if let Some(header) = archive_key.strip_prefix("m:") {
        if header.is_empty() {
            return Ok(None);
        }
        db.prepare_cached(
            "SELECT m.id, m.conversation_id, m.from_name, m.from_address, m.subject, m.received_at, m.is_read
             FROM messages m
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                  AND f.mailbox_source_id = m.mailbox_source_id
             WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
               AND m.message_id_header = ?3
               AND m.remote_state = 'present' AND f.selectable = 1 AND f.role = 'inbox'
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
               AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
               AND NOT EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)
             ORDER BY m.received_at DESC, m.id DESC
             LIMIT 1",
        )?
        .query_row(params![account_id, source_id, header], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, bool>(6)?,
            ))
        })
        .optional()?
    } else if let Some(msg_id) = archive_key.strip_prefix("i:") {
        db.prepare_cached(
            "SELECT m.id, m.conversation_id, m.from_name, m.from_address, m.subject, m.received_at, m.is_read
             FROM messages m
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                  AND f.mailbox_source_id = m.mailbox_source_id
             WHERE m.id = ?3 AND m.account_id = ?1 AND m.mailbox_source_id = ?2
               AND COALESCE(m.message_id_header, '') = ''
               AND m.remote_state = 'present' AND f.selectable = 1 AND f.role = 'inbox'
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
               AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
               AND NOT EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)",
        )?
        .query_row(params![account_id, source_id, msg_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, bool>(6)?,
            ))
        })
        .optional()?
    } else {
        None
    };

    let Some((email_id, conversation_id, from_name, from_address, subject, message_at, is_read)) =
        row
    else {
        return Ok(None);
    };
    Ok(Some(ReminderItem {
        id: reminder_id(ReminderKind::Snooze, account_id, archive_key),
        kind: ReminderKind::Snooze,
        account_id: account_id.to_owned(),
        account_name: account_names.get(account_id).cloned().unwrap_or_default(),
        email_id,
        conversation_id,
        counterpart: MailAddress {
            name: from_name,
            address: from_address,
        },
        additional_recipients: 0,
        subject,
        message_at,
        due_at: due_at.to_owned(),
        is_due,
        is_read,
    }))
}

fn resolve_watch_reminder_item(
    db: &rusqlite::Connection,
    account_names: &HashMap<String, String>,
    account_id: &str,
    source_id: &str,
    archive_key: &str,
    due_at: &str,
    is_due: bool,
) -> Result<Option<ReminderItem>, AppError> {
    // Prefer a synced server copy (Sent folder first), then fall back to an accepted local Sent copy.
    let server_row = if let Some(header) = archive_key.strip_prefix("m:") {
        if header.is_empty() {
            None
        } else {
            db.prepare_cached(
                "SELECT m.id, m.conversation_id, m.to_addresses, m.subject, COALESCE(m.sent_at, m.received_at)
                 FROM messages m
                 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                      AND f.mailbox_source_id = m.mailbox_source_id
                 WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                   AND m.message_id_header = ?3
                   AND m.remote_state = 'present' AND f.selectable = 1
                   AND f.role NOT IN ('drafts', 'trash', 'junk')
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                 ORDER BY CASE WHEN f.role = 'sent' THEN 0 ELSE 1 END, m.received_at DESC, m.id DESC
                 LIMIT 1",
            )?
            .query_row(params![account_id, source_id, header], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .optional()?
        }
    } else if let Some(msg_id) = archive_key.strip_prefix("i:") {
        db.prepare_cached(
            "SELECT m.id, m.conversation_id, m.to_addresses, m.subject, COALESCE(m.sent_at, m.received_at)
             FROM messages m
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                  AND f.mailbox_source_id = m.mailbox_source_id
             WHERE m.id = ?3 AND m.account_id = ?1 AND m.mailbox_source_id = ?2
               AND COALESCE(m.message_id_header, '') = ''
               AND m.remote_state = 'present' AND f.selectable = 1
               AND f.role NOT IN ('drafts', 'trash', 'junk')
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)",
        )?
        .query_row(params![account_id, source_id, msg_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .optional()?
    } else {
        None
    };

    let resolved = if let Some(row) = server_row {
        Some(row)
    } else if let Some(header) = archive_key.strip_prefix("m:") {
        if header.is_empty() {
            None
        } else {
            db.prepare_cached(
                "SELECT 'local-sent:' || o.id, o.conversation_id, o.recipients_preview, o.subject,
                        COALESCE(o.accepted_at, o.created_at)
                 FROM outbox o
                 JOIN accounts a ON a.id = o.account_id
                 WHERE o.account_id = ?1 AND a.mailbox_source_id = ?2
                   AND o.state = 'accepted' AND o.server_copy_message_id IS NULL
                   AND o.deleted_locally_at IS NULL AND o.snapshot_released_at IS NULL
                   AND o.snapshot_hash IS NOT NULL
                   AND trim(o.message_id, '<>') = ?3
                 ORDER BY o.created_at DESC, o.id DESC
                 LIMIT 1",
            )?
            .query_row(params![account_id, source_id, header], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .optional()?
        }
    } else if let Some(outbox_id) = archive_key.strip_prefix("o:") {
        db.prepare_cached(
            "SELECT 'local-sent:' || o.id, o.conversation_id, o.recipients_preview, o.subject,
                    COALESCE(o.accepted_at, o.created_at)
             FROM outbox o
             JOIN accounts a ON a.id = o.account_id
             WHERE o.id = ?3 AND o.account_id = ?1 AND a.mailbox_source_id = ?2
               AND o.state = 'accepted' AND o.server_copy_message_id IS NULL
               AND o.deleted_locally_at IS NULL AND o.snapshot_released_at IS NULL
               AND o.snapshot_hash IS NOT NULL",
        )?
        .query_row(params![account_id, source_id, outbox_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .optional()?
    } else {
        None
    };

    let Some((email_id, conversation_id, recipients_json, subject, message_at)) = resolved else {
        return Ok(None);
    };
    let (counterpart, additional_recipients) = parse_primary_recipient(&recipients_json);
    Ok(Some(ReminderItem {
        id: reminder_id(ReminderKind::WatchReply, account_id, archive_key),
        kind: ReminderKind::WatchReply,
        account_id: account_id.to_owned(),
        account_name: account_names.get(account_id).cloned().unwrap_or_default(),
        email_id,
        conversation_id,
        counterpart,
        additional_recipients,
        subject,
        message_at,
        due_at: due_at.to_owned(),
        is_due,
        is_read: true,
    }))
}

/// `(due_items_to_notify, changed_account_ids, changed_email_ids)`.
pub(crate) type WakeRemindersOutcome = (Vec<ReminderItem>, Vec<String>, Vec<String>);

type SnapshotRow = (String, String, String, Option<String>, Option<String>, bool);

impl Storage {
    pub(crate) fn has_any_reply_watches(&self) -> Result<bool, AppError> {
        Ok(self
            .db
            .prepare_cached("SELECT EXISTS (SELECT 1 FROM message_reply_watches)")?
            .query_row([], |r| r.get(0))?)
    }

    pub(crate) fn has_overdue_reply_watches(&self) -> Result<bool, AppError> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT EXISTS (
                    SELECT 1 FROM message_reply_watches
                    WHERE due_at IS NULL AND overdue_at IS NOT NULL AND reminder_dismissed = 0
                )",
            )?
            .query_row([], |r| r.get(0))?)
    }

    pub(crate) fn lookup_reply_watches_for_ids(
        &self,
        normal_ids: &[String],
        local_outbox_ids: &[String],
    ) -> Result<HashMap<String, ReplyWatchLookup>, AppError> {
        if (normal_ids.is_empty() && local_outbox_ids.is_empty())
            || !self.has_any_reply_watches()?
        {
            return Ok(HashMap::new());
        }
        let mut map = HashMap::new();
        if !normal_ids.is_empty() {
            let encoded = super::encode(&normal_ids)?;
            let mut stmt = self.db.prepare_cached(
                "SELECT m.id, w.due_at, w.overdue_at, w.reminder_dismissed
                 FROM messages m
                 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                      AND f.mailbox_source_id = m.mailbox_source_id
                 JOIN message_reply_watches w
                   ON w.account_id = m.account_id
                  AND w.mailbox_source_id = m.mailbox_source_id
                  AND w.archive_key = CASE WHEN COALESCE(m.message_id_header, '') <> ''
                                           THEN 'm:' || m.message_id_header ELSE 'i:' || m.id END
                 WHERE m.id IN (SELECT value FROM json_each(?1))
                   AND m.remote_state = 'present' AND f.selectable = 1
                   AND f.role NOT IN ('drafts', 'trash', 'junk')
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)",
            )?;
            let rows = stmt.query_map([encoded], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    ReplyWatchLookup {
                        due_at: row.get(1)?,
                        overdue_at: row.get(2)?,
                        reminder_dismissed: row.get::<_, i64>(3)? != 0,
                    },
                ))
            })?;
            for entry in rows {
                let (id, info) = entry?;
                map.insert(id, info);
            }
        }
        if !local_outbox_ids.is_empty() {
            let encoded = super::encode(&local_outbox_ids)?;
            let mut stmt = self.db.prepare_cached(
                "SELECT 'local-sent:' || o.id, w.due_at, w.overdue_at, w.reminder_dismissed
                 FROM outbox o
                 JOIN accounts a ON a.id = o.account_id
                 JOIN message_reply_watches w
                   ON w.account_id = o.account_id
                  AND w.mailbox_source_id = a.mailbox_source_id
                  AND w.archive_key = CASE WHEN trim(o.message_id, '<>') <> ''
                                           THEN 'm:' || trim(o.message_id, '<>') ELSE 'o:' || o.id END
                 WHERE o.id IN (SELECT value FROM json_each(?1))
                   AND o.state IN ('queued', 'sending', 'accepted')",
            )?;
            let rows = stmt.query_map([encoded], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    ReplyWatchLookup {
                        due_at: row.get(1)?,
                        overdue_at: row.get(2)?,
                        reminder_dismissed: row.get::<_, i64>(3)? != 0,
                    },
                ))
            })?;
            for entry in rows {
                let (id, info) = entry?;
                map.insert(id, info);
            }
        }
        Ok(map)
    }

    /// Sets (`due_at = Some(...)`) or clears (`None`) Watch-for-Reply on one or
    /// more sent/own-sent messages (`messages.id` or `local-sent:<outbox_id>`).
    pub(crate) fn change_reply_watch(
        &mut self,
        email_ids: &[String],
        due_at: Option<&str>,
        partial: bool,
        now: &str,
    ) -> Result<ReplyWatchChange, AppError> {
        let mut seen: HashSet<&str> = HashSet::with_capacity(email_ids.len());
        let mut ids: Vec<&str> = Vec::with_capacity(email_ids.len());
        for id in email_ids {
            if seen.insert(id.as_str()) {
                ids.push(id);
            }
        }
        if ids.is_empty() || ids.len() > MAX_ARCHIVE_BATCH {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let tx = self.db.transaction()?;
        let mut keys = BTreeSet::new();
        let mut skipped_ids = Vec::new();
        for id in &ids {
            match watchable_key(&tx, id)? {
                Some(key) => {
                    keys.insert(key);
                }
                None if partial => skipped_ids.push((*id).to_owned()),
                None => return Err(AppError::new(ErrorCode::NotFound)),
            }
        }
        if keys.is_empty() {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let mut change = ReplyWatchChange {
            processed_count: (ids.len() - skipped_ids.len()) as u32,
            skipped_ids,
            touched_keys: keys,
            entries: Vec::new(),
            effects: ArchiveEffects::default(),
        };
        for key in &change.touched_keys {
            let before = stored(&tx, key)?;
            let after = due_at.map(|until| StoredReplyWatch {
                watched_at: before
                    .as_ref()
                    .map(|w| w.watched_at.clone())
                    .unwrap_or_else(|| now.to_owned()),
                due_at: Some(until.to_owned()),
                overdue_at: None,
                notified_at: None,
                reminder_dismissed: false,
            });
            if before.is_none() && after.is_none() {
                continue;
            }
            if before.as_ref().and_then(|w| w.due_at.as_deref()) == due_at
                && before.as_ref().is_some_and(|w| w.overdue_at.is_none())
            {
                continue;
            }
            collect_watch_effects(&tx, key, &mut change.effects)?;
            write_watch(&tx, key, after.as_ref())?;
            change.entries.push(ReplyWatchEntry {
                key: key.clone(),
                before,
                after,
            });
        }
        tx.commit()?;
        Ok(change)
    }

    pub(crate) fn restore_reply_watch(
        &mut self,
        entries: &[ReplyWatchEntry],
    ) -> Result<ArchiveEffects, AppError> {
        let tx = self.db.transaction()?;
        let mut effects = ArchiveEffects::default();
        for entry in entries {
            let current_source: Option<String> = tx
                .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
                .query_row([&entry.key.account_id], |r| r.get(0))
                .optional()?;
            if current_source.as_deref() != Some(entry.key.source_id.as_str()) {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            if stored(&tx, &entry.key)? != entry.after {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            collect_watch_effects(&tx, &entry.key, &mut effects)?;
            write_watch(&tx, &entry.key, entry.before.as_ref())?;
        }
        tx.commit()?;
        Ok(effects)
    }

    /// Transitions due snoozes and due sent reply watches, then collects all
    /// un-notified due reminders (`notified_at IS NULL`) and stamps `notified_at = now`
    /// atomically so offline/shutdown catch-up fires reliably once.
    pub(crate) fn wake_and_collect_due_reminders(
        &mut self,
        now: &str,
    ) -> Result<WakeRemindersOutcome, AppError> {
        let tx = self.db.transaction()?;
        // 1. Transition due snoozes in the same transaction (sets awakened_at = now, notified_at = NULL).
        let _awakened_snoozes = super::snoozes::wake_due_snoozes_in_tx(&tx, now)?;
        let account_names = account_display_names(&tx)?;

        // 2. Transition due reply watches whose email has actually been sent
        //    (present in `messages` OR `outbox.state = 'accepted'`).
        let due_watches: Vec<(String, String, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT w.account_id, w.mailbox_source_id, w.archive_key
                 FROM message_reply_watches w
                 JOIN accounts a ON a.id = w.account_id AND a.mailbox_source_id = w.mailbox_source_id
                 WHERE w.due_at IS NOT NULL AND w.due_at <= ?1
                 ORDER BY w.due_at ASC, w.archive_key ASC",
            )?;
            stmt.query_map([now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut state_accounts = BTreeSet::new();
        let mut state_emails = Vec::new();
        for (account_id, source_id, archive_key) in &due_watches {
            let sent = resolve_watch_reminder_item(
                &tx,
                &account_names,
                account_id,
                source_id,
                archive_key,
                now,
                true,
            )?;
            if let Some(item) = sent {
                tx.prepare_cached(
                    "UPDATE message_reply_watches
                     SET due_at = NULL, overdue_at = ?4, notified_at = NULL, reminder_dismissed = 0
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3
                       AND due_at IS NOT NULL AND due_at <= ?4",
                )?
                .execute(params![account_id, source_id, archive_key, now])?;
                state_accounts.insert(account_id.clone());
                if state_emails.len() < 500 && !state_emails.contains(&item.email_id) {
                    state_emails.push(item.email_id);
                }
            } else {
                // Keep watches attached to still-pending/failed outbox sends (they will wake
                // immediately via `outbox.on_accepted`), but clean up truly orphaned watches
                // whose Sent message was expunged or local snapshot was removed.
                let has_pending_outbox: bool = if let Some(header) = archive_key.strip_prefix("m:")
                {
                    !header.is_empty()
                        && tx
                            .prepare_cached(
                                "SELECT EXISTS (
                                     SELECT 1 FROM outbox o
                                     WHERE o.account_id = ?1
                                       AND o.message_id IN (?2, '<' || ?2 || '>')
                                       AND o.state IN ('queued', 'sending', 'failed', 'unknown')
                                 )",
                            )?
                            .query_row(params![account_id, header], |r| r.get(0))?
                } else if let Some(outbox_id) = archive_key.strip_prefix("o:") {
                    tx.prepare_cached(
                        "SELECT EXISTS (
                             SELECT 1 FROM outbox o
                             WHERE o.account_id = ?1 AND o.id = ?2
                               AND o.state IN ('queued', 'sending', 'failed', 'unknown')
                         )",
                    )?
                    .query_row(params![account_id, outbox_id], |r| r.get(0))?
                } else {
                    false
                };
                if !has_pending_outbox {
                    tx.prepare_cached(
                        "DELETE FROM message_reply_watches
                         WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
                    )?
                    .execute(params![account_id, source_id, archive_key])?;
                }
            }
        }

        // 3. Collect all un-notified due snoozes & reply watches, and stamp `notified_at = now`.
        let mut due_items = Vec::new();

        let unnotified_snoozes: Vec<(String, String, String, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT s.account_id, s.mailbox_source_id, s.archive_key, s.awakened_at
                 FROM message_snoozes s
                 JOIN accounts a ON a.id = s.account_id AND a.mailbox_source_id = s.mailbox_source_id
                 WHERE s.snoozed_until IS NULL AND s.awakened_at IS NOT NULL
                   AND s.reminder_dismissed = 0 AND s.notified_at IS NULL
                 ORDER BY s.awakened_at DESC, s.archive_key ASC",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for (account_id, source_id, archive_key, awakened_at) in unnotified_snoozes {
            tx.prepare_cached(
                "UPDATE message_snoozes SET notified_at = ?4
                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
            )?
            .execute(params![account_id, source_id, archive_key, now])?;
            state_accounts.insert(account_id.clone());
            if let Some(item) = resolve_snooze_reminder_item(
                &tx,
                &account_names,
                &account_id,
                &source_id,
                &archive_key,
                &awakened_at,
                true,
            )? {
                if state_emails.len() < 500 && !state_emails.contains(&item.email_id) {
                    state_emails.push(item.email_id.clone());
                }
                due_items.push(item);
            }
        }

        let unnotified_watches: Vec<(String, String, String, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT w.account_id, w.mailbox_source_id, w.archive_key, w.overdue_at
                 FROM message_reply_watches w
                 JOIN accounts a ON a.id = w.account_id AND a.mailbox_source_id = w.mailbox_source_id
                 WHERE w.due_at IS NULL AND w.overdue_at IS NOT NULL
                   AND w.reminder_dismissed = 0 AND w.notified_at IS NULL
                 ORDER BY w.overdue_at DESC, w.archive_key ASC",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for (account_id, source_id, archive_key, overdue_at) in unnotified_watches {
            tx.prepare_cached(
                "UPDATE message_reply_watches SET notified_at = ?4
                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
            )?
            .execute(params![account_id, source_id, archive_key, now])?;
            state_accounts.insert(account_id.clone());
            if let Some(item) = resolve_watch_reminder_item(
                &tx,
                &account_names,
                &account_id,
                &source_id,
                &archive_key,
                &overdue_at,
                true,
            )? {
                if state_emails.len() < 500 && !state_emails.contains(&item.email_id) {
                    state_emails.push(item.email_id.clone());
                }
                due_items.push(item);
            }
        }

        tx.commit()?;
        due_items.sort_by(|a, b| b.due_at.cmp(&a.due_at).then_with(|| a.id.cmp(&b.id)));
        Ok((
            due_items,
            state_accounts.into_iter().collect(),
            state_emails,
        ))
    }

    /// Fast pure-read check used by `SnoozeManager` on `ReadServicePool` to avoid
    /// acquiring the primary writer mutex when no snooze or reply watch is due
    /// or awaiting notification.
    pub(crate) fn has_due_reminders(&self, now: &str) -> Result<bool, AppError> {
        let snooze_due: bool = self
            .db
            .prepare_cached(
                "SELECT EXISTS (
                     SELECT 1
                     FROM message_snoozes s
                     WHERE (s.snoozed_until IS NOT NULL AND s.snoozed_until <= ?1)
                        OR (s.snoozed_until IS NULL AND s.awakened_at IS NOT NULL
                            AND s.reminder_dismissed = 0 AND s.notified_at IS NULL
                            AND EXISTS (
                                SELECT 1 FROM accounts a
                                WHERE a.id = s.account_id
                                  AND a.mailbox_source_id = s.mailbox_source_id
                            ))
                 )",
            )?
            .query_row([now], |r| r.get(0))?;
        if snooze_due {
            return Ok(true);
        }
        let watch_due: bool = self
            .db
            .prepare_cached(
                "SELECT EXISTS (
                     SELECT 1
                     FROM message_reply_watches w
                     JOIN accounts a ON a.id = w.account_id AND a.mailbox_source_id = w.mailbox_source_id
                     WHERE (w.due_at IS NOT NULL AND w.due_at <= ?1)
                        OR (w.due_at IS NULL AND w.overdue_at IS NOT NULL
                            AND w.reminder_dismissed = 0 AND w.notified_at IS NULL)
                 )",
            )?
            .query_row([now], |r| r.get(0))?;
        Ok(watch_due)
    }

    /// Earliest upcoming scheduled reminder timestamp strictly after `now` across snoozes and reply watches.
    ///
    /// Filtering `> now` prevents hot-spinning on unresolvable/unsent rows (`due_at <= now` left
    /// intact for queued/failed outbox items; late acceptance wakes `SnoozeManager` immediately).
    pub(crate) fn next_reminder_due(&self, now: &str) -> Result<Option<String>, AppError> {
        let snooze_due: Option<String> = self
            .db
            .prepare_cached(
                "SELECT MIN(s.snoozed_until)
                 FROM message_snoozes s
                 JOIN accounts a ON a.id = s.account_id AND a.mailbox_source_id = s.mailbox_source_id
                 WHERE s.snoozed_until IS NOT NULL AND s.snoozed_until > ?1",
            )?
            .query_row([now], |r| r.get(0))?;
        let watch_due: Option<String> = self
            .db
            .prepare_cached(
                "SELECT MIN(w.due_at)
                 FROM message_reply_watches w
                 JOIN accounts a ON a.id = w.account_id AND a.mailbox_source_id = w.mailbox_source_id
                 WHERE w.due_at IS NOT NULL AND w.due_at > ?1",
            )?
            .query_row([now], |r| r.get(0))?;
        Ok(match (snooze_due, watch_due) {
            (Some(a), Some(b)) => Some(if a <= b { a } else { b }),
            (a, b) => a.or(b),
        })
    }

    /// Authoritative snapshot of currently due reminders and upcoming counts.
    pub(crate) fn reminders_snapshot(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<RemindersSnapshot, AppError> {
        if !self.has_any_snoozes()? && !self.has_any_reply_watches()? {
            return Ok(RemindersSnapshot::default());
        }
        let scope_set: Option<HashSet<&str>> =
            account_ids.map(|ids| ids.iter().map(String::as_str).collect());
        let account_names = account_display_names(&self.db)?;
        let mut due = Vec::new();
        let mut per_account: BTreeMap<String, (u32, u32)> = BTreeMap::new();

        // Snoozes (due + upcoming)
        let snooze_rows: Vec<SnapshotRow> = {
            let mut stmt = self.db.prepare_cached(
                "SELECT s.account_id, s.mailbox_source_id, s.archive_key,
                        s.snoozed_until, s.awakened_at, s.reminder_dismissed
                 FROM message_snoozes s
                 JOIN accounts a ON a.id = s.account_id AND a.mailbox_source_id = s.mailbox_source_id
                 WHERE s.snoozed_until IS NOT NULL
                    OR (s.snoozed_until IS NULL AND s.awakened_at IS NOT NULL AND s.reminder_dismissed = 0)",
            )?;
            stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get::<_, i64>(5)? != 0,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        for (account_id, source_id, archive_key, snoozed_until, awakened_at, dismissed) in
            snooze_rows
        {
            if let Some(allowed) = &scope_set
                && !allowed.contains(account_id.as_str())
            {
                continue;
            }
            if let Some(until) = snoozed_until {
                if resolve_snooze_reminder_item(
                    &self.db,
                    &account_names,
                    &account_id,
                    &source_id,
                    &archive_key,
                    &until,
                    false,
                )?
                .is_some()
                {
                    let entry = per_account.entry(account_id).or_default();
                    entry.1 = entry.1.saturating_add(1);
                }
            } else if !dismissed
                && let Some(awakened) = awakened_at
                && let Some(item) = resolve_snooze_reminder_item(
                    &self.db,
                    &account_names,
                    &account_id,
                    &source_id,
                    &archive_key,
                    &awakened,
                    true,
                )?
            {
                let entry = per_account.entry(account_id).or_default();
                entry.0 = entry.0.saturating_add(1);
                due.push(item);
            }
        }

        // Reply watches (due + upcoming)
        let watch_rows: Vec<SnapshotRow> = {
            let mut stmt = self.db.prepare_cached(
                "SELECT w.account_id, w.mailbox_source_id, w.archive_key,
                        w.due_at, w.overdue_at, w.reminder_dismissed
                 FROM message_reply_watches w
                 JOIN accounts a ON a.id = w.account_id AND a.mailbox_source_id = w.mailbox_source_id
                 WHERE w.due_at IS NOT NULL
                    OR (w.due_at IS NULL AND w.overdue_at IS NOT NULL AND w.reminder_dismissed = 0)",
            )?;
            stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get::<_, i64>(5)? != 0,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        for (account_id, source_id, archive_key, watch_due, overdue_at, dismissed) in watch_rows {
            if let Some(allowed) = &scope_set
                && !allowed.contains(account_id.as_str())
            {
                continue;
            }
            if let Some(until) = watch_due {
                if resolve_watch_reminder_item(
                    &self.db,
                    &account_names,
                    &account_id,
                    &source_id,
                    &archive_key,
                    &until,
                    false,
                )?
                .is_some()
                {
                    let entry = per_account.entry(account_id).or_default();
                    entry.1 = entry.1.saturating_add(1);
                }
            } else if !dismissed
                && let Some(overdue) = overdue_at
                && let Some(item) = resolve_watch_reminder_item(
                    &self.db,
                    &account_names,
                    &account_id,
                    &source_id,
                    &archive_key,
                    &overdue,
                    true,
                )?
            {
                let entry = per_account.entry(account_id).or_default();
                entry.0 = entry.0.saturating_add(1);
                due.push(item);
            }
        }

        due.sort_by(|a, b| b.due_at.cmp(&a.due_at).then_with(|| a.id.cmp(&b.id)));
        let upcoming_count = per_account
            .values()
            .fold(0u32, |sum, (_, up)| sum.saturating_add(*up));
        let accounts = per_account
            .into_iter()
            .map(
                |(account_id, (due_count, upcoming_count))| AccountReminderCounts {
                    account_id,
                    due_count,
                    upcoming_count,
                },
            )
            .collect();
        Ok(RemindersSnapshot {
            due,
            upcoming_count,
            accounts,
        })
    }

    /// Counts unacknowledged due reminders for badge calculation, excluding
    /// accounts in `excluded_accounts` and excluding awakened snoozed inbox
    /// emails that are already counted as unread in `folder.unread_count`.
    pub(crate) fn badge_extra_due_reminder_count(
        &self,
        excluded_accounts: &[String],
        main_list_only: bool,
    ) -> Result<u32, AppError> {
        if !self.has_any_snoozes()? && !self.has_any_reply_watches()? {
            return Ok(0);
        }
        let excluded: HashSet<&str> = excluded_accounts.iter().map(String::as_str).collect();
        let mut total = 0u32;

        // 1. Awakened unacknowledged snoozes that are NOT already counted in Inbox unread_count.
        //    Read awakened snoozes (`is_read = 1`) are never in `unread_count`.
        //    When `main_list_only` is true, unread awakened snoozes ARE forced into main_list
        //    (via `in_main_list_sql!`), so `is_read = 0` is already counted in `unread_count`.
        let _ = main_list_only;
        let snooze_rows: Vec<(String, String, String)> = {
            let mut stmt = self.db.prepare_cached(
                "SELECT s.account_id, s.mailbox_source_id, s.archive_key
                 FROM message_snoozes s
                 JOIN accounts a ON a.id = s.account_id AND a.mailbox_source_id = s.mailbox_source_id
                 WHERE s.snoozed_until IS NULL AND s.awakened_at IS NOT NULL AND s.reminder_dismissed = 0",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for (account_id, source_id, archive_key) in snooze_rows {
            if excluded.contains(account_id.as_str()) {
                continue;
            }
            let is_read_present: Option<bool> = if let Some(header) = archive_key.strip_prefix("m:")
            {
                if header.is_empty() {
                    None
                } else {
                    self.db
                        .prepare_cached(
                            "SELECT m.is_read
                             FROM messages m
                             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                                  AND f.mailbox_source_id = m.mailbox_source_id
                             WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                               AND m.message_id_header = ?3
                               AND m.remote_state = 'present' AND f.selectable = 1 AND f.role = 'inbox'
                               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                               AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                               AND NOT EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)
                             ORDER BY m.is_read ASC
                             LIMIT 1",
                        )?
                        .query_row(params![account_id, source_id, header], |r| r.get(0))
                        .optional()?
                }
            } else if let Some(msg_id) = archive_key.strip_prefix("i:") {
                self.db
                    .prepare_cached(
                        "SELECT m.is_read
                         FROM messages m
                         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                              AND f.mailbox_source_id = m.mailbox_source_id
                         WHERE m.id = ?3 AND m.account_id = ?1 AND m.mailbox_source_id = ?2
                           AND COALESCE(m.message_id_header, '') = ''
                           AND m.remote_state = 'present' AND f.selectable = 1 AND f.role = 'inbox'
                           AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                           AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                           AND NOT EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)",
                    )?
                    .query_row(params![account_id, source_id, msg_id], |r| r.get(0))
                    .optional()?
            } else {
                None
            };
            if is_read_present == Some(true) {
                total = total.saturating_add(1);
            }
        }

        // 2. Overdue unacknowledged reply watches (never counted in Inbox unread_count).
        let account_names = account_display_names(&self.db)?;
        let watch_rows: Vec<(String, String, String, String)> = {
            let mut stmt = self.db.prepare_cached(
                "SELECT w.account_id, w.mailbox_source_id, w.archive_key, w.overdue_at
                 FROM message_reply_watches w
                 JOIN accounts a ON a.id = w.account_id AND a.mailbox_source_id = w.mailbox_source_id
                 WHERE w.due_at IS NULL AND w.overdue_at IS NOT NULL AND w.reminder_dismissed = 0",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for (account_id, source_id, archive_key, overdue_at) in watch_rows {
            if excluded.contains(account_id.as_str()) {
                continue;
            }
            if resolve_watch_reminder_item(
                &self.db,
                &account_names,
                &account_id,
                &source_id,
                &archive_key,
                &overdue_at,
                true,
            )?
            .is_some()
            {
                total = total.saturating_add(1);
            }
        }

        Ok(total)
    }

    /// Unified dismissal ("已知悉 / 结束关注") by `reminderIds` and/or `emailIds`.
    pub(crate) fn dismiss_reminders(
        &mut self,
        reminder_ids: &[String],
        email_ids: &[String],
    ) -> Result<ArchiveEffects, AppError> {
        let mut effects = ArchiveEffects::default();
        if !email_ids.is_empty() {
            let snooze_effects = self.acknowledge_snooze_by_ids(email_ids)?;
            merge_effects(&mut effects, snooze_effects);
        }
        let tx = self.db.transaction()?;
        for raw_id in reminder_ids {
            let Some((kind, account_id, archive_key)) = parse_reminder_id(raw_id) else {
                continue;
            };
            let source_id: Option<String> = tx
                .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
                .query_row([account_id], |r| r.get(0))
                .optional()?;
            let Some(source_id) = source_id else {
                continue;
            };
            let key = ArchiveKey {
                account_id: account_id.to_owned(),
                source_id,
                key: archive_key.to_owned(),
            };
            match kind {
                ReminderKind::Snooze => {
                    let changed = tx
                        .prepare_cached(
                            "UPDATE message_snoozes SET reminder_dismissed = 1
                             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3
                               AND snoozed_until IS NULL AND reminder_dismissed = 0",
                        )?
                        .execute(params![key.account_id, key.source_id, key.key])?;
                    if changed > 0 {
                        super::archives::collect_effects(&tx, &key, &mut effects)?;
                    }
                }
                ReminderKind::WatchReply => {
                    let changed = tx
                        .prepare_cached(
                            "DELETE FROM message_reply_watches
                             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
                        )?
                        .execute(params![key.account_id, key.source_id, key.key])?;
                    if changed > 0 {
                        collect_watch_effects(&tx, &key, &mut effects)?;
                    }
                }
            }
        }
        for email_id in email_ids {
            if let Some(key) = watchable_key(&tx, email_id)? {
                let changed = tx
                    .prepare_cached(
                        "DELETE FROM message_reply_watches
                         WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
                    )?
                    .execute(params![key.account_id, key.source_id, key.key])?;
                if changed > 0 {
                    collect_watch_effects(&tx, &key, &mut effects)?;
                }
            }
        }
        tx.commit()?;
        Ok(effects)
    }

    /// Reschedules an existing reminder (`snooze:...` or `watchReply:...`) to `due_at`.
    pub(crate) fn snooze_reminder_by_id(
        &mut self,
        reminder_id: &str,
        due_at: &str,
        now: &str,
    ) -> Result<ArchiveEffects, AppError> {
        let (kind, account_id, archive_key) =
            parse_reminder_id(reminder_id).ok_or_else(|| AppError::validation("reminderId"))?;
        let tx = self.db.transaction()?;
        let source_id: Option<String> = tx
            .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
            .query_row([account_id], |r| r.get(0))
            .optional()?;
        let Some(source_id) = source_id else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let key = ArchiveKey {
            account_id: account_id.to_owned(),
            source_id,
            key: archive_key.to_owned(),
        };
        let mut effects = ArchiveEffects::default();
        match kind {
            ReminderKind::Snooze => {
                let exists = super::snoozes::stored(&tx, &key)?;
                if exists.is_none() {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                super::archives::collect_effects(&tx, &key, &mut effects)?;
                super::snoozes::write_snooze(
                    &tx,
                    &key,
                    Some(&super::snoozes::StoredSnooze {
                        snoozed_at: now.to_owned(),
                        snoozed_until: Some(due_at.to_owned()),
                        awakened_at: None,
                        notified_at: None,
                        reminder_dismissed: false,
                    }),
                )?;
            }
            ReminderKind::WatchReply => {
                let existing =
                    stored(&tx, &key)?.ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
                collect_watch_effects(&tx, &key, &mut effects)?;
                write_watch(
                    &tx,
                    &key,
                    Some(&StoredReplyWatch {
                        watched_at: existing.watched_at,
                        due_at: Some(due_at.to_owned()),
                        overdue_at: None,
                        notified_at: None,
                        reminder_dismissed: false,
                    }),
                )?;
            }
        }
        tx.commit()?;
        Ok(effects)
    }

    /// Unified read-only reminder list for tools (due + upcoming snoozes,
    /// due + upcoming reply watches, and passive 14-day awaiting-your-reply mail).
    pub(crate) fn list_tool_reminders(
        &self,
        account_ids: Option<&[String]>,
        kind: Option<ToolReminderKindRow>,
        state_due: Option<bool>,
        limit: usize,
        now: &str,
        since_14d: &str,
    ) -> Result<ToolRemindersResult, AppError> {
        if let Some(ids) = account_ids
            && ids.is_empty()
        {
            return Ok(ToolRemindersResult::default());
        }
        let scope_set: Option<HashSet<&str>> =
            account_ids.map(|ids| ids.iter().map(String::as_str).collect());
        let account_names = account_display_names(&self.db)?;

        let mut all_items: Vec<ToolReminderRow> = Vec::new();
        let mut due_count = 0u32;
        let mut upcoming_count = 0u32;
        let mut awaiting_reply_count = 0u32;

        // 1. Snoozes (due + upcoming)
        if self.has_any_snoozes()? {
            let snooze_rows: Vec<SnapshotRow> = {
                let mut stmt = self.db.prepare_cached(
                    "SELECT s.account_id, s.mailbox_source_id, s.archive_key,
                            s.snoozed_until, s.awakened_at, s.reminder_dismissed
                     FROM message_snoozes s
                     JOIN accounts a ON a.id = s.account_id AND a.mailbox_source_id = s.mailbox_source_id
                     WHERE s.snoozed_until IS NOT NULL
                        OR (s.snoozed_until IS NULL AND s.awakened_at IS NOT NULL AND s.reminder_dismissed = 0)",
                )?;
                stmt.query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get::<_, i64>(5)? != 0,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
            };
            for (account_id, source_id, archive_key, snoozed_until, awakened_at, dismissed) in
                snooze_rows
            {
                if let Some(allowed) = &scope_set
                    && !allowed.contains(account_id.as_str())
                {
                    continue;
                }
                let (due_at, is_due) = if let Some(until) = snoozed_until {
                    let is_due = until.as_str() <= now;
                    (until, is_due)
                } else if !dismissed && let Some(awakened) = awakened_at {
                    (awakened, true)
                } else {
                    continue;
                };
                if let Some(item) = resolve_snooze_reminder_item(
                    &self.db,
                    &account_names,
                    &account_id,
                    &source_id,
                    &archive_key,
                    &due_at,
                    is_due,
                )? {
                    if is_due {
                        due_count = due_count.saturating_add(1);
                    } else {
                        upcoming_count = upcoming_count.saturating_add(1);
                    }
                    all_items.push(ToolReminderRow {
                        id: item.id,
                        kind: ToolReminderKindRow::Snooze,
                        is_due,
                        due_at: item.due_at,
                        email_id: item.email_id,
                        conversation_id: item.conversation_id,
                        account_id: item.account_id,
                        account_name: item.account_name,
                        counterpart: item.counterpart,
                        additional_recipients: item.additional_recipients,
                        subject: item.subject,
                        message_at: item.message_at,
                    });
                }
            }
        }

        // 2. Reply watches (due + upcoming)
        if self.has_any_reply_watches()? {
            let watch_rows: Vec<SnapshotRow> = {
                let mut stmt = self.db.prepare_cached(
                    "SELECT w.account_id, w.mailbox_source_id, w.archive_key,
                            w.due_at, w.overdue_at, w.reminder_dismissed
                     FROM message_reply_watches w
                     JOIN accounts a ON a.id = w.account_id AND a.mailbox_source_id = w.mailbox_source_id
                     WHERE w.due_at IS NOT NULL
                        OR (w.due_at IS NULL AND w.overdue_at IS NOT NULL AND w.reminder_dismissed = 0)",
                )?;
                stmt.query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get::<_, i64>(5)? != 0,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
            };
            for (account_id, source_id, archive_key, watch_due, overdue_at, dismissed) in watch_rows
            {
                if let Some(allowed) = &scope_set
                    && !allowed.contains(account_id.as_str())
                {
                    continue;
                }
                let (due_at, is_due) = if let Some(until) = watch_due {
                    let is_due = until.as_str() <= now;
                    (until, is_due)
                } else if !dismissed && let Some(overdue) = overdue_at {
                    (overdue, true)
                } else {
                    continue;
                };
                if let Some(item) = resolve_watch_reminder_item(
                    &self.db,
                    &account_names,
                    &account_id,
                    &source_id,
                    &archive_key,
                    &due_at,
                    is_due,
                )? {
                    if is_due {
                        due_count = due_count.saturating_add(1);
                    } else {
                        upcoming_count = upcoming_count.saturating_add(1);
                    }
                    all_items.push(ToolReminderRow {
                        id: item.id,
                        kind: ToolReminderKindRow::WatchReply,
                        is_due,
                        due_at: item.due_at,
                        email_id: item.email_id,
                        conversation_id: item.conversation_id,
                        account_id: item.account_id,
                        account_name: item.account_name,
                        counterpart: item.counterpart,
                        additional_recipients: item.additional_recipients,
                        subject: item.subject,
                        message_at: item.message_at,
                    });
                }
            }
        }

        // 3. Passive 14-day "awaiting your reply" incoming Inbox mail
        let scope = OverviewScope::new(account_ids)?;
        let awaiting = self.overview_awaiting_replies(&scope, since_14d, 50)?;
        let include_awaiting = matches!(kind, None | Some(ToolReminderKindRow::AwaitingReply))
            && state_due != Some(false);
        for (email, _preview) in awaiting {
            awaiting_reply_count = awaiting_reply_count.saturating_add(1);
            if !include_awaiting {
                continue;
            }
            let account_name = account_names
                .get(&email.account_id)
                .cloned()
                .unwrap_or_default();
            let conversation_id: Option<String> = self
                .db
                .prepare_cached("SELECT conversation_id FROM messages WHERE id = ?1")?
                .query_row([&email.id], |r| r.get(0))
                .optional()?
                .flatten();
            all_items.push(ToolReminderRow {
                id: format!("awaitingReply:{}", email.id),
                kind: ToolReminderKindRow::AwaitingReply,
                is_due: true,
                due_at: email.received_at.clone(),
                email_id: email.id,
                conversation_id,
                account_id: email.account_id,
                account_name,
                counterpart: email.from,
                additional_recipients: 0,
                subject: email.subject,
                message_at: email.received_at,
            });
        }

        all_items.retain(|item| {
            if let Some(wanted_kind) = kind
                && item.kind != wanted_kind
            {
                return false;
            }
            if let Some(wanted_due) = state_due
                && item.is_due != wanted_due
            {
                return false;
            }
            true
        });

        all_items.sort_by(|a, b| {
            b.is_due
                .cmp(&a.is_due)
                .then_with(|| {
                    if a.is_due {
                        b.due_at.cmp(&a.due_at)
                    } else {
                        a.due_at.cmp(&b.due_at)
                    }
                })
                .then_with(|| a.id.cmp(&b.id))
        });
        all_items.truncate(limit);

        Ok(ToolRemindersResult {
            items: all_items,
            due_count,
            upcoming_count,
            awaiting_reply_count,
        })
    }

    /// Resolves `(account_id, subject)` for either a synced visible message or a
    /// `local-sent:<outboxId>` copy, without mutating storage.
    pub(crate) fn watchable_email_account_id(
        &self,
        email_id: &str,
    ) -> Result<(String, Option<String>), AppError> {
        if let Some(outbox_id) = email_id.strip_prefix(LOCAL_SENT_PREFIX) {
            let row: Option<(String, String)> = self
                .db
                .prepare_cached(
                    "SELECT o.account_id, o.subject
                     FROM outbox o
                     WHERE o.id = ?1 AND o.state IN ('queued', 'sending', 'accepted')",
                )?
                .query_row([outbox_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let (account_id, subject) = row.ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
            return Ok((account_id, Some(subject)));
        }
        let row: Option<(String, String)> = self
            .db
            .prepare_cached(
                "SELECT m.account_id, m.subject
                 FROM messages m
                 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                      AND f.mailbox_source_id = m.mailbox_source_id
                 WHERE m.id = ?1 AND m.remote_state = 'present' AND m.hidden = 0 AND f.selectable = 1
                   AND f.role NOT IN ('drafts', 'trash', 'junk')
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)",
            )?
            .query_row([email_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let (account_id, subject) = row.ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        Ok((account_id, Some(subject)))
    }

    /// Resolves `(account_id, subject)` for a `ToolReminderRow` id (for confirmation summaries).
    pub(crate) fn resolve_tool_reminder_subject(
        &self,
        reminder_id: &str,
    ) -> Result<Option<(String, String)>, AppError> {
        let Some(parsed) = parse_tool_reminder_id(reminder_id) else {
            return Ok(None);
        };
        match parsed {
            ParsedToolReminderId::AwaitingReply { email_id } => {
                match self.watchable_email_account_id(email_id) {
                    Ok((account_id, subject)) => {
                        Ok(Some((account_id, subject.unwrap_or_default())))
                    }
                    Err(err) if err.code == ErrorCode::NotFound => Ok(None),
                    Err(err) => Err(err),
                }
            }
            ParsedToolReminderId::Snooze {
                account_id,
                archive_key,
            } => {
                let Some(source_id) = self
                    .db
                    .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
                    .query_row([account_id], |r| r.get::<_, String>(0))
                    .optional()?
                else {
                    return Ok(None);
                };
                let names = account_display_names(&self.db)?;
                Ok(resolve_snooze_reminder_item(
                    &self.db,
                    &names,
                    account_id,
                    &source_id,
                    archive_key,
                    "",
                    true,
                )?
                .map(|item| (item.account_id, item.subject)))
            }
            ParsedToolReminderId::WatchReply {
                account_id,
                archive_key,
            } => {
                let Some(source_id) = self
                    .db
                    .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
                    .query_row([account_id], |r| r.get::<_, String>(0))
                    .optional()?
                else {
                    return Ok(None);
                };
                let names = account_display_names(&self.db)?;
                Ok(resolve_watch_reminder_item(
                    &self.db,
                    &names,
                    account_id,
                    &source_id,
                    archive_key,
                    "",
                    true,
                )?
                .map(|item| (item.account_id, item.subject)))
            }
        }
    }

    /// Dismisses explicit reminders (`snooze:...`, `watchReply:...`), passive
    /// `awaitingReply:<emailId>` reminders, and/or reminders attached to `email_ids`,
    /// capturing reversible undo entries for every mutated row.
    pub(crate) fn dismiss_reminders_capturing_undo(
        &mut self,
        reminder_ids: &[String],
        email_ids: &[String],
        now: &str,
    ) -> Result<DismissRemindersCapture, AppError> {
        let tx = self.db.transaction()?;
        let mut out = DismissRemindersCapture::default();
        let mut seen_awaiting_keys: BTreeSet<ArchiveKey> = BTreeSet::new();
        let since_14d = chrono::DateTime::parse_from_rfc3339(now)
            .map(|dt| {
                (dt.with_timezone(&chrono::Utc) - chrono::Duration::days(14))
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            })
            .unwrap_or_else(|_| {
                (chrono::Utc::now() - chrono::Duration::days(14))
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            });

        let dismiss_snooze_key = |tx: &Transaction<'_>,
                                  key: &ArchiveKey,
                                  out: &mut DismissRemindersCapture|
         -> Result<bool, AppError> {
            if out.touched_snooze_keys.contains(key) {
                return Ok(false);
            }
            let Some(before) = super::snoozes::stored(tx, key)? else {
                return Ok(false);
            };
            let after = if let Some(until) = before.snoozed_until.as_deref() {
                if until > now {
                    return Ok(false);
                }
                super::snoozes::StoredSnooze {
                    snoozed_at: before.snoozed_at.clone(),
                    snoozed_until: None,
                    awakened_at: Some(now.to_owned()),
                    notified_at: Some(now.to_owned()),
                    reminder_dismissed: true,
                }
            } else {
                if before.awakened_at.is_none() || before.reminder_dismissed {
                    return Ok(false);
                }
                let mut next = before.clone();
                next.reminder_dismissed = true;
                next
            };
            super::snoozes::write_snooze(tx, key, Some(&after))?;
            super::archives::collect_effects(tx, key, &mut out.effects)?;
            out.touched_snooze_keys.insert(key.clone());
            out.snooze_entries
                .push(SnoozeEntry::dismissed(key.clone(), before, after));
            out.changed_count = out.changed_count.saturating_add(1);
            Ok(true)
        };

        let dismiss_watch_key = |tx: &Transaction<'_>,
                                 key: &ArchiveKey,
                                 out: &mut DismissRemindersCapture|
         -> Result<bool, AppError> {
            if out.touched_watch_keys.contains(key) {
                return Ok(false);
            }
            let Some(before) = stored(tx, key)? else {
                return Ok(false);
            };
            write_watch(tx, key, None)?;
            collect_watch_effects(tx, key, &mut out.effects)?;
            out.touched_watch_keys.insert(key.clone());
            out.watch_entries.push(ReplyWatchEntry {
                key: key.clone(),
                before: Some(before),
                after: None,
            });
            out.changed_count = out.changed_count.saturating_add(1);
            Ok(true)
        };

        let dismiss_awaiting_email = |tx: &Transaction<'_>,
                                      email_id: &str,
                                      out: &mut DismissRemindersCapture,
                                      seen_awaiting: &mut BTreeSet<ArchiveKey>|
         -> Result<bool, AppError> {
            let Some((account_id, source_id, key_str)) = super::snoozes::inbox_key(tx, email_id)?
            else {
                return Ok(false);
            };
            let key = ArchiveKey {
                account_id,
                source_id,
                key: key_str,
            };
            if seen_awaiting.contains(&key) {
                return Ok(false);
            }
            if !super::messages::is_awaiting_reply_email_on(
                tx,
                email_id,
                &key.account_id,
                &since_14d,
            )? {
                return Ok(false);
            }
            let already: bool = tx
                .prepare_cached(
                    "SELECT EXISTS(
                         SELECT 1 FROM message_reply_dismissals
                         WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3
                     )",
                )?
                .query_row(params![key.account_id, key.source_id, key.key], |r| {
                    r.get(0)
                })?;
            if already {
                return Ok(false);
            }
            tx.prepare_cached(
                "INSERT INTO message_reply_dismissals
                    (account_id, mailbox_source_id, archive_key, dismissed_at)
                 VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![key.account_id, key.source_id, key.key, now])?;
            super::archives::collect_effects(tx, &key, &mut out.effects)?;
            seen_awaiting.insert(key);
            if !out.awaiting_reply_email_ids.iter().any(|id| id == email_id) {
                out.awaiting_reply_email_ids.push(email_id.to_owned());
            }
            out.changed_count = out.changed_count.saturating_add(1);
            Ok(true)
        };

        for raw in reminder_ids {
            let Some(parsed) = parse_tool_reminder_id(raw) else {
                continue;
            };
            match parsed {
                ParsedToolReminderId::Snooze {
                    account_id,
                    archive_key,
                } => {
                    let Some(source_id) = tx
                        .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
                        .query_row([account_id], |r| r.get::<_, String>(0))
                        .optional()?
                    else {
                        continue;
                    };
                    let key = ArchiveKey {
                        account_id: account_id.to_owned(),
                        source_id,
                        key: archive_key.to_owned(),
                    };
                    dismiss_snooze_key(&tx, &key, &mut out)?;
                }
                ParsedToolReminderId::WatchReply {
                    account_id,
                    archive_key,
                } => {
                    let Some(source_id) = tx
                        .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
                        .query_row([account_id], |r| r.get::<_, String>(0))
                        .optional()?
                    else {
                        continue;
                    };
                    let key = ArchiveKey {
                        account_id: account_id.to_owned(),
                        source_id,
                        key: archive_key.to_owned(),
                    };
                    dismiss_watch_key(&tx, &key, &mut out)?;
                }
                ParsedToolReminderId::AwaitingReply { email_id } => {
                    dismiss_awaiting_email(&tx, email_id, &mut out, &mut seen_awaiting_keys)?;
                }
            }
        }

        for email_id in email_ids {
            let mut explicit_hit = false;
            let mut has_snooze_row = false;
            if let Some((account_id, source_id, key_str)) =
                super::snoozes::inbox_key(&tx, email_id)?
            {
                let key = ArchiveKey {
                    account_id,
                    source_id,
                    key: key_str,
                };
                has_snooze_row = super::snoozes::stored(&tx, &key)?.is_some();
                if dismiss_snooze_key(&tx, &key, &mut out)? {
                    explicit_hit = true;
                }
            }
            if let Some(key) = watchable_key(&tx, email_id)?
                && dismiss_watch_key(&tx, &key, &mut out)?
            {
                explicit_hit = true;
            }
            if !explicit_hit && !has_snooze_row {
                dismiss_awaiting_email(&tx, email_id, &mut out, &mut seen_awaiting_keys)?;
            }
        }

        tx.commit()?;
        Ok(out)
    }
}

fn merge_effects(dst: &mut ArchiveEffects, src: ArchiveEffects) {
    dst.changed_count = dst.changed_count.saturating_add(src.changed_count);
    for account_id in src.account_ids {
        if !dst.account_ids.contains(&account_id) {
            dst.account_ids.push(account_id);
        }
    }
    for email_id in src.email_ids {
        if dst.email_ids.len() < 500 && !dst.email_ids.contains(&email_id) {
            dst.email_ids.push(email_id);
        }
    }
}
