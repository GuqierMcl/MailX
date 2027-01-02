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

/// Validated unsubscribe targets extracted from a message's `List-Unsubscribe`
/// and optional RFC 8058 `List-Unsubscribe-Post` headers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailUnsubscribe {
    pub web_url: Option<String>,
    pub mailto_url: Option<String>,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub one_click: bool,
}

/// Checks whether a parsed URL targets a public host (rejecting local hostnames
/// like `localhost` / `.local` / single-label names and non-public IP literals).
fn is_public_web_host(parsed: &url::Url) -> bool {
    let Some(raw_host) = parsed.host_str() else {
        return false;
    };
    let host = raw_host.trim_matches(['[', ']']);
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        crate::net::images::public_ip(ip)
    } else {
        !crate::net::images::transport::local_hostname(host)
    }
}

/// Returns `true` iff `web_url` is an `https://` URL on the default port `443`
/// without embedded credentials, local hostnames, or non-public IP literals.
/// Used to gate RFC 8058 One-Click eligibility.
pub fn is_valid_one_click_https_url(web_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(web_url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host_str().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && (parsed.port().is_none() || parsed.port() == Some(443))
        && is_public_web_host(&parsed)
}

/// Returns `true` iff an untrusted RFC 8058 `List-Unsubscribe-Post` header
/// contains `List-Unsubscribe=One-Click` (case-insensitive per RFC 8058 §3.1),
/// handling folding whitespace and RFC 2822 comments safely.
pub fn has_valid_list_unsubscribe_post(raw: &str) -> bool {
    crate::diagnostics::addon(|| has_valid_list_unsubscribe_post_inner(raw), || false)
}

fn has_valid_list_unsubscribe_post_inner(raw: &str) -> bool {
    let bounded = truncate_utf8(raw, MAX_SCAN_BYTES);
    let unfolded = unfold_uri(bounded);
    let cleaned = strip_comments(&unfolded);
    cleaned.split([';', ',']).any(|part| {
        let Some((key, value)) = part.split_once('=') else {
            return false;
        };
        let key = key.trim();
        let value = value.trim().trim_matches('"').trim();
        key.eq_ignore_ascii_case("List-Unsubscribe") && value.eq_ignore_ascii_case("One-Click")
    })
}

/// Extracts sanitized `List-Unsubscribe` header value and verified RFC 8058
/// One-Click eligibility from a parsed message.
pub(crate) fn extract_unsubscribe_headers(
    message: &mail_parser::Message<'_>,
) -> (Option<String>, bool) {
    crate::diagnostics::addon(
        || extract_unsubscribe_headers_inner(message),
        || (None, false),
    )
}

fn collect_header_values(message: &mail_parser::Message<'_>, target_name: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for header in message.headers() {
        if !header.name().eq_ignore_ascii_case(target_name) {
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
    parts
}

fn extract_unsubscribe_headers_inner(message: &mail_parser::Message<'_>) -> (Option<String>, bool) {
    let unsub_parts = collect_header_values(message, "List-Unsubscribe");
    if unsub_parts.is_empty() {
        return (None, false);
    }
    let Some(stored) = sanitize_stored_header(&unsub_parts.join(", ")) else {
        return (None, false);
    };
    let post_parts = collect_header_values(message, "List-Unsubscribe-Post");
    let has_post = post_parts
        .iter()
        .any(|value| has_valid_list_unsubscribe_post_inner(value));
    let one_click = has_post
        && parse_list_unsubscribe_inner(&stored)
            .and_then(|u| u.web_url)
            .is_some_and(|url| is_valid_one_click_https_url(&url));
    (Some(stored), one_click)
}

/// Extracts `(list_unsubscribe, one_click)` from raw RFC 5322 header bytes
/// (such as a 64 KiB blob prefix or IMAP `BODY.PEEK[HEADER]` literal).
pub(crate) fn extract_unsubscribe_from_header_bytes(
    raw_header_bytes: &[u8],
) -> (Option<String>, bool) {
    let header_slice = raw_header_bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|p| &raw_header_bytes[..p + 4])
        .or_else(|| {
            raw_header_bytes
                .windows(2)
                .position(|w| w == b"\n\n")
                .map(|p| &raw_header_bytes[..p + 2])
        })
        .unwrap_or(raw_header_bytes);
    mail_parser::MessageParser::default()
        .parse_headers(header_slice)
        .map(|parsed| extract_unsubscribe_headers(&parsed))
        .unwrap_or((None, false))
}

/// Extracts and validates all `List-Unsubscribe` headers from a parsed message
/// into a bounded header string suitable for SQLite storage.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn extract_list_unsubscribe(message: &mail_parser::Message<'_>) -> Option<String> {
    extract_unsubscribe_headers(message).0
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

/// Parses `List-Unsubscribe` together with the persisted tri-state
/// `list_unsubscribe_post` flag. Sets `one_click = true` only when the flag is
/// `Some(true)` and the selected `web_url` is a valid default-port `https://` URL.
pub fn parse_list_unsubscribe_with_post(
    raw: &str,
    list_unsubscribe_post: Option<bool>,
) -> Option<EmailUnsubscribe> {
    let mut parsed = parse_list_unsubscribe(raw)?;
    parsed.one_click = list_unsubscribe_post == Some(true)
        && parsed
            .web_url
            .as_deref()
            .is_some_and(is_valid_one_click_https_url);
    Some(parsed)
}

/// Parses raw `List-Unsubscribe` and optional raw `List-Unsubscribe-Post`
/// header values into an [`EmailUnsubscribe`] DTO.
pub fn parse_list_unsubscribe_headers(
    raw_unsub: &str,
    raw_post: Option<&str>,
) -> Option<EmailUnsubscribe> {
    let has_post = raw_post.is_some_and(has_valid_list_unsubscribe_post);
    parse_list_unsubscribe_with_post(raw_unsub, Some(has_post))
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
        one_click: false,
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

/// Strips RFC 2822 parenthesized comments `(comment)` everywhere in `input`
/// (handling nested parentheses and backslash escapes).
fn strip_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut comment_depth: usize = 0;
    let mut escaped = false;

    for ch in input.chars() {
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
        if ch == '(' {
            comment_depth = 1;
        } else {
            out.push(ch);
        }
    }
    out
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
                one_click: false,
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
                one_click: false,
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
                one_click: false,
            })
        );
    }

    #[test]
    fn parses_rfc8058_list_unsubscribe_post_with_folding_case_and_comments() {
        for valid in [
            "List-Unsubscribe=One-Click",
            "list-unsubscribe=one-click",
            "List-Unsubscribe = \"One-Click\"",
            "List-Unsubscribe=\r\n\tOne-Click",
            "(RFC 8058 (one click)) List-Unsubscribe=One-Click (post)",
            "foo=bar; List-Unsubscribe=One-Click",
            "foo=bar, list-unsubscribe=ONE-CLICK",
        ] {
            assert!(
                has_valid_list_unsubscribe_post(valid),
                "expected valid: {valid}"
            );
        }

        for invalid in [
            "",
            "   ",
            "List-Unsubscribe=Two-Click",
            "Other=One-Click",
            "List-Unsubscribe",
            "(List-Unsubscribe=One-Click)",
            "List-Unsubscribe=One-Click\\extra",
        ] {
            assert!(
                !has_valid_list_unsubscribe_post(invalid),
                "expected invalid: {invalid}"
            );
        }

        let huge = format!(
            "{} List-Unsubscribe=One-Click",
            "x".repeat(MAX_SCAN_BYTES + 10)
        );
        assert!(!has_valid_list_unsubscribe_post(&huge));
    }

    #[test]
    fn gates_one_click_on_https_default_443_without_credentials() {
        assert_eq!(
            parse_list_unsubscribe_headers(
                "<https://news.example.com/unsub?t=1>",
                Some("List-Unsubscribe=One-Click"),
            ),
            Some(EmailUnsubscribe {
                web_url: Some("https://news.example.com/unsub?t=1".into()),
                mailto_url: None,
                one_click: true,
            })
        );
        // Explicit :443 normalizes to default port and is allowed.
        assert!(
            parse_list_unsubscribe_headers(
                "<https://news.example.com:443/unsub>",
                Some("List-Unsubscribe=One-Click"),
            )
            .unwrap()
            .one_click
        );
        // http:// downgrade and non-443 ports must disable one_click.
        for non_eligible in [
            "<http://news.example.com/unsub>",
            "<https://news.example.com:8443/unsub>",
            "<https://news.example.com:444/unsub>",
            "<mailto:leave@example.com>",
        ] {
            let parsed =
                parse_list_unsubscribe_headers(non_eligible, Some("List-Unsubscribe=One-Click"))
                    .unwrap();
            assert!(
                !parsed.one_click,
                "must reject one_click for {non_eligible}"
            );
        }

        // Dual header with http:// first and https:// second upgrades to https:// and enables one_click.
        let upgraded = parse_list_unsubscribe_headers(
            "<http://news.example.com/unsub>, <https://news.example.com/unsub>",
            Some("List-Unsubscribe=One-Click"),
        )
        .unwrap();
        assert_eq!(
            upgraded.web_url.as_deref(),
            Some("https://news.example.com/unsub")
        );
        assert!(upgraded.one_click);

        // Full MIME extraction with folded List-Unsubscribe-Post and multiple List-Unsubscribe headers.
        let raw = concat!(
            "From: Digest <digest@example.com>\r\n",
            "Subject: Weekly\r\n",
            "List-Unsubscribe: <mailto:leave@example.com>\r\n",
            "List-Unsubscribe: <https://example.com/unsub?id=7>\r\n",
            "List-Unsubscribe-Post: (comment) List-Unsubscribe=\r\n",
            "\tOne-Click\r\n",
            "\r\n",
            "Hello\r\n",
        );
        let (stored, one_click) = extract_unsubscribe_from_header_bytes(raw.as_bytes());
        assert!(one_click);
        assert!(
            parse_list_unsubscribe_with_post(&stored.unwrap(), Some(one_click))
                == Some(EmailUnsubscribe {
                    web_url: Some("https://example.com/unsub?id=7".into()),
                    mailto_url: Some("mailto:leave@example.com".into()),
                    one_click: true,
                })
        );
    }

    #[test]
    fn allows_intranet_web_urls_for_browser_only_while_blocking_one_click() {
        for intranet_or_private in [
            "<https://127.0.0.1/unsub>",
            "<http://127.0.0.1/unsub>",
            "<https://169.254.169.254/latest/meta-data/>",
            "<https://10.0.0.1/unsub>",
            "<https://192.168.1.1/unsub>",
            "<https://[::1]/unsub>",
            "<https://[fd00:ec2::254]/unsub>",
            "<https://localhost/unsub>",
            "<https://service.local/unsub>",
            "<https://lists.corp.internal/unsub>",
            "<https://intranet/unsub>",
            "<https://nas.home.arpa/unsub>",
        ] {
            let parsed = parse_list_unsubscribe_headers(
                intranet_or_private,
                Some("List-Unsubscribe=One-Click"),
            )
            .unwrap_or_else(|| panic!("expected browser fallback URL for {intranet_or_private}"));
            assert!(
                parsed.web_url.is_some(),
                "expected web_url preserved for manual browser opening: {intranet_or_private}"
            );
            assert!(
                !parsed.one_click,
                "must block one_click for {intranet_or_private}"
            );
            assert!(
                !is_valid_one_click_https_url(intranet_or_private.trim_matches(['<', '>'])),
                "must reject one_click {intranet_or_private}"
            );
        }
        assert!(is_valid_one_click_https_url("https://8.8.8.8/unsub"));
        assert!(is_valid_one_click_https_url(
            "https://news.example.com/unsub"
        ));
    }
}
