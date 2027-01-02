//! Local full-text index (storage-search.md 5.1).
//!
//! Every write path that changes indexed text calls [`refresh_message`] or
//! [`refresh_local`] inside its own transaction; deletions (including folder
//! and account cascades) are handled by SQL triggers from migration 19. The
//! index is derived data: [`Storage::ensure_search_index_version`] rebuilds it
//! when [`INDEX_VERSION`] changes, and [`Storage::search_index_backfill_step`]
//! fills it for rows that predate it.

use rusqlite::functions::FunctionFlags;
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value as Json;

use super::Storage;
use crate::error::AppError;
use crate::mail::{EmailListQuery, EmailSummary, SnippetSegment};

/// Bump when tokenization, folding or the indexed columns change.
pub(crate) const INDEX_VERSION: i64 = 1;
/// Plain text cached in the index per message.
pub(crate) const BODY_LIMIT: usize = 64 * 1024;
pub(crate) const BACKFILL_BATCH: usize = 300;
pub(crate) const MAX_TERMS: usize = 16;
pub(crate) const MAX_TOTAL_TERMS: usize = 32;
pub(crate) const MAX_QUERY_CHARS: usize = 256;
/// Private-use markers around `snippet()` hits; stripped from indexed text.
const MARK_START: char = '\u{E000}';
const MARK_END: char = '\u{E001}';
use crate::mail::LOCAL_SENT_PREFIX as LOCAL_PREFIX;
const SNIPPET_TOKENS: usize = 64;
const SHORT_CONTEXT: usize = 40;

/// Full-width ASCII (U+FF01..=U+FF5E) becomes ASCII and U+3000 a space.
pub(crate) fn fold_width(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3000}' => ' ',
            _ => c,
        })
        .collect()
}

pub(super) fn index_text(text: &str) -> String {
    fold_width(text)
        .chars()
        .filter(|c| *c != MARK_START && *c != MARK_END)
        .collect()
}

pub(super) fn truncate_utf8(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

// ---------------------------------------------------------------- query

/// Terms of a validated search text, already width-folded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SearchTerms {
    /// At least three Unicode scalar values: served by the trigram index.
    pub long: Vec<String>,
    /// Shorter terms: served by LIKE over the indexed columns.
    pub short: Vec<String>,
}

/// Splits on whitespace, treating double-quoted segments as one term.
/// `Ok(None)` means the text is blank and behaves as no text filter.
pub(crate) fn parse_query(text: &str) -> Result<Option<SearchTerms>, AppError> {
    parse_field_query(text, "text")
}

/// Same as [`parse_query`] but reports validation errors under `field`.
pub(crate) fn parse_field_query(
    text: &str,
    field: &'static str,
) -> Result<Option<SearchTerms>, AppError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > MAX_QUERY_CHARS {
        return Err(AppError::validation(field));
    }
    let folded = index_text(text);
    let mut raw: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut flush = |current: &mut String| {
        let term = current.trim();
        if !term.is_empty() {
            raw.push(term.to_owned());
        }
        current.clear();
    };
    for c in folded.chars() {
        match c {
            '"' => {
                flush(&mut current);
                quoted = !quoted;
            }
            c if c.is_whitespace() && !quoted => flush(&mut current),
            c => current.push(c),
        }
    }
    flush(&mut current);
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.len() > MAX_TERMS {
        return Err(AppError::validation(field));
    }
    let mut terms = SearchTerms::default();
    for term in raw {
        if term.chars().count() >= 3 {
            terms.long.push(term);
        } else {
            terms.short.push(term);
        }
    }
    Ok(Some(terms))
}

fn fts_quote(term: &str) -> String {
    format!("\"{}\"", term.replace('"', "\"\""))
}

