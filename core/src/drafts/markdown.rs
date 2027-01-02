//! Minimal, zero-dependency, linear-time Markdown -> composer HTML converter.
//!
//! Produces HTML inside the composer's strict allowlist (`<p>`, `<br>`, `<hr>`,
//! `<h1>`–`<h3>`, `<strong>`, `<em>`, `<s>`, `<code>`, `<pre>`, `<a>`, `<ul>`,
//! `<ol>`, `<li>`, `<blockquote>`, `<table>` with `<thead>`/`<tbody>`/`<tr>`/
//! `<th>`/`<td>` and `data-align`). Raw HTML characters are always escaped so
//! untrusted Markdown can never smuggle tags or attributes, and the output
//! still flows through `drafts::body::normalize`.

use std::collections::HashMap;

use url::Url;

use crate::error::AppError;

const MAX_MARKDOWN_BYTES: usize = 2 * 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_NESTING_DEPTH: usize = 8;

/// Converts Markdown into safe composer HTML. Maps input or output overflow to
/// `AppError::validation("bodyMarkdown")`.
pub(crate) fn markdown_to_html(markdown: &str) -> Result<String, AppError> {
    if markdown.len() > MAX_MARKDOWN_BYTES || markdown.contains('\0') {
        return Err(AppError::validation("bodyMarkdown"));
    }
    let normalized = markdown.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut out = String::with_capacity(markdown.len().min(64 * 1024));
    render_blocks(&lines, &mut out, 0)?;
    if out.len() > MAX_OUTPUT_BYTES {
        return Err(AppError::validation("bodyMarkdown"));
    }
    Ok(out)
}

fn push_checked(out: &mut String, s: &str) -> Result<(), AppError> {
    if out.len().saturating_add(s.len()) > MAX_OUTPUT_BYTES {
        return Err(AppError::validation("bodyMarkdown"));
    }
    out.push_str(s);
    Ok(())
}

fn push_escaped(out: &mut String, s: &str) -> Result<(), AppError> {
    for ch in s.chars() {
        let escaped = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            _ => {
                if out.len() + ch.len_utf8() > MAX_OUTPUT_BYTES {
                    return Err(AppError::validation("bodyMarkdown"));
                }
                out.push(ch);
                continue;
            }
        };
        push_checked(out, escaped)?;
    }
    Ok(())
}

