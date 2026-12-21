//! Pure-Rust vCard 2.1 / 3.0 / 4.0 parser and RFC 6350 vCard 4.0 exporter.
//!
//! Handles RFC line unfolding, UTF-8 Quoted-Printable decoding (commonly emitted
//! by Outlook, Foxmail, and QQ Mail), bounded input/card limits, and lossless
//! passthrough of unknown properties in `vcard_extra`.

use crate::{
    AppError,
    accounts::contacts::normalize_exact_sender_address,
    contacts::{
        Contact, ContactEmailInput, MAX_CONTACT_DISPLAY_NAME_CHARS, MAX_CONTACT_EMAIL_LABEL_CHARS,
        MAX_CONTACT_EMAILS, MAX_CONTACT_FIELD_CHARS, MAX_CONTACT_NOTES_CHARS,
        MAX_VCARD_EXTRA_BYTES, MAX_VCARD_IMPORT_BYTES, MAX_VCARD_IMPORT_CARDS,
    },
};

/// One parsed contact card ready for import into an address book.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedVcard {
    pub uid: Option<String>,
    pub display_name: String,
    pub emails: Vec<ContactEmailInput>,
    pub company: String,
    pub title: String,
    pub phone: String,
    pub notes: String,
    pub is_starred: bool,
    pub categories: Vec<String>,
    pub extra_lines: Vec<String>,
}

/// Output of parsing a `.vcf` payload: valid cards plus count of skipped cards
/// (e.g. cards with no valid email address).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedVcardBatch {
    pub cards: Vec<ParsedVcard>,
    pub skipped: u32,
}

/// Parse one or more vCards from UTF-8 text.
pub fn parse_vcards(input: &str) -> Result<ParsedVcardBatch, AppError> {
    if input.len() > MAX_VCARD_IMPORT_BYTES {
        return Err(AppError::validation("vcardText"));
    }
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let logical_lines = unfold_lines(input);

    let mut batch = ParsedVcardBatch::default();
    let mut current: Option<Vec<String>> = None;
    let mut total_cards: usize = 0;

    for line in logical_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("BEGIN:VCARD") {
            total_cards += 1;
            if total_cards > MAX_VCARD_IMPORT_CARDS {
                return Err(AppError::validation("vcardText"));
            }
            current = Some(Vec::new());
            continue;
        }
        if trimmed.eq_ignore_ascii_case("END:VCARD") {
            if let Some(lines) = current.take() {
                match parse_single_card(&lines) {
                    Some(card) => batch.cards.push(card),
                    None => batch.skipped = batch.skipped.saturating_add(1),
                }
            }
            continue;
        }
        if let Some(ref mut lines) = current {
            lines.push(line);
        }
    }

    Ok(batch)
}

/// Unfold RFC 2426 / 6350 continuation lines (CRLF/LF followed by space or tab)
/// as well as vCard 2.1 Quoted-Printable soft breaks (`=` at end of line).
fn unfold_lines(input: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut qp_continuing = false;

    for raw in input.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if qp_continuing {
            // A soft-broken QP line may also be RFC-folded (leading space/tab);
            // that fold whitespace is not part of the encoded bytes.
            let segment = line
                .strip_prefix(' ')
                .or_else(|| line.strip_prefix('\t'))
                .unwrap_or(line);
            if let Some(last) = out.last_mut() {
                if let Some(stripped) = segment.strip_suffix('=') {
                    last.push_str(stripped);
                    qp_continuing = true;
                } else {
                    last.push_str(segment);
                    qp_continuing = false;
                }
                continue;
            }
            qp_continuing = false;
        }
        if let Some(rest) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t'))
            && let Some(last) = out.last_mut()
        {
            last.push_str(rest);
            if is_quoted_printable_line(last) && last.ends_with('=') {
                last.pop();
                qp_continuing = true;
            }
            continue;
        }
        if is_quoted_printable_line(line)
            && let Some(stripped) = line.strip_suffix('=')
        {
            out.push(stripped.to_owned());
            qp_continuing = true;
        } else {
            out.push(line.to_owned());
        }
    }
    out
}