fn match_expression(long: &[String]) -> String {
    long.iter()
        .map(|term| fts_quote(term))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn like_pattern(term: &str) -> String {
    let mut pattern = String::from("%");
    for c in term.chars() {
        if matches!(c, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    pattern
}

const LIKE_COLUMNS: [&str; 5] = ["subject", "people", "preview", "body", "attachments"];

/// Structured local search plan combining general full-text and field-scoped terms.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SearchPlan {
    pub any: Option<SearchTerms>,
    pub from: Option<SearchTerms>,
    pub to: Option<SearchTerms>,
    pub subject: Option<SearchTerms>,
    pub body: Option<SearchTerms>,
    pub attachment: Option<SearchTerms>,
}

impl SearchTerms {
    pub(crate) fn len(&self) -> usize {
        self.long.len() + self.short.len()
    }

    pub(crate) fn all_terms(&self) -> impl Iterator<Item = &str> {
        self.long
            .iter()
            .chain(self.short.iter())
            .map(String::as_str)
    }

    /// `SELECT email_id ...` subquery over the index: MATCH narrows first and
    /// each short term post-filters through LIKE over all five columns.
    #[cfg(test)]
    pub(crate) fn email_ids_subquery(&self) -> (String, Vec<Value>) {
        self.ids_subquery("search_fts", "search_docs", "email_id")
    }
    pub(super) fn backup_ids_subquery(&self) -> (String, Vec<Value>) {
        self.ids_subquery(
            "mail_backup_search_fts",
            "mail_backup_search_docs",
            "copy_id",
        )
    }
    fn ids_subquery(
        &self,
        fts: &'static str,
        docs: &'static str,
        id: &'static str,
    ) -> (String, Vec<Value>) {
        let mut conditions = Vec::new();
        let mut values = Vec::new();
        if !self.long.is_empty() {
            conditions.push(format!("{fts} MATCH ?"));
            values.push(Value::from(match_expression(&self.long)));
        }
        for term in &self.short {
            let any = LIKE_COLUMNS
                .iter()
                .map(|column| format!("{fts}.{column} LIKE ? ESCAPE '\\'"))
                .collect::<Vec<_>>()
                .join(" OR ");
            conditions.push(format!("({any})"));
            for _ in LIKE_COLUMNS {
                values.push(Value::from(like_pattern(term)));
            }
        }
        (
            format!(
                "SELECT d.{id} FROM {fts} JOIN {docs} d ON d.rowid = {fts}.rowid WHERE {}",
                conditions.join(" AND ")
            ),
            values,
        )
    }
}

impl SearchPlan {
    /// Parses and validates all text and field-scoped search queries from an
    /// [`EmailListQuery`], returning `Ok(None)` when none are active.
    pub(crate) fn from_query(query: &EmailListQuery) -> Result<Option<Self>, AppError> {
        let mut plan = Self::default();
        let mut total_terms = 0usize;
        let mut parse_slot =
            |raw: Option<&str>, field: &'static str| -> Result<Option<SearchTerms>, AppError> {
                let Some(text) = raw else {
                    return Ok(None);
                };
                let parsed = parse_field_query(text, field)?;
                if let Some(terms) = &parsed {
                    total_terms += terms.len();
                    if total_terms > MAX_TOTAL_TERMS {
                        return Err(AppError::validation(field));
                    }
                }
                Ok(parsed)
            };
        plan.any = parse_slot(query.text.as_deref(), "text")?;
        plan.from = parse_slot(query.from_query.as_deref(), "fromQuery")?;
        plan.to = parse_slot(query.to_query.as_deref(), "toQuery")?;
        plan.subject = parse_slot(query.subject_query.as_deref(), "subjectQuery")?;
        plan.body = parse_slot(query.body_query.as_deref(), "bodyQuery")?;
        plan.attachment = parse_slot(query.attachment_query.as_deref(), "attachmentQuery")?;
        if plan.any.is_none()
            && plan.from.is_none()
            && plan.to.is_none()
            && plan.subject.is_none()
            && plan.body.is_none()
            && plan.attachment.is_none()
        {
            Ok(None)
        } else {
            Ok(Some(plan))
        }
    }

    /// True when the query searches body text (general `text` or explicit `body_query`),
    /// which is the only case where `coverage.indexed_bodies` is meaningful.
    pub(crate) fn searches_body(&self) -> bool {
        self.any.is_some() || self.body.is_some()
    }

    /// True when server `messages` can narrow via an FTS5 trigram `MATCH` expression.
    pub(crate) fn has_server_long_terms(&self) -> bool {
        [
            &self.any,
            &self.from,
            &self.to,
            &self.subject,
            &self.body,
            &self.attachment,
        ]
        .into_iter()
        .flatten()
        .any(|terms| !terms.long.is_empty())
    }

    fn collect_fts_clauses(&self, include_people: bool) -> (Vec<String>, Vec<String>, Vec<Value>) {
        let mut long_atoms = Vec::new();
        let mut short_clauses = Vec::new();
        let mut short_values = Vec::new();

        if let Some(terms) = &self.any {
            for t in &terms.long {
                long_atoms.push(fts_quote(t));
            }
            for t in &terms.short {
                let any = LIKE_COLUMNS
                    .iter()
                    .map(|column| format!("search_fts.{column} LIKE ? ESCAPE '\\'"))
                    .collect::<Vec<_>>()
                    .join(" OR ");
                short_clauses.push(format!("({any})"));
                let pat = like_pattern(t);
                for _ in LIKE_COLUMNS {
                    short_values.push(Value::from(pat.clone()));
                }
            }
        }
        if let Some(terms) = &self.subject {
            for t in &terms.long {
                long_atoms.push(format!("(subject : {})", fts_quote(t)));
            }
            for t in &terms.short {
                short_clauses.push("search_fts.subject LIKE ? ESCAPE '\\'".to_owned());
                short_values.push(Value::from(like_pattern(t)));
            }
        }
        if let Some(terms) = &self.body {
            for t in &terms.long {
                long_atoms.push(format!("({{preview body}} : {})", fts_quote(t)));
            }
            for t in &terms.short {
                short_clauses.push(
                    "(search_fts.preview LIKE ? ESCAPE '\\' OR search_fts.body LIKE ? ESCAPE '\\')"
                        .to_owned(),
                );
                let pat = like_pattern(t);
                short_values.push(Value::from(pat.clone()));
                short_values.push(Value::from(pat));
            }
        }
        if let Some(terms) = &self.attachment {
            for t in &terms.long {
                long_atoms.push(format!("(attachments : {})", fts_quote(t)));
            }
            for t in &terms.short {
                short_clauses.push("search_fts.attachments LIKE ? ESCAPE '\\'".to_owned());
                short_values.push(Value::from(like_pattern(t)));
            }
        }
        if include_people {
            for people_terms in [&self.from, &self.to].into_iter().flatten() {
                for t in &people_terms.long {
                    long_atoms.push(format!("(people : {})", fts_quote(t)));
                }
                for t in &people_terms.short {
                    short_clauses.push("mailx_match_text(search_fts.people, ?)".to_owned());
                    short_values.push(Value::from(fold_for_match(t)));
                }
            }
        }
        (long_atoms, short_clauses, short_values)
    }

    /// Appends FTS5 + sender/recipient disambiguation clauses for server
    /// `messages` aliased as `m_alias`. Uses FTS `IN (...)` when any trigram
    /// (`>= 3` char) term exists, and scoped `EXISTS (...)` when only short
    /// terms exist so SQLite drives from the outer scoped `messages` index.
    pub(crate) fn apply_to_messages(
        &self,
        include_backups: bool,
        m_alias: &str,
        clauses: &mut Vec<String>,
        values: &mut Vec<Value>,
    ) {
        let start = clauses.len();
        let (long_atoms, short_clauses, short_values) = self.collect_fts_clauses(true);
        if !long_atoms.is_empty() {
            let mut conds = Vec::with_capacity(1 + short_clauses.len());
            conds.push("search_fts MATCH ?".to_owned());
            conds.extend(short_clauses);
            clauses.push(format!(
                "{m_alias}.id IN (SELECT d.email_id FROM search_fts JOIN search_docs d ON d.rowid = search_fts.rowid WHERE {})",
                conds.join(" AND ")
            ));
            values.push(Value::from(long_atoms.join(" AND ")));
            values.extend(short_values);
        } else {
            // When there are no FTS5 trigram (`>= 3` char) terms, short `from`/`to`
            // terms are already checked directly against `m.from_*` / `m.to_addresses`
            // below, so omit redundant `search_fts.people` probes.
            let (_, non_people_short, non_people_values) = self.collect_fts_clauses(false);
            if !non_people_short.is_empty() {
                clauses.push(format!(
                    "EXISTS (SELECT 1 FROM search_docs d JOIN search_fts ON search_fts.rowid = d.rowid WHERE d.email_id = {m_alias}.id AND {})",
                    non_people_short.join(" AND ")
                ));
                values.extend(non_people_values);
            }
        }

        if include_backups
            && clauses.len() > start
            && (self.searches_body() || self.attachment.is_some())
        {
            let (long, short, args) = self.collect_fts_clauses(true);
            let mut conditions = Vec::new();
            if !long.is_empty() {
                conditions.push("mail_backup_search_fts MATCH ?".to_owned());
                values.push(Value::from(long.join(" AND ")));
            }
            conditions.extend(
                short
                    .into_iter()
                    .map(|clause| clause.replace("search_fts.", "mail_backup_search_fts.")),
            );
            values.extend(args);
            let original = &clauses[start];
            let conditions = conditions.join(" AND ");
            let backup = if long.is_empty() {
                format!("EXISTS(SELECT 1 FROM mail_backup_readable link JOIN mail_backup_search_docs bd ON bd.copy_id=link.copy_id
                    JOIN mail_backup_search_fts ON mail_backup_search_fts.rowid=bd.rowid
                    WHERE link.message_id={m_alias}.id AND bd.version={INDEX_VERSION} AND {conditions})")
            } else {
                format!("{m_alias}.id IN (SELECT link.message_id FROM mail_backup_search_fts JOIN mail_backup_search_docs bd
                    ON bd.rowid=mail_backup_search_fts.rowid JOIN mail_backup_readable link ON link.copy_id=bd.copy_id
                    WHERE bd.version={INDEX_VERSION} AND {conditions})")
            };
            clauses[start] = format!("({original} OR {backup})");
        }
        if let Some(from) = &self.from {
            for t in from.all_terms() {
                let needle = fold_for_match(t);
                clauses.push(format!(
                    "(mailx_match_text({m_alias}.from_name, ?) OR mailx_match_text({m_alias}.from_address, ?))"
                ));
                values.push(Value::from(needle.clone()));
                values.push(Value::from(needle));
            }
        }
        if let Some(to) = &self.to {
            for t in to.all_terms() {
                let needle = fold_for_match(t);
                clauses.push(format!(
                    "(mailx_match_addr_json({m_alias}.to_addresses, ?) OR mailx_match_addr_json({m_alias}.cc_addresses, ?))"
                ));
                values.push(Value::from(needle.clone()));
                values.push(Value::from(needle));
            }
        }
    }

    /// Appends FTS5 + sender/recipient clauses for local Sent copies in `outbox`
    /// aliased as `o_alias`. Evaluates `from` and `to` directly on `outbox`
    /// envelope/preview JSON so existing un-reindexed rows match accurately.
    pub(crate) fn apply_to_local(
        &self,
        o_alias: &str,
        clauses: &mut Vec<String>,
        values: &mut Vec<Value>,
    ) {
        let (long_atoms, short_clauses, short_values) = self.collect_fts_clauses(false);
        if !long_atoms.is_empty() {
            let mut conds = Vec::with_capacity(1 + short_clauses.len());
            conds.push("search_fts MATCH ?".to_owned());
            conds.extend(short_clauses);
            clauses.push(format!(
                "('local-sent:' || {o_alias}.id) IN (SELECT d.email_id FROM search_fts JOIN search_docs d ON d.rowid = search_fts.rowid WHERE {})",
                conds.join(" AND ")
            ));
            values.push(Value::from(long_atoms.join(" AND ")));
            values.extend(short_values);
        } else if !short_clauses.is_empty() {
            clauses.push(format!(
                "EXISTS (SELECT 1 FROM search_docs d JOIN search_fts ON search_fts.rowid = d.rowid WHERE d.email_id = ('local-sent:' || {o_alias}.id) AND {})",
                short_clauses.join(" AND ")
            ));
            values.extend(short_values);
        }

        if let Some(from) = &self.from {
            for t in from.all_terms() {
                let needle = fold_for_match(t);
                clauses.push(format!(
                    "(mailx_match_text(json_extract({o_alias}.envelope, '$.fromName'), ?) OR mailx_match_text(json_extract({o_alias}.envelope, '$.from'), ?))"
                ));
                values.push(Value::from(needle.clone()));
                values.push(Value::from(needle));
            }
        }
        if let Some(to) = &self.to {
            for t in to.all_terms() {
                clauses.push(format!(
                    "mailx_match_outbox_recipients({o_alias}.envelope, {o_alias}.recipients_preview, ?)"
                ));
                values.push(Value::from(fold_for_match(t)));
            }
        }
    }

    /// In-memory filter used by the small reminder view (`list_reminder_emails`).
    pub(crate) fn matches_summary(&self, db: &Connection, item: &EmailSummary) -> bool {
        let mut clauses = Vec::new();
        let mut values = Vec::new();
        if item.local_only {
            let Some(outbox_id) = item.id.strip_prefix(LOCAL_PREFIX) else {
                return false;
            };
            self.apply_to_local("o", &mut clauses, &mut values);
            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!(" AND {}", clauses.join(" AND "))
            };
            let mut params_vec = Vec::with_capacity(1 + values.len());
            params_vec.push(Value::from(outbox_id.to_owned()));
            params_vec.extend(values);
            let sql = format!("SELECT EXISTS(SELECT 1 FROM outbox o WHERE o.id = ?{where_sql})");
            db.prepare(&sql)
                .and_then(|mut stmt| {
                    stmt.query_row(rusqlite::params_from_iter(params_vec), |r| r.get(0))
                })
                .unwrap_or(false)
        } else {
            self.apply_to_messages(
                db.query_row("SELECT mailx_managed_storage()", [], |r| r.get(0))
                    .unwrap_or(false),
                "m",
                &mut clauses,
                &mut values,
            );
            let where_sql = if clauses.is_empty() {
                String::new()
            } else {
                format!(" AND {}", clauses.join(" AND "))
            };
            let mut params_vec = Vec::with_capacity(1 + values.len());
            params_vec.push(Value::from(item.id.clone()));
            params_vec.extend(values);
            let sql = format!("SELECT EXISTS(SELECT 1 FROM messages m WHERE m.id = ?{where_sql})");
            db.prepare(&sql)
                .and_then(|mut stmt| {
                    stmt.query_row(rusqlite::params_from_iter(params_vec), |r| r.get(0))
                })
                .unwrap_or(false)
        }
    }
}

