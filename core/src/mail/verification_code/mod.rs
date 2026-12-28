//! Experimental, local verification-code recognition. This module has no network,
//! storage, notification or clipboard side effects. A match is a text heuristic,
//! not evidence of sender authenticity, freshness or a pending login request.

use std::{fmt, ops::Range};

use serde::Serialize;

mod mime;
pub use mime::{MAX_EML_BYTES, MAX_HTML_BYTES, detect_eml};

pub const MAX_SUBJECT_BYTES: usize = 4096;
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
const MAX_CANDIDATES: usize = 16;
const CONTEXT_BYTES: usize = 192;
const DIRECT_BRIDGE_BYTES: usize = 48;
const COLON_BRIDGE_BYTES: usize = 96;
const MAX_PAREN_BYTES: usize = 48;
const MAX_INTRO_LINE_BYTES: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Subject,
    Body,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Rule {
    KeywordBeforeCode,
    CodeBeforeKeyword,
    SubjectWithStandaloneCode,
}

/// Controlled matching metadata; no surrounding email text is retained.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    pub source: Source,
    pub rule: Rule,
    pub keyword: &'static str,
}

/// Serialization intentionally exposes the code for an explicit caller (such
/// as the local probe). Debug formatting never includes its value.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Candidate {
    pub code: String,
    pub evidence: Vec<Evidence>,
}

impl fmt::Debug for Candidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Candidate")
            .field("code", &"[redacted]")
            .field("evidence", &self.evidence)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Detection {
    Found { candidate: Candidate },
    Ambiguous { candidates: Vec<Candidate> },
    NotFound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetectionError {
    InputTooLarge,
    InvalidMessage,
}

impl fmt::Display for DetectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InputTooLarge => "verification-code input exceeds the processing budget",
            Self::InvalidMessage => "verification-code input is not a supported message",
        })
    }
}

impl std::error::Error for DetectionError {}

const KEYWORDS: &[&str] = &[
    "verification code",
    "security code",
    "authentication code",
    "authorization code",
    "confirmation code",
    "login code",
    "log-in code",
    "log in code",
    "sign-in code",
    "sign in code",
    "access code",
    "temporary code",
    "single-use code",
    "single use code",
    "one-time password",
    "one time password",
    "one-time passcode",
    "one time passcode",
    "one-time code",
    "one time code",
    "passcode",
    "otp",
    "一次性验证码",
    "一次性驗證碼",
    "验证码",
    "驗證碼",
    "验证代码",
    "驗證代碼",
    "校验码",
    "校驗碼",
    "安全认证码",
    "安全認證碼",
    "安全代码",
    "安全代碼",
    "安全码",
    "安全碼",
    "确认代码",
    "確認代碼",
    "确认码",
    "確認碼",
    "认证代码",
    "認證代碼",
    "认证码",
    "認證碼",
    "登录代码",
    "登錄代碼",
    "登入代碼",
    "登录码",
    "登錄碼",
    "登入碼",
    "通行码",
    "通行碼",
    "访问代码",
    "訪問代碼",
    "访问码",
    "訪問碼",
    "一次性密码",
    "一次性密碼",
    "动态密码",
    "動態密碼",
    "动态码",
    "動態碼",
    "动态口令",
    "動態口令",
    "安全口令",
    "验证口令",
    "驗證口令",
];

const SUFFIXES: &[&str] = &[
    "to sign in",
    "to log in",
    "to verify your email",
    "to verify your account",
    "to verify your identity",
    "to confirm your email",
    "to complete your sign-in",
    "to complete your login",
];

const SUBJECT_AUTH_EN: &[&str] = &[
    "sign in",
    "sign-in",
    "signin",
    "log in",
    "log-in",
    "login",
    "verify",
    "verification",
    "authenticate",
    "authentication",
    "two-factor",
    "2fa",
    "mfa",
    "steam guard",
];

const SUBJECT_AUTH_ZH: &[&str] = &["验证", "驗證", "校验", "校驗", "登录", "登入", "登錄"];

const BODY_FALLBACK_CODE_KEYWORDS: &[&str] = &["code", "代码", "代碼"];

/// Stricter subject check matching explicit verification-code phrases only
/// (e.g. "verification code", "login code", "otp", "验证码"), excluding
/// replies/forwards and oversized subjects. Used by offline mail categorization
/// so ordinary human subjects mentioning bare "verify" or "login" stay Personal.
pub(crate) fn has_explicit_code_keyword(subject: &str) -> bool {
    if subject.len() > MAX_SUBJECT_BYTES || reply_subject(subject) {
        return false;
    }
    let lower = normalize(subject).to_ascii_lowercase();
    keyword_in(&lower).is_some()
}

/// Cheap admission filter for notification-only body reads. It intentionally
/// accepts common login/verification subjects without claiming a code exists.
/// Reply/forward subjects and oversized text never start background fetching.
pub fn is_candidate_subject(subject: &str) -> bool {
    if subject.len() > MAX_SUBJECT_BYTES || reply_subject(subject) {
        return false;
    }
    let lower = normalize(subject).to_ascii_lowercase();
    subject_auth_keyword(&lower).is_some()
        || ["confirm", "confirmation", "security alert", "code"]
            .iter()
            .any(|term| {
                lower
                    .match_indices(term)
                    .any(|(start, _)| keyword_boundary(&lower, start, term))
            })
        || [
            "确认",
            "確認",
            "口令",
            "安全码",
            "安全碼",
            "通行码",
            "通行碼",
            "动态密码",
            "動態密碼",
        ]
        .iter()
        .any(|term| lower.contains(term))
}

