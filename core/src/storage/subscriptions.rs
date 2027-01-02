//! Zero-TEMP-B-TREE streaming subscription aggregation and local unsubscribe state storage.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{OptionalExtension, params, params_from_iter, types::Value};

use super::Storage;
use super::messages::QueryTablePresence;
use crate::accounts::backend::MailBackend;
use crate::error::{AppError, ErrorCode};
use crate::mail::{
    ListSubscriptionsRequest, SubscriptionCapabilities, SubscriptionState, SubscriptionSummary,
    UnsubscribeMethod, unsubscribe,
};

/// Grace period after `unsubscribed_at` before a new incoming message flags `resumed_after_unsubscribe`.
const RESUME_GRACE_HOURS: i64 = 48;
/// Maximum recent messages inspected when resolving an RFC 8058 One-Click target without `email_id`.
const MAX_ONE_CLICK_CANDIDATES: usize = 20;

fn normalize_sender(address: &str) -> Result<String, AppError> {
    let trimmed = address.trim().to_ascii_lowercase();
    if trimmed.is_empty() || !trimmed.contains('@') || trimmed.len() > 320 {
        return Err(AppError::validation("senderAddress"));
    }
    Ok(trimmed)
}

fn utc_millis(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Generates the streaming subscription scan SQL driven explicitly by
/// `messages_by_sender` with zero `GROUP BY` / `ORDER BY` (guaranteeing zero
/// `USE TEMP B-TREE` even without `ANALYZE` statistics).
pub(super) fn subscriptions_scan_sql(
    presence: &QueryTablePresence,
    account_count: Option<usize>,
) -> String {
    let cat_expr = presence.cat.effective_category_sql("m");
    let virtual_mirror = super::folders::virtual_mirror_folder_sql!("f");
    let del_guard = if presence.has_deletions {
        " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)"
    } else {
        ""
    };
    let move_guard = if presence.has_moves {
        " AND NOT EXISTS (SELECT 1 FROM message_moves mv JOIN folders tf ON tf.id = mv.target_folder_id WHERE mv.message_id = m.id AND tf.role IN ('junk', 'trash', 'drafts', 'sent'))"
    } else {
        ""
    };
    let account_guard = match account_count {
        None => String::new(),
        Some(0) => " AND 0 = 1".to_owned(),
        Some(n) => {
            let marks = vec!["?"; n].join(",");
            format!(" AND m.account_id IN ({marks})")
        }
    };
    format!(
        "SELECT lower(m.from_address),
                m.account_id,
                m.id,
                m.from_name,
                m.received_at,
                m.is_read,
                m.list_unsubscribe,
                up.one_click,
                {cat_expr},
                f.role,
                mpi.value
         FROM messages m INDEXED BY messages_by_sender
         CROSS JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
         CROSS JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
         LEFT JOIN message_unsubscribe_post up ON up.message_id = m.id
         LEFT JOIN message_provider_identities mpi ON mpi.message_id = m.id AND mpi.kind = 'gmail_message_id' AND mpi.conflicted = 0
         WHERE m.remote_state = 'present'
           AND m.sync_link_state <> 'local_only'
           AND m.from_address <> ''
           AND f.selectable = 1
           AND f.role NOT IN ('junk', 'trash', 'drafts', 'sent')
           AND NOT {virtual_mirror}
           AND NOT EXISTS (SELECT 1 FROM message_move_resolutions mr WHERE mr.message_id = m.id){del_guard}{move_guard}{account_guard}"
    )
}

#[derive(Clone)]
struct SavedUnsubState {
    method: UnsubscribeMethod,
    unsubscribed_at: String,
}

struct SeenGmailEntry {
    counted_unread: bool,
    is_latest_sample: bool,
}

#[derive(Default)]
struct SenderAcc {
    sender_name: Option<String>,
    total_count: u32,
    unread_count: u32,
    recent_30d_count: u32,
    latest_received_at: Option<String>,
    sample_email_id: Option<String>,
    sample_is_inbox: bool,
    unsubscribe_email_id: Option<String>,
    capabilities: SubscriptionCapabilities,
    has_valid_unsubscribe: bool,
    has_newsletter_category: bool,
    seen_gmail_ids: HashMap<String, SeenGmailEntry>,
}

fn resumed_after(unsubscribed_at: &str, latest_received_at: Option<&str>) -> bool {
    let Some(latest) = latest_received_at else {
        return false;
    };
    let Ok(parsed) = DateTime::parse_from_rfc3339(unsubscribed_at) else {
        return false;
    };
    let grace_dt = parsed.with_timezone(&Utc) + Duration::hours(RESUME_GRACE_HOURS);
    if let Ok(latest_dt) = DateTime::parse_from_rfc3339(latest) {
        return latest_dt.with_timezone(&Utc) > grace_dt;
    }
    let grace = utc_millis(grace_dt);
    latest > grace.as_str()
}

pub(super) fn resolve_one_click_by_id_sql() -> &'static str {
    "SELECT m.id, m.body_state, m.list_unsubscribe, up.one_click,
            b.raw_sha256, b.raw_size
     FROM messages m
     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
     JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
     LEFT JOIN message_unsubscribe_post up ON up.message_id = m.id
     LEFT JOIN message_bodies b ON b.message_id = m.id
     WHERE m.id = ?1 AND m.account_id = ?2 AND lower(m.from_address) = ?3
       AND m.remote_state = 'present' AND m.sync_link_state <> 'local_only'
       AND f.selectable = 1 AND f.role NOT IN ('junk', 'trash', 'drafts', 'sent')
       AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
       AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)"
}

