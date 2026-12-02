//! The composer's HTML boundary is deliberately smaller than the mail reader's.
//! Only this module derives the plain-text body and adds outgoing email styles.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use ammonia::{Builder, UrlRelative};
use scraper::{ElementRef, Html, Node};
use url::Url;

use crate::SupportedLocale;
use crate::drafts::signatures::MAX_SIGNATURE_HTML_BYTES;
use crate::drafts::templates::MAX_TEMPLATE_HTML_BYTES;
use crate::drafts::types::DraftKind;
use crate::drafts::variables::{
    TemplateVariable, app_variable, clean_fallback, filled_value_of, is_filled_span, variable_of,
};
use crate::error::AppError;
use uuid::Uuid;

const MAX_HTML_BYTES: usize = 2 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = super::validate::MAX_BODY_BYTES;
const MAX_QUOTE_BYTES: usize = 512 * 1024;

const TAGS: &[&str] = &[
    "div",
    "p",
    "br",
    "strong",
    "b",
    "em",
    "i",
    "u",
    "s",
    "strike",
    "del",
    "a",
    "ul",
    "ol",
    "li",
    "blockquote",
    "h1",
    "h2",
    "h3",
    "span",
    "mark",
    "img",
];
const MAX_ALT_CHARS: usize = 256;
const MAX_IMAGE_EDGE: u32 = 10_000;
const DROP_CONTENT: &[&str] = &[
    "script", "style", "iframe", "object", "embed", "template", "svg", "math", "noscript", "head",
    "title",
];

// Storage contains palette names only. Email colors are fixed and independent
// of the editor's light/dark theme; arbitrary CSS never crosses this boundary.
const TEXT_COLORS: &[(&str, &str)] = &[
    ("gray", "#6b7280"),
    ("red", "#dc2626"),
    ("orange", "#ea580c"),
    ("yellow", "#ca8a04"),
    ("green", "#16a34a"),
    ("blue", "#2563eb"),
    ("purple", "#9333ea"),
    ("pink", "#db2777"),
];
const HIGHLIGHT_COLORS: &[(&str, &str)] = &[
    ("gray", "#e5e7eb"),
    ("red", "#fecaca"),
    ("yellow", "#fef08a"),
    ("green", "#bbf7d0"),
    ("blue", "#bfdbfe"),
];

fn palette_color<'a>(palette: &'a [(&str, &str)], name: &str) -> Option<&'a str> {
    palette
        .iter()
        .find_map(|(key, color)| (*key == name).then_some(*color))
}

fn alignment(value: &str) -> Option<&str> {
    matches!(value, "center" | "right").then_some(value)
}

/// Validates the `data-mailx-signature` attribute on a signature block `<div>`.
/// Accepts either an empty string (anonymous/custom signature block) or a valid UUID.
fn signature_id_attr(value: &str) -> Option<Cow<'_, str>> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Some(Cow::Borrowed(""));
    }
    Uuid::parse_str(trimmed)
        .ok()
        .map(|id| Cow::Owned(id.to_string()))
}

/// Returns the Content-ID (without angle brackets) when `src` is a `cid:`
/// reference in the exact format core generates: 32 lowercase hex digits, `@`,
/// then a domain. Anything else, including other `cid:` shapes, is rejected.
pub(crate) fn cid_of(src: &str) -> Option<&str> {
    let id = src.strip_prefix("cid:")?;
    let (local, domain) = id.split_once('@')?;
    let domain_ok = !domain.is_empty()
        && domain.len() <= 253
        && domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    (local.len() == 32
        && local
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && domain_ok)
        .then_some(id)
}

fn image_alt(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_ALT_CHARS)
        .collect()
}

fn image_edge(value: &str) -> Option<u32> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=MAX_IMAGE_EDGE).contains(n))
}

/// Content-IDs referenced by `<img src="cid:…">` in already normalized
/// draft HTML, in order of first appearance and without duplicates.
pub(crate) fn referenced_cids(html: &str) -> Vec<String> {
    referenced_cids_filtered(html, false)
}

/// Content-IDs referenced outside `<div data-mailx-signature>` blocks.
pub(crate) fn referenced_cids_outside_signature(html: &str) -> Vec<String> {
    referenced_cids_filtered(html, true)
}

fn is_signature_div(element: ElementRef<'_>) -> bool {
    element.value().name() == "div" && element.value().attr("data-mailx-signature").is_some()
}

fn inside_signature(element: ElementRef<'_>) -> bool {
    let mut current = element.parent();
    while let Some(node) = current {
        if let Some(el) = ElementRef::wrap(node)
            && is_signature_div(el)
        {
            return true;
        }
        current = node.parent();
    }
    false
}

fn referenced_cids_filtered(html: &str, exclude_signature: bool) -> Vec<String> {
    let document = Html::parse_fragment(html);
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for node in document.tree.nodes() {
        let Some(element) = ElementRef::wrap(node) else {
            continue;
        };
        if element.value().name() != "img" {
            continue;
        }
        if exclude_signature && inside_signature(element) {
            continue;
        }
        if let Some(cid) = element.value().attr("src").and_then(cid_of)
            && seen.insert(cid)
        {
            found.push(cid.to_owned());
        }
    }
    found
}

/// Plain text of the draft excluding `<div data-mailx-signature>` blocks,
/// used to decide whether a draft is still blank.
pub(crate) fn body_text_without_signature(html: &str) -> String {
    let stripped = strip_signature_blocks(html);
    let document = Html::parse_fragment(&stripped);
    plain_text(&document, &|_| None).unwrap_or_default()
}

fn strip_signature_blocks(html: &str) -> String {
    let document = Html::parse_fragment(html);
    let mut out = String::new();
    for child in top_level_nodes(&document) {
        if let Some(el) = ElementRef::wrap(child)
            && is_signature_div(el)
        {
            continue;
        }
        out.push_str(&serialize_subtree(child));
    }
    out
}

fn top_level_nodes(document: &Html) -> Vec<ego_tree::NodeRef<'_, Node>> {
    let root = document.tree.root();
    // Html::parse_fragment wraps content in an implicit <html> element.
    for child in root.children() {
        if let Some(el) = ElementRef::wrap(child)
            && el.value().name() == "html"
        {
            return child.children().collect();
        }
    }
    root.children().collect()
}

fn serialize_subtree(node: ego_tree::NodeRef<'_, Node>) -> String {
    if let Some(el) = ElementRef::wrap(node) {
        el.html()
    } else if let Node::Text(text) = node.value() {
        let mut escaped = String::new();
        escape_into(&text.text, &mut escaped, usize::MAX);
        escaped
    } else {
        String::new()
    }
}

/// Rewrites `<img src="cid:OLD">` to `<img src="cid:NEW">` according to `mapping`.
pub(crate) fn rewrite_cids(html: &str, mapping: &HashMap<String, String>) -> String {
    if mapping.is_empty() {
        return html.to_owned();
    }
    let mut result = html.to_owned();
    for (old_cid, new_cid) in mapping {
        let from = format!("src=\"cid:{old_cid}\"");
        let to = format!("src=\"cid:{new_cid}\"");
        result = result.replace(&from, &to);
    }
    result
}

/// Wraps normalized signature HTML in a controlled signature block container.
pub(crate) fn signature_block_html(signature_id: &str, sig_body_html: &str) -> String {
    let trimmed = sig_body_html.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    format!("<div data-mailx-signature=\"{signature_id}\">{trimmed}</div>")
}

fn is_empty_paragraph(node: ego_tree::NodeRef<'_, Node>) -> bool {
    let Some(el) = ElementRef::wrap(node) else {
        return false;
    };
    if el.value().name() != "p" {
        return false;
    }
    let has_img = el
        .descendants()
        .any(|d| ElementRef::wrap(d).is_some_and(|e| e.value().name() == "img"));
    !has_img && el.text().all(|s| s.trim().is_empty())
}