fn subject_auth_keyword(lower: &str) -> Option<&'static str> {
    if let Some(keyword) = keyword_in(lower) {
        return Some(keyword);
    }
    if let Some(&term) = SUBJECT_AUTH_EN.iter().find(|term| {
        lower
            .match_indices(**term)
            .any(|(start, _)| keyword_boundary(lower, start, term))
    }) {
        return Some(term);
    }
    SUBJECT_AUTH_ZH
        .iter()
        .copied()
        .find(|term| lower.contains(term))
}

/// Recognize a unique 4–8 character ASCII digit or mixed letter/digit code in
/// decoded subject and plain body text, including common formatted numeric
/// forms (`123 456`, `1234 5678`, `4 8 2 9 1 3`, `987-654`, `1234-5678`,
/// `G-123456`) normalized to pure digits. Case and leading zeroes are preserved.
/// Explicit nearby verification language is required. Conflicting candidates
/// are returned as ambiguous, never ranked into a winner.
///
/// Reply/forward subjects and common plain-text quotations are ignored. Pass
/// HTML through `detect_eml` instead of flattening it without quote boundaries.
/// Oversized inputs (or more than 16 distinct candidates) fail rather than
/// silently scanning a prefix that might hide a conflicting code.
pub fn detect(subject: &str, body: &str) -> Result<Detection, DetectionError> {
    if subject.len() > MAX_SUBJECT_BYTES || body.len() > MAX_TEXT_BYTES {
        return Err(DetectionError::InputTooLarge);
    }
    let subject = if reply_subject(subject) { "" } else { subject };
    let subject = normalize(subject);
    let subject_lower = subject.to_ascii_lowercase();
    let subject_keyword = keyword_in(&subject_lower);
    let subject_auth = subject_auth_keyword(&subject_lower);
    let body = unquoted(body);
    let mut candidates = Vec::new();
    scan(&subject, Source::Subject, None, None, &mut candidates)?;
    scan(
        &body,
        Source::Body,
        subject_keyword,
        subject_auth,
        &mut candidates,
    )?;
    Ok(match candidates.len() {
        0 => Detection::NotFound,
        1 => Detection::Found {
            candidate: candidates.remove(0),
        },
        _ => Detection::Ambiguous { candidates },
    })
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .map(|c| {
            if c.is_whitespace() && c != '\n' {
                ' '
            } else {
                c
            }
        })
        .collect()
}

fn reply_subject(subject: &str) -> bool {
    let subject = subject.trim_start().to_ascii_lowercase();
    [
        "re:",
        "fw:",
        "fwd:",
        "re：",
        "fw：",
        "fwd：",
        "回复:",
        "回复：",
        "回覆:",
        "回覆：",
        "转发:",
        "转发：",
        "轉寄:",
        "轉寄：",
    ]
    .iter()
    .any(|prefix| subject.starts_with(prefix))
}

fn is_quote_divider(trimmed: &str, lower: &str) -> bool {
    (lower.starts_with("on ") && lower.ends_with("wrote:"))
        || (trimmed.starts_with('在')
            && (trimmed.ends_with("写道：") || trimmed.ends_with("寫道：")))
        || lower.contains("-----original message-----")
        || lower.contains("-----forwarded message-----")
        || lower.contains("---------- forwarded message ---------")
        || trimmed.contains("-----原始邮件-----")
}

pub(super) fn has_reply_or_quote_markers(subject: &str, plain: &str) -> bool {
    if reply_subject(subject) {
        return true;
    }
    let normalized = normalize(plain);
    normalized.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with('>') || is_quote_divider(trimmed, &trimmed.to_ascii_lowercase())
    })
}

fn unquoted(body: &str) -> String {
    let body = normalize(body);
    let mut text = String::new();
    for line in body.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if is_quote_divider(trimmed, &lower) {
            break;
        }
        // A newline is retained even when the quoted line is skipped, so two
        // unrelated lines cannot become one token.
        if !trimmed.starts_with('>') {
            text.push_str(line);
        }
        text.push('\n');
    }
    text
}

struct ScannedToken {
    range: Range<usize>,
    code: String,
    is_pure_digits: bool,
}

