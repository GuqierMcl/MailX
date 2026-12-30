//! Display-time folding of the quoted earlier message at the end of a reply.
//!
//! This runs on an already sanitized fragment, only when a reader document is
//! served. It never touches stored bodies, search text or reply/forward drafts.
//! The inserted `<details>`/`<summary>` are host-generated and the label comes
//! from MailX's own localization, never from the message. Recognition is best
//! effort: anything unrecognized, or any doubt, returns the input unchanged.
//!
//! Safety rules for the single folded region: it must be trailing (nothing
//! meaningful after it), something must remain visible before it, it must not
//! be a forwarded message, and no other quote block may sit outside it (that is
//! an interleaved reply).
use std::collections::HashSet;

use ego_tree::{NodeId, NodeRef};
use html5ever::QualName;
use scraper::{
    Html, Node,
    node::{Element, Text},
};

const MAX_INPUT_BYTES: usize = 2 * 1024 * 1024;
/// Candidate validations per message; each one is linear in the document.
const MAX_TRIES: usize = 48;
const HEAD_CHARS: usize = 300;
const LINE_LIMIT: usize = 2000;
const MAX_ATTRIBUTION_CHARS: usize = 300;
const FOLDED_QUOTE_MARK: &str = "data-mailx-folded-quote";

type Ref<'a> = NodeRef<'a, Node>;

/// Fold the trailing quoted message of `html` behind a native `<details>`.
/// Returns the input unchanged when nothing is recognized, it is too large, or
/// folding fails: folding is an add-on and must never cost the body.
pub fn fold_quotes(html: &str, label: &str) -> String {
    crate::diagnostics::addon(|| fold(html, label, false).0, || html.to_owned())
}

/// Fold the trailing quoted message behind a marked `<details class="mailx-quote">`
/// so downstream add-ons (translation segment alignment, L1 action-item skipping)
/// can identify the quoted region before [`unwrap_folded_quotes`] removes the
/// host wrapper when quote folding is disabled by user preference.
pub fn fold_quotes_for_unwrap(html: &str, label: &str) -> (String, bool) {
    crate::diagnostics::addon(|| fold(html, label, true), || (html.to_owned(), false))
}

/// Remove host-inserted `<details class="mailx-quote" data-mailx-folded-quote>`
/// wrappers created by [`fold_quotes_for_unwrap`], dropping their host `<summary>`
/// and hoisting their child nodes in place. Any sender-authored `<details>`
/// elements without the stripped-at-sanitization marker remain untouched.
pub fn unwrap_folded_quotes(html: &str) -> String {
    crate::diagnostics::addon(|| unwrap_marked(html), || html.to_owned())
}

fn fold(html: &str, label: &str, mark_for_unwrap: bool) -> (String, bool) {
    if label.is_empty() || html.len() > MAX_INPUT_BYTES || html.trim().is_empty() {
        return (html.to_owned(), false);
    }
    let mut document = Html::parse_fragment(html);
    let Some(region) = find(&document) else {
        return (html.to_owned(), false);
    };
    apply(&mut document, region, label, mark_for_unwrap);
    (document.root_element().inner_html(), true)
}

fn unwrap_marked(html: &str) -> String {
    if !html.contains(FOLDED_QUOTE_MARK) {
        return html.to_owned();
    }
    let mut document = Html::parse_fragment(html);
    let marked_ids: Vec<NodeId> = document
        .root_element()
        .descendants()
        .filter(|node| {
            node.value().as_element().is_some_and(|el| {
                el.name() == "details"
                    && el.classes().any(|class| class == "mailx-quote")
                    && el.attr(FOLDED_QUOTE_MARK).is_some()
            })
        })
        .map(|node| node.id())
        .collect();
    if marked_ids.is_empty() {
        return html.to_owned();
    }
    for details_id in marked_ids {
        let Some(details_ref) = document.tree.get(details_id) else {
            continue;
        };
        if details_ref.parent().is_none() {
            continue;
        }
        let mut drop_first_summary = true;
        let mut children_to_hoist = Vec::new();
        for child in details_ref.children() {
            if drop_first_summary
                && child
                    .value()
                    .as_element()
                    .is_some_and(|el| el.name() == "summary")
            {
                drop_first_summary = false;
                continue;
            }
            children_to_hoist.push(child.id());
        }
        for child_id in children_to_hoist {
            if let Some(mut child_mut) = document.tree.get_mut(child_id) {
                child_mut.detach();
            }
            if let Some(mut details_mut) = document.tree.get_mut(details_id) {
                details_mut.insert_id_before(child_id);
            }
        }
        if let Some(mut details_mut) = document.tree.get_mut(details_id) {
            details_mut.detach();
        }
    }
    document.root_element().inner_html()
}

/// Sibling run `first..=last` under one parent. When `split` is non-zero the
/// run starts inside the text node `first`, at that byte offset.
#[derive(Clone, Copy)]
struct Region {
    first: NodeId,
    split: usize,
    last: NodeId,
    /// True when the candidate came from an explicit quote container, separator,
    /// header block, or attributed quote rather than a bare `<blockquote>`.
    explicit: bool,
}

