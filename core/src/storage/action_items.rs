//! Local persistence for L2 AI-extracted action items and per-item user states
//! (`added` / `dismissed`). Both tables cascade-delete with `messages`.
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, FixedOffset, Local, NaiveDate, SecondsFormat, Utc};
use rusqlite::{OptionalExtension, params};

use super::Storage;
use super::messages::QueryTablePresence;
use crate::{
    AppError, ErrorCode,
    mail::{
        MailAddress, action_detect,
        action_items::{ActionItemKind, ActionItemStatus, DetectedActionItem},
        calendar, render,
    },
};

/// Maximum message bodies (L0 `.ics` blob + L1 `sanitized_html` scan) read per
/// cross-email `calendar_items_list` call.
pub(crate) const MAX_CALENDAR_BODY_SCAN_CANDIDATES: usize = 100;
const MAX_ICS_RAW_BYTES: i64 = 2 * 1024 * 1024;
const MAX_CANDIDATE_FETCH_PER_ACCOUNT: usize = 150;

#[derive(Clone, Debug)]
pub(crate) struct CalendarQueryParams {
    pub(crate) email_id: Option<String>,
    pub(crate) account_ids: Option<Vec<String>>,
    pub(crate) kind: Option<ActionItemKind>,
    pub(crate) status: Option<ActionItemStatus>,
    pub(crate) include_past: bool,
    pub(crate) include_archived: bool,
    pub(crate) start_after: Option<String>,
    pub(crate) start_before: Option<String>,
    pub(crate) received_after: Option<String>,
    pub(crate) limit: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct CalendarItemEntry {
    pub(crate) email_id: String,
    pub(crate) account_id: String,
    pub(crate) email_subject: String,
    pub(crate) from: MailAddress,
    pub(crate) received_at: String,
    pub(crate) item: DetectedActionItem,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CalendarItemsQueryOutcome {
    pub(crate) items: Vec<CalendarItemEntry>,
    pub(crate) scanned_bodies: u32,
    pub(crate) body_scan_capped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActionItemStatusRestoreRow {
    pub(crate) email_id: String,
    pub(crate) item_id: String,
    pub(crate) status: ActionItemStatus,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParsedBound {
    AllDay(NaiveDate),
    Instant(DateTime<FixedOffset>),
}

fn parse_item_bound(raw: Option<&str>, all_day: bool) -> Option<ParsedBound> {
    let text = raw?.trim();
    if all_day || text.len() == 10 {
        let date = text.get(..10)?;
        NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .ok()
            .map(ParsedBound::AllDay)
    } else {
        DateTime::parse_from_rfc3339(text)
            .ok()
            .map(ParsedBound::Instant)
    }
}

fn parse_filter_bound(raw: &str) -> Option<ParsedBound> {
    let text = raw.trim();
    if text.len() == 10 {
        NaiveDate::parse_from_str(text, "%Y-%m-%d")
            .ok()
            .map(ParsedBound::AllDay)
    } else {
        DateTime::parse_from_rfc3339(text)
            .ok()
            .map(ParsedBound::Instant)
    }
}

fn item_bound_local_date(dt: DateTime<FixedOffset>) -> NaiveDate {
    if dt.offset().local_minus_utc() == 0 {
        dt.with_timezone(&Local).date_naive()
    } else {
        dt.date_naive()
    }
}

fn matches_candidate_time(a: &DetectedActionItem, b: &DetectedActionItem) -> bool {
    let Some(ba) = parse_item_bound(a.start_at.as_deref(), a.all_day) else {
        return false;
    };
    let Some(bb) = parse_item_bound(b.start_at.as_deref(), b.all_day) else {
        return false;
    };
    match (ba, bb) {
        (ParsedBound::Instant(ta), ParsedBound::Instant(tb)) => {
            (ta.with_timezone(&Utc) - tb.with_timezone(&Utc))
                .num_seconds()
                .abs()
                <= 2 * 60 * 60
        }
        (ParsedBound::AllDay(da), ParsedBound::AllDay(db)) => da == db,
        (ParsedBound::AllDay(d), ParsedBound::Instant(dt))
        | (ParsedBound::Instant(dt), ParsedBound::AllDay(d)) => d == item_bound_local_date(dt),
    }
}

fn item_matches_time_filter(
    item: &DetectedActionItem,
    include_past: bool,
    start_after: Option<ParsedBound>,
    start_before: Option<ParsedBound>,
    now_utc: DateTime<Utc>,
    today_local: NaiveDate,
) -> bool {
    let start = parse_item_bound(item.start_at.as_deref(), item.all_day);
    let end = parse_item_bound(item.end_at.as_deref(), item.all_day).or(start);

    if start_after.is_some() || start_before.is_some() {
        let Some(s) = start else {
            return false;
        };
        let e = end.unwrap_or(s);
        if let Some(after) = start_after {
            let ok = match (e, after) {
                (ParsedBound::Instant(ei), ParsedBound::Instant(ai)) => {
                    ei.with_timezone(&Utc) >= ai.with_timezone(&Utc)
                }
                (ParsedBound::AllDay(ed), ParsedBound::AllDay(ad)) => ed >= ad,
                (ParsedBound::AllDay(ed), ParsedBound::Instant(ai)) => ed >= ai.date_naive(),
                (ParsedBound::Instant(ei), ParsedBound::AllDay(ad)) => {
                    item_bound_local_date(ei) >= ad
                }
            };
            if !ok {
                return false;
            }
        }
        if let Some(before) = start_before {
            let ok = match (s, before) {
                (ParsedBound::Instant(si), ParsedBound::Instant(bi)) => {
                    si.with_timezone(&Utc) <= bi.with_timezone(&Utc)
                }
                (ParsedBound::AllDay(sd), ParsedBound::AllDay(bd)) => sd <= bd,
                (ParsedBound::AllDay(sd), ParsedBound::Instant(bi)) => sd <= bi.date_naive(),
                (ParsedBound::Instant(si), ParsedBound::AllDay(bd)) => {
                    item_bound_local_date(si) <= bd
                }
            };
            if !ok {
                return false;
            }
        }
    }

    if !include_past && let Some(e) = end {
        let is_past = match e {
            ParsedBound::AllDay(d) => d < today_local,
            ParsedBound::Instant(dt) => dt.with_timezone(&Utc) < now_utc,
        };
        if is_past {
            return false;
        }
    }

    true
}

/// Builds the per-account candidate query for `calendar_items_list` using
/// `messages_by_account (account_id, remote_state, received_at DESC, id DESC)`
/// with zero `TEMP B-TREE` and zero projection of `sanitized_html`/`plain_text`.
pub(super) fn calendar_candidate_sql(
    include_archived: bool,
    presence: &QueryTablePresence,
    has_any_parts: bool,
) -> String {
    let vis = presence.visible_messages("FROM messages m INDEXED BY messages_by_account");
    let blocked_guard = if presence.has_blocked_senders {
        format!(" AND NOT {}", presence.blocked_sql("m"))
    } else {
        String::new()
    };
    let folder_guard = if include_archived {
        let move_guard = if presence.has_moves {
            " AND NOT EXISTS (SELECT 1 FROM message_moves v JOIN folders tf ON tf.id = v.target_folder_id WHERE v.message_id = m.id AND tf.role IN ('trash', 'junk', 'drafts', 'sent'))"
        } else {
            ""
        };
        format!(" AND f.role NOT IN ('trash', 'junk', 'drafts', 'sent'){move_guard}")
    } else {
        let mut s = String::from(" AND f.role = 'inbox'");
        if presence.has_archives {
            s.push_str(&format!(" AND NOT {}", presence.archived_sql("m", "f")));
        }
        if presence.has_active_snoozes {
            s.push_str(&format!(" AND NOT {}", presence.snoozed_sql("m", "f")));
        }
        if presence.has_set_aside {
            s.push_str(&format!(" AND NOT {}", presence.set_aside_sql("m", "f")));
        }
        if presence.has_moves {
            s.push_str(" AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)");
        }
        s
    };
    let has_ics_expr = if has_any_parts {
        "EXISTS (SELECT 1 FROM message_parts p WHERE p.message_id = m.id AND (lower(p.mime_type) LIKE 'text/calendar%' OR lower(p.filename) LIKE '%.ics'))"
    } else {
        "0"
    };
    format!(
        "SELECT m.id, m.account_id, m.subject, m.from_name, m.from_address, m.received_at,
                EXISTS (SELECT 1 FROM message_bodies b WHERE b.message_id = m.id) AS has_body,
                {has_ics_expr} AS has_ics
         {vis} AND m.account_id = ?1 AND m.received_at >= ?2{blocked_guard}{folder_guard}
         ORDER BY m.received_at DESC, m.id DESC
         LIMIT ?3"
    )
}

struct CandidateMessage {
    id: String,
    account_id: String,
    subject: String,
    from: MailAddress,
    received_at: String,
    has_body: bool,
    has_ics: bool,
}

pub(crate) struct ActionExtractionKey<'a> {
    pub message_id: &'a str,
    pub source_sha256: &'a str,
    pub prompt_version: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct StoredActionExtraction {
    pub items: Vec<DetectedActionItem>,
    pub updated_at: String,
}

impl Storage {
    pub(crate) fn action_extraction_put(
        &mut self,
        key: &ActionExtractionKey<'_>,
        items: &[DetectedActionItem],
    ) -> Result<String, AppError> {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let items_json =
            serde_json::to_string(items).map_err(|_| AppError::new(crate::ErrorCode::Internal))?;
        self.db.execute(
            "INSERT OR REPLACE INTO message_action_extractions
                (message_id, source_sha256, prompt_version, items_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                key.message_id,
                key.source_sha256,
                key.prompt_version,
                items_json,
                now,
            ],
        )?;
        Ok(now)
    }

    pub(crate) fn action_extraction_get(
        &self,
        key: &ActionExtractionKey<'_>,
    ) -> Result<Option<StoredActionExtraction>, AppError> {
        let row: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT items_json, updated_at FROM message_action_extractions
                 WHERE message_id = ?1 AND source_sha256 = ?2 AND prompt_version = ?3",
                params![key.message_id, key.source_sha256, key.prompt_version],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((items_json, updated_at)) = row else {
            return Ok(None);
        };
        let Ok(items) = serde_json::from_str::<Vec<DetectedActionItem>>(&items_json) else {
            return Ok(None);
        };
        Ok(Some(StoredActionExtraction { items, updated_at }))
    }

    pub(crate) fn action_state_set(
        &mut self,
        message_id: &str,
        item_key: &str,
        status: ActionItemStatus,
    ) -> Result<(), AppError> {
        match status {
            ActionItemStatus::Pending => {
                self.db.execute(
                    "DELETE FROM message_action_states WHERE message_id = ?1 AND item_key = ?2",
                    params![message_id, item_key],
                )?;
            }
            ActionItemStatus::Added | ActionItemStatus::Dismissed => {
                let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                self.db.execute(
                    "INSERT OR REPLACE INTO message_action_states
                        (message_id, item_key, status, updated_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![message_id, item_key, status.as_str(), now],
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn action_states_for_message(
        &self,
        message_id: &str,
    ) -> Result<HashMap<String, ActionItemStatus>, AppError> {
        let mut stmt = self
            .db
            .prepare("SELECT item_key, status FROM message_action_states WHERE message_id = ?1")?;
        let rows = stmt.query_map(params![message_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (key, status_str) = row?;
            if let Some(status) = ActionItemStatus::from_db(&status_str) {
                out.insert(key, status);
            }
        }
        Ok(out)
    }

    /// Clears `dismissed` entries for `ai:*` items on this message while keeping
    /// `added` marks intact (used on manual re-extraction).
    pub(crate) fn action_state_clear_ai_dismissed(
        &mut self,
        message_id: &str,
    ) -> Result<(), AppError> {
        self.db.execute(
            "DELETE FROM message_action_states
             WHERE message_id = ?1 AND item_key LIKE 'ai:%' AND status = 'dismissed'",
            params![message_id],
        )?;
        Ok(())
    }

    fn extract_items_for_message(
        &self,
        candidate: &CandidateMessage,
        l2_items: Option<&Vec<DetectedActionItem>>,
        allow_body_scan: bool,
        scanned_bodies: &mut u32,
    ) -> Result<Vec<DetectedActionItem>, AppError> {
        let states = self
            .action_states_for_message(&candidate.id)
            .unwrap_or_default();
        let mut results: Vec<DetectedActionItem> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut l0_all_events: Vec<DetectedActionItem> = Vec::new();
        let mut counted_body = false;

        // 1. L0 `.ics` calendar parts from cached raw MIME.
        if candidate.has_ics && allow_body_scan {
            let raw_ok: bool = self
                .db
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM message_bodies WHERE message_id = ?1 AND raw_size <= ?2)",
                )?
                .query_row(params![candidate.id, MAX_ICS_RAW_BYTES], |r| r.get(0))?;
            if raw_ok
                && let Ok(identity) = self.body_identity(&candidate.id)
                && let Ok(Some(blob)) = self.body_raw(&identity)
                && let Ok(raw) = self.blobs.read(&blob)
            {
                counted_body = true;
                *scanned_bodies = scanned_bodies.saturating_add(1);
                let mut ics_items = calendar::extract_ics_from_eml(&raw);
                for item in &mut ics_items {
                    if let Some(status) = states.get(&item.id) {
                        item.status = *status;
                    }
                }
                for item in ics_items {
                    if item.kind == ActionItemKind::Event {
                        l0_all_events.push(item.clone());
                    }
                    if seen_ids.insert(item.id.clone()) {
                        results.push(item);
                    }
                }
            }
        }

        // 2. Cached L2 AI extractions (supersedes L1 when present).
        if let Some(ai_items) = l2_items {
            for orig in ai_items {
                let mut item = orig.clone();
                if let Some(status) = states.get(&item.id) {
                    item.status = *status;
                }
                let dup_l0 = item.kind == ActionItemKind::Event
                    && l0_all_events
                        .iter()
                        .any(|l0| matches_candidate_time(l0, &item));
                if dup_l0 {
                    continue;
                }
                if seen_ids.insert(item.id.clone()) {
                    results.push(item);
                }
            }
            return Ok(results);
        }

        // 3. Deterministic L1 scan on cached sanitized HTML (quotes folded first so
        //    indices & digests match the reader UI's `action_detect::annotate_html`).
        if candidate.has_body && allow_body_scan {
            if !counted_body {
                *scanned_bodies = scanned_bodies.saturating_add(1);
            }
            let max_html_bytes =
                i64::try_from(action_detect::MAX_SCAN_BYTES * 4).unwrap_or(i64::MAX);
            let html: Option<String> = self
                .db
                .prepare_cached(
                    "SELECT sanitized_html FROM message_bodies
                     WHERE message_id = ?1
                       AND sanitized_html IS NOT NULL
                       AND length(CAST(sanitized_html AS BLOB)) <= ?2",
                )?
                .query_row(params![&candidate.id, max_html_bytes], |r| r.get(0))
                .optional()?
                .flatten();
            if let Some(html) = html
                && !html.is_empty()
            {
                let folded = render::fold_quotes(&html, "Quoted");
                let local_ref = DateTime::parse_from_rfc3339(&candidate.received_at)
                    .ok()
                    .map(|dt| {
                        dt.with_timezone(&Local)
                            .to_rfc3339_opts(SecondsFormat::Secs, true)
                    })
                    .unwrap_or_else(|| candidate.received_at.clone());
                let (_annotated, mut rule_items) = action_detect::annotate_html(
                    &folded,
                    &candidate.subject,
                    Some(&local_ref),
                    action_detect::MAX_DETECTED_ITEMS,
                );
                for item in &mut rule_items {
                    if let Some(status) = states.get(&item.id) {
                        item.status = *status;
                    }
                }
                for item in rule_items {
                    let dup_l0 = item.kind == ActionItemKind::Event
                        && l0_all_events
                            .iter()
                            .any(|l0| matches_candidate_time(l0, &item));
                    if dup_l0 {
                        continue;
                    }
                    if seen_ids.insert(item.id.clone()) {
                        results.push(item);
                    }
                }
            }
        }

        Ok(results)
    }

    fn latest_l2_for_message(
        &self,
        message_id: &str,
    ) -> Result<Option<Vec<DetectedActionItem>>, AppError> {
        let json: Option<String> = self
            .db
            .prepare_cached(
                "SELECT items_json FROM message_action_extractions
                 WHERE message_id = ?1
                 ORDER BY prompt_version DESC, updated_at DESC
                 LIMIT 1",
            )?
            .query_row([message_id], |r| r.get(0))
            .optional()?;
        Ok(json.and_then(|raw| serde_json::from_str::<Vec<DetectedActionItem>>(&raw).ok()))
    }

    /// Read-only cross-email or single-email calendar & action-item query.
    /// Runs on `ReadServicePool`, never touches the network or LLM, and bounds
    /// real-time L0/L1 body scans to `MAX_CALENDAR_BODY_SCAN_CANDIDATES`.
    pub(crate) fn query_calendar_items(
        &self,
        params: &CalendarQueryParams,
    ) -> Result<CalendarItemsQueryOutcome, AppError> {
        let now_utc = Utc::now();
        let today_local = Local::now().date_naive();
        let start_after = params.start_after.as_deref().and_then(parse_filter_bound);
        let start_before = params.start_before.as_deref().and_then(parse_filter_bound);

        let presence = QueryTablePresence::load(&self.db)?;
        let has_any_parts: bool = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM message_parts)")?
            .query_row([], |r| r.get(0))?;
        let has_l2: bool = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM message_action_extractions)")?
            .query_row([], |r| r.get(0))?;

        let mut scanned_bodies = 0u32;
        let mut body_scan_capped = false;
        let mut entries: Vec<CalendarItemEntry> = Vec::new();

        if let Some(email_id) = params.email_id.as_deref() {
            let vis = presence.visible_messages("FROM messages m");
            let move_guard = if presence.has_moves {
                " AND NOT EXISTS (SELECT 1 FROM message_moves v JOIN folders tf ON tf.id = v.target_folder_id WHERE v.message_id = m.id AND tf.role IN ('trash', 'junk', 'drafts'))"
            } else {
                ""
            };
            let has_ics_expr = if has_any_parts {
                "EXISTS (SELECT 1 FROM message_parts p WHERE p.message_id = m.id AND (lower(p.mime_type) LIKE 'text/calendar%' OR lower(p.filename) LIKE '%.ics'))"
            } else {
                "0"
            };
            let candidate: Option<CandidateMessage> = self
                .db
                .prepare_cached(&format!(
                    "SELECT m.id, m.account_id, m.subject, m.from_name, m.from_address, m.received_at,
                            EXISTS (SELECT 1 FROM message_bodies b WHERE b.message_id = m.id) AS has_body,
                            {has_ics_expr} AS has_ics
                     {vis} AND m.id = ?1 AND f.role NOT IN ('trash', 'junk', 'drafts'){move_guard}"
                ))?
                .query_row([email_id], |r| {
                    Ok(CandidateMessage {
                        id: r.get(0)?,
                        account_id: r.get(1)?,
                        subject: r.get(2)?,
                        from: MailAddress {
                            name: r.get(3)?,
                            address: r.get(4)?,
                        },
                        received_at: r.get(5)?,
                        has_body: r.get(6)?,
                        has_ics: r.get(7)?,
                    })
                })
                .optional()?;
            let candidate = candidate.ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
            if let Some(allowed) = params.account_ids.as_deref()
                && !allowed.iter().any(|id| id == &candidate.account_id)
            {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            let l2 = if has_l2 {
                self.latest_l2_for_message(&candidate.id)?
            } else {
                None
            };
            let items =
                self.extract_items_for_message(&candidate, l2.as_ref(), true, &mut scanned_bodies)?;
            for item in items {
                if item.cancelled && params.status.is_some() {
                    continue;
                }
                if let Some(k) = params.kind
                    && item.kind != k
                {
                    continue;
                }
                if let Some(s) = params.status
                    && item.status != s
                {
                    continue;
                }
                if !item_matches_time_filter(
                    &item,
                    params.include_past,
                    start_after,
                    start_before,
                    now_utc,
                    today_local,
                ) {
                    continue;
                }
                entries.push(CalendarItemEntry {
                    email_id: candidate.id.clone(),
                    account_id: candidate.account_id.clone(),
                    email_subject: candidate.subject.clone(),
                    from: candidate.from.clone(),
                    received_at: candidate.received_at.clone(),
                    item,
                });
            }
        } else {
            let target_accounts: Vec<String> = match params.account_ids.as_deref() {
                Some([]) => return Ok(CalendarItemsQueryOutcome::default()),
                Some(ids) => ids.to_vec(),
                None => self
                    .db
                    .prepare_cached("SELECT id FROM accounts ORDER BY id")?
                    .query_map([], |r| r.get(0))?
                    .collect::<Result<Vec<String>, _>>()?,
            };
            if target_accounts.is_empty() {
                return Ok(CalendarItemsQueryOutcome::default());
            }

            let received_after = params.received_after.clone().unwrap_or_else(|| {
                (now_utc - Duration::days(30)).to_rfc3339_opts(SecondsFormat::Millis, true)
            });
            let sql = calendar_candidate_sql(params.include_archived, &presence, has_any_parts);
            let mut candidates: Vec<CandidateMessage> = Vec::new();
            let mut stmt = self.db.prepare_cached(&sql)?;
            for acct_id in &target_accounts {
                let rows = stmt
                    .query_map(
                        params![
                            acct_id,
                            received_after,
                            i64::try_from(MAX_CANDIDATE_FETCH_PER_ACCOUNT).unwrap_or(150)
                        ],
                        |r| {
                            Ok(CandidateMessage {
                                id: r.get(0)?,
                                account_id: r.get(1)?,
                                subject: r.get(2)?,
                                from: MailAddress {
                                    name: r.get(3)?,
                                    address: r.get(4)?,
                                },
                                received_at: r.get(5)?,
                                has_body: r.get(6)?,
                                has_ics: r.get(7)?,
                            })
                        },
                    )?
                    .collect::<Result<Vec<_>, _>>()?;
                candidates.extend(rows);
            }
            candidates.sort_by(|a, b| {
                b.received_at
                    .cmp(&a.received_at)
                    .then_with(|| b.id.cmp(&a.id))
            });

            for candidate in &candidates {
                let l2 = if has_l2 {
                    self.latest_l2_for_message(&candidate.id)?
                } else {
                    None
                };
                let needs_body_scan = candidate.has_ics || (l2.is_none() && candidate.has_body);
                let allow_body_scan = if needs_body_scan {
                    if (scanned_bodies as usize) < MAX_CALENDAR_BODY_SCAN_CANDIDATES {
                        true
                    } else {
                        body_scan_capped = true;
                        false
                    }
                } else {
                    false
                };
                if !allow_body_scan && l2.is_none() {
                    continue;
                }
                let items = self.extract_items_for_message(
                    candidate,
                    l2.as_ref(),
                    allow_body_scan,
                    &mut scanned_bodies,
                )?;
                for item in items {
                    if item.cancelled && params.status.is_some() {
                        continue;
                    }
                    if let Some(k) = params.kind
                        && item.kind != k
                    {
                        continue;
                    }
                    if let Some(s) = params.status
                        && item.status != s
                    {
                        continue;
                    }
                    if !item_matches_time_filter(
                        &item,
                        params.include_past,
                        start_after,
                        start_before,
                        now_utc,
                        today_local,
                    ) {
                        continue;
                    }
                    entries.push(CalendarItemEntry {
                        email_id: candidate.id.clone(),
                        account_id: candidate.account_id.clone(),
                        email_subject: candidate.subject.clone(),
                        from: candidate.from.clone(),
                        received_at: candidate.received_at.clone(),
                        item,
                    });
                }
            }
        }

        let sort_key = |entry: &CalendarItemEntry| -> (u8, Option<DateTime<Utc>>, String) {
            let start = parse_item_bound(entry.item.start_at.as_deref(), entry.item.all_day);
            match start {
                Some(ParsedBound::Instant(dt)) => {
                    (0, Some(dt.with_timezone(&Utc)), entry.item.id.clone())
                }
                Some(ParsedBound::AllDay(date)) => {
                    let approx = date.and_hms_opt(0, 0, 0).map(|naive| naive.and_utc());
                    (0, approx, entry.item.id.clone())
                }
                None => (1, None, entry.item.id.clone()),
            }
        };
        entries.sort_by(|a, b| {
            let (ra, ta, ia) = sort_key(a);
            let (rb, tb, ib) = sort_key(b);
            ra.cmp(&rb)
                .then_with(|| match (ra, rb) {
                    (0, 0) => ta.cmp(&tb),
                    _ => b.received_at.cmp(&a.received_at),
                })
                .then_with(|| a.email_id.cmp(&b.email_id))
                .then_with(|| ia.cmp(&ib))
        });
        entries.truncate(params.limit);

        Ok(CalendarItemsQueryOutcome {
            items: entries,
            scanned_bodies,
            body_scan_capped,
        })
    }

    /// Atomically updates `message_action_states` for a batch of `(email_id, item_id)`
    /// targets, returning `(processed_count, changed_count, restores)`.
    pub(crate) fn set_action_items_status_with_restores(
        &mut self,
        items: &[(String, String)],
        status: ActionItemStatus,
    ) -> Result<(u32, u32, Vec<ActionItemStatusRestoreRow>), AppError> {
        let mut seen: HashSet<(&str, &str)> = HashSet::with_capacity(items.len());
        let mut unique: Vec<(&str, &str)> = Vec::with_capacity(items.len());
        for (email_id, item_id) in items {
            if seen.insert((email_id.as_str(), item_id.as_str())) {
                unique.push((email_id.as_str(), item_id.as_str()));
            }
        }
        if unique.is_empty() {
            return Err(AppError::validation("items"));
        }

        let tx = self.db.transaction()?;
        // First pass: verify every referenced email exists and is visible.
        let mut checked_emails: HashSet<&str> = HashSet::new();
        for (email_id, _) in &unique {
            if !checked_emails.insert(*email_id) {
                continue;
            }
            let exists: bool = tx
                .prepare_cached(
                    "SELECT EXISTS(
                         SELECT 1 FROM messages m
                         JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
                              AND f.mailbox_source_id = m.mailbox_source_id
                         WHERE m.id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
                           AND f.role NOT IN ('drafts', 'trash', 'junk')
                           AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                           AND NOT EXISTS (
                               SELECT 1 FROM message_moves v
                               JOIN folders tf ON tf.id = v.target_folder_id
                               WHERE v.message_id = m.id AND tf.role IN ('trash', 'junk', 'drafts')
                           )
                     )",
                )?
                .query_row([*email_id], |r| r.get(0))?;
            if !exists {
                return Err(AppError::new(ErrorCode::NotFound));
            }
        }

        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut changed_count = 0u32;
        let mut restores = Vec::new();
        for (email_id, item_id) in &unique {
            let prior_str: Option<String> = tx
                .prepare_cached(
                    "SELECT status FROM message_action_states
                     WHERE message_id = ?1 AND item_key = ?2",
                )?
                .query_row(params![email_id, item_id], |r| r.get(0))
                .optional()?;
            let prior = prior_str
                .as_deref()
                .and_then(ActionItemStatus::from_db)
                .unwrap_or(ActionItemStatus::Pending);
            if prior == status {
                continue;
            }
            match status {
                ActionItemStatus::Pending => {
                    tx.prepare_cached(
                        "DELETE FROM message_action_states WHERE message_id = ?1 AND item_key = ?2",
                    )?
                    .execute(params![email_id, item_id])?;
                }
                ActionItemStatus::Added | ActionItemStatus::Dismissed => {
                    tx.prepare_cached(
                        "INSERT OR REPLACE INTO message_action_states
                            (message_id, item_key, status, updated_at)
                         VALUES (?1, ?2, ?3, ?4)",
                    )?
                    .execute(params![
                        email_id,
                        item_id,
                        status.as_str(),
                        now
                    ])?;
                }
            }
            changed_count = changed_count.saturating_add(1);
            restores.push(ActionItemStatusRestoreRow {
                email_id: (*email_id).to_owned(),
                item_id: (*item_id).to_owned(),
                status: prior,
            });
        }
        tx.commit()?;
        Ok((unique.len() as u32, changed_count, restores))
    }
}