fn render_blocks(lines: &[&str], out: &mut String, depth: usize) -> Result<(), AppError> {
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.trim().is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block (``` or ~~~)
        if let Some((fence_char, fence_len)) = parse_fence_open(line) {
            i += 1;
            let mut code = String::new();
            let mut first = true;
            while i < lines.len() {
                if is_fence_close(lines[i], fence_char, fence_len) {
                    i += 1;
                    break;
                }
                if !first {
                    code.push('\n');
                }
                first = false;
                code.push_str(lines[i]);
                i += 1;
            }
            push_checked(out, "<pre><code>")?;
            push_escaped(out, &code)?;
            push_checked(out, "</code></pre>")?;
            continue;
        }

        // ATX heading (# .. ###### -> h1..h3)
        if let Some((level, content)) = parse_heading(line) {
            let tag = match level {
                1 => "h1",
                2 => "h2",
                _ => "h3",
            };
            push_checked(out, "<")?;
            push_checked(out, tag)?;
            push_checked(out, ">")?;
            render_inline(content, out)?;
            push_checked(out, "</")?;
            push_checked(out, tag)?;
            push_checked(out, ">")?;
            i += 1;
            continue;
        }

        // Horizontal rule
        if is_horizontal_rule(line) {
            push_checked(out, "<hr>")?;
            i += 1;
            continue;
        }

        // Blockquote
        if depth < MAX_NESTING_DEPTH && is_blockquote_line(line) {
            let mut inner_lines = Vec::new();
            while i < lines.len() {
                if let Some(stripped) = strip_blockquote_prefix(lines[i]) {
                    inner_lines.push(stripped);
                    i += 1;
                } else {
                    break;
                }
            }
            push_checked(out, "<blockquote>")?;
            render_blocks(&inner_lines, out, depth + 1)?;
            push_checked(out, "</blockquote>")?;
            continue;
        }

        // GFM pipe table (header row + separator row)
        if i + 1 < lines.len()
            && let Some(alignments) = parse_table_separator(lines[i + 1])
            && let Some(headers) = parse_table_row(lines[i])
            && !headers.is_empty()
        {
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() {
                let row_line = lines[i];
                if row_line.trim().is_empty()
                    || is_block_starter(row_line)
                    || !row_line.contains('|')
                {
                    break;
                }
                if let Some(cells) = parse_table_row(row_line) {
                    rows.push(cells);
                    i += 1;
                } else {
                    break;
                }
            }
            render_table(&headers, &alignments, &rows, out)?;
            continue;
        }

        // Unordered or ordered list
        if depth < MAX_NESTING_DEPTH
            && let Some(first_item) = parse_list_item(line)
        {
            i = render_list(lines, i, first_item.ordered, first_item.indent, out, depth)?;
            continue;
        }

        // Paragraph: collect contiguous lines until a blank line or another block starter.
        let mut para_lines: Vec<&str> = Vec::new();
        while i < lines.len() {
            let current = lines[i];
            if current.trim().is_empty() {
                break;
            }
            if !para_lines.is_empty()
                && (is_block_starter(current)
                    || (i + 1 < lines.len()
                        && parse_table_separator(lines[i + 1]).is_some()
                        && parse_table_row(current).is_some()))
            {
                break;
            }
            para_lines.push(current);
            i += 1;
        }
        push_checked(out, "<p>")?;
        for (idx, p_line) in para_lines.iter().enumerate() {
            if idx > 0 {
                push_checked(out, "<br>")?;
            }
            let cleaned = strip_hard_break_suffix(p_line.trim_start());
            render_inline(cleaned, out)?;
        }
        push_checked(out, "</p>")?;
    }
    Ok(())
}

fn strip_hard_break_suffix(line: &str) -> &str {
    if let Some(stripped) = line.strip_suffix("  ") {
        stripped.trim_end()
    } else if let Some(stripped) = line.strip_suffix('\\') {
        stripped
    } else {
        line
    }
}

fn is_block_starter(line: &str) -> bool {
    parse_fence_open(line).is_some()
        || parse_heading(line).is_some()
        || is_horizontal_rule(line)
        || is_blockquote_line(line)
        || parse_list_item(line).is_some()
}

fn parse_fence_open(line: &str) -> Option<(char, usize)> {
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    if spaces > 3 {
        return None;
    }
    let rest = &line[spaces..];
    let first = rest.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = rest.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let info = &rest[count..];
    if first == '`' && info.contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_fence_close(line: &str, fence_char: char, min_len: usize) -> bool {
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    if spaces > 3 {
        return false;
    }
    let rest = &line[spaces..];
    let count = rest.chars().take_while(|&c| c == fence_char).count();
    count >= min_len && rest[count..].trim().is_empty()
}

fn parse_heading(line: &str) -> Option<(usize, &str)> {
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    if spaces > 3 {
        return None;
    }
    let rest = &line[spaces..];
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &rest[hashes..];
    if !after.is_empty() && !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    let mut content = after.trim();
    // Strip optional closing `###` sequence preceded by whitespace.
    let trimmed_end = content.trim_end_matches('#');
    if trimmed_end.len() < content.len()
        && (trimmed_end.is_empty() || trimmed_end.ends_with([' ', '\t']))
    {
        content = trimmed_end.trim_end();
    }
    Some((hashes, content))
}

fn is_horizontal_rule(line: &str) -> bool {
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    if spaces > 3 {
        return false;
    }
    let mut marker: Option<char> = None;
    let mut count = 0usize;
    for ch in line[spaces..].chars() {
        if ch == ' ' || ch == '\t' {
            continue;
        }
        if matches!(ch, '-' | '*' | '_') {
            match marker {
                None => marker = Some(ch),
                Some(m) if m != ch => return false,
                _ => {}
            }
            count += 1;
        } else {
            return false;
        }
    }
    count >= 3
}

fn is_blockquote_line(line: &str) -> bool {
    strip_blockquote_prefix(line).is_some()
}

fn strip_blockquote_prefix(line: &str) -> Option<&str> {
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    if spaces > 3 {
        return None;
    }
    let rest = line[spaces..].strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

#[derive(Clone, Copy)]
enum TableAlign {
    Default,
    Center,
    Right,
}

fn parse_table_row(line: &str) -> Option<Vec<&str>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let inner = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or(trimmed.strip_prefix('|').unwrap_or(trimmed));
    // Split on unescaped `|`.
    let mut cells = Vec::new();
    let mut start = 0usize;
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'|' {
            cells.push(inner[start..i].trim());
            start = i + 1;
        }
        i += 1;
    }
    cells.push(inner[start..].trim());
    Some(cells)
}

