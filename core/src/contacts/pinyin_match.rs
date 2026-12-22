//! Offline Chinese Pinyin (initials, full/prefix pinyin, heteronyms, and `ü`
//! `v`/`u` variants) and literal name matching with UTF-16 highlight spans.

use std::collections::HashSet;

use pinyin::ToPinyinMulti;

/// Maximum consecutive non-alphanumeric separators (e.g. ` - `, ` · `) skipped
/// inside a single Pinyin match. Bounding this keeps separator advancing
/// iterative and prevents stack growth or noisy matches across long prose.
const MAX_CONSECUTIVE_SEPARATORS: usize = 2;

/// Upper bound on query byte length for Phase 2 Pinyin DFS. Phase 1 literal
/// matching still handles the full 320-char query limit.
const MAX_PINYIN_QUERY_BYTES: usize = 128;

/// Han, kana and Hangul.
pub(crate) fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x11FF
            | 0x2E80..=0x2FDF
            | 0x3040..=0x30FF
            | 0x3130..=0x318F
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0x20000..=0x3134F
    )
}

struct CharToken {
    orig: char,
    utf16_start: u32,
    utf16_end: u32,
    lower_byte_start: usize,
    lower_byte_end: usize,
    lower_piece: String,
    syllables: Vec<String>,
}

impl CharToken {
    fn is_separator(&self) -> bool {
        self.syllables.is_empty() && !self.orig.is_alphanumeric()
    }
}

fn push_unique(target: &mut Vec<String>, candidate: String) {
    if !candidate.is_empty()
        && candidate.bytes().all(|b| b.is_ascii_lowercase())
        && !target.iter().any(|existing| existing == &candidate)
    {
        target.push(candidate);
    }
}

fn syllables_for(ch: char) -> Vec<String> {
    let Some(multi) = ch.to_pinyin_multi() else {
        return Vec::new();
    };
    let mut syllables = Vec::new();
    for item in multi {
        let base = item.plain().replace('ê', "e");
        if base.contains('ü') {
            push_unique(&mut syllables, base.replace('ü', "v"));
            push_unique(&mut syllables, base.replace('ü', "u"));
        } else {
            push_unique(&mut syllables, base);
        }
    }
    syllables
}

fn tokenize(text: &str) -> (String, Vec<CharToken>, bool, bool) {
    let mut lower_text = String::with_capacity(text.len());
    let mut tokens = Vec::with_capacity(text.chars().count());
    let mut utf16_offset: u32 = 0;
    let mut has_cjk = false;
    let mut has_pinyin = false;

    for orig in text.chars() {
        let utf16_start = utf16_offset;
        utf16_offset = utf16_offset.saturating_add(orig.len_utf16() as u32);
        let utf16_end = utf16_offset;

        let lower_byte_start = lower_text.len();
        for lc in orig.to_lowercase() {
            lower_text.push(lc);
        }
        let lower_byte_end = lower_text.len();
        let lower_piece = lower_text[lower_byte_start..lower_byte_end].to_owned();

        if is_cjk(orig) {
            has_cjk = true;
        }
        let syllables = syllables_for(orig);
        if !syllables.is_empty() {
            has_pinyin = true;
        }

        tokens.push(CharToken {
            orig,
            utf16_start,
            utf16_end,
            lower_byte_start,
            lower_byte_end,
            lower_piece,
            syllables,
        });
    }

    (lower_text, tokens, has_cjk, has_pinyin)
}

fn byte_range_to_utf16_span(
    tokens: &[CharToken],
    match_start: usize,
    match_end: usize,
) -> Option<[u32; 2]> {
    let start = tokens
        .iter()
        .find(|t| t.lower_byte_start <= match_start && match_start < t.lower_byte_end)?
        .utf16_start;
    let end = tokens
        .iter()
        .find(|t| t.lower_byte_start < match_end && match_end <= t.lower_byte_end)?
        .utf16_end;
    Some([start, end])
}

