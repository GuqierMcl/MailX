//! Bounded reads behind the Now page overview (now-page.md section 4).
//!
//! Every query goes through [`VISIBLE_MESSAGES`], so it sees exactly the rows
//! the mail list shows: the account's current mailbox source, the folder's
//! current UIDVALIDITY generation, present on the server, not deleted locally.
//! Inbox queries also leave out mail archived on this device, as the inbox
//! list does; junk and trash are other folder roles and never match.
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashSet},
};

use chrono::{DateTime, Duration, NaiveDate, Utc};
use rusqlite::{OptionalExtension, params, params_from_iter, types::Value};
use serde::Deserialize;

use super::{
    ACTIVE_WATCH_LOCAL_BY_ID, ACTIVE_WATCH_MESSAGES_BY_ID, ACTIVE_WATCH_MESSAGES_BY_OBJECT,
    ALL_OVERDUE_WATCH_MESSAGES_BY_ID, ALL_OVERDUE_WATCH_MESSAGES_BY_OBJECT,
    AWAKENED_MESSAGES_BY_ID, AWAKENED_MESSAGES_BY_OBJECT, AWAKENED_SORT_AT, LOCAL_COPIES,
    LOCAL_SUMMARY_COLUMNS, NOT_MOVING, OVERDUE_WATCH_LOCAL_BY_ID, OVERDUE_WATCH_LOCAL_SORT_AT,
    OVERDUE_WATCH_SORT_AT, SNOOZED_MESSAGES_BY_ID, SNOOZED_MESSAGES_BY_OBJECT, SUMMARY_COLUMNS,
    SUMMARY_LEN, VISIBLE_MESSAGES, archived_sql, blocked_sql, body_state, set_aside_sql,
    snoozed_sql, summary,
};
use crate::{
    AppError,
    mail::{
        AttachmentSummary, BodyState, CategoryUnreadCounts, CategoryUnreadItem, EmailSummary,
        EmailUnsubscribe, MailAddress, MailCategory,
        action_items::{ActionItemKind, ActionItemSource, ActionItemStatus, DetectedActionItem},
        calendar,
        filename::repair_attachment_name,
        unsubscribe::parse_list_unsubscribe_with_post,
    },
    storage::{Storage, outbox::EXPLICIT_RECIPIENT},
};

/// The inbox rows of the overview, newest first.
/// Repeating `m.folder_id IN (SELECT id FROM folders WHERE role = 'inbox')` lets
/// SQLite drive from `messages_by_folder` / `messages_unread_by_sender` without
/// scanning non-inbox folders.
#[allow(dead_code)]
const INBOX: &str = concat!(
    "f.role = 'inbox' AND m.folder_id IN (SELECT id FROM folders WHERE role = 'inbox') AND NOT ",
    archived_sql!(),
    " AND NOT ",
    snoozed_sql!(),
    " AND NOT ",
    set_aside_sql!(),
    " AND NOT ",
    blocked_sql!()
);

/// Every inbox row, locally archived mail included: activity counts mail as
/// received whatever happened to it on this device afterwards (excluding locally blocked senders).
/// The folder restriction is repeated as `m.folder_id IN (...)` so SQLite,
/// which has no table statistics here, reads `messages_by_folder` by
/// `received_at` range instead of scanning every message.
const RECEIVED: &str = concat!(
    "f.role = 'inbox' AND m.folder_id IN (SELECT id FROM folders WHERE role = 'inbox') AND NOT ",
    blocked_sql!()
);
/// Sent-role rows, with the same planner hint.
const SENT: &str =
    "f.role = 'sent' AND m.folder_id IN (SELECT id FROM folders WHERE role = 'sent')";

/// Per-account counts of new inbox mail and the newest of those messages.
pub(crate) type NewMailRows = (Vec<(String, u32)>, Vec<EmailSummary>);

/// Most attachment names returned for one message.
const MAX_FILE_NAMES: u32 = 20;
/// Most locally cached `.ics` candidate emails parsed per overview call.
const MAX_ICS_CANDIDATES: u32 = 10;
/// Maximum raw `.eml` size eligible for overview L0 `.ics` parsing.
const MAX_ICS_RAW_BYTES: i64 = 2 * 1024 * 1024;
/// Most cached L2 action-item extraction rows scanned per overview call.
const MAX_ACTION_EXTRACTION_ROWS: u32 = 20;

/// Snooze & watch-for-reply summary behind the Now page's Schedule module.
#[derive(Default)]
pub(crate) struct SnoozeOverviewRows {
    pub awakened: Vec<EmailSummary>,
    pub due_today_count: u32,
    pub active_count: u32,
    pub next_due_at: Option<String>,
    pub overdue_watches: Vec<EmailSummary>,
    pub active_watch_count: u32,
    pub next_watch_due_at: Option<String>,
}

/// One recipient of one message in the unified Sent view. `message` keys
/// the message (a server row id or a `local-sent:` id) so a recipient listed
/// twice is counted once; `address` is lowercased like every address match.
pub(crate) struct SentRecipient {
    pub message: String,
    pub address: String,
    /// The display name stored with the recipient; local Sent copies keep
    /// plain addresses only.
    pub name: Option<String>,
    pub at: String,
}

/// Inbox mail from one sender in a range: lowercased address, message count
/// and the newest `received_at`.
pub(crate) type SenderCount = (String, u32, String);

/// One sender of a group of inbox mail: lowercased address, the newest
/// non-empty display name among the counted messages, their count, plus
/// optional unsubscribe metadata and a sample account id from the newest
/// matching message.
pub(crate) struct TopSender {
    pub address: String,
    pub name: Option<String>,
    pub count: u32,
    pub unsubscribe: Option<EmailUnsubscribe>,
    pub sample_account_id: Option<String>,
}

/// A recent inbox message to run the verification-code detector on. Its
/// `text` is never logged or returned as is.
pub(crate) struct CodeSource {
    pub email_id: String,
    pub account_id: String,
    pub folder_id: String,
    pub from: MailAddress,
    pub subject: String,
    pub received_at: String,
    pub body_state: BodyState,
    /// The cached plain-text body when the body is downloaded, otherwise the
    /// stored preview. `None` when the cached body is larger than the
    /// detector accepts, so the message is skipped rather than truncated.
    pub text: Option<String>,
}

/// The selected mailbox accounts, encoded once for SQLite's JSON table function.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct OverviewScope<'a> {
    ids: Option<&'a [String]>,
    json: Option<String>,
}

impl<'a> OverviewScope<'a> {
    pub(crate) fn new(ids: Option<&'a [String]>) -> Result<Self, AppError> {
        let json = ids
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| AppError::new(crate::ErrorCode::Internal))?;
        Ok(Self { ids, json })
    }

    // The index and alias come solely from the SQL at each call site.
    fn clause(alias: &str, index: u32) -> String {
        format!(
            "AND (?{index} IS NULL OR {alias}.account_id IN (SELECT value FROM json_each(?{index})))"
        )
    }

    /// Emits an account filter only when `self.ids.is_some()`, avoiding
    /// `(?N IS NULL OR ...)` disjunctions that disqualify partial indexes.
    fn opt_clause(&self, alias: &str, values: &mut Vec<Value>) -> String {
        match self.ids {
            None => String::new(),
            Some([]) => " AND 0 = 1".to_owned(),
            Some(ids) => {
                let marks = vec!["?"; ids.len()].join(",");
                values.extend(ids.iter().cloned().map(Value::from));
                format!(" AND {alias}.account_id IN ({marks})")
            }
        }
    }
}

fn inbox_pruned_guards(presence: &super::QueryTablePresence) -> String {
    let mut s = String::from(
        "f.role = 'inbox' AND m.folder_id IN (SELECT id FROM folders WHERE role = 'inbox')",
    );
    if presence.has_archives {
        s.push_str(&format!(" AND NOT {}", presence.archived_sql("m", "f")));
    }
    if presence.has_active_snoozes {
        s.push_str(&format!(" AND NOT {}", presence.snoozed_sql("m", "f")));
    }
    if presence.has_set_aside {
        s.push_str(&format!(" AND NOT {}", presence.set_aside_sql("m", "f")));
    }
    if presence.has_blocked_senders {
        s.push_str(&format!(" AND NOT {}", presence.blocked_sql("m")));
    }
    s
}