fn parse_table_separator(line: &str) -> Option<Vec<TableAlign>> {
    let cells = parse_table_row(line)?;
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let trimmed = cell.trim();
        let left_colon = trimmed.starts_with(':');
        let right_colon = trimmed.ends_with(':');
        let core = trimmed
            .strip_prefix(':')
            .unwrap_or(trimmed)
            .strip_suffix(':')
            .unwrap_or(trimmed.strip_prefix(':').unwrap_or(trimmed));
        if core.len() < 3 || !core.bytes().all(|b| b == b'-') {
            return None;
        }
        let align = match (left_colon, right_colon) {
            (true, true) => TableAlign::Center,
            (false, true) => TableAlign::Right,
            _ => TableAlign::Default,
        };
        aligns.push(align);
    }
    Some(aligns)
}

fn render_table(
    headers: &[&str],
    alignments: &[TableAlign],
    rows: &[Vec<&str>],
    out: &mut String,
) -> Result<(), AppError> {
    let col_count = headers.len().max(alignments.len());
    push_checked(out, "<table><thead><tr>")?;
    for col in 0..col_count {
        let align = alignments.get(col).copied().unwrap_or(TableAlign::Default);
        push_table_cell_open("th", align, out)?;
        if let Some(cell) = headers.get(col) {
            let unescaped = cell.replace("\\|", "|");
            render_inline(&unescaped, out)?;
        }
        push_checked(out, "</th>")?;
    }
    push_checked(out, "</tr></thead><tbody>")?;
    for row in rows {
        push_checked(out, "<tr>")?;
        for col in 0..col_count {
            let align = alignments.get(col).copied().unwrap_or(TableAlign::Default);
            push_table_cell_open("td", align, out)?;
            if let Some(cell) = row.get(col) {
                let unescaped = cell.replace("\\|", "|");
                render_inline(&unescaped, out)?;
            }
            push_checked(out, "</td>")?;
        }
        push_checked(out, "</tr>")?;
    }
    push_checked(out, "</tbody></table>")
}

fn push_table_cell_open(tag: &str, align: TableAlign, out: &mut String) -> Result<(), AppError> {
    push_checked(out, "<")?;
    push_checked(out, tag)?;
    match align {
        TableAlign::Center => push_checked(out, " data-align=\"center\"")?,
        TableAlign::Right => push_checked(out, " data-align=\"right\"")?,
        TableAlign::Default => {}
    }
    push_checked(out, ">")
}

struct ListItem<'a> {
    ordered: bool,
    start: u64,
    indent: usize,
    content: &'a str,
}

fn parse_list_item(line: &str) -> Option<ListItem<'_>> {
    let indent = line.bytes().take_while(|&b| b == b' ').count();
    let rest = &line[indent..];
    if let Some(after) = rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .or_else(|| rest.strip_prefix("+ "))
    {
        return Some(ListItem {
            ordered: false,
            start: 1,
            indent,
            content: after,
        });
    }
    let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if (1..=9).contains(&digits_len) {
        let after_digits = &rest[digits_len..];
        if let Some(after) = after_digits
            .strip_prefix(". ")
            .or_else(|| after_digits.strip_prefix(") "))
        {
            let start = rest[..digits_len].parse::<u64>().ok()?;
            return Some(ListItem {
                ordered: true,
                start,
                indent,
                content: after,
            });
        }
    }
    None
}

