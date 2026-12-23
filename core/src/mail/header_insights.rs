//! Offline, bounded RFC 5322 header inspection for the reader.
//!
//! Only the outer RFC 5322 header block (before the first blank line, capped at
//! [`MAX_RAW_HEADER_BYTES`]) is ever inspected or returned; message bodies and
//! HTML never pass through this module. All parsing is purely local, makes zero
//! network requests, and should be executed inside [`crate::diagnostics::addon`]
//! so malformed headers degrade gracefully without affecting reading.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone, Utc};
use mail_parser::MessageParser;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Maximum outer RFC 5322 header bytes read/returned for inspection.
pub const MAX_RAW_HEADER_BYTES: usize = 256 * 1024;
/// Maximum number of `Received` hops retained in [`EmailHeaderInsights::hops`].
const MAX_RECEIVED_HOPS: usize = 32;
const MAX_FIELD_CHARS: usize = 160;
const MAX_DETAIL_CHARS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AuthMechanismStatus {
    Pass,
    Fail,
    Softfail,
    Neutral,
    None,
    Temperror,
    Permerror,
    Policy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AuthCheckResult {
    pub status: AuthMechanismStatus,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailAuthSummary {
    pub authserv_id: Option<String>,
    pub spf: Option<AuthCheckResult>,
    pub dkim: Option<AuthCheckResult>,
    pub dmarc: Option<AuthCheckResult>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SenderDateInfo {
    /// RFC 3339 UTC timestamp parsed from the `Date` header.
    pub sent_at_utc: String,
    /// Wall-clock local date-time (`YYYY-MM-DD HH:MM:SS`) in the sender's offset.
    pub sender_local_time: String,
    /// Fixed UTC offset in minutes (e.g., `+480` for `UTC+08:00`, `-480` for `UTC-08:00`).
    pub utc_offset_minutes: i32,
    /// Human-readable offset label (e.g., `UTC+08:00`, `UTC-05:00`).
    pub utc_offset_label: String,
    /// False when the `Date` header uses `-0000` (RFC 5322 §3.3) or omits a zone.
    pub local_zone_known: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OriginSourceKind {
    /// A public submitting client IP was recorded in `X-Originating-IP` or an
    /// authenticated submission `Received` hop.
    ClientIp,
    /// Only mail-provider / relay server hops are exposed (client IP hidden).
    ProviderRelay,
    /// No delivery routing headers are present (e.g., local-only sent copy).
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailOriginInsight {
    pub kind: OriginSourceKind,
    pub client_ip: Option<String>,
    pub client_ip_header: Option<String>,
    pub relay_provider: Option<String>,
    pub relay_host: Option<String>,
}

impl Default for EmailOriginInsight {
    fn default() -> Self {
        Self {
            kind: OriginSourceKind::Unavailable,
            client_ip: None,
            client_ip_header: None,
            relay_provider: None,
            relay_host: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryHop {
    /// 1-based chronological hop index (1 = earliest hop, N = final delivery).
    pub hop: u32,
    pub from_host: Option<String>,
    pub by_host: Option<String>,
    pub with_protocol: Option<String>,
    pub ip: Option<String>,
    pub timestamp_utc: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailHeaderInsights {
    pub available: bool,
    pub sender_date: Option<SenderDateInfo>,
    pub auth: MailAuthSummary,
    pub origin: EmailOriginInsight,
    pub hops: Vec<DeliveryHop>,
    pub hops_truncated: bool,
    pub message_id: Option<String>,
    pub return_path: Option<String>,
    pub user_agent: Option<String>,
    pub raw_headers: String,
    pub raw_headers_truncated: bool,
}

impl EmailHeaderInsights {
    pub fn unavailable() -> Self {
        Self {
            available: false,
            sender_date: None,
            auth: MailAuthSummary::default(),
            origin: EmailOriginInsight::default(),
            hops: Vec::new(),
            hops_truncated: false,
            message_id: None,
            return_path: None,
            user_agent: None,
            raw_headers: String::new(),
            raw_headers_truncated: false,
        }
    }
}

#[derive(Clone, Debug)]
struct RawHeaderField {
    name: String,
    value: String,
}

/// Inspects a leading byte slice of a raw RFC 5322 message and extracts bounded,
/// sanitized delivery, authentication, sender-timezone, and raw-header insights.
pub fn inspect_raw_headers(raw_prefix: &[u8]) -> EmailHeaderInsights {
    let (header_bytes, raw_headers_truncated) =
        slice_header_block(raw_prefix, MAX_RAW_HEADER_BYTES);
    let (raw_headers, fields) = parse_header_lines(header_bytes);

    let raw_date = find_first_header(&fields, "date");
    let sender_date = parse_sender_date(header_bytes, raw_date);
    let auth = parse_auth_summary(&fields);
    let (hops, hops_truncated) = parse_received_hops(&fields);
    let origin = classify_origin(&fields, &hops);

    let message_id = find_first_header(&fields, "message-id")
        .and_then(|value| sanitize_field(value, MAX_FIELD_CHARS));
    let return_path = find_first_header(&fields, "return-path")
        .and_then(|value| sanitize_field(value, MAX_FIELD_CHARS));
    let user_agent = find_first_header(&fields, "user-agent")
        .or_else(|| find_first_header(&fields, "x-mailer"))
        .and_then(|value| sanitize_field(value, MAX_FIELD_CHARS));

    EmailHeaderInsights {
        available: true,
        sender_date,
        auth,
        origin,
        hops,
        hops_truncated,
        message_id,
        return_path,
        user_agent,
        raw_headers,
        raw_headers_truncated,
    }
}

/// Returns the outer RFC 5322 header block (strictly before the first empty line)
/// capped at `max_bytes`, plus whether the header block had to be truncated.
fn slice_header_block(raw: &[u8], max_bytes: usize) -> (&[u8], bool) {
    let mut pos = 0usize;
    let mut last_line_end = 0usize;

    while pos < raw.len() {
        let line_start = pos;
        let mut line_end = pos;
        while line_end < raw.len() && raw[line_end] != b'\n' && raw[line_end] != b'\r' {
            line_end += 1;
        }
        let next_pos = if line_end < raw.len() {
            if raw[line_end] == b'\r' && line_end + 1 < raw.len() && raw[line_end + 1] == b'\n' {
                line_end + 2
            } else {
                line_end + 1
            }
        } else {
            line_end
        };
        let line_content = &raw[line_start..line_end];

        if line_content.is_empty() {
            // Blank line ends the RFC 5322 header section. Trim trailing CR/LF from
            // the preceding header line so `raw_headers` never carries an extra blank line.
            return (trim_trailing_line_break(&raw[..line_start]), false);
        }

        if next_pos > max_bytes {
            if last_line_end > 0 {
                return (trim_trailing_line_break(&raw[..last_line_end]), true);
            }
            let capped = floor_utf8_boundary(raw, max_bytes);
            return (&raw[..capped], true);
        }

        last_line_end = next_pos;
        pos = next_pos;
    }

    if raw.len() > max_bytes {
        let capped = if last_line_end > 0 && last_line_end <= max_bytes {
            last_line_end
        } else {
            floor_utf8_boundary(raw, max_bytes)
        };
        (trim_trailing_line_break(&raw[..capped]), true)
    } else {
        (trim_trailing_line_break(raw), false)
    }
}

fn trim_trailing_line_break(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    if end > 0 && bytes[end - 1] == b'\n' {
        end -= 1;
    }
    if end > 0 && bytes[end - 1] == b'\r' {
        end -= 1;
    }
    &bytes[..end]
}

fn floor_utf8_boundary(bytes: &[u8], max_bytes: usize) -> usize {
    if max_bytes >= bytes.len() {
        return bytes.len();
    }
    let mut end = max_bytes;
    // Step back across UTF-8 continuation bytes (10xxxxxx) if we landed mid-codepoint.
    while end > 0 && (bytes[end] & 0b1100_0000) == 0b1000_0000 {
        end -= 1;
    }
    end
}

/// Parses raw header bytes into a clean LF-normalized display string (filtering
/// `Bcc`/`Resent-Bcc` and non-printable control characters) and unfolded fields.
fn parse_header_lines(header_bytes: &[u8]) -> (String, Vec<RawHeaderField>) {
    let decoded = String::from_utf8_lossy(header_bytes);
    let normalized = decoded.replace("\r\n", "\n").replace('\r', "\n");
    let mut sanitized_raw = String::with_capacity(normalized.len());
    let mut fields: Vec<RawHeaderField> = Vec::new();
    let mut skipping_sensitive = false;

    for line in normalized.split('\n') {
        let is_continuation = line.starts_with(' ') || line.starts_with('\t');

        if is_continuation {
            if skipping_sensitive {
                continue;
            }
            if let Some(last) = fields.last_mut() {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    if !last.value.is_empty() {
                        last.value.push(' ');
                    }
                    last.value.push_str(trimmed);
                }
            }
            append_sanitized_raw_line(&mut sanitized_raw, line);
            continue;
        }

        if let Some((name, value)) = line.split_once(':') {
            let trimmed_name = name.trim();
            if trimmed_name.eq_ignore_ascii_case("bcc")
                || trimmed_name.eq_ignore_ascii_case("resent-bcc")
            {
                skipping_sensitive = true;
                continue;
            }
            skipping_sensitive = false;
            if !trimmed_name.is_empty() {
                fields.push(RawHeaderField {
                    name: trimmed_name.to_owned(),
                    value: value.trim().to_owned(),
                });
            }
            append_sanitized_raw_line(&mut sanitized_raw, line);
        } else {
            skipping_sensitive = false;
            append_sanitized_raw_line(&mut sanitized_raw, line);
        }
    }

    (sanitized_raw, fields)
}

fn append_sanitized_raw_line(out: &mut String, line: &str) {
    if !out.is_empty() {
        out.push('\n');
    }
    for ch in line.chars() {
        if is_bidi_control(ch) || (ch.is_control() && ch != '\t') {
            continue;
        }
        out.push(ch);
    }
}

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn sanitize_field(value: &str, max_chars: usize) -> Option<String> {
    let mut out = String::new();
    let mut prev_space = true;
    let mut count = 0usize;

    for ch in value.chars() {
        if is_bidi_control(ch) {
            continue;
        }
        let normalized = if ch.is_whitespace() || ch.is_control() {
            ' '
        } else {
            ch
        };
        if normalized == ' ' {
            if prev_space {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        if count >= max_chars {
            break;
        }
        out.push(normalized);
        count += 1;
    }

    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn find_first_header<'a>(fields: &'a [RawHeaderField], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|field| field.name.eq_ignore_ascii_case(name))
        .map(|field| field.value.as_str())
}

/// Strips RFC 5322 `( ... )` comments (handling nested parens and quoted strings).
fn strip_rfc5322_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut depth = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;

    for ch in input.chars() {
        if escaped {
            if depth == 0 {
                out.push(ch);
            }
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            if depth == 0 {
                out.push(ch);
            }
            continue;
        }
        if depth == 0 && ch == '"' {
            in_quotes = !in_quotes;
            out.push(ch);
            continue;
        }
        if !in_quotes {
            if ch == '(' {
                depth += 1;
                out.push(' ');
                continue;
            }
            if ch == ')' && depth > 0 {
                depth -= 1;
                out.push(' ');
                continue;
            }
        }
        if depth == 0 {
            out.push(ch);
        }
    }
    out
}

fn parse_sender_date(header_bytes: &[u8], raw_date: Option<&str>) -> Option<SenderDateInfo> {
    let parsed = MessageParser::default().parse_headers(header_bytes)?;
    let date = parsed.date()?;
    if !date.is_valid() {
        return None;
    }
    let local = NaiveDate::from_ymd_opt(
        i32::from(date.year),
        u32::from(date.month),
        u32::from(date.day),
    )?
    .and_hms_opt(
        u32::from(date.hour),
        u32::from(date.minute),
        u32::from(date.second),
    )?;
    let raw_offset_minutes = i32::from(date.tz_hour) * 60 + i32::from(date.tz_minute);
    let utc_offset_minutes = if date.tz_before_gmt {
        -raw_offset_minutes
    } else {
        raw_offset_minutes
    };
    if !(-12 * 60..=14 * 60).contains(&utc_offset_minutes) {
        return None;
    }
    let fixed = FixedOffset::east_opt(utc_offset_minutes * 60)?;
    let dt_utc = fixed
        .from_local_datetime(&local)
        .single()?
        .with_timezone(&Utc);

    let local_zone_known = raw_date.is_some_and(date_header_has_known_local_zone);
    let sign = if utc_offset_minutes < 0 { '-' } else { '+' };
    let abs = utc_offset_minutes.abs();
    let utc_offset_label = format!("UTC{sign}{:02}:{:02}", abs / 60, abs % 60);
    let sender_local_time = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        date.year, date.month, date.day, date.hour, date.minute, date.second
    );

    Some(SenderDateInfo {
        sent_at_utc: format_utc(dt_utc),
        sender_local_time,
        utc_offset_minutes,
        utc_offset_label,
        local_zone_known,
    })
}

/// Checks whether a raw `Date:` header explicitly carried a known local zone.
/// Per RFC 5322 §3.3, `-0000` specifically means UTC with unknown local zone.
fn date_header_has_known_local_zone(raw_date: &str) -> bool {
    let cleaned = strip_rfc5322_comments(raw_date);
    let Some(last_token) = cleaned.split_whitespace().last() else {
        return false;
    };
    let token = last_token.trim_matches(|c: char| matches!(c, ',' | ';'));
    if token == "-0000" {
        return false;
    }
    if token.len() == 5
        && (token.starts_with('+') || token.starts_with('-'))
        && token[1..].bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    matches!(
        token.to_ascii_uppercase().as_str(),
        "UTC"
            | "GMT"
            | "UT"
            | "EST"
            | "EDT"
            | "CST"
            | "CDT"
            | "MST"
            | "MDT"
            | "PST"
            | "PDT"
            | "JST"
            | "KST"
            | "HKT"
            | "SGT"
            | "IST"
            | "CET"
            | "CEST"
            | "EET"
            | "EEST"
            | "WET"
            | "WEST"
            | "BST"
            | "AEST"
            | "AEDT"
            | "NZST"
            | "NZDT"
    )
}

fn format_utc(dt: DateTime<Utc>) -> String {
    dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Parses SPF/DKIM/DMARC from the topmost receiving `Authentication-Results`
/// header (and any sibling headers added at the same `Received` hop with the
/// same `authserv-id`). Ignores `Authentication-Results` headers below a
/// subsequent `Received:` hop so upstream senders cannot spoof results even by
/// guessing the recipient MX's `authserv-id`. Also handles Exchange Online /
/// Microsoft 365 headers that omit the leading `authserv-id;` prefix.
fn parse_auth_summary(fields: &[RawHeaderField]) -> MailAuthSummary {
    let mut summary = MailAuthSummary::default();
    let mut trusted_hop: Option<usize> = None;
    let mut trusted_authserv_lower: Option<Option<String>> = None;
    let mut received_seen = 0usize;

    for field in fields {
        if field.name.eq_ignore_ascii_case("received") {
            received_seen += 1;
            continue;
        }
        if !field.name.eq_ignore_ascii_case("authentication-results") {
            continue;
        }
        if let Some(hop) = trusted_hop
            && received_seen > hop
        {
            break;
        }

        let cleaned = strip_rfc5322_comments(&field.value);
        let raw_clauses: Vec<&str> = cleaned.split(';').collect();
        let Some(first_clause) = raw_clauses.first().copied() else {
            continue;
        };

        let first_is_method = first_clause
            .split_whitespace()
            .next()
            .and_then(|head| head.split_once('='))
            .is_some_and(|(method_raw, status_raw)| {
                let method = method_raw.split('/').next().unwrap_or(method_raw);
                is_known_auth_method(method) && parse_auth_status(status_raw).is_some()
            });

        let (authserv, method_clauses): (Option<String>, &[&str]) = if first_is_method {
            (None, &raw_clauses[..])
        } else {
            let Some(authserv_raw) = first_clause.split_whitespace().next() else {
                continue;
            };
            let Some(authserv) = sanitize_field(authserv_raw, MAX_FIELD_CHARS) else {
                continue;
            };
            (Some(authserv), &raw_clauses[1..])
        };

        let authserv_key = authserv.as_deref().map(str::to_ascii_lowercase);
        match &trusted_authserv_lower {
            None => {
                trusted_hop = Some(received_seen);
                trusted_authserv_lower = Some(authserv_key);
                summary.authserv_id = authserv;
            }
            Some(expected) if expected == &authserv_key => {}
            Some(_) => continue,
        }

        for clause in method_clauses {
            let trimmed = clause.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                continue;
            }
            let mut tokens = trimmed.split_whitespace();
            let Some(head) = tokens.next() else {
                continue;
            };
            let Some((method_raw, status_raw)) = head.split_once('=') else {
                continue;
            };
            // Strip optional `/version` on method (e.g. `dkim/1=pass`).
            let method = method_raw.split('/').next().unwrap_or(method_raw);
            let Some(status) = parse_auth_status(status_raw) else {
                continue;
            };
            let detail = extract_auth_detail(method, tokens);
            let check = AuthCheckResult { status, detail };

            if method.eq_ignore_ascii_case("spf") {
                if summary.spf.is_none() {
                    summary.spf = Some(check);
                }
            } else if method.eq_ignore_ascii_case("dkim") {
                // When multiple DKIM signatures are evaluated by the same receiving
                // hop (e.g. RSA + Ed25519), prefer a passing signature.
                let replace = match &summary.dkim {
                    None => true,
                    Some(existing) => {
                        existing.status != AuthMechanismStatus::Pass
                            && check.status == AuthMechanismStatus::Pass
                    }
                };
                if replace {
                    summary.dkim = Some(check);
                }
            } else if method.eq_ignore_ascii_case("dmarc") && summary.dmarc.is_none() {
                summary.dmarc = Some(check);
            }
        }
    }

    // Fallback to `Received-SPF` only when it sits at the top (before the 2nd
    // `Received:` header) so an upstream sender cannot spoof it.
    if summary.spf.is_none() {
        let mut received_seen = 0usize;
        for field in fields {
            if field.name.eq_ignore_ascii_case("received") {
                received_seen += 1;
                if received_seen >= 2 {
                    break;
                }
                continue;
            }
            if field.name.eq_ignore_ascii_case("received-spf") {
                let cleaned = strip_rfc5322_comments(&field.value);
                if let Some(first_word) = cleaned.split_whitespace().next()
                    && let Some(status) = parse_auth_status(first_word)
                {
                    let detail = extract_received_spf_detail(&cleaned);
                    summary.spf = Some(AuthCheckResult { status, detail });
                    break;
                }
            }
        }
    }

    summary
}

fn is_known_auth_method(method: &str) -> bool {
    matches!(
        method.to_ascii_lowercase().as_str(),
        "spf" | "dkim" | "dmarc" | "arc" | "auth" | "iprev" | "compauth" | "sender-id"
    )
}

fn parse_auth_status(raw: &str) -> Option<AuthMechanismStatus> {
    let token = raw
        .trim_matches(|c: char| matches!(c, ';' | ',' | ')' | '('))
        .to_ascii_lowercase();
    match token.as_str() {
        "pass" => Some(AuthMechanismStatus::Pass),
        "fail" | "hardfail" | "reject" | "quarantine" => Some(AuthMechanismStatus::Fail),
        "softfail" => Some(AuthMechanismStatus::Softfail),
        "neutral" => Some(AuthMechanismStatus::Neutral),
        "none" => Some(AuthMechanismStatus::None),
        "temperror" => Some(AuthMechanismStatus::Temperror),
        "permerror" => Some(AuthMechanismStatus::Permerror),
        "policy" | "bestguesspass" => Some(AuthMechanismStatus::Policy),
        _ => None,
    }
}

fn extract_auth_detail<'a>(method: &str, tokens: impl Iterator<Item = &'a str>) -> Option<String> {
    let preferred_keys: &[&str] = if method.eq_ignore_ascii_case("dkim") {
        &["header.d", "header.i", "header.s"]
    } else if method.eq_ignore_ascii_case("dmarc") {
        &["header.from", "policy.published-domain-policy"]
    } else {
        &["smtp.mailfrom", "smtp.helo", "header.from"]
    };

    let pairs: Vec<(&str, &str)> = tokens.filter_map(|tok| tok.split_once('=')).collect();
    for key in preferred_keys {
        if let Some((_, val)) = pairs.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            let cleaned = val.trim_matches(|c: char| matches!(c, '"' | '\'' | '<' | '>' | ';'));
            let cleaned = cleaned.strip_prefix('@').unwrap_or(cleaned);
            if let Some(sanitized) = sanitize_field(cleaned, MAX_DETAIL_CHARS) {
                return Some(sanitized);
            }
        }
    }
    None
}

fn extract_received_spf_detail(cleaned: &str) -> Option<String> {
    for part in cleaned.split(';') {
        for token in part.split_whitespace() {
            if let Some((k, v)) = token.split_once('=')
                && (k.eq_ignore_ascii_case("envelope-from")
                    || k.eq_ignore_ascii_case("domain")
                    || k.eq_ignore_ascii_case("client-ip"))
            {
                let v = v.trim_matches(|c: char| matches!(c, '"' | '\'' | '<' | '>'));
                if let Some(sanitized) = sanitize_field(v, MAX_DETAIL_CHARS) {
                    return Some(sanitized);
                }
            }
        }
    }
    None
}

fn parse_received_hops(fields: &[RawHeaderField]) -> (Vec<DeliveryHop>, bool) {
    let received: Vec<&str> = fields
        .iter()
        .filter(|field| field.name.eq_ignore_ascii_case("received"))
        .map(|field| field.value.as_str())
        .collect();

    if received.is_empty() {
        return (Vec::new(), false);
    }

    // `Received` headers are prepended top-down; reverse for chronological order (Hop 1 = earliest).
    let total = received.len();
    let truncated = total > MAX_RECEIVED_HOPS;
    let mut hops = Vec::with_capacity(total.min(MAX_RECEIVED_HOPS));

    let keep_indices: Vec<usize> = if truncated {
        let head = MAX_RECEIVED_HOPS / 2;
        let tail = MAX_RECEIVED_HOPS - head;
        (0..head).chain((total - tail)..total).collect()
    } else {
        (0..total).collect()
    };

    for chrono_idx in keep_indices {
        let raw = received[total - 1 - chrono_idx];
        let mut hop = parse_single_received(raw);
        hop.hop = u32::try_from(chrono_idx + 1).unwrap_or(u32::MAX);
        hops.push(hop);
    }

    (hops, truncated)
}

fn parse_single_received(raw: &str) -> DeliveryHop {
    let (clauses_part, date_part) = match raw.rsplit_once(';') {
        Some((left, right)) => (left.trim(), Some(right.trim())),
        None => (raw.trim(), None),
    };

    let timestamp_utc = date_part.and_then(parse_received_timestamp);
    let (from_host, from_clause_ip) = extract_received_from(clauses_part);
    let by_host = extract_received_keyword_host(clauses_part, "by");
    let with_protocol = extract_received_keyword_token(clauses_part, "with");

    DeliveryHop {
        hop: 0,
        from_host,
        by_host,
        with_protocol,
        ip: from_clause_ip,
        timestamp_utc,
    }
}

fn parse_received_timestamp(raw_date: &str) -> Option<String> {
    if raw_date.is_empty() || raw_date.len() > 256 {
        return None;
    }
    let synthetic = format!("Date: {raw_date}\r\n\r\n");
    let info = parse_sender_date(synthetic.as_bytes(), Some(raw_date))?;
    Some(info.sent_at_utc)
}

fn extract_received_from(clauses: &str) -> (Option<String>, Option<String>) {
    let Some(from_segment) = slice_between_received_keywords(clauses, "from") else {
        return (None, None);
    };
    // Prefer MTA-verified peer IP inside parenthesized comment `from helo (rdns [peer-ip])`
    // over unverified client-supplied `EHLO` literals like `from [8.8.8.8]`.
    let ip =
        extract_ip_inside_parens(from_segment).or_else(|| extract_first_public_ip(from_segment));
    let cleaned = strip_rfc5322_comments(from_segment);
    let host_token = cleaned.split_whitespace().next();
    let host = host_token
        .map(clean_host_token)
        .and_then(|value| sanitize_field(&value, MAX_FIELD_CHARS));
    (host, ip)
}

fn extract_ip_inside_parens(segment: &str) -> Option<String> {
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (idx, ch) in segment.char_indices() {
        if ch == '(' {
            if depth == 0 {
                start = Some(idx + 1);
            }
            depth += 1;
        } else if ch == ')' && depth > 0 {
            depth -= 1;
            if depth == 0
                && let Some(begin) = start.take()
                && let Some(ip) = extract_first_public_ip(&segment[begin..idx])
            {
                return Some(ip);
            }
        }
    }
    None
}

fn extract_received_keyword_host(clauses: &str, keyword: &str) -> Option<String> {
    let segment = slice_between_received_keywords(clauses, keyword)?;
    let cleaned = strip_rfc5322_comments(segment);
    let token = cleaned.split_whitespace().next()?;
    let host = clean_host_token(token);
    sanitize_field(&host, MAX_FIELD_CHARS)
}

fn extract_received_keyword_token(clauses: &str, keyword: &str) -> Option<String> {
    let segment = slice_between_received_keywords(clauses, keyword)?;
    let cleaned = strip_rfc5322_comments(segment);
    let token = cleaned.split_whitespace().next()?;
    sanitize_field(token, 48)
}

/// Slices the text immediately after a top-level (non-comment) RFC 5322 `Received`
/// keyword (`from`, `by`, `with`, `via`, `id`, `for`) up to the next top-level keyword.
fn slice_between_received_keywords<'a>(clauses: &'a str, target: &str) -> Option<&'a str> {
    let tokens = top_level_word_spans(clauses);
    let mut start_after: Option<usize> = None;

    for (start, end, word) in tokens {
        if let Some(seg_start) = start_after {
            if is_received_keyword(word) {
                return Some(clauses[seg_start..start].trim());
            }
        } else if word.eq_ignore_ascii_case(target) {
            start_after = Some(end);
        }
    }

    start_after.map(|seg_start| clauses[seg_start..].trim())
}

fn is_received_keyword(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "from" | "by" | "via" | "with" | "id" | "for"
    )
}

fn top_level_word_spans(input: &str) -> Vec<(usize, usize, &str)> {
    let mut spans = Vec::new();
    let mut depth = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;
    let mut word_start: Option<usize> = None;

    for (idx, ch) in input.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if depth == 0 && ch == '"' {
            in_quotes = !in_quotes;
            if let Some(start) = word_start.take() {
                spans.push((start, idx, &input[start..idx]));
            }
            continue;
        }
        if !in_quotes {
            if ch == '(' {
                if let Some(start) = word_start.take() {
                    spans.push((start, idx, &input[start..idx]));
                }
                depth += 1;
                continue;
            }
            if ch == ')' && depth > 0 {
                depth -= 1;
                continue;
            }
        }
        if depth == 0 && !in_quotes {
            if ch.is_whitespace() {
                if let Some(start) = word_start.take() {
                    spans.push((start, idx, &input[start..idx]));
                }
            } else if word_start.is_none() {
                word_start = Some(idx);
            }
        }
    }
    if let Some(start) = word_start {
        spans.push((start, input.len(), &input[start..]));
    }
    spans
}

fn clean_host_token(token: &str) -> String {
    token
        .trim_matches(|c: char| matches!(c, ',' | ';' | '<' | '>'))
        .trim_end_matches('.')
        .to_owned()
}

fn extract_first_public_ip(text: &str) -> Option<String> {
    // Prefer bracketed IP literals `[1.2.3.4]` or `[IPv6:...]` first because MTAs
    // record the verified TCP peer address inside square brackets.
    let mut cursor = text;
    while let Some(open) = cursor.find('[') {
        let rest = &cursor[open + 1..];
        let Some(close) = rest.find(']') else {
            break;
        };
        let inside = &rest[..close];
        if let Some(ip) = parse_public_ip_candidate(inside) {
            return Some(ip.to_string());
        }
        cursor = &rest[close + 1..];
    }

    for raw_token in text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';')) {
        if let Some(ip) = parse_public_ip_candidate(raw_token) {
            return Some(ip.to_string());
        }
    }
    None
}

