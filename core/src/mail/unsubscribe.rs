//! Safe, non-fatal extraction and parsing of RFC 2369 `List-Unsubscribe` headers.
//!
//! Headers come from untrusted senders, so parsing is strictly bounded,
//! panic-free, and only admits plain `http(s)://` links (no embedded
//! credentials) and `mailto:` URIs with at least one valid recipient.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Maximum bytes scanned from a raw `List-Unsubscribe` header.
const MAX_SCAN_BYTES: usize = 8192;
/// Maximum bytes persisted in SQLite for a sanitized `List-Unsubscribe` header.
const MAX_STORED_HEADER_BYTES: usize = 4096;
/// Maximum character length accepted for an individual unsubscribe URI.
const MAX_URI_CHARS: usize = 2048;

/// Validated unsubscribe targets extracted from a message's `List-Unsubscribe` header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailUnsubscribe {
    pub web_url: Option<String>,
    pub mailto_url: Option<String>,
}

/// Extracts and validates all `List-Unsubscribe` headers from a parsed message
/// into a bounded header string suitable for SQLite storage.
pub(crate) fn extract_list_unsubscribe(message: &mail_parser::Message<'_>) -> Option<String> {
    crate::diagnostics::addon(|| extract_list_unsubscribe_inner(message), || None)
}

fn extract_list_unsubscribe_inner(message: &mail_parser::Message<'_>) -> Option<String> {
    let mut parts = Vec::new();
    for header in message.headers() {
        if !header.name().eq_ignore_ascii_case("List-Unsubscribe") {
            continue;
        }
        let raw = message
            .raw_message
            .get(header.offset_start as usize..header.offset_end as usize)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| match header.value() {
                mail_parser::HeaderValue::Text(text) => {
                    let t = text.trim();
                    (!t.is_empty()).then(|| t.to_owned())
                }
                mail_parser::HeaderValue::TextList(list) => {
                    let joined = list.join(", ");
                    let t = joined.trim();
                    (!t.is_empty()).then(|| t.to_owned())
                }
                _ => None,
            });
        if let Some(value) = raw {
            parts.push(value);
        }
    }
    if parts.is_empty() {
        return None;
    }
    sanitize_stored_header(&parts.join(", "))
}

/// Returns a bounded canonicalized header string only when it yields at least one
/// valid unsubscribe target. If both targets together exceed the storage cap, keeps
/// whichever primary target fits instead of dropping both.
pub(crate) fn sanitize_stored_header(raw: &str) -> Option<String> {
    let parsed = parse_list_unsubscribe(raw)?;
    let web = parsed.web_url.map(|u| format!("<{u}>"));
    let mailto = parsed.mailto_url.map(|u| format!("<{u}>"));
    match (web, mailto) {
        (Some(w), Some(m)) => {
            let joined = format!("{w}, {m}");
            if joined.len() <= MAX_STORED_HEADER_BYTES {
                Some(joined)
            } else if w.len() <= MAX_STORED_HEADER_BYTES {
                Some(w)
            } else if m.len() <= MAX_STORED_HEADER_BYTES {
                Some(m)
            } else {
                None
            }
        }
        (Some(single), None) | (None, Some(single)) => {
            (single.len() <= MAX_STORED_HEADER_BYTES).then_some(single)
        }
        (None, None) => None,
    }
}

/// Parses an untrusted `List-Unsubscribe` header into validated `web_url` and/or
/// `mailto_url` targets. Never panics; invalid or adversarial values degrade to `None`.
pub fn parse_list_unsubscribe(raw: &str) -> Option<EmailUnsubscribe> {
    crate::diagnostics::addon(|| parse_list_unsubscribe_inner(raw), || None)
}

fn parse_list_unsubscribe_inner(raw: &str) -> Option<EmailUnsubscribe> {
    let bounded = truncate_utf8(raw, MAX_SCAN_BYTES);
    let cleaned = strip_outer_comments(bounded);
    let tokens = extract_tokens(&cleaned);

    let mut web_url: Option<String> = None;
    let mut web_is_https = false;
    let mut mailto_url: Option<String> = None;

    for raw_token in tokens {
        let unfolded = unfold_uri(&raw_token);
        let token = unfolded.trim();
        if token.is_empty()
            || token.chars().count() > MAX_URI_CHARS
            || token.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            continue;
        }
        if let Some((normalized, is_https)) = parse_web_url(token) {
            if web_url.is_none() || (!web_is_https && is_https) {
                web_url = Some(normalized);
                web_is_https = is_https;
            }
            continue;
        }
        if mailto_url.is_none()
            && let Some(normalized) = parse_mailto_url(token)
        {
            mailto_url = Some(normalized);
        }
    }

    (web_url.is_some() || mailto_url.is_some()).then_some(EmailUnsubscribe {
        web_url,
        mailto_url,
    })
}

fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

/// Strips RFC 2822 parenthesized comments `(comment)` outside `<...>` angle brackets.
fn strip_outer_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_angle = false;
    let mut comment_depth: usize = 0;
    let mut escaped = false;

    for ch in input.chars() {
        if in_angle {
            out.push(ch);
            if ch == '>' {
                in_angle = false;
            }
            continue;
        }
        if comment_depth > 0 {
            if escaped {
                escaped = false;
                continue;
            }
            match ch {
                '\\' => escaped = true,
                '(' => comment_depth = comment_depth.saturating_add(1),
                ')' => comment_depth -= 1,
                _ => {}
            }
            continue;
        }
        match ch {
            '<' => {
                in_angle = true;
                out.push(ch);
            }
            '(' => comment_depth = 1,
            _ => out.push(ch),
        }
    }
    out
}

fn extract_tokens(input: &str) -> Vec<String> {
    let mut bracketed = Vec::new();
    let mut rest = input;
    while let Some(start) = rest.find('<') {
        let after_start = &rest[start + 1..];
        let Some(end) = after_start.find('>') else {
            break;
        };
        bracketed.push(after_start[..end].to_owned());
        rest = &after_start[end + 1..];
    }
    if !bracketed.is_empty() || input.contains('<') || input.contains('>') {
        return bracketed;
    }
    // Non-compliant single-URI fallback when no angle brackets appear at all.
    input
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Removes RFC 5322 header folding whitespace (`CRLF/LF` followed by SP/HTAB) inside a URI.
fn unfold_uri(token: &str) -> String {
    let mut out = String::with_capacity(token.len());
    let bytes = token.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            let mut j = i + 2;
            if j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                    j += 1;
                }
                i = j;
                continue;
            }
        } else if bytes[i] == b'\n' {
            let mut j = i + 1;
            if j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                    j += 1;
                }
                i = j;
                continue;
            }
        }
        let ch = token[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_web_url(token: &str) -> Option<(String, bool)> {
    let parsed = url::Url::parse(token).ok()?;
    let is_https = match parsed.scheme() {
        "https" => true,
        "http" => false,
        _ => return None,
    };
    if parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let normalized = parsed.to_string();
    (normalized.chars().count() <= MAX_URI_CHARS).then_some((normalized, is_https))
}

fn parse_mailto_url(token: &str) -> Option<String> {
    if !token
        .as_bytes()
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"mailto:"))
    {
        return None;
    }
    if token.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let after_scheme = token.get(7..)?;
    let without_hash = after_scheme.split('#').next().unwrap_or(after_scheme);
    let (raw_path, raw_query) = match without_hash.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (without_hash, None),
    };

    let has_path_recipient = !raw_path.is_empty() && has_valid_recipient_list(raw_path);
    let has_query_recipient = raw_query.is_some_and(|query| {
        query.split('&').any(|pair| {
            let Some((key, value)) = pair.split_once('=') else {
                return false;
            };
            key.eq_ignore_ascii_case("to") && has_valid_recipient_list(value)
        })
    });

    if !has_path_recipient && !has_query_recipient {
        return None;
    }
    let normalized = format!("mailto:{after_scheme}");
    (normalized.chars().count() <= MAX_URI_CHARS).then_some(normalized)
}

fn has_valid_recipient_list(raw: &str) -> bool {
    let decoded = percent_decode_lossy(raw);
    decoded.split(',').any(is_valid_email_address)
}

