//! RFC 6068 `mailto:` URL parsing and sanitization for external draft creation.
//!
//! Kept in 1:1 parity with `frontend/src/features/mail/mailto.ts` via the shared
//! vector fixture `frontend/src/features/mail/__fixtures__/mailto-vectors.json`.
//! Unknown parameters (including `attach=` / `attachment=`) are intentionally
//! ignored so untrusted external links can never attach local files.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::validate::{MAX_NAME_CHARS, MAX_RECIPIENTS, MAX_SUBJECT_BYTES, valid_address};
use crate::mail::MailAddress;

const MAX_BODY_CHARS: usize = 32_768;

/// Sanitized draft prefill fields extracted from a `mailto:` URL.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailtoPrefill {
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    pub bcc: Vec<MailAddress>,
    pub subject: String,
    pub body_html: String,
}

fn is_header_control(ch: char) -> bool {
    matches!(ch, '\u{0000}'..='\u{001F}' | '\u{007F}'..='\u{009F}')
}

fn is_stripped_body_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{0000}'..='\u{0008}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000E}'..='\u{001F}'
            | '\u{007F}'..='\u{009F}'
    )
}

fn clean_display_name(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let replaced: String = raw
        .chars()
        .map(|ch| if is_header_control(ch) { ' ' } else { ch })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let truncated: String = collapsed.chars().take(MAX_NAME_CHARS).collect();
    let trimmed = truncated.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn sanitize_recipient(name: Option<&str>, address: &str) -> Option<MailAddress> {
    let address = address.trim();
    if !valid_address(address) {
        return None;
    }
    Some(MailAddress {
        name: clean_display_name(name),
        address: address.to_owned(),
    })
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_percent_byte(bytes: &[u8], index: usize) -> Option<u8> {
    if index + 2 >= bytes.len() || bytes[index] != b'%' {
        return None;
    }
    let hi = hex_nibble(bytes[index + 1])?;
    let lo = hex_nibble(bytes[index + 2])?;
    Some((hi << 4) | lo)
}

/// Decodes percent-encoded segments without turning `+` into a space (RFC 6068)
/// and tolerates malformed `%` sequences without failing.
fn safe_percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut i = 0;
    while i < bytes.len() {
        if parse_percent_byte(bytes, i).is_some() {
            let run_start = i;
            let mut decoded_bytes = Vec::new();
            while let Some(b) = parse_percent_byte(bytes, i) {
                decoded_bytes.push(b);
                i += 3;
            }
            if let Ok(text) = std::str::from_utf8(&decoded_bytes) {
                out.push_str(text);
            } else {
                let mut j = 0;
                while j < decoded_bytes.len() {
                    let mut matched = false;
                    for len in (1..=4).rev() {
                        if j + len > decoded_bytes.len() {
                            continue;
                        }
                        if let Ok(text) = std::str::from_utf8(&decoded_bytes[j..j + len])
                            && text.chars().count() == 1
                        {
                            out.push_str(text);
                            j += len;
                            matched = true;
                            break;
                        }
                    }
                    if !matched {
                        let raw_pos = run_start + j * 3;
                        out.push_str(&value[raw_pos..raw_pos + 3]);
                        j += 1;
                    }
                }
            }
        } else {
            let ch = value[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn split_recipients(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    let mut angle_depth: usize = 0;

    for ch in raw.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            current.push(ch);
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
            continue;
        }
        if !in_quotes {
            if ch == '<' {
                angle_depth += 1;
            } else if ch == '>' && angle_depth > 0 {
                angle_depth -= 1;
            } else if (ch == ',' || ch == ';') && angle_depth == 0 {
                let trimmed = current.trim();
                if !trimmed.is_empty() {
                    tokens.push(trimmed.to_owned());
                }
                current.clear();
                continue;
            }
        }
        current.push(ch);
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        tokens.push(trimmed.to_owned());
    }
    tokens
}

fn unescape_quoted_name(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(&next) = chars.peek()
            && (next == '"' || next == '\\')
        {
            out.push(next);
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}

fn parse_recipient_token(token: &str) -> Option<MailAddress> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.ends_with('>')
        && let Some(open) = trimmed[..trimmed.len() - 1].rfind('<')
    {
        let addr = &trimmed[open + 1..trimmed.len() - 1];
        if !addr.is_empty() && !addr.contains('<') && !addr.contains('>') {
            let raw_name = trimmed[..open].trim();
            let unquoted =
                if raw_name.len() >= 2 && raw_name.starts_with('"') && raw_name.ends_with('"') {
                    unescape_quoted_name(&raw_name[1..raw_name.len() - 1])
                } else {
                    raw_name.to_owned()
                };
            let name = (!unquoted.is_empty()).then_some(unquoted.as_str());
            return sanitize_recipient(name, addr);
        }
    }
    sanitize_recipient(None, trimmed)
}

fn parse_recipient_list(raw: &str) -> Vec<MailAddress> {
    split_recipients(raw)
        .into_iter()
        .filter_map(|token| parse_recipient_token(&token))
        .collect()
}

fn dedupe_recipients(list: Vec<MailAddress>) -> Vec<MailAddress> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(list.len());
    for entry in list {
        let key = entry.address.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(entry);
        }
    }
    out
}

fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut bytes = 0;
    let mut out = String::new();
    for ch in text.chars() {
        let len = ch.len_utf8();
        if bytes + len > max_bytes {
            break;
        }
        out.push(ch);
        bytes += len;
    }
    out.trim_end().to_owned()
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn plain_body_to_draft_html(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            normalized.push('\n');
        } else if !is_stripped_body_control(ch) {
            normalized.push(ch);
        }
    }
    if normalized.trim().is_empty() {
        return String::new();
    }
    let limited: String = normalized.chars().take(MAX_BODY_CHARS).collect();
    limited
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                "<p></p>".to_owned()
            } else {
                format!("<p>{}</p>", escape_html(line))
            }
        })
        .collect()
}