fn is_forward_divider(node: ego_tree::NodeRef<'_, Node>) -> bool {
    let Some(el) = ElementRef::wrap(node) else {
        return false;
    };
    if el.value().name() != "p" {
        return false;
    }
    let text = el.text().collect::<String>();
    let trimmed = text.trim();
    trimmed == "---------- 转发的邮件 ----------"
        || trimmed == "---------- Forwarded message ----------"
}

/// Index of the first top-level node of the quoted original: the reply intro
/// before the last top-level `<blockquote>`, or the forward divider. New mail
/// and drafts without a quote end at `nodes.len()`.
fn quote_start(nodes: &[ego_tree::NodeRef<'_, Node>], kind: DraftKind) -> usize {
    match kind {
        DraftKind::New => nodes.len(),
        DraftKind::Reply | DraftKind::ReplyAll => {
            // Find the last top-level <blockquote> and the non-empty intro paragraph before it.
            let last_quote = nodes.iter().rposition(|n| {
                ElementRef::wrap(*n).is_some_and(|el| el.value().name() == "blockquote")
            });
            match last_quote {
                Some(q_idx) => {
                    if q_idx > 0
                        && ElementRef::wrap(nodes[q_idx - 1])
                            .is_some_and(|el| el.value().name() == "p")
                        && !is_empty_paragraph(nodes[q_idx - 1])
                    {
                        q_idx - 1
                    } else {
                        q_idx
                    }
                }
                None => nodes.len(),
            }
        }
        DraftKind::Forward => nodes
            .iter()
            .position(|n| is_forward_divider(*n))
            .unwrap_or(nodes.len()),
    }
}

/// End of the part of a draft the user writes: the first signature block,
/// else the start of the quoted original.
fn user_region_end(nodes: &[ego_tree::NodeRef<'_, Node>], kind: DraftKind) -> usize {
    nodes
        .iter()
        .position(|n| ElementRef::wrap(*n).is_some_and(is_signature_div))
        .unwrap_or_else(|| quote_start(nodes, kind))
}

/// What the user wrote: the top-level nodes above the signature and quote,
/// without trailing empty paragraphs.
pub(crate) fn user_region_html(body_html: &str, kind: DraftKind) -> String {
    let document = Html::parse_fragment(body_html);
    let nodes = top_level_nodes(&document);
    let mut end = user_region_end(&nodes, kind);
    while end > 0 && is_empty_paragraph(nodes[end - 1]) {
        end -= 1;
    }
    nodes[..end].iter().map(|n| serialize_subtree(*n)).collect()
}

/// Replaces what the user wrote with `template_html` (normalized, CIDs
/// already the draft's own), or with an empty typing line when `None`. The
/// signature, quote and anything after them stay as they are.
pub(crate) fn replace_user_region(
    body_html: &str,
    template_html: Option<&str>,
    kind: DraftKind,
) -> String {
    let document = Html::parse_fragment(body_html);
    let nodes = top_level_nodes(&document);
    let end = user_region_end(&nodes, kind);
    let template = template_html.map(str::trim).filter(|html| !html.is_empty());
    let mut out = String::new();
    match template {
        Some(html) => {
            out.push_str(html);
            if end < nodes.len() {
                out.push_str("<p></p>");
            }
        }
        None => {
            out.push_str("<p></p>");
            if nodes
                .get(end)
                .and_then(|n| ElementRef::wrap(*n))
                .is_some_and(is_signature_div)
            {
                out.push_str("<p></p>");
            }
        }
    }
    for node in &nodes[end..] {
        out.push_str(&serialize_subtree(*node));
    }
    out
}

/// Characters the untouched fingerprint ignores: whitespace by Unicode and by
/// JavaScript's `\s`, plus zero-width characters editors leave behind.
fn fingerprint_ignored(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{feff}' | '\u{200b}' | '\u{85}')
}

/// A short fingerprint of what the user can change in a draft: the subject,
/// the body text outside signature blocks (a variable chip's label, which
/// follows the UI language, does not count), how many `cid:` images sit outside
/// them, and how many regular attachments a template brought in.
/// Whitespace is ignored so an editor round trip keeps it. The frontend
/// computes the same value (`draft-html.ts`); keep them in step.
pub(crate) fn untouched_fingerprint(
    subject: &str,
    body_html: &str,
    template_files: usize,
) -> String {
    let document = Html::parse_fragment(body_html);
    let mut canonical: String = subject
        .chars()
        .filter(|c| !fingerprint_ignored(*c))
        .collect();
    canonical.push('\u{1f}');
    let mut images = 0usize;
    for node in document.tree.nodes() {
        match node.value() {
            Node::Text(text) => {
                let outside = node
                    .parent()
                    .and_then(ElementRef::wrap)
                    .is_none_or(|parent| {
                        !is_signature_div(parent)
                            && !inside_signature(parent)
                            // A chip's label is display text in the UI language, and a
                            // value the app filled stays out until the user edits it.
                            && !app_variable(parent)
                    });
                if outside {
                    canonical.extend(text.text.chars().filter(|c| !fingerprint_ignored(*c)));
                }
            }
            Node::Element(element)
                if element.name() == "img"
                    && element
                        .attr("src")
                        .is_some_and(|src| src.starts_with("cid:"))
                    && ElementRef::wrap(node).is_some_and(|el| !inside_signature(el)) =>
            {
                images += 1;
            }
            _ => {}
        }
    }
    canonical.push('\u{1f}');
    canonical.push_str(&images.to_string());
    if template_files > 0 {
        canonical.push('\u{1f}');
        canonical.push_str(&template_files.to_string());
    }
    // FNV-1a, 64 bit: cheap, stable and easy to mirror in the frontend.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in canonical.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Replaces or removes any existing signature block in `body_html`, or inserts
/// `signature_block` at the default location for `kind` (end of new mail;
/// above the quoted original / forward header for replies and forwards).
pub(crate) fn apply_signature_to_html(
    body_html: &str,
    signature_block: Option<&str>,
    kind: DraftKind,
) -> String {
    let document = Html::parse_fragment(body_html);
    let nodes = top_level_nodes(&document);
    let mut sig_indices = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        if ElementRef::wrap(*node).is_some_and(is_signature_div) {
            sig_indices.push(index);
        }
    }

    if !sig_indices.is_empty() {
        let first_sig = sig_indices[0];
        let mut parts: Vec<String> = Vec::with_capacity(nodes.len());
        for (index, node) in nodes.iter().enumerate() {
            if index == first_sig {
                if let Some(block) = signature_block.filter(|b| !b.is_empty()) {
                    parts.push(block.to_owned());
                } else if parts
                    .last()
                    .is_some_and(|prev| prev == "<p></p>" || prev == "<p><br></p>")
                    && parts.len() > 1
                {
                    // Drop the extra spacer paragraph we inserted above the signature.
                    parts.pop();
                }
            } else if sig_indices.contains(&index) {
                continue;
            } else {
                parts.push(serialize_subtree(*node));
            }
        }
        return parts.concat();
    }

    let Some(block) = signature_block.filter(|b| !b.is_empty()) else {
        return body_html.to_owned();
    };

    // No existing signature block: insert above the quoted original.
    let insert_at = quote_start(&nodes, kind);

    let before_all_empty = nodes[..insert_at].iter().all(|n| is_empty_paragraph(*n));
    let mut out = String::new();
    if before_all_empty {
        // Leave a clean typing paragraph + one blank spacer line above the signature.
        out.push_str("<p></p><p></p>");
    } else {
        for node in &nodes[..insert_at] {
            out.push_str(&serialize_subtree(*node));
        }
        if insert_at > 0 && !is_empty_paragraph(nodes[insert_at - 1]) {
            out.push_str("<p></p>");
        }
    }
    out.push_str(block);
    if insert_at < nodes.len() {
        if !is_empty_paragraph(nodes[insert_at]) {
            out.push_str("<p></p>");
        }
        for node in &nodes[insert_at..] {
            out.push_str(&serialize_subtree(*node));
        }
    }
    out
}

/// Final HTML and text for sending: `<img>` elements whose Content-ID has no
/// stored image are removed, and the text writes `[alt]` or `[file name]`.
/// `images` maps Content-IDs to file names for every row that will be sent.
pub(crate) fn outgoing_body(
    html: &str,
    images: &[(String, String)],
) -> Result<NormalizedBody, AppError> {
    let known: HashSet<&str> = images.iter().map(|(cid, _)| cid.as_str()).collect();
    let document = Html::parse_fragment(html);
    let html = serialize(&document, Mode::Draft, None, usize::MAX, Some(&known), None);
    let document = Html::parse_fragment(&html);
    let names = |cid: &str| {
        images
            .iter()
            .find_map(|(id, name)| (id == cid).then(|| name.clone()))
    };
    let text = plain_text(&document, &names)?;
    Ok(NormalizedBody { html, text })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NormalizedBody {
    pub html: String,
    pub text: String,
}

pub(crate) fn normalize(html: &str) -> Result<NormalizedBody, AppError> {
    if html.len() > MAX_HTML_BYTES || html.contains('\0') {
        return Err(AppError::validation("draft.bodyHtml"));
    }
    let clean = sanitize(html);
    // Canonical aliases keep a save/reopen cycle stable with the editor schema.
    let document = Html::parse_fragment(&clean);
    let html = serialize(&document, Mode::Draft, None, usize::MAX, None, None);
    if html.len() > MAX_HTML_BYTES {
        return Err(AppError::validation("draft.bodyHtml"));
    }
    let text = plain_text(&document, &|_| None)?;
    Ok(NormalizedBody { html, text })
}

fn sanitize(html: &str) -> String {
    sanitize_with_signature(html, true)
}

fn sanitize_with_signature(html: &str, allow_signature_block: bool) -> String {
    let mut tag_attrs = [
        ("a", HashSet::from(["href"])),
        ("ol", HashSet::from(["start"])),
        ("p", HashSet::from(["data-align"])),
        ("h1", HashSet::from(["data-align"])),
        ("h2", HashSet::from(["data-align"])),
        ("h3", HashSet::from(["data-align"])),
        (
            "span",
            HashSet::from([
                "data-color",
                "data-mailx-var",
                "data-mailx-value",
                "data-fallback",
                "data-mailx-filled",
            ]),
        ),
        ("mark", HashSet::from(["data-highlight"])),
        ("img", HashSet::from(["src", "alt", "width", "height"])),
    ]
    .into_iter()
    .collect::<HashMap<_, _>>();
    if allow_signature_block {
        tag_attrs.insert("div", HashSet::from(["data-mailx-signature"]));
    }
    Builder::new()
        .tags(TAGS.iter().copied().collect())
        .generic_attributes(HashSet::new())
        .tag_attributes(tag_attrs)
        .clean_content_tags(DROP_CONTENT.iter().copied().collect())
        .url_schemes(HashSet::from(["http", "https", "mailto", "cid"]))
        .url_relative(UrlRelative::Deny)
        .link_rel(None)
        .attribute_filter(move |tag, attribute, value| match (tag, attribute) {
            ("div", "data-mailx-signature") if allow_signature_block => signature_id_attr(value),
            ("a", "href") => allowed_href(value).map(Cow::Borrowed),
            ("ol", "start") => value
                .trim()
                .parse::<i64>()
                .ok()
                .map(|n| Cow::Owned(n.to_string())),
            ("p" | "h1" | "h2" | "h3", "data-align") => alignment(value).map(Cow::Borrowed),
            ("span", "data-color") if palette_color(TEXT_COLORS, value).is_some() => {
                Some(Cow::Borrowed(value))
            }
            ("span", "data-mailx-var") if TemplateVariable::parse(value).is_some() => {
                Some(Cow::Borrowed(value))
            }
            ("span", "data-fallback") => clean_fallback(value).map(Cow::Owned),
            ("span", "data-mailx-value") => Some(Cow::Borrowed(value)),
            ("span", "data-mailx-filled") => Some(Cow::Borrowed("")),
            ("mark", "data-highlight") if palette_color(HIGHLIGHT_COLORS, value).is_some() => {
                Some(Cow::Borrowed(value))
            }
            ("img", "src") => cid_of(value).map(|_| Cow::Borrowed(value)),
            ("img", "alt") => Some(Cow::Owned(image_alt(value))),
            ("img", "width" | "height") => image_edge(value).map(|n| Cow::Owned(n.to_string())),
            _ => None,
        })
        .clean(html)
        .to_string()
}

/// Normalizes a standalone signature's HTML body (no nested signature blocks).
pub(crate) fn normalize_signature(html: &str) -> Result<NormalizedBody, AppError> {
    normalize_fragment(html, MAX_SIGNATURE_HTML_BYTES, "signature.bodyHtml")
}

/// A template body: the composer whitelist without signature blocks.
pub(crate) fn normalize_template(html: &str) -> Result<NormalizedBody, AppError> {
    normalize_fragment(html, MAX_TEMPLATE_HTML_BYTES, "template.bodyHtml")
}

fn normalize_fragment(
    html: &str,
    max_bytes: usize,
    field: &'static str,
) -> Result<NormalizedBody, AppError> {
    if html.len() > max_bytes || html.contains('\0') {
        return Err(AppError::validation(field));
    }
    let clean = sanitize_with_signature(html, false);
    let document = Html::parse_fragment(&clean);
    let html = serialize(&document, Mode::Draft, None, usize::MAX, None, None);
    if html.len() > max_bytes {
        return Err(AppError::validation(field));
    }
    let text = plain_text(&document, &|_| None)?;
    Ok(NormalizedBody { html, text })
}

fn allowed_href(value: &str) -> Option<&str> {
    if value.chars().any(char::is_control) {
        return None;
    }
    let value = value.trim();
    let url = Url::parse(value).ok()?;
    match url.scheme() {
        "http" | "https" if url.host_str().is_some() => Some(value),
        "mailto" if !url.path().is_empty() => Some(value),
        _ => None,
    }
}

pub(crate) fn plain_text_to_html(text: &str) -> String {
    bounded_plain_text_to_html(text, usize::MAX)
}

fn bounded_plain_text_to_html(text: &str, limit: usize) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut html = String::new();
    for line in text.split('\n') {
        if limit.saturating_sub(html.len()) < "<p></p>".len() {
            break;
        }
        html.push_str("<p>");
        let complete = escape_into(line, &mut html, limit - "</p>".len());
        html.push_str("</p>");
        if !complete {
            break;
        }
    }
    html
}

/// A quote and whether the original had to be cut short to fit the quote
/// budget (`QUOTE_TRUNCATED` reports it to the caller of the tool layer).
pub(crate) struct Quoted {
    pub html: String,
    pub truncated: bool,
}

/// Reading HTML stores links in a trusted, separate table. Restore only those
/// indexed links before the independent composer sanitizer runs.
pub(crate) fn quote_cached_source(
    html: Option<&str>,
    links: &[String],
    text: &str,
    locale: SupportedLocale,
) -> Quoted {
    quote(html, Some(links), text, locale, false, None)
}

/// The quote a forward carries: the same as a reply's, except that images the
/// original brings along stay, for the draft's own inline copies to resolve.
pub(crate) fn quote_cached_source_for_forward(
    html: Option<&str>,
    links: &[String],
    text: &str,
    locale: SupportedLocale,
    images: &HashMap<String, String>,
) -> Quoted {
    quote(html, Some(links), text, locale, true, Some(images))
}

#[cfg(test)]
fn quote_source(html: Option<&str>, text: &str) -> String {
    quote(html, None, text, SupportedLocale::ZhCn, false, None).html
}

fn quote(
    html: Option<&str>,
    links: Option<&[String]>,
    text: &str,
    locale: SupportedLocale,
    keep_images: bool,
    images: Option<&HashMap<String, String>>,
) -> Quoted {
    let Some(html) = html else {
        // Escaping trusted plain text directly avoids parsing a potentially
        // five-times-larger intermediate full of HTML entities.
        let cut = text.len() > MAX_QUOTE_BYTES;
        return Quoted {
            html: bounded_plain_text_to_html(truncate(text, MAX_QUOTE_BYTES), MAX_QUOTE_BYTES),
            truncated: cut,
        };
    };
    let input_cut = html.len() > crate::mail::render::MAX_BODY_BYTES;
    // The quote budget applies after dropping layout/resources. A large style
    // block or inline image near the beginning must not hide the text after it.
    // The cached reader body has its own, larger input budget.
    let document = Html::parse_fragment(truncate(html, crate::mail::render::MAX_BODY_BYTES));
    let mut budget = MAX_QUOTE_BYTES;
    loop {
        let output = sanitize(&serialize(
            &document,
            Mode::Quote(locale, keep_images),
            links,
            budget,
            None,
            images,
        ));
        if output.len() <= MAX_QUOTE_BYTES {
            // Anything the renderer could not fit is a cut too: the loop only
            // stops shrinking once the output fits, so a shrinking budget means
            // content was left out.
            return Quoted {
                html: output,
                truncated: input_cut || budget != MAX_QUOTE_BYTES,
            };
        }
        // HTML repair can insert closing tags. Re-render with room for those;
        // never byte-truncate serialized markup or split a UTF-8 code point.
        budget = budget.saturating_sub(output.len() - MAX_QUOTE_BYTES + 32);
    }
}

/// Input has already crossed `normalize`; styles here are fixed application
/// constants and never inherited from draft HTML or an original email.
pub(crate) fn email_document(fragment: &str) -> String {
    let document = Html::parse_fragment(fragment);
    let body = serialize(&document, Mode::Email, None, usize::MAX, None, None);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"></head><body><div style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;font-size:14px;line-height:1.5;white-space:pre-wrap\">{body}</div></body></html>"
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Draft,
    /// `true` keeps `<img src="cid:…">` (a forward carries the images over);
    /// otherwise quoted mail keeps only its alt text.
    Quote(SupportedLocale, bool),
    Email,
}

fn canonical_tag(tag: &str) -> &str {
    match tag {
        "b" => "strong",
        "i" => "em",
        "strike" | "del" => "s",
        _ => tag,
    }
}

fn has_block_children(element: ElementRef<'_>) -> bool {
    element.child_elements().any(|child| {
        matches!(
            child.value().name(),
            "p" | "div"
                | "blockquote"
                | "ul"
                | "ol"
                | "table"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
        )
    })
}

fn block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "blockquote"
            | "ul"
            | "ol"
            | "li"
            | "table"
            | "tbody"
            | "thead"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
            | "pre"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
    )
}