fn scan_tokens(text: &str) -> Vec<ScannedToken> {
    let network = network_tokens(text);
    let mut runs = Vec::new();
    let mut start = None;
    for (i, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        if c.is_ascii_alphanumeric() {
            start.get_or_insert(i);
        } else if let Some(begin) = start.take() {
            runs.push(begin..i);
        }
    }

    let mut network_index = 0;
    let mut in_network = |range: &Range<usize>| {
        while network
            .get(network_index)
            .is_some_and(|token| token.end <= range.start)
        {
            network_index += 1;
        }
        network
            .get(network_index)
            .is_some_and(|token| token.start < range.end && token.end > range.start)
    };

    let mut tokens = Vec::new();
    let mut idx = 0;
    while idx < runs.len() {
        let r0 = &runs[idx];
        let s0 = &text[r0.clone()];

        // 1. Google `G-DDDDDD` (6 ASCII digits) normalized to pure digits.
        if (s0 == "G" || s0 == "g")
            && idx + 1 < runs.len()
            && &text[r0.end..runs[idx + 1].start] == "-"
            && runs[idx + 1].len() == 6
            && text[runs[idx + 1].clone()]
                .bytes()
                .all(|b| b.is_ascii_digit())
        {
            let outer = r0.start..runs[idx + 1].end;
            if !in_network(&outer) && whole_code(text, &outer) {
                tokens.push(ScannedToken {
                    range: outer,
                    code: text[runs[idx + 1].clone()].to_owned(),
                    is_pure_digits: true,
                });
            }
            idx += 2;
            continue;
        }

        // 2. Pure-digit hyphenated chain (`digits('-' digits)+`): accept only
        // symmetric `3-3` or `4-4` (excluding ascending year ranges like `2020-2026`).
        if s0.bytes().all(|b| b.is_ascii_digit())
            && idx + 1 < runs.len()
            && &text[r0.end..runs[idx + 1].start] == "-"
            && text[runs[idx + 1].clone()]
                .bytes()
                .all(|b| b.is_ascii_digit())
        {
            let mut end_idx = idx + 1;
            while end_idx + 1 < runs.len()
                && &text[runs[end_idx].end..runs[end_idx + 1].start] == "-"
                && text[runs[end_idx + 1].clone()]
                    .bytes()
                    .all(|b| b.is_ascii_digit())
            {
                end_idx += 1;
            }
            if end_idx == idx + 1 {
                let g1 = &text[runs[idx].clone()];
                let g2 = &text[runs[idx + 1].clone()];
                let valid = (g1.len() == 3 && g2.len() == 3)
                    || (g1.len() == 4 && g2.len() == 4 && !is_year_range(g1, g2));
                if valid {
                    let outer = runs[idx].start..runs[idx + 1].end;
                    if !in_network(&outer) && whole_code(text, &outer) {
                        tokens.push(ScannedToken {
                            range: outer,
                            code: format!("{g1}{g2}"),
                            is_pure_digits: true,
                        });
                    }
                }
            }
            idx = end_idx + 1;
            continue;
        }

        // 3. Pure-digit single-space chain on the same line: accept `3 3`,
        // `4 4`, or `4..=8` single-digit cells (`4 8 2 9 1 3` from HTML boxes).
        if s0.bytes().all(|b| b.is_ascii_digit())
            && idx + 1 < runs.len()
            && &text[r0.end..runs[idx + 1].start] == " "
            && text[runs[idx + 1].clone()]
                .bytes()
                .all(|b| b.is_ascii_digit())
        {
            let mut end_idx = idx + 1;
            while end_idx + 1 < runs.len()
                && &text[runs[end_idx].end..runs[end_idx + 1].start] == " "
                && text[runs[end_idx + 1].clone()]
                    .bytes()
                    .all(|b| b.is_ascii_digit())
            {
                end_idx += 1;
            }
            let count = end_idx - idx + 1;
            let valid_two = count == 2
                && ((runs[idx].len() == 3 && runs[idx + 1].len() == 3)
                    || (runs[idx].len() == 4 && runs[idx + 1].len() == 4));
            let valid_cells =
                (4..=8).contains(&count) && (idx..=end_idx).all(|j| runs[j].len() == 1);
            if valid_two || valid_cells {
                let outer = runs[idx].start..runs[end_idx].end;
                if !in_network(&outer) && whole_code(text, &outer) {
                    let mut digits = String::with_capacity(8);
                    for run in &runs[idx..=end_idx] {
                        digits.push_str(&text[run.clone()]);
                    }
                    tokens.push(ScannedToken {
                        range: outer,
                        code: digits,
                        is_pure_digits: true,
                    });
                }
            }
            idx = end_idx + 1;
            continue;
        }

        // 4. Standard contiguous 4..=8 ASCII alphanumeric code with >= 1 digit.
        if (4..=8).contains(&s0.len())
            && s0.bytes().any(|b| b.is_ascii_digit())
            && !in_network(r0)
            && whole_code(text, r0)
        {
            tokens.push(ScannedToken {
                range: r0.clone(),
                code: s0.to_owned(),
                is_pure_digits: s0.bytes().all(|b| b.is_ascii_digit()),
            });
        }
        idx += 1;
    }

    tokens
}

fn is_year_range(g1: &str, g2: &str) -> bool {
    let (Ok(y1), Ok(y2)) = (g1.parse::<u16>(), g2.parse::<u16>()) else {
        return false;
    };
    (1900..=2100).contains(&y1) && (1900..=2100).contains(&y2) && y1 <= y2
}

struct LineContext<'a> {
    non_empty_index: usize,
    prev_non_empty: Option<&'a str>,
    blank_lines_before: usize,
}

/// Linear-time line tracker for sorted tokens in `scan()`. Advances each line
/// at most once and caches its trimmed byte bounds so standalone checks are O(1)
/// even on adversarial 64 KiB single-line or 13,000-line inputs.
struct ForwardLineCursor<'a> {
    text: &'a str,
    line_start: usize,
    line_end: usize,
    trimmed_start: usize,
    trimmed_end: usize,
    non_empty_index: usize,
    prev_non_empty: Option<&'a str>,
    blank_lines_before: usize,
}

impl<'a> ForwardLineCursor<'a> {
    fn new(text: &'a str) -> Self {
        let line_end = text.find('\n').unwrap_or(text.len());
        let (trimmed_start, trimmed_end) = Self::trimmed_bounds(text, 0, line_end);
        Self {
            text,
            line_start: 0,
            line_end,
            trimmed_start,
            trimmed_end,
            non_empty_index: 0,
            prev_non_empty: None,
            blank_lines_before: 0,
        }
    }

    fn trimmed_bounds(text: &str, start: usize, end: usize) -> (usize, usize) {
        let line = &text[start..end];
        let trim_start = line.trim_start();
        let ts = start + (line.len() - trim_start.len());
        let trimmed = trim_start.trim_end();
        let te = ts + trimmed.len();
        (ts, te)
    }

