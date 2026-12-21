//! Offline heuristic signature extractor for contact profiles.
//!
//! Inspects the trailing non-quoted lines of a correspondent's cached inbound
//! plain-text email without making any network or AI calls, wrapped in
//! `diagnostics::addon` to strictly uphold Reading-First fault isolation.

use crate::contacts::{ExtractedContactProfile, MAX_CONTACT_FIELD_CHARS};

const MAX_TAIL_LINES: usize = 20;
const MAX_SIGNATURE_LINE_CHARS: usize = 160;

/// Extracts conservative phone, company, and title candidates from an inbound
/// email's plain-text body. Never panics.
pub fn extract_from_plain_text(
    plain_text: &str,
    source_email_id: Option<String>,
    source_received_at: Option<String>,
) -> ExtractedContactProfile {
    crate::diagnostics::addon(
        || extract_inner(plain_text, source_email_id, source_received_at),
        ExtractedContactProfile::default,
    )
}

/// Strips quoted reply chains and returns the trailing signature-focused slice
/// (capped to `max_chars` characters) suitable for both heuristic and manual AI extraction.
/// Wrapped in `diagnostics::addon` per Reading-First fault isolation.
pub fn signature_tail_text(plain_text: &str, max_chars: usize) -> String {
    crate::diagnostics::addon(
        || {
            let lines = strip_quoted_lines(plain_text);
            if lines.is_empty() {
                return String::new();
            }
            let start = lines.len().saturating_sub(MAX_TAIL_LINES);
            let tail = lines[start..].join("\n");
            if tail.chars().count() <= max_chars {
                tail
            } else {
                let skip = tail.chars().count() - max_chars;
                tail.chars().skip(skip).collect()
            }
        },
        String::new,
    )
}

fn extract_inner(
    plain_text: &str,
    source_email_id: Option<String>,
    source_received_at: Option<String>,
) -> ExtractedContactProfile {
    let lines = strip_quoted_lines(plain_text);
    if lines.is_empty() {
        return ExtractedContactProfile::default();
    }
    let start = lines.len().saturating_sub(MAX_TAIL_LINES);
    let tail = &lines[start..];

    // Prefer lines after a standard signature delimiter (`--` / sign-off) when present.
    let sig_start = find_signature_start(tail);
    let sig_lines = &tail[sig_start..];

    let mut phone: Option<String> = None;
    let mut company: Option<String> = None;
    let mut title: Option<String> = None;

    for raw_line in sig_lines {
        let line = raw_line.trim();
        if line.is_empty() || line.chars().count() > MAX_SIGNATURE_LINE_CHARS {
            continue;
        }
        if phone.is_none() {
            phone = extract_phone(line);
        }
        if title.is_none()
            && let Some(labeled) = extract_labeled(
                line,
                &["title", "job title", "position", "职位", "职务", "头衔"],
            )
        {
            title = Some(labeled);
            continue;
        }
        if company.is_none()
            && let Some(labeled) = extract_labeled(
                line,
                &["company", "organization", "org", "公司", "单位", "机构"],
            )
        {
            company = Some(labeled);
            continue;
        }

        // Handle combined `Title | Company` or `Title · Company` or `Title, Company` lines.
        if (title.is_none() || company.is_none())
            && let Some((left, right)) = split_role_org_pair(line)
        {
            if looks_like_title(left) && looks_like_company(right) {
                if title.is_none() {
                    title = Some(clean_candidate(left));
                }
                if company.is_none() {
                    company = Some(clean_candidate(right));
                }
                continue;
            }
            if looks_like_company(left) && looks_like_title(right) {
                if company.is_none() {
                    company = Some(clean_candidate(left));
                }
                if title.is_none() {
                    title = Some(clean_candidate(right));
                }
                continue;
            }
        }

        if company.is_none()
            && looks_like_company(line)
            && !line.contains('@')
            && !line.contains("://")
        {
            company = Some(clean_candidate(line));
            continue;
        }
        if title.is_none() && looks_like_title(line) && !line.contains('@') && !line.contains("://")
        {
            title = Some(clean_candidate(line));
        }
    }

    if phone.is_none() && company.is_none() && title.is_none() {
        return ExtractedContactProfile::default();
    }

    ExtractedContactProfile {
        display_name: None,
        company,
        title,
        phone,
        source_email_id,
        source_received_at,
    }
}