pub(super) fn resolve_one_click_by_sender_sql() -> &'static str {
    "SELECT m.id, m.body_state, m.list_unsubscribe, up.one_click,
            b.raw_sha256, b.raw_size
     FROM messages m INDEXED BY messages_by_sender
     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
     JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
     LEFT JOIN message_unsubscribe_post up ON up.message_id = m.id
     LEFT JOIN message_bodies b ON b.message_id = m.id
     WHERE lower(m.from_address) = ?1 AND m.account_id = ?2
       AND m.remote_state = 'present' AND m.sync_link_state <> 'local_only'
       AND f.selectable = 1 AND f.role NOT IN ('junk', 'trash', 'drafts', 'sent')
       AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
       AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
     ORDER BY m.received_at DESC, m.id DESC
     LIMIT ?3"
}

pub(crate) struct ResolvedOneClickTarget {
    pub(crate) sender_address: String,
    pub(crate) web_url: String,
}

pub(crate) struct OneClickHeaderRepair {
    pub(crate) message_id: String,
    pub(crate) list_unsubscribe: String,
    pub(crate) one_click: bool,
}

impl Storage {
    pub(crate) fn list_subscriptions(
        &self,
        request: &ListSubscriptionsRequest,
        now: DateTime<Utc>,
    ) -> Result<Vec<SubscriptionSummary>, AppError> {
        let backends = self.account_backend_map()?;
        let local_accounts: HashSet<String> = backends
            .iter()
            .filter(|(_, info)| info.backend == MailBackend::Local)
            .map(|(id, _)| id.clone())
            .collect();

        let scoped_ids: Option<Vec<String>> = match (&request.account_id, &request.account_ids) {
            (Some(one), Some(many)) => {
                let filtered = many
                    .iter()
                    .filter(|id| id.as_str() == one.as_str() && !local_accounts.contains(*id))
                    .cloned()
                    .collect();
                Some(filtered)
            }
            (Some(one), None) => {
                if local_accounts.contains(one) {
                    Some(Vec::new())
                } else {
                    Some(vec![one.clone()])
                }
            }
            (None, Some(many)) => Some(
                many.iter()
                    .filter(|id| !local_accounts.contains(*id))
                    .cloned()
                    .collect(),
            ),
            (None, None) => None,
        };

        if matches!(scoped_ids.as_deref(), Some([])) {
            return Ok(Vec::new());
        }

        let own_addresses = self.own_addresses(scoped_ids.as_deref())?;
        let blocked_senders: HashSet<String> = self
            .db
            .prepare_cached("SELECT address FROM sender_rules WHERE is_blocked = 1")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;

        let mut remaining_states: HashMap<(String, String), SavedUnsubState> = HashMap::new();
        {
            let mut stmt = self.db.prepare_cached(
                "SELECT account_id, sender_address, method, unsubscribed_at
                 FROM sender_unsubscribe_states
                 WHERE state = 'unsubscribed'",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                let (account_id, sender_address, method_raw, unsubscribed_at) = row?;
                if local_accounts.contains(&account_id) {
                    continue;
                }
                if let Some(allowed) = scoped_ids.as_deref()
                    && !allowed.iter().any(|id| id == &account_id)
                {
                    continue;
                }
                let method = UnsubscribeMethod::from_db_str(&method_raw)
                    .unwrap_or(UnsubscribeMethod::ManualMarked);
                remaining_states.insert(
                    (account_id, sender_address.to_ascii_lowercase()),
                    SavedUnsubState {
                        method,
                        unsubscribed_at,
                    },
                );
            }
        }

        let presence = QueryTablePresence::load(&self.db)?;
        let sql = subscriptions_scan_sql(&presence, scoped_ids.as_deref().map(<[String]>::len));
        let values: Vec<Value> = scoped_ids
            .as_deref()
            .into_iter()
            .flatten()
            .cloned()
            .map(Value::from)
            .collect();
        let cutoff_30d = utc_millis(now - Duration::days(30));

        let mut out = Vec::new();
        let mut flush_sender = |sender: String, per_account: &mut HashMap<String, SenderAcc>| {
            let is_blocked = blocked_senders.contains(&sender);
            for (account_id, acc) in per_account.drain() {
                let key = (account_id.clone(), sender.clone());
                let saved = remaining_states.remove(&key);
                if !acc.has_valid_unsubscribe && !acc.has_newsletter_category && saved.is_none() {
                    continue;
                }
                let (state, method, unsubscribed_at, resumed_after_unsubscribe) = match saved {
                    Some(s) => {
                        let resumed =
                            resumed_after(&s.unsubscribed_at, acc.latest_received_at.as_deref());
                        (
                            SubscriptionState::Unsubscribed,
                            Some(s.method),
                            Some(s.unsubscribed_at),
                            resumed,
                        )
                    }
                    None => (SubscriptionState::Active, None, None, false),
                };
                out.push(SubscriptionSummary {
                    account_id,
                    sender_address: sender.clone(),
                    sender_name: acc.sender_name,
                    total_count: acc.total_count,
                    unread_count: acc.unread_count,
                    recent_30d_count: acc.recent_30d_count,
                    latest_received_at: acc.latest_received_at,
                    sample_email_id: acc.sample_email_id,
                    unsubscribe_email_id: acc.unsubscribe_email_id,
                    capabilities: acc.capabilities,
                    state,
                    method,
                    unsubscribed_at,
                    resumed_after_unsubscribe,
                    is_blocked,
                });
            }
        };

        let mut current_sender: Option<String> = None;
        let mut per_account: HashMap<String, SenderAcc> = HashMap::new();
        {
            let mut stmt = self.db.prepare(&sql)?;
            let mut rows = stmt.query(params_from_iter(values))?;
            while let Some(row) = rows.next()? {
                let sender_lower: String = row.get(0)?;
                let account_id: String = row.get(1)?;
                if local_accounts.contains(&account_id)
                    || crate::identities::is_own(&own_addresses, &sender_lower)
                {
                    continue;
                }
                if current_sender.as_deref() != Some(sender_lower.as_str())
                    && let Some(prev) = current_sender.replace(sender_lower.clone())
                {
                    flush_sender(prev, &mut per_account);
                }
                let msg_id: String = row.get(2)?;
                let from_name: Option<String> = row.get(3)?;
                let received_at: String = row.get(4)?;
                let is_read: bool = row.get(5)?;
                let raw_unsub: Option<String> = row.get(6)?;
                let raw_post: Option<i64> = row.get(7)?;
                let effective_category: String = row.get(8)?;
                let folder_role: String = row.get(9)?;
                let gmail_msg_id: Option<String> = row.get(10)?;

                let acc = per_account.entry(account_id).or_default();
                let is_first_for_sender = acc.latest_received_at.is_none();
                if is_first_for_sender {
                    acc.latest_received_at = Some(received_at.clone());
                    acc.sample_email_id = Some(msg_id.clone());
                    acc.sample_is_inbox = folder_role == "inbox";
                }
                if acc.sender_name.is_none()
                    && let Some(trimmed) = from_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                {
                    acc.sender_name = Some(trimmed.to_owned());
                }
                let is_duplicate = if let Some(gid) = gmail_msg_id.filter(|s| !s.is_empty()) {
                    if let Some(entry) = acc.seen_gmail_ids.get_mut(&gid) {
                        if !is_read && !entry.counted_unread {
                            acc.unread_count = acc.unread_count.saturating_add(1);
                            entry.counted_unread = true;
                        }
                        if entry.is_latest_sample && !acc.sample_is_inbox && folder_role == "inbox"
                        {
                            acc.sample_email_id = Some(msg_id.clone());
                            acc.sample_is_inbox = true;
                        }
                        true
                    } else {
                        acc.seen_gmail_ids.insert(
                            gid,
                            SeenGmailEntry {
                                counted_unread: !is_read,
                                is_latest_sample: is_first_for_sender,
                            },
                        );
                        false
                    }
                } else {
                    false
                };
                if !is_duplicate {
                    acc.total_count = acc.total_count.saturating_add(1);
                    if !is_read {
                        acc.unread_count = acc.unread_count.saturating_add(1);
                    }
                    if received_at >= cutoff_30d {
                        acc.recent_30d_count = acc.recent_30d_count.saturating_add(1);
                    }
                }
                if effective_category == "newsletters" {
                    acc.has_newsletter_category = true;
                }
                if let Some(raw) = raw_unsub.as_deref().filter(|s| !s.is_empty())
                    && let Some(parsed) =
                        unsubscribe::parse_list_unsubscribe_with_post(raw, raw_post.map(|v| v != 0))
                {
                    let should_replace = !acc.has_valid_unsubscribe
                        || (!acc.capabilities.one_click && parsed.one_click);
                    if should_replace {
                        let web_is_http = parsed
                            .web_url
                            .as_deref()
                            .is_some_and(|u| u.starts_with("http://"));
                        acc.capabilities = SubscriptionCapabilities {
                            one_click: parsed.one_click,
                            web_url: parsed.web_url,
                            web_is_http,
                            mailto_url: parsed.mailto_url,
                        };
                        acc.unsubscribe_email_id = Some(msg_id);
                        acc.has_valid_unsubscribe = true;
                    }
                }
            }
        }
        if let Some(prev) = current_sender.take() {
            flush_sender(prev, &mut per_account);
        }

        // Include persisted unsubscribed senders whose historical mail was all moved/deleted.
        for ((account_id, sender_address), saved) in remaining_states {
            let is_blocked = blocked_senders.contains(&sender_address);
            out.push(SubscriptionSummary {
                account_id,
                sender_address,
                sender_name: None,
                total_count: 0,
                unread_count: 0,
                recent_30d_count: 0,
                latest_received_at: None,
                sample_email_id: None,
                unsubscribe_email_id: None,
                capabilities: SubscriptionCapabilities::default(),
                state: SubscriptionState::Unsubscribed,
                method: Some(saved.method),
                unsubscribed_at: Some(saved.unsubscribed_at),
                resumed_after_unsubscribe: false,
                is_blocked,
            });
        }

        out.sort_by(|a, b| {
            b.total_count
                .cmp(&a.total_count)
                .then_with(|| b.latest_received_at.cmp(&a.latest_received_at))
                .then_with(|| a.sender_address.cmp(&b.sender_address))
                .then_with(|| a.account_id.cmp(&b.account_id))
        });
        Ok(out)
    }