impl Storage {
    /// Inbox messages received strictly after `since`, per account (accounts
    /// without any are left out), and the newest `latest` of them.
    pub(crate) fn overview_new_mail(
        &self,
        scope: &OverviewScope<'_>,
        since: &str,
        latest: u32,
    ) -> Result<NewMailRows, AppError> {
        let presence = super::QueryTablePresence::load(&self.db)?;
        let vis_folder = presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
        let inbox = inbox_pruned_guards(&presence);
        let summary_cols = presence.summary_columns();

        let mut count_vals: Vec<Value> = vec![Value::from(since.to_owned())];
        let count_acct = scope.opt_clause("m", &mut count_vals);
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT m.account_id, COUNT(*) {vis_folder} AND {inbox} AND m.received_at > ?{count_acct}
             GROUP BY m.account_id ORDER BY m.account_id"
        ))?;
        let counts = statement
            .query_map(params_from_iter(count_vals), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);

        let mut item_vals: Vec<Value> = vec![Value::from(since.to_owned())];
        let item_acct = scope.opt_clause("m", &mut item_vals);
        item_vals.push(Value::from(i64::from(latest)));
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT {summary_cols} {vis_folder} AND {inbox} AND m.received_at > ?{item_acct}
             ORDER BY m.received_at DESC, m.id DESC LIMIT ?"
        ))?;
        let mut items = statement
            .query_map(params_from_iter(item_vals), summary)?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .collect::<Result<Vec<_>, AppError>>()?;
        drop(statement);
        self.attach_snoozes(&mut items)?;
        self.attach_tags(&mut items)?;
        Ok((counts, items))
    }

    /// The senders with the most messages in `scope` (a condition on the
    /// `VISIBLE_MESSAGES` aliases whose placeholders are `?1..?n`, bound to
    /// `values`), at least `min_count` each, most messages first, then the
    /// most recently heard from, then by address; at most `limit`.
    #[allow(clippy::too_many_arguments)]
    fn overview_top_senders(
        &self,
        presence: &super::QueryTablePresence,
        source: &str,
        scope: &str,
        values: Vec<Value>,
        min_count: u32,
        limit: u32,
        include_unsubscribe: bool,
    ) -> Result<Vec<TopSender>, AppError> {
        let vis = presence.visible_messages(source);
        let vis_sender = presence.visible_messages("FROM messages m INDEXED BY messages_by_sender");
        let next = values.len() + 1;
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT lower(m.from_address), COUNT(*) {vis} AND {scope}
             AND m.from_address <> '' GROUP BY lower(m.from_address)
             HAVING COUNT(*) >= ?{next}
             ORDER BY COUNT(*) DESC, MAX(m.received_at) DESC, lower(m.from_address)
             LIMIT ?{}",
            next + 1
        ))?;
        let mut bound = values.clone();
        bound.push(Value::from(i64::from(min_count)));
        bound.push(Value::from(i64::from(limit)));
        let groups = statement
            .query_map(params_from_iter(bound), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        if groups.is_empty() {
            return Ok(Vec::new());
        }
        let mut names = self.db.prepare_cached(&format!(
            "SELECT TRIM(m.from_name) {vis_sender} AND {scope}
             AND lower(m.from_address) = ?{next} AND COALESCE(TRIM(m.from_name), '') <> ''
             ORDER BY m.received_at DESC, m.id DESC LIMIT 1"
        ))?;
        let mut latest_account = if include_unsubscribe {
            Some(self.db.prepare_cached(&format!(
                "SELECT m.account_id {vis_sender} AND {scope}
                 AND lower(m.from_address) = ?{next}
                 ORDER BY m.received_at DESC, m.id DESC LIMIT 1"
            ))?)
        } else {
            None
        };
        let mut unsubscribes = if include_unsubscribe {
            Some(self.db.prepare_cached(&format!(
                "SELECT m.list_unsubscribe,
                        (SELECT up.one_click FROM message_unsubscribe_post up WHERE up.message_id = m.id),
                        m.account_id {vis_sender} AND {scope}
                 AND lower(m.from_address) = ?{next}
                 AND m.list_unsubscribe IS NOT NULL AND m.list_unsubscribe <> ''
                 ORDER BY m.received_at DESC, m.id DESC LIMIT 1"
            ))?)
        } else {
            None
        };
        groups
            .into_iter()
            .map(|(address, count)| {
                let mut bound = values.clone();
                bound.push(Value::from(address.clone()));
                let name = names
                    .query_row(params_from_iter(bound.clone()), |row| row.get(0))
                    .optional()?;
                let (unsubscribe, sample_account_id) = if include_unsubscribe {
                    let (unsubscribe, unsub_account_id) = unsubscribes
                        .as_mut()
                        .unwrap()
                        .query_row(params_from_iter(bound.clone()), |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, Option<i64>>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        })
                        .optional()?
                        .and_then(|(raw, post, acc)| {
                            parse_list_unsubscribe_with_post(&raw, post.map(|v| v != 0))
                                .map(|u| (Some(u), Some(acc)))
                        })
                        .unwrap_or((None, None));
                    let sample_account_id = match unsub_account_id {
                        Some(acc) => Some(acc),
                        None => latest_account
                            .as_mut()
                            .unwrap()
                            .query_row(params_from_iter(bound), |row| row.get(0))
                            .optional()?,
                    };
                    (unsubscribe, sample_account_id)
                } else {
                    (None, None)
                };
                Ok(TopSender {
                    address,
                    name,
                    count,
                    unsubscribe,
                    sample_account_id,
                })
            })
            .collect()
    }

    /// The senders of inbox mail received strictly after `since`, in the
    /// scope of [`Self::overview_new_mail`].
    pub(crate) fn overview_new_senders(
        &self,
        scope: &OverviewScope<'_>,
        since: &str,
        limit: u32,
    ) -> Result<Vec<TopSender>, AppError> {
        let presence = super::QueryTablePresence::load(&self.db)?;
        let inbox = inbox_pruned_guards(&presence);
        let mut vals = vec![Value::from(since.to_owned())];
        let acct = if scope.ids.is_some() {
            vals.push(scope.json.clone().map_or(Value::Null, Value::Text));
            " AND m.account_id IN (SELECT value FROM json_each(?2))"
        } else {
            ""
        };
        self.overview_top_senders(
            &presence,
            "FROM messages m INDEXED BY messages_by_folder",
            &format!("{inbox} AND m.received_at > ?1{acct}"),
            vals,
            1,
            limit,
            false,
        )
    }

    /// The senders of at least `min_count` unread inbox messages, in the
    /// unified inbox's scope (locally archived mail left out). The literal
    /// `is_read = 0` lets SQLite read the partial `messages_unread_by_sender`
    /// index instead of every inbox row.
    pub(crate) fn overview_unread_senders(
        &self,
        scope: &OverviewScope<'_>,
        min_count: u32,
        limit: u32,
    ) -> Result<Vec<TopSender>, AppError> {
        let presence = super::QueryTablePresence::load(&self.db)?;
        let inbox = inbox_pruned_guards(&presence);
        let mut vals = Vec::new();
        let acct = if scope.ids.is_some() {
            vals.push(scope.json.clone().map_or(Value::Null, Value::Text));
            " AND m.account_id IN (SELECT value FROM json_each(?1))"
        } else {
            ""
        };
        self.overview_top_senders(
            &presence,
            "FROM messages m INDEXED BY messages_unread_by_sender",
            &format!("{inbox} AND m.is_read = 0{acct}"),
            vals,
            min_count,
            limit,
            true,
        )
    }

    /// Starred unread messages in the Starred view's scope: every folder but
    /// junk and trash, locally archived mail included. The literal flag values
    /// let SQLite use the partial `messages_starred_unread` index.
    pub(crate) fn overview_starred_unread(
        &self,
        scope: &OverviewScope<'_>,
    ) -> Result<u32, AppError> {
        let presence = super::QueryTablePresence::load(&self.db)?;
        let vis_starred =
            presence.visible_messages("FROM messages m INDEXED BY messages_starred_unread");
        let query = crate::mail::EmailListQuery {
            account_ids: scope.ids.map(<[String]>::to_vec),
            exclude_folder_roles: vec![
                crate::mail::FolderRole::Junk,
                crate::mail::FolderRole::Trash,
            ],
            archive: Some(crate::mail::ArchiveScope::Include),
            snooze: Some(crate::mail::SnoozeScope::Include),
            set_aside: Some(crate::mail::SetAsideScope::Include),
            starred: Some(true),
            unread: Some(true),
            ..Default::default()
        };
        let folders = self.scoped_folders(&query)?;
        let overlap = self.overlapping_label_accounts_in_scope(&folders, false)?;
        let scope = super::ScopeFilter::new(&query)?;
        let (filter, ..) = super::content_filters(
            &query,
            &folders,
            &super::verification_code_cutoff(),
            &overlap,
            presence.has_deletions,
            &[],
            &presence,
        )?;
        let sql = format!(
            "SELECT COUNT(*) {vis_starred} AND m.is_flagged=1 AND m.is_read=0 AND {} AND {}",
            scope.sql(),
            filter.sql()
        );
        Ok(self.db.prepare_cached(&sql)?.query_row(
            params_from_iter(scope.values.into_iter().chain(filter.values)),
            |row| row.get(0),
        )?)
    }

    /// Unread messages from priority senders in the unified inbox scope
    /// (excluding archived, snoozed, and locally blocked mail).
    pub(crate) fn overview_priority_unread(
        &self,
        scope: &OverviewScope<'_>,
    ) -> Result<u32, AppError> {
        let presence = super::QueryTablePresence::load(&self.db)?;
        if !presence.has_priority_senders {
            return Ok(0);
        }
        let mut guards = String::new();
        if presence.has_deletions {
            guards.push_str(
                " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)",
            );
        }
        if presence.has_archives {
            guards.push_str(&format!(" AND NOT {}", presence.archived_sql("m", "f")));
        }
        if presence.has_active_snoozes {
            guards.push_str(&format!(" AND NOT {}", presence.snoozed_sql("m", "f")));
        }
        if presence.has_set_aside {
            guards.push_str(&format!(" AND NOT {}", presence.set_aside_sql("m", "f")));
        }
        let mut vals: Vec<Value> = Vec::new();
        let acct = scope.opt_clause("f", &mut vals);
        Ok(self
            .db
            .prepare_cached(&format!(
                "SELECT COUNT(*)
                 FROM sender_rules sr
                 CROSS JOIN folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 CROSS JOIN messages m INDEXED BY messages_unread_by_sender
                   ON m.folder_id = f.id AND lower(m.from_address) = +sr.address
                 WHERE sr.is_priority = 1
                   AND f.role = 'inbox' AND f.selectable = 1{acct}
                   AND m.account_id = f.account_id AND m.mailbox_source_id = f.mailbox_source_id
                   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.is_read = 0{guards}"
            ))?
            .query_row(params_from_iter(vals), |row| row.get(0))?)
    }

    /// Up to `limit` newest unread inbox messages shown directly in Focused Inbox
    /// (passing main-list rules), excluding archived, snoozed, and blocked mail.
    pub(crate) fn overview_focused_unread(
        &self,
        scope: &OverviewScope<'_>,
        code_cutoff: &str,
        limit: u32,
    ) -> Result<Vec<EmailSummary>, AppError> {
        let presence = super::QueryTablePresence::load(&self.db)?;
        let vis_folder = presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
        let inbox = inbox_pruned_guards(&presence);
        let summary_cols = presence.summary_columns();
        let in_main = presence.cat.in_main_list_sql("m", "f");
        let mut vals: Vec<Value> = vec![Value::from(code_cutoff.to_owned())];
        let acct = scope.opt_clause("m", &mut vals);
        vals.push(Value::from(i64::from(limit)));
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT {summary_cols} {vis_folder} AND {inbox} AND m.is_read = 0
             AND {in_main}{acct}
             ORDER BY m.received_at DESC, m.id DESC LIMIT ?"
        ))?;
        let mut items = statement
            .query_map(params_from_iter(vals), summary)?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .collect::<Result<Vec<_>, AppError>>()?;
        drop(statement);
        self.attach_snoozes(&mut items)?;
        self.attach_tags(&mut items)?;
        Ok(items)
    }

    /// Unread counts of folded non-main-list inbox messages across all enabled
    /// folded categories, ordered by `mail_categories.sort_order`, plus legacy
    /// `notifications` / `newsletters` counts.
    pub(crate) fn overview_category_unread(
        &self,
        scope: &OverviewScope<'_>,
        code_cutoff: &str,
    ) -> Result<(CategoryUnreadCounts, Vec<CategoryUnreadItem>), AppError> {
        let presence = super::QueryTablePresence::load(&self.db)?;
        let vis_unread =
            presence.visible_messages("FROM messages m INDEXED BY messages_unread_by_sender");
        let inbox = inbox_pruned_guards(&presence);
        let cat_expr = presence.cat.effective_category_sql("m");
        let in_main = presence.cat.in_main_list_sql("m", "f");
        let mut vals: Vec<Value> = vec![Value::from(code_cutoff.to_owned())];
        let acct = scope.opt_clause("m", &mut vals);
        let mut counts = CategoryUnreadCounts::default();
        let mut statement = self.db.prepare_cached(&format!(
            "WITH unread_by_cat AS (
                 SELECT {cat_expr} AS cat, COUNT(*) AS cnt
                 {vis_unread} AND {inbox} AND m.is_read = 0
                 AND NOT {in_main}{acct}
                 GROUP BY cat
             )
             SELECT u.cat, u.cnt
             FROM unread_by_cat u
             JOIN mail_categories mc ON mc.id = u.cat AND mc.enabled = 1 AND mc.fold_in_focused = 1
             ORDER BY mc.sort_order ASC, mc.created_at ASC, mc.id ASC"
        ))?;
        let rows = statement
            .query_map(params_from_iter(vals), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut items = Vec::with_capacity(rows.len());
        for (cat, count) in rows {
            if count == 0 {
                continue;
            }
            match cat.as_str() {
                "notifications" => counts.notifications = count,
                "newsletters" => counts.newsletters = count,
                _ => {}
            }
            if let Some(parsed) = MailCategory::from_db_str(&cat) {
                items.push(CategoryUnreadItem {
                    category: parsed,
                    unread: count,
                });
            }
        }
        Ok((counts, items))
    }

    /// At most `limit` inbox messages received at or after `after`, newest
    /// first, with the text to search for a verification code. Never fetches
    /// a body: it reads only what is already stored.
    pub(crate) fn overview_code_sources(
        &self,
        scope: &OverviewScope<'_>,
        after: &str,
        limit: u32,
        max_text_bytes: usize,
    ) -> Result<Vec<CodeSource>, AppError> {
        let presence = super::QueryTablePresence::load(&self.db)?;
        let vis_folder = presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
        let inbox = inbox_pruned_guards(&presence);
        let max_text_bytes = i64::try_from(max_text_bytes).unwrap_or(i64::MAX);
        let mut vals: Vec<Value> = vec![Value::from(max_text_bytes), Value::from(after.to_owned())];
        let acct = scope.opt_clause("m", &mut vals);
        vals.push(Value::from(i64::from(limit)));
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT m.id, m.account_id, m.folder_id, m.subject, m.from_name, m.from_address,
                    m.received_at, m.body_state, m.preview,
                    (SELECT length(CAST(b.plain_text AS BLOB)) FROM message_bodies b
                      WHERE b.message_id = m.id),
                    (SELECT b.plain_text FROM message_bodies b
                      WHERE b.message_id = m.id AND length(CAST(b.plain_text AS BLOB)) <= ?),
                    m.preview_version,
                    a.protocol_kind
             {vis_folder} AND {inbox} AND m.received_at >= ?{acct}
             ORDER BY m.received_at DESC, m.id DESC LIMIT ?"
        ))?;
        let rows = statement
            .query_map(params_from_iter(vals), |row| {
                let body_state = body_state(&row.get::<_, String>(7)?)?;
                let ready = body_state == BodyState::Ready;
                let preview: String = row.get(8)?;
                let body_size: Option<i64> = row.get(9)?;
                let body: Option<String> = row.get(10)?;
                let preview_version: i64 = row.get(11)?;
                let protocol_kind: Option<String> = row.get(12)?;
                let is_imap = protocol_kind.as_deref().is_none_or(|kind| {
                    crate::accounts::backend::MailBackend::from_db_str(kind)
                        == Some(crate::accounts::backend::MailBackend::ImapSmtp)
                });
                let text = match (ready, body_size) {
                    // A downloaded body with plain text: use it, or skip the
                    // message when it exceeds the detector's budget.
                    (true, Some(_)) => body,
                    (false, _) if is_imap && preview_version == 0 => Some(
                        crate::mail::preview::decode_undecoded_base64_preview(&preview)
                            .unwrap_or(preview),
                    ),
                    _ => Some(preview),
                };
                Ok(CodeSource {
                    email_id: row.get(0)?,
                    account_id: row.get(1)?,
                    folder_id: row.get(2)?,
                    subject: row.get(3)?,
                    from: MailAddress {
                        name: row.get(4)?,
                        address: row.get(5)?,
                    },
                    received_at: row.get(6)?,
                    body_state,
                    text,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// At most `limit` inbox messages with attachments received at or after
    /// `after`, newest first, each with metadata of its non-inline parts
    /// when its body has been downloaded (empty otherwise).
    pub(crate) fn overview_attachments(
        &self,
        scope: &OverviewScope<'_>,
        after: &str,
        limit: u32,
    ) -> Result<Vec<(EmailSummary, Vec<AttachmentSummary>)>, AppError> {
        let presence = super::QueryTablePresence::load(&self.db)?;
        let vis_folder = presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
        let inbox = inbox_pruned_guards(&presence);
        let summary_cols = presence.summary_columns();
        let mut vals: Vec<Value> = vec![Value::from(after.to_owned())];
        let acct = scope.opt_clause("m", &mut vals);
        vals.push(Value::from(i64::from(limit)));
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT {summary_cols} {vis_folder} AND {inbox} AND m.has_attachment = 1
             AND m.received_at >= ?{acct} ORDER BY m.received_at DESC, m.id DESC LIMIT ?"
        ))?;
        let mut items = statement
            .query_map(params_from_iter(vals), summary)?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .collect::<Result<Vec<_>, AppError>>()?;
        drop(statement);
        self.attach_snoozes(&mut items)?;
        self.attach_tags(&mut items)?;
        let mut parts = self.db.prepare_cached(
            "SELECT part_index, filename, mime_type, size FROM message_parts
             WHERE message_id = ?1 AND is_inline = 0
             ORDER BY part_index LIMIT ?2",
        )?;
        items
            .into_iter()
            .map(|item| {
                let id = item.id.clone();
                let attachments = parts
                    .query_map(params![&id, MAX_FILE_NAMES], |row| {
                        let index: i64 = row.get(0)?;
                        let mime_type: String = row.get(2)?;
                        let size: i64 = row.get(3)?;
                        let size = u64::try_from(size)
                            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(3, size))?;
                        let filename = row
                            .get::<_, Option<String>>(1)?
                            .map(|name| repair_attachment_name(&name, &mime_type))
                            .unwrap_or_default();
                        Ok(AttachmentSummary {
                            id: format!("{id}:{index}"),
                            filename,
                            mime_type,
                            size,
                            is_inline: false,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((item, attachments))
            })
            .collect()
    }

    /// Inbox mail received in each half-open range `[bounds[i], bounds[i + 1])`,
    /// locally archived mail included. Each count is a range scan on
    /// `messages_by_folder`.
    pub(crate) fn overview_received(
        &self,
        scope: &OverviewScope<'_>,
        bounds: &[String],
    ) -> Result<Vec<u32>, AppError> {
        let filter = OverviewScope::clause("m", 3);
        let mut statement = self.db.prepare(&format!(
            "SELECT COUNT(*) {VISIBLE_MESSAGES} {filter} AND {RECEIVED}
             AND m.received_at >= ?1 AND m.received_at < ?2"
        ))?;
        bounds
            .windows(2)
            .map(|range| {
                Ok(statement
                    .query_row(params![range[0], range[1], scope.json], |row| row.get(0))?)
            })
            .collect()
    }

    /// Inbox mail received in `[from, to)` as the inbox lists it (locally
    /// archived mail left out), and how many of those are unread.
    pub(crate) fn overview_inbox_unread(
        &self,
        scope: &OverviewScope<'_>,
        from: &str,
        to: &str,
    ) -> Result<(u32, u32), AppError> {
        let filter = OverviewScope::clause("m", 3);
        Ok(self.db.query_row(
            &format!(
                "SELECT COUNT(*), COALESCE(SUM(m.is_read = 0), 0) {VISIBLE_MESSAGES} {filter} AND {RECEIVED}
                 AND NOT {} AND NOT {} AND NOT {} AND m.received_at >= ?1 AND m.received_at < ?2",
                archived_sql!(),
                snoozed_sql!(),
                set_aside_sql!()
            ),
            params![from, to, scope.json],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// Messages of the unified Sent view in `[from, to)`: sent-role folder
    /// rows plus local Sent copies. A local copy matched to its server copy
    /// has `server_copy_message_id` set and leaves [`LOCAL_COPIES`], exactly
    /// as in the Sent list, so each sent message counts once.
    pub(crate) fn overview_sent(
        &self,
        scope: &OverviewScope<'_>,
        from: &str,
        to: &str,
    ) -> Result<u32, AppError> {
        let remote = OverviewScope::clause("m", 3);
        let local = OverviewScope::clause("o", 3);
        Ok(self.db.query_row(
            &format!(
                "SELECT (SELECT COUNT(*) {VISIBLE_MESSAGES} {remote} AND {SENT}
                         AND m.received_at >= ?1 AND m.received_at < ?2)
                      + (SELECT COUNT(*) {LOCAL_COPIES} {local}
                         AND o.accepted_at >= ?1 AND o.accepted_at < ?2)"
            ),
            params![from, to, scope.json],
            |row| row.get(0),
        )?)
    }

    /// Whether the cache holds every inbox and Sent message from
    /// `window_start_by` on. Only accounts that sync and backfill participate:
    /// each needs a current inbox, and every selectable inbox and sent-role
    /// folder of the current mailbox source needs a generation that started
    /// its window on or before `window_start_by` (`YYYY-MM-DD`), finished at
    /// least one uncapped sync round and is not capped. Local containers and
    /// pull-only backends without those cursors cannot hold the answer false.
    /// Unlike the list's `Coverage.headersComplete`, a round in progress does
    /// not clear it, so the answer holds steady while folders sync.
    pub(crate) fn overview_history_complete(
        &self,
        scope: &OverviewScope<'_>,
        window_start_by: &str,
    ) -> Result<bool, AppError> {
        let mut account_ids = self.account_ids()?;
        if let Some(ids) = scope.ids {
            account_ids.retain(|id| ids.contains(id));
        }
        if account_ids.is_empty() {
            return Ok(false);
        }
        for account_id in account_ids {
            let capabilities = self.account_capabilities(&account_id)?;
            // Backends that never sync or backfill (local containers, and POP3
            // for history) have no remote inbox or cursor to wait for. They
            // must not hold the global answer at false.
            if !capabilities.supports_sync || !capabilities.supports_backfill {
                continue;
            }
            let source: String = self.db.query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [&account_id],
                |row| row.get(0),
            )?;
            let has_inbox: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM folders f
                 WHERE f.account_id = ?1 AND f.mailbox_source_id = ?2
                   AND f.selectable = 1 AND f.origin = 'remote' AND f.role = 'inbox')",
                params![account_id, source],
                |row| row.get(0),
            )?;
            if !has_inbox {
                return Ok(false);
            }
            let incomplete: bool = self.db.query_row(
                "SELECT EXISTS(
                   SELECT 1 FROM folders f
                   LEFT JOIN folder_sync_cursors c ON c.folder_id = f.id
                   WHERE f.account_id = ?1 AND f.mailbox_source_id = ?2
                     AND f.selectable = 1 AND f.origin = 'remote' AND f.role IN ('inbox', 'sent')
                     AND (c.folder_id IS NULL OR c.history_complete = 0 OR c.window_capped = 1
                          OR c.window_start > ?3))",
                params![account_id, source, window_start_by],
                |row| row.get(0),
            )?;
            if incomplete {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Inbox mail received in `[from, to)` per sender, locally archived mail
    /// included.
    pub(crate) fn overview_senders(
        &self,
        scope: &OverviewScope<'_>,
        from: &str,
        to: &str,
    ) -> Result<Vec<SenderCount>, AppError> {
        let filter = OverviewScope::clause("m", 3);
        let mut statement = self.db.prepare(&format!(
            "SELECT lower(m.from_address), COUNT(*), MAX(m.received_at) {VISIBLE_MESSAGES} {filter}
             AND {RECEIVED} AND m.received_at >= ?1 AND m.received_at < ?2
             AND m.from_address <> '' GROUP BY lower(m.from_address)"
        ))?;
        let rows = statement
            .query_map(params![from, to, scope.json], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The newest non-empty display name of inbox mail from `address`
    /// (lowercased) received in `[from, to)`, with its time. Served by
    /// `messages_by_sender`.
    pub(crate) fn overview_sender_name(
        &self,
        scope: &OverviewScope<'_>,
        address: &str,
        from: &str,
        to: &str,
    ) -> Result<Option<(String, String)>, AppError> {
        let filter = OverviewScope::clause("m", 4);
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT m.from_name, m.received_at {VISIBLE_MESSAGES} {filter} AND f.role = 'inbox'
             AND lower(m.from_address) = ?1 AND m.received_at >= ?2 AND m.received_at < ?3
             AND COALESCE(m.from_name, '') <> ''
             ORDER BY m.received_at DESC, m.id DESC LIMIT 1"
        ))?;
        Ok(statement
            .query_row(params![address, from, to, scope.json], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?)
    }

    /// Every recipient of the Sent view's messages in `[from, to)`: To and Cc
    /// of server rows, the explicit recipients (Bcc included) of local copies.
    pub(crate) fn overview_sent_recipients(
        &self,
        scope: &OverviewScope<'_>,
        from: &str,
        to: &str,
    ) -> Result<Vec<SentRecipient>, AppError> {
        let remote = OverviewScope::clause("m", 3);
        let local = OverviewScope::clause("o", 3);
        let mut statement = self.db.prepare(&format!(
            "WITH s AS (SELECT m.id, m.received_at, m.to_addresses, m.cc_addresses
                        {VISIBLE_MESSAGES} {remote} AND {SENT}
                        AND m.received_at >= ?1 AND m.received_at < ?2),
                  l AS (SELECT o.id, o.accepted_at, o.envelope {LOCAL_COPIES} {local}
                        AND o.accepted_at >= ?1 AND o.accepted_at < ?2)
             SELECT s.id, lower(json_extract(j.value, '$.address')), json_extract(j.value, '$.name'), s.received_at
               FROM s, json_each(s.to_addresses) j
             UNION ALL
             SELECT s.id, lower(json_extract(j.value, '$.address')), json_extract(j.value, '$.name'), s.received_at
               FROM s, json_each(s.cc_addresses) j
             UNION ALL
             SELECT 'local-sent:' || l.id, lower(j.value), NULL, l.accepted_at
               FROM l, json_each(l.envelope, '$.recipients') j WHERE {EXPLICIT_RECIPIENT}"
        ))?;
        let rows = statement
            .query_map(params![from, to, scope.json], |row| {
                Ok(SentRecipient {
                    message: row.get(0)?,
                    address: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    name: row.get(2)?,
                    at: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter(|row| !row.address.is_empty())
            .collect())
    }

    /// Which of `candidates` (lowercased) any message of the Sent view, at
    /// any time, was addressed to.
    ///
    /// Checks local Sent copies first and then streams visible sent-role rows
    /// in a single pass, stopping as soon as every candidate has been matched
    /// instead of expanding and sorting every historical Sent recipient.
    pub(crate) fn overview_sent_to(
        &self,
        scope: &OverviewScope<'_>,
        candidates: &[String],
    ) -> Result<Vec<String>, AppError> {
        if candidates.is_empty() {
            return Ok(vec![]);
        }
        let mut remaining: HashSet<&str> = candidates
            .iter()
            .map(String::as_str)
            .filter(|address| !address.bytes().any(|byte| byte.is_ascii_uppercase()))
            .collect();
        if remaining.is_empty() {
            return Ok(vec![]);
        }
        let mut matched = BTreeSet::new();
        let local = OverviewScope::clause("o", 1);
        {
            let mut local_statement = self.db.prepare_cached(&format!(
                "WITH l AS (SELECT o.envelope {LOCAL_COPIES} {local})
                 SELECT lower(j.value) FROM l, json_each(l.envelope, '$.recipients') j
                  WHERE {EXPLICIT_RECIPIENT}"
            ))?;
            let mut rows = local_statement.query([scope.json.as_deref()])?;
            while let Some(row) = rows.next()? {
                let Some(address) = row
                    .get_ref(0)?
                    .as_str_or_null()
                    .map_err(|_| AppError::new(crate::ErrorCode::StorageIncompatible))?
                else {
                    continue;
                };
                if let Some(&found) = remaining.get(address) {
                    remaining.remove(found);
                    matched.insert(found.to_owned());
                    if remaining.is_empty() {
                        return Ok(matched.into_iter().collect());
                    }
                }
            }
        }
        let remote = OverviewScope::clause("m", 1);
        let mut remote_statement = self.db.prepare_cached(&format!(
            "SELECT m.to_addresses, m.cc_addresses
             FROM messages m INDEXED BY messages_by_folder
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
             WHERE m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
               {remote} AND {SENT}
             ORDER BY m.received_at DESC, m.id DESC"
        ))?;
        let mut rows = remote_statement.query([scope.json.as_deref()])?;
        while let Some(row) = rows.next()? {
            for column in [0, 1] {
                let raw = row
                    .get_ref(column)?
                    .as_str()
                    .map_err(|_| AppError::new(crate::ErrorCode::StorageIncompatible))?;
                if raw == "[]" {
                    continue;
                }
                let recipients: Vec<SentAddress<'_>> = serde_json::from_str(raw)
                    .map_err(|_| AppError::new(crate::ErrorCode::StorageIncompatible))?;
                for recipient in recipients {
                    let found = if recipient
                        .address
                        .bytes()
                        .all(|byte| !byte.is_ascii_uppercase())
                    {
                        remaining.get(recipient.address.as_ref()).copied()
                    } else {
                        let lower = recipient.address.to_ascii_lowercase();
                        remaining.get(lower.as_str()).copied()
                    };
                    if let Some(found) = found {
                        remaining.remove(found);
                        matched.insert(found.to_owned());
                        if remaining.is_empty() {
                            return Ok(matched.into_iter().collect());
                        }
                    }
                }
            }
        }
        Ok(matched.into_iter().collect())
    }

    /// Which of `candidates` (lowercased) appear on any message of the
    /// account in the local cache: as sender, as To / Cc recipient, or as an
    /// SMTP recipient (Bcc included) of a local Sent copy. Used to tell a
    /// first-time recipient from a known correspondent.
    pub(crate) fn known_correspondents(
        &self,
        account_id: &str,
        candidates: &[String],
    ) -> Result<Vec<String>, AppError> {
        let mut by_sender = self.db.prepare_cached(
            "SELECT 1 FROM messages m INDEXED BY messages_by_sender
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
             WHERE m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
               AND m.account_id = ?1 AND lower(m.from_address) = ?2 LIMIT 1",
        )?;
        let mut by_recipient = self.db.prepare_cached(&format!(
            "SELECT 1 {VISIBLE_MESSAGES} AND m.account_id = ?1
             AND (instr(lower(m.to_addresses), ?3) > 0 OR instr(lower(m.cc_addresses), ?3) > 0
                  OR instr(m.to_addresses, '\\u') > 0 OR instr(m.cc_addresses, '\\u') > 0)
             AND (
                 EXISTS (SELECT 1 FROM json_each(m.to_addresses) j
                         WHERE lower(json_extract(j.value, '$.address')) = ?2)
              OR EXISTS (SELECT 1 FROM json_each(m.cc_addresses) j
                         WHERE lower(json_extract(j.value, '$.address')) = ?2)) LIMIT 1"
        ))?;
        let mut by_copy = self.db.prepare_cached(&format!(
            "SELECT 1 {LOCAL_COPIES} AND o.account_id = ?1 AND EXISTS (
                 SELECT 1 FROM json_each(o.envelope, '$.recipients') j WHERE {EXPLICIT_RECIPIENT} AND lower(j.value) = ?2) LIMIT 1"
        ))?;
        let mut known = Vec::new();
        for address in candidates {
            let probe = super::json_escaped_address_probe(address);
            let args = params![account_id, address];
            if by_sender.exists(args)?
                || by_recipient.exists(params![account_id, address, probe])?
                || by_copy.exists(args)?
            {
                known.push(address.clone());
            }
        }
        Ok(known)
    }

    /// Every account's own addresses (primary and aliases), lowercased.
    pub(crate) fn overview_own_addresses(&self) -> Result<Vec<String>, AppError> {
        self.own_addresses(None)
    }

    /// Awakened snoozed messages awaiting acknowledgement plus upcoming snooze
    /// counts for today and the earliest due instant.
    pub(crate) fn overview_snoozes(
        &self,
        scope: &OverviewScope<'_>,
        today_end: &str,
        limit: u32,
    ) -> Result<SnoozeOverviewRows, AppError> {
        if !self.has_any_snoozes()? && !self.has_any_reply_watches()? {
            return Ok(SnoozeOverviewRows::default());
        }
        let filter = OverviewScope::clause("m", 2);
        let archived = archived_sql!();
        let set_aside = set_aside_sql!();
        let blocked = blocked_sql!();
        let sort_col = SUMMARY_LEN + 1;
        let mut stmt = self.db.prepare(&format!(
            "SELECT * FROM (
                 SELECT {SUMMARY_COLUMNS}, {AWAKENED_SORT_AT} AS awakened_sort
                 {AWAKENED_MESSAGES_BY_OBJECT}
                 AND s.reminder_dismissed = 0 AND {NOT_MOVING} AND NOT {archived} AND NOT {set_aside} AND NOT {blocked} {filter}
                 UNION ALL
                 SELECT {SUMMARY_COLUMNS}, {AWAKENED_SORT_AT} AS awakened_sort
                 {AWAKENED_MESSAGES_BY_ID}
                 AND s.reminder_dismissed = 0 AND {NOT_MOVING} AND NOT {archived} AND NOT {set_aside} AND NOT {blocked} {filter}
             )
             ORDER BY {sort_col} DESC, 1 DESC
             LIMIT ?1"
        ))?;
        let mut awakened = stmt
            .query_map(params![limit, scope.json], summary)?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .collect::<Result<Vec<_>, AppError>>()?;
        drop(stmt);
        self.attach_snoozes(&mut awakened)?;
        self.attach_reply_watches(&mut awakened)?;
        self.attach_tags(&mut awakened)?;

        let filter = OverviewScope::clause("m", 2);
        let (active_count, due_today_count, next_due_at): (u32, u32, Option<String>) =
            self.db.query_row(
                &format!(
                    "WITH active AS (
                         SELECT s.snoozed_until
                         {SNOOZED_MESSAGES_BY_OBJECT}
                         AND {NOT_MOVING} AND NOT {archived} AND NOT {blocked} {filter}
                         UNION ALL
                         SELECT s.snoozed_until
                         {SNOOZED_MESSAGES_BY_ID}
                         AND {NOT_MOVING} AND NOT {archived} AND NOT {blocked} {filter}
                     )
                     SELECT
                         COUNT(*),
                         COALESCE(SUM(CASE WHEN snoozed_until < ?1 THEN 1 ELSE 0 END), 0),
                         MIN(snoozed_until)
                     FROM active"
                ),
                params![today_end, scope.json],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;

        let (overdue_watches, active_watch_count, next_watch_due_at) = if self
            .has_any_reply_watches()?
        {
            let m_filter = OverviewScope::clause("m", 2);
            let o_filter = OverviewScope::clause("o", 2);
            let mut watch_stmt = self.db.prepare(&format!(
                "SELECT * FROM (
                         SELECT {SUMMARY_COLUMNS}, {OVERDUE_WATCH_SORT_AT} AS watch_sort
                         {ALL_OVERDUE_WATCH_MESSAGES_BY_OBJECT}
                         AND {NOT_MOVING} {m_filter}
                         UNION ALL
                         SELECT {SUMMARY_COLUMNS}, {OVERDUE_WATCH_SORT_AT} AS watch_sort
                         {ALL_OVERDUE_WATCH_MESSAGES_BY_ID}
                         AND {NOT_MOVING} {m_filter}
                         UNION ALL
                         SELECT {LOCAL_SUMMARY_COLUMNS}, {OVERDUE_WATCH_LOCAL_SORT_AT} AS watch_sort
                         {OVERDUE_WATCH_LOCAL_BY_ID}
                         {o_filter}
                     )
                     ORDER BY {sort_col} DESC, 1 DESC
                     LIMIT ?1"
            ))?;
            let mut overdue = watch_stmt
                .query_map(params![limit, scope.json], summary)?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .collect::<Result<Vec<_>, AppError>>()?;
            drop(watch_stmt);
            self.attach_reply_watches(&mut overdue)?;
            self.attach_tags(&mut overdue)?;

            let m_filter = OverviewScope::clause("m", 1);
            let o_filter = OverviewScope::clause("o", 1);
            let (w_active, w_next): (u32, Option<String>) = self.db.query_row(
                    &format!(
                        "WITH active AS (
                             SELECT w.due_at {ACTIVE_WATCH_MESSAGES_BY_OBJECT} AND {NOT_MOVING} {m_filter}
                             UNION ALL
                             SELECT w.due_at {ACTIVE_WATCH_MESSAGES_BY_ID} AND {NOT_MOVING} {m_filter}
                             UNION ALL
                             SELECT w.due_at {ACTIVE_WATCH_LOCAL_BY_ID} {o_filter}
                         )
                         SELECT COUNT(*), MIN(due_at) FROM active"
                    ),
                    params![scope.json],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
            (overdue, w_active, w_next)
        } else {
            (Vec::new(), 0, None)
        };

        Ok(SnoozeOverviewRows {
            awakened,
            due_today_count,
            active_count,
            next_due_at,
            overdue_watches,
            active_watch_count,
            next_watch_due_at,
        })
    }

    /// Pending calendar events (today through +7d) and action items from recent
    /// visible inbox messages: merges cached L2 extractions with bounded L0 `.ics`
    /// parsing from locally cached `.eml` blobs (`<= 2 MiB`, max 10 candidates).
    pub(crate) fn overview_action_items(
        &self,
        scope: &OverviewScope<'_>,
        since_14d: &str,
        today_start_dt: DateTime<Utc>,
        today_end_dt: DateTime<Utc>,
        upcoming_end_dt: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<(EmailSummary, DetectedActionItem)>, AppError> {
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        enum EventStart {
            AllDay(NaiveDate),
            Instant(DateTime<Utc>),
        }

        // Noon of the local day matches the exact local calendar date across
        // UTC-11 through UTC+12 (including UTC+8 where `today_start_dt` is
        // 16:00Z of the previous UTC date).
        let today_local_date = (today_start_dt + Duration::hours(12)).date_naive();
        let upcoming_local_date = (upcoming_end_dt + Duration::hours(12)).date_naive();

        let parse_start = |item: &DetectedActionItem| -> Option<EventStart> {
            let start = item.start_at.as_deref()?;
            if item.all_day || start.len() == 10 {
                let date = start.get(..10)?;
                NaiveDate::parse_from_str(date, "%Y-%m-%d")
                    .ok()
                    .map(EventStart::AllDay)
            } else {
                DateTime::parse_from_rfc3339(start)
                    .ok()
                    .map(|dt| EventStart::Instant(dt.with_timezone(&Utc)))
            }
        };
        let event_in_window = |item: &DetectedActionItem| -> bool {
            if item.kind == ActionItemKind::Task {
                return true;
            }
            match parse_start(item) {
                Some(EventStart::AllDay(date)) => {
                    date >= today_local_date && date < upcoming_local_date
                }
                Some(EventStart::Instant(dt)) => dt >= today_start_dt && dt < upcoming_end_dt,
                None => false,
            }
        };
        let is_today_event = |item: &DetectedActionItem| -> bool {
            if item.kind != ActionItemKind::Event {
                return false;
            }
            match parse_start(item) {
                Some(EventStart::AllDay(date)) => date == today_local_date,
                Some(EventStart::Instant(dt)) => dt >= today_start_dt && dt < today_end_dt,
                None => false,
            }
        };
        let sort_instant = |item: &DetectedActionItem| -> Option<DateTime<Utc>> {
            match parse_start(item)? {
                EventStart::AllDay(date) => {
                    let day_delta = (date - today_local_date).num_days();
                    Some(today_start_dt + Duration::days(day_delta))
                }
                EventStart::Instant(dt) => Some(dt),
            }
        };

        let mut collected: Vec<(EmailSummary, DetectedActionItem)> = Vec::new();
        let mut seen: HashSet<(String, String)> = HashSet::new();
        // Track every L0 `.ics` start per email — including cancelled, added, or
        // dismissed invites — so a cached L2 AI extraction never resurrects them.
        let mut l0_starts: HashSet<(String, EventStart)> = HashSet::new();

        let presence = super::QueryTablePresence::load(&self.db)?;
        let vis_folder = presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
        let inbox = inbox_pruned_guards(&presence);
        let summary_cols = presence.summary_columns();

        // 1. L0 `.ics` invites from locally cached inbox messages (bounded).
        // Use an O(1) empty-table gate instead of scanning `message_parts` by
        // unindexed `mime_type` / `filename`; recent 14-day inbox rows probe
        // `message_parts` by PK below.
        let has_any_parts: bool = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM message_parts)")?
            .query_row([], |r| r.get(0))?;
        let ics_emails = if has_any_parts {
            let mut ics_vals: Vec<Value> = vec![Value::from(since_14d.to_owned())];
            let ics_acct = scope.opt_clause("m", &mut ics_vals);
            ics_vals.push(Value::from(i64::from(MAX_ICS_CANDIDATES)));
            let mut ics_stmt = self.db.prepare_cached(&format!(
                "SELECT {summary_cols}
                 {vis_folder} AND {inbox} AND m.received_at >= ?{ics_acct}
                 AND EXISTS (
                     SELECT 1 FROM message_parts p
                     WHERE p.message_id = m.id
                       AND (lower(p.mime_type) LIKE 'text/calendar%' OR lower(p.filename) LIKE '%.ics')
                 )
                 AND EXISTS (
                     SELECT 1 FROM message_bodies b
                     WHERE b.message_id = m.id AND b.raw_size <= {MAX_ICS_RAW_BYTES}
                 )
                 ORDER BY m.received_at DESC, m.id DESC
                 LIMIT ?"
            ))?;
            ics_stmt
                .query_map(params_from_iter(ics_vals), summary)?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .collect::<Result<Vec<_>, AppError>>()?
        } else {
            Vec::new()
        };
        for email in ics_emails {
            let Ok(identity) = self.body_identity(&email.id) else {
                continue;
            };
            let Ok(Some(blob)) = self.body_raw(&identity) else {
                continue;
            };
            let Ok(raw) = self.blobs.read(&blob) else {
                continue;
            };
            let mut items = calendar::extract_ics_from_eml(&raw);
            if items.is_empty() {
                continue;
            }
            let states = self
                .action_states_for_message(&email.id)
                .unwrap_or_default();
            for item in &mut items {
                if let Some(status) = states.get(&item.id) {
                    item.status = *status;
                }
            }
            for item in items {
                if let Some(start) = parse_start(&item) {
                    l0_starts.insert((email.id.clone(), start));
                }
                if item.status != ActionItemStatus::Pending || item.cancelled {
                    continue;
                }
                if !event_in_window(&item) {
                    continue;
                }
                if seen.insert((email.id.clone(), item.id.clone())) {
                    collected.push((email.clone(), item));
                }
            }
        }

        // 2. Cached L2 AI extractions for recent visible inbox messages.
        let has_l2_extractions: bool = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM message_action_extractions)")?
            .query_row([], |r| r.get(0))?;
        let l2_rows: Vec<(EmailSummary, String)> = if has_l2_extractions {
            let vis_l2 = presence.visible_messages(
                "FROM message_action_extractions e CROSS JOIN messages m ON m.id = e.message_id",
            );
            let mut l2_vals: Vec<Value> = vec![Value::from(since_14d.to_owned())];
            let l2_acct = scope.opt_clause("m", &mut l2_vals);
            l2_vals.push(Value::from(i64::from(MAX_ACTION_EXTRACTION_ROWS)));
            let mut l2_stmt = self.db.prepare_cached(&format!(
                "SELECT {summary_cols}, e.items_json
                 {vis_l2} AND {inbox} AND m.received_at >= ?{l2_acct}
                 ORDER BY m.received_at DESC, m.id DESC
                 LIMIT ?"
            ))?;
            l2_stmt
                .query_map(params_from_iter(l2_vals), |row| {
                    let email = summary(row)?;
                    let items_json: String = row.get(SUMMARY_LEN)?;
                    Ok((email, items_json))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .map(|(email, json)| Ok((email?, json)))
                .collect::<Result<Vec<_>, AppError>>()?
        } else {
            Vec::new()
        };
        for (email, items_json) in l2_rows {
            let Ok(mut items) = serde_json::from_str::<Vec<DetectedActionItem>>(&items_json) else {
                continue;
            };
            let states = self
                .action_states_for_message(&email.id)
                .unwrap_or_default();
            for item in &mut items {
                if let Some(status) = states.get(&item.id) {
                    item.status = *status;
                }
            }
            for item in items {
                if item.status != ActionItemStatus::Pending || item.cancelled {
                    continue;
                }
                if !event_in_window(&item) {
                    continue;
                }
                // Skip AI duplicate of any L0 `.ics` event (active, added, dismissed, or cancelled) on the same email.
                let dup_l0 = item.source == ActionItemSource::Ai
                    && item.kind == ActionItemKind::Event
                    && parse_start(&item)
                        .is_some_and(|start| l0_starts.contains(&(email.id.clone(), start)));
                if dup_l0 {
                    continue;
                }
                if seen.insert((email.id.clone(), item.id.clone())) {
                    collected.push((email.clone(), item));
                }
            }
        }

        collected.sort_by(|(ea, ia), (eb, ib)| {
            let rank = |item: &DetectedActionItem| -> u8 {
                if is_today_event(item) {
                    0
                } else if item.kind == ActionItemKind::Event {
                    1
                } else {
                    2
                }
            };
            rank(ia)
                .cmp(&rank(ib))
                .then_with(|| match (ia.kind, ib.kind) {
                    (ActionItemKind::Event, ActionItemKind::Event) => {
                        sort_instant(ia).cmp(&sort_instant(ib))
                    }
                    _ => eb.received_at.cmp(&ea.received_at),
                })
                .then_with(|| ea.id.cmp(&eb.id))
        });
        collected.truncate(limit);
        let mut summaries: Vec<EmailSummary> =
            collected.iter().map(|(email, _)| email.clone()).collect();
        self.attach_snoozes(&mut summaries)?;
        self.attach_tags(&mut summaries)?;
        Ok(summaries
            .into_iter()
            .zip(collected.into_iter().map(|(_, item)| item))
            .collect())
    }
}

fn awaiting_reply_predicates_sql(cat_expr: &str, since_param: &str, own_param: &str) -> String {
    let key_expr = "(SELECT archive_key FROM organization_keys WHERE message_id=m.id)";
    format!(
        "m.is_read = 1
         AND m.is_replied = 0
         AND m.received_at >= {since_param}
         AND {cat_expr} = 'personal'
         AND COALESCE(m.list_unsubscribe, '') = ''
         AND m.is_code_candidate = 0
         AND m.from_address <> ''
         AND lower(m.from_address) NOT IN (SELECT value FROM json_each({own_param}))
         AND lower(m.from_address) NOT LIKE 'noreply@%'
         AND lower(m.from_address) NOT LIKE 'no-reply@%'
         AND lower(m.from_address) NOT LIKE 'donotreply@%'
         AND lower(m.from_address) NOT LIKE 'do-not-reply@%'
         AND lower(m.from_address) NOT LIKE 'mailer-daemon@%'
         AND lower(m.from_address) NOT LIKE 'postmaster@%'
         AND lower(m.from_address) NOT LIKE 'bounce%@%'
         AND lower(m.from_address) NOT LIKE 'notifications@%'
         AND EXISTS (
             SELECT 1 FROM json_each(m.to_addresses) j
             WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each({own_param}))
         )
         AND NOT EXISTS (
             SELECT 1 FROM message_reply_dismissals rd
             WHERE rd.account_id = m.account_id
               AND rd.mailbox_source_id = m.mailbox_source_id
               AND rd.archive_key = {key_expr}
         )
         AND (
             m.conversation_id IS NULL
             OR NOT EXISTS (
                 SELECT 1 FROM messages r INDEXED BY messages_by_conversation
                 JOIN folders rf
                   ON rf.id = r.folder_id
                  AND rf.account_id = r.account_id
                  AND rf.mailbox_source_id = r.mailbox_source_id
                 WHERE r.account_id = m.account_id
                   AND r.mailbox_source_id = m.mailbox_source_id
                   AND r.conversation_id IS NOT NULL
                   AND r.conversation_id = m.conversation_id
                   AND r.remote_state = 'present' AND r.id NOT IN (SELECT message_id FROM message_move_resolutions)
                   AND rf.selectable = 1
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = r.id)
                   AND (r.received_at > m.received_at OR (r.received_at = m.received_at AND r.id > m.id))
                   AND (
                       rf.role IN ('inbox', 'sent')
                       OR (
                           COALESCE(rf.role, '') NOT IN ('drafts', 'junk', 'trash')
                           AND lower(r.from_address) IN (SELECT value FROM json_each({own_param}))
                       )
                   )
             )
         )
         AND NOT EXISTS (
             SELECT 1 FROM outbox o
             WHERE o.account_id = m.account_id
               AND o.state IN ('queued', 'sending', 'accepted')
               AND o.deleted_locally_at IS NULL
               AND COALESCE(o.accepted_at, o.created_at) >= m.received_at
               AND EXISTS (
                   SELECT 1 FROM json_each(o.envelope, '$.recipients') j
                   WHERE lower(j.value) = lower(m.from_address)
               )
         )"
    )
}

/// Checks whether a single message currently qualifies as a passive 14-day
/// awaiting-your-reply Inbox item (matching `Storage::overview_awaiting_replies`).
pub(crate) fn is_awaiting_reply_email_on(
    db: &rusqlite::Connection,
    email_id: &str,
    account_id: &str,
    since_14d: &str,
) -> Result<bool, AppError> {
    let scope_ids = [account_id.to_owned()];
    let own = super::super::identities::own_addresses_on(db, Some(&scope_ids))?;
    if own.is_empty() {
        return Ok(false);
    }
    let own_json =
        serde_json::to_string(&own).map_err(|_| AppError::new(crate::ErrorCode::Internal))?;
    let presence = super::QueryTablePresence::load(db)?;
    let vis = presence.visible_messages("FROM messages m");
    let inbox = inbox_pruned_guards(&presence);
    let cat_expr = presence.cat.effective_category_sql("m");
    let predicates = awaiting_reply_predicates_sql(&cat_expr, "?2", "?3");
    let matched: bool = db
        .prepare_cached(&format!(
            "SELECT EXISTS(
                 SELECT 1 {vis}
                 AND m.id = ?1
                 AND {inbox}
                 AND {predicates}
             )"
        ))?
        .query_row(params![email_id, since_14d, own_json], |r| r.get(0))?;
    Ok(matched)
}

impl Storage {
    /// Read personal inbox messages sent directly to one of the user's own
    /// addresses in the last 14 days that have no newer thread reply, no local
    /// outbox reply, and were not dismissed via `message_reply_dismissals`.
    pub(crate) fn overview_awaiting_replies(
        &self,
        scope: &OverviewScope<'_>,
        since_14d: &str,
        limit: u32,
    ) -> Result<Vec<(EmailSummary, Option<String>)>, AppError> {
        let own = self.own_addresses(scope.ids)?;
        if own.is_empty() {
            return Ok(Vec::new());
        }
        let own_json =
            serde_json::to_string(&own).map_err(|_| AppError::new(crate::ErrorCode::Internal))?;
        let presence = super::QueryTablePresence::load(&self.db)?;
        let vis_folder = presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
        let inbox = inbox_pruned_guards(&presence);
        let summary_cols = presence.summary_columns();
        let cat_expr = presence.cat.effective_category_sql("m");
        let filter = OverviewScope::clause("m", 3);
        let predicates = awaiting_reply_predicates_sql(&cat_expr, "?1", "?4");
        let mut stmt = self.db.prepare_cached(&format!(
            "SELECT {summary_cols}
             {vis_folder} {filter} AND {inbox}
             AND {predicates}
             ORDER BY m.received_at DESC, m.id DESC
             LIMIT ?2"
        ))?;
        let mut items = stmt
            .query_map(params![since_14d, limit, scope.json, own_json], summary)?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .collect::<Result<Vec<_>, AppError>>()?;
        drop(stmt);
        self.attach_snoozes(&mut items)?;
        self.attach_tags(&mut items)?;
        let mut draft_stmt = self.db.prepare_cached(
            "SELECT id FROM drafts
             WHERE account_id = ?1 AND source_email_id = ?2 AND kind IN ('reply', 'replyAll')
             ORDER BY updated_at DESC LIMIT 1",
        )?;
        items
            .into_iter()
            .map(|item| {
                let draft_id: Option<String> = draft_stmt
                    .query_row(params![&item.account_id, &item.id], |row| row.get(0))
                    .optional()?;
                Ok((item, draft_id))
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct SentAddress<'a> {
    #[serde(borrow)]
    address: Cow<'a, str>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorCode;

    #[test]
    fn overview_sent_to_matches_visible_sent_to_cc_and_explicit_local_recipients() {
        let directory = tempfile::tempdir().unwrap();
        let store = Storage::open(directory.path()).unwrap();
        store
            .db
            .execute_batch(
                r#"INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
                     VALUES ('account', 1, 'Test', 'me@example.test', 'source', 't', 't');
                 INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role,
                     selectable, attributes, unread_count, total_count, synced_at)
                     VALUES ('sent', 'account', 'source', 'Sent', 'Sent', 'sent', 1, '[]', 0, 1, 't'),
                            ('inbox', 'account', 'source', 'INBOX', 'Inbox', 'inbox', 1, '[]', 0, 1, 't');
                 INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                     subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                     is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
                     VALUES ('sent-visible', 'account', 'source', 'sent', 1, 1, 'sent', 'me@example.test',
                             '[{"address":"TO@example.test"},{"address":"escaped\u0040example.test"}]',
                             '[{"address":"CC@example.test"}]',
                             '[]', '2026-12-02T00:00:00.000Z', 0, 0, '[]', 0, 'present', 't'),
                            ('sent-stale', 'account', 'source', 'sent', 1, 2, 'stale', 'me@example.test',
                             '[{"address":"stale@example.test"}]', '[]',
                             '[]', '2026-12-01T00:00:00.000Z', 0, 0, '[]', 0, 'stale', 't'),
                            ('sent-deleted-locally', 'account', 'source', 'sent', 1, 3, 'del', 'me@example.test',
                             '[{"address":"pending-delete@example.test"}]', '[]',
                             '[]', '2026-12-01T00:00:00.000Z', 0, 0, '[]', 0, 'present', 't'),
                            ('inbox-message', 'account', 'source', 'inbox', 1, 1, 'received', 'me@example.test',
                             '[{"address":"inbox@example.test"}]', '[]',
                             '[]', '2026-12-02T00:00:00.000Z', 0, 0, '[]', 0, 'present', 't');
                 INSERT INTO message_deletions(message_id, batch_id, account_id, mailbox_source_id, folder_id, uid_validity, uid, permanent, due_at, created_at)
                     VALUES ('sent-deleted-locally', 'batch-1', 'account', 'source', 'sent', 1, 3, 0, 't', 't');
                 INSERT INTO outbox(id, account_id, client_mutation_id, queue_canonical, message_id,
                     snapshot_hash, snapshot_size, envelope, subject, recipients_preview, recipient_count,
                     state, server_copy_message_id, not_before, first_queued_at, accepted_at, created_at, updated_at)
                     VALUES ('11111111-1111-4111-8111-111111111111', 'account',
                             '22222222-2222-4222-8222-222222222222', '{}', '<local@example.test>',
                             printf('%064x', 0), 1,
                             '{"recipients":["Explicit@example.test","auto-bcc@example.test"],"explicitRecipientCount":1}',
                             'local', '[]', 1, 'accepted', NULL, 't', 't', 't', 't', 't'),
                            ('33333333-3333-4333-8333-333333333333', 'account',
                             '44444444-4444-4444-8444-444444444444', '{}', '<synced@example.test>',
                             printf('%064x', 0), 1,
                             '{"recipients":["reconciled-only@example.test"],"explicitRecipientCount":1}',
                             'synced', '[]', 1, 'accepted', 'sent-visible', 't', 't', 't', 't', 't');"#,
            )
            .unwrap();
        let candidates = [
            "to@example.test",
            "TO@example.test",
            "cc@example.test",
            "escaped@example.test",
            "explicit@example.test",
            "auto-bcc@example.test",
            "stale@example.test",
            "pending-delete@example.test",
            "reconciled-only@example.test",
            "inbox@example.test",
            "missing@example.test",
            "to@example.test",
        ]
        .map(str::to_owned);
        let all_scope = OverviewScope::default();
        let expected = [
            "cc@example.test",
            "escaped@example.test",
            "explicit@example.test",
            "to@example.test",
        ];
        assert_eq!(
            store.overview_sent_to(&all_scope, &candidates).unwrap(),
            expected,
        );
        let account_ids = ["account".to_owned()];
        let matching_scope = OverviewScope::new(Some(&account_ids)).unwrap();
        assert_eq!(
            store
                .overview_sent_to(&matching_scope, &candidates)
                .unwrap(),
            expected,
        );
        let other_ids = ["other".to_owned()];
        let other_scope = OverviewScope::new(Some(&other_ids)).unwrap();
        assert!(
            store
                .overview_sent_to(&other_scope, &candidates)
                .unwrap()
                .is_empty()
        );
        let empty_ids: [String; 0] = [];
        let empty_scope = OverviewScope::new(Some(&empty_ids)).unwrap();
        assert!(
            store
                .overview_sent_to(&empty_scope, &candidates)
                .unwrap()
                .is_empty()
        );
        assert!(store.overview_sent_to(&all_scope, &[]).unwrap().is_empty());
    }

    #[test]
    fn overview_sent_to_short_circuits_once_all_candidates_match() {
        let directory = tempfile::tempdir().unwrap();
        let store = Storage::open(directory.path()).unwrap();
        store
            .db
            .execute_batch(
                r#"INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
                     VALUES ('account', 1, 'Test', 'me@example.test', 'source', 't', 't');
                 INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role,
                     selectable, attributes, unread_count, total_count, synced_at)
                     VALUES ('sent', 'account', 'source', 'Sent', 'Sent', 'sent', 1, '[]', 0, 2, 't');
                 INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                     subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                     is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
                     VALUES ('sent-newest', 'account', 'source', 'sent', 1, 2, 'newest', 'me@example.test',
                             '[{"address":"recent@example.test"}]', '[]',
                             '[]', '2026-12-10T00:00:00.000Z', 0, 0, '[]', 0, 'present', 't'),
                            ('sent-older-corrupt', 'account', 'source', 'sent', 1, 1, 'older', 'me@example.test',
                             'not-json', '[]',
                             '[]', '2024-01-01T00:00:00.000Z', 0, 0, '[]', 0, 'present', 't');
                 INSERT INTO outbox(id, account_id, client_mutation_id, queue_canonical, message_id,
                     snapshot_hash, snapshot_size, envelope, subject, recipients_preview, recipient_count,
                     state, not_before, first_queued_at, accepted_at, created_at, updated_at)
                     VALUES ('11111111-1111-4111-8111-111111111111', 'account',
                             '22222222-2222-4222-8222-222222222222', '{}', '<local@example.test>',
                             printf('%064x', 0), 1,
                             '{"recipients":["local-hit@example.test"],"explicitRecipientCount":1}',
                             'local', '[]', 1, 'accepted', 't', 't', 't', 't', 't');"#,
            )
            .unwrap();
        let scope = OverviewScope::default();
        // Local Sent copy match short-circuits before scanning `messages` at all.
        assert_eq!(
            store
                .overview_sent_to(&scope, &["local-hit@example.test".to_owned()])
                .unwrap(),
            ["local-hit@example.test"],
        );
        // Newer Sent row match short-circuits before reaching the older corrupt row.
        assert_eq!(
            store
                .overview_sent_to(
                    &scope,
                    &[
                        "local-hit@example.test".to_owned(),
                        "recent@example.test".to_owned(),
                    ],
                )
                .unwrap(),
            ["local-hit@example.test", "recent@example.test"],
        );
        // An unmatched candidate scans past the newer row and surfaces StorageIncompatible.
        let err = store
            .overview_sent_to(&scope, &["never-sent@example.test".to_owned()])
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::StorageIncompatible);
    }
}
