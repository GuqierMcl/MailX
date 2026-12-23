//! List previews built from the start of a message rather than a full download.
//!
//! The input is whatever a partial `UID FETCH` returned: the top-level header
//! block and a prefix of the body. The prefix may end inside a base64 group, a
//! quoted-printable escape, a nested multipart boundary or an HTML tag, so
//! extraction never fails for being truncated; it either finds text or reports
//! none.
use base64::Engine;
use mail_parser::{MessageParser, MimeHeaders, PartType};

use super::render;

/// Minimum number of Base64 data characters (18 decoded bytes) before
/// considering unlabeled Base64 recovery or stale-preview detection.
const MIN_BASE64_CHARS: usize = 24;

/// What a partial fetch yielded for one message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewText {
    /// Non-empty excerpt, already shortened for the list.
    Text(String),
    /// Parsed fine but nothing visible (style-only HTML, empty body, binary).
    Empty,
}

/// `headers` is the `HEADER` (or `HEADER.FIELDS`) literal (ends with a blank
/// line when the server follows RFC 3501) and `body` the `TEXT<0.n>` literal.
pub fn extract(headers: &[u8], body: &[u8]) -> PreviewText {
    let header_only = assemble_raw(headers, None, b"");
    if let Some(header_msg) = MessageParser::default().parse(&header_only) {
        if is_composite_content_type(&header_msg) {
            let trimmed_body = strip_trailing_partial_boundary(headers, body);
            let raw = assemble_raw(headers, None, trimmed_body);
            return preview_from_raw(&raw);
        }
        match header_msg.content_transfer_encoding() {
            Some(cte)
                if cte.eq_ignore_ascii_case("base64")
                    || cte.eq_ignore_ascii_case("quoted-printable") => {}
            Some(cte) => {
                if let Some(normalized) = normalize_nonstandard_cte(cte) {
                    let raw = assemble_raw(headers, Some(normalized), body);
                    return preview_from_raw(&raw);
                }
            }
            None if is_text_or_untyped(&header_msg) => {
                if let Some(recovered) = recover_unlabeled_base64(headers, body) {
                    return recovered;
                }
            }
            None => {}
        }
    }
    let raw = assemble_raw(headers, None, body);
    preview_from_raw(&raw)
}

/// Decodes a cached list preview that looks like an undecoded single-part
/// Base64 payload (left behind by an earlier preview fetch that lacked
/// `Content-Transfer-Encoding`). Returns `Some(cleaned_preview)` when the input
/// is confirmed to be raw Base64 of readable UTF-8 or GB18030 text/HTML
/// (`cleaned_preview` may be empty for style-only HTML), or `None` for normal
/// previews.
pub(crate) fn decode_undecoded_base64_preview(preview: &str) -> Option<String> {
    let decoded = decode_base64_preview_text(preview)?;
    if render::is_html_document(&decoded) || (decoded.contains('<') && decoded.contains('>')) {
        let raw = assemble_raw(
            b"Content-Type: text/html; charset=utf-8",
            None,
            decoded.as_bytes(),
        );
        let cleaned_text = render::partial_text(&raw).unwrap_or_default();
        return Some(render::preview(Some(&cleaned_text)));
    }
    Some(render::preview(Some(&decoded)))
}

/// Whether `preview` looks like a cached undecoded raw Base64 payload that
/// should be hidden and re-fetched when the message body is not yet cached.
pub(crate) fn looks_like_undecoded_base64_preview(preview: &str) -> bool {
    decode_base64_preview_text(preview).is_some()
}