const KNOWN_QUOTE_CLASSES: [&str; 14] = [
    "gmail_quote",
    "gmail_extra",
    "yahoo_quoted",
    // Unverified against real messages: documented by the vendors' markup.
    "protonmail_quote",
    "tutanota_quote",
    "zmail_extra",
    "foxmail_quote",
    "alimail_quote",
    "alimail-quote",
    "lark-mail-quote",
    "feishu-quote",
    "ntes-mailmaster-quote",
    "zoho_quote",
    "zm_quote",
];

const KNOWN_QUOTE_IDS: [&str; 8] = [
    "divRplyFwdMsg",
    "oriMsgHtmlSeperator",
    "ms-outlook-mobile-body-separator-line",
    "isReplyContent",
    "reply139content",
    "origbody",
    "alimail_quote",
    "mailmaster-quote",
];

fn find(document: &Html) -> Option<Region> {
    let mut budget = MAX_TRIES;
    let layers: [fn(&Html) -> Vec<Region>; 3] = [known_containers, quote_blocks, separators];
    for layer in layers {
        for region in layer(document) {
            if budget == 0 {
                return None;
            }
            budget -= 1;
            if valid(document, region) {
                return Some(region);
            }
        }
    }
    None
}

// ---------------------------------------------------------------- candidates

fn to_end(node: Ref) -> Option<Region> {
    Some(Region {
        first: node.id(),
        split: 0,
        last: node.parent()?.last_child()?.id(),
        explicit: true,
    })
}

fn single(node: Ref, explicit: bool) -> Region {
    Region {
        first: node.id(),
        split: 0,
        last: node.id(),
        explicit,
    }
}

/// Layer 1: containers whose class or id survives sanitization. Document order
/// puts the outermost first, so nested duplicates (`blockquote.gmail_quote`
/// inside `div.gmail_quote`) are only tried if the outer one is rejected.
fn known_containers(document: &Html) -> Vec<Region> {
    let mut out = Vec::new();
    for node in document.root_element().descendants() {
        let Some(element) = node.value().as_element() else {
            continue;
        };
        let by_class = KNOWN_QUOTE_CLASSES
            .iter()
            .any(|class| element.classes().any(|have| have == *class));
        if element.name() == "blockquote"
            && element
                .attr("type")
                .is_some_and(|kind| kind.eq_ignore_ascii_case("cite"))
        {
            // Apple Mail and Thunderbird, with an optional `moz-cite-prefix`.
            out.push(extend_back_over_rules(
                document,
                with_attribution(node, true),
            ));
        } else if by_class {
            out.push(extend_back_over_rules(
                document,
                with_attribution(node, true),
            ));
        } else {
            match element.id().unwrap_or_default() {
                // Outlook on the web / mobile: separator and every following sibling.
                "divRplyFwdMsg"
                | "oriMsgHtmlSeperator"
                | "ms-outlook-mobile-body-separator-line" => {
                    out.extend(to_end(node).map(|region| extend_back_over_rules(document, region)))
                }
                // NetEase / 139 / Alimail / generic: element is the quote, possibly preceded by an attribution line.
                "isReplyContent" | "reply139content" | "origbody" | "alimail_quote"
                | "mailmaster-quote" => out.push(extend_back_over_rules(
                    document,
                    with_attribution(node, true),
                )),
                // `#mailcontent` is deliberately not recognized: without
                // context it is too generic to treat as a quote.
                _ => {}
            }
        }
    }
    out
}

/// Layers 2 and 4: any blockquote (with optional attribution) or left-bordered
/// quote `<div>` that carries an explicit attribution line. Document order
/// tries the outermost candidate first.
fn quote_blocks(document: &Html) -> Vec<Region> {
    let mut out = Vec::new();
    for node in document.root_element().descendants() {
        let Some(element) = node.value().as_element() else {
            continue;
        };
        if element.name() == "blockquote" {
            let (region, has_attr) = with_attribution_flag(node);
            let region = Region {
                explicit: has_attr,
                ..region
            };
            out.push(extend_back_over_rules(document, region));
        } else if element.name() == "div" && has_visible_border_left(element) {
            let (region, has_attr) = with_attribution_flag(node);
            if has_attr {
                out.push(extend_back_over_rules(
                    document,
                    Region {
                        explicit: true,
                        ..region
                    },
                ));
            } else if first_line_is_attribution(node) {
                out.push(extend_back_over_rules(document, single(node, true)));
            }
        }
    }
    out
}

fn with_attribution(node: Ref, explicit: bool) -> Region {
    let (mut region, has_attr) = with_attribution_flag(node);
    region.explicit = explicit || has_attr;
    region
}

fn with_attribution_flag(node: Ref) -> (Region, bool) {
    let mut region = single(node, false);
    if let Some((first, split)) = attribution_before(node) {
        region.first = first;
        region.split = split;
        (region, true)
    } else {
        (region, false)
    }
}