    fn advance_to(&mut self, token_start: usize) {
        while token_start > self.line_end && self.line_end < self.text.len() {
            let finished = &self.text[self.trimmed_start..self.trimmed_end];
            if finished.is_empty() {
                if self.prev_non_empty.is_some() {
                    self.blank_lines_before += 1;
                }
            } else {
                self.non_empty_index += 1;
                self.prev_non_empty = Some(finished);
                self.blank_lines_before = 0;
            }
            self.line_start = self.line_end + 1;
            self.line_end = self.text[self.line_start..]
                .find('\n')
                .map_or(self.text.len(), |rel| self.line_start + rel);
            let (ts, te) = Self::trimmed_bounds(self.text, self.line_start, self.line_end);
            self.trimmed_start = ts;
            self.trimmed_end = te;
        }
    }

    fn standalone_context(&mut self, range: &Range<usize>) -> Option<LineContext<'a>> {
        self.advance_to(range.start);
        if range.start < self.trimmed_start || range.end > self.trimmed_end {
            return None;
        }
        // Quick byte-length bound before trimming inner wrapper spacing:
        // longest allowed wrapper is "**" / "【" (<= 3 bytes) + optional space.
        let left_raw = &self.text[self.trimmed_start..range.start];
        let right_raw = &self.text[range.end..self.trimmed_end];
        if left_raw.len() > 8 || right_raw.len() > 8 {
            return None;
        }
        let before_in_line = left_raw.trim();
        let after_in_line = right_raw.trim();
        let wrapped_ok = (before_in_line.is_empty() && after_in_line.is_empty())
            || matches!(
                (before_in_line, after_in_line),
                ("[", "]")
                    | ("【", "】")
                    | ("(", ")")
                    | ("（", "）")
                    | ("\"", "\"")
                    | ("'", "'")
                    | ("`", "`")
                    | ("*", "*")
                    | ("**", "**")
                    | ("「", "」")
                    | ("『", "』")
            );
        if !wrapped_ok {
            return None;
        }
        Some(LineContext {
            non_empty_index: self.non_empty_index,
            prev_non_empty: self.prev_non_empty,
            blank_lines_before: self.blank_lines_before,
        })
    }
}

fn push_candidate(
    candidates: &mut Vec<Candidate>,
    code: &str,
    evidence: Vec<Evidence>,
) -> Result<(), DetectionError> {
    if let Some(existing) = candidates
        .iter_mut()
        .find(|candidate| candidate.code == code)
    {
        for item in evidence {
            if !existing.evidence.contains(&item) {
                existing.evidence.push(item);
            }
        }
    } else {
        if candidates.len() == MAX_CANDIDATES {
            return Err(DetectionError::InputTooLarge);
        }
        candidates.push(Candidate {
            code: code.to_owned(),
            evidence,
        });
    }
    Ok(())
}

fn scan(
    text: &str,
    source: Source,
    subject_keyword: Option<&'static str>,
    subject_auth: Option<&'static str>,
    candidates: &mut Vec<Candidate>,
) -> Result<(), DetectionError> {
    let lower = text.to_ascii_lowercase();
    let tokens = scan_tokens(text);
    let mut line_cursor = (source == Source::Body).then(|| ForwardLineCursor::new(text));
    let mut previous: Option<(usize, Vec<Evidence>)> = None;
    let mut body_keyword_found = false;
    let mut delayed_subject_standalone: Vec<&ScannedToken> = Vec::new();

    for token in &tokens {
        let mut evidence = evidence(&lower, &token.range, source, subject_auth);
        if evidence.is_empty()
            && let Some((end, prior)) = &previous
            && list_separator(&lower[*end..token.range.start])
        {
            evidence.clone_from(prior);
        }
        let line_ctx = line_cursor
            .as_mut()
            .and_then(|cursor| cursor.standalone_context(&token.range));
        if evidence.is_empty()
            && let Some(ctx) = &line_ctx
            && ctx.blank_lines_before <= 2
            && let Some(prev_line) = ctx.prev_non_empty
        {
            evidence = preceding_intro_evidence(prev_line, source, subject_auth);
        }
        if !evidence.is_empty() {
            body_keyword_found = true;
        }
        if evidence.is_empty()
            && token.is_pure_digits
            && let Some(keyword) = subject_keyword
            && let Some(ctx) = &line_ctx
        {
            if ctx.non_empty_index == 0 {
                evidence.push(Evidence {
                    source,
                    rule: Rule::SubjectWithStandaloneCode,
                    keyword,
                });
            } else if (1..=3).contains(&ctx.non_empty_index)
                && ctx.blank_lines_before <= 2
                && ctx
                    .prev_non_empty
                    .is_some_and(allows_subject_standalone_after)
            {
                delayed_subject_standalone.push(token);
            }
        }
        if evidence.is_empty() {
            continue;
        }
        previous = Some((token.range.end, evidence.clone()));
        push_candidate(candidates, &token.code, evidence)?;
    }

    if source == Source::Body
        && !body_keyword_found
        && candidates.is_empty()
        && let Some(keyword) = subject_keyword
    {
        for token in delayed_subject_standalone {
            push_candidate(
                candidates,
                &token.code,
                vec![Evidence {
                    source,
                    rule: Rule::SubjectWithStandaloneCode,
                    keyword,
                }],
            )?;
        }
    }
    Ok(())
}

fn allows_subject_standalone_after(prev_line: &str) -> bool {
    let trimmed = prev_line.trim();
    let lower = trimmed.to_ascii_lowercase();
    if old_context(&lower) || has_bridge_disqualifier(&lower) {
        return false;
    }
    if trimmed.ends_with([':', '：']) {
        return is_greeting_line(&lower);
    }
    true
}