fn render_list(
    lines: &[&str],
    start_idx: usize,
    ordered: bool,
    base_indent: usize,
    out: &mut String,
    depth: usize,
) -> Result<usize, AppError> {
    let first = parse_list_item(lines[start_idx]).expect("caller checked list item");
    if ordered {
        if first.start != 1 {
            push_checked(out, &format!("<ol start=\"{}\">", first.start))?;
        } else {
            push_checked(out, "<ol>")?;
        }
    } else {
        push_checked(out, "<ul>")?;
    }

    let mut i = start_idx;
    while i < lines.len() {
        let Some(item) = parse_list_item(lines[i]) else {
            break;
        };
        if item.indent < base_indent || (item.indent == base_indent && item.ordered != ordered) {
            break;
        }
        if item.indent > base_indent {
            break;
        }
        push_checked(out, "<li>")?;
        let mut item_text = vec![item.content];
        i += 1;
        // Collect continuation lines and nested sub-lists belonging to this item.
        let mut sub_blocks: Vec<&str> = Vec::new();
        while i < lines.len() {
            let next = lines[i];
            if next.trim().is_empty() {
                // Peek ahead: if the next non-blank line is another sibling list item at the
                // same indent, treat as a loose list; otherwise stop.
                let mut look = i + 1;
                while look < lines.len() && lines[look].trim().is_empty() {
                    look += 1;
                }
                if look < lines.len()
                    && let Some(next_item) = parse_list_item(lines[look])
                    && next_item.indent == base_indent
                    && next_item.ordered == ordered
                {
                    i = look;
                }
                break;
            }
            if let Some(next_item) = parse_list_item(next) {
                if next_item.indent > base_indent && depth + 1 < MAX_NESTING_DEPTH {
                    // Nested list: flush inline text first, then recurse.
                    if !item_text.is_empty() {
                        push_checked(out, "<p>")?;
                        for (idx, part) in item_text.iter().enumerate() {
                            if idx > 0 {
                                push_checked(out, "<br>")?;
                            }
                            render_inline(strip_hard_break_suffix(part), out)?;
                        }
                        push_checked(out, "</p>")?;
                        item_text.clear();
                    }
                    i = render_list(
                        lines,
                        i,
                        next_item.ordered,
                        next_item.indent,
                        out,
                        depth + 1,
                    )?;
                    continue;
                }
                break;
            }
            let next_indent = next.bytes().take_while(|&b| b == b' ').count();
            if next_indent > base_indent && !is_block_starter(next) {
                item_text.push(next.trim_start());
                i += 1;
            } else {
                sub_blocks.clear();
                break;
            }
        }
        let _ = sub_blocks;
        if !item_text.is_empty() {
            push_checked(out, "<p>")?;
            for (idx, part) in item_text.iter().enumerate() {
                if idx > 0 {
                    push_checked(out, "<br>")?;
                }
                render_inline(strip_hard_break_suffix(part), out)?;
            }
            push_checked(out, "</p>")?;
        }
        push_checked(out, "</li>")?;
    }

    push_checked(out, if ordered { "</ol>" } else { "</ul>" })?;
    Ok(i)
}