fn dfs_pinyin(
    idx: usize,
    rem_offset: usize,
    last_end_utf16: u32,
    started: bool,
    tokens: &[CharToken],
    wanted_lower: &str,
    failed: &mut HashSet<(usize, usize)>,
) -> Option<u32> {
    let rem = &wanted_lower[rem_offset..];
    if rem.is_empty() {
        return Some(last_end_utf16);
    }
    if idx >= tokens.len() {
        return None;
    }

    if started && failed.contains(&(idx, rem_offset)) {
        return None;
    }

    let tok = &tokens[idx];

    if !tok.syllables.is_empty() {
        // 1. Literal Han character match (supports mixed queries like "张s" or "王xm").
        if !tok.lower_piece.is_empty()
            && rem.starts_with(tok.lower_piece.as_str())
            && let Some(end) = dfs_pinyin(
                idx + 1,
                rem_offset + tok.lower_piece.len(),
                tok.utf16_end,
                true,
                tokens,
                wanted_lower,
                failed,
            )
        {
            return Some(end);
        }

        // 2. Full syllable match.
        for syl in &tok.syllables {
            if rem.starts_with(syl.as_str())
                && let Some(end) = dfs_pinyin(
                    idx + 1,
                    rem_offset + syl.len(),
                    tok.utf16_end,
                    true,
                    tokens,
                    wanted_lower,
                    failed,
                )
            {
                return Some(end);
            }
        }

        // 3. Single-letter initial match (for multi-letter syllables; 1-letter
        //    syllables like "a"/"e"/"o" were already attempted in step 2).
        let mut tried_initial_mask: u32 = 0;
        for syl in &tok.syllables {
            if syl.len() <= 1 {
                continue;
            }
            let first = syl.as_bytes()[0];
            let bit = 1u32 << (first - b'a');
            if tried_initial_mask & bit != 0 {
                continue;
            }
            tried_initial_mask |= bit;
            if rem.as_bytes().first() == Some(&first)
                && let Some(end) = dfs_pinyin(
                    idx + 1,
                    rem_offset + 1,
                    tok.utf16_end,
                    true,
                    tokens,
                    wanted_lower,
                    failed,
                )
            {
                return Some(end);
            }
        }

        // 4. Terminal syllable prefix match (e.g. "zhangs" or "zha" on "张三").
        for syl in &tok.syllables {
            if rem.len() < syl.len() && syl.starts_with(rem) {
                return Some(tok.utf16_end);
            }
        }
    } else if tok.orig.is_alphanumeric() {
        if !tok.lower_piece.is_empty()
            && rem.starts_with(tok.lower_piece.as_str())
            && let Some(end) = dfs_pinyin(
                idx + 1,
                rem_offset + tok.lower_piece.len(),
                tok.utf16_end,
                true,
                tokens,
                wanted_lower,
                failed,
            )
        {
            return Some(end);
        }
    } else if started {
        // Non-alphanumeric separator inside a compound name (e.g. "华东-采购", "华东 - 采购").
        if !tok.lower_piece.is_empty()
            && rem.starts_with(tok.lower_piece.as_str())
            && let Some(end) = dfs_pinyin(
                idx + 1,
                rem_offset + tok.lower_piece.len(),
                tok.utf16_end,
                true,
                tokens,
                wanted_lower,
                failed,
            )
        {
            return Some(end);
        }
        // Advance across a bounded separator run iteratively so recursion depth
        // stays strictly bounded by `wanted_lower.len()`.
        let mut next_idx = idx;
        let mut skipped = 0;
        while next_idx < tokens.len()
            && skipped < MAX_CONSECUTIVE_SEPARATORS
            && tokens[next_idx].is_separator()
        {
            next_idx += 1;
            skipped += 1;
        }
        if next_idx > idx
            && next_idx < tokens.len()
            && !tokens[next_idx].is_separator()
            && let Some(end) = dfs_pinyin(
                next_idx,
                rem_offset,
                last_end_utf16,
                true,
                tokens,
                wanted_lower,
                failed,
            )
        {
            return Some(end);
        }
    }

    if started {
        failed.insert((idx, rem_offset));
    }
    None
}