fn decode_base64_preview_text(preview: &str) -> Option<String> {
    if preview.len() < MIN_BASE64_CHARS || !preview.is_ascii() {
        return None;
    }
    // Validate RFC 2045 line-wrap layout without allocating a Vec.
    let mut wrap_len: Option<usize> = None;
    let mut prev_len: Option<usize> = None;
    let mut segment_count = 0usize;
    for segment in preview.split(' ') {
        if segment.is_empty() {
            return None;
        }
        if let Some(prev) = prev_len {
            match wrap_len {
                None => {
                    if !(60..=80).contains(&prev) {
                        return None;
                    }
                    wrap_len = Some(prev);
                }
                Some(expected) if prev != expected => return None,
                Some(_) => {}
            }
        }
        prev_len = Some(segment.len());
        segment_count += 1;
    }
    if segment_count > 1
        && let (Some(expected), Some(last)) = (wrap_len, prev_len)
        && last > expected
    {
        return None;
    }
    let (cleaned, is_padded) = collect_strict_base64_segments(preview.split(' '))?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&cleaned)
        .ok()?;
    if decoded.is_empty() || has_binary_control_bytes(&decoded) {
        return None;
    }
    match std::str::from_utf8(&decoded) {
        Ok(valid) => valid_preview_candidate(valid).then(|| valid.to_owned()),
        Err(error) if !is_padded && error.error_len().is_none() => {
            let valid = std::str::from_utf8(&decoded[..error.valid_up_to()]).ok()?;
            valid_preview_candidate(valid).then(|| valid.to_owned())
        }
        Err(_) => decode_gb18030_base64_preview(&cleaned, is_padded),
    }
}

fn valid_preview_candidate(text: &str) -> bool {
    !text.trim().is_empty() && !has_disallowed_control_chars(text) && text_looks_readable(text)
}

fn decode_gb18030_base64_preview(cleaned_base64: &[u8], is_padded: bool) -> Option<String> {
    let raw = assemble_raw(
        b"Content-Type: text/plain; charset=gb18030",
        Some("base64"),
        cleaned_base64,
    );
    let parsed = MessageParser::default().parse(&raw)?;
    let part = parsed.parts.first()?;
    if part.is_encoding_problem {
        return None;
    }
    let raw_text = match &part.body {
        PartType::Text(value) | PartType::Html(value) => value.as_ref(),
        _ => return None,
    };
    let checked = if is_padded {
        raw_text
    } else {
        strip_up_to_two_trailing_replacements(raw_text)
    };
    if checked.trim().is_empty()
        || checked.contains('\u{FFFD}')
        || has_disallowed_control_chars(checked)
    {
        return None;
    }
    if (checked.contains('<') && checked.contains('>')) || looks_like_cjk_gb_text(checked) {
        Some(checked.to_owned())
    } else {
        None
    }
}

fn looks_like_cjk_gb_text(text: &str) -> bool {
    let mut cjk = 0usize;
    let mut non_ascii = 0usize;
    for ch in text.chars() {
        if !ch.is_ascii() {
            non_ascii += 1;
            if is_common_cjk_char(ch) {
                cjk += 1;
            }
        }
    }
    cjk >= 2 && cjk * 2 >= non_ascii
}

fn is_common_cjk_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{4E00}'..='\u{9FFF}' | '\u{3000}'..='\u{303F}' | '\u{FF00}'..='\u{FFEF}'
    )
}

fn preview_from_raw(raw: &[u8]) -> PreviewText {
    match render::partial_text(raw) {
        Ok(text) if !text.is_empty() => PreviewText::Text(render::preview(Some(&text))),
        _ => PreviewText::Empty,
    }
}

fn assemble_raw(headers: &[u8], extra_cte: Option<&str>, body: &[u8]) -> Vec<u8> {
    let trimmed_headers = strip_trailing_line_breaks(headers);
    let extra_len = extra_cte.map_or(0, |cte| 31 + cte.len());
    let mut raw = Vec::with_capacity(trimmed_headers.len() + extra_len + body.len() + 4);
    if let Some(cte) = extra_cte {
        write_headers_without_cte(&mut raw, trimmed_headers);
        if !raw.is_empty() {
            raw.extend_from_slice(b"\r\n");
        }
        raw.extend_from_slice(b"Content-Transfer-Encoding: ");
        raw.extend_from_slice(cte.as_bytes());
    } else {
        raw.extend_from_slice(trimmed_headers);
    }
    raw.extend_from_slice(b"\r\n\r\n");
    raw.extend_from_slice(body);
    raw
}