/// Strictly linear-time inline parser (no quadratic scanning or backtracking).
///
/// Pre-indexes backtick runs and matching delimiter counts once in O(n), then
/// walks bytes left-to-right with an explicit tag stack.
fn render_inline(text: &str, out: &mut String) -> Result<(), AppError> {
    let bytes = text.as_bytes();
    let len = bytes.len();

    // Pre-index all backtick runs by length -> sorted start offsets for O(1) amortized lookup.
    let mut backticks: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut backtick_cursor: HashMap<usize, usize> = HashMap::new();
    {
        let mut idx = 0;
        while idx < len {
            if bytes[idx] == b'\\' && idx + 1 < len {
                idx += 2;
                continue;
            }
            if bytes[idx] == b'`' {
                let start = idx;
                while idx < len && bytes[idx] == b'`' {
                    idx += 1;
                }
                backticks.entry(idx - start).or_default().push(start);
            } else {
                idx += 1;
            }
        }
    }

    // Pre-index links `[label](url)` once in O(n) (outside backticks).
    // Maps `[` offset -> (close_bracket_idx, close_paren_idx, url_slice).
    let link_spans = index_links(text, &backticks);

    // Pre-count remaining closing occurrences for simple emphasis markers so an
    // unclosed `*`, `**`, `~~`, `_`, `__` is emitted literally in O(1).
    let mut strong_star_total = 0usize;
    let mut strong_under_total = 0usize;
    let mut strike_total = 0usize;
    let mut em_star_total = 0usize;
    let mut em_under_total = 0usize;
    {
        let mut idx = 0;
        let mut bt_cur: HashMap<usize, usize> = HashMap::new();
        while idx < len {
            if bytes[idx] == b'\\' && idx + 1 < len {
                idx += 2;
                continue;
            }
            if bytes[idx] == b'`' {
                let start = idx;
                while idx < len && bytes[idx] == b'`' {
                    idx += 1;
                }
                let run_len = idx - start;
                if let Some(close) = next_backtick_after(&backticks, &mut bt_cur, run_len, idx) {
                    idx = close + run_len;
                }
                continue;
            }
            if bytes[idx] == b'*' && idx + 1 < len && bytes[idx + 1] == b'*' {
                strong_star_total += 1;
                idx += 2;
            } else if bytes[idx] == b'_' && idx + 1 < len && bytes[idx + 1] == b'_' {
                strong_under_total += 1;
                idx += 2;
            } else if bytes[idx] == b'~' && idx + 1 < len && bytes[idx + 1] == b'~' {
                strike_total += 1;
                idx += 2;
            } else if bytes[idx] == b'*' {
                em_star_total += 1;
                idx += 1;
            } else if bytes[idx] == b'_' && is_underscore_boundary(bytes, idx) {
                em_under_total += 1;
                idx += 1;
            } else {
                idx += 1;
            }
        }
    }

    let mut strong_star_seen = 0usize;
    let mut strong_under_seen = 0usize;
    let mut strike_seen = 0usize;
    let mut em_star_seen = 0usize;
    let mut em_under_seen = 0usize;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum InlineTag {
        StrongStar,
        StrongUnder,
        Strike,
        EmStar,
        EmUnder,
    }
    impl TagRender for InlineTag {
        fn open_tag(self) -> &'static str {
            match self {
                Self::StrongStar | Self::StrongUnder => "<strong>",
                Self::Strike => "<s>",
                Self::EmStar | Self::EmUnder => "<em>",
            }
        }
        fn close_tag(self) -> &'static str {
            match self {
                Self::StrongStar | Self::StrongUnder => "</strong>",
                Self::Strike => "</s>",
                Self::EmStar | Self::EmUnder => "</em>",
            }
        }
    }

    let mut open_tags: Vec<InlineTag> = Vec::new();
    let mut i = 0usize;
    while i < len {
        // Backslash escape for ASCII punctuation.
        if bytes[i] == b'\\' && i + 1 < len && bytes[i + 1].is_ascii_punctuation() {
            push_escaped(out, &text[i + 1..i + 2])?;
            i += 2;
            continue;
        }

        // Inline code span
        if bytes[i] == b'`' {
            let start = i;
            while i < len && bytes[i] == b'`' {
                i += 1;
            }
            let run_len = i - start;
            if let Some(close) = next_backtick_after(&backticks, &mut backtick_cursor, run_len, i) {
                let mut code = &text[i..close];
                if code.len() >= 2
                    && code.starts_with(' ')
                    && code.ends_with(' ')
                    && !code.bytes().all(|b| b == b' ')
                {
                    code = &code[1..code.len() - 1];
                }
                push_checked(out, "<code>")?;
                push_escaped(out, code)?;
                push_checked(out, "</code>")?;
                i = close + run_len;
            } else {
                push_escaped(out, &text[start..i])?;
            }
            continue;
        }

        // Link `[label](url)`
        if bytes[i] == b'['
            && let Some(&(close_bracket, close_paren)) = link_spans.get(&i)
        {
            let label = &text[i + 1..close_bracket];
            let raw_url = text[close_bracket + 2..close_paren].trim();
            if let Some(href) = allowed_markdown_href(raw_url) {
                push_checked(out, "<a href=\"")?;
                push_escaped(out, href)?;
                push_checked(out, "\">")?;
                render_inline(label, out)?;
                push_checked(out, "</a>")?;
                i = close_paren + 1;
                continue;
            }
        }

        // Autolink `<https://...>` or `<mailto:...>`
        if bytes[i] == b'<'
            && let Some(rel_end) = text[i + 1..].find(['>', '<', ' ', '\t'])
            && bytes[i + 1 + rel_end] == b'>'
        {
            let candidate = &text[i + 1..i + 1 + rel_end];
            if let Some(href) = allowed_markdown_href(candidate) {
                push_checked(out, "<a href=\"")?;
                push_escaped(out, href)?;
                push_checked(out, "\">")?;
                push_escaped(out, href)?;
                push_checked(out, "</a>")?;
                i = i + 2 + rel_end;
                continue;
            }
        }

        // Delimiters: **, __, ~~, *, _
        if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'*' {
            strong_star_seen += 1;
            toggle_inline_tag(
                InlineTag::StrongStar,
                "**",
                strong_star_seen < strong_star_total,
                &mut open_tags,
                out,
            )?;
            i += 2;
            continue;
        }
        if bytes[i] == b'_' && i + 1 < len && bytes[i + 1] == b'_' {
            strong_under_seen += 1;
            toggle_inline_tag(
                InlineTag::StrongUnder,
                "__",
                strong_under_seen < strong_under_total,
                &mut open_tags,
                out,
            )?;
            i += 2;
            continue;
        }
        if bytes[i] == b'~' && i + 1 < len && bytes[i + 1] == b'~' {
            strike_seen += 1;
            toggle_inline_tag(
                InlineTag::Strike,
                "~~",
                strike_seen < strike_total,
                &mut open_tags,
                out,
            )?;
            i += 2;
            continue;
        }
        if bytes[i] == b'*' {
            em_star_seen += 1;
            toggle_inline_tag(
                InlineTag::EmStar,
                "*",
                em_star_seen < em_star_total,
                &mut open_tags,
                out,
            )?;
            i += 1;
            continue;
        }
        if bytes[i] == b'_' && is_underscore_boundary(bytes, i) {
            em_under_seen += 1;
            toggle_inline_tag(
                InlineTag::EmUnder,
                "_",
                em_under_seen < em_under_total,
                &mut open_tags,
                out,
            )?;
            i += 1;
            continue;
        }

        // Regular UTF-8 character
        let ch = text[i..].chars().next().unwrap();
        push_escaped(out, &text[i..i + ch.len_utf8()])?;
        i += ch.len_utf8();
    }

    // Close any tags left open due to crossing delimiters.
    while let Some(tag) = open_tags.pop() {
        push_checked(out, tag.close_tag())?;
    }
    Ok(())
}