/// Indentation between block tags is source formatting, while spaces inside a
/// paragraph (including between inline marks) are text the user actually wrote.
fn layout_whitespace(
    text: &str,
    parent: Option<ElementRef<'_>>,
    before: Option<ElementRef<'_>>,
    after: Option<ElementRef<'_>>,
) -> bool {
    text.chars()
        .all(|character| character.is_ascii_whitespace())
        && (parent.is_some_and(|element| matches!(element.value().name(), "ul" | "ol"))
            || before.is_some_and(|element| block_tag(element.value().name()))
            || after.is_some_and(|element| block_tag(element.value().name())))
}

/// Iterative traversal also bounds attacker-controlled nesting. Reserving all
/// open closing tags lets quoted source stop at a strict serialized byte limit.
///
/// With `known`, an `<img>` whose Content-ID is not in the set is dropped.
fn serialize(
    document: &Html,
    mode: Mode,
    links: Option<&[String]>,
    limit: usize,
    known: Option<&HashSet<&str>>,
    // Old Content-ID to the forward's own copy of that image, for quoted
    // images that are kept.
    images: Option<&HashMap<String, String>>,
) -> String {
    let quoting = matches!(mode, Mode::Quote(..));
    let mut output = String::new();
    let mut reserved = 0usize;
    let mut full = false;
    let mut pending = vec![(document.tree.root(), None::<String>)];
    while let Some((node, close)) = pending.pop() {
        if let Some(close) = close {
            reserved -= close.len();
            output.push_str(&close);
            continue;
        }
        if full {
            continue;
        }
        if let Node::Text(text) = node.value() {
            if layout_whitespace(
                &text.text,
                node.parent().and_then(ElementRef::wrap),
                node.prev_sibling().and_then(ElementRef::wrap),
                node.next_sibling().and_then(ElementRef::wrap),
            ) {
                continue;
            }
            full = !escape_into(&text.text, &mut output, limit.saturating_sub(reserved));
            continue;
        }
        let mut open = String::new();
        let mut close = String::new();
        // A quoted image a forward keeps is written with this src instead.
        let mut quote_src: Option<String> = None;
        if let Some(element) = ElementRef::wrap(node) {
            let original = element.value().name();
            if DROP_CONTENT.contains(&original) {
                continue;
            }
            if let Mode::Quote(locale, keep_images) = mode
                && original == "img"
            {
                // A forward keeps images it brings along; a reply keeps only the
                // alt text, which stays in the quote instead of a broken image.
                // The cached reader body carries the Content-ID in its own slot,
                // never as a `cid:` src the composer would accept.
                let cid = element
                    .value()
                    .attr("data-mailx-cid")
                    .filter(|cid| !cid.is_empty() && !cid.chars().any(char::is_control))
                    .map(str::to_owned)
                    .or_else(|| {
                        element
                            .value()
                            .attr("src")
                            .and_then(cid_of)
                            .map(str::to_owned)
                    });
                let kept = keep_images
                    .then_some(cid)
                    .flatten()
                    .filter(|cid| known.is_none_or(|known| known.contains(cid.as_str())));
                match kept.and_then(|cid| images.map(|images| (cid, images))) {
                    Some((cid, images)) => {
                        // The forward's own copy of the image, under its new
                        // Content-ID: nothing else of the sender's comes along.
                        if let Some(new) = images.get(&cid) {
                            quote_src = Some(format!("cid:{new}"));
                        } else {
                            continue;
                        }
                    }
                    None => {
                        if let Some(alt) = element
                            .value()
                            .attr("alt")
                            .filter(|alt| !alt.trim().is_empty())
                        {
                            full = !escape_into(
                                &locale.image_alt(alt),
                                &mut output,
                                limit.saturating_sub(reserved),
                            );
                        }
                        continue;
                    }
                }
            }
            if original == "img" {
                // Only reachable outside quoting, or as the forward's own copy;
                // a missing or foreign `src` removes the whole element rather
                // than leaving a stub.
                let cid = quote_src
                    .as_deref()
                    .and_then(cid_of)
                    .or_else(|| element.value().attr("src").and_then(cid_of));
                if cid.is_none_or(|cid| known.is_some_and(|known| !known.contains(cid))) {
                    continue;
                }
            }
            let tag = if quoting && matches!(original, "h4" | "h5" | "h6") {
                "h3"
            } else {
                canonical_tag(original)
            };
            // Quoted mail keeps its heading structure, but never imports the
            // sender's alignment, colors, highlights, or palette attributes.
            let align = (!quoting && matches!(tag, "p" | "h1" | "h2" | "h3"))
                .then(|| element.value().attr("data-align").and_then(alignment))
                .flatten();
            let color = (!quoting && tag == "span")
                .then(|| element.value().attr("data-color"))
                .flatten()
                .filter(|name| palette_color(TEXT_COLORS, name).is_some());
            let highlight = (!quoting && tag == "mark")
                .then(|| element.value().attr("data-highlight"))
                .flatten()
                .filter(|name| palette_color(HIGHLIGHT_COLORS, name).is_some());
            let variable = (!quoting && tag == "span")
                .then(|| variable_of(element))
                .flatten();
            // A variable whose value the app filled in. Once the user edits the
            // text it is ordinary text again (sending.md 17.11).
            let value_marked = (!quoting && tag == "span")
                .then(|| filled_value_of(element))
                .flatten();
            let filled_value = value_marked
                .clone()
                .filter(|(_, value)| *value == element.text().collect::<String>());
            let pending = variable.clone().filter(|_| value_marked.is_none());
            let legacy_filled = !quoting && mode == Mode::Draft && is_filled_span(element);
            if let Some((_, fallback)) = &pending
                && mode == Mode::Email
            {
                // A value that never arrived: its fallback, or nothing.
                if let Some(fallback) = fallback {
                    full = !escape_into(fallback, &mut output, limit.saturating_sub(reserved));
                }
                continue;
            }
            let signature_attr = (!quoting && tag == "div")
                .then(|| element.value().attr("data-mailx-signature"))
                .flatten()
                .and_then(|value| signature_id_attr(value).map(Cow::into_owned));
            if quoting && matches!(tag, "div" | "td" | "th" | "pre") && !has_block_children(element)
            {
                open.push_str("<p>");
                close.push_str("</p>");
            } else if TAGS.contains(&tag)
                && (tag != "div" || signature_attr.is_some())
                && (tag != "span"
                    || color.is_some()
                    || pending.is_some()
                    || (mode == Mode::Draft && (filled_value.is_some() || legacy_filled)))
                && (tag != "mark" || highlight.is_some())
            {
                open.push('<');
                open.push_str(tag);
                if mode == Mode::Draft
                    && tag == "div"
                    && let Some(sig_id) = signature_attr.as_deref()
                {
                    open.push_str(" data-mailx-signature=\"");
                    escape_into(sig_id, &mut open, usize::MAX);
                    open.push('"');
                }
                let href = if tag == "a" {
                    let cached = links.and_then(|links| {
                        element
                            .value()
                            .attr("data-mailx-link")
                            .and_then(|index| index.parse::<usize>().ok())
                            .and_then(|index| links.get(index))
                            .map(String::as_str)
                    });
                    // In cached HTML, only the trusted link table grants a URL.
                    cached
                        .or_else(|| {
                            links
                                .is_none()
                                .then(|| element.value().attr("href"))
                                .flatten()
                        })
                        .and_then(allowed_href)
                } else {
                    None
                };
                if let Some(href) = href {
                    open.push_str(" href=\"");
                    escape_into(href, &mut open, usize::MAX);
                    open.push('"');
                }
                if tag == "ol"
                    && let Some(start) = element
                        .value()
                        .attr("start")
                        .and_then(|v| v.parse::<i64>().ok())
                {
                    open.push_str(&format!(" start=\"{start}\""));
                }
                if tag == "img" {
                    open.push_str(" src=\"");
                    escape_into(
                        quote_src
                            .as_deref()
                            .or_else(|| element.value().attr("src"))
                            .unwrap_or_default(),
                        &mut open,
                        usize::MAX,
                    );
                    open.push('"');
                    if let Some(alt) = element.value().attr("alt") {
                        open.push_str(" alt=\"");
                        escape_into(&image_alt(alt), &mut open, usize::MAX);
                        open.push('"');
                    }
                    for attribute in ["width", "height"] {
                        if let Some(n) = element.value().attr(attribute).and_then(image_edge) {
                            open.push_str(&format!(" {attribute}=\"{n}\""));
                        }
                    }
                }
                if mode == Mode::Draft && tag == "span" {
                    if let Some((key, fallback)) = &pending {
                        open.push_str(" data-mailx-var=\"");
                        open.push_str(key.key());
                        open.push('"');
                        if let Some(fallback) = fallback {
                            open.push_str(" data-fallback=\"");
                            escape_into(fallback, &mut open, usize::MAX);
                            open.push('"');
                        }
                    }
                    if let Some((key, value)) = &filled_value {
                        open.push_str(" data-mailx-var=\"");
                        open.push_str(key.key());
                        open.push_str("\" data-mailx-value=\"");
                        escape_into(value, &mut open, usize::MAX);
                        open.push('"');
                        if let Some((_, Some(fallback))) = &variable {
                            open.push_str(" data-fallback=\"");
                            escape_into(fallback, &mut open, usize::MAX);
                            open.push('"');
                        }
                    }
                    if legacy_filled {
                        open.push_str(" data-mailx-filled=\"\"");
                    }
                }
                if mode == Mode::Draft {
                    for (attribute, value) in [
                        ("data-align", align),
                        ("data-color", color),
                        ("data-highlight", highlight),
                    ] {
                        if let Some(value) = value {
                            open.push_str(&format!(" {attribute}=\"{value}\""));
                        }
                    }
                }
                if mode == Mode::Email {
                    let mut style = match tag {
                        "p" => "margin:0",
                        "h1" => "margin:0;font-size:20px;font-weight:bold",
                        "h2" => "margin:0;font-size:18px;font-weight:bold",
                        "h3" => "margin:0;font-size:16px;font-weight:bold",
                        "blockquote" => {
                            "margin:0 0 0 0.8ex;border-left:1px solid #ccc;padding-left:1ex"
                        }
                        "ul" | "ol" => "margin-top:0;margin-bottom:0",
                        "img" => "max-width: 100%; height: auto",
                        _ => "",
                    }
                    .to_owned();
                    if let Some(align) = align {
                        style.push_str(&format!(";text-align:{align}"));
                    }
                    if let Some(color) = color.and_then(|name| palette_color(TEXT_COLORS, name)) {
                        style = format!("color:{color}");
                    }
                    if let Some(color) =
                        highlight.and_then(|name| palette_color(HIGHLIGHT_COLORS, name))
                    {
                        style = format!("background-color:{color};color:inherit");
                    }
                    if !style.is_empty() {
                        open.push_str(&format!(" style=\"{style}\""));
                    }
                }
                open.push('>');
                if mode == Mode::Email
                    && matches!(tag, "p" | "h1" | "h2" | "h3")
                    && !element.has_children()
                {
                    // Empty HTML paragraphs otherwise have zero height in mail
                    // clients, unlike the editor's visible empty paragraph.
                    open.push_str("<br>");
                }
                if !matches!(tag, "br" | "img") {
                    close = format!("</{tag}>");
                }
            }
        }
        if open.len().saturating_add(close.len())
            > limit.saturating_sub(output.len()).saturating_sub(reserved)
        {
            full = true;
            continue;
        }
        output.push_str(&open);
        reserved += close.len();
        pending.push((node, Some(close)));
        pending.extend(node.children().rev().map(|child| (child, None)));
    }
    output
}