fn match_name_span_inner(
    wanted_lower: &str,
    text: &str,
    allow_substring_anywhere: bool,
) -> Option<[u32; 2]> {
    if wanted_lower.is_empty() || text.is_empty() {
        return None;
    }

    let (lower_text, tokens, has_cjk, has_pinyin) = tokenize(text);

    // Phase 1: exact literal match.
    if allow_substring_anywhere || has_cjk {
        if let Some((at, _)) = lower_text.match_indices(wanted_lower).next() {
            return byte_range_to_utf16_span(&tokens, at, at + wanted_lower.len());
        }
    } else {
        for (at, _) in lower_text.match_indices(wanted_lower) {
            let at_word_start = lower_text[..at]
                .chars()
                .next_back()
                .is_none_or(|c| c.is_whitespace() || matches!(c, '.' | '-' | '_'));
            if at_word_start {
                return byte_range_to_utf16_span(&tokens, at, at + wanted_lower.len());
            }
        }
    }

    // Phase 2: Han Pinyin sequence match.
    if !has_pinyin
        || wanted_lower.len() > MAX_PINYIN_QUERY_BYTES
        || !wanted_lower.bytes().any(|b| b.is_ascii_lowercase())
    {
        return None;
    }

    let mut failed: HashSet<(usize, usize)> = HashSet::new();

    for start_idx in 0..tokens.len() {
        let tok = &tokens[start_idx];
        let can_start = !tok.syllables.is_empty()
            || (tok.orig.is_alphanumeric()
                && (start_idx == 0 || !tokens[start_idx - 1].orig.is_alphanumeric()));
        if !can_start {
            continue;
        }
        if let Some(end_utf16) = dfs_pinyin(
            start_idx,
            0,
            tok.utf16_start,
            false,
            &tokens,
            wanted_lower,
            &mut failed,
        ) {
            return Some([tok.utf16_start, end_utf16]);
        }
    }

    None
}

/// Matches a lowercased query against a display / group / company name and
/// returns the UTF-16 `[start, end)` code-unit span in `text` that matched.
///
/// Phase 1 preserves exact literal semantics: CJK-containing text matches as a
/// case-insensitive substring anywhere; non-CJK text matches at word starts
/// (beginning of text or after whitespace, `.`, `-`, `_`).
///
/// Phase 2 runs only when Phase 1 did not match, `text` contains at least one
/// Han character with Pinyin readings, and `wanted_lower` contains at least one
/// ASCII lowercase letter.
pub fn match_name_span(wanted_lower: &str, text: &str) -> Option<[u32; 2]> {
    match_name_span_inner(wanted_lower, text, false)
}

/// Returns true when `wanted_lower` matches `text` by literal or Pinyin rules.
pub fn matches_name(wanted_lower: &str, text: &str) -> bool {
    match_name_span(wanted_lower, text).is_some()
}