fn toggle_inline_tag<T: Copy + PartialEq + TagRender>(
    tag: T,
    literal: &str,
    has_future_match: bool,
    stack: &mut Vec<T>,
    out: &mut String,
) -> Result<(), AppError> {
    if let Some(pos) = stack.iter().rposition(|&t| t == tag) {
        // Close properly in LIFO order and reopen any inner tags that crossed.
        let mut reopen = Vec::new();
        while stack.len() > pos + 1 {
            let inner = stack.pop().unwrap();
            push_checked(out, inner.close_tag())?;
            reopen.push(inner);
        }
        let target = stack.pop().unwrap();
        push_checked(out, target.close_tag())?;
        for inner in reopen.into_iter().rev() {
            push_checked(out, inner.open_tag())?;
            stack.push(inner);
        }
        Ok(())
    } else if has_future_match {
        push_checked(out, tag.open_tag())?;
        stack.push(tag);
        Ok(())
    } else {
        push_escaped(out, literal)
    }
}

trait TagRender {
    fn open_tag(self) -> &'static str;
    fn close_tag(self) -> &'static str;
}

fn is_underscore_boundary(bytes: &[u8], idx: usize) -> bool {
    let prev_word = idx > 0 && (bytes[idx - 1].is_ascii_alphanumeric() || bytes[idx - 1] == b'_');
    let next_word =
        idx + 1 < bytes.len() && (bytes[idx + 1].is_ascii_alphanumeric() || bytes[idx + 1] == b'_');
    !(prev_word && next_word)
}