/// Copies `headers` into `out` while stripping any existing top-level
/// `Content-Transfer-Encoding` header field (including folded continuation
/// lines), so a synthesized canonical encoding never collides with a malformed
/// original header.
fn write_headers_without_cte(out: &mut Vec<u8>, headers: &[u8]) {
    let mut skipping_cte = false;
    for raw_line in headers.split(|&byte| byte == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line.is_empty() {
            // Stop at an embedded header/body separator so we never drop body lines.
            break;
        }
        if matches!(line.first(), Some(b' ' | b'\t')) {
            if skipping_cte {
                continue;
            }
        } else {
            skipping_cte = line.split(|&byte| byte == b':').next().is_some_and(|name| {
                name.trim_ascii()
                    .eq_ignore_ascii_case(b"Content-Transfer-Encoding")
            });
            if skipping_cte {
                continue;
            }
        }
        if !out.is_empty() {
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(line);
    }
}

fn strip_trailing_line_breaks(mut bytes: &[u8]) -> &[u8] {
    while let Some(&last) = bytes.last() {
        if matches!(last, b'\r' | b'\n') {
            bytes = &bytes[..bytes.len() - 1];
        } else {
            break;
        }
    }
    bytes
}

/// When a partial fetch of a `multipart/*` message cuts right inside a closing
/// or inter-part boundary delimiter line (for example `\r\n--out` at EOF of a
/// `base64` part), strip that incomplete trailing delimiter prefix so
/// `repair_unclosed_multipart` can append clean closing delimiters.
fn strip_trailing_partial_boundary<'a>(headers: &[u8], body: &'a [u8]) -> &'a [u8] {
    let line_start = body
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |pos| pos + 1);
    let last_line = &body[line_start..];
    let last_line = last_line.strip_suffix(b"\r").unwrap_or(last_line);
    let Some(candidate) = last_line.strip_prefix(b"--") else {
        return body;
    };
    if candidate.is_empty()
        || candidate
            .iter()
            .any(|&byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return body;
    }
    let matches_declared = has_boundary_prefix(headers, candidate)
        || has_boundary_prefix(&body[..line_start], candidate);
    if !matches_declared {
        return body;
    }
    let mut cut = line_start;
    if cut > 0 && body[cut - 1] == b'\n' {
        cut -= 1;
        if cut > 0 && body[cut - 1] == b'\r' {
            cut -= 1;
        }
    }
    &body[..cut]
}

fn has_boundary_prefix(bytes: &[u8], candidate: &[u8]) -> bool {
    let lower = bytes.to_ascii_lowercase();
    let mut offset = 0;
    while let Some(pos) = lower[offset..]
        .windows(9)
        .position(|window| window == b"boundary=")
    {
        let start = offset + pos + 9;
        let rest = &bytes[start..];
        let value: &[u8] = match rest.first() {
            Some(b'"') => {
                let end = rest[1..]
                    .iter()
                    .position(|&byte| byte == b'"')
                    .unwrap_or(rest.len().saturating_sub(1));
                &rest[1..1 + end]
            }
            Some(_) => {
                let end = rest
                    .iter()
                    .position(|&byte| matches!(byte, b';' | b' ' | b'\t' | b'\r' | b'\n'))
                    .unwrap_or(rest.len());
                &rest[..end]
            }
            None => b"",
        };
        if !value.is_empty() && candidate.len() < value.len() && value.starts_with(candidate) {
            return true;
        }
        offset = start;
    }
    false
}

fn is_composite_content_type(message: &mail_parser::Message<'_>) -> bool {
    message.content_type().is_some_and(|ct| {
        ct.ctype().eq_ignore_ascii_case("multipart") || ct.ctype().eq_ignore_ascii_case("message")
    })
}

fn is_text_or_untyped(message: &mail_parser::Message<'_>) -> bool {
    match message.content_type() {
        None => true,
        Some(ct) => {
            ct.ctype().eq_ignore_ascii_case("text")
                && ct.subtype().is_none_or(|sub| {
                    sub.eq_ignore_ascii_case("plain") || sub.eq_ignore_ascii_case("html")
                })
        }
    }
}