/// Safely parses a `mailto:` URL into sanitized draft prefill fields.
/// Returns `None` if the URL is not a `mailto:` link or yields no usable data.
pub fn parse_mailto_url(raw: &str) -> Option<MailtoPrefill> {
    let trimmed = raw.trim();
    if trimmed.len() < 7 || !trimmed.as_bytes()[..7].eq_ignore_ascii_case(b"mailto:") {
        return None;
    }
    let without_scheme = &trimmed[7..];
    let without_hash = match without_scheme.find('#') {
        Some(idx) => &without_scheme[..idx],
        None => without_scheme,
    };
    let (raw_path, raw_query) = match without_hash.find('?') {
        Some(idx) => (&without_hash[..idx], &without_hash[idx + 1..]),
        None => (without_hash, ""),
    };

    let mut to_list = Vec::new();
    let mut cc_list = Vec::new();
    let mut bcc_list = Vec::new();
    let mut subject = String::new();
    let mut body_html = String::new();

    if !raw_path.is_empty() {
        to_list.extend(parse_recipient_list(&safe_percent_decode(raw_path)));
    }

    if !raw_query.is_empty() {
        for part in raw_query.split('&') {
            if part.is_empty() {
                continue;
            }
            let (raw_key, raw_value) = match part.find('=') {
                Some(eq) => (&part[..eq], &part[eq + 1..]),
                None => (part, ""),
            };
            let key = safe_percent_decode(raw_key).trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            let value = safe_percent_decode(raw_value);
            match key.as_str() {
                "to" => to_list.extend(parse_recipient_list(&value)),
                "cc" => cc_list.extend(parse_recipient_list(&value)),
                "bcc" => bcc_list.extend(parse_recipient_list(&value)),
                "subject" if subject.is_empty() => {
                    let cleaned: String = value
                        .chars()
                        .map(|ch| if is_header_control(ch) { ' ' } else { ch })
                        .collect();
                    let trimmed_subject = cleaned.trim();
                    if !trimmed_subject.is_empty() {
                        subject = truncate_utf8_bytes(trimmed_subject, MAX_SUBJECT_BYTES);
                    }
                }
                "body" if body_html.is_empty() => {
                    body_html = plain_body_to_draft_html(&value);
                }
                _ => {}
            }
        }
    }

    let mut to = dedupe_recipients(to_list);
    let mut cc = dedupe_recipients(cc_list);
    let mut bcc = dedupe_recipients(bcc_list);

    let mut remaining = MAX_RECIPIENTS;
    to.truncate(remaining);
    remaining -= to.len();
    cc.truncate(remaining);
    remaining -= cc.len();
    bcc.truncate(remaining);

    if to.is_empty()
        && cc.is_empty()
        && bcc.is_empty()
        && subject.is_empty()
        && body_html.is_empty()
    {
        return None;
    }

    Some(MailtoPrefill {
        to,
        cc,
        bcc,
        subject,
        body_html,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Vector {
        name: String,
        input: String,
        expected: Option<MailtoPrefill>,
    }

    #[test]
    fn matches_shared_mailto_vectors_with_frontend() {
        let raw =
            include_str!("../../../frontend/src/features/mail/__fixtures__/mailto-vectors.json");
        let vectors: Vec<Vector> = serde_json::from_str(raw).unwrap();
        assert!(!vectors.is_empty());
        for vector in vectors {
            assert_eq!(
                parse_mailto_url(&vector.input),
                vector.expected,
                "vector failed: {}",
                vector.name
            );
        }
    }

    #[test]
    fn enforces_subject_byte_limit_recipient_cap_and_body_char_cap() {
        let long_subject = "你".repeat(400);
        let parsed =
            parse_mailto_url(&format!("mailto:alice@example.com?subject={long_subject}")).unwrap();
        assert!(parsed.subject.len() <= MAX_SUBJECT_BYTES);
        assert!(!parsed.subject.contains('\u{FFFD}'));
        assert_eq!(parsed.subject.chars().count(), 332);

        let eighty_to = (0..80)
            .map(|i| format!("to{i}@example.com"))
            .collect::<Vec<_>>()
            .join(",");
        let forty_cc = (0..40)
            .map(|i| format!("cc{i}@example.com"))
            .collect::<Vec<_>>()
            .join(",");
        let limited = parse_mailto_url(&format!(
            "mailto:{eighty_to}?cc={forty_cc}&bcc=extra@example.com"
        ))
        .unwrap();
        assert_eq!(limited.to.len(), 80);
        assert_eq!(limited.cc.len(), 20);
        assert_eq!(limited.bcc.len(), 0);

        let huge_body = "x".repeat(40_000);
        let parsed_body =
            parse_mailto_url(&format!("mailto:alice@example.com?body={huge_body}")).unwrap();
        assert_eq!(
            parsed_body.body_html,
            format!("<p>{}</p>", "x".repeat(MAX_BODY_CHARS))
        );

        let long_name = "张".repeat(300);
        let parsed_name = parse_mailto_url(&format!("mailto:{long_name} <a@example.com>")).unwrap();
        assert_eq!(
            parsed_name.to[0].name.as_deref().unwrap().chars().count(),
            MAX_NAME_CHARS
        );
    }
}