fn is_greeting_line(lower: &str) -> bool {
    ["您好", "你好", "尊敬的", "亲爱的", "親愛的"]
        .iter()
        .any(|term| lower.contains(term))
        || ["dear", "hi", "hello", "hey"].iter().any(|term| {
            lower
                .strip_prefix(term)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', ',', ':']))
        })
}

fn preceding_intro_evidence(
    prev_line: &str,
    source: Source,
    subject_auth: Option<&'static str>,
) -> Vec<Evidence> {
    if prev_line.len() > MAX_INTRO_LINE_BYTES || !scan_tokens(prev_line).is_empty() {
        return Vec::new();
    }
    let lower = prev_line.to_ascii_lowercase();
    if old_context(&lower) || has_intro_disclaimer(&lower) {
        return Vec::new();
    }
    let ends_with_colon = prev_line.trim_end().ends_with([':', '：']);
    let mut found = Vec::new();
    let fallback_keywords = if subject_auth.is_some() {
        BODY_FALLBACK_CODE_KEYWORDS
    } else {
        &[]
    };
    for keyword in KEYWORDS
        .iter()
        .copied()
        .chain(fallback_keywords.iter().copied())
    {
        let Some(i) = lower.rfind(keyword) else {
            continue;
        };
        if !keyword_boundary(&lower, i, keyword) || old_context(&lower[..i]) {
            continue;
        }
        if BODY_FALLBACK_CODE_KEYWORDS.contains(&keyword) && non_auth_code_modifier(&lower[..i]) {
            continue;
        }
        let tail = lower[i + keyword.len()..].trim_end_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '。' | '!' | '！' | ':' | '：')
        });
        let Some(cleaned_tail) = strip_validity_parens(tail) else {
            continue;
        };
        if has_bridge_disqualifier(&cleaned_tail) || contains_code_sized_number(&cleaned_tail) {
            continue;
        }
        if !ends_with_colon && !has_intro_cue(&lower[..i], &cleaned_tail) {
            continue;
        }
        found.push(Evidence {
            source,
            rule: Rule::KeywordBeforeCode,
            keyword,
        });
    }
    found
}

fn has_intro_disclaimer(lower: &str) -> bool {
    const DISCLAIMERS: &[&str] = &[
        "never share",
        "do not share",
        "don't share",
        "do not forward",
        "don't forward",
        "do not disclose",
        "if you did not",
        "if you didn't",
        "ignore this",
        "automatically generated",
        "auto-generated",
        "was sent",
        "has been sent",
        "sent to",
        "请勿",
        "請勿",
        "切勿",
        "不要向",
        "不要告诉",
        "不要告訴",
        "不要泄露",
        "不要洩露",
        "勿向",
        "勿泄露",
        "勿洩露",
        "如非本人",
        "若非本人",
        "如果不是您",
        "忽略此",
        "自动生成",
        "自動生成",
        "已发送",
        "已發送",
        "发送至",
        "發送至",
        "发送到",
        "發送到",
    ];
    DISCLAIMERS.iter().any(|term| lower.contains(term))
}

fn has_intro_cue(before_kw: &str, after_kw: &str) -> bool {
    const CUES_EN: &[&str] = &[
        "is",
        "are",
        "below",
        "following",
        "here",
        "enter",
        "input",
        "use",
        "using",
        "type",
    ];
    const CUES_ZH: &[&str] = &[
        "是",
        "为",
        "為",
        "如下",
        "以下",
        "下方",
        "下面",
        "请输入",
        "請輸入",
        "请使用",
        "請使用",
        "请填写",
        "請填寫",
        "输入此",
        "輸入此",
        "输入以下",
        "輸入以下",
        "使用此",
        "使用以下",
    ];
    let has_en = |s: &str| {
        s.split(|c: char| !c.is_ascii_alphabetic())
            .any(|word| CUES_EN.contains(&word))
    };
    let has_zh = |s: &str| CUES_ZH.iter().any(|term| s.contains(term));
    has_en(before_kw) || has_en(after_kw) || has_zh(before_kw) || has_zh(after_kw)
}

fn contains_code_sized_number(text: &str) -> bool {
    let mut digits = 0usize;
    for b in text.bytes() {
        if b.is_ascii_digit() {
            digits += 1;
            if digits >= 4 {
                return true;
            }
        } else {
            digits = 0;
        }
    }
    false
}

fn evidence(
    lower: &str,
    range: &Range<usize>,
    source: Source,
    subject_auth: Option<&'static str>,
) -> Vec<Evidence> {
    let before_start = lower.ceil_char_boundary(range.start.saturating_sub(CONTEXT_BYTES));
    let after_end = lower.floor_char_boundary((range.end + CONTEXT_BYTES).min(lower.len()));
    let before = &lower[before_start..range.start];
    let after = &lower[range.end..after_end];
    let mut evidence = Vec::new();
    let fallback_keywords = if subject_auth.is_some() {
        BODY_FALLBACK_CODE_KEYWORDS
    } else {
        &[]
    };
    for keyword in KEYWORDS
        .iter()
        .copied()
        .chain(fallback_keywords.iter().copied())
    {
        let is_fallback = BODY_FALLBACK_CODE_KEYWORDS.contains(&keyword);
        if let Some(i) = before.rfind(keyword)
            && keyword_boundary(before, i, keyword)
            && !old_context(&before[..i])
            && (!is_fallback || !non_auth_code_modifier(&before[..i]))
            && bridge_before(&before[i + keyword.len()..])
        {
            evidence.push(Evidence {
                source,
                rule: Rule::KeywordBeforeCode,
                keyword,
            });
        }
        if let Some(i) = after.find(keyword)
            && keyword_boundary(after, i, keyword)
            && (!is_fallback || !non_auth_code_modifier(&after[..i]))
            && !old_context(&after[..i])
            && bridge_after(&after[..i])
            && !old_context(before)
        {
            evidence.push(Evidence {
                source,
                rule: Rule::CodeBeforeKeyword,
                keyword,
            });
        }
    }
    for &keyword in SUFFIXES {
        if let Some(i) = after.find(keyword)
            && keyword_boundary(after, i, keyword)
            && !old_context(&after[..i])
            && bridge_after(&after[..i])
            && !old_context(before)
        {
            evidence.push(Evidence {
                source,
                rule: Rule::CodeBeforeKeyword,
                keyword,
            });
        }
    }
    evidence
}