/// Normalizes non-standard single-part `Content-Transfer-Encoding` values such
/// as `"base64"`, `base64;`, or `base64 (RFC 2045)` that `mail-parser`'s exact
/// comparison does not recognize.
fn normalize_nonstandard_cte(raw: &str) -> Option<&'static str> {
    let head = raw
        .split([';', '('])
        .next()
        .unwrap_or_default()
        .trim()
        .trim_matches(|ch| ch == '"' || ch == '\'')
        .trim();
    if head.eq_ignore_ascii_case("base64") {
        Some("base64")
    } else if head.eq_ignore_ascii_case("quoted-printable") {
        Some("quoted-printable")
    } else {
        None
    }
}

fn recover_unlabeled_base64(headers: &[u8], body: &[u8]) -> Option<PreviewText> {
    let trimmed = trim_ascii_whitespace(body);
    if trimmed.len() < MIN_BASE64_CHARS || !trimmed.is_ascii() {
        return None;
    }
    let text = std::str::from_utf8(trimmed).ok()?;
    let (cleaned, is_padded) = collect_strict_base64_segments(
        text.split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line)),
    )?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&cleaned)
        .ok()?;
    if decoded.is_empty() || has_binary_control_bytes(&decoded) {
        return None;
    }
    let candidate = assemble_raw(headers, Some("base64"), &cleaned);
    let parsed = MessageParser::default().parse(&candidate)?;
    let part = parsed.parts.first()?;
    if part.is_encoding_problem {
        return None;
    }
    let raw_text = match &part.body {
        PartType::Text(value) | PartType::Html(value) => value.as_ref(),
        _ => return None,
    };
    // A partial fetch truncated mid-multi-byte character can leave up to two
    // trailing replacement characters at EOF; interior replacement characters
    // indicate binary data rather than encoded text.
    let checked = if is_padded {
        raw_text
    } else {
        strip_up_to_two_trailing_replacements(raw_text)
    };
    if checked.trim().is_empty()
        || checked.contains('\u{FFFD}')
        || has_disallowed_control_chars(checked)
        || !text_looks_readable(checked)
    {
        return None;
    }
    Some(match render::partial_text(&candidate) {
        Ok(text) => {
            let trimmed = if is_padded {
                text.as_str()
            } else {
                strip_up_to_two_trailing_replacements(&text).trim_end()
            };
            if trimmed.is_empty() {
                PreviewText::Empty
            } else {
                PreviewText::Text(render::preview(Some(trimmed)))
            }
        }
        Err(_) => PreviewText::Empty,
    })
}

fn strip_up_to_two_trailing_replacements(mut text: &str) -> &str {
    for _ in 0..2 {
        if let Some(stripped) = text.strip_suffix('\u{FFFD}') {
            text = stripped;
        } else {
            break;
        }
    }
    text
}

