//! Pure-Rust RFC 4180 CSV contact importer and exporter.
//!
//! Automatically maps standard English and Chinese column headers exported by
//! MailX, Google Contacts, Outlook, Apple Contacts, and Foxmail, and emits
//! UTF-8 with BOM on export so Excel opens CJK text cleanly.

use std::collections::{HashMap, HashSet};

use crate::{
    AppError,
    accounts::contacts::normalize_exact_sender_address,
    contacts::{
        Contact, ContactEmailInput, MAX_CONTACT_DISPLAY_NAME_CHARS, MAX_CONTACT_EMAIL_LABEL_CHARS,
        MAX_CONTACT_EMAILS, MAX_CONTACT_FIELD_CHARS, MAX_CONTACT_GROUP_NAME_CHARS,
        MAX_CONTACT_NOTES_CHARS, MAX_VCARD_IMPORT_BYTES, MAX_VCARD_IMPORT_CARDS,
        vcard::{ParsedVcard, ParsedVcardBatch},
    },
};

/// Parse contacts from RFC 4180 UTF-8 CSV text.
pub fn parse_csv_contacts(input: &str) -> Result<ParsedVcardBatch, AppError> {
    if input.len() > MAX_VCARD_IMPORT_BYTES {
        return Err(AppError::validation("csvText"));
    }
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let rows = parse_rfc4180_rows(input);
    let mut non_empty = rows
        .into_iter()
        .filter(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    let Some(header_row) = non_empty.next() else {
        return Ok(ParsedVcardBatch::default());
    };

    let map = HeaderMap::from_headers(&header_row);
    let mut batch = ParsedVcardBatch::default();
    let mut count = 0usize;

    for row in non_empty {
        count += 1;
        if count > MAX_VCARD_IMPORT_CARDS {
            return Err(AppError::validation("csvText"));
        }
        match map.parse_row(&row) {
            Some(card) => batch.cards.push(card),
            None => batch.skipped = batch.skipped.saturating_add(1),
        }
    }
    Ok(batch)
}

/// Export contacts as UTF-8 CSV with BOM for broad spreadsheet compatibility.
pub fn export_csv_contacts(contacts: &[Contact], group_names: &HashMap<String, String>) -> String {
    let mut out = String::from(
        "\u{feff}Name,Primary Email,Additional Emails,Company,Title,Phone,Groups,Starred,Notes\r\n",
    );
    for contact in contacts {
        let primary = contact
            .emails
            .iter()
            .find(|e| e.is_primary)
            .or_else(|| contact.emails.first());
        let primary_str = primary
            .map(|e| format_csv_email(&e.address, &e.label))
            .unwrap_or_default();
        let additional = contact
            .emails
            .iter()
            .filter(|e| Some(e.address.as_str()) != primary.map(|p| p.address.as_str()))
            .map(|e| format_csv_email(&e.address, &e.label))
            .collect::<Vec<_>>()
            .join("; ");
        let groups = contact
            .group_ids
            .iter()
            .filter_map(|gid| group_names.get(gid))
            .map(|name| name.replace([';', '；'], ","))
            .collect::<Vec<_>>()
            .join("; ");
        let starred = if contact.is_starred { "true" } else { "" };
        let fields = [
            contact.display_name.as_str(),
            primary_str.as_str(),
            additional.as_str(),
            contact.company.as_str(),
            contact.title.as_str(),
            contact.phone.as_str(),
            groups.as_str(),
            starred,
            contact.notes.as_str(),
        ];
        for (idx, field) in fields.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            write_csv_field(&mut out, field);
        }
        out.push_str("\r\n");
    }
    out
}

fn format_csv_email(address: &str, label: &str) -> String {
    let clean_label = label.trim().replace([';', '；', '(', ')'], " ");
    let clean_label = clean_label.trim();
    if clean_label.is_empty() {
        address.to_owned()
    } else {
        format!("{address} ({clean_label})")
    }
}

fn needs_formula_neutralization(value: &str) -> bool {
    let first = value.chars().next();
    if matches!(first, Some('=' | '+' | '-' | '@' | '\t' | '\r')) {
        return true;
    }
    matches!(
        value.trim_start().chars().next(),
        Some('=' | '+' | '-' | '@')
    )
}