fn has_visible_border_left(element: &Element) -> bool {
    let Some(style) = element.attr("style") else {
        return false;
    };
    let mut shorthand_visible: Option<bool> = None;
    let mut width_nonzero: Option<bool> = None;
    let mut style_visible: Option<bool> = None;
    for decl in style.split(';') {
        let Some((prop, raw_val)) = decl.split_once(':') else {
            continue;
        };
        let prop = prop.trim().to_ascii_lowercase();
        let val = raw_val
            .split('!')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if val.is_empty() {
            continue;
        }
        match prop.as_str() {
            "border-left" => {
                let hidden = val.split_ascii_whitespace().any(|tok| {
                    matches!(
                        tok,
                        "none" | "hidden" | "0" | "0px" | "0pt" | "0em" | "0rem"
                    )
                });
                shorthand_visible = Some(!hidden);
            }
            "border-left-width" => {
                width_nonzero = Some(!matches!(
                    val.as_str(),
                    "0" | "0px" | "0pt" | "0em" | "0rem" | "none"
                ));
            }
            "border-left-style" => {
                style_visible = Some(!matches!(val.as_str(), "none" | "hidden"));
            }
            _ => {}
        }
    }
    if style_visible == Some(false) || width_nonzero == Some(false) {
        return false;
    }
    shorthand_visible == Some(true)
        || (style_visible == Some(true) && width_nonzero != Some(false))
        || (width_nonzero == Some(true) && style_visible != Some(false))
}

fn first_line_is_attribution(node: Ref) -> bool {
    lines_of(node, is_pre(node))
        .first()
        .is_some_and(|line| is_attribution(&line.text))
}

/// The attribution directly before `node`, ignoring blank nodes and `<br>`.
fn attribution_before(node: Ref) -> Option<(NodeId, usize)> {
    let mut previous = node.prev_sibling();
    while let Some(candidate) = previous {
        if is_blank(candidate) {
            previous = candidate.prev_sibling();
            continue;
        }
        return match candidate.value() {
            Node::Element(element) => (element.classes().any(|c| c == "moz-cite-prefix")
                || is_attribution(&flat_text(candidate, MAX_ATTRIBUTION_CHARS + 100)))
            .then_some((candidate.id(), 0)),
            Node::Text(text) => text_attribution(&text.text).map(|at| (candidate.id(), at)),
            _ => None,
        };
    }
    None
}

/// Plain-text mails put the attribution in the same text node as the reply:
/// find it among the last three lines (wrapped attributions).
fn text_attribution(text: &str) -> Option<usize> {
    let trimmed = text.trim_end_matches(is_space);
    let mut starts = vec![0];
    starts.extend(trimmed.match_indices('\n').map(|(at, _)| at + 1));
    starts
        .into_iter()
        .rev()
        .take(3)
        .find(|&start| is_attribution(&trimmed[start..]))
}

/// Layer 3: separator lines and header blocks, found on the flattened lines of
/// every flow container, then extended or climbed to a wrapper.
fn separators(document: &Html) -> Vec<Region> {
    let mut out = Vec::new();
    for parent in document.root_element().descendants() {
        if !parent.value().is_element() {
            continue;
        }
        let lines = lines_of(parent, is_pre(parent));
        let labels: Vec<Option<Label>> = lines.iter().map(|line| label(&line.text)).collect();
        for (index, line) in lines.iter().enumerate() {
            let hit = if is_separator(&line.text) {
                true
            } else if is_core_label(labels[index])
                && (index == 0 || !is_core_label(labels[index - 1]))
            {
                header_run(&labels[index..])
            } else {
                false
            };
            if !hit {
                continue;
            }
            let Some(last) = parent.last_child() else {
                continue;
            };
            let region = Region {
                first: line.first,
                split: line.offset,
                last: last.id(),
                explicit: true,
            };
            push_with_wrappers(document, region, &mut out);
        }
    }
    out
}

/// The region itself, then up to three wrapper levels when the region starts at
/// the first meaningful child of its parent (Outlook's `border-top` header
/// wrapper, Foxmail header divs): the quoted body follows the wrapper.
fn push_with_wrappers(document: &Html, region: Region, out: &mut Vec<Region>) {
    let allowed = |region: &Region| {
        document
            .tree
            .get(region.first)
            .and_then(|node| node.parent())
            .and_then(|parent| parent.value().as_element())
            .is_some_and(|element| allowed_parent(element.name()))
    };
    let mut region = extend_back_over_rules(document, region);
    if allowed(&region) {
        out.push(region);
    }
    for _ in 0..3 {
        let Some(first) = document.tree.get(region.first) else {
            return;
        };
        if region.split != 0 && !is_text_prefix_blank(first, region.split) {
            return;
        }
        if !first.prev_siblings().all(is_blank) {
            return;
        }
        let Some(parent) = first.parent() else { return };
        if parent.id() == document.root_element().id() {
            return;
        }
        let Some(next) = to_end(parent) else { return };
        region = extend_back_over_rules(document, next);
        if allowed(&region) {
            out.push(region);
        }
    }
}