    pub(crate) fn set_subscription_state(
        &mut self,
        account_id: &str,
        sender_address: &str,
        state: SubscriptionState,
        method: Option<UnsubscribeMethod>,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        let sender = normalize_sender(sender_address)?;
        let account_exists: bool = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM accounts WHERE id = ?1)")?
            .query_row([account_id], |r| r.get(0))?;
        if !account_exists {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        match state {
            SubscriptionState::Active => {
                self.db.execute(
                    "DELETE FROM sender_unsubscribe_states
                     WHERE account_id = ?1 AND sender_address = ?2",
                    params![account_id, sender],
                )?;
            }
            SubscriptionState::Unsubscribed => {
                let ts = utc_millis(now);
                let method = method.unwrap_or(UnsubscribeMethod::ManualMarked);
                self.db.execute(
                    "INSERT INTO sender_unsubscribe_states
                        (account_id, sender_address, state, method, unsubscribed_at, updated_at)
                     VALUES (?1, ?2, 'unsubscribed', ?3, ?4, ?4)
                     ON CONFLICT(account_id, sender_address) DO UPDATE SET
                        state = 'unsubscribed',
                        method = excluded.method,
                        unsubscribed_at = excluded.unsubscribed_at,
                        updated_at = excluded.updated_at",
                    params![account_id, sender, method.as_db_str(), ts],
                )?;
            }
        }
        Ok(())
    }