fn strip_quoted_lines(plain_text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for raw in plain_text.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with('>') {
            break;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("-----original message-----")
            || lower.starts_with("-------- forwarded message")
            || lower.starts_with("---------- forwarded message")
            || lower.starts_with("from: ")
            || trimmed.starts_with("发件人:")
            || trimmed.starts_with("发件人：")
            || (lower.starts_with("on ") && lower.ends_with(" wrote:"))
            || (trimmed.starts_with("在 ")
                && (trimmed.ends_with("写道：") || trimmed.ends_with("写道:")))
        {
            break;
        }
        if !trimmed.is_empty() {
            out.push(trimmed);
        }
    }
    out
}

fn find_signature_start(lines: &[&str]) -> usize {
    for (idx, line) in lines.iter().enumerate().rev() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed == "--"
            || trimmed == "—"
            || trimmed == "---"
            || lower.starts_with("best regards")
            || lower.starts_with("kind regards")
            || lower.starts_with("regards,")
            || lower == "regards"
            || lower.starts_with("thanks,")
            || lower.starts_with("sincerely")
            || trimmed.starts_with("此致")
            || trimmed.starts_with("祝好")
            || trimmed.starts_with("顺祝商祺")
            || trimmed.starts_with("谢谢")
        {
            return (idx + 1).min(lines.len());
        }
    }
    lines.len().saturating_sub(10)
}

fn extract_labeled(line: &str, labels: &[&str]) -> Option<String> {
    let (prefix, rest) = line.split_once('：').or_else(|| line.split_once(':'))?;
    let key = prefix.trim().to_ascii_lowercase();
    if labels.iter().any(|&l| key == l) {
        let val = clean_candidate(rest);
        if !val.is_empty() && !val.contains('@') && !val.contains("://") {
            return Some(val);
        }
    }
    None
}

fn extract_phone(line: &str) -> Option<String> {
    if let Some(labeled) = extract_labeled(
        line,
        &[
            "tel",
            "t",
            "phone",
            "p",
            "mobile",
            "m",
            "cell",
            "电话",
            "手机",
            "手机号",
            "联系电话",
            "座机",
        ],
    ) && let Some(phone) = clean_phone_candidate(&labeled)
    {
        return Some(phone);
    }

    // Look for explicit labeled segments separated by `|` or `/` (e.g. `M: +86 138-0013-8000 | E: a@b.com`).
    for seg in line.split(['|', '｜', '/']) {
        if let Some(labeled) = extract_labeled(
            seg.trim(),
            &[
                "tel",
                "t",
                "phone",
                "p",
                "mobile",
                "m",
                "cell",
                "电话",
                "手机",
                "联系电话",
            ],
        ) && let Some(phone) = clean_phone_candidate(&labeled)
        {
            return Some(phone);
        }
    }

    // Standalone unambiguous phone line (e.g. `+86 138 0013 8000` or `13800138000`).
    if line
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | ' ' | '(' | ')' | '.'))
    {
        return clean_phone_candidate(line);
    }
    None
}

pub(crate) fn clean_phone_candidate(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_end_matches(|c: char| !c.is_ascii_digit())
        .trim();
    if trimmed.len() < 7 || trimmed.len() > 28 {
        return None;
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | ' ' | '(' | ')' | '.'))
    {
        return None;
    }
    let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 7 || digits.len() > 15 {
        return None;
    }
    // Reject obvious ISO dates like 2026-12-21.
    if trimmed.len() == 10
        && trimmed.as_bytes().get(4) == Some(&b'-')
        && trimmed.as_bytes().get(7) == Some(&b'-')
    {
        return None;
    }
    Some(clean_candidate(trimmed))
}

fn split_role_org_pair(line: &str) -> Option<(&str, &str)> {
    for sep in [" | ", " ｜ ", " · ", " / ", " @ ", ", "] {
        if let Some((left, right)) = line.split_once(sep) {
            let left = left.trim();
            let right = right.trim();
            if !left.is_empty()
                && !right.is_empty()
                && left.chars().count() <= 60
                && right.chars().count() <= 80
            {
                return Some((left, right));
            }
        }
    }
    None
}