fn has_quoted_printable_param<'a>(params: impl IntoIterator<Item = &'a str>) -> bool {
    params.into_iter().any(|p| {
        let upper = p.trim().to_ascii_uppercase();
        let value = upper
            .strip_prefix("ENCODING=")
            .map_or(upper.as_str(), |v| v.trim().trim_matches('"'));
        value == "QUOTED-PRINTABLE" || value == "QP"
    })
}

fn is_quoted_printable_line(line: &str) -> bool {
    let Some((head, _)) = split_property_head(line) else {
        return false;
    };
    has_quoted_printable_param(split_params(head).into_iter().skip(1))
}

/// Split `NAME;PARAM="a:b":VALUE` at the first unquoted `:`.
fn split_property_head(line: &str) -> Option<(&str, &str)> {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => return Some((&line[..idx], &line[idx + 1..])),
            _ => {}
        }
    }
    None
}

/// Split parameters on `;` outside double quotes.
fn split_params(head: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut in_quotes = false;
    for (idx, ch) in head.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ';' if !in_quotes => {
                parts.push(&head[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&head[start..]);
    parts
}

fn parse_single_card(lines: &[String]) -> Option<ParsedVcard> {
    let mut uid: Option<String> = None;
    let mut fn_value: Option<String> = None;
    let mut n_value: Option<String> = None;
    let mut emails: Vec<ContactEmailInput> = Vec::new();
    let mut seen_emails = std::collections::HashSet::new();
    let mut company = String::new();
    let mut title = String::new();
    let mut phone = String::new();
    let mut phone_pref = false;
    let mut notes = String::new();
    let mut categories: Vec<String> = Vec::new();
    let mut extra_lines: Vec<String> = Vec::new();
    let mut extra_bytes: usize = 0;

    for raw_line in lines {
        let Some((head, raw_value)) = split_property_head(raw_line) else {
            continue;
        };
        let parts = split_params(head);
        let raw_name = parts.first().copied()?.trim();
        // Strip optional vCard group prefix like `item1.EMAIL` -> `EMAIL`.
        let prop_name = raw_name
            .rsplit_once('.')
            .map_or(raw_name, |(_, name)| name)
            .to_ascii_uppercase();
        let params = &parts[1..];
        let is_qp = has_quoted_printable_param(params.iter().copied());

        let decoded_value = if is_qp {
            decode_quoted_printable_utf8(raw_value)
        } else {
            raw_value.to_owned()
        };

        match prop_name.as_str() {
            "VERSION" | "PRODID" | "REV" => {
                // Regenerated on export.
            }
            "UID" => {
                let v = clean_single_line(&unescape_vcard_text(&decoded_value), 160);
                if !v.is_empty() {
                    uid = Some(v);
                }
            }
            "FN" => {
                let v = clean_single_line(
                    &unescape_vcard_text(&decoded_value),
                    MAX_CONTACT_DISPLAY_NAME_CHARS,
                );
                if !v.is_empty() && fn_value.is_none() {
                    fn_value = Some(v);
                }
            }
            "N" => {
                let formatted = format_structured_name(&decoded_value);
                if !formatted.is_empty() && n_value.is_none() {
                    n_value = Some(formatted);
                }
            }
            "EMAIL" => {
                if emails.len() >= MAX_CONTACT_EMAILS {
                    continue;
                }
                let raw_addr = unescape_vcard_text(&decoded_value);
                let addr_trimmed = raw_addr
                    .trim()
                    .strip_prefix("mailto:")
                    .or_else(|| raw_addr.trim().strip_prefix("MAILTO:"))
                    .unwrap_or(raw_addr.trim());
                let Ok(normalized) = normalize_exact_sender_address(addr_trimmed, "email") else {
                    continue;
                };
                if !seen_emails.insert(normalized.clone()) {
                    continue;
                }
                let (label, is_pref) = parse_email_params(params);
                emails.push(ContactEmailInput {
                    address: normalized,
                    label,
                    is_primary: is_pref,
                });
            }
            "TEL" => {
                let v = clean_single_line(
                    &unescape_vcard_text(&decoded_value),
                    MAX_CONTACT_FIELD_CHARS,
                );
                if v.is_empty() {
                    continue;
                }
                let is_pref = has_pref_param(params);
                if phone.is_empty() || (is_pref && !phone_pref) {
                    phone = v;
                    phone_pref = is_pref;
                }
            }
            "ORG" => {
                if company.is_empty() {
                    let org = decoded_value
                        .split(';')
                        .map(|seg| {
                            clean_single_line(&unescape_vcard_text(seg), MAX_CONTACT_FIELD_CHARS)
                        })
                        .filter(|seg| !seg.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ");
                    company = truncate_chars(&org, MAX_CONTACT_FIELD_CHARS);
                }
            }
            "TITLE" => {
                if title.is_empty() {
                    title = clean_single_line(
                        &unescape_vcard_text(&decoded_value),
                        MAX_CONTACT_FIELD_CHARS,
                    );
                }
            }
            "NOTE" => {
                let v = clean_multiline(
                    &unescape_vcard_text(&decoded_value),
                    MAX_CONTACT_NOTES_CHARS,
                );
                if !v.is_empty() {
                    if notes.is_empty() {
                        notes = v;
                    } else if notes.chars().count() + 1 + v.chars().count()
                        <= MAX_CONTACT_NOTES_CHARS
                    {
                        notes.push('\n');
                        notes.push_str(&v);
                    }
                }
            }
            "CATEGORIES" => {
                for raw_cat in split_unescaped_commas(&decoded_value) {
                    let cat = clean_single_line(&unescape_vcard_text(&raw_cat), 80);
                    if !cat.is_empty()
                        && !categories
                            .iter()
                            .any(|existing| existing.to_lowercase() == cat.to_lowercase())
                    {
                        categories.push(cat);
                    }
                }
            }
            "PHOTO" | "LOGO" | "SOUND" | "KEY" => {
                // Skip bulky binary/embedded media blobs so SQLite & E2EE sync stay compact.
            }
            _ => {
                // Preserve unknown vCard properties up to MAX_VCARD_EXTRA_BYTES.
                let line = raw_line.trim();
                if !line.is_empty()
                    && !line.chars().any(|c| c.is_control() && c != '\t')
                    && line.len() <= 2048
                    && extra_bytes + line.len() + 4 <= MAX_VCARD_EXTRA_BYTES
                {
                    extra_bytes += line.len() + 4;
                    extra_lines.push(line.to_owned());
                }
            }
        }
    }

    if emails.is_empty() {
        return None;
    }

    // Ensure exactly one primary email.
    if let Some(primary_idx) = emails.iter().position(|e| e.is_primary) {
        for (idx, email) in emails.iter_mut().enumerate() {
            email.is_primary = idx == primary_idx;
        }
    } else if let Some(first) = emails.first_mut() {
        first.is_primary = true;
    }

    let display_name = fn_value
        .or(n_value)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            let primary = &emails[0].address;
            let local = primary.split_once('@').map_or(primary.as_str(), |(l, _)| l);
            clean_single_line(local, MAX_CONTACT_DISPLAY_NAME_CHARS)
        });
    let display_name = if display_name.is_empty() {
        truncate_chars(&emails[0].address, MAX_CONTACT_DISPLAY_NAME_CHARS)
    } else {
        display_name
    };

    Some(ParsedVcard {
        uid,
        display_name,
        emails,
        company,
        title,
        phone,
        notes,
        is_starred: false,
        categories,
        extra_lines,
    })
}

/// Export contacts as RFC 6350 vCard 4.0 UTF-8 text.
pub fn export_vcards(
    contacts: &[Contact],
    group_names: &std::collections::HashMap<String, String>,
    extra_by_contact: &std::collections::HashMap<String, Vec<String>>,
) -> String {
    let mut out = String::new();
    for contact in contacts {
        push_folded(&mut out, "BEGIN:VCARD");
        push_folded(&mut out, "VERSION:4.0");
        push_folded(&mut out, &format!("UID:{}", escape_vcard_text(&contact.id)));
        push_folded(
            &mut out,
            &format!("FN:{}", escape_vcard_text(&contact.display_name)),
        );

        for email in &contact.emails {
            let mut params = Vec::new();
            if email.is_primary {
                params.push("PREF=1".to_owned());
            }
            let lbl = email.label.trim();
            if !lbl.is_empty() {
                let mapped = match lbl.to_ascii_lowercase().as_str() {
                    "work" => "work",
                    "personal" | "home" => "home",
                    _ => "other",
                };
                if mapped != "other" {
                    params.push(format!("TYPE={mapped}"));
                }
            }
            let head = if params.is_empty() {
                "EMAIL".to_owned()
            } else {
                format!("EMAIL;{}", params.join(";"))
            };
            push_folded(&mut out, &format!("{head}:{}", email.address));
        }

        if !contact.phone.trim().is_empty() {
            push_folded(
                &mut out,
                &format!("TEL:{}", escape_vcard_text(contact.phone.trim())),
            );
        }
        if !contact.company.trim().is_empty() {
            push_folded(
                &mut out,
                &format!("ORG:{}", escape_vcard_text(contact.company.trim())),
            );
        }
        if !contact.title.trim().is_empty() {
            push_folded(
                &mut out,
                &format!("TITLE:{}", escape_vcard_text(contact.title.trim())),
            );
        }
        if !contact.notes.trim().is_empty() {
            push_folded(
                &mut out,
                &format!("NOTE:{}", escape_vcard_text(contact.notes.trim())),
            );
        }
        let cats: Vec<String> = contact
            .group_ids
            .iter()
            .filter_map(|gid| group_names.get(gid))
            .map(|name| escape_vcard_text(name))
            .collect();
        if !cats.is_empty() {
            push_folded(&mut out, &format!("CATEGORIES:{}", cats.join(",")));
        }
        if let Some(extras) = extra_by_contact.get(&contact.id) {
            for line in extras {
                if !line.trim().is_empty() {
                    push_folded(&mut out, line);
                }
            }
        }
        push_folded(&mut out, "END:VCARD");
    }
    out
}

/// Fold a single logical vCard line at 75 UTF-8 octets without splitting codepoints.
fn push_folded(out: &mut String, line: &str) {
    const LIMIT: usize = 75;
    if line.len() <= LIMIT {
        out.push_str(line);
        out.push_str("\r\n");
        return;
    }
    let mut start = 0;
    let mut first = true;
    while start < line.len() {
        let budget = if first { LIMIT } else { LIMIT - 1 };
        let mut end = start;
        for (offset, ch) in line[start..].char_indices() {
            let next = start + offset + ch.len_utf8();
            if next - start > budget {
                break;
            }
            end = next;
        }
        if end == start {
            // Single character exceeds budget (impossible for UTF-8 <= 4 bytes, safety guard).
            let ch = line[start..].chars().next().unwrap();
            end = start + ch.len_utf8();
        }
        if !first {
            out.push(' ');
        }
        out.push_str(&line[start..end]);
        out.push_str("\r\n");
        start = end;
        first = false;
    }
}

fn parse_email_params(params: &[&str]) -> (String, bool) {
    let mut label = String::new();
    let mut is_pref = false;
    for param in params {
        let upper = param.trim().to_ascii_uppercase();
        if upper == "PREF" || upper.starts_with("PREF=") {
            is_pref = true;
            continue;
        }
        let values = if let Some((_, rhs)) = upper.split_once('=') {
            rhs.trim_matches('"')
        } else {
            upper.as_str()
        };
        for token in values.split(',') {
            match token.trim() {
                "PREF" => is_pref = true,
                "WORK" if label.is_empty() => label = "work".to_owned(),
                "HOME" | "PERSONAL" if label.is_empty() => label = "personal".to_owned(),
                _ => {}
            }
        }
    }
    (
        truncate_chars(&label, MAX_CONTACT_EMAIL_LABEL_CHARS),
        is_pref,
    )
}

fn has_pref_param(params: &[&str]) -> bool {
    params.iter().any(|p| {
        let u = p.trim().to_ascii_uppercase();
        u == "PREF" || u.starts_with("PREF=") || u.contains("PREF")
    })
}

fn format_structured_name(raw: &str) -> String {
    let parts: Vec<String> = raw
        .split(';')
        .map(|s| clean_single_line(&unescape_vcard_text(s), MAX_CONTACT_DISPLAY_NAME_CHARS))
        .collect();
    let family = parts.first().map(String::as_str).unwrap_or("");
    let given = parts.get(1).map(String::as_str).unwrap_or("");
    let combined = match (family.is_empty(), given.is_empty()) {
        (true, true) => String::new(),
        (false, true) => family.to_owned(),
        (true, false) => given.to_owned(),
        (false, false) => {
            if is_mostly_cjk(family) || is_mostly_cjk(given) {
                format!("{family}{given}")
            } else {
                format!("{given} {family}")
            }
        }
    };
    truncate_chars(&combined, MAX_CONTACT_DISPLAY_NAME_CHARS)
}

fn is_mostly_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0x3040..=0x30FF | 0xAC00..=0xD7AF)
    })
}