fn next_backtick_after(
    backticks: &HashMap<usize, Vec<usize>>,
    cursors: &mut HashMap<usize, usize>,
    run_len: usize,
    min_offset: usize,
) -> Option<usize> {
    let positions = backticks.get(&run_len)?;
    let cursor = cursors.entry(run_len).or_insert(0);
    while *cursor < positions.len() && positions[*cursor] < min_offset {
        *cursor += 1;
    }
    positions.get(*cursor).copied()
}

/// Precomputes in a single O(n) stack pass the index of the matching `)` for
/// every `(` outside backslash escapes and backtick code spans (bounded to the
/// same line, since `\n` clears the stack).
fn precompute_paren_matches(
    bytes: &[u8],
    backticks: &HashMap<usize, Vec<usize>>,
) -> Vec<Option<usize>> {
    let len = bytes.len();
    let mut matches = vec![None; len];
    let mut stack: Vec<usize> = Vec::new();
    let mut cursors: HashMap<usize, usize> = HashMap::new();
    let mut i = 0usize;
    while i < len {
        if bytes[i] == b'\\' && i + 1 < len {
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            let start = i;
            while i < len && bytes[i] == b'`' {
                i += 1;
            }
            let run_len = i - start;
            if let Some(close) = next_backtick_after(backticks, &mut cursors, run_len, i) {
                i = close + run_len;
            }
            continue;
        }
        match bytes[i] {
            b'(' => stack.push(i),
            b')' => {
                if let Some(open) = stack.pop() {
                    matches[open] = Some(i);
                }
            }
            b'\n' => stack.clear(),
            _ => {}
        }
        i += 1;
    }
    matches
}

/// Scans `text` once in O(n) to find non-nested `[label](url)` spans outside
/// backtick code spans.
fn index_links(
    text: &str,
    backticks: &HashMap<usize, Vec<usize>>,
) -> HashMap<usize, (usize, usize)> {
    let mut map = HashMap::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let paren_matches = precompute_paren_matches(bytes, backticks);
    let mut cursors: HashMap<usize, usize> = HashMap::new();
    let mut i = 0usize;
    let mut open_bracket: Option<usize> = None;
    while i < len {
        if bytes[i] == b'\\' && i + 1 < len {
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            let start = i;
            while i < len && bytes[i] == b'`' {
                i += 1;
            }
            let run_len = i - start;
            if let Some(close) = next_backtick_after(backticks, &mut cursors, run_len, i) {
                i = close + run_len;
            }
            continue;
        }
        if bytes[i] == b'[' {
            open_bracket = Some(i);
            i += 1;
            continue;
        }
        if bytes[i] == b']'
            && let Some(start) = open_bracket.take()
            && i + 1 < len
            && bytes[i + 1] == b'('
            && let Some(close_paren) = paren_matches[i + 1]
        {
            map.insert(start, (i, close_paren));
            i = close_paren + 1;
            continue;
        }
        i += 1;
    }
    map
}