fn write_csv_field(out: &mut String, value: &str) {
    let owned;
    let safe = if needs_formula_neutralization(value) {
        owned = format!("'{value}");
        owned.as_str()
    } else {
        value
    };
    let needs_quote = safe
        .bytes()
        .any(|b| matches!(b, b',' | b'"' | b'\r' | b'\n'))
        || safe.len() != value.len();
    if !needs_quote {
        out.push_str(safe);
        return;
    }
    out.push('"');
    for ch in safe.chars() {
        if ch == '"' {
            out.push_str("\"\"");
        } else {
            out.push(ch);
        }
    }
    out.push('"');
}

fn parse_rfc4180_rows(input: &str) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = input.chars().peekable();
    let mut in_quotes = false;
    let mut at_field_start = true;

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && at_field_start {
            in_quotes = true;
            at_field_start = false;
        } else if ch == ',' {
            row.push(std::mem::take(&mut field));
            at_field_start = true;
        } else if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
            at_field_start = true;
        } else if ch == '\n' {
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
            at_field_start = true;
        } else {
            field.push(ch);
            at_field_start = false;
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

#[derive(Default)]
struct HeaderMap {
    display_name: Vec<usize>,
    first_name: Option<usize>,
    last_name: Option<usize>,
    emails: Vec<(usize, Option<usize>)>,
    additional_emails: Vec<usize>,
    company: Vec<usize>,
    title: Vec<usize>,
    phone: Vec<usize>,
    notes: Vec<usize>,
    groups: Vec<usize>,
    starred: Option<usize>,
}

impl HeaderMap {
    fn from_headers(headers: &[String]) -> Self {
        let mut map = Self::default();
        let normalized: Vec<String> = headers
            .iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .collect();
        let mut type_cols: HashMap<String, usize> = HashMap::new();
        for (idx, h) in normalized.iter().enumerate() {
            if let Some(prefix) = h.strip_suffix(" - type") {
                type_cols.insert(prefix.to_owned(), idx);
            }
        }

        for (idx, h) in normalized.iter().enumerate() {
            match h.as_str() {
                "name" | "display name" | "full name" | "nickname" | "姓名" | "名称"
                | "显示名称" | "联系人" => map.display_name.push(idx),
                "first name" | "given name" | "名" => {
                    map.first_name.get_or_insert(idx);
                }
                "last name" | "family name" | "姓" => {
                    map.last_name.get_or_insert(idx);
                }
                "additional emails" | "other emails" | "备用邮箱" | "其他邮箱" => {
                    map.additional_emails.push(idx);
                }
                "email" | "e-mail" | "email address" | "e-mail address" | "primary email"
                | "e-mail 2 address" | "e-mail 3 address" | "email 1" | "email 2" | "email 3"
                | "邮箱" | "电子邮件" | "电子邮件地址" | "主邮箱" | "邮件地址" =>
                {
                    map.emails.push((idx, None));
                }
                _ if (h.starts_with("e-mail ") || h.starts_with("email "))
                    && h.ends_with(" - value") =>
                {
                    let prefix = h.trim_end_matches(" - value");
                    let label_col = type_cols.get(prefix).copied();
                    map.emails.push((idx, label_col));
                }
                "company"
                | "organization"
                | "organization name"
                | "organization 1 - name"
                | "org"
                | "公司"
                | "单位"
                | "机构" => map.company.push(idx),
                "title"
                | "job title"
                | "organization 1 - title"
                | "role"
                | "职位"
                | "职务"
                | "头衔" => map.title.push(idx),
                "phone" | "mobile" | "mobile phone" | "primary phone" | "business phone"
                | "home phone" | "phone 1 - value" | "phone 2 - value" | "telephone" | "电话"
                | "手机" | "手机号" | "联系电话" | "办公电话" => {
                    map.phone.push(idx);
                }
                "notes" | "note" | "comments" | "备注" | "说明" => map.notes.push(idx),
                "groups" | "group" | "group membership" | "categories" | "分组" | "群组" => {
                    map.groups.push(idx);
                }
                "starred" | "favorite" | "星标" => {
                    map.starred.get_or_insert(idx);
                }
                _ => {}
            }
        }
        map
    }

    fn first_non_empty(
        &self,
        row: &[String],
        cols: &[usize],
        max_chars: usize,
        multiline: bool,
    ) -> String {
        for &idx in cols {
            if let Some(raw) = row.get(idx) {
                let cleaned = clean_field(raw, max_chars, multiline);
                if !cleaned.is_empty() {
                    return cleaned;
                }
            }
        }
        String::new()
    }

    fn parse_row(&self, row: &[String]) -> Option<ParsedVcard> {
        let mut emails: Vec<ContactEmailInput> = Vec::new();
        let mut seen_emails: HashSet<String> = HashSet::new();

        for &(val_col, label_col) in &self.emails {
            let Some(raw) = row.get(val_col) else {
                continue;
            };
            let label = label_col
                .and_then(|c| row.get(c))
                .map(|s| clean_field(s, MAX_CONTACT_EMAIL_LABEL_CHARS, false))
                .unwrap_or_default();
            for token in split_email_tokens(raw) {
                let (addr_part, parsed_label) = split_address_and_paren_label(token);
                if let Ok(address) = normalize_exact_sender_address(addr_part, "email")
                    && seen_emails.insert(address.clone())
                    && emails.len() < MAX_CONTACT_EMAILS
                {
                    let final_label = if !label.is_empty() {
                        label.clone()
                    } else {
                        clean_field(parsed_label, MAX_CONTACT_EMAIL_LABEL_CHARS, false)
                    };
                    emails.push(ContactEmailInput {
                        address,
                        label: final_label,
                        is_primary: emails.is_empty(),
                    });
                }
            }
        }

        for &col in &self.additional_emails {
            let Some(raw) = row.get(col) else {
                continue;
            };
            for token in split_email_tokens(raw) {
                let (addr_part, parsed_label) = split_address_and_paren_label(token);
                if let Ok(address) = normalize_exact_sender_address(addr_part, "email")
                    && seen_emails.insert(address.clone())
                    && emails.len() < MAX_CONTACT_EMAILS
                {
                    emails.push(ContactEmailInput {
                        address,
                        label: clean_field(parsed_label, MAX_CONTACT_EMAIL_LABEL_CHARS, false),
                        is_primary: emails.is_empty(),
                    });
                }
            }
        }

        if emails.is_empty() {
            return None;
        }

        let mut display_name = self.first_non_empty(
            row,
            &self.display_name,
            MAX_CONTACT_DISPLAY_NAME_CHARS,
            false,
        );
        if display_name.is_empty() {
            let first = self
                .first_name
                .and_then(|i| row.get(i))
                .map(|s| clean_field(s, MAX_CONTACT_DISPLAY_NAME_CHARS, false))
                .unwrap_or_default();
            let last = self
                .last_name
                .and_then(|i| row.get(i))
                .map(|s| clean_field(s, MAX_CONTACT_DISPLAY_NAME_CHARS, false))
                .unwrap_or_default();
            display_name = combine_name(&first, &last);
        }
        if display_name.is_empty() {
            display_name = emails[0]
                .address
                .split_once('@')
                .map_or(emails[0].address.as_str(), |(local, _)| local)
                .chars()
                .take(MAX_CONTACT_DISPLAY_NAME_CHARS)
                .collect();
        }
        if display_name.is_empty() {
            display_name = emails[0].address.clone();
        }

        let company = self.first_non_empty(row, &self.company, MAX_CONTACT_FIELD_CHARS, false);
        let title = self.first_non_empty(row, &self.title, MAX_CONTACT_FIELD_CHARS, false);
        let raw_phone = self.first_non_empty(row, &self.phone, MAX_CONTACT_FIELD_CHARS, false);
        // Strip the formula-neutralization leading quote added to international phone numbers on export.
        let phone = match raw_phone.strip_prefix('\'') {
            Some(rest) if rest.starts_with('+') || rest.starts_with('-') => rest.to_owned(),
            _ => raw_phone,
        };
        let notes = self.first_non_empty(row, &self.notes, MAX_CONTACT_NOTES_CHARS, true);

        let mut categories: Vec<String> = Vec::new();
        let mut seen_groups: HashSet<String> = HashSet::new();
        for &col in &self.groups {
            let Some(raw) = row.get(col) else {
                continue;
            };
            for part in raw.split(":::").flat_map(|seg| seg.split([';', '；'])) {
                let name = clean_field(part, MAX_CONTACT_GROUP_NAME_CHARS, false);
                if name.is_empty() || name.starts_with("* ") {
                    continue;
                }
                if seen_groups.insert(name.to_lowercase()) {
                    categories.push(name);
                }
            }
        }

        let is_starred = self
            .starred
            .and_then(|i| row.get(i))
            .map(|s| {
                matches!(
                    s.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "y" | "是"
                )
            })
            .unwrap_or(false);

        Some(ParsedVcard {
            uid: None,
            display_name,
            emails,
            company,
            title,
            phone,
            notes,
            is_starred,
            categories,
            extra_lines: Vec::new(),
        })
    }
}

fn split_email_tokens(raw: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for seg in raw.split(":::") {
        let mut depth = 0usize;
        let mut start = 0usize;
        for (idx, ch) in seg.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                ';' | '；' | ',' if depth == 0 => {
                    let piece = seg[start..idx].trim();
                    if !piece.is_empty() {
                        out.push(piece);
                    }
                    start = idx + ch.len_utf8();
                }
                _ => {}
            }
        }
        let tail = seg[start..].trim();
        if !tail.is_empty() {
            out.push(tail);
        }
    }
    out
}