    /// Resolves and validates the target RFC 8058 One-Click HTTPS URL strictly
    /// from locally stored message headers on a read-only connection (never from
    /// untrusted IPC input). Any lazily extracted blob headers are returned as
    /// `OneClickHeaderRepair` entries so the caller only takes the writer lock
    /// for short single-row writes.
    pub(crate) fn resolve_one_click_target_readonly(
        &self,
        account_id: &str,
        sender_address: &str,
        email_id: Option<&str>,
    ) -> Result<(Option<ResolvedOneClickTarget>, Vec<OneClickHeaderRepair>), AppError> {
        let sender = normalize_sender(sender_address)?;
        let backend = self.account_backend(account_id)?;
        if backend.backend == MailBackend::Local {
            return Ok((None, Vec::new()));
        }
        let own = self.own_addresses(Some(&[account_id.to_owned()]))?;
        if crate::identities::is_own(&own, &sender) {
            return Ok((None, Vec::new()));
        }

        type Candidate = (
            String,
            String,
            Option<String>,
            Option<i64>,
            Option<String>,
            Option<i64>,
        );
        let candidates: Vec<Candidate> = if let Some(eid) = email_id {
            let row = self
                .db
                .prepare_cached(resolve_one_click_by_id_sql())?
                .query_row(params![eid, account_id, sender], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                })
                .optional()?;
            row.into_iter().collect()
        } else {
            let mut stmt = self.db.prepare_cached(resolve_one_click_by_sender_sql())?;
            stmt.query_map(
                params![sender, account_id, MAX_ONE_CLICK_CANDIDATES as i64],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut repairs = Vec::new();
        for (id, body_state, mut unsub, mut post, sha256, raw_size) in candidates {
            if body_state == "ready"
                && (unsub.is_none()
                    || (unsub.as_deref().is_some_and(|s| !s.is_empty()) && post.is_none()))
                && let (Some(sha), Some(sz)) = (sha256, raw_size)
                && let Ok(size) = u64::try_from(sz)
                && let Some(prefix) = self
                    .blobs
                    .read_header_prefix(&super::bodies::StoredBlob { sha256: sha, size }, 65_536)
            {
                let (extracted_unsub, extracted_one_click) =
                    unsubscribe::extract_unsubscribe_from_header_bytes(&prefix);
                let sentinel = extracted_unsub.as_deref().unwrap_or("").to_owned();
                let post_val = i64::from(extracted_one_click);
                repairs.push(OneClickHeaderRepair {
                    message_id: id,
                    list_unsubscribe: sentinel,
                    one_click: extracted_one_click,
                });
                if unsub.is_none() {
                    unsub = extracted_unsub;
                }
                if post != Some(1) {
                    post = Some(post_val);
                }
            }
            if let Some(raw) = unsub.as_deref().filter(|s| !s.is_empty())
                && let Some(parsed) =
                    unsubscribe::parse_list_unsubscribe_with_post(raw, post.map(|v| v != 0))
                && parsed.one_click
                && let Some(web_url) = parsed.web_url
                && unsubscribe::is_valid_one_click_https_url(&web_url)
            {
                return Ok((
                    Some(ResolvedOneClickTarget {
                        sender_address: sender,
                        web_url,
                    }),
                    repairs,
                ));
            }
        }
        Ok((None, repairs))
    }

    pub(crate) fn apply_one_click_repairs(&mut self, repairs: &[OneClickHeaderRepair]) {
        for repair in repairs {
            let _ = self.db.execute(
                "UPDATE messages SET
                    list_unsubscribe = COALESCE(NULLIF(list_unsubscribe, ''), ?2)
                 WHERE id = ?1
                   AND body_state = 'ready'
                   AND id NOT IN (SELECT message_id FROM message_content_pending)",
                params![repair.message_id, repair.list_unsubscribe],
            );
            let _ = super::messages::upsert_unsubscribe_post(
                &self.db,
                &repair.message_id,
                Some(repair.one_click),
            );
        }
    }
}