fn trim_ascii_whitespace(mut bytes: &[u8]) -> &[u8] {
    while let Some(&first) = bytes.first() {
        if matches!(first, b' ' | b'\t' | b'\r' | b'\n') {
            bytes = &bytes[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = bytes.last() {
        if matches!(last, b' ' | b'\t' | b'\r' | b'\n') {
            bytes = &bytes[..bytes.len() - 1];
        } else {
            break;
        }
    }
    bytes
}

fn collect_strict_base64_segments<'a>(
    segments: impl Iterator<Item = &'a str>,
) -> Option<(Vec<u8>, bool)> {
    let mut cleaned = Vec::new();
    let mut padding = 0usize;
    let mut data_chars = 0usize;
    for segment in segments {
        if segment.is_empty() {
            return None;
        }
        for &byte in segment.as_bytes() {
            if is_base64_data(byte) {
                if padding > 0 {
                    return None;
                }
                cleaned.push(byte);
                data_chars += 1;
            } else if byte == b'=' {
                padding += 1;
                if padding > 2 {
                    return None;
                }
                cleaned.push(byte);
            } else {
                return None;
            }
        }
    }
    if data_chars < MIN_BASE64_CHARS {
        return None;
    }
    if padding > 0 {
        if cleaned.len() % 4 != 0 {
            return None;
        }
        return Some((cleaned, true));
    }
    let aligned = cleaned.len() & !3;
    if aligned < MIN_BASE64_CHARS {
        return None;
    }
    cleaned.truncate(aligned);
    Some((cleaned, false))
}

fn is_base64_data(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/')
}

fn has_binary_control_bytes(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .any(|&byte| matches!(byte, 0x00..=0x08 | 0x0B | 0x0C | 0x0E..=0x1F | 0x7F))
}

fn has_disallowed_control_chars(text: &str) -> bool {
    text.chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\n' | '\r'))
}

fn text_looks_readable(text: &str) -> bool {
    !text.is_ascii()
        || (text.contains('<') && text.contains('>'))
        || text
            .bytes()
            .any(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &[u8] = b"Content-Type: text/plain; charset=utf-8\r\n\r\n";

    fn text(headers: &[u8], body: &[u8]) -> String {
        match extract(headers, body) {
            PreviewText::Text(text) => text,
            PreviewText::Empty => panic!("expected text"),
        }
    }

    #[test]
    fn truncated_alternative_prefers_the_plain_part() {
        let headers =
            b"MIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"b1\"\r\n\r\n";
        let body = b"--b1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHello   there,\r\nthis is the plain part.\r\n--b1\r\nContent-Type: text/html\r\n\r\n<p>Hello <b>ther";
        assert_eq!(text(headers, body), "Hello there, this is the plain part.");
    }

    #[test]
    fn html_only_goes_through_sanitizer_and_text_conversion() {
        let headers = b"Content-Type: text/html; charset=utf-8\r\n\r\n";
        let body = b"<html><head><style>p{color:red}</style></head><body><script>x()</script><p>Quarterly <b>report</b></p><p>attached</p>";
        assert_eq!(text(headers, body), "Quarterly report attached");
    }

    #[test]
    fn base64_cut_mid_group_keeps_the_complete_prefix() {
        let headers =
            b"Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n";
        // "Hello, base64 world" encoded, cut after 6 characters of a group.
        let body = b"SGVsbG8sIGJhc2U2NCB3b3JsZA==";
        let cut = &body[..10];
        let result = text(headers, cut);
        assert_eq!(result, "Hello,");
    }

    #[test]
    fn quoted_printable_cut_mid_escape_is_tolerated() {
        let headers = b"Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n";
        let result = text(headers, b"caf=C3=A9 au lait =C3");
        assert!(result.starts_with("café au lait"), "{result}");
        let result = text(headers, b"soft=\r\nbreak =");
        assert!(result.starts_with("softbreak"), "{result}");
    }

    #[test]
    fn gbk_charset_is_decoded() {
        let headers =
            b"Content-Type: text/plain; charset=gbk\r\nContent-Transfer-Encoding: 8bit\r\n\r\n";
        // "你好，世界" in GBK.
        let body = [0xC4, 0xE3, 0xBA, 0xC3, 0xA3, 0xAC, 0xCA, 0xC0, 0xBD, 0xE7];
        assert_eq!(text(headers, &body), "你好，世界");
    }

    #[test]
    fn empty_and_style_only_bodies_have_no_text() {
        assert_eq!(extract(PLAIN, b""), PreviewText::Empty);
        assert_eq!(extract(PLAIN, b" \r\n\r\n "), PreviewText::Empty);
        let html = b"Content-Type: text/html\r\n\r\n";
        let style = format!("<style>{}</style>", "p{margin:0}".repeat(1000));
        assert_eq!(extract(html, style.as_bytes()), PreviewText::Empty);
    }

    #[test]
    fn long_text_is_shortened_like_a_full_body_preview() {
        let body = "word ".repeat(200);
        let result = text(PLAIN, body.as_bytes());
        assert_eq!(result.chars().count(), 200);
    }

    #[test]
    fn missing_header_terminator_is_repaired() {
        assert_eq!(text(b"Content-Type: text/plain", b"body"), "body");
        assert_eq!(text(b"", b"bare body"), "bare body");
    }

    #[test]
    fn single_part_html_base64_decodes_with_or_without_transfer_encoding_header() {
        let b64 =
            base64::engine::general_purpose::STANDARD.encode("42284随机短信验证码，尊敬的用户您好");
        let with_cte = b"MIME-Version: 1.0\r\nContent-Type: text/html;charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n";
        assert_eq!(
            text(with_cte, b64.as_bytes()),
            "42284随机短信验证码，尊敬的用户您好"
        );

        // Simulates a server whose HEADER.FIELDS response omitted Content-Transfer-Encoding.
        let missing_cte = b"MIME-Version: 1.0\r\nContent-Type: text/html;charset=UTF-8\r\n\r\n";
        assert_eq!(
            text(missing_cte, b64.as_bytes()),
            "42284随机短信验证码，尊敬的用户您好"
        );

        // Truncated mid-Base64-quad and mid-UTF-8-char.
        let cut = &b64.as_bytes()[..43];
        assert_eq!(text(missing_cte, cut), "42284随机短信验证码，");
    }

    #[test]
    fn unlabeled_gbk_html_base64_is_decoded_and_sanitized() {
        // "<p>您好，您的账单已出</p>" encoded in GBK then Base64.
        let gbk_html: &[u8] = &[
            b'<', b'p', b'>', 0xC4, 0xFA, 0xBA, 0xC3, 0xA3, 0xAC, 0xC4, 0xFA, 0xB5, 0xC4, 0xD5,
            0xCB, 0xB5, 0xA5, 0xD2, 0xD1, 0xB3, 0xF6, b'<', b'/', b'p', b'>',
        ];
        let encoded = base64::engine::general_purpose::STANDARD.encode(gbk_html);
        let headers = b"MIME-Version: 1.0\r\nContent-Type: text/html; charset=gbk\r\n\r\n";
        assert_eq!(text(headers, encoded.as_bytes()), "您好，您的账单已出");
    }

    #[test]
    fn nonstandard_transfer_encoding_values_are_normalized() {
        let body = b"NDIyODTpmo/mnLrnn63kv6Hpqozor4HnoIHvvIw=";
        for header in [
            b"Content-Type: text/html; charset=UTF-8\r\nContent-Transfer-Encoding: \"base64\"\r\n\r\n".as_slice(),
            b"Content-Type: text/html; charset=UTF-8\r\nContent-Transfer-Encoding: base64; charset=utf-8\r\n\r\n".as_slice(),
            b"Content-Type: text/html; charset=UTF-8\r\nContent-Transfer-Encoding: BASE64 (RFC 2045)\r\n\r\n".as_slice(),
        ] {
            assert_eq!(text(header, body), "42284随机短信验证码，");
        }
        let qp_header = b"Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: \"quoted-printable\"\r\n\r\n";
        assert_eq!(text(qp_header, b"caf=C3=A9"), "café");
    }

    #[test]
    fn nested_truncated_multipart_base64_extracts_decoded_prefix() {
        let headers =
            b"MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n";
        let html = base64::engine::general_purpose::STANDARD
            .encode("<p>重要通知：您的验证码是 884587，请在 5 分钟内使用。</p>");
        let cut = &html[..html.len() - 5];
        let body = format!(
            "--outer\r\nContent-Type: multipart/alternative; boundary=\"inner\"\r\n\r\n\
             --inner\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{cut}"
        );
        let preview = text(headers, body.as_bytes());
        assert!(
            preview.starts_with("重要通知：您的验证码是 884587"),
            "unexpected nested multipart preview: {preview}"
        );
    }

    #[test]
    fn multipart_truncated_mid_boundary_or_in_trailing_nested_sibling_keeps_valid_text() {
        // Cut right inside the closing boundary delimiter of a Base64 child.
        let headers =
            b"MIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"outer_b\"\r\n\r\n";
        let encoded =
            base64::engine::general_purpose::STANDARD.encode("重要通知：会议改到下午三点。");
        let mid_boundary = format!(
            "--outer_b\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{encoded}\r\n--out"
        );
        assert_eq!(
            text(headers, mid_boundary.as_bytes()),
            "重要通知：会议改到下午三点。"
        );

        // Earlier valid text/plain sibling followed by a trailing nested multipart cut before its opening boundary.
        let mixed = b"MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"m1\"\r\n\r\n";
        let trailing_cut = b"--m1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nEarlier plain summary.\r\n\
            --m1\r\nContent-Type: multipart/related; boundary=\"rel\"\r\n\r\npreamble without inner boundary";
        assert_eq!(text(mixed, trailing_cut), "Earlier plain summary.");

        // Earlier valid text/plain sibling followed by a truncated message/rfc822 attachment.
        let rfc822_cut =
            b"--m1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nForwarded note.\r\n\
            --m1\r\nContent-Type: message/rfc822\r\n\r\nFrom: truncated@example.test";
        assert_eq!(text(mixed, rfc822_cut), "Forwarded note.");

        // Multipart truncated before its opening boundary must not leak the raw MIME preamble.
        let absent_boundary =
            b"MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"absent\"\r\n\r\n";
        assert_eq!(
            extract(
                absent_boundary,
                b"This is a multi-part message in MIME format."
            ),
            PreviewText::Empty
        );
    }

    #[test]
    fn unlabeled_base64_guard_preserves_plain_tokens_hashes_and_explicit_7bit() {
        let sha256 = b"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(text(PLAIN, sha256), std::str::from_utf8(sha256).unwrap());

        let url = b"https://example.com/verify/token/abcdef1234567890";
        assert_eq!(text(PLAIN, url), std::str::from_utf8(url).unwrap());

        let prose = b"Your verification code is 123456 and expires shortly.";
        assert_eq!(text(PLAIN, prose), std::str::from_utf8(prose).unwrap());

        // Explicit Content-Transfer-Encoding: 7bit is respected even if body text is Base64.
        let explicit_7bit =
            b"Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 7bit\r\n\r\n";
        let raw_b64 = b"NDIyODTpmo/mnLrnn63kv6Hpqozor4HnoIHvvIw=";
        assert_eq!(
            text(explicit_7bit, raw_b64),
            std::str::from_utf8(raw_b64).unwrap()
        );
    }

    #[test]
    fn stale_cached_base64_preview_detection_handles_utf8_gbk_and_76_char_wrapped() {
        let single_line =
            base64::engine::general_purpose::STANDARD.encode("42284随机短信验证码，尊敬的用户");
        assert!(looks_like_undecoded_base64_preview(&single_line));
        assert_eq!(
            decode_undecoded_base64_preview(&single_line).as_deref(),
            Some("42284随机短信验证码，尊敬的用户")
        );

        // Historical GBK Base64 preview cached without decoding.
        let gbk_bytes: &[u8] = &[
            0xC4, 0xFA, 0xBA, 0xC3, 0xA3, 0xAC, 0xC4, 0xFA, 0xB5, 0xC4, 0xD5, 0xCB, 0xB5, 0xA5,
            0xD2, 0xD1, 0xB3, 0xF6, 0xA3, 0xAC, 0xC7, 0xEB, 0xB2, 0xE9, 0xCA, 0xD5,
        ];
        let gbk_b64 = base64::engine::general_purpose::STANDARD.encode(gbk_bytes);
        assert!(looks_like_undecoded_base64_preview(&gbk_b64));
        assert_eq!(
            decode_undecoded_base64_preview(&gbk_b64).as_deref(),
            Some("您好，您的账单已出，请查收")
        );

        // RFC 2045 76-char line wrap collapsed to spaces by render::preview.
        let html = "<html><body><p>尊敬的账户名(v-duzf1)，您好！您的随机短信验证码是 42284，请在 5 分钟内完成验证。</p></body></html>";
        let full_b64 = base64::engine::general_purpose::STANDARD.encode(html.as_bytes());
        let wrapped: String = full_b64
            .as_bytes()
            .chunks(76)
            .map(|chunk| std::str::from_utf8(chunk).unwrap())
            .collect::<Vec<_>>()
            .join(" ");
        let collapsed_200: String = wrapped.chars().take(200).collect();
        assert!(looks_like_undecoded_base64_preview(&collapsed_200));
        let decoded = decode_undecoded_base64_preview(&collapsed_200).unwrap();
        assert!(
            decoded.starts_with("尊敬的账户名(v-duzf1)，您好！您的随机短信验证码是 42284"),
            "{decoded}"
        );

        // Normal previews and hex hashes must never trigger self-healing.
        assert!(!looks_like_undecoded_base64_preview(
            "42284随机短信验证码，请勿泄露"
        ));
        assert!(!looks_like_undecoded_base64_preview(
            "Hello team, please review the quarterly engineering report before Friday."
        ));
        assert!(!looks_like_undecoded_base64_preview(
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        ));
    }
}