fn non_auth_code_modifier(prefix: &str) -> bool {
    let trimmed = prefix.trim_end_matches(|c: char| c.is_whitespace() || c == '-');
    let last_en = trimmed
        .rsplit(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or_default();
    if [
        "promo",
        "promotional",
        "discount",
        "coupon",
        "zip",
        "postal",
        "area",
        "country",
        "error",
        "status",
        "referral",
        "invite",
        "invitation",
        "source",
        "qr",
        "bar",
        "color",
        "colour",
        "product",
        "item",
        "order",
        "tracking",
        "gift",
        "voucher",
    ]
    .contains(&last_en)
    {
        return true;
    }
    [
        "优惠", "優惠", "折扣", "邮编", "郵編", "邮政", "郵政", "错误", "錯誤", "状态", "狀態",
        "邀请", "邀請", "二维", "二維", "条形", "條形", "源码", "源碼", "源", "商品", "产品",
        "產品", "礼品", "禮品", "兑换", "兌換", "推荐", "推薦",
    ]
    .iter()
    .any(|term| trimmed.ends_with(term))
}

fn strip_validity_parens(gap: &str) -> Option<String> {
    let mut out = String::with_capacity(gap.len());
    let mut rest = gap;
    while let Some(open_idx) = rest.find(['(', '（']) {
        out.push_str(&rest[..open_idx]);
        let open_char = rest[open_idx..].chars().next()?;
        let close_char = if open_char == '(' { ')' } else { '）' };
        let after_open = &rest[open_idx + open_char.len_utf8()..];
        let Some(close_rel) = after_open.find(close_char) else {
            // Allow a trailing opening paren immediately wrapping the code token
            // itself (e.g. "Verification code is (482913)", "验证码：（482913）").
            if after_open.chars().all(char::is_whitespace) {
                out.push(' ');
                return Some(out);
            }
            return None;
        };
        let inside = &after_open[..close_rel];
        if inside.len() > MAX_PAREN_BYTES || inside.contains('\n') || has_paren_disqualifier(inside)
        {
            return None;
        }
        out.push(' ');
        rest = &after_open[close_rel + close_char.len_utf8()..];
    }
    out.push_str(rest);
    Some(out)
}

fn has_paren_disqualifier(inside: &str) -> bool {
    const PAREN_NOUNS_EN: &[&str] = &[
        "order",
        "ticket",
        "invoice",
        "card",
        "phone",
        "tel",
        "ip",
        "amount",
        "price",
        "copyright",
    ];
    const PAREN_NOUNS_ZH: &[&str] = &[
        "订单", "工单", "发票", "卡号", "尾号", "手机", "电话", "金额", "客服",
    ];
    inside
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|w| PAREN_NOUNS_EN.contains(&w))
        || PAREN_NOUNS_ZH.iter().any(|t| inside.contains(t))
}

fn has_bridge_disqualifier(gap: &str) -> bool {
    if gap.contains(['.', '?', '!', ';', '。', '？', '！', '；', '©']) {
        return true;
    }
    const DISQUALIFIERS_EN: &[&str] = &[
        "order",
        "orders",
        "ticket",
        "invoice",
        "receipt",
        "reference",
        "ref",
        "case",
        "card",
        "ending",
        "tail",
        "phone",
        "tel",
        "mobile",
        "ext",
        "ip",
        "port",
        "amount",
        "price",
        "total",
        "balance",
        "date",
        "time",
        "year",
        "expires",
        "expire",
        "expired",
        "expiration",
        "copyright",
        "version",
        "error",
        "status",
        "zip",
        "postal",
        "support",
        "id",
        "uid",
        "userid",
        "username",
        "number",
        "no",
        "num",
        "request",
        "session",
        "transaction",
        "txn",
        "serial",
        "customer",
        "member",
    ];
    if gap
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|word| DISQUALIFIERS_EN.contains(&word))
    {
        return true;
    }
    const DISQUALIFIERS_SUBSTR: &[&str] = &[
        "valid until",
        "sent to",
        "was sent",
        "has been sent",
        "订单",
        "工单",
        "账单",
        "发票",
        "编号",
        "单号",
        "卡号",
        "尾号",
        "末四位",
        "后四位",
        "手机",
        "电话",
        "金额",
        "余额",
        "日期",
        "时间",
        "有效期至",
        "过期",
        "過期",
        "失效",
        "自动生成",
        "自動生成",
        "已发送",
        "已發送",
        "发送至",
        "發送至",
        "发往",
        "發往",
        "发送到",
        "發送到",
        "用户id",
        "请求id",
        "会话",
        "會話",
        "流水号",
        "流水號",
        "交易号",
        "交易號",
        "序列号",
        "序列號",
        "地址",
        "端口",
        "版本",
        "错误",
        "錯誤",
        "邮编",
        "郵編",
        "客服",
    ];
    DISQUALIFIERS_SUBSTR.iter().any(|term| gap.contains(term))
}