fn is_valid_email_address(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some((local, domain)) = trimmed.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && trimmed.len() <= 320
        && !trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_rfc2369_headers_and_prefers_https() {
        let both = parse_list_unsubscribe(
            "<mailto:unsub@example.com?subject=unsubscribe>, <https://list.example.com/unsub?id=42>",
        )
        .unwrap();
        assert_eq!(
            both,
            EmailUnsubscribe {
                web_url: Some("https://list.example.com/unsub?id=42".into()),
                mailto_url: Some("mailto:unsub@example.com?subject=unsubscribe".into()),
            }
        );

        let upgraded = parse_list_unsubscribe(
            "<http://list.example.com/unsub>, <https://secure.example.com/unsub>",
        )
        .unwrap();
        assert_eq!(
            upgraded.web_url.as_deref(),
            Some("https://secure.example.com/unsub")
        );
        assert_eq!(upgraded.mailto_url, None);
    }

    #[test]
    fn preserves_parentheses_inside_urls_and_strips_outer_comments() {
        let parsed = parse_list_unsubscribe(
            "(Click to unsubscribe (fast)) <https://example.com/u(1)?k=v>, (Email) <MAILTO:leave@example.com>",
        )
        .unwrap();
        assert_eq!(
            parsed.web_url.as_deref(),
            Some("https://example.com/u(1)?k=v")
        );
        assert_eq!(
            parsed.mailto_url.as_deref(),
            Some("mailto:leave@example.com")
        );
    }

    #[test]
    fn handles_folded_urls_and_bare_single_uris() {
        let folded = parse_list_unsubscribe("<https://example.com/unsub/\r\n\tabc123>").unwrap();
        assert_eq!(
            folded.web_url.as_deref(),
            Some("https://example.com/unsub/abc123")
        );

        let bare = parse_list_unsubscribe("https://example.com/leave").unwrap();
        assert_eq!(bare.web_url.as_deref(), Some("https://example.com/leave"));

        let bare_mailto = parse_list_unsubscribe("mailto:unsub@example.com").unwrap();
        assert_eq!(
            bare_mailto.mailto_url.as_deref(),
            Some("mailto:unsub@example.com")
        );
    }

    #[test]
    fn supports_query_to_mailto_and_percent_encoded_addresses() {
        let parsed =
            parse_list_unsubscribe("<mailto:?to=unsub%40example.com&subject=bye>").unwrap();
        assert_eq!(
            parsed.mailto_url.as_deref(),
            Some("mailto:?to=unsub%40example.com&subject=bye")
        );
    }

    #[test]
    fn rejects_adversarial_and_malformed_headers_without_panicking() {
        for bad in [
            "",
            "   ",
            "<退订链接>",
            "<取消订阅>",
            "<🎉🎉🎉>",
            "<äöüäöü>",
            "退订链接",
            "<javascript:alert(1)>",
            "<data:text/html,<script>alert(1)</script>>",
            "<file:///etc/passwd>",
            "<https://user:pass@example.com/unsub>",
            "<mailto:>",
            "<mailto:?subject=unsubscribe>",
            "<mailto:not-an-email>",
            "<https://example.com/\x00bad>",
            "<https://example.com/unbalanced",
            "plain text without any url",
        ] {
            assert_eq!(parse_list_unsubscribe(bad), None, "input: {bad}");
        }

        let huge = format!("<https://example.com/{}>", "a".repeat(20_000));
        assert_eq!(parse_list_unsubscribe(&huge), None);

        // Long dual-target headers exceeding MAX_STORED_HEADER_BYTES preserve primary target instead of dropping both.
        let long_web = format!("https://example.com/{}", "a".repeat(2027));
        let long_mailto = format!("mailto:unsub@example.com?body={}", "b".repeat(2017));
        let stored = sanitize_stored_header(&format!("<{long_web}>, <{long_mailto}>")).unwrap();
        assert_eq!(
            parse_list_unsubscribe(&stored),
            Some(EmailUnsubscribe {
                web_url: Some(long_web),
                mailto_url: None,
            })
        );
    }

    #[test]
    fn extracts_multiple_list_unsubscribe_headers_from_mime() {
        let raw = concat!(
            "From: News <news@example.com>\r\n",
            "Subject: Weekly\r\n",
            "List-Unsubscribe: <mailto:leave@example.com>\r\n",
            "List-Unsubscribe: <https://example.com/unsub>\r\n",
            "\r\n",
            "Hello\r\n",
        );
        let parsed = mail_parser::MessageParser::default()
            .parse(raw.as_bytes())
            .unwrap();
        let extracted = extract_list_unsubscribe(&parsed).unwrap();
        assert_eq!(
            parse_list_unsubscribe(&extracted),
            Some(EmailUnsubscribe {
                web_url: Some("https://example.com/unsub".into()),
                mailto_url: Some("mailto:leave@example.com".into()),
            })
        );
    }
}