fn truncate(value: &str, max: usize) -> &str {
    let mut end = max.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// Returns false when the byte budget has been reached.
fn escape_into(value: &str, output: &mut String, limit: usize) -> bool {
    for character in value.chars() {
        let mut buffer = [0; 4];
        let escaped = match character {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#39;",
            _ => character.encode_utf8(&mut buffer),
        };
        if escaped.len() > limit.saturating_sub(output.len()) {
            return false;
        }
        output.push_str(escaped);
    }
    true
}

#[derive(Default)]
struct TextWriter {
    output: String,
    line: String,
    lines: usize,
    meaningful: bool,
    quote_depth: usize,
    lists: Vec<Option<i64>>,
    items: Vec<ListItem>,
}

struct ListItem {
    marker: String,
    depth: usize,
    first_line: bool,
}

impl TextWriter {
    fn text(&mut self, value: &str) -> Result<(), AppError> {
        for character in value.chars() {
            if character == '\n' {
                self.flush(true)?;
            } else {
                self.line.push(if character == '\u{a0}' {
                    ' '
                } else {
                    character
                });
                self.meaningful |= !character.is_whitespace();
                self.check(self.line.len())?;
            }
        }
        Ok(())
    }

    fn check(&self, additional: usize) -> Result<(), AppError> {
        if additional > MAX_TEXT_BYTES.saturating_sub(self.output.len()) {
            Err(AppError::validation("draft.bodyText"))
        } else {
            Ok(())
        }
    }

    fn flush(&mut self, force: bool) -> Result<(), AppError> {
        if !force && self.line.is_empty() {
            return Ok(());
        }
        let (indent, marker) = self.items.last().map_or((0, ""), |item| {
            if item.first_line {
                (item.depth.saturating_sub(1) * 2, item.marker.as_str())
            } else {
                (item.depth * 2, "")
            }
        });
        let prefix = self
            .quote_depth
            .saturating_mul(2)
            .saturating_add(indent)
            .saturating_add(marker.len());
        self.check(
            prefix
                .saturating_add(self.line.len())
                .saturating_add(usize::from(self.lines > 0)),
        )?;
        if self.lines > 0 {
            self.output.push('\n');
        }
        for _ in 0..self.quote_depth {
            self.output.push_str("> ");
        }
        for _ in 0..indent {
            self.output.push(' ');
        }
        self.output.push_str(marker);
        self.output.push_str(&self.line);
        self.line.clear();
        self.lines += 1;
        if let Some(item) = self.items.last_mut() {
            item.first_line = false;
        }
        Ok(())
    }
}

fn plain_text(
    document: &Html,
    image_name: &dyn Fn(&str) -> Option<String>,
) -> Result<String, AppError> {
    let mut writer = TextWriter::default();
    let mut pending = vec![(document.tree.root(), false)];
    while let Some((node, exiting)) = pending.pop() {
        let Some(element) = ElementRef::wrap(node) else {
            if let Node::Text(text) = node.value() {
                if !layout_whitespace(
                    &text.text,
                    node.parent().and_then(ElementRef::wrap),
                    node.prev_sibling().and_then(ElementRef::wrap),
                    node.next_sibling().and_then(ElementRef::wrap),
                ) {
                    writer.text(&text.text)?;
                }
            } else {
                pending.extend(node.children().rev().map(|child| (child, false)));
            }
            continue;
        };
        let tag = element.value().name();
        if exiting {
            match tag {
                "p" | "h1" | "h2" | "h3" => writer.flush(true)?,
                "blockquote" => {
                    writer.flush(false)?;
                    writer.quote_depth -= 1;
                }
                "ul" | "ol" => {
                    writer.flush(false)?;
                    writer.lists.pop();
                }
                "li" => {
                    writer.flush(writer.items.last().is_some_and(|item| item.first_line))?;
                    writer.items.pop();
                }
                "a" => {
                    if let Some(href) = element.value().attr("href") {
                        let label = element.text().collect::<String>();
                        let label = label.trim();
                        if label.is_empty() {
                            writer.text(href)?;
                        } else if label != href {
                            writer.text(&format!(" <{href}>"))?;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if filled_value_of(element).is_none()
            && let Some((_, fallback)) = variable_of(element)
        {
            // The text a message would carry: the fallback, or nothing.
            if let Some(fallback) = fallback {
                writer.text(&fallback)?;
            }
            continue;
        }
        match tag {
            "p" | "h1" | "h2" | "h3" => writer.flush(false)?,
            "br" => writer.flush(true)?,
            "img" if element.value().attr("src").and_then(cid_of).is_some() => {
                let alt = element
                    .value()
                    .attr("alt")
                    .map(str::trim)
                    .filter(|alt| !alt.is_empty());
                let label = alt.map(str::to_owned).or_else(|| {
                    element
                        .value()
                        .attr("src")
                        .and_then(cid_of)
                        .and_then(image_name)
                });
                writer.text(&format!("[{}]", label.as_deref().unwrap_or("image")))?;
            }
            "blockquote" => {
                writer.flush(false)?;
                writer.quote_depth += 1;
            }
            "ul" | "ol" => {
                writer.flush(false)?;
                writer.lists.push((tag == "ol").then(|| {
                    element
                        .value()
                        .attr("start")
                        .and_then(|v| v.parse::<i64>().ok())
                        .unwrap_or(1)
                }));
            }
            "li" => {
                writer.flush(false)?;
                let marker = match writer.lists.last_mut().and_then(Option::as_mut) {
                    Some(next) => {
                        let marker = format!("{next}. ");
                        *next = next.saturating_add(1);
                        marker
                    }
                    None => "- ".to_owned(),
                };
                writer.items.push(ListItem {
                    marker,
                    depth: writer.lists.len().max(1),
                    first_line: true,
                });
            }
            _ => {}
        }
        pending.push((node, true));
        pending.extend(node.children().rev().map(|child| (child, false)));
    }
    writer.flush(false)?;
    Ok(if writer.meaningful {
        writer.output
    } else {
        String::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The quote's HTML, for tests that do not look at the truncation flag.
    fn cached_html(
        html: Option<&str>,
        links: &[String],
        text: &str,
        locale: SupportedLocale,
    ) -> String {
        quote_cached_source(html, links, text, locale).html
    }

    #[test]
    fn composer_sanitizer_has_a_small_independent_allowlist() {
        let body = normalize(r#"<p id="x" style="color:red" onclick="attack()"><b>bold</b><i>italic</i><del>gone</del><img src="https://bad" alt="lost"></p><script>attack()</script><style>evil</style><iframe>hidden</iframe><div>kept</div>"#).unwrap();
        assert_eq!(
            body.html,
            "<p><strong>bold</strong><em>italic</em><s>gone</s></p>kept"
        );
        assert_eq!(body.text, "bolditalicgone\nkept");
        assert_eq!(normalize(&body.html).unwrap(), body);
    }

    #[test]
    fn links_require_safe_absolute_addresses_and_only_numeric_list_start_survives() {
        for href in [
            "javascript:alert(1)",
            "data:text/html,x",
            "/inbox",
            "//example.com",
            "#part",
            "file:///tmp/x",
            "mailto:",
            "https://",
        ] {
            assert!(
                !normalize(&format!("<p><a href=\"{href}\">text</a></p>"))
                    .unwrap()
                    .html
                    .contains("href="),
                "{href}"
            );
        }
        let body = normalize(r#"<p><a href="https://example.com" target="_blank">site</a> <a href="mailto:a@example.com">mail</a></p><ol start="3" reversed><li>three</li><li>four</li></ol><ol start="no"><li>one</li></ol>"#).unwrap();
        assert_eq!(
            body.text,
            "site <https://example.com> mail <mailto:a@example.com>\n3. three\n4. four\n1. one"
        );
        assert!(
            !body.html.contains("target")
                && !body.html.contains("reversed")
                && !body.html.contains("start=\"no\"")
        );
        assert_eq!(
            normalize("<a href='https://example.com'>https://example.com</a>")
                .unwrap()
                .text,
            "https://example.com"
        );
    }

    #[test]
    fn paragraphs_breaks_nested_lists_and_quotes_have_readable_plain_text() {
        let body = normalize("<p>first<br>second</p><p></p><ul><li><p>one</p><ol start='2'><li><p>nested</p></li></ol></li><li>two</li></ul><blockquote><p>quoted</p><blockquote><p>twice</p></blockquote></blockquote>").unwrap();
        assert_eq!(
            body.text,
            "first\nsecond\n\n- one\n  2. nested\n- two\n> quoted\n> > twice"
        );
        assert_eq!(normalize("<p>a</p><p></p>").unwrap().text, "a\n");
        for empty in [
            "",
            "<p></p>",
            "<p> &nbsp; </p>",
            "<ul><li><p></p></li></ul>",
            "<blockquote><p></p></blockquote>",
        ] {
            assert_eq!(normalize(empty).unwrap().text, "");
        }
        assert_eq!(
            normalize("<a href='https://example.com'></a>")
                .unwrap()
                .text,
            "https://example.com"
        );
    }

    #[test]
    fn legacy_plain_text_escapes_markup_and_preserves_lines() {
        let html = plain_text_to_html("<hi>&\r\n\r\n最后\r");
        assert_eq!(html, "<p>&lt;hi&gt;&amp;</p><p></p><p>最后</p><p></p>");
        assert_eq!(normalize(&html).unwrap().text, "<hi>&\n\n最后\n");
    }

    #[test]
    fn ordinary_text_preserves_leading_repeated_spaces_and_tabs() {
        let body = normalize("<p>  A  B\tC </p><p><strong>D</strong>  <em>E</em></p><blockquote><p>  F\n\tG</p></blockquote>").unwrap();
        assert_eq!(body.text, "  A  B\tC \nD  E\n>   F\n> \tG");
        let document = email_document(&body.html);
        assert!(document.contains("white-space:pre-wrap"));
        assert!(document.contains("<p style=\"margin:0\">  A  B\tC </p>"));
        assert_eq!(normalize(&body.html).unwrap(), body);
        assert_eq!(
            normalize(&plain_text_to_html("  A  B\tC \n D"))
                .unwrap()
                .text,
            "  A  B\tC \n D"
        );
    }

    #[test]
    fn source_indentation_between_blocks_does_not_add_blank_lines() {
        let body = normalize(
            "\n<p>A</p>\n \t<ul>\n <li><p>  B\tC</p> \n <ul>\n<li>D</li>\n</ul>\n</li>\n</ul>\n",
        )
        .unwrap();
        assert_eq!(body.text, "A\n-   B\tC\n  - D");
        assert_eq!(
            body.html,
            "<p>A</p><ul><li><p>  B\tC</p><ul><li>D</li></ul></li></ul>"
        );
    }

    #[test]
    fn quoted_mail_downgrades_layout_and_keeps_alt_text() {
        let html = quote_source(
            Some(
                "<h2>标题</h2><table><tr><td>甲</td><td><p>乙</p><p>丙</p></td></tr></table><p><img src='https://bad' alt='图 &amp; &lt;x&gt;'></p><script>no</script>",
            ),
            "fallback",
        );
        assert!(
            html.starts_with("<h2>标题</h2><p>甲</p><p>乙</p><p>丙</p>"),
            "{html}"
        );
        assert_eq!(
            normalize(&html).unwrap().text,
            "标题\n甲\n乙\n丙\n[图片：图 & <x>]"
        );
        assert!(!html.contains("img") && !html.contains("script") && !html.contains("table"));
    }

    #[test]
    fn localized_image_labels_escape_alt_and_do_not_reinterpret_it() {
        for (locale, expected) in [
            (SupportedLocale::ZhCn, "[图片：{{date}} <b>&]"),
            (SupportedLocale::En, "[Image: {{date}} <b>&]"),
        ] {
            let html = cached_html(
                Some("<p><img alt='{{date}} &lt;b&gt;&amp;'></p>"),
                &[],
                "",
                locale,
            );
            assert_eq!(normalize(&html).unwrap().text, expected);
            assert!(html.contains("&lt;b&gt;&amp;"));
            assert!(!html.contains("<img") && !html.contains("<b>"));
        }
    }

    #[test]
    fn localized_image_labels_remain_within_the_quote_budget() {
        let source = format!(
            "<blockquote><p><img alt='{}'></p></blockquote>",
            "x".repeat(MAX_QUOTE_BYTES + 32),
        );
        for locale in [SupportedLocale::ZhCn, SupportedLocale::En] {
            let html = cached_html(Some(&source), &[], "", locale);
            assert!(html.len() <= MAX_QUOTE_BYTES);
            assert!(html.ends_with("</p></blockquote>"));
            assert!(normalize(&html).is_ok());
        }
    }

    #[test]
    fn cached_links_only_come_from_the_trusted_link_table() {
        let html = cached_html(
            Some(
                "<p><a data-mailx-link='0' href='https://forged'>safe</a> <a data-mailx-link='7' title='https://forged'>missing</a></p>",
            ),
            &["https://real.example".into()],
            "",
            SupportedLocale::ZhCn,
        );
        assert_eq!(
            normalize(&html).unwrap().text,
            "safe <https://real.example> missing"
        );
        assert!(!html.contains("forged") && !html.contains("data-mailx"));
    }

    #[test]
    fn discarded_large_styles_and_images_do_not_consume_the_quote_budget() {
        for leading in [
            format!("<style>{}</style>", "x".repeat(MAX_QUOTE_BYTES + 32)),
            format!(
                "<img src=\"data:image/png;base64,{}\">",
                "x".repeat(MAX_QUOTE_BYTES + 32)
            ),
        ] {
            let html = cached_html(
                Some(&format!("{leading}<p>正文仍然保留</p>")),
                &[],
                "",
                SupportedLocale::ZhCn,
            );
            assert_eq!(html, "<p>正文仍然保留</p>");
        }
    }

    #[test]
    fn quoted_source_is_bounded_even_when_escaping_expands_the_input() {
        for source in [
            "&".repeat(MAX_QUOTE_BYTES),
            "中".repeat(MAX_QUOTE_BYTES / 2),
        ] {
            let html = quote_source(None, &source);
            assert!(html.len() <= MAX_QUOTE_BYTES);
            assert!(html.ends_with("</p>"));
            assert!(normalize(&html).is_ok());
        }
        let html = quote_source(
            Some(&format!(
                "<blockquote><p>{}</p></blockquote>",
                "中".repeat(MAX_QUOTE_BYTES / 2)
            )),
            "",
        );
        assert!(html.len() <= MAX_QUOTE_BYTES);
        assert!(html.ends_with("</p></blockquote>"));
    }

    #[test]
    fn input_and_derived_text_limits_are_independent() {
        assert_eq!(
            normalize(&"x".repeat(MAX_HTML_BYTES + 1))
                .unwrap_err()
                .field
                .as_deref(),
            Some("draft.bodyHtml")
        );
        assert_eq!(
            normalize("\0").unwrap_err().field.as_deref(),
            Some("draft.bodyHtml")
        );
        assert_eq!(
            normalize(&"x".repeat(MAX_TEXT_BYTES + 1))
                .unwrap_err()
                .field
                .as_deref(),
            Some("draft.bodyText")
        );
        assert!(normalize(&"x".repeat(MAX_TEXT_BYTES)).is_ok());
    }

    #[test]
    fn outgoing_document_only_adds_fixed_inline_styles() {
        let body =
            normalize("<p>text</p><blockquote><p>quote</p></blockquote><ol><li>item</li></ol>")
                .unwrap();
        let html = email_document(&body.html);
        assert!(html.contains("<meta charset=\"utf-8\">"));
        assert!(html.contains("<p style=\"margin:0\">"));
        assert!(html.contains("margin:0 0 0 0.8ex;border-left:1px solid #ccc;padding-left:1ex"));
        assert!(html.contains("margin-top:0;margin-bottom:0"));
        assert!(!html.contains("<style") && !html.contains("class=") && !html.contains("src="));
    }

    #[test]
    fn outgoing_empty_paragraphs_keep_their_line_height() {
        let body = normalize("<p>first</p><p></p><p></p><p>last</p>").unwrap();
        assert_eq!(body.text, "first\n\n\nlast");
        assert!(email_document(&body.html).contains(
            "<p style=\"margin:0\">first</p><p style=\"margin:0\"><br></p><p style=\"margin:0\"><br></p><p style=\"margin:0\">last</p>"
        ));
        assert_eq!(body.html, "<p>first</p><p></p><p></p><p>last</p>");
    }

    #[test]
    fn headings_and_alignment_keep_plain_text_and_use_fixed_email_styles() {
        let body = normalize("<h1 data-align='center'>First</h1><h2 data-align='right'>Second</h2><h3>Third</h3><p data-align='center'>Body</p><ul><li><p data-align='right'>Item</p></li></ul><blockquote><h2 data-align='center'>Quote</h2></blockquote>").unwrap();
        assert_eq!(body.text, "First\nSecond\nThird\nBody\n- Item\n> Quote");
        assert_eq!(normalize(&body.html).unwrap(), body);
        let html = email_document(&body.html);
        for expected in [
            "<h1 style=\"margin:0;font-size:20px;font-weight:bold;text-align:center\">First</h1>",
            "<h2 style=\"margin:0;font-size:18px;font-weight:bold;text-align:right\">Second</h2>",
            "<h3 style=\"margin:0;font-size:16px;font-weight:bold\">Third</h3>",
            "<p style=\"margin:0;text-align:center\">Body</p>",
            "<li><p style=\"margin:0;text-align:right\">Item</p></li>",
        ] {
            assert!(html.contains(expected), "{expected}: {html}");
        }
        assert!(!html.contains("data-"));
        assert_eq!(
            normalize("<h1></h1><h2>  </h2><h3>\t</h3>").unwrap().text,
            ""
        );
        assert!(email_document("<h1></h1>").contains("font-weight:bold\"><br></h1>"));
    }

    #[test]
    fn palette_names_are_the_only_color_and_highlight_values() {
        for (name, expected) in [
            ("gray", "#6b7280"),
            ("red", "#dc2626"),
            ("orange", "#ea580c"),
            ("yellow", "#ca8a04"),
            ("green", "#16a34a"),
            ("blue", "#2563eb"),
            ("purple", "#9333ea"),
            ("pink", "#db2777"),
        ] {
            let body = normalize(&format!(
                "<p><span data-color='{name}' style='color:black' class='external'>Color</span></p>"
            ))
            .unwrap();
            assert_eq!(
                body.html,
                format!("<p><span data-color=\"{name}\">Color</span></p>")
            );
            assert_eq!(body.text, "Color");
            assert!(
                email_document(&body.html)
                    .contains(&format!("<span style=\"color:{expected}\">Color</span>"))
            );
        }
        for (name, expected) in [
            ("gray", "#e5e7eb"),
            ("red", "#fecaca"),
            ("yellow", "#fef08a"),
            ("green", "#bbf7d0"),
            ("blue", "#bfdbfe"),
        ] {
            let body = normalize(&format!("<p><span data-color='purple'><mark data-highlight='{name}'><strong>Both</strong></mark></span></p>")).unwrap();
            assert_eq!(body.text, "Both");
            assert_eq!(normalize(&body.html).unwrap(), body);
            let html = email_document(&body.html);
            assert!(html.contains(&format!("<span style=\"color:#9333ea\"><mark style=\"background-color:{expected};color:inherit\"><strong>Both</strong></mark></span>")));
            assert!(!html.contains("data-"));
        }
    }

    #[test]
    fn arbitrary_attributes_and_invalid_palette_wrappers_are_removed() {
        for value in [
            "",
            "RED",
            " red",
            "red ",
            "#dc2626",
            "rgb(1,2,3)",
            "var(--red)",
            "red;background:url(https://tracker)",
        ] {
            let body = normalize(&format!("<p><span data-color='{value}' style='color:red'><strong>Keep</strong></span><mark data-highlight='{value}'>Text</mark></p>")).unwrap();
            assert_eq!(body.html, "<p><strong>Keep</strong>Text</p>", "{value}");
            assert_eq!(body.text, "KeepText");
        }
        for value in [
            "left",
            "justify",
            "CENTER",
            "center ",
            "right;position:fixed",
        ] {
            let body = normalize(&format!(
                "<h2 data-align='{value}'>Title</h2><p data-align='{value}'>Body</p>"
            ))
            .unwrap();
            assert_eq!(body.html, "<h2>Title</h2><p>Body</p>", "{value}");
        }
        assert_eq!(normalize("<p data-color='red' align='right' style='text-align:right'>Text<span data-highlight='yellow'>A</span><mark data-color='red'>B</mark><mark data-highlight='orange'>C</mark></p><ul data-align='center'><li data-align='right'>Item</li></ul>").unwrap().html, "<p>TextABC</p><ul><li>Item</li></ul>");
    }

    #[test]
    fn quoted_mail_keeps_heading_levels_but_discards_all_source_styling() {
        let html = quote_source(
            Some(
                "<h1 data-align='right' style='color:red;text-align:right'>One</h1><h2 align='center'>Two</h2><h3>Three</h3><h4>Four</h4><h5>Five</h5><h6>Six</h6><p data-align='center'><span data-color='red' style='color:#dc2626'><mark data-highlight='yellow' style='background:yellow'><strong>Formatted</strong></mark></span></p>",
            ),
            "",
        );
        assert_eq!(
            html,
            "<h1>One</h1><h2>Two</h2><h3>Three</h3><h3>Four</h3><h3>Five</h3><h3>Six</h3><p><strong>Formatted</strong></p>"
        );
        assert_eq!(
            normalize(&html).unwrap().text,
            "One\nTwo\nThree\nFour\nFive\nSix\nFormatted"
        );
        assert!(!html.contains("data-") && !html.contains("style") && !html.contains("align"));
    }

    const CID: &str = "cid:0123456789abcdef0123456789abcdef@mail.example.com";

    #[test]
    fn inline_images_keep_only_core_content_ids() {
        let body = normalize(&format!(
            "<p>a<img src=\"{CID}\" alt=\"pic\" width=\"120\" height=\"80\" onerror=\"x()\" style=\"color:red\"></p>"
        ))
        .unwrap();
        assert_eq!(
            body.html,
            format!("<p>a<img src=\"{CID}\" alt=\"pic\" width=\"120\" height=\"80\"></p>")
        );
        assert_eq!(body.text, "a[pic]");
        assert_eq!(normalize(&body.html).unwrap(), body);
        for src in [
            "data:image/png;base64,AAAA",
            "https://example.com/a.png",
            "http://example.com/a.png",
            "file:///etc/passwd",
            "cid:short@example.com",
            "cid:0123456789ABCDEF0123456789abcdef@example.com",
            "cid:0123456789abcdef0123456789abcdef",
            "cid:0123456789abcdef0123456789abcdef@",
            "cid:0123456789abcdef0123456789abcdef@bad domain",
            "cid:0123456789abcdef0123456789abcdef0@example.com",
            "cid:my-logo",
            "",
        ] {
            let body = normalize(&format!("<p>x<img src=\"{src}\" alt=\"a\"></p>")).unwrap();
            assert_eq!(body.html, "<p>x</p>", "{src:?}");
        }
        assert_eq!(
            normalize("<p>x<img alt=\"a\"></p>").unwrap().html,
            "<p>x</p>"
        );
    }

    #[test]
    fn inline_image_attributes_are_bounded() {
        let long = "字".repeat(300);
        let body = normalize(&format!("<img src=\"{CID}\" alt=\"{long}\">")).unwrap();
        assert!(body.html.contains(&format!("alt=\"{}\"", "字".repeat(256))));
        for value in ["0", "10001", "-5", "1.5", "12px", "auto", "99999999999", ""] {
            let body = normalize(&format!(
                "<img src=\"{CID}\" width=\"{value}\" height=\"{value}\">"
            ))
            .unwrap();
            assert!(
                !body.html.contains("width") && !body.html.contains("height"),
                "{value:?}"
            );
        }
        let body = normalize(&format!("<img src=\"{CID}\" width=\"1\" height=\"10000\">")).unwrap();
        assert!(body.html.contains("width=\"1\" height=\"10000\""));
    }

    #[test]
    fn email_images_get_responsive_style_and_quoting_still_drops_them() {
        let body = normalize(&format!("<p><img src=\"{CID}\"></p>")).unwrap();
        assert!(email_document(&body.html).contains(&format!(
            "<img src=\"{CID}\" style=\"max-width: 100%; height: auto\">"
        )));
        let quoted = quote_source(
            Some(&format!("<p>t</p><img src=\"{CID}\" alt=\"gone\">")),
            "",
        );
        assert!(!quoted.contains("<img") && !quoted.contains("cid:"));
    }

    #[test]
    fn referenced_cids_are_ordered_and_deduplicated() {
        let a = "0123456789abcdef0123456789abcdef@x.io";
        let b = "fedcba9876543210fedcba9876543210@x.io";
        let html = format!(
            "<p><img src=\"cid:{b}\"><img src=\"cid:{a}\"><img src=\"cid:{b}\"><img src=\"https://x/y.png\"></p>"
        );
        assert_eq!(referenced_cids(&html), [b, a]);
    }

    #[test]
    fn outgoing_body_removes_dangling_images_and_names_the_rest() {
        let a = "0123456789abcdef0123456789abcdef@x.io";
        let b = "fedcba9876543210fedcba9876543210@x.io";
        let c = "00000000000000000000000000000000@x.io";
        let html = normalize(&format!(
            "<p>hi<img src=\"cid:{a}\"><img src=\"cid:{b}\" alt=\"alt text\"><img src=\"cid:{c}\" alt=\"dangling\"></p>"
        ))
        .unwrap()
        .html;
        let out = outgoing_body(
            &html,
            &[
                (a.to_owned(), "cat.png".to_owned()),
                (b.to_owned(), "dog.png".to_owned()),
            ],
        )
        .unwrap();
        assert!(!out.html.contains(c));
        assert!(out.html.contains(a) && out.html.contains(b));
        assert_eq!(out.text, "hi[cat.png][alt text]");
    }
}