fn is_text_prefix_blank(node: Ref, split: usize) -> bool {
    node.value().as_text().is_some_and(|text| {
        text.text
            .get(..split)
            .is_some_and(|p| p.chars().all(is_space))
    })
}

/// Include a directly preceding `<hr>`, Outlook's `#appendonsend` marker, or a
/// pure horizontal-rule text divider (such as Alimail's `--------` line).
fn extend_back_over_rules(document: &Html, mut region: Region) -> Region {
    if region.split != 0 {
        return region;
    }
    let Some(mut node) = document.tree.get(region.first) else {
        return region;
    };
    while let Some(previous) = node.prev_sibling() {
        let marker = previous.value().as_element().is_some_and(|element| {
            element.name() == "hr"
                || element.id() == Some("appendonsend")
                || is_pure_rule_node(previous)
        });
        if marker {
            region.first = previous.id();
            node = previous;
        } else if is_blank(previous) {
            node = previous;
        } else {
            break;
        }
    }
    // Blank nodes skipped above only matter if a marker was found after them.
    region
}

fn is_pure_rule_node(node: Ref) -> bool {
    if node.value().as_element().is_none() {
        return false;
    }
    let mut count = 0usize;
    for descendant in node.descendants() {
        match descendant.value() {
            Node::Text(text) => {
                if descendant.parent().is_some_and(|p| is_named(p, "style")) {
                    continue;
                }
                for ch in text.text.chars() {
                    if is_space(ch) {
                        continue;
                    }
                    if !matches!(ch, '-' | '—' | '–' | '_' | '=') {
                        return false;
                    }
                    count += 1;
                    if count > 2048 {
                        return false;
                    }
                }
            }
            Node::Element(element) => {
                if matches!(
                    element.name(),
                    "img"
                        | "video"
                        | "audio"
                        | "canvas"
                        | "svg"
                        | "object"
                        | "embed"
                        | "iframe"
                        | "input"
                ) {
                    return false;
                }
            }
            _ => {}
        }
    }
    count >= 8
}