fn looks_like_company(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().count() < 2 || trimmed.chars().count() > 80 {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    const CN_SUFFIXES: &[&str] = &[
        "有限公司",
        "有限责任公司",
        "股份有限公司",
        "科技有限公司",
        "科技",
        "集团",
        "研究院",
        "工作室",
        "网络",
        "软件",
        "咨询",
    ];
    if CN_SUFFIXES.iter().any(|s| trimmed.ends_with(s)) {
        return true;
    }
    const EN_SUFFIXES: &[&str] = &[
        " inc.",
        " inc",
        " ltd.",
        " ltd",
        " llc",
        " corp.",
        " corp",
        " gmbh",
        " co., ltd.",
        " co., ltd",
        " technologies",
        " technology",
        " labs",
        " studio",
    ];
    EN_SUFFIXES.iter().any(|s| lower.ends_with(s))
}

fn looks_like_title(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().count() < 2 || trimmed.chars().count() > 60 {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    const CN_KEYWORDS: &[&str] = &[
        "总监",
        "经理",
        "工程师",
        "架构师",
        "设计师",
        "负责人",
        "主管",
        "创始人",
        "合伙人",
        "副总裁",
        "总裁",
        "顾问",
        "专家",
        "主任",
        "产品",
    ];
    if CN_KEYWORDS.iter().any(|kw| trimmed.contains(kw)) {
        return true;
    }
    const EN_KEYWORDS: &[&str] = &[
        "engineer",
        "developer",
        "manager",
        "director",
        "designer",
        "architect",
        "founder",
        "co-founder",
        "ceo",
        "cto",
        "cfo",
        "coo",
        "vp ",
        "vice president",
        "lead",
        "consultant",
        "analyst",
        "specialist",
        "head of",
    ];
    EN_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn clean_candidate(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_CONTACT_FIELD_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_chinese_signature_and_ignores_quoted_reply() {
        let body = "好的，方案已确认，下周三对齐。\n\n\
                    祝好，\n\
                    李明\n\
                    产品总监 | 星辰科技有限公司\n\
                    手机：+86 138-0013-8000\n\n\
                    > 在 2026-12-01，王五写道：\n\
                    > 电话：13999999999\n\
                    > 首席架构师 | 旧公司有限公司\n";
        let extracted = extract_from_plain_text(
            body,
            Some("email-1".into()),
            Some("2026-12-20T10:00:00.000Z".into()),
        );
        assert_eq!(extracted.title.as_deref(), Some("产品总监"));
        assert_eq!(extracted.company.as_deref(), Some("星辰科技有限公司"));
        assert_eq!(extracted.phone.as_deref(), Some("+86 138-0013-8000"));
        assert_eq!(extracted.source_email_id.as_deref(), Some("email-1"));
    }

    #[test]
    fn extracts_english_signature_without_false_date_phone() {
        let body = "Sounds good, let's ship on 2026-12-21.\n\n\
                    Best regards,\n\
                    Alice Chen\n\
                    Staff Engineer, Acme Technologies\n\
                    M: +1 (415) 555-0199 | E: alice@acme.io\n";
        let extracted = extract_from_plain_text(body, None, None);
        assert_eq!(extracted.title.as_deref(), Some("Staff Engineer"));
        assert_eq!(extracted.company.as_deref(), Some("Acme Technologies"));
        assert_eq!(extracted.phone.as_deref(), Some("+1 (415) 555-0199"));
    }

    #[test]
    fn returns_empty_for_plain_chatter() {
        let body = "Thanks, got it!\nSee you tomorrow at 2026-12-21.\n";
        let extracted = extract_from_plain_text(body, None, None);
        assert!(extracted.phone.is_none());
        assert!(extracted.company.is_none());
        assert!(extracted.title.is_none());
    }

    #[test]
    fn rejects_non_phone_prose_and_handles_emoji_safely() {
        let body = "🚀🔥\nPhone: Call me at 1234567\n-- \n😀".repeat(4);
        let extracted = extract_from_plain_text(&body, None, None);
        assert!(extracted.phone.is_none());
        let tail = signature_tail_text(&body, 32);
        assert!(tail.chars().count() <= 32);
    }
}