fn split_address_and_paren_label(token: &str) -> (&str, &str) {
    if let Some(open) = token.rfind('(')
        && token.ends_with(')')
    {
        let addr = token[..open].trim();
        let label = token[open + 1..token.len() - 1].trim();
        if addr.contains('@') {
            return (addr, label);
        }
    }
    (token, "")
}

fn combine_name(first: &str, last: &str) -> String {
    match (first.is_empty(), last.is_empty()) {
        (true, true) => String::new(),
        (false, true) => first.to_owned(),
        (true, false) => last.to_owned(),
        (false, false) => {
            let is_cjk = first
                .chars()
                .chain(last.chars())
                .all(|c| matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF));
            let combined = if is_cjk {
                format!("{last}{first}")
            } else {
                format!("{first} {last}")
            };
            combined
                .chars()
                .take(MAX_CONTACT_DISPLAY_NAME_CHARS)
                .collect()
        }
    }
}

fn clean_field(raw: &str, max_chars: usize, multiline: bool) -> String {
    let normalized = if multiline {
        raw.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        raw.replace(['\r', '\n', '\t'], " ")
    };
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let filtered: String = trimmed
        .chars()
        .filter(|&c| {
            if multiline {
                c == '\n' || c == '\t' || !c.is_control()
            } else {
                !c.is_control()
            }
        })
        .take(max_chars)
        .collect();
    filtered.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contacts::{ContactEmail, ContactSource};

    #[test]
    fn parses_google_outlook_and_chinese_csv_headers_with_bom() {
        let csv = "\u{feff}姓名,主邮箱,备用邮箱,公司,职位,电话,分组,星标,备注\r\n\
                   张三,zhang@acme.com,\"zhang.home@gmail.com (个人)\",星辰科技,产品总监,13800138000,\"核心客户; 产品组\",是,\"第一行\r\n第二行\"\r\n\
                   无邮箱行,,,某公司,,,,,\r\n";
        let batch = parse_csv_contacts(csv).expect("parse csv");
        assert_eq!(batch.skipped, 1);
        assert_eq!(batch.cards.len(), 1);
        let card = &batch.cards[0];
        assert_eq!(card.display_name, "张三");
        assert_eq!(card.emails.len(), 2);
        assert_eq!(card.emails[0].address, "zhang@acme.com");
        assert!(card.emails[0].is_primary);
        assert_eq!(card.emails[1].address, "zhang.home@gmail.com");
        assert_eq!(card.emails[1].label, "个人");
        assert_eq!(card.company, "星辰科技");
        assert_eq!(card.title, "产品总监");
        assert_eq!(card.phone, "13800138000");
        assert_eq!(card.categories, vec!["核心客户", "产品组"]);
        assert!(card.is_starred);
        assert_eq!(card.notes, "第一行\n第二行");
    }

    #[test]
    fn parses_google_contacts_first_last_and_typed_email() {
        let csv = "First Name,Last Name,E-mail 1 - Type,E-mail 1 - Value,Organization 1 - Name,Organization 1 - Title,Group Membership\n\
                   Alice,Chen,Work,alice@acme.io,Acme Inc.,Staff Engineer,* myContacts ::: Engineering\n";
        let batch = parse_csv_contacts(csv).expect("parse google csv");
        assert_eq!(batch.cards.len(), 1);
        let card = &batch.cards[0];
        assert_eq!(card.display_name, "Alice Chen");
        assert_eq!(card.emails[0].address, "alice@acme.io");
        assert_eq!(card.emails[0].label, "Work");
        assert_eq!(card.company, "Acme Inc.");
        assert_eq!(card.title, "Staff Engineer");
        assert_eq!(card.categories, vec!["Engineering"]);
    }

    #[test]
    fn export_and_reimport_roundtrip_preserves_fields() {
        let contacts = vec![Contact {
            id: "c1".into(),
            book_id: "local-default".into(),
            display_name: "Bob, Jr.".into(),
            emails: vec![
                ContactEmail {
                    address: "bob@acme.com".into(),
                    label: "Work".into(),
                    is_primary: true,
                },
                ContactEmail {
                    address: "bob@home.io".into(),
                    label: "Home".into(),
                    is_primary: false,
                },
            ],
            company: "Acme \"Labs\"".into(),
            title: "CTO".into(),
            phone: "+1-555-0100".into(),
            notes: "Line 1\nLine 2".into(),
            is_starred: true,
            source: ContactSource::Manual,
            group_ids: vec!["g1".into()],
            created_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
        }];
        let mut groups = HashMap::new();
        groups.insert("g1".into(), "VIP".into());

        let exported = export_csv_contacts(&contacts, &groups);
        assert!(exported.starts_with('\u{feff}'));
        // Leading '+' in phone is neutralized against spreadsheet formula evaluation on export.
        assert!(exported.contains("\"'+1-555-0100\""));
        let reparsed = parse_csv_contacts(&exported).expect("reparse");
        assert_eq!(reparsed.cards.len(), 1);
        let card = &reparsed.cards[0];
        assert_eq!(card.display_name, "Bob, Jr.");
        assert_eq!(card.company, "Acme \"Labs\"");
        assert_eq!(card.emails.len(), 2);
        assert_eq!(card.emails[0].label, "Work");
        assert_eq!(card.emails[1].label, "Home");
        assert_eq!(card.phone, "+1-555-0100");
        assert_eq!(card.categories, vec!["VIP"]);
        assert!(card.is_starred);
        assert_eq!(card.notes, "Line 1\nLine 2");
    }

    #[test]
    fn neutralizes_csv_formula_injection_and_preserves_comma_in_label() {
        let contacts = vec![Contact {
            id: "c2".into(),
            book_id: "local-default".into(),
            display_name: "=HYPERLINK(\"http://evil\",\"Click\")".into(),
            emails: vec![
                ContactEmail {
                    address: "a@acme.io".into(),
                    label: "Work, US".into(),
                    is_primary: true,
                },
                ContactEmail {
                    address: "b@acme.io".into(),
                    label: "Alt, EU".into(),
                    is_primary: false,
                },
            ],
            company: "@SUM(A1:A2)".into(),
            title: String::new(),
            phone: String::new(),
            notes: "-2+3".into(),
            is_starred: false,
            source: ContactSource::Manual,
            group_ids: vec![],
            created_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
        }];
        let exported = export_csv_contacts(&contacts, &HashMap::new());
        assert!(exported.contains("\"'=HYPERLINK"));
        assert!(exported.contains("\"'@SUM(A1:A2)\""));
        assert!(exported.contains("\"'-2+3\""));
        let reparsed = parse_csv_contacts(&exported).expect("reparse");
        assert_eq!(reparsed.cards[0].emails.len(), 2);
        assert_eq!(reparsed.cards[0].emails[0].label, "Work, US");
        assert_eq!(reparsed.cards[0].emails[1].label, "Alt, EU");
    }
}