fn is_core_label(label: Option<Label>) -> bool {
    matches!(
        label,
        Some(
            Label::From
                | Label::Date
                | Label::To
                | Label::Cc
                | Label::Subject
                | Label::SubjectForward
        )
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Label {
    From,
    Date,
    To,
    Cc,
    Subject,
    SubjectForward,
    Meta,
}

fn label(line: &str) -> Option<Label> {
    let line = line.trim_start();
    let end = line.find([':', '：'])?;
    if end > 48 {
        return None;
    }
    let raw_name = line[..end]
        .trim()
        .trim_start_matches(['*', '>', '|'])
        .trim()
        .to_lowercase();
    let name: String = if !raw_name.is_ascii() {
        raw_name.chars().filter(|c| !is_space(*c)).collect()
    } else {
        raw_name
    };
    let value = line[end..]
        .trim_start_matches([':', '：'])
        .trim_start()
        .to_lowercase();
    Some(match name.as_str() {
        "from" | "发件人" | "發件人" | "寄件者" | "寄件人" => Label::From,
        "sent" | "date" | "time" | "发送时间" | "發送時間" | "发送日期" | "發送日期"
        | "发件时间" | "發件時間" | "时间" | "時間" | "日期" | "寄件日期" | "寄件時間" => {
            Label::Date
        }
        "to" | "收件人" | "收件者" => Label::To,
        "cc" | "bcc" | "抄送" | "抄送人" | "副本" | "密送" => Label::Cc,
        "reply-to" | "回复" | "回覆" | "importance" | "重要性" | "priority" | "优先级"
        | "優先級" => Label::Meta,
        "subject" | "主题" | "主題" | "主旨" => {
            if [
                "fw:",
                "fwd:",
                "fw：",
                "fwd：",
                "转发:",
                "转发：",
                "转:",
                "转：",
                "轉發:",
                "轉發：",
                "轉寄:",
                "轉寄：",
            ]
            .iter()
            .any(|prefix| value.starts_with(prefix))
            {
                Label::SubjectForward
            } else {
                Label::Subject
            }
        }
        _ => return None,
    })
}

/// At least two distinct core labels, including a sender or a subject, starting
/// on a core label (never on `Label::Meta`), and not the header of a forwarded
/// message.
fn header_run(labels: &[Option<Label>]) -> bool {
    if !is_core_label(labels.first().copied().flatten()) {
        return false;
    }
    let run: Vec<Label> = labels.iter().map_while(|label| *label).collect();
    if run.contains(&Label::SubjectForward) {
        return false;
    }
    let distinct: HashSet<Label> = run
        .iter()
        .copied()
        .filter(|label| *label != Label::Meta)
        .collect();
    distinct.len() >= 2 && (distinct.contains(&Label::From) || distinct.contains(&Label::Subject))
}

struct Line {
    text: String,
    first: NodeId,
    offset: usize,
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "div"
            | "p"
            | "table"
            | "tbody"
            | "thead"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
            | "ul"
            | "ol"
            | "li"
            | "dl"
            | "dt"
            | "dd"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "blockquote"
            | "pre"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "main"
            | "center"
            | "address"
            | "hr"
            | "details"
    )
}

fn is_pre(node: Ref) -> bool {
    std::iter::once(node).chain(node.ancestors()).any(|n| {
        n.value()
            .as_element()
            .and_then(|e| e.attr("style"))
            .is_some_and(|style| {
                let style = style.to_ascii_lowercase();
                style.contains("white-space") && style.contains("pre")
            })
    })
}

/// Lines of one parent: `<br>`, block children and (when `pre`) newlines break
/// lines. A block child is one line of its flattened text, so nested blocks are
/// examined when their own turn comes as a parent.
fn lines_of(parent: Ref, pre: bool) -> Vec<Line> {
    let mut out = Vec::new();
    let mut current: Option<Line> = None;
    let flush = |current: &mut Option<Line>, out: &mut Vec<Line>| {
        if let Some(line) = current.take() {
            out.push(line);
        }
    };
    for child in parent.children() {
        match child.value() {
            Node::Text(text) => {
                let text: &str = &text.text;
                let segments: Vec<(usize, &str)> = if pre {
                    let mut at = 0;
                    text.split('\n')
                        .map(|segment| {
                            let start = at;
                            at += segment.len() + 1;
                            (start, segment)
                        })
                        .collect()
                } else {
                    vec![(0, text)]
                };
                for (index, (offset, segment)) in segments.into_iter().enumerate() {
                    if index > 0 {
                        flush(&mut current, &mut out);
                    }
                    if segment.chars().all(is_space) {
                        continue;
                    }
                    match &mut current {
                        Some(line) => {
                            if line.text.len() < LINE_LIMIT {
                                line.text.push(' ');
                                line.text.push_str(segment.trim());
                            }
                        }
                        None => {
                            current = Some(Line {
                                text: segment.trim().to_owned(),
                                first: child.id(),
                                offset,
                            })
                        }
                    }
                }
            }
            Node::Element(element) => {
                let name = element.name();
                if name == "style" {
                    continue;
                }
                if name == "br" {
                    flush(&mut current, &mut out);
                    continue;
                }
                let block = is_block(name);
                if block {
                    flush(&mut current, &mut out);
                }
                let text = flat_text(child, LINE_LIMIT);
                if text.is_empty() {
                    continue;
                }
                match (&mut current, block) {
                    (Some(line), false) => {
                        if line.text.len() < LINE_LIMIT {
                            line.text.push(' ');
                            line.text.push_str(&text);
                        }
                    }
                    (_, false) => {
                        current = Some(Line {
                            text,
                            first: child.id(),
                            offset: 0,
                        })
                    }
                    (_, true) => out.push(Line {
                        text,
                        first: child.id(),
                        offset: 0,
                    }),
                }
            }
            _ => {}
        }
    }
    flush(&mut current, &mut out);
    out
}

/// `-----Original Message-----`, `------ 原始邮件 ------`, `--- Original ---` and
/// a few other languages. Needs at least three decoration characters so a
/// sentence that merely says "original" is never a separator.
fn is_separator(line: &str) -> bool {
    let line = normalize(line).to_lowercase();
    let decoration = |c: char| matches!(c, '-' | '—' | '–' | '_' | '=' | '*' | '~' | '·' | '•');
    let marks = line.chars().filter(|c| decoration(*c)).count();
    let core = line.trim_matches(|c: char| decoration(c) || c == ' ');
    marks >= 3
        && matches!(
            core,
            "original message"
                | "original"
                | "original mail"
                | "original email"
                | "original e-mail"
                | "reply message"
                | "原始邮件"
                | "原始郵件"
                | "原邮件"
                | "原郵件"
                | "原始信息"
                | "原始消息"
                | "原始訊息"
                | "回复邮件"
                | "回覆郵件"
                | "ursprüngliche nachricht"
                | "message d'origine"
                | "mensaje original"
                | "元のメッセージ"
        )
}

/// "On … wrote:", "… 写道：", "Am … schrieb …:", "Le … a écrit :", "El …
/// escribió:". Short, ends with a colon, and has no sentence punctuation, so
/// text the user wrote on the same line is never taken for an attribution.
fn is_attribution(text: &str) -> bool {
    let text = normalize(text);
    if text.is_empty() || text.chars().count() > MAX_ATTRIBUTION_CHARS {
        return false;
    }
    if !text.ends_with([':', '：']) || text.contains(['。', '！', '？', '!', '?']) {
        return false;
    }
    let lower = text.to_lowercase();
    let core = lower.trim_end_matches([':', '：', ' ']);
    let starts = |prefix: &str| core.starts_with(prefix);
    let contact = core.contains(['@', '<', '＜']);
    if core.ends_with("wrote") {
        return starts("on ") || (contact && core.chars().count() <= 160 && !core.contains(". "));
    }
    if core.ends_with("写道")
        || core.ends_with("写到")
        || core.ends_with("寫道")
        || core.ends_with("寫到")
    {
        return starts("在")
            || starts("on ")
            || core.chars().next().is_some_and(|c| c.is_ascii_digit())
            || contact;
    }
    if starts("am ") && core.contains(" schrieb ") {
        return true;
    }
    if starts("le ") && core.ends_with("a écrit") {
        return true;
    }
    if starts("el ") && core.ends_with("escribió") {
        return true;
    }
    core.ends_with("書きました") && core.chars().count() <= 160
}

// ---------------------------------------------------------------- validation

fn allowed_parent(name: &str) -> bool {
    // Flow containers only: never inside tables, lists, paragraphs or headings,
    // where a block `<details>` would change the structure.
    matches!(
        name,
        "html"
            | "div"
            | "td"
            | "th"
            | "section"
            | "main"
            | "article"
            | "blockquote"
            | "li"
            | "center"
            | "font"
    )
}

fn valid(document: &Html, region: Region) -> bool {
    let tree = &document.tree;
    let Some(first) = tree.get(region.first) else {
        return false;
    };
    let Some(parent) = first.parent() else {
        return false;
    };
    if !parent
        .value()
        .as_element()
        .is_some_and(|element| allowed_parent(element.name()))
    {
        return false;
    }
    // Sibling run first..=last.
    let mut tops = vec![first];
    while tops.last().map(|n| n.id()) != Some(region.last) {
        match tops.last().and_then(|n| n.next_sibling()) {
            Some(next) => tops.push(next),
            None => return false,
        }
    }
    let inside: HashSet<NodeId> = tops
        .iter()
        .flat_map(|top| top.descendants().map(|n| n.id()))
        .collect();
    let ancestors: HashSet<NodeId> = first.ancestors().map(|n| n.id()).collect();
    // Never fold a forwarded message, nor an empty region.
    if inside.iter().any(|id| {
        tree.get(*id)
            .and_then(|n| n.value().as_element())
            .is_some_and(|e| e.id() == Some("isForwardContent"))
    }) {
        return false;
    }
    let head = region_head(&tops, region.split);
    if head.trim().is_empty() && !tops.iter().any(|top| has_image(*top)) {
        return false;
    }
    // Trailing only: everything after the region, up to the root, is blank
    // (ignoring invisible / 1x1 tracking pixels appended at the end of `<body>`).
    let mut node = tree.get(region.last).unwrap();
    loop {
        if !node.next_siblings().all(is_trailing_blank) {
            return false;
        }
        match node.parent() {
            Some(up) => node = up,
            None => break,
        }
    }
    // What stays visible, and any other quote outside the region.
    let mut has_content = false;
    let mut before = String::new();
    for node in document.root_element().descendants() {
        let id = node.id();
        match node.value() {
            Node::Text(text) => {
                if node.parent().is_some_and(|p| is_named(p, "style")) {
                    continue;
                }
                let visible: &str = if id == region.first && region.split > 0 {
                    text.text.get(..region.split).unwrap_or("")
                } else if inside.contains(&id) {
                    continue;
                } else {
                    &text.text
                };
                if visible.chars().any(|c| !is_space(c)) {
                    has_content = true;
                }
                before.push_str(visible);
                before.push(' ');
            }
            Node::Element(element) => {
                if inside.contains(&id) {
                    continue;
                }
                if element.name() == "img" && !is_tracking_pixel_img(element) {
                    has_content = true;
                } else if (element.name() == "blockquote"
                    && !is_blank(node)
                    && (!region.explicit
                        || ancestors.contains(&id)
                        || is_citation_blockquote(node, element, has_content)))
                    || (element.name() == "div"
                        && !is_blank(node)
                        && has_visible_border_left(element)
                        && (attribution_before(node).is_some() || first_line_is_attribution(node)))
                {
                    return false;
                }
            }
            _ => {}
        }
    }
    if !has_content {
        return false;
    }
    !is_forward(&before, &head)
}

fn is_citation_blockquote(node: Ref, element: &Element, has_visible_content_before: bool) -> bool {
    if !has_visible_content_before {
        return true;
    }
    if element
        .attr("type")
        .is_some_and(|kind| kind.eq_ignore_ascii_case("cite"))
    {
        return true;
    }
    if KNOWN_QUOTE_CLASSES
        .iter()
        .any(|class| element.classes().any(|have| have == *class))
    {
        return true;
    }
    if element.id().is_some_and(|id| KNOWN_QUOTE_IDS.contains(&id)) {
        return true;
    }
    attribution_before(node).is_some()
}

fn is_named(node: Ref, name: &str) -> bool {
    node.value().as_element().is_some_and(|e| e.name() == name)
}

fn has_image(node: Ref) -> bool {
    node.descendants().any(|n| is_named(n, "img"))
}

/// Visible text at the start of the region (lowercase, collapsed).
fn region_head(tops: &[Ref], split: usize) -> String {
    let mut out = String::new();
    for (index, top) in tops.iter().enumerate() {
        if out.chars().count() >= HEAD_CHARS {
            break;
        }
        out.push(' ');
        match top.value() {
            Node::Text(text) => out.push_str(
                text.text
                    .get(if index == 0 { split } else { 0 }..)
                    .unwrap_or(""),
            ),
            _ => out.push_str(&flat_text(*top, HEAD_CHARS)),
        }
    }
    normalize(&out).to_lowercase()
}

fn is_forward(before: &str, head: &str) -> bool {
    const MARKERS: [&str; 8] = [
        "forwarded message",
        "begin forwarded",
        "转发邮件信息",
        "轉發郵件信息",
        "转发的邮件",
        "已转发的邮件",
        "轉寄的郵件",
        "開始轉寄",
    ];
    let before = normalize(before).to_lowercase();
    let tail: String = {
        let mut chars: Vec<char> = before.chars().rev().take(200).collect();
        chars.reverse();
        chars.into_iter().collect()
    };
    let head: String = head.chars().take(HEAD_CHARS).collect();
    MARKERS
        .iter()
        .any(|marker| tail.contains(marker) || head.contains(marker))
        || has_decorated_forward_banner(&tail)
        || has_decorated_forward_banner(&head)
}

fn has_decorated_forward_banner(text: &str) -> bool {
    const KEYWORDS: [&str; 6] = ["forwarded", "转发邮件", "已转发", "转发", "轉發", "轉寄"];
    let is_deco = |c: char| matches!(c, '-' | '—' | '–' | '_' | '=' | '*' | '~');
    for keyword in KEYWORDS {
        let mut search_from = 0;
        while let Some(rel) = text.get(search_from..).and_then(|s| s.find(keyword)) {
            let start = search_from + rel;
            let end = start + keyword.len();
            search_from = end;
            let left_trimmed = text[..start].trim_end_matches(is_space);
            let right_trimmed = text[end..].trim_start_matches(is_space);
            let left_decos = left_trimmed
                .chars()
                .rev()
                .take_while(|c| is_deco(*c))
                .count();
            let right_decos = right_trimmed.chars().take_while(|c| is_deco(*c)).count();
            if left_decos >= 3 || right_decos >= 3 {
                return true;
            }
        }
    }
    false
}

// ----------------------------------------------------------------- mutation

fn qual(name: &str) -> QualName {
    QualName::new(
        None,
        "http://www.w3.org/1999/xhtml".into(),
        name.to_owned().into(),
    )
}

fn apply(document: &mut Html, region: Region, label: &str, mark_for_unwrap: bool) {
    let tree = &mut document.tree;
    let mut first = region.first;
    let mut last = region.last;
    if region.split > 0 {
        let tail = match tree.get_mut(first).unwrap().value() {
            Node::Text(text) => {
                let full = text.text.to_string();
                let (head, tail) = full.split_at(region.split);
                text.text = head.to_owned().into();
                tail.to_owned()
            }
            _ => return,
        };
        let new = tree.orphan(Node::Text(Text { text: tail.into() })).id();
        tree.get_mut(first).unwrap().insert_id_after(new);
        if last == first {
            last = new;
        }
        first = new;
    }
    // Collect the run before moving anything.
    let mut run = vec![first];
    while *run.last().unwrap() != last {
        match tree
            .get(*run.last().unwrap())
            .and_then(|n| n.next_sibling())
        {
            Some(next) => run.push(next.id()),
            None => return,
        }
    }
    let mut details = Element::new(qual("details"), vec![]);
    details.attrs.push((
        QualName::new(None, "".into(), "class".into()),
        "mailx-quote".into(),
    ));
    if mark_for_unwrap {
        details.attrs.push((
            QualName::new(None, "".into(), FOLDED_QUOTE_MARK.into()),
            "1".into(),
        ));
    }
    let details = tree.orphan(Node::Element(details)).id();
    let summary = tree
        .orphan(Node::Element(Element::new(qual("summary"), vec![])))
        .id();
    tree.get_mut(summary).unwrap().append(Node::Text(Text {
        text: label.to_owned().into(),
    }));
    tree.get_mut(first).unwrap().insert_id_before(details);
    tree.get_mut(details).unwrap().append_id(summary);
    for id in run {
        tree.get_mut(details).unwrap().append_id(id);
    }
}

// ------------------------------------------------------------------- helpers

fn is_space(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}' | '\u{2060}' | '\u{00ad}'
        )
}