fn strip_latin_diacritic(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' | 'ŧ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

fn fold_for_match(text: &str) -> String {
    text.chars()
        .filter(|c| !('\u{0300}'..='\u{036F}').contains(c))
        .map(|c| strip_latin_diacritic(fold_char(c)))
        .collect()
}

fn text_matches_folded(haystack: &str, needle_folded: &str) -> bool {
    if needle_folded.is_empty() {
        return true;
    }
    fold_for_match(haystack).contains(needle_folded)
}

fn addr_json_matches_folded(json_text: &str, needle_folded: &str) -> bool {
    if needle_folded.is_empty() {
        return true;
    }
    let Ok(Json::Array(items)) = serde_json::from_str::<Json>(json_text) else {
        return false;
    };
    for item in items {
        match item {
            Json::Object(map) => {
                for key in ["name", "address"] {
                    if let Some(value) = map.get(key).and_then(Json::as_str)
                        && text_matches_folded(value, needle_folded)
                    {
                        return true;
                    }
                }
            }
            Json::String(value) => {
                if text_matches_folded(&value, needle_folded) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn outbox_recipients_match_folded(
    envelope_json: Option<&str>,
    preview_json: Option<&str>,
    needle_folded: &str,
) -> bool {
    if needle_folded.is_empty() {
        return true;
    }
    if let Some(preview) = preview_json
        && addr_json_matches_folded(preview, needle_folded)
    {
        return true;
    }
    let Some(envelope) = envelope_json else {
        return false;
    };
    let Ok(Json::Object(map)) = serde_json::from_str::<Json>(envelope) else {
        return false;
    };
    let Some(Json::Array(recipients)) = map.get("recipients") else {
        return false;
    };
    let explicit_limit = map
        .get("explicitRecipientCount")
        .and_then(Json::as_u64)
        .map(|n| n as usize)
        .unwrap_or(recipients.len());
    for item in recipients.iter().take(explicit_limit) {
        if let Some(value) = item.as_str()
            && text_matches_folded(value, needle_folded)
        {
            return true;
        }
    }
    false
}

/// Registers deterministic text and address-JSON matching helpers on a SQLite
/// connection for sender/recipient field disambiguation.
pub(crate) fn managed_search(db: &Connection, enabled: bool) -> rusqlite::Result<()> {
    db.create_scalar_function(
        "mailx_managed_storage",
        0,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        move |_| Ok(enabled),
    )
}

pub(crate) fn register_functions(db: &Connection) -> rusqlite::Result<()> {
    managed_search(db, false)?;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    db.create_scalar_function("mailx_match_text", 2, flags, |ctx| {
        let haystack: Option<String> = ctx.get(0)?;
        let needle: String = ctx.get(1)?;
        Ok(haystack
            .as_deref()
            .is_some_and(|text| text_matches_folded(text, &needle)))
    })?;
    db.create_scalar_function("mailx_match_addr_json", 2, flags, |ctx| {
        let json_text: Option<String> = ctx.get(0)?;
        let needle: String = ctx.get(1)?;
        Ok(json_text
            .as_deref()
            .is_some_and(|raw| addr_json_matches_folded(raw, &needle)))
    })?;
    db.create_scalar_function("mailx_match_outbox_recipients", 3, flags, |ctx| {
        let envelope: Option<String> = ctx.get(0)?;
        let preview: Option<String> = ctx.get(1)?;
        let needle: String = ctx.get(2)?;
        Ok(outbox_recipients_match_folded(
            envelope.as_deref(),
            preview.as_deref(),
            &needle,
        ))
    })?;
    Ok(())
}

// ---------------------------------------------------------------- documents

#[derive(Default)]
struct Doc {
    subject: String,
    people: String,
    preview: String,
    body: String,
    attachments: String,
    has_body: bool,
}

fn addresses_text(json: Option<String>, out: &mut Vec<String>) {
    let Some(Json::Array(items)) = json.and_then(|raw| serde_json::from_str(&raw).ok()) else {
        return;
    };
    for item in items {
        for key in ["name", "address"] {
            if let Some(value) = item.get(key).and_then(Json::as_str) {
                out.push(value.to_owned());
            }
        }
    }
}

fn write_doc(db: &Connection, email_id: &str, doc: &Doc) -> rusqlite::Result<()> {
    let existing: Option<i64> = db
        .prepare_cached("SELECT rowid FROM search_docs WHERE email_id = ?1")?
        .query_row([email_id], |row| row.get(0))
        .optional()?;
    let rowid = match existing {
        Some(rowid) => {
            db.prepare_cached("DELETE FROM search_fts WHERE rowid = ?1")?
                .execute([rowid])?;
            db.prepare_cached("UPDATE search_docs SET has_body = ?2 WHERE rowid = ?1")?
                .execute(params![rowid, doc.has_body])?;
            rowid
        }
        None => {
            db.prepare_cached("INSERT INTO search_docs (email_id, has_body) VALUES (?1, ?2)")?
                .execute(params![email_id, doc.has_body])?;
            db.last_insert_rowid()
        }
    };
    db.prepare_cached(
        "INSERT INTO search_fts (rowid, subject, people, preview, body, attachments)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute(params![
        rowid,
        index_text(&doc.subject),
        index_text(&doc.people),
        index_text(&doc.preview),
        index_text(truncate_utf8(&doc.body, BODY_LIMIT)),
        index_text(&doc.attachments),
    ])?;
    Ok(())
}

fn remove_email(db: &Connection, email_id: &str) -> rusqlite::Result<()> {
    db.prepare_cached(
        "DELETE FROM search_fts WHERE rowid IN (SELECT rowid FROM search_docs WHERE email_id = ?1)",
    )?
    .execute([email_id])?;
    db.prepare_cached("DELETE FROM search_docs WHERE email_id = ?1")?
        .execute([email_id])?;
    Ok(())
}

/// Indexes a newly inserted header-only message directly from its in-memory
/// fields, avoiding 3 round-trip SELECTs (`messages`, `message_bodies`, `message_parts`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn index_new_header_record(
    db: &Connection,
    message_id: &str,
    subject: &str,
    from_name: Option<&str>,
    from_address: &str,
    to_addresses: &[crate::mail::MailAddress],
    cc_addresses: &[crate::mail::MailAddress],
    preview: &str,
) -> rusqlite::Result<()> {
    let mut people = Vec::with_capacity(2 + (to_addresses.len() + cc_addresses.len()) * 2);
    if let Some(name) = from_name {
        people.push(name);
    }
    people.push(from_address);
    for addr in to_addresses.iter().chain(cc_addresses.iter()) {
        if let Some(name) = addr.name.as_deref() {
            people.push(name);
        }
        people.push(addr.address.as_str());
    }
    write_doc(
        db,
        message_id,
        &Doc {
            subject: subject.to_owned(),
            people: people.join(" "),
            preview: preview.to_owned(),
            body: String::new(),
            attachments: String::new(),
            has_body: false,
        },
    )
}

/// Re-reads a server message from the database and rewrites its index row, or
/// drops the row when the message is gone or no longer `present`.
pub(crate) fn refresh_message(db: &Connection, message_id: &str) -> rusqlite::Result<()> {
    let row = db
        .prepare_cached(
            "SELECT m.subject, m.from_name, m.from_address, m.to_addresses, m.cc_addresses,
                    m.preview, m.remote_state, m.body_state,
                    CASE WHEN m.id NOT IN (SELECT message_id FROM message_content_pending) THEN substr(b.plain_text, 1, ?2) END
             FROM messages m LEFT JOIN message_bodies b ON b.message_id = m.id
             WHERE m.id = ?1 AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)",
        )?
        .query_row(params![message_id, BODY_LIMIT as i64], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, Option<String>>(8)?,
            ))
        })
        .optional()?;
    let Some((subject, from_name, from_address, to, cc, preview, remote_state, body_state, body)) =
        row
    else {
        return remove_email(db, message_id);
    };
    if remote_state != "present" {
        return remove_email(db, message_id);
    }
    let mut people = Vec::new();
    people.extend(from_name);
    people.extend(from_address);
    addresses_text(to, &mut people);
    addresses_text(cc, &mut people);
    let mut statement = db.prepare_cached(
        "SELECT filename, mime_type FROM message_parts
         WHERE message_id = ?1 AND is_inline = 0 AND filename IS NOT NULL ORDER BY part_index",
    )?;
    let attachments = statement
        .query_map([message_id], |row| {
            let name: String = row.get(0)?;
            let mime_type: String = row.get(1)?;
            Ok(crate::mail::filename::repair_attachment_name(
                &name, &mime_type,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    write_doc(
        db,
        message_id,
        &Doc {
            subject: subject.unwrap_or_default(),
            people: people.join(" "),
            preview: preview.unwrap_or_default(),
            body: body.unwrap_or_default(),
            attachments: attachments.join(" "),
            has_body: body_state == "ready",
        },
    )
}

pub(crate) fn refresh_by_uid(
    db: &Connection,
    folder_id: &str,
    uid_validity: u32,
    uid: u32,
) -> rusqlite::Result<()> {
    let id: Option<String> = db
        .prepare_cached(
            "SELECT id FROM messages WHERE folder_id = ?1 AND uid_validity = ?2 AND uid = ?3",
        )?
        .query_row(params![folder_id, uid_validity, uid], |row| row.get(0))
        .optional()?;
    match id {
        Some(id) => refresh_message(db, &id),
        None => Ok(()),
    }
}

pub(crate) fn remove_folder(db: &Connection, folder_id: &str) -> rusqlite::Result<()> {
    db.prepare_cached(
        "DELETE FROM search_fts WHERE rowid IN (
            SELECT d.rowid FROM search_docs d JOIN messages m ON m.id = d.email_id
            WHERE m.folder_id = ?1)",
    )?
    .execute([folder_id])?;
    db.prepare_cached(
        "DELETE FROM search_docs WHERE email_id IN (SELECT id FROM messages WHERE folder_id = ?1)",
    )?
    .execute([folder_id])?;
    Ok(())
}

/// Indexes a local sent copy when it qualifies for the sent list (accepted,
/// not matched to a server copy, not removed, snapshot still held); otherwise
/// drops its row. Attachment names are not recorded for local copies.
pub(crate) fn refresh_local(db: &Connection, outbox_id: &str) -> rusqlite::Result<()> {
    let email_id = format!("{LOCAL_PREFIX}{outbox_id}");
    let row = db
        .prepare_cached(
            "SELECT subject, recipients_preview, preview, envelope FROM outbox
             WHERE id = ?1 AND state = 'accepted' AND server_copy_message_id IS NULL
               AND deleted_locally_at IS NULL AND snapshot_released_at IS NULL
               AND snapshot_hash IS NOT NULL",
        )?
        .query_row([outbox_id], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .optional()?;
    let Some((subject, recipients, preview, envelope)) = row else {
        return remove_email(db, &email_id);
    };
    let mut people: Vec<String> = Vec::new();
    if let Some(Json::Object(map)) = envelope.and_then(|raw| serde_json::from_str(&raw).ok()) {
        for key in ["fromName", "from"] {
            if let Some(value) = map.get(key).and_then(Json::as_str)
                && !value.is_empty()
            {
                people.push(value.to_owned());
            }
        }
    }
    let recipients: Vec<String> = serde_json::from_str(&recipients).unwrap_or_default();
    people.extend(recipients);
    write_doc(
        db,
        &email_id,
        &Doc {
            subject: subject.unwrap_or_default(),
            people: people.join(" "),
            preview: preview.unwrap_or_default(),
            ..Doc::default()
        },
    )
}

pub(crate) fn remove_local(db: &Connection, outbox_id: &str) -> rusqlite::Result<()> {
    remove_email(db, &format!("{LOCAL_PREFIX}{outbox_id}"))
}

// ---------------------------------------------------------------- state

/// Result of the optional consistency check.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct IndexConsistency {
    /// Present messages without an index row.
    pub missing: u64,
    /// Index rows whose message no longer exists or is not present.
    pub orphans: u64,
}

impl Storage {
    /// Drops the index when the stored version differs from the code's so the
    /// background backfill rebuilds it.
    pub(crate) fn ensure_search_index_version(&mut self) -> Result<(), AppError> {
        let stored: i64 = self.db.query_row(
            "SELECT version FROM search_index_state WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        if stored == INDEX_VERSION {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM search_fts", [])?;
        tx.execute("DELETE FROM search_docs", [])?;
        tx.execute(
            "UPDATE search_index_state
             SET version = ?1, backfill_done = 0, messages_cursor = '', local_done = 0 WHERE id = 1",
            [INDEX_VERSION],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Indexes one batch of existing rows in one transaction and returns
    /// whether the backfill is finished. Resumable through the state table.
    pub(crate) fn search_index_backfill_step(&mut self, batch: usize) -> Result<bool, AppError> {
        self.search_index_backfill_step_with_budget(batch, None)
    }

    pub(crate) fn search_index_backfill_step_with_budget(
        &mut self,
        batch: usize,
        budget: Option<std::time::Duration>,
    ) -> Result<bool, AppError> {
        let (done, cursor, local_done): (bool, String, bool) = self.db.query_row(
            "SELECT backfill_done, messages_cursor, local_done FROM search_index_state WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        if done {
            return Ok(true);
        }
        let started = std::time::Instant::now();
        let tx = self.db.transaction()?;
        let ids = {
            let mut statement = tx.prepare_cached(
                "SELECT id FROM messages WHERE remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions) AND id > ?1
                 ORDER BY id LIMIT ?2",
            )?;
            statement
                .query_map(params![cursor, batch as i64], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if !ids.is_empty() {
            let mut last_processed = ids[0].as_str();
            for (idx, id) in ids.iter().enumerate() {
                refresh_message(&tx, id)?;
                last_processed = id.as_str();
                if idx > 0
                    && let Some(limit) = budget
                    && started.elapsed() >= limit
                {
                    break;
                }
            }
            tx.execute(
                "UPDATE search_index_state SET messages_cursor = ?1 WHERE id = 1",
                [last_processed],
            )?;
        } else if !local_done {
            let ids = {
                let mut statement = tx.prepare_cached(
                    "SELECT o.id FROM outbox o
                     WHERE o.state = 'accepted' AND o.server_copy_message_id IS NULL
                       AND o.deleted_locally_at IS NULL AND o.snapshot_released_at IS NULL
                       AND o.snapshot_hash IS NOT NULL
                       AND NOT EXISTS (SELECT 1 FROM search_docs d WHERE d.email_id = 'local-sent:' || o.id)
                     ORDER BY o.id LIMIT ?1",
                )?;
                statement
                    .query_map([batch as i64], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            let mut processed_all = ids.len() < batch;
            for (idx, id) in ids.iter().enumerate() {
                refresh_local(&tx, id)?;
                if idx + 1 < ids.len()
                    && let Some(limit) = budget
                    && started.elapsed() >= limit
                {
                    processed_all = false;
                    break;
                }
            }
            if processed_all {
                tx.execute(
                    "UPDATE search_index_state SET local_done = 1 WHERE id = 1",
                    [],
                )?;
            }
        } else {
            tx.execute(
                "UPDATE search_index_state SET backfill_done = 1 WHERE id = 1",
                [],
            )?;
            tx.commit()?;
            return Ok(true);
        }
        tx.commit()?;
        Ok(false)
    }

    /// Counts rows that disagree with `messages`. Scans both tables, so call
    /// it on demand rather than at startup.
    #[allow(dead_code)]
    pub(crate) fn search_index_consistency(&self) -> Result<IndexConsistency, AppError> {
        let missing: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM messages m WHERE m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
               AND NOT EXISTS (SELECT 1 FROM search_docs d WHERE d.email_id = m.id)",
            [],
            |row| row.get(0),
        )?;
        let orphans: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM search_docs d WHERE d.email_id NOT LIKE 'local-sent:%'
               AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.id = d.email_id AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions))",
            [],
            |row| row.get(0),
        )?;
        Ok(IndexConsistency {
            missing: missing as u64,
            orphans: orphans as u64,
        })
    }

    /// Snippets for one page of results. Only hits inside the body (for general
    /// `text` or `body_query`) or attachment names (for general `text` or
    /// `attachment_query`) produce a snippet; pure subject/sender/recipient
    /// searches emit none.
    pub(crate) fn search_snippets(
        &self,
        plan: &SearchPlan,
        ids: &[String],
    ) -> Result<std::collections::HashMap<String, Vec<SnippetSegment>>, AppError> {
        let mut result = std::collections::HashMap::new();
        if ids.is_empty() {
            return Ok(result);
        }
        let body_long: Vec<String> = plan
            .any
            .iter()
            .chain(plan.body.iter())
            .flat_map(|t| t.long.iter().cloned())
            .collect();
        let body_short: Vec<String> = plan
            .any
            .iter()
            .chain(plan.body.iter())
            .flat_map(|t| t.short.iter().cloned())
            .collect();
        let att_long: Vec<String> = plan
            .any
            .iter()
            .chain(plan.attachment.iter())
            .flat_map(|t| t.long.iter().cloned())
            .collect();
        let att_short: Vec<String> = plan
            .any
            .iter()
            .chain(plan.attachment.iter())
            .flat_map(|t| t.short.iter().cloned())
            .collect();
        if body_long.is_empty()
            && body_short.is_empty()
            && att_long.is_empty()
            && att_short.is_empty()
        {
            return Ok(result);
        }

        let marks = vec!["?"; ids.len()].join(",");
        let mut statement = self.db.prepare(&format!(
            "SELECT d.email_id, d.rowid FROM search_docs d WHERE d.email_id IN ({marks})"
        ))?;
        let rowids = statement
            .query_map(rusqlite::params_from_iter(ids), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rowids.is_empty() {
            return Ok(result);
        }
        let list = rowids
            .iter()
            .map(|(_, rowid)| rowid.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let by_rowid: std::collections::HashMap<i64, &String> =
            rowids.iter().map(|(id, rowid)| (*rowid, id)).collect();
        let (start, end) = (MARK_START.to_string(), MARK_END.to_string());

        if !body_long.is_empty() {
            let expr = body_long
                .iter()
                .map(|t| format!("(body : {})", fts_quote(t)))
                .collect::<Vec<_>>()
                .join(" OR ");
            let mut statement = self.db.prepare(&format!(
                "SELECT rowid, snippet(search_fts, 3, ?2, ?3, '…', {SNIPPET_TOKENS})
                 FROM search_fts WHERE search_fts MATCH ?1 AND rowid IN ({list})"
            ))?;
            let rows = statement.query_map(params![expr, start, end], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (rowid, body) = row?;
                if body.contains(MARK_START)
                    && let Some(id) = by_rowid.get(&rowid)
                {
                    let segments = mark_extra_terms(split_snippet(&body), &body_short);
                    result.insert((*id).clone(), segments);
                }
            }
        }
        if !att_long.is_empty() {
            let expr = att_long
                .iter()
                .map(|t| format!("(attachments : {})", fts_quote(t)))
                .collect::<Vec<_>>()
                .join(" OR ");
            let mut statement = self.db.prepare(&format!(
                "SELECT rowid, snippet(search_fts, 4, ?2, ?3, '…', {SNIPPET_TOKENS})
                 FROM search_fts WHERE search_fts MATCH ?1 AND rowid IN ({list})"
            ))?;
            let rows = statement.query_map(params![expr, start, end], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (rowid, attachments) = row?;
                if attachments.contains(MARK_START)
                    && let Some(id) = by_rowid.get(&rowid)
                    && !result.contains_key(*id)
                {
                    let segments = mark_extra_terms(split_snippet(&attachments), &att_short);
                    result.insert((*id).clone(), segments);
                }
            }
        }
        if !body_short.is_empty() || !att_short.is_empty() {
            let all_body_terms: Vec<String> =
                body_long.iter().chain(body_short.iter()).cloned().collect();
            let all_att_terms: Vec<String> =
                att_long.iter().chain(att_short.iter()).cloned().collect();
            let mut statement = self.db.prepare(&format!(
                "SELECT rowid, body, attachments FROM search_fts WHERE rowid IN ({list})"
            ))?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (rowid, body, attachments) = row?;
                let Some(id) = by_rowid.get(&rowid) else {
                    continue;
                };
                if result.contains_key(*id) {
                    continue;
                }
                let found = (!body_short.is_empty())
                    .then(|| short_snippet(&body, &body_short, &all_body_terms))
                    .flatten()
                    .or_else(|| {
                        (!att_short.is_empty())
                            .then(|| short_snippet(&attachments, &att_short, &all_att_terms))
                            .flatten()
                    });
                if let Some(segments) = found {
                    result.insert((*id).clone(), segments);
                }
            }
        }
        Ok(result)
    }
}

// ---------------------------------------------------------------- snippets

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(c);
    }
    out
}

/// Splits `snippet()` output on the private-use markers into plain segments.
pub(crate) fn split_snippet(snippet: &str) -> Vec<SnippetSegment> {
    let mut segments = Vec::new();
    let mut text = String::new();
    let mut hit = false;
    let mut push = |text: &mut String, hit: bool| {
        if !text.is_empty() {
            segments.push(SnippetSegment {
                text: collapse_whitespace_keep_edges(text),
                hit,
            });
            text.clear();
        }
    };
    for c in snippet.chars() {
        if c == MARK_START {
            push(&mut text, hit);
            hit = true;
        } else if c == MARK_END {
            push(&mut text, hit);
            hit = false;
        } else {
            text.push(c);
        }
    }
    push(&mut text, hit);
    segments
}

fn collapse_whitespace_keep_edges(text: &str) -> String {
    let lead = text.starts_with(char::is_whitespace);
    let trail = text.ends_with(char::is_whitespace);
    let mut out = collapse_whitespace(text);
    if lead {
        out.insert(0, ' ');
    }
    if trail && !out.ends_with(' ') {
        out.push(' ');
    }
    out
}

fn fold_char(c: char) -> char {
    let width_folded = match c {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        '\u{3000}' => ' ',
        _ => c,
    };
    width_folded.to_lowercase().next().unwrap_or(width_folded)
}

fn build_needles(terms: &[String]) -> Vec<Vec<char>> {
    terms
        .iter()
        .map(|term| term.chars().map(fold_char).collect::<Vec<_>>())
        .filter(|needle| !needle.is_empty())
        .collect()
}

fn mark_hit_mask(folded: &[char], needles: &[Vec<char>]) -> (Vec<bool>, bool) {
    let mut hits = vec![false; folded.len()];
    let mut any = false;
    for needle in needles {
        let len = needle.len();
        if len == 0 || len > folded.len() {
            continue;
        }
        for start in 0..=folded.len() - len {
            if folded[start..start + len] == needle.as_slice()[..] {
                hits[start..start + len].fill(true);
                any = true;
            }
        }
    }
    (hits, any)
}

fn push_merged_segment(out: &mut Vec<SnippetSegment>, text: String, hit: bool) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.hit == hit
    {
        last.text.push_str(&text);
    } else {
        out.push(SnippetSegment { text, hit });
    }
}

fn mark_extra_terms(segments: Vec<SnippetSegment>, extra_terms: &[String]) -> Vec<SnippetSegment> {
    if extra_terms.is_empty() {
        return segments;
    }
    let needles = build_needles(extra_terms);
    if needles.is_empty() {
        return segments;
    }
    let mut out = Vec::with_capacity(segments.len());
    for segment in segments {
        if segment.hit {
            push_merged_segment(&mut out, segment.text, true);
            continue;
        }
        let chars: Vec<char> = segment.text.chars().collect();
        let folded: Vec<char> = chars.iter().map(|c| fold_char(*c)).collect();
        let (hits, any) = mark_hit_mask(&folded, &needles);
        if !any {
            push_merged_segment(&mut out, segment.text, false);
            continue;
        }
        let mut run_start = 0;
        while run_start < chars.len() {
            let is_hit = hits[run_start];
            let mut run_end = run_start + 1;
            while run_end < chars.len() && hits[run_end] == is_hit {
                run_end += 1;
            }
            let text: String = chars[run_start..run_end].iter().collect();
            push_merged_segment(&mut out, text, is_hit);
            run_start = run_end;
        }
    }
    out
}

/// Snippet around the first occurrence of any short term, +-40 characters,
/// marking every occurrence of `mark_terms` inside that window.
/// Streams the text in a tiny ring buffer to locate the first hit without
/// allocating full-body `Vec<char>` buffers for 64 KiB bodies.
fn short_snippet(
    text: &str,
    center_terms: &[String],
    mark_terms: &[String],
) -> Option<Vec<SnippetSegment>> {
    let center_needles = build_needles(center_terms);
    let max_needle = center_needles.iter().map(Vec::len).max().unwrap_or(0);
    if max_needle == 0 {
        return None;
    }

    // Stream through `text` keeping only a small sliding char-index ring of
    // `(byte_idx, folded_char)` so we find the earliest needle match in O(N)
    // with O(max_needle) memory instead of allocating two 64 KiB Vec<char>s.
    let mut ring: std::collections::VecDeque<(usize, usize, char)> =
        std::collections::VecDeque::with_capacity(max_needle + 1);
    let mut best_match: Option<(usize, usize, usize)> = None; // (char_idx, byte_idx, needle_len)
    for (char_idx, (byte_idx, ch)) in text.char_indices().enumerate() {
        let f = fold_char(ch);
        if ring.len() == max_needle {
            ring.pop_front();
        }
        ring.push_back((char_idx, byte_idx, f));
        for needle in &center_needles {
            let len = needle.len();
            if len == 0 || ring.len() < len {
                continue;
            }
            let start_off = ring.len() - len;
            let matched = needle
                .iter()
                .enumerate()
                .all(|(i, &nc)| ring[start_off + i].2 == nc);
            if matched {
                let (m_char, m_byte, _) = ring[start_off];
                if best_match.is_none_or(|(best_c, _, _)| m_char < best_c) {
                    best_match = Some((m_char, m_byte, len));
                }
            }
        }
        if let Some((best_c, _, _)) = best_match
            && char_idx >= best_c + max_needle
        {
            break;
        }
    }
    let (at, match_byte, len) = best_match?;

    // Collect only the +-SHORT_CONTEXT window around `match_byte`.
    let mut before_chars: Vec<char> = text[..match_byte]
        .chars()
        .rev()
        .take(SHORT_CONTEXT)
        .collect();
    before_chars.reverse();
    let has_prefix = at > before_chars.len();
    let mut after_iter = text[match_byte..].chars();
    let mut window_chars = before_chars;
    let mut taken_after = 0usize;
    let want_after = len + SHORT_CONTEXT;
    for ch in after_iter.by_ref().take(want_after) {
        window_chars.push(ch);
        taken_after += 1;
    }
    let has_suffix = taken_after == want_after && after_iter.next().is_some();
    let window_folded: Vec<char> = window_chars.iter().map(|c| fold_char(*c)).collect();
    let mark_needles = build_needles(mark_terms);
    let (hits, _) = mark_hit_mask(&window_folded, &mark_needles);

    let mut segments: Vec<SnippetSegment> = Vec::new();
    let mut run_start = 0;
    while run_start < window_chars.len() {
        let is_hit = hits[run_start];
        let mut run_end = run_start + 1;
        while run_end < window_chars.len() && hits[run_end] == is_hit {
            run_end += 1;
        }
        let raw: String = window_chars[run_start..run_end].iter().collect();
        let text = if is_hit {
            collapse_whitespace(&raw)
        } else {
            collapse_whitespace_keep_edges(&raw)
        };
        if !text.is_empty() {
            segments.push(SnippetSegment { text, hit: is_hit });
        }
        run_start = run_end;
    }

    if has_prefix {
        if let Some(first) = segments.first_mut()
            && !first.hit
        {
            first.text.insert(0, '…');
        } else {
            segments.insert(
                0,
                SnippetSegment {
                    text: "…".to_owned(),
                    hit: false,
                },
            );
        }
    }
    if has_suffix {
        if let Some(last) = segments.last_mut()
            && !last.hit
        {
            last.text.push('…');
        } else {
            segments.push(SnippetSegment {
                text: "…".to_owned(),
                hit: false,
            });
        }
    }
    Some(segments)
}

#[cfg(test)]
mod tests;