// The gap is a small grammar, not merely a distance: "expires in 2026" and
// "order number 123456" must not become codes next to verification language.
fn bridge_before(gap: &str) -> bool {
    if gap.matches('\n').count() > 2 {
        return false;
    }
    let Some(cleaned) = strip_validity_parens(gap) else {
        return false;
    };
    if has_bridge_disqualifier(&cleaned) {
        return false;
    }
    // Path A: short direct connector phrase (e.g. " is ", "为：", "如下\n").
    if cleaned.len() <= DIRECT_BRIDGE_BYTES {
        let words = cleaned.split(|c: char| {
            c.is_whitespace() || ":：=,，-–—()（）[]【】\"'`*「」『』".contains(c)
        });
        if words.filter(|word| !word.is_empty()).all(|word| {
            [
                "is",
                "are",
                "as",
                "for",
                "to",
                "in",
                "your",
                "the",
                "this",
                "that",
                "use",
                "using",
                "enter",
                "input",
                "below",
                "following",
                "为",
                "為",
                "是",
                "如下",
                "以下",
                "请使用",
                "請使用",
                "请输入",
                "請輸入",
                "请填写",
                "請填寫",
            ]
            .contains(&word)
        }) {
            return true;
        }
    }
    // Path B: same-clause colon-introduced prompt (e.g. "以继续：\n\n",
    // " to sign in to your Google Account:\n").
    if cleaned.len() > COLON_BRIDGE_BYTES {
        return false;
    }
    let Some(colon_idx) = cleaned.rfind([':', '：']) else {
        return false;
    };
    let colon_char = cleaned[colon_idx..].chars().next().unwrap();
    let before_colon = &cleaned[..colon_idx];
    let after_colon = &cleaned[colon_idx + colon_char.len_utf8()..];
    if before_colon.contains('\n') {
        return false;
    }
    if !after_colon
        .chars()
        .all(|c| c.is_whitespace() || "[【\"'*「『".contains(c))
    {
        return false;
    }
    if let Some(comma_idx) = before_colon.rfind([',', '，']) {
        let comma_char = before_colon[comma_idx..].chars().next().unwrap();
        let after_comma = &before_colon[comma_idx + comma_char.len_utf8()..];
        let has_input_cue = ["请", "請", "输入", "輸入", "填写", "填寫", "使用"]
            .iter()
            .any(|cue| after_comma.contains(cue))
            || after_comma
                .split(|c: char| !c.is_ascii_alphabetic())
                .any(|word| ["enter", "input", "use", "type"].contains(&word));
        if !has_input_cue {
            return false;
        }
    }
    true
}

fn bridge_after(gap: &str) -> bool {
    if gap.len() > DIRECT_BRIDGE_BYTES
        || gap.matches('\n').count() > 2
        || has_bridge_disqualifier(gap)
        || old_context(gap)
    {
        return false;
    }
    let words: Vec<&str> = gap
        .split(|c: char| c.is_whitespace() || ":：=,，-–—()（）[]【】\"'`*「」『』".contains(c))
        .filter(|word| !word.is_empty())
        .collect();
    if words.iter().all(|word| {
        [
            "is", "are", "as", "for", "to", "your", "the", "this", "为", "為", "是", "作为",
            "作為", "您的", "你的",
        ]
        .contains(word)
    }) {
        return true;
    }
    // Allow `<CODE> is your <Brand> verification code` / `<CODE> 是您的 <品牌> 验证码`
    // (including unspaced Chinese like `482913 是您的阿里云验证码`).
    let valid_brand = |part: &str| {
        !part.is_empty() && part.len() <= 24 && !part.bytes().any(|b| b.is_ascii_digit())
    };
    let rest = match words.as_slice() {
        ["is", "your" | "the", tail @ ..] => Some(tail),
        ["是" | "为" | "為", "您的" | "你的", tail @ ..] => Some(tail),
        [head, tail @ ..] => {
            if let Some(brand) = ["是您的", "是你的", "为您的", "為您的", "为你的", "為你的"]
                .iter()
                .find_map(|prefix| head.strip_prefix(prefix))
            {
                if brand.is_empty() {
                    Some(tail)
                } else {
                    return valid_brand(brand)
                        && tail.len() <= 1
                        && tail.iter().all(|w| valid_brand(w));
                }
            } else {
                None
            }
        }
        _ => None,
    };
    if let Some(tail) = rest {
        return !tail.is_empty() && tail.len() <= 2 && tail.iter().all(|w| valid_brand(w));
    }
    false
}

fn old_context(prefix: &str) -> bool {
    let last = prefix
        .rsplit(['\n', '.', '。', '!', '！', ';', '；'])
        .next()
        .unwrap_or_default();
    last.split(|c: char| !c.is_ascii_alphabetic())
        .any(|word| ["old", "previous", "expired", "invalid", "example"].contains(&word))
        || [
            "旧",
            "舊",
            "上次",
            "过期",
            "過期",
            "示例",
            "do not use",
            "don't use",
        ]
        .iter()
        .any(|word| last.contains(word))
}

fn keyword_in(lower: &str) -> Option<&'static str> {
    KEYWORDS.iter().copied().find(|keyword| {
        lower
            .match_indices(keyword)
            .any(|(i, _)| keyword_boundary(lower, i, keyword) && !old_context(&lower[..i]))
    })
}