fn normalize(text: &str) -> String {
    text.split(is_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Text of a subtree, `<br>` and block boundaries as spaces, `style` skipped,
/// collapsed; stops once `limit` characters were gathered.
fn flat_text(node: Ref, limit: usize) -> String {
    let mut out = String::new();
    for descendant in node.descendants() {
        match descendant.value() {
            Node::Text(text) => {
                if descendant.parent().is_some_and(|p| is_named(p, "style")) {
                    continue;
                }
                out.push_str(&text.text);
            }
            Node::Element(element) if element.name() == "br" || is_block(element.name()) => {
                out.push(' ')
            }
            _ => {}
        }
        if out.len() >= limit {
            break;
        }
    }
    normalize(&out)
}

/// No visible text and no image anywhere in the subtree. Iterative, so hostile
/// nesting cannot overflow the stack.
fn is_blank(node: Ref) -> bool {
    node.descendants()
        .all(|descendant| match descendant.value() {
            Node::Text(text) => {
                descendant.parent().is_some_and(|p| is_named(p, "style"))
                    || text.text.chars().all(is_space)
            }
            Node::Element(element) => !matches!(
                element.name(),
                "img"
                    | "video"
                    | "audio"
                    | "canvas"
                    | "svg"
                    | "object"
                    | "embed"
                    | "iframe"
                    | "input"
            ),
            _ => true,
        })
}

/// Like [`is_blank`], but also treats invisible or `<= 2px` tracking-pixel
/// `<img>` elements (such as open-tracking pixels appended after the quote at
/// the end of `<body>`) as trailing-blank.
fn is_trailing_blank(node: Ref) -> bool {
    node.descendants()
        .all(|descendant| match descendant.value() {
            Node::Text(text) => {
                descendant.parent().is_some_and(|p| is_named(p, "style"))
                    || text.text.chars().all(is_space)
            }
            Node::Element(element) => match element.name() {
                "img" => is_tracking_pixel_img(element),
                "video" | "audio" | "canvas" | "svg" | "object" | "embed" | "iframe" | "input" => {
                    false
                }
                _ => true,
            },
            _ => true,
        })
}

fn is_tracking_pixel_img(element: &Element) -> bool {
    if element.name() != "img" {
        return false;
    }
    if element.attr("hidden").is_some() {
        return true;
    }
    let mut hidden = false;
    let mut style_width_raw: Option<String> = None;
    let mut style_height_raw: Option<String> = None;
    if let Some(style) = element.attr("style") {
        for decl in style.split(';') {
            let Some((prop, raw_val)) = decl.split_once(':') else {
                continue;
            };
            let prop = prop.trim().to_ascii_lowercase();
            let val = raw_val
                .split('!')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            match prop.as_str() {
                "display" if val == "none" => hidden = true,
                "visibility" if val == "hidden" || val == "collapse" => hidden = true,
                "opacity" if val.parse::<f32>().ok().is_some_and(|v| v <= 0.0) => hidden = true,
                "width" => style_width_raw = Some(val),
                "height" => style_height_raw = Some(val),
                _ => {}
            }
        }
    }
    if hidden {
        return true;
    }
    let parse_px = |raw: &str| -> Option<f32> {
        let trimmed = raw.trim().to_ascii_lowercase();
        let num = trimmed.strip_suffix("px").unwrap_or(&trimmed).trim();
        let value = num.parse::<f32>().ok()?;
        (value.is_finite() && value >= 0.0).then_some(value)
    };
    let is_positive_non_px = |raw: &str| -> bool {
        let trimmed = raw.trim().to_ascii_lowercase();
        let digits: String = trimmed
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let unit = trimmed[digits.len()..].trim();
        !unit.is_empty() && unit != "px" && digits.parse::<f32>().ok().is_some_and(|v| v > 0.0)
    };
    let attr_w_raw = element.attr("width").map(str::trim);
    let attr_h_raw = element.attr("height").map(str::trim);
    let style_w_auto = style_width_raw
        .as_deref()
        .is_none_or(|v| v.eq_ignore_ascii_case("auto"));
    let style_h_auto = style_height_raw
        .as_deref()
        .is_none_or(|v| v.eq_ignore_ascii_case("auto"));
    let eff_w = if !style_w_auto {
        style_width_raw.as_deref().and_then(parse_px)
    } else {
        attr_w_raw.and_then(parse_px)
    };
    let eff_h = if !style_h_auto {
        style_height_raw.as_deref().and_then(parse_px)
    } else {
        attr_h_raw.and_then(parse_px)
    };
    let has_nonzero_w = eff_w.is_some_and(|w| w > 2.0)
        || if !style_w_auto {
            style_width_raw.as_deref().is_some_and(is_positive_non_px)
        } else {
            attr_w_raw.is_some_and(is_positive_non_px)
        };
    let has_nonzero_h = eff_h.is_some_and(|h| h > 2.0)
        || if !style_h_auto {
            style_height_raw.as_deref().is_some_and(is_positive_non_px)
        } else {
            attr_h_raw.is_some_and(is_positive_non_px)
        };
    eff_w == Some(0.0)
        || eff_h == Some(0.0)
        || (eff_w.is_some_and(|w| w <= 2.0) && !has_nonzero_h)
        || (eff_h.is_some_and(|h| h <= 2.0) && !has_nonzero_w)
}

#[cfg(test)]
mod tests;