fn parse_public_ip_candidate(raw: &str) -> Option<IpAddr> {
    let trimmed = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')' | '<' | '>' | ',' | ';'));
    let stripped = trimmed
        .strip_prefix("IPv6:")
        .or_else(|| trimmed.strip_prefix("ipv6:"))
        .or_else(|| trimmed.strip_prefix("IPV6:"))
        .unwrap_or(trimmed);
    let ip: IpAddr = stripped.parse().ok()?;
    let normalized = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        IpAddr::V4(v4) => IpAddr::V4(v4),
    };
    is_public_routable_ip(normalized).then_some(normalized)
}

pub(crate) fn is_public_routable_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => is_public_ipv6(v6),
    }
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    if a == 0 // 0.0.0.0/8 unspecified / current network
        || a == 10 // 10.0.0.0/8 private
        || a == 127 // 127.0.0.0/8 loopback
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 CGNAT
        || (a == 169 && b == 254) // 169.254.0.0/16 link-local
        || (a == 172 && (16..=31).contains(&b)) // 172.16.0.0/12 private
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 IETF protocol assignments
        || (a == 192 && b == 0 && c == 2) // 192.0.2.0/24 TEST-NET-1
        || (a == 192 && b == 168) // 192.168.0.0/16 private
        || (a == 198 && (18..=19).contains(&b)) // 198.18.0.0/15 benchmark
        || (a == 198 && b == 51 && c == 100) // 198.51.100.0/24 TEST-NET-2
        || (a == 203 && b == 0 && c == 113) // 203.0.113.0/24 TEST-NET-3
        || a >= 224
    // multicast & reserved
    {
        return false;
    }
    true
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_ipv4(v4);
    }
    let segs = ip.segments();
    // 6to4 (`2002::/16`) embeds an IPv4 address in segs[1..=2] (e.g. Gmail's internal `2002:a05:...`).
    if segs[0] == 0x2002 {
        let embedded = Ipv4Addr::new(
            (segs[1] >> 8) as u8,
            (segs[1] & 0xff) as u8,
            (segs[2] >> 8) as u8,
            (segs[2] & 0xff) as u8,
        );
        return is_public_ipv4(embedded);
    }
    // IPv4-translated (`::ffff:0:0:0/96`)
    if segs[0..=3] == [0, 0, 0, 0] && segs[4] == 0xffff && segs[5] == 0 {
        let embedded = Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        );
        return is_public_ipv4(embedded);
    }
    if ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || (segs[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
        || (segs[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        || (segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0) // 100::/64 discard (RFC 6666)
        || (segs[0] == 0x2001 && segs[1] == 0x0002 && segs[2] == 0) // 2001:2::/48 benchmarking
        || (segs[0] == 0x2001 && (segs[1] & 0xfff0) == 0x0010) // 2001:10::/28 ORCHID
        || (segs[0] == 0x2001 && (segs[1] & 0xfff0) == 0x0020) // 2001:20::/28 ORCHIDv2
        || (segs[0] == 0x2001 && segs[1] == 0x0db8) // 2001:db8::/32 documentation
        || (segs[0] == 0x3fff && (segs[1] & 0xf000) == 0x0000) // 3fff::/20 documentation (RFC 9637)
        || (segs[0] == 0x0064 && segs[1] == 0xff9b)
    // NAT64 well-known prefix
    {
        return false;
    }
    true
}

fn recognize_mail_provider_host(host: &str) -> Option<&'static str> {
    let lower = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let matches_suffix = |domain: &str| {
        lower == domain
            || (lower.len() > domain.len()
                && lower.ends_with(domain)
                && lower.as_bytes()[lower.len() - domain.len() - 1] == b'.')
    };

    const PROVIDERS: &[(&[&str], &str)] = &[
        (
            &["google.com", "gmail.com", "googlemail.com"],
            "Google Mail",
        ),
        (
            &[
                "outlook.com",
                "protection.outlook.com",
                "office365.com",
                "exchangelabs.com",
                "hotmail.com",
                "live.com",
                "microsoft.com",
            ],
            "Microsoft 365 / Outlook",
        ),
        (
            &["icloud.com", "me.com", "mac.com", "apple.com"],
            "iCloud Mail",
        ),
        (&["qq.com", "foxmail.com"], "QQ Mail"),
        (
            &["163.com", "126.com", "yeah.net", "netease.com"],
            "NetEase Mail",
        ),
        (
            &[
                "aliyun.com",
                "aliyun-inc.com",
                "alibabacloud.com",
                "mxhichina.com",
            ],
            "Aliyun Mail",
        ),
        (&["amazonses.com"], "Amazon SES"),
        (&["sendgrid.net", "sendgrid.com"], "SendGrid"),
        (&["mailgun.org", "mailgun.net", "mailgun.us"], "Mailgun"),
        (&["postmarkapp.com", "mtasv.net"], "Postmark"),
        (
            &["protonmail.ch", "proton.me", "protonmail.com"],
            "Proton Mail",
        ),
        (&["fastmail.com", "messagingengine.com"], "Fastmail"),
        (&["feishu.cn", "larksuite.com"], "Feishu Mail"),
        (&["yahoodns.net", "yahoo.com", "ymail.com"], "Yahoo Mail"),
        (
            &["zoho.com", "zohomail.com", "zohomail.eu", "zohomail.in"],
            "Zoho Mail",
        ),
        (&["sparkpostmail.com"], "SparkPost"),
        (&["mandrillapp.com"], "Mandrill"),
    ];

    for (domains, label) in PROVIDERS {
        if domains.iter().any(|domain| matches_suffix(domain)) {
            return Some(label);
        }
    }
    None
}

fn looks_like_mail_server_host(host: &str) -> bool {
    let lower = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if recognize_mail_provider_host(&lower).is_some() {
        return true;
    }
    let first_label = lower.split('.').next().unwrap_or("");
    first_label.starts_with("mail")
        || first_label.starts_with("smtp")
        || first_label.starts_with("mta")
        || first_label.starts_with("mx")
        || first_label.starts_with("relay")
        || first_label.starts_with("outbound")
        || first_label.starts_with("mailer")
        || lower.contains(".smtp-out.")
        || lower.contains(".mail-out.")
}

fn is_authenticated_client_protocol(protocol: &str) -> bool {
    matches!(
        protocol.to_ascii_uppercase().as_str(),
        "ESMTPA" | "ESMTPSA" | "SMTPA" | "SMTPSA" | "LMTPSA"
    )
}

fn classify_origin(fields: &[RawHeaderField], hops: &[DeliveryHop]) -> EmailOriginInsight {
    let mut relay_provider: Option<String> = None;
    let mut relay_host: Option<String> = None;

    for hop in hops {
        if relay_provider.is_none() {
            relay_provider = hop
                .from_host
                .as_deref()
                .and_then(recognize_mail_provider_host)
                .or_else(|| {
                    hop.by_host
                        .as_deref()
                        .and_then(recognize_mail_provider_host)
                })
                .map(str::to_owned);
        }
        if relay_host.is_none() {
            relay_host = hop
                .from_host
                .as_deref()
                .filter(|host| is_meaningful_relay_host(host))
                .or_else(|| {
                    hop.by_host
                        .as_deref()
                        .filter(|host| is_meaningful_relay_host(host))
                })
                .map(str::to_owned);
        }
        if relay_provider.is_some() && relay_host.is_some() {
            break;
        }
    }

    // 1. Explicit `X-Originating-IP` header (prefer top-most header added by the MSA/MTA
    //    so a sender-injected bottom header cannot override it).
    if let Some(client_ip) = fields
        .iter()
        .filter(|field| field.name.eq_ignore_ascii_case("x-originating-ip"))
        .find_map(|field| extract_first_public_ip(&field.value))
    {
        return EmailOriginInsight {
            kind: OriginSourceKind::ClientIp,
            client_ip: Some(client_ip),
            client_ip_header: Some("X-Originating-IP".to_owned()),
            relay_provider,
            relay_host,
        };
    }

    // 2. Earliest `Received` hop: only classify as client IP when a public `from`-clause
    //    peer IP was recorded on an authenticated client submission hop (`ESMTPA`/`ESMTPSA`/etc.)
    //    and does NOT originate from a known mail provider or mail-server hostname.
    if let Some(first_hop) = hops.first()
        && let Some(ip) = &first_hop.ip
    {
        let from_is_provider = first_hop
            .from_host
            .as_deref()
            .is_some_and(|host| recognize_mail_provider_host(host).is_some());
        let from_is_server = first_hop
            .from_host
            .as_deref()
            .is_some_and(looks_like_mail_server_host);
        let authenticated = first_hop
            .with_protocol
            .as_deref()
            .is_some_and(is_authenticated_client_protocol);

        if authenticated && !from_is_provider && !from_is_server {
            return EmailOriginInsight {
                kind: OriginSourceKind::ClientIp,
                client_ip: Some(ip.clone()),
                client_ip_header: Some("Received".to_owned()),
                relay_provider,
                relay_host: first_hop.by_host.clone().or(relay_host),
            };
        }
    }

    if !hops.is_empty() {
        return EmailOriginInsight {
            kind: OriginSourceKind::ProviderRelay,
            client_ip: None,
            client_ip_header: None,
            relay_provider,
            relay_host,
        };
    }

    EmailOriginInsight::default()
}

fn is_meaningful_relay_host(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("localhost")
        || trimmed.eq_ignore_ascii_case("unknown")
    {
        return false;
    }
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return false;
    }
    trimmed.contains('.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::addon;

    #[test]
    fn gmail_cloud_relay_is_classified_as_provider_relay_not_client_ip() {
        let raw = concat!(
            "Delivered-To: me@example.com\r\n",
            "Received: by 2002:a05:6000:1234:: with SMTP id abc;\r\n",
            "        Tue, 23 Dec 2026 10:15:30 -0800 (PST)\r\n",
            "Authentication-Results: mx.google.com;\r\n",
            "       dkim=pass header.i=@gmail.com header.s=20230601 header.b=xyz;\r\n",
            "       spf=pass (google.com: domain of alice@gmail.com designates 209.85.220.41 as permitted sender) smtp.mailfrom=alice@gmail.com;\r\n",
            "       dmarc=pass (p=NONE sp=QUARANTINE dis=NONE) header.from=gmail.com\r\n",
            "Received: from mail-sor-f41.google.com (mail-sor-f41.google.com. [209.85.220.41])\r\n",
            "        by mx.google.com with SMTPS id def\r\n",
            "        for <me@example.com>;\r\n",
            "        Tue, 23 Dec 2026 10:15:28 -0800 (PST)\r\n",
            "Date: Tue, 23 Dec 2026 18:15:25 +0800\r\n",
            "Message-ID: <msg-gmail@mail.gmail.com>\r\n",
            "Return-Path: <alice@gmail.com>\r\n",
            "Subject: Hello\r\n",
            "\r\n",
            "<html><body>SECRET HTML BODY MUST NEVER APPEAR</body></html>\r\n",
        );

        let insights = inspect_raw_headers(raw.as_bytes());
        assert!(insights.available);
        assert!(!insights.raw_headers_truncated);
        assert!(!insights.raw_headers.contains("SECRET HTML BODY"));

        let date = insights.sender_date.expect("sender date");
        assert!(date.local_zone_known);
        assert_eq!(date.utc_offset_minutes, 480);
        assert_eq!(date.utc_offset_label, "UTC+08:00");
        assert_eq!(date.sender_local_time, "2026-12-23 18:15:25");
        assert_eq!(date.sent_at_utc, "2026-12-23T10:15:25.000Z");

        assert_eq!(insights.origin.kind, OriginSourceKind::ProviderRelay);
        assert_eq!(insights.origin.client_ip, None);
        assert_eq!(
            insights.origin.relay_provider.as_deref(),
            Some("Google Mail")
        );
        assert_eq!(
            insights.origin.relay_host.as_deref(),
            Some("mail-sor-f41.google.com")
        );

        assert_eq!(insights.auth.authserv_id.as_deref(), Some("mx.google.com"));
        assert_eq!(
            insights.auth.spf.as_ref().map(|r| r.status),
            Some(AuthMechanismStatus::Pass)
        );
        assert_eq!(
            insights.auth.spf.as_ref().and_then(|r| r.detail.as_deref()),
            Some("alice@gmail.com")
        );
        assert_eq!(
            insights.auth.dkim.as_ref().map(|r| r.status),
            Some(AuthMechanismStatus::Pass)
        );
        assert_eq!(
            insights
                .auth
                .dkim
                .as_ref()
                .and_then(|r| r.detail.as_deref()),
            Some("gmail.com")
        );
        assert_eq!(
            insights.auth.dmarc.as_ref().map(|r| r.status),
            Some(AuthMechanismStatus::Pass)
        );
        assert_eq!(insights.hops.len(), 2);
        assert_eq!(insights.hops[0].hop, 1);
        assert_eq!(
            insights.hops[0].from_host.as_deref(),
            Some("mail-sor-f41.google.com")
        );
        assert_eq!(insights.hops[0].ip.as_deref(), Some("209.85.220.41"));
        assert_eq!(insights.hops[1].hop, 2);
    }

    #[test]
    fn client_submission_ip_and_x_originating_ip_ignore_private_addresses() {
        let raw_x_orig = concat!(
            "Received: from smtpbg1.qq.com (smtpbg1.qq.com [183.47.101.20]) by mx.example.com with ESMTPS; Tue, 23 Dec 2026 02:00:05 +0000\r\n",
            "X-Originating-IP: [192.168.1.50]\r\n",
            "X-Originating-IP: [113.87.12.34]\r\n",
            "Date: Tue, 23 Dec 2026 07:30:00 +0530\r\n",
            "\r\n",
            "Body\r\n",
        );
        let x_orig = inspect_raw_headers(raw_x_orig.as_bytes());
        assert_eq!(x_orig.origin.kind, OriginSourceKind::ClientIp);
        assert_eq!(x_orig.origin.client_ip.as_deref(), Some("113.87.12.34"));
        assert_eq!(
            x_orig.origin.client_ip_header.as_deref(),
            Some("X-Originating-IP")
        );
        assert_eq!(x_orig.origin.relay_provider.as_deref(), Some("QQ Mail"));
        let date = x_orig.sender_date.expect("date");
        assert_eq!(date.utc_offset_minutes, 330);
        assert_eq!(date.utc_offset_label, "UTC+05:30");
        assert!(date.local_zone_known);

        let raw_esmtpsa = concat!(
            "Received: from smtp.qq.com (smtp.qq.com [183.47.101.20]) by mx.example.com with ESMTPS; Tue, 23 Dec 2026 02:00:05 +0000\r\n",
            "Received: from [8.8.8.8] (unknown [113.87.12.34]) by smtp.qq.com with ESMTPSA; Tue, 23 Dec 2026 10:00:00 +0800\r\n",
            "Date: Tue, 23 Dec 2026 10:00:00 +0800\r\n",
            "\r\n",
        );
        let esmtpsa = inspect_raw_headers(raw_esmtpsa.as_bytes());
        assert_eq!(esmtpsa.origin.kind, OriginSourceKind::ClientIp);
        // Must pick MTA-verified peer IP inside `(...)`, never spoofable EHLO `[8.8.8.8]`.
        assert_eq!(esmtpsa.origin.client_ip.as_deref(), Some("113.87.12.34"));
        assert_eq!(esmtpsa.origin.client_ip_header.as_deref(), Some("Received"));
        assert_eq!(esmtpsa.origin.relay_provider.as_deref(), Some("QQ Mail"));

        // Private/CGNAT/loopback/link-local/RFC5737/6to4-private/special-purpose IPs must never be treated as public.
        for non_public in [
            "10.0.0.1",
            "172.16.0.1",
            "192.168.0.1",
            "127.0.0.1",
            "100.64.0.1",
            "169.254.1.1",
            "203.0.113.5",
            "::1",
            "fe80::1",
            "fc00::1",
            "2001:db8::1",
            "2002:a05:6000:1234::",
            "100::1",
            "2001:2::1",
            "2001:10::1",
            "2001:20::1",
            "3fff::1",
            "::ffff:10.0.0.1",
        ] {
            let ip: IpAddr = non_public.parse().unwrap();
            assert!(!is_public_routable_ip(ip), "{non_public} should be private");
        }
    }

    #[test]
    fn unauthenticated_mta_relays_and_by_clause_ips_are_not_client_ips() {
        // Unknown third-party ESP / corporate relay over ESMTPS must stay ProviderRelay.
        let esp_raw = concat!(
            "Received: from o1.email.github.com (o1.email.github.com [192.254.112.60]) by mx.example.com with ESMTPS; Tue, 23 Dec 2026 10:00:00 +0000\r\n",
            "Date: Tue, 23 Dec 2026 10:00:00 +0000\r\n",
            "\r\n",
        );
        let esp = inspect_raw_headers(esp_raw.as_bytes());
        assert_eq!(esp.origin.kind, OriginSourceKind::ProviderRelay);
        assert_eq!(esp.origin.client_ip, None);
        assert_eq!(
            esp.origin.relay_host.as_deref(),
            Some("o1.email.github.com")
        );

        // Hop with only a `by` IP (no `from` IP) must never promote `by` server IP to ClientIp.
        let by_only_raw = concat!(
            "Received: from localhost ([127.0.0.1]) by mx.example.com ([93.184.216.34]) with ESMTPSA; Tue, 23 Dec 2026 10:00:00 +0000\r\n",
            "Date: Tue, 23 Dec 2026 10:00:00 +0000\r\n",
            "\r\n",
        );
        let by_only = inspect_raw_headers(by_only_raw.as_bytes());
        assert_eq!(by_only.origin.kind, OriginSourceKind::ProviderRelay);
        assert_eq!(by_only.origin.client_ip, None);
        assert_eq!(by_only.hops[0].ip, None);
    }

    #[test]
    fn forged_same_authserv_id_across_received_hop_is_ignored_and_exchange_online_without_authserv_id_parses()
     {
        // Attacker guesses recipient MX's exact authserv-id (`mx.user.example`) and injects a bottom header.
        let spoofed = concat!(
            "Authentication-Results: mx.user.example; spf=fail smtp.mailfrom=spoof.test; dkim=fail header.d=bank.example\r\n",
            "Received: from attacker.test ([113.87.12.34]) by mx.user.example with ESMTPS; Tue, 23 Dec 2026 10:00:00 +0000\r\n",
            "Authentication-Results: mx.user.example; dkim=pass header.d=bank.example; dmarc=pass header.from=bank.example\r\n",
            "Date: Tue, 23 Dec 2026 10:00:00 -0000\r\n",
            "\r\n",
        );
        let insights = inspect_raw_headers(spoofed.as_bytes());
        assert_eq!(
            insights.auth.authserv_id.as_deref(),
            Some("mx.user.example")
        );
        assert_eq!(
            insights.auth.spf.as_ref().map(|r| r.status),
            Some(AuthMechanismStatus::Fail)
        );
        assert_eq!(
            insights.auth.dkim.as_ref().map(|r| r.status),
            Some(AuthMechanismStatus::Fail)
        );
        assert_eq!(insights.auth.dmarc, None);
        let date = insights.sender_date.expect("date");
        assert!(!date.local_zone_known);

        // Exchange Online / Microsoft 365 often omits the `authserv-id;` prefix.
        let m365 = concat!(
            "Authentication-Results: spf=pass (sender IP is 40.107.22.50) smtp.mailfrom=contoso.com; dkim=pass (signature was verified) header.d=contoso.com; dmarc=pass action=none header.from=contoso.com\r\n",
            "Received: from NAM10-DM6-obe.outbound.protection.outlook.com by mail.exchangelabs.com with ESMTPS; Tue, 23 Dec 2026 10:00:00 +0000\r\n",
            "Date: Tue, 23 Dec 2026 10:00:00 +0000\r\n",
            "\r\n",
        );
        let m365_insights = inspect_raw_headers(m365.as_bytes());
        assert_eq!(m365_insights.auth.authserv_id, None);
        assert_eq!(
            m365_insights.auth.spf.as_ref().map(|r| r.status),
            Some(AuthMechanismStatus::Pass)
        );
        assert_eq!(
            m365_insights
                .auth
                .spf
                .as_ref()
                .and_then(|r| r.detail.as_deref()),
            Some("contoso.com")
        );
        assert_eq!(
            m365_insights.auth.dkim.as_ref().map(|r| r.status),
            Some(AuthMechanismStatus::Pass)
        );
        assert_eq!(
            m365_insights.auth.dmarc.as_ref().map(|r| r.status),
            Some(AuthMechanismStatus::Pass)
        );
        assert_eq!(
            m365_insights.origin.relay_provider.as_deref(),
            Some("Microsoft 365 / Outlook")
        );
    }

    #[test]
    fn bare_cr_header_separator_excludes_body_and_trims_trailing_newline() {
        let raw = b"From: alice@example.com\rSubject: Bare CR\r\r<html>SECRET BODY</html>";
        let insights = inspect_raw_headers(raw);
        assert!(insights.available);
        assert!(!insights.raw_headers.contains("SECRET BODY"));
        assert!(!insights.raw_headers.ends_with('\n'));
    }

    #[test]
    fn strips_bidi_overrides_bcc_lines_and_truncates_oversized_headers_safely() {
        let raw = concat!(
            "Authentication-Results: mx.\u{202E}live.com; spf=pass smtp.mailfrom=\u{202E}moc.knab\r\n",
            "Bcc: secret@example.com\r\n",
            "  continued-secret@example.com\r\n",
            "User-Agent: MailX\u{202E}Test/1.0\r\n",
            "Subject: Safe\r\n",
            "\r\n",
            "Body\r\n",
        );
        let insights = inspect_raw_headers(raw.as_bytes());
        assert_eq!(insights.auth.authserv_id.as_deref(), Some("mx.live.com"));
        assert_eq!(
            insights.auth.spf.as_ref().and_then(|r| r.detail.as_deref()),
            Some("moc.knab")
        );
        assert_eq!(insights.user_agent.as_deref(), Some("MailXTest/1.0"));
        assert!(!insights.raw_headers.contains("secret@example.com"));
        assert!(
            !insights
                .raw_headers
                .contains("continued-secret@example.com")
        );
        assert!(!insights.raw_headers.contains('\u{202E}'));

        // Oversized headers truncate cleanly at UTF-8 boundary without panic.
        let mut huge = String::from("Date: Tue, 23 Dec 2026 02:15:00 -0800\r\n");
        while huge.len() <= MAX_RAW_HEADER_BYTES + 1024 {
            huge.push_str("X-Padding: 中文字段填充0123456789abcdef\r\n");
        }
        huge.push_str("\r\nBody text");
        let truncated = inspect_raw_headers(huge.as_bytes());
        assert!(truncated.available);
        assert!(truncated.raw_headers_truncated);
        assert!(truncated.raw_headers.len() <= MAX_RAW_HEADER_BYTES);
        assert!(!truncated.raw_headers.contains("Body text"));
    }

    #[test]
    fn addon_wrapper_falls_back_to_unavailable_on_panic() {
        let fallback = addon(
            || -> EmailHeaderInsights { panic!("simulated parser bug") },
            EmailHeaderInsights::unavailable,
        );
        assert!(!fallback.available);
        assert_eq!(fallback.origin.kind, OriginSourceKind::Unavailable);
    }
}