fn allowed_markdown_href(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let url = Url::parse(trimmed).ok()?;
    match url.scheme() {
        "http" | "https" if url.host_str().is_some() => Some(trimmed),
        "mailto" if !url.path().is_empty() => Some(trimmed),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drafts::body;

    #[test]
    fn converts_common_markdown_constructs() {
        let md = "\
# Quarterly Update

Hi **Alice** and *Bob*, see ~~old~~ [report](https://example.com/r?a=1&b=2) and `code_val`.

> Quoted line
> Second line

- First item
- Second item

1. Step one
2. Step two

| Name | Score |
| :--- | ---: |
| Alice | 98 |

---

```rust
let x = 1 < 2;
```";
        let html = markdown_to_html(md).expect("valid markdown");
        assert!(html.contains("<h1>Quarterly Update</h1>"), "{html}");
        assert!(
            html.contains("<strong>Alice</strong> and <em>Bob</em>, see <s>old</s> <a href=\"https://example.com/r?a=1&amp;b=2\">report</a> and <code>code_val</code>"),
            "{html}"
        );
        assert!(
            html.contains("<blockquote><p>Quoted line<br>Second line</p></blockquote>"),
            "{html}"
        );
        assert!(
            html.contains("<ul><li><p>First item</p></li><li><p>Second item</p></li></ul>"),
            "{html}"
        );
        assert!(
            html.contains("<ol><li><p>Step one</p></li><li><p>Step two</p></li></ol>"),
            "{html}"
        );
        assert!(
            html.contains("<table><thead><tr><th>Name</th><th data-align=\"right\">Score</th></tr></thead><tbody><tr><td>Alice</td><td data-align=\"right\">98</td></tr></tbody></table>"),
            "{html}"
        );
        assert!(html.contains("<hr>"), "{html}");
        assert!(
            html.contains("<pre><code>let x = 1 &lt; 2;</code></pre>"),
            "{html}"
        );

        // Must survive draft body normalization cleanly.
        let normalized = body::normalize(&html).expect("normalizes cleanly");
        assert!(normalized.html.contains("<h1>Quarterly Update</h1>"));
        assert!(normalized.html.contains("<table>"));
    }

    #[test]
    fn escapes_raw_html_and_rejects_unsafe_links() {
        let md = "<script>alert(1)</script> [click](javascript:alert(1)) <javascript:alert(1)> foo_bar_baz";
        let html = markdown_to_html(md).expect("valid markdown");
        assert!(!html.contains("<script>"), "{html}");
        assert!(!html.contains("<a "), "{html}");
        assert!(
            html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
            "{html}"
        );
        assert!(html.contains("foo_bar_baz"), "{html}");
    }

    #[test]
    fn handles_adversarial_unclosed_delimiters_in_linear_time() {
        let md = "*a ".repeat(20_000) + &"` ".repeat(20_000) + &"[a".repeat(20_000);
        let html = markdown_to_html(&md).expect("linear time");
        assert!(!html.is_empty());

        // Regression for P1-1: 200 KB of repeated unbalanced `[a](` on one line
        // must complete in linear time (milliseconds, never quadratic seconds).
        let unbalanced_links = "[a](".repeat(50_000);
        let started = std::time::Instant::now();
        let html = markdown_to_html(&unbalanced_links).expect("linear time on unbalanced links");
        assert!(!html.is_empty());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "markdown_to_html took {:?} on 200 KB unbalanced link openers",
            started.elapsed()
        );
    }

    #[test]
    fn rejects_oversized_or_nul_input_with_body_markdown_field() {
        let err = markdown_to_html("hello\0world").unwrap_err();
        assert_eq!(err.field.as_deref(), Some("bodyMarkdown"));

        let huge = "a".repeat(MAX_MARKDOWN_BYTES + 1);
        let err = markdown_to_html(&huge).unwrap_err();
        assert_eq!(err.field.as_deref(), Some("bodyMarkdown"));
    }
}