fn decode_quoted_printable_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'='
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

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn unescape_vcard_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(',') => out.push(','),
                Some(';') => out.push(';'),
                Some('\\') => out.push('\\'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn escape_vcard_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\r' => {}
            '\n' => out.push_str("\\n"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn split_unescaped_commas(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in input.chars() {
        if escaped {
            current.push('\\');
            current.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == ',' {
            out.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if escaped {
        current.push('\\');
    }
    out.push(current);
    out
}

fn clean_single_line(text: &str, max_chars: usize) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    truncate_chars(cleaned.trim(), max_chars)
}

fn clean_multiline(text: &str, max_chars: usize) -> String {
    let cleaned: String = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .collect();
    truncate_chars(cleaned.trim(), max_chars)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::contacts::{ContactEmail, ContactSource, LOCAL_DEFAULT_BOOK_ID};

    #[test]
    fn parses_vcard_3_and_4_including_qp_cjk_and_folding() {
        let vcf = "\u{feff}BEGIN:VCARD\r\n\
VERSION:3.0\r\n\
UID:uid-1\r\n\
FN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=E5=BC=A0=E4=B8=89\r\n\
EMAIL;TYPE=INTERNET,HOME:personal@example.test\r\n\
EMAIL;TYPE=INTERNET,WORK,PREF:work@example.test\r\n\
ORG:Acme\\, Inc.;Finance\r\n\
TITLE:VP\r\n\
TEL:+86 13800138000\r\n\
NOTE:Line one\\nLine\r\n  two\r\n\
CATEGORIES:VIP,Core Team\r\n\
URL:https://example.test\r\n\
END:VCARD\r\n\
BEGIN:VCARD\r\n\
VERSION:4.0\r\n\
FN:No Email Person\r\n\
END:VCARD\r\n";

        let batch = parse_vcards(vcf).unwrap();
        assert_eq!(batch.skipped, 1);
        assert_eq!(batch.cards.len(), 1);
        let c = &batch.cards[0];
        assert_eq!(c.display_name, "张三");
        assert_eq!(c.emails.len(), 2);
        assert_eq!(c.emails[0].address, "personal@example.test");
        assert!(!c.emails[0].is_primary);
        assert_eq!(c.emails[0].label, "personal");
        assert_eq!(c.emails[1].address, "work@example.test");
        assert!(c.emails[1].is_primary);
        assert_eq!(c.emails[1].label, "work");
        assert_eq!(c.company, "Acme, Inc. · Finance");
        assert_eq!(c.title, "VP");
        assert_eq!(c.phone, "+86 13800138000");
        assert_eq!(c.notes, "Line one\nLine two");
        assert_eq!(c.categories, vec!["VIP", "Core Team"]);
        assert_eq!(c.extra_lines, vec!["URL:https://example.test"]);
    }

    #[test]
    fn export_and_reimport_round_trip_preserves_utf8_and_extras() {
        let contact = Contact {
            id: "c-1".into(),
            book_id: LOCAL_DEFAULT_BOOK_ID.into(),
            display_name: "李四（华东区负责人）".into(),
            emails: vec![
                ContactEmail {
                    address: "lisi@example.test".into(),
                    label: "work".into(),
                    is_primary: true,
                },
                ContactEmail {
                    address: "lisi.home@example.test".into(),
                    label: "personal".into(),
                    is_primary: false,
                },
            ],
            company: "星海科技".into(),
            title: "总监".into(),
            phone: "13900001111".into(),
            notes: "偏好中文沟通\n这是一段超过七十五字节用于测试安全折行且不截断多字节字符的备注文本内容。".into(),
            is_starred: true,
            source: ContactSource::Manual,
            group_ids: vec!["g-1".into()],
            created_at: "2026-12-17T00:00:00.000Z".into(),
            updated_at: "2026-12-17T00:00:00.000Z".into(),
        };
        let mut groups = HashMap::new();
        groups.insert("g-1".into(), "核心客户".into());
        let mut extras = HashMap::new();
        extras.insert("c-1".into(), vec!["BDAY:19900101".into()]);

        let exported = export_vcards(&[contact], &groups, &extras);
        assert!(exported.contains("VERSION:4.0\r\n"));
        assert!(exported.contains("BDAY:19900101\r\n"));

        let parsed = parse_vcards(&exported).unwrap();
        assert_eq!(parsed.cards.len(), 1);
        let c = &parsed.cards[0];
        assert_eq!(c.display_name, "李四（华东区负责人）");
        assert_eq!(c.emails.len(), 2);
        assert_eq!(c.company, "星海科技");
        assert_eq!(c.categories, vec!["核心客户"]);
        assert_eq!(c.extra_lines, vec!["BDAY:19900101"]);
        assert!(c.notes.contains("不截断多字节字符"));
    }

    #[test]
    fn rejects_oversized_vcard_input() {
        let huge = "A".repeat(MAX_VCARD_IMPORT_BYTES + 1);
        assert!(parse_vcards(&huge).is_err());
    }

    #[test]
    fn qp_soft_break_followed_by_a_folded_line_drops_fold_whitespace() {
        let vcf = "BEGIN:VCARD\r\n\
VERSION:2.1\r\n\
FN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=E5=BC=A0=\r\n =E4=B8=89\r\n\
EMAIL:zhang@example.test\r\n\
END:VCARD\r\n";
        let batch = parse_vcards(vcf).unwrap();
        assert_eq!(batch.cards.len(), 1);
        assert_eq!(batch.cards[0].display_name, "张三");
    }

    #[test]
    fn qp_after_rfc_fold_and_abbreviated_encoding_qp_decode_cleanly() {
        let vcf = concat!(
            "BEGIN:VCARD\r\n",
            "VERSION:3.0\r\n",
            "FN;ENCODING=QP:=E6=9D=8E=E5=9B=9B\r\n",
            "EMAIL:li@example.test\r\n",
            "NOTE;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:Line=\r\n",
            "  folded\r\n",
            " =20=E4=B8=AD=\r\n",
            " =E6=96=87\r\n",
            "END:VCARD\r\n",
        );
        let batch = parse_vcards(vcf).unwrap();
        assert_eq!(batch.cards.len(), 1);
        assert_eq!(batch.cards[0].display_name, "李四");
        assert_eq!(batch.cards[0].notes, "Line folded 中文");
    }
}