fn keyword_boundary(text: &str, start: usize, keyword: &str) -> bool {
    if !keyword.is_ascii() {
        return true;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    !text[..start].chars().next_back().is_some_and(word)
        && !text[start + keyword.len()..]
            .chars()
            .next()
            .is_some_and(word)
}

fn list_separator(gap: &str) -> bool {
    gap.len() <= 16 && ["or", "and", "或", "和", "、", ",", "，"].contains(&gap.trim())
}

// Find URL/address tokens once, not once per candidate: a long token with
// thousands of digit runs must still take linear time.
fn network_tokens(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = None;
    for (i, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        if !c.is_whitespace() {
            start.get_or_insert(i);
        } else if let Some(begin) = start.take() {
            let token = &text[begin..i];
            if token.contains("://")
                || token.contains('@')
                || token
                    .get(..4)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("www."))
            {
                ranges.push(begin..i);
            }
        }
    }
    ranges
}

fn whole_code(text: &str, range: &Range<usize>) -> bool {
    let before = &text[..range.start];
    let after = &text[range.end..];
    let han = |c: char| matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}');
    let attached = |c: char| {
        c == '_'
            || c == '@'
            || c == '/'
            || c == '\\'
            || c == '\u{fffd}'
            || c.is_ascii_control() && !c.is_whitespace()
            || c.is_alphanumeric() && !han(c)
            || (!c.is_ascii()
                && !han(c)
                && !c.is_whitespace()
                && !"：，。！？；（）【】“”‘’、「」『』".contains(c))
    };
    if before.chars().next_back().is_some_and(attached)
        || after.chars().next().is_some_and(attached)
    {
        return false;
    }
    let prev = before.trim_end();
    let next = after.trim_start();
    let prev_gap = &before[prev.len()..];
    let next_gap = &after[..after.len() - next.len()];

    if !prev_gap.contains('\n') && prev.ends_with(['$', '€', '£', '¥', '￥', '+']) {
        return false;
    }
    if !next_gap.contains('\n') && next.starts_with(['%', '％']) {
        return false;
    }
    if !prev_gap.contains('\n') {
        if separated_digit(prev.chars().rev()) {
            return false;
        }
    } else if prev_line_is_short_digit_fragment(prev) {
        return false;
    }
    if !next_gap.contains('\n') {
        if separated_digit(next.chars()) {
            return false;
        }
    } else if next_line_is_short_digit_fragment(next)
        || (next_gap.matches('\n').count() == 1
            && next.bytes().next().is_some_and(|b| b.is_ascii_digit())
            && !starts_with_duration_or_date_phrase(next))
    {
        return false;
    }
    true
}

fn prev_line_is_short_digit_fragment(prev_trimmed: &str) -> bool {
    let last_line = prev_trimmed.rsplit('\n').next().unwrap_or_default().trim();
    !last_line.is_empty() && last_line.len() < 4 && last_line.bytes().all(|b| b.is_ascii_digit())
}

fn next_line_is_short_digit_fragment(next_trimmed: &str) -> bool {
    let first_line = next_trimmed.split('\n').next().unwrap_or_default().trim();
    !first_line.is_empty() && first_line.len() < 4 && first_line.bytes().all(|b| b.is_ascii_digit())
}

fn starts_with_duration_or_date_phrase(next: &str) -> bool {
    let rest = next.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = rest.trim_start_matches(' ');
    if rest.is_empty() {
        return false;
    }
    // Inspect only a bounded prefix to keep whole_code strictly O(1) per token.
    let head = &rest[..rest.floor_char_boundary(rest.len().min(24))];
    let lower = head.to_ascii_lowercase();
    [
        "分钟", "分鐘", "分", "秒", "小时", "小時", "天", "年", "月", "日",
    ]
    .iter()
    .any(|unit| head.starts_with(unit))
        || [
            "min", "mins", "minute", "minutes", "sec", "secs", "second", "seconds", "hour",
            "hours", "hr", "hrs", "day", "days",
        ]
        .iter()
        .any(|unit| {
            lower.strip_prefix(unit).is_some_and(|after| {
                after.is_empty() || !after.chars().next().unwrap().is_ascii_alphanumeric()
            })
        })
}

fn separated_digit(mut chars: impl Iterator<Item = char>) -> bool {
    let Some(first) = chars.next() else {
        return false;
    };
    if first.is_ascii_digit() {
        return true;
    }
    if first.is_ascii_alphabetic() {
        let word: String = std::iter::once(first)
            .chain(chars)
            .take_while(|c| c.is_ascii_alphanumeric())
            .take(9)
            .collect();
        return (4..=8).contains(&word.len()) && word.bytes().any(|b| b.is_ascii_digit());
    }
    if first == ',' || first == '，' {
        let word: String = chars
            .skip_while(|c| c.is_whitespace())
            .take_while(|c| c.is_ascii_alphanumeric())
            .take(9)
            .collect();
        // Two code-sized values can form an explicit comma-separated list;
        // the scanner carries the same evidence to the second, making it
        // ambiguous. Short ASCII numeric groups are not partial codes.
        if (4..=8).contains(&word.len()) && word.bytes().any(|b| b.is_ascii_digit()) {
            return false;
        }
        return first == ',' && word.bytes().next().is_some_and(|b| b.is_ascii_digit());
    }
    if "-–—/".contains(first) {
        return chars
            .find(|c| !c.is_whitespace())
            .is_some_and(|c| c.is_ascii_alphanumeric());
    }
    if ".:".contains(first) {
        return chars.next().is_some_and(|c| c.is_ascii_digit());
    }
    false
}

#[cfg(test)]
mod tests;