/// Loose search matcher for free-text contact fields (notes, company, title,
/// display name, group name): case-insensitive substring OR Pinyin match.
pub fn matches_loose(wanted_lower: &str, text: &str) -> bool {
    match_name_span_inner(wanted_lower, text, true).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_chinese_pinyin_initials() {
        assert_eq!(match_name_span("zs", "张三"), Some([0, 2]));
        assert_eq!(match_name_span("wxm", "王晓明"), Some([0, 3]));
        assert_eq!(match_name_span("xm", "王晓明"), Some([1, 3]));
        assert_eq!(match_name_span("hdcg", "华东采购"), Some([0, 4]));
    }

    #[test]
    fn matches_full_and_prefix_pinyin() {
        assert_eq!(match_name_span("zhangsan", "张三"), Some([0, 2]));
        assert_eq!(match_name_span("zhangs", "张三"), Some([0, 2]));
        assert_eq!(match_name_span("zha", "张三"), Some([0, 1]));
        assert_eq!(match_name_span("xiaoming", "王晓明"), Some([1, 3]));
    }

    #[test]
    fn matches_mixed_initial_full_and_literal_queries() {
        assert_eq!(match_name_span("wangxm", "王晓明"), Some([0, 3]));
        assert_eq!(match_name_span("张s", "张三"), Some([0, 2]));
        assert_eq!(match_name_span("张san", "张三"), Some([0, 2]));
        assert_eq!(match_name_span("aiyf", "AI研发"), Some([0, 4]));
        assert_eq!(match_name_span("aiyanfa", "AI研发"), Some([0, 4]));
    }

    #[test]
    fn matches_polyphones_and_heteronyms() {
        // 单: shan / dan / chan
        assert_eq!(match_name_span("sxx", "单雄信"), Some([0, 3]));
        assert_eq!(match_name_span("shanxx", "单雄信"), Some([0, 3]));
        assert_eq!(match_name_span("dxx", "单雄信"), Some([0, 3]));
        // 曾: zeng / ceng
        assert_eq!(match_name_span("zgf", "曾国藩"), Some([0, 3]));
        assert_eq!(match_name_span("zenggf", "曾国藩"), Some([0, 3]));
        assert_eq!(match_name_span("cgf", "曾国藩"), Some([0, 3]));
        // 区: ou / qu
        assert_eq!(match_name_span("ou", "区先生"), Some([0, 1]));
        assert_eq!(match_name_span("qu", "区先生"), Some([0, 1]));
        assert_eq!(match_name_span("oxs", "区先生"), Some([0, 3]));
        assert_eq!(match_name_span("qxs", "区先生"), Some([0, 3]));
        // 查: zha / cha
        assert_eq!(match_name_span("zha", "查理"), Some([0, 1]));
        assert_eq!(match_name_span("cha", "查理"), Some([0, 1]));
        assert_eq!(match_name_span("zl", "查理"), Some([0, 2]));
        assert_eq!(match_name_span("cl", "查理"), Some([0, 2]));
        // 重: chong / zhong
        assert_eq!(match_name_span("chong", "重庆"), Some([0, 1]));
        assert_eq!(match_name_span("zhong", "重庆"), Some([0, 1]));
        assert_eq!(match_name_span("cq", "重庆"), Some([0, 2]));
        assert_eq!(match_name_span("zq", "重庆"), Some([0, 2]));
        // 长: chang / zhang
        assert_eq!(match_name_span("chang", "长风"), Some([0, 1]));
        assert_eq!(match_name_span("zhang", "长风"), Some([0, 1]));
        assert_eq!(match_name_span("cf", "长风"), Some([0, 2]));
        assert_eq!(match_name_span("zf", "长风"), Some([0, 2]));
    }

    #[test]
    fn matches_u_umlaut_with_both_v_and_u() {
        assert_eq!(match_name_span("lb", "吕布"), Some([0, 2]));
        assert_eq!(match_name_span("lvbu", "吕布"), Some([0, 2]));
        assert_eq!(match_name_span("lubu", "吕布"), Some([0, 2]));
        assert_eq!(match_name_span("lv", "吕布"), Some([0, 1]));
        assert_eq!(match_name_span("nv", "女士"), Some([0, 1]));
        assert_eq!(match_name_span("nu", "女士"), Some([0, 1]));
    }

    #[test]
    fn skips_bounded_intra_name_separators_without_absorbing_trailing_text() {
        assert_eq!(match_name_span("hdcg", "华东-采购"), Some([0, 5]));
        assert_eq!(match_name_span("hdcg", "华东- 采购"), Some([0, 6]));
        assert_eq!(match_name_span("hdcg", "华东---采购"), None);
        assert_eq!(match_name_span("oynn", "欧阳·娜娜"), Some([0, 5]));
        assert_eq!(match_name_span("zs", "张三（财务）"), Some([0, 2]));
        assert_eq!(match_name_span("wm", "王晓明"), None);
    }

    #[test]
    fn handles_long_separator_runs_without_stack_overflow() {
        let pathological = format!("张{}三", "-".repeat(4_000));
        assert_eq!(match_name_span("zs", &pathological), None);
        let trailing_match = format!("{}张三", "-".repeat(4_000));
        assert_eq!(match_name_span("zs", &trailing_match), Some([4_000, 4_002]));
    }

    #[test]
    fn computes_exact_utf16_spans_with_surrogate_pairs_and_case_folding() {
        // '😀' is 2 UTF-16 code units; '张' is [2, 3), '三' is [3, 4).
        assert_eq!(match_name_span("zs", "😀张三"), Some([2, 4]));
        assert_eq!(match_name_span("三", "😀张三"), Some([3, 4]));
        // 'İ' (U+0130) expands on lowercase, but stays 1 UTF-16 code unit in the source.
        assert_eq!(match_name_span("zs", "İ张三"), Some([1, 3]));
        assert_eq!(match_name_span("三", "İ张三"), Some([2, 3]));
    }

    #[test]
    fn preserves_english_word_boundary_semantics() {
        assert_eq!(match_name_span("rob", "Robert Stone"), Some([0, 3]));
        assert_eq!(match_name_span("stone", "Robert Stone"), Some([7, 12]));
        assert_eq!(match_name_span("obert", "Robert Stone"), None);
        assert_eq!(match_name_span("", "张三"), None);
        assert!(matches_loose("obert", "Robert Stone"));
    }
}
