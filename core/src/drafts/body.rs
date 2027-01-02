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
use crate::drafts::signature_profile;
use crate::drafts::signatures::{MAX_SIGNATURE_HTML_BYTES, SignatureEditorMode};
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
    "hr",
    "strong",
    "b",
    "em",
    "i",
    "u",
    "s",
    "strike",
    "del",
    "code",
    "pre",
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
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    "caption",
];
const TABLE_TAGS: &[&str] = &[
    "table", "thead", "tbody", "tfoot", "tr", "th", "td", "caption",
];
const MAX_TABLE_COLSPAN: u32 = 50;
const MAX_TABLE_ROWSPAN: u32 = 200;
const MIN_TABLE_COLWIDTH: u32 = 24;
const MAX_TABLE_COLWIDTH: u32 = 2000;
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
// Subtle pastel cell tints for composer/template data tables. Distinct from
// default `<th>` background (`#f9fafb`) so Edit-as-New tells default headers
// apart from explicitly shaded gray cells.
const TABLE_CELL_BG_COLORS: &[(&str, &str)] = &[
    ("gray", "#f3f4f6"),
    ("blue", "#eff6ff"),
    ("green", "#f0fdf4"),
    ("yellow", "#fefce8"),
    ("red", "#fef2f2"),
    ("purple", "#faf5ff"),
];

// Cross-platform email-safe font stacks. Stored HTML keeps the short key only;
// outgoing email expands it to a fallback stack so recipients across OSes see
// a consistent style without embedding or referencing remote fonts.
const FONT_FAMILIES: &[(&str, &str)] = &[
    (
        "sans",
        "-apple-system,BlinkMacSystemFont,'Segoe UI','PingFang SC','Microsoft YaHei',sans-serif",
    ),
    (
        "serif",
        "'Songti SC','SimSun','Noto Serif CJK SC',Georgia,serif",
    ),
    (
        "fangsong",
        "'FangSong_GB2312','FangSong','STFangsong','FZFangSong-Z02S','FZFangSong-Z02',fangsong,serif",
    ),
    (
        "kai",
        "'Kaiti SC','STKaiti','KaiTi','Noto Serif CJK SC',serif",
    ),
    ("mono", "'SF Mono',Menlo,Consolas,'Courier New',monospace"),
    ("arial", "Arial,'Helvetica Neue',Helvetica,sans-serif"),
    ("georgia", "Georgia,'Songti SC','SimSun',serif"),
    (
        "times",
        "'Times New Roman',Times,'Songti SC','SimSun',serif",
    ),
    ("verdana", "Verdana,Geneva,sans-serif"),
];

const FONT_SIZES: &[&str] = &["12", "14", "16", "18", "20", "24", "28"];

fn palette_color<'a>(palette: &'a [(&str, &str)], name: &str) -> Option<&'a str> {
    palette
        .iter()
        .find_map(|(key, color)| (*key == name).then_some(*color))
}

/// The palette name whose fixed color a style declaration carries, so an
/// "edit as new" draft gets the same controlled color back as an editor attribute.
fn palette_name(palette: &'static [(&str, &str)], value: &str) -> Option<&'static str> {
    palette
        .iter()
        .find_map(|(key, color)| value.trim().eq_ignore_ascii_case(color).then_some(*key))
}

const CUSTOM_FONT_PREFIX: &str = "family:";
const MAX_CUSTOM_FONT_CHARS: usize = 80;
const DISALLOWED_CUSTOM_FONTS: &[&str] = &[
    "inherit",
    "initial",
    "unset",
    "revert",
    "revert-layer",
    "default",
    "serif",
    "sans-serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
    "math",
    "emoji",
    "fangsong",
    "ui-serif",
    "ui-sans-serif",
    "ui-monospace",
    "ui-rounded",
    "-apple-system",
    "blinkmacsystemfont",
];

fn font_family(name: &str) -> Option<&'static str> {
    FONT_FAMILIES
        .iter()
        .find_map(|(key, stack)| (*key == name).then_some(*stack))
}

fn valid_custom_font_family(family: &str) -> Option<&str> {
    if family.is_empty() || family != family.trim() {
        return None;
    }
    if family.chars().count() > MAX_CUSTOM_FONT_CHARS {
        return None;
    }
    if family
        .chars()
        .any(|c| c.is_control() || ",\"'\\;{}()<>".contains(c))
    {
        return None;
    }
    if DISALLOWED_CUSTOM_FONTS
        .iter()
        .any(|keyword| family.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(family)
}

fn custom_font_family(value: &str) -> Option<&str> {
    value
        .strip_prefix(CUSTOM_FONT_PREFIX)
        .and_then(valid_custom_font_family)
}

fn allowed_data_font(value: &str) -> bool {
    font_family(value).is_some() || custom_font_family(value).is_some()
}

fn email_font_stack(value: &str) -> Option<Cow<'static, str>> {
    if let Some(stack) = font_family(value) {
        return Some(Cow::Borrowed(stack));
    }
    let family = custom_font_family(value)?;
    Some(Cow::Owned(format!("'{family}',sans-serif")))
}

/// The font key whose fixed stack a style declaration carries.
fn font_key(value: &str) -> Option<&'static str> {
    // CSS serialization may quote font names with either quote style.
    let normalize = |text: &str| {
        text.chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '\'' | '"'))
            .collect::<String>()
            .to_ascii_lowercase()
    };
    let value = normalize(value);
    FONT_FAMILIES
        .iter()
        .find_map(|(key, stack)| (normalize(stack) == value).then_some(*key))
}

/// Recovers either a preset key or MailX's emitted custom font (`'<Family>',sans-serif`)
/// from an outgoing inline `font-family` style declaration during Edit-as-New.
fn recover_style_font(value: &str) -> Option<Cow<'static, str>> {
    if let Some(key) = font_key(value) {
        return Some(Cow::Borrowed(key));
    }
    let mut parts = value.split(',');
    let first = parts.next()?.trim();
    let second = parts.next()?.trim();
    if parts.next().is_some() || !second.eq_ignore_ascii_case("sans-serif") {
        return None;
    }
    let unquoted = ['\'', '"']
        .into_iter()
        .find_map(|quote| first.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(first);
    let family = valid_custom_font_family(unquoted)?;
    Some(Cow::Owned(format!("{CUSTOM_FONT_PREFIX}{family}")))
}

fn escape_attr_amp(value: &str) -> Cow<'_, str> {
    if value.contains(['&', '"']) {
        Cow::Owned(value.replace('&', "&amp;").replace('"', "&quot;"))
    } else {
        Cow::Borrowed(value)
    }
}

fn font_size(value: &str) -> Option<&'static str> {
    FONT_SIZES.iter().copied().find(|size| *size == value)
}

/// A pixel font size the editor palette knows (`font-size:18px`).
fn font_size_px(value: &str) -> Option<&'static str> {
    let size = value.trim().strip_suffix("px")?.trim();
    font_size(size)
}

/// One declaration of a `style` attribute, matched by property name.
fn style_property<'a>(style: &'a str, property: &str) -> Option<&'a str> {
    style.split(';').find_map(|declaration| {
        let (name, value) = declaration.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case(property)
            .then(|| value.trim())
    })
}

/// Reads a block indent level from the style MailX writes for it
/// (`margin:0 0 0 2em` or `margin-left:2em`).
fn style_indent(style: &str) -> Option<u8> {
    let length = style_property(style, "margin")
        .and_then(|value| {
            let parts: Vec<&str> = value.split_whitespace().collect();
            (parts.len() == 4 && parts[..3].iter().all(|part| *part == "0")).then(|| parts[3])
        })
        .or_else(|| style_property(style, "margin-left"))?;
    let ems: f64 = length.trim().strip_suffix("em")?.trim().parse().ok()?;
    let level = ems / 2.0;
    (level.fract() == 0.0 && (1.0..=f64::from(MAX_BLOCK_INDENT)).contains(&level))
        .then_some(level as u8)
}

fn push_style(style: &mut String, declaration: &str) {
    if !style.is_empty() {
        style.push(';');
    }
    style.push_str(declaration);
}

fn alignment(value: &str) -> Option<&str> {
    matches!(value, "center" | "right").then_some(value)
}

/// A horizontal rule's stored thickness: 1–10 px so a line cannot become a block.
fn rule_height(value: &str) -> Option<String> {
    let px = value.trim().strip_suffix("px")?;
    bounded_digits(px, 1, 10).map(|n| format!("{n}px"))
}

/// A horizontal rule's stored length: 1–4096 px, or 1–100 % of the available width.
fn rule_width(value: &str) -> Option<String> {
    let value = value.trim();
    if let Some(percent) = value.strip_suffix('%') {
        return bounded_digits(percent, 1, 100).map(|n| format!("{n}%"));
    }
    let px = value.strip_suffix("px")?;
    bounded_digits(px, 1, 4096).map(|n| format!("{n}px"))
}

/// A horizontal rule's stored colour. Only hex, `rgb()` and a fully opaque `rgba()` are
/// accepted, always normalised to lowercase `#rrggbb`, so the value round-trips through the
/// editor and can never carry quotes, named colours or other CSS.
fn rule_color(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() > 40 {
        return None;
    }
    if let Some(hex) = value.strip_prefix('#') {
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let hex = hex.to_ascii_lowercase();
        return match hex.len() {
            3 => Some(format!(
                "#{}",
                hex.chars().flat_map(|c| [c, c]).collect::<String>()
            )),
            6 => Some(format!("#{hex}")),
            _ => None,
        };
    }
    let lower = value.to_ascii_lowercase();
    let (inner, with_alpha) = if let Some(rest) = lower.strip_prefix("rgba(") {
        (rest.strip_suffix(')')?, true)
    } else if let Some(rest) = lower.strip_prefix("rgb(") {
        (rest.strip_suffix(')')?, false)
    } else {
        return None;
    };
    let parts: Vec<&str> = inner
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() != if with_alpha { 4 } else { 3 } {
        return None;
    }
    let mut channels = [0u8; 3];
    for (slot, part) in channels.iter_mut().zip(&parts) {
        if !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    if with_alpha && !matches!(parts[3], "1" | "1.0" | "100%") {
        return None;
    }
    Some(format!(
        "#{:02x}{:02x}{:02x}",
        channels[0], channels[1], channels[2]
    ))
}

/// Reads the controlled parts of an outgoing rule's inline style: what `rule_email_style`
/// wrote, so `Mode::EditAsNew` can rebuild the editor attributes from a sent message.
fn rule_from_style(
    style: &str,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<&'static str>,
) {
    let border = style_property(style, "border-top");
    let color = style_property(style, "border-top-color")
        .and_then(rule_color)
        .or_else(|| border.and_then(|value| value.split_whitespace().find_map(rule_color)));
    let height = style_property(style, "border-top-width")
        .and_then(rule_height)
        .or_else(|| border.and_then(|value| value.split_whitespace().find_map(rule_height)));
    let width = style_property(style, "width").and_then(rule_width);
    let align = match style_property(style, "margin")
        .map(|margin| margin.split_whitespace().collect::<Vec<_>>())
    {
        Some(parts) if parts.len() == 2 && parts[1].eq_ignore_ascii_case("auto") => Some("center"),
        Some(parts)
            if parts.len() == 4
                && parts[1].eq_ignore_ascii_case("auto")
                && parts[3].eq_ignore_ascii_case("auto") =>
        {
            Some("center")
        }
        Some(parts) if parts.len() == 4 && parts[3].eq_ignore_ascii_case("auto") => Some("right"),
        _ => None,
    };
    // The plain rule's outgoing style is the default look; reading it back as explicit
    // attributes would pin it to a fixed grey that no longer follows the theme.
    if width.is_none()
        && align.is_none()
        && color.as_deref() == Some("#d1d5db")
        && height.as_deref() == Some("1px")
    {
        return (None, None, None, None);
    }
    (color, width, height, align)
}

/// The style an outgoing message carries for a horizontal rule. A plain rule keeps
/// the fixed full-width grey line; a rule pasted with a length, colour, thickness
/// or alignment writes those out instead.
fn rule_email_style(
    color: Option<&str>,
    width: Option<&str>,
    height: Option<&str>,
    align: Option<&str>,
) -> String {
    let mut style = format!(
        "border:none;border-top:{} solid {}",
        height.unwrap_or("1px"),
        color.unwrap_or("#d1d5db")
    );
    if let Some(width) = width {
        push_style(&mut style, &format!("width:{width}"));
        push_style(&mut style, "max-width:100%");
    }
    let margin = match (width, align) {
        (Some(_), Some("center")) => "margin:12px auto",
        (Some(_), Some("right")) => "margin:12px 0 12px auto",
        _ => "margin:12px 0",
    };
    push_style(&mut style, margin);
    style
}

fn alignment_ci(value: &str) -> Option<&'static str> {
    let trimmed = value.trim();
    if trimmed.eq_ignore_ascii_case("center") {
        Some("center")
    } else if trimmed.eq_ignore_ascii_case("right") {
        Some("right")
    } else {
        None
    }
}

fn bounded_u32(value: &str, min: u32, max: u32) -> Option<u32> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value
        .parse::<u32>()
        .ok()
        .filter(|n| (min..=max).contains(n))
}

fn parse_colwidth(value: &str, max_cols: u32) -> Option<Vec<u32>> {
    let max_cols = max_cols.clamp(1, MAX_TABLE_COLSPAN) as usize;
    let mut widths = Vec::new();
    for part in value.split(',') {
        if widths.len() >= max_cols {
            return None;
        }
        let trimmed = part.trim();
        let width = if trimmed == "0" {
            0
        } else {
            bounded_u32(trimmed, MIN_TABLE_COLWIDTH, MAX_TABLE_COLWIDTH)?
        };
        widths.push(width);
    }
    (!widths.is_empty() && widths.iter().any(|&w| w > 0)).then_some(widths)
}

fn format_colwidth(widths: &[u32]) -> String {
    widths
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn parse_px_colwidth(value: &str) -> Option<u32> {
    let trimmed = value.trim();
    let digits = trimmed
        .strip_suffix("px")
        .or_else(|| trimmed.strip_suffix("PX"))
        .unwrap_or(trimmed);
    bounded_u32(digits, MIN_TABLE_COLWIDTH, MAX_TABLE_COLWIDTH)
}

const MAX_BLOCK_INDENT: u8 = 6;

fn block_indent(value: &str) -> Option<u8> {
    let [byte] = value.as_bytes() else {
        return None;
    };
    let level = byte.checked_sub(b'0')?;
    (1..=MAX_BLOCK_INDENT).contains(&level).then_some(level)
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

/// The canonical id of a `<div data-mailx-signature>` whose id is a non-empty
/// UUID. An empty id is an ordinary div: it never gets the signature profile.
fn signature_block_id(element: ElementRef<'_>) -> Option<String> {
    if element.value().name() != "div" {
        return None;
    }
    let raw = element.value().attr("data-mailx-signature")?;
    let id = Uuid::parse_str(raw.trim()).ok()?;
    Some(id.to_string())
}

/// Whether the block itself declares the HTML-source editor. Only the exact
/// value counts; every other spelling is an ordinary visual block.
fn signature_block_declares_source(element: ElementRef<'_>) -> bool {
    element.value().attr("data-mailx-signature-mode") == Some("source")
}

/// A block that may carry tables and controlled inline styles.
/// `source_ids` holds saved signatures whose editor is the HTML source one, so
/// a block whose mode attribute went missing still keeps its content. A forged
/// block only changes its own appearance: its contents still pass the same
/// profile, which cannot script, load a remote resource or position anything.
fn source_signature_block(
    element: ElementRef<'_>,
    source_ids: Option<&HashSet<String>>,
) -> Option<String> {
    let id = signature_block_id(element)?;
    (signature_block_declares_source(element) || source_ids.is_some_and(|ids| ids.contains(&id)))
        .then_some(id)
}

/// An isolated rich-HTML block authored via MCP / AI (`<div data-mailx-html-block>`).
/// Passes the stricter `StyleProfileMode::RichBlock` passive vocabulary.
fn is_rich_html_block(element: ElementRef<'_>) -> bool {
    element.value().name() == "div" && element.value().attr("data-mailx-html-block").is_some()
}

/// Strips `data-mailx-signature` and `data-mailx-signature-mode` attributes
/// from agent-supplied HTML so tools cannot forge saved source-signature
/// markup. When updating an existing draft (`existing_draft_html = Some`),
/// top-level `<div data-mailx-signature="...">` blocks whose serialized
/// subtree matches a stored top-level signature block byte-for-byte are kept
/// intact; all other occurrences (created, modified, or nested) have their
/// signature marker attributes removed.
pub(crate) fn sanitize_agent_signature_markup(
    html: &str,
    existing_draft_html: Option<&str>,
) -> String {
    if !html.to_ascii_lowercase().contains("data-mailx-signature") {
        return html.to_owned();
    }
    let mut allowed_top_signatures: HashMap<String, usize> = HashMap::new();
    if let Some(existing) = existing_draft_html {
        let existing_doc = Html::parse_fragment(existing);
        for node in top_level_nodes(&existing_doc) {
            if ElementRef::wrap(node).is_some_and(is_signature_div) {
                *allowed_top_signatures
                    .entry(serialize_subtree(node))
                    .or_insert(0) += 1;
            }
        }
    }
    let mut document = Html::parse_fragment(html);
    let mut kept_sig_ids: HashSet<ego_tree::NodeId> = HashSet::new();
    if !allowed_top_signatures.is_empty() {
        for node in top_level_nodes(&document) {
            if ElementRef::wrap(node).is_some_and(is_signature_div) {
                let serialized = serialize_subtree(node);
                if let Some(remaining) = allowed_top_signatures.get_mut(&serialized)
                    && *remaining > 0
                {
                    *remaining -= 1;
                    kept_sig_ids.insert(node.id());
                }
            }
        }
    }
    let ids: Vec<_> = document
        .tree
        .root()
        .descendants()
        .map(|node| node.id())
        .collect();
    for id in ids {
        if kept_sig_ids.contains(&id) {
            continue;
        }
        if let Some(mut node) = document.tree.get_mut(id)
            && let Node::Element(element) = node.value()
        {
            element.attrs.retain(|(name, _)| {
                !matches!(
                    name.local.as_ref(),
                    "data-mailx-signature" | "data-mailx-signature-mode"
                )
            });
        }
    }
    document.root_element().inner_html()
}

/// Wraps agent-supplied rich HTML in `<div data-mailx-html-block="">...</div>`.
/// Already-wrapped `<div data-mailx-html-block>` elements are never
/// double-wrapped. When `preserve_existing_structure` is true (`draft_update`),
/// top-level `<div data-mailx-signature>` and `<blockquote>` elements are left
/// outside the wrapper so updating a draft does not swallow its existing
/// signature or reply quote into a read-only atom; when false (`draft_create` /
/// `draft_reply`), agent-authored top-level `<blockquote>` callouts are wrapped
/// inside the rich HTML block so their passive inline styles survive.
pub(crate) fn wrap_rich_html_block(html: &str, preserve_existing_structure: bool) -> String {
    let trimmed = html.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let document = Html::parse_fragment(trimmed);
    let nodes = top_level_nodes(&document);
    let mut out = String::new();
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        let segment = run.trim();
        if !segment.is_empty() {
            out.push_str("<div data-mailx-html-block=\"\">");
            out.push_str(segment);
            out.push_str("</div>");
        }
        run.clear();
    };
    for node in nodes {
        if let Some(el) = ElementRef::wrap(node)
            && (is_rich_html_block(el)
                || (preserve_existing_structure
                    && (is_signature_div(el) || el.value().name() == "blockquote")))
        {
            flush(&mut run, &mut out);
            out.push_str(&serialize_subtree(node));
            continue;
        }
        run.push_str(&serialize_subtree(node));
    }
    flush(&mut run, &mut out);
    out
}

const MAX_BLOCKQUOTE_PARTITION_DEPTH: usize = 8;

enum SpecialBlock {
    SourceSignature {
        id: String,
        style_mode: signature_profile::StyleProfileMode,
    },
    RichHtml,
}

fn special_block(
    element: ElementRef<'_>,
    source_ids: Option<&HashSet<String>>,
    depth: usize,
) -> Option<SpecialBlock> {
    // Only a top-level source signature may use the source-signature path;
    // nested `<div data-mailx-signature>` inside `<blockquote>` always crosses
    // the strict composer profile. During normalization (`source_ids: Some`),
    // only saved user source signatures in `source_ids` receive the full
    // `Signature` CSS profile; any self-declared/unverified UUID is hardened
    // with `RichBlock`.
    if depth == 0
        && let Some(id) = source_signature_block(element, source_ids)
    {
        let style_mode = match source_ids {
            Some(ids) if !ids.contains(&id) => signature_profile::StyleProfileMode::RichBlock,
            _ => signature_profile::StyleProfileMode::Signature,
        };
        return Some(SpecialBlock::SourceSignature { id, style_mode });
    }
    if is_rich_html_block(element) {
        return Some(SpecialBlock::RichHtml);
    }
    None
}

fn contains_special_block(
    nodes: &[ego_tree::NodeRef<'_, Node>],
    source_ids: Option<&HashSet<String>>,
    depth: usize,
) -> bool {
    for &node in nodes {
        let Some(element) = ElementRef::wrap(node) else {
            continue;
        };
        if special_block(element, source_ids, depth).is_some() {
            return true;
        }
        if depth < MAX_BLOCKQUOTE_PARTITION_DEPTH && element.value().name() == "blockquote" {
            let children: Vec<_> = node.children().collect();
            if contains_special_block(&children, source_ids, depth + 1) {
                return true;
            }
        }
    }
    false
}

/// Tags shared by the composer and a source signature.
fn signature_tag_allowed(tag: &str) -> bool {
    TAGS.contains(&tag) || signature_profile::EXTRA_TAGS.contains(&tag)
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

fn is_top_level_element(element: ElementRef<'_>) -> bool {
    match element.parent() {
        None => true,
        Some(parent) => match ElementRef::wrap(parent) {
            None => true,
            Some(parent_el) => parent_el.value().name() == "html",
        },
    }
}

fn is_top_level_signature_div(element: ElementRef<'_>) -> bool {
    is_signature_div(element) && is_top_level_element(element)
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

/// True when `element` sits inside the draft's own top-level signature block
/// (as opposed to a quoted signature preserved inside a `<blockquote>`).
fn inside_own_signature(element: ElementRef<'_>) -> bool {
    let mut current = element.parent();
    while let Some(node) = current {
        if let Some(el) = ElementRef::wrap(node)
            && is_top_level_signature_div(el)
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
        if exclude_signature && inside_own_signature(element) {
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

/// Number of `<td>` / `<th>` cells outside the draft's own top-level
/// `<div data-mailx-signature>` blocks.
pub(crate) fn table_cells_outside_signature(html: &str) -> usize {
    let document = Html::parse_fragment(html);
    document
        .tree
        .nodes()
        .filter(|node| {
            ElementRef::wrap(*node).is_some_and(|el| {
                matches!(el.value().name(), "td" | "th") && !inside_own_signature(el)
            })
        })
        .count()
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

/// Default short light-blue divider placed above visual signatures. Attribute
/// order matches both our serializer and Tiptap's `MailHorizontalRule.renderHTML`
/// so an untouched signature block keeps matching `expectedSignatureRef`.
pub(crate) const DEFAULT_SIGNATURE_DIVIDER_HTML: &str =
    "<hr data-rule-color=\"#b5c4df\" data-rule-width=\"210px\" data-rule-height=\"1px\">";

fn first_line_text_before_br(el: ElementRef<'_>) -> Option<String> {
    let mut text = String::new();
    let mut stack: Vec<ego_tree::NodeRef<'_, Node>> = el.children().rev().collect();
    while let Some(node) = stack.pop() {
        match node.value() {
            Node::Text(t) => text.push_str(&t.text),
            Node::Element(child) => {
                let tag = child.name();
                if tag == "br" {
                    break;
                }
                if tag == "img" {
                    return None;
                }
                stack.extend(node.children().rev());
            }
            _ => {}
        }
    }
    Some(text)
}

fn is_text_divider_line(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed == "--" {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix("--")
        && rest.chars().next().is_some_and(char::is_whitespace)
    {
        return true;
    }
    trimmed.chars().count() >= 2
        && trimmed
            .chars()
            .all(|c| matches!(c, '-' | '_' | '—' | '─' | '━'))
}

fn inspect_leading_nodes(nodes: &[ego_tree::NodeRef<'_, Node>]) -> Option<bool> {
    for &node in nodes {
        if let Node::Text(text) = node.value() {
            if text.text.trim().is_empty() {
                continue;
            }
            return Some(true);
        }
        let Some(el) = ElementRef::wrap(node) else {
            continue;
        };
        let tag = el.value().name();
        if tag == "hr" {
            return Some(false);
        }
        if is_empty_paragraph(node) {
            continue;
        }
        if tag == "div" {
            if has_block_children(el) {
                let children: Vec<_> = node.children().collect();
                if let Some(result) = inspect_leading_nodes(&children) {
                    return Some(result);
                }
                continue;
            }
            let has_img = el
                .descendants()
                .any(|d| ElementRef::wrap(d).is_some_and(|e| e.value().name() == "img"));
            if !has_img && el.text().all(|s| s.trim().is_empty()) {
                continue;
            }
            let Some(line) = first_line_text_before_br(el) else {
                return Some(true);
            };
            if line.trim().is_empty() {
                return Some(true);
            }
            return Some(!is_text_divider_line(&line));
        }
        if tag == "p" {
            let Some(line) = first_line_text_before_br(el) else {
                return Some(true);
            };
            if line.trim().is_empty() {
                return Some(true);
            }
            return Some(!is_text_divider_line(&line));
        }
        return Some(true);
    }
    None
}

/// Returns `true` only when `html` has at least one meaningful node and its
/// first meaningful node is not already a horizontal or text divider.
fn should_prepend_signature_divider(html: &str) -> bool {
    let document = Html::parse_fragment(html);
    inspect_leading_nodes(&top_level_nodes(&document)).unwrap_or(false)
}

/// Wraps normalized signature HTML in a controlled signature block container.
/// The mode tells the draft and outgoing serializers whether the contents may
/// use the source profile. When `include_divider` is true, non-empty visual
/// signatures that do not already begin with a divider get
/// `DEFAULT_SIGNATURE_DIVIDER_HTML` inside the block so swapping or removing
/// the signature cleans it up too.
pub(crate) fn signature_block_html(
    signature_id: &str,
    sig_body_html: &str,
    mode: SignatureEditorMode,
    include_divider: bool,
) -> String {
    let trimmed = sig_body_html.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let prefix = if include_divider
        && mode == SignatureEditorMode::Visual
        && should_prepend_signature_divider(trimmed)
    {
        DEFAULT_SIGNATURE_DIVIDER_HTML
    } else {
        ""
    };
    format!(
        "<div data-mailx-signature=\"{signature_id}\" data-mailx-signature-mode=\"{}\">{prefix}{trimmed}</div>",
        mode.as_str()
    )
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

const FINGERPRINT_FORMAT_ATTRS: &[&str] = &[
    "data-align",
    "data-indent",
    "data-first-indent",
    "data-color",
    "data-highlight",
    "data-font",
    "data-size",
    "data-bg",
    "data-rule-color",
    "data-rule-width",
    "data-rule-height",
];

#[derive(Default)]
struct FingerprintState {
    text_part: String,
    text_chars: usize,
    images: usize,
    table_cells: usize,
    format_parts: Vec<String>,
}

fn walk_fingerprint_node(
    node: ego_tree::NodeRef<'_, Node>,
    state: &mut FingerprintState,
    is_top_level: bool,
) {
    match node.value() {
        Node::Text(text) => {
            for c in text.text.chars() {
                if !fingerprint_ignored(c) {
                    state.text_part.push(c);
                    state.text_chars += 1;
                }
            }
        }
        Node::Element(_) => {
            let Some(el) = ElementRef::wrap(node) else {
                return;
            };
            if is_top_level && is_signature_div(el) {
                return;
            }
            let tag = el.value().name();
            if tag == "img"
                && el
                    .value()
                    .attr("src")
                    .is_some_and(|src| src.starts_with("cid:"))
            {
                state.images += 1;
            }
            if matches!(tag, "td" | "th") {
                state.table_cells += 1;
            }
            let start_offset = state.text_chars;
            // A chip's label is display text in the UI language, and a
            // value the app filled stays out until the user edits it.
            if !app_variable(el) {
                for child in node.children() {
                    walk_fingerprint_node(child, state, false);
                }
            }
            let span_len = state.text_chars - start_offset;
            if matches!(tag, "u" | "s" | "strike" | "del") {
                let canon = if tag == "u" { "u" } else { "s" };
                state
                    .format_parts
                    .push(format!("{canon}@{start_offset}:{span_len}"));
            }
            for &attr in FINGERPRINT_FORMAT_ATTRS {
                if let Some(val) = el.value().attr(attr).filter(|v| !v.is_empty()) {
                    state
                        .format_parts
                        .push(format!("{attr}={val}@{start_offset}:{span_len}"));
                }
            }
        }
        _ => {}
    }
}

/// A short fingerprint of what the user can change in a draft: the subject,
/// the body text outside signature blocks (a variable chip's label, which
/// follows the UI language, does not count), how many `cid:` images sit outside
/// them, how many regular attachments a template brought in, how many
/// template-added recipients remain in the draft, table cell count, and
/// controlled rich-text formatting outside signature blocks.
/// Whitespace is ignored so an editor round trip keeps it. The frontend
/// computes the same value (`draft-html.ts`); keep them in step.
pub(crate) fn untouched_fingerprint(
    subject: &str,
    body_html: &str,
    template_files: usize,
    template_recipients: usize,
) -> String {
    let document = Html::parse_fragment(body_html);
    let mut state = FingerprintState::default();
    for node in top_level_nodes(&document) {
        walk_fingerprint_node(node, &mut state, true);
    }
    let mut canonical: String = subject
        .chars()
        .filter(|c| !fingerprint_ignored(*c))
        .collect();
    canonical.push('\u{1f}');
    canonical.push_str(&state.text_part);
    canonical.push('\u{1f}');
    canonical.push_str(&state.images.to_string());
    if template_files > 0 {
        canonical.push('\u{1f}');
        canonical.push_str(&template_files.to_string());
    }
    if template_recipients > 0 {
        canonical.push('\u{1f}');
        canonical.push('r');
        canonical.push_str(&template_recipients.to_string());
    }
    if state.table_cells > 0 {
        canonical.push('\u{1f}');
        canonical.push('t');
        canonical.push_str(&state.table_cells.to_string());
    }
    if !state.format_parts.is_empty() {
        canonical.push('\u{1f}');
        canonical.push('f');
        canonical.push_str(&state.format_parts.join(","));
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
    // Source signature blocks keep their own tags, attributes and styles; a
    // dangling `cid:` image is removed there too.
    let html = serialize_document_with_signatures(&document, Mode::Draft, Some(&known));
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

/// Test entry point: a draft with no known source signatures.
#[cfg(test)]
pub(crate) fn normalize(html: &str) -> Result<NormalizedBody, AppError> {
    normalize_with_source_ids(html, &HashSet::new())
}

/// Normalizes a draft body. Source signature blocks and `<div data-mailx-html-block>`
/// blocks at top level or nested inside `<blockquote>` (up to depth 8) keep their
/// controlled passive profile; everything else crosses the strict composer profile.
pub(crate) fn normalize_with_source_ids(
    html: &str,
    source_signature_ids: &HashSet<String>,
) -> Result<NormalizedBody, AppError> {
    if html.len() > MAX_HTML_BYTES || html.contains('\0') {
        return Err(AppError::validation("draft.bodyHtml"));
    }
    let document = Html::parse_fragment(html);
    let nodes = top_level_nodes(&document);
    let html = if contains_special_block(&nodes, Some(source_signature_ids), 0) {
        normalize_partitioned_nodes(&nodes, source_signature_ids, 0)
    } else {
        // Without a special block this is exactly one sanitize + serialize pass,
        // so existing drafts keep their byte-for-byte canonical form.
        let clean = sanitize(html);
        let document = Html::parse_fragment(&clean);
        serialize(&document, Mode::Draft, None, usize::MAX, None, None)
    };
    if html.len() > MAX_HTML_BYTES {
        return Err(AppError::validation("draft.bodyHtml"));
    }
    let document = Html::parse_fragment(&html);
    let text = plain_text(&document, &|_| None)?;
    Ok(NormalizedBody { html, text })
}

fn normalize_partitioned_nodes(
    nodes: &[ego_tree::NodeRef<'_, Node>],
    source_signature_ids: &HashSet<String>,
    depth: usize,
) -> String {
    let allow_signature_block = depth == 0;
    let mut out = String::new();
    let mut run = String::new();
    for &node in nodes {
        if let Some(element) = ElementRef::wrap(node) {
            if let Some(block) = special_block(element, Some(source_signature_ids), depth) {
                if !run.is_empty() {
                    out.push_str(&normalize_run(&run, allow_signature_block));
                    run.clear();
                }
                out.push_str(&serialize_special_block(node, block, Mode::Draft, None));
                continue;
            }
            if depth < MAX_BLOCKQUOTE_PARTITION_DEPTH && element.value().name() == "blockquote" {
                let children: Vec<_> = node.children().collect();
                if contains_special_block(&children, Some(source_signature_ids), depth + 1) {
                    if !run.is_empty() {
                        out.push_str(&normalize_run(&run, allow_signature_block));
                        run.clear();
                    }
                    out.push_str("<blockquote>");
                    out.push_str(&normalize_partitioned_nodes(
                        &children,
                        source_signature_ids,
                        depth + 1,
                    ));
                    out.push_str("</blockquote>");
                    continue;
                }
            }
        }
        run.push_str(&serialize_subtree(node));
    }
    if !run.is_empty() {
        out.push_str(&normalize_run(&run, allow_signature_block));
    }
    out
}

/// The strict pass over a run of ordinary nodes. Nested runs inside `<blockquote>`
/// disable `data-mailx-signature` markers so forged nested signatures cross the
/// strict composer profile.
fn normalize_run(raw: &str, allow_signature_block: bool) -> String {
    let clean = sanitize_with_signature(raw, allow_signature_block);
    let document = Html::parse_fragment(&clean);
    serialize(&document, Mode::Draft, None, usize::MAX, None, None)
}

fn sanitize(html: &str) -> String {
    sanitize_with_signature(html, true)
}

fn sanitize_with_signature(html: &str, allow_signature_block: bool) -> String {
    let mut tag_attrs = [
        ("a", HashSet::from(["href"])),
        ("ol", HashSet::from(["start"])),
        (
            "p",
            HashSet::from(["data-align", "data-indent", "data-first-indent"]),
        ),
        ("h1", HashSet::from(["data-align", "data-indent"])),
        ("h2", HashSet::from(["data-align", "data-indent"])),
        ("h3", HashSet::from(["data-align", "data-indent"])),
        (
            "span",
            HashSet::from([
                "data-color",
                "data-font",
                "data-size",
                "data-mailx-var",
                "data-mailx-value",
                "data-fallback",
                "data-mailx-filled",
            ]),
        ),
        ("mark", HashSet::from(["data-highlight"])),
        (
            "hr",
            HashSet::from([
                "data-align",
                "data-rule-color",
                "data-rule-width",
                "data-rule-height",
            ]),
        ),
        ("img", HashSet::from(["src", "alt", "width", "height"])),
        (
            "td",
            HashSet::from([
                "colspan",
                "rowspan",
                "data-bg",
                "data-colwidth",
                "data-align",
                "align",
            ]),
        ),
        (
            "th",
            HashSet::from([
                "colspan",
                "rowspan",
                "data-bg",
                "data-colwidth",
                "data-align",
                "align",
            ]),
        ),
    ]
    .into_iter()
    .collect::<HashMap<_, _>>();
    if allow_signature_block {
        tag_attrs.insert(
            "div",
            HashSet::from(["data-mailx-signature", "data-mailx-signature-mode"]),
        );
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
            // Only a visual block keeps its mode through the strict pass: a
            // source block never reaches it, and a nested one must not.
            ("div", "data-mailx-signature-mode") if allow_signature_block => {
                (value == "visual").then_some(Cow::Borrowed("visual"))
            }
            ("a", "href") => allowed_href(value).map(Cow::Borrowed),
            ("ol", "start") => value
                .trim()
                .parse::<i64>()
                .ok()
                .map(|n| Cow::Owned(n.to_string())),
            ("p" | "h1" | "h2" | "h3", "data-align") => alignment(value).map(Cow::Borrowed),
            ("p" | "h1" | "h2" | "h3", "data-indent") => {
                block_indent(value).map(|_| Cow::Borrowed(value))
            }
            // One level only: the first line starts two characters in.
            ("p", "data-first-indent") => (value == "1").then_some(Cow::Borrowed("1")),
            ("span", "data-color") if palette_color(TEXT_COLORS, value).is_some() => {
                Some(Cow::Borrowed(value))
            }
            ("span", "data-font") if allowed_data_font(value) => Some(Cow::Borrowed(value)),
            ("span", "data-size") if font_size(value).is_some() => Some(Cow::Borrowed(value)),
            ("span", "data-mailx-var") if TemplateVariable::parse(value).is_some() => {
                Some(Cow::Borrowed(value))
            }
            ("span", "data-fallback") => clean_fallback(value).map(Cow::Owned),
            ("span", "data-mailx-value") => Some(Cow::Borrowed(value)),
            ("span", "data-mailx-filled") => Some(Cow::Borrowed("")),
            ("mark", "data-highlight") if palette_color(HIGHLIGHT_COLORS, value).is_some() => {
                Some(Cow::Borrowed(value))
            }
            ("hr", "data-align") => alignment(value).map(Cow::Borrowed),
            ("hr", "data-rule-color") => rule_color(value).map(Cow::Owned),
            ("hr", "data-rule-width") => rule_width(value).map(Cow::Owned),
            ("hr", "data-rule-height") => rule_height(value).map(Cow::Owned),
            ("img", "src") => cid_of(value).map(|_| Cow::Borrowed(value)),
            ("img", "alt") => Some(Cow::Owned(image_alt(value))),
            ("img", "width" | "height") => image_edge(value).map(|n| Cow::Owned(n.to_string())),
            ("td" | "th", "colspan") => {
                bounded_u32(value, 1, MAX_TABLE_COLSPAN).map(|n| Cow::Owned(n.to_string()))
            }
            ("td" | "th", "rowspan") => {
                bounded_u32(value, 1, MAX_TABLE_ROWSPAN).map(|n| Cow::Owned(n.to_string()))
            }
            ("td" | "th", "data-bg") if palette_color(TABLE_CELL_BG_COLORS, value).is_some() => {
                Some(Cow::Borrowed(value))
            }
            ("td" | "th", "data-colwidth") => parse_colwidth(value, MAX_TABLE_COLSPAN)
                .map(|widths| Cow::Owned(format_colwidth(&widths))),
            ("td" | "th", "data-align" | "align") => alignment_ci(value).map(Cow::Borrowed),
            _ => None,
        })
        .clean(html)
        .to_string()
}

/// Normalizes a standalone signature's HTML body (no nested signature blocks).
/// Visual signatures stay inside the composer whitelist they were written with
/// (without tables); source signatures keep layout tags, table attributes and
/// controlled inline styles. Which profile applies comes from the stored editor mode.
pub(crate) fn normalize_signature(
    html: &str,
    mode: SignatureEditorMode,
) -> Result<NormalizedBody, AppError> {
    match mode {
        SignatureEditorMode::Visual => {
            normalize_fragment(html, MAX_SIGNATURE_HTML_BYTES, "signature.bodyHtml", false)
        }
        SignatureEditorMode::Source => {
            if html.len() > MAX_SIGNATURE_HTML_BYTES || html.contains('\0') {
                return Err(AppError::validation("signature.bodyHtml"));
            }
            let document = Html::parse_fragment(html);
            let html = serialize_signature_children(document.tree.root(), None);
            if html.len() > MAX_SIGNATURE_HTML_BYTES {
                return Err(AppError::validation("signature.bodyHtml"));
            }
            let document = Html::parse_fragment(&html);
            let text = plain_text(&document, &|_| None)?;
            Ok(NormalizedBody { html, text })
        }
    }
}

/// A template body: the composer whitelist (including data tables) without signature blocks.
pub(crate) fn normalize_template(html: &str) -> Result<NormalizedBody, AppError> {
    normalize_fragment(html, MAX_TEMPLATE_HTML_BYTES, "template.bodyHtml", true)
}

fn normalize_fragment(
    html: &str,
    max_bytes: usize,
    field: &'static str,
    allow_tables: bool,
) -> Result<NormalizedBody, AppError> {
    if html.len() > max_bytes || html.contains('\0') {
        return Err(AppError::validation(field));
    }
    let clean = sanitize_with_signature(html, false);
    let document = Html::parse_fragment(&clean);
    let html = serialize_nodes(
        &top_level_nodes(&document),
        Mode::Draft,
        None,
        usize::MAX,
        None,
        None,
        allow_tables,
        false,
        None,
    );
    if html.len() > max_bytes {
        return Err(AppError::validation(field));
    }
    let text = plain_text(&Html::parse_fragment(&html), &|_| None)?;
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

/// The body an "edit as new" draft starts with: the message's own content,
/// without a quote wrapper or forwarding header. MailX's controlled inline
/// styles (text color, highlight, font, size, alignment, indents) are turned
/// back into the composer's editor attributes; anything else still crosses the
/// strict composer whitelist. Inline images the draft copied are rewritten to
/// the draft's own Content-IDs; other images keep their alt text.
pub(crate) fn edit_cached_source(
    html: Option<&str>,
    links: &[String],
    text: &str,
    images: &HashMap<String, String>,
) -> Quoted {
    let Some(html) = html else {
        let cut = text.len() > MAX_QUOTE_BYTES;
        return Quoted {
            html: bounded_plain_text_to_html(truncate(text, MAX_QUOTE_BYTES), MAX_QUOTE_BYTES),
            truncated: cut,
        };
    };
    let input_cut = html.len() > crate::mail::render::MAX_BODY_BYTES;
    let document = Html::parse_fragment(truncate(html, crate::mail::render::MAX_BODY_BYTES));
    let mut budget = MAX_QUOTE_BYTES;
    loop {
        let output = sanitize(&serialize(
            &document,
            Mode::EditAsNew,
            Some(links),
            budget,
            None,
            Some(images),
        ));
        if output.len() <= MAX_QUOTE_BYTES {
            return Quoted {
                html: output,
                truncated: input_cut || budget != MAX_QUOTE_BYTES,
            };
        }
        budget = budget.saturating_sub(output.len() - MAX_QUOTE_BYTES + 32);
    }
}

/// Quotes a user-selected plain-text excerpt from the original message.
pub(crate) fn quote_selected_text(text: &str) -> Quoted {
    let trimmed = text.trim();
    let cut = trimmed.len() > MAX_QUOTE_BYTES;
    Quoted {
        html: bounded_plain_text_to_html(truncate(trimmed, MAX_QUOTE_BYTES), MAX_QUOTE_BYTES),
        truncated: cut,
    }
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
    // A source signature block becomes a plain div that resets the outer
    // `pre-wrap`: its own table layout must not inherit editor whitespace.
    let body = serialize_document_with_signatures(&document, Mode::Email, None);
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
    /// The original's own body for an "edit as new" draft: no quote wrapper,
    /// and MailX's controlled inline styles become editor attributes again.
    EditAsNew,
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
                | "pre"
                | "hr"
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
            | "caption"
            | "colgroup"
            | "tbody"
            | "thead"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
            | "center"
            | "pre"
            | "hr"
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
    serialize_nodes(
        &top_level_nodes(document),
        mode,
        links,
        limit,
        known,
        images,
        true,
        false,
        None,
    )
}

fn direct_table_rows(table: ElementRef<'_>) -> Vec<(ElementRef<'_>, bool)> {
    let mut rows = Vec::new();
    for child in table.child_elements() {
        match child.value().name() {
            "tr" => rows.push((child, false)),
            "thead" => {
                for row in child.child_elements() {
                    if row.value().name() == "tr" {
                        rows.push((row, true));
                    }
                }
            }
            "tbody" | "tfoot" => {
                for row in child.child_elements() {
                    if row.value().name() == "tr" {
                        rows.push((row, false));
                    }
                }
            }
            _ => {}
        }
    }
    rows
}

fn has_visible_css_border(element: ElementRef<'_>) -> bool {
    let Some(style) = element.value().attr("style") else {
        return false;
    };
    for prop in [
        "border",
        "border-top",
        "border-right",
        "border-bottom",
        "border-left",
        "border-width",
    ] {
        if let Some(value) = style_property(style, prop) {
            let lower = value.trim().to_ascii_lowercase();
            if !lower.is_empty()
                && !matches!(lower.as_str(), "0" | "0px" | "none" | "hidden")
                && !lower.starts_with("0 ")
                && !lower.starts_with("0px ")
            {
                return true;
            }
        }
    }
    false
}

/// Distinguishes a genuine data table from an email layout wrapper when
/// quoting, forwarding or re-editing an incoming email. An outer wrapper table
/// that contains a nested table returns `false` so its shell unwraps and any
/// inner data table is evaluated on its own.
fn is_data_table(table: ElementRef<'_>) -> bool {
    if let Some(role) = table.value().attr("role") {
        let role = role.trim();
        if role.eq_ignore_ascii_case("presentation") || role.eq_ignore_ascii_case("none") {
            return false;
        }
    }
    if table
        .descendants()
        .skip(1)
        .any(|node| ElementRef::wrap(node).is_some_and(|el| el.value().name() == "table"))
    {
        return false;
    }
    let rows = direct_table_rows(table);
    let mut cell_count = 0usize;
    let mut has_th = false;
    let mut has_border_style = has_visible_css_border(table);
    let mut non_empty_rows = 0usize;
    for (row, from_thead) in rows {
        let mut row_cells = 0usize;
        for cell in row.child_elements() {
            match cell.value().name() {
                "th" => {
                    has_th = true;
                    row_cells += 1;
                    has_border_style |= has_visible_css_border(cell);
                }
                "td" => {
                    if from_thead {
                        has_th = true;
                    }
                    row_cells += 1;
                    has_border_style |= has_visible_css_border(cell);
                }
                _ => {}
            }
        }
        if row_cells > 0 {
            non_empty_rows += 1;
            cell_count += row_cells;
        }
    }
    if non_empty_rows == 0 || (!has_th && cell_count < 2) {
        return false;
    }
    if table
        .value()
        .attr("border")
        .is_some_and(|border| border.trim() == "0")
        && !has_th
        && !has_border_style
    {
        return false;
    }
    true
}

fn is_cell_block_element(node: ego_tree::NodeRef<'_, Node>) -> bool {
    ElementRef::wrap(node).is_some_and(|el| {
        matches!(
            el.value().name(),
            "p" | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "ul"
                | "ol"
                | "blockquote"
                | "pre"
                | "hr"
                | "div"
                | "table"
        )
    })
}

fn wrap_inline_paragraph(inner: &str, mode: Mode, align: Option<&str>) -> String {
    match mode {
        Mode::Email => {
            if let Some(align) = align {
                format!("<p style=\"margin:0;text-align:{align}\">{inner}</p>")
            } else {
                format!("<p style=\"margin:0\">{inner}</p>")
            }
        }
        Mode::Draft | Mode::EditAsNew => {
            if let Some(align) = align {
                format!("<p data-align=\"{align}\">{inner}</p>")
            } else {
                format!("<p>{inner}</p>")
            }
        }
        Mode::Quote(..) => format!("<p>{inner}</p>"),
    }
}

fn serialize_table(
    table: ElementRef<'_>,
    mode: Mode,
    links: Option<&[String]>,
    limit: usize,
    known: Option<&HashSet<&str>>,
    images: Option<&HashMap<String, String>>,
) -> (String, bool) {
    let quoting = matches!(mode, Mode::Quote(..));
    let edit_as_new = mode == Mode::EditAsNew;
    let editor_attrs = mode == Mode::Draft || edit_as_new;

    let mut prefix = String::new();
    let mut full = false;
    for child in table.child_elements() {
        if child.value().name() != "caption" {
            continue;
        }
        let caption_children: Vec<_> = child.children().collect();
        let remaining = limit.saturating_sub(prefix.len());
        let cap_open = if mode == Mode::Email {
            "<p style=\"margin:0\"><strong>"
        } else {
            "<p><strong>"
        };
        let cap_close = "</strong></p>";
        if remaining <= cap_open.len() + cap_close.len() {
            full = true;
            break;
        }
        let cap_inner = serialize_nodes(
            &caption_children,
            mode,
            links,
            remaining - cap_open.len() - cap_close.len(),
            known,
            images,
            false,
            true,
            None,
        );
        if !cap_inner.trim().is_empty() {
            prefix.push_str(cap_open);
            prefix.push_str(&cap_inner);
            prefix.push_str(cap_close);
        }
    }

    let rows = direct_table_rows(table);
    let table_open = if mode == Mode::Email {
        let mut table_width = "100%".to_owned();
        if let Some((first_row, _)) = rows.iter().find(|(r, _)| {
            r.child_elements()
                .any(|c| matches!(c.value().name(), "td" | "th"))
        }) {
            let mut total_width = 0u32;
            let mut all_sized = true;
            let mut saw_cell = false;
            for cell in first_row
                .child_elements()
                .filter(|c| matches!(c.value().name(), "td" | "th"))
            {
                saw_cell = true;
                let span = cell
                    .value()
                    .attr("colspan")
                    .and_then(|v| bounded_u32(v, 1, MAX_TABLE_COLSPAN))
                    .unwrap_or(1);
                match cell
                    .value()
                    .attr("data-colwidth")
                    .and_then(|v| parse_colwidth(v, span))
                {
                    Some(widths)
                        if widths.len() == span as usize && widths.iter().all(|&w| w > 0) =>
                    {
                        total_width = total_width.saturating_add(widths.iter().copied().sum());
                    }
                    _ => {
                        all_sized = false;
                        break;
                    }
                }
            }
            if saw_cell && all_sized && total_width >= MIN_TABLE_COLWIDTH {
                table_width = format!("{total_width}px");
            }
        }
        format!(
            "<table style=\"border-collapse:collapse;width:{table_width};max-width:100%;margin:8px 0;white-space:normal\"><tbody>"
        )
    } else {
        "<table><tbody>".to_owned()
    };
    let table_close = "</tbody></table>";

    let mut body_rows = String::new();
    let table_overhead = prefix.len() + table_open.len() + table_close.len();
    if table_overhead >= limit {
        return (prefix, true);
    }

    for (row, from_thead) in rows {
        let cells: Vec<_> = row
            .child_elements()
            .filter(|c| matches!(c.value().name(), "td" | "th"))
            .collect();
        if cells.is_empty() {
            continue;
        }
        let row_budget = limit.saturating_sub(table_overhead + body_rows.len());
        if row_budget <= "<tr></tr>".len() {
            full = true;
            break;
        }
        let mut row_html = String::from("<tr>");
        let mut row_cut = false;

        for cell in cells {
            let tag = if from_thead || cell.value().name() == "th" {
                "th"
            } else {
                "td"
            };
            let colspan = cell
                .value()
                .attr("colspan")
                .and_then(|v| bounded_u32(v, 1, MAX_TABLE_COLSPAN))
                .filter(|&n| n > 1);
            let effective_colspan = colspan.unwrap_or(1);
            let rowspan = cell
                .value()
                .attr("rowspan")
                .and_then(|v| bounded_u32(v, 1, MAX_TABLE_ROWSPAN))
                .filter(|&n| n > 1);
            let style_attr = edit_as_new
                .then(|| cell.value().attr("style"))
                .flatten()
                .unwrap_or_default();
            let bg = (!quoting)
                .then(|| {
                    cell.value()
                        .attr("data-bg")
                        .filter(|name| palette_color(TABLE_CELL_BG_COLORS, name).is_some())
                        .or_else(|| {
                            style_property(style_attr, "background-color")
                                .and_then(|value| palette_name(TABLE_CELL_BG_COLORS, value))
                        })
                })
                .flatten();
            let colwidth = (!quoting)
                .then(|| {
                    cell.value()
                        .attr("data-colwidth")
                        .and_then(|v| parse_colwidth(v, effective_colspan))
                        .or_else(|| {
                            (edit_as_new && effective_colspan == 1)
                                .then(|| {
                                    style_property(style_attr, "width")
                                        .and_then(parse_px_colwidth)
                                        .or_else(|| {
                                            cell.value().attr("width").and_then(parse_px_colwidth)
                                        })
                                        .map(|w| vec![w])
                                })
                                .flatten()
                        })
                })
                .flatten();
            let cell_align = (!quoting)
                .then(|| {
                    cell.value()
                        .attr("data-align")
                        .or_else(|| cell.value().attr("align"))
                        .and_then(alignment_ci)
                        .or_else(|| style_property(style_attr, "text-align").and_then(alignment_ci))
                })
                .flatten();

            let mut cell_open = format!("<{tag}");
            if let Some(n) = colspan {
                cell_open.push_str(&format!(" colspan=\"{n}\""));
            }
            if let Some(n) = rowspan {
                cell_open.push_str(&format!(" rowspan=\"{n}\""));
            }
            if editor_attrs {
                if let Some(widths) = colwidth.as_deref() {
                    cell_open.push_str(&format!(" data-colwidth=\"{}\"", format_colwidth(widths)));
                }
                if let Some(bg) = bg {
                    cell_open.push_str(&format!(" data-bg=\"{bg}\""));
                }
            } else if mode == Mode::Email {
                let mut cell_style = if tag == "th" {
                    let bg_hex = bg
                        .and_then(|name| palette_color(TABLE_CELL_BG_COLORS, name))
                        .unwrap_or("#f9fafb");
                    format!(
                        "border:1px solid #d1d5db;padding:6px 10px;vertical-align:top;text-align:left;font-weight:600;background-color:{bg_hex};white-space:pre-wrap;overflow-wrap:break-word"
                    )
                } else {
                    let mut base =
                        "border:1px solid #d1d5db;padding:6px 10px;vertical-align:top".to_owned();
                    if let Some(bg_hex) =
                        bg.and_then(|name| palette_color(TABLE_CELL_BG_COLORS, name))
                    {
                        push_style(&mut base, &format!("background-color:{bg_hex}"));
                    }
                    push_style(&mut base, "white-space:pre-wrap;overflow-wrap:break-word");
                    base
                };
                if let Some(widths) = colwidth.as_deref()
                    && widths.iter().all(|&w| w > 0)
                {
                    let total: u32 = widths.iter().copied().sum();
                    push_style(&mut cell_style, &format!("width:{total}px"));
                }
                cell_open.push_str(&format!(" style=\"{cell_style}\""));
            }
            cell_open.push('>');
            let cell_close = format!("</{tag}>");

            let cell_remaining = row_budget
                .saturating_sub(row_html.len())
                .saturating_sub("</tr>".len())
                .saturating_sub(cell_open.len() + cell_close.len());
            if cell_remaining == 0 {
                row_cut = true;
                break;
            }

            let mut cell_inner = String::new();
            let mut inline_run: Vec<ego_tree::NodeRef<'_, Node>> = Vec::new();
            let flush_inline =
                |run: &mut Vec<ego_tree::NodeRef<'_, Node>>, out: &mut String, max_len: usize| {
                    if run.is_empty() {
                        return true;
                    }
                    let wrapper_len = wrap_inline_paragraph("", mode, cell_align).len();
                    let remaining = max_len.saturating_sub(out.len());
                    if remaining <= wrapper_len {
                        let has_meaningful = run.iter().any(|node| match node.value() {
                            Node::Text(text) => !text.text.trim().is_empty(),
                            Node::Element(el) => !DROP_CONTENT.contains(&el.name()),
                            _ => false,
                        });
                        run.clear();
                        return !has_meaningful;
                    }
                    let serialized = serialize_nodes(
                        run,
                        mode,
                        links,
                        remaining - wrapper_len,
                        known,
                        images,
                        false,
                        true,
                        None,
                    );
                    run.clear();
                    let meaningful = !serialized.trim().is_empty()
                        || serialized.contains("<img")
                        || serialized.contains("<br");
                    if meaningful {
                        let wrapped = wrap_inline_paragraph(&serialized, mode, cell_align);
                        if out.len() + wrapped.len() <= max_len {
                            out.push_str(&wrapped);
                        } else {
                            return false;
                        }
                    }
                    true
                };

            for child in cell.children() {
                if is_cell_block_element(child) {
                    if !flush_inline(&mut inline_run, &mut cell_inner, cell_remaining) {
                        row_cut = true;
                        break;
                    }
                    let remaining = cell_remaining.saturating_sub(cell_inner.len());
                    if remaining == 0 {
                        row_cut = true;
                        break;
                    }
                    let block_html = serialize_nodes(
                        &[child],
                        mode,
                        links,
                        remaining,
                        known,
                        images,
                        false,
                        true,
                        cell_align,
                    );
                    if cell_inner.len() + block_html.len() <= cell_remaining {
                        cell_inner.push_str(&block_html);
                    } else {
                        row_cut = true;
                        break;
                    }
                } else {
                    inline_run.push(child);
                }
            }
            if !row_cut && !flush_inline(&mut inline_run, &mut cell_inner, cell_remaining) {
                row_cut = true;
            }
            if cell_inner.is_empty() {
                let empty_p = if mode == Mode::Email {
                    "<p style=\"margin:0\"><br></p>"
                } else {
                    "<p></p>"
                };
                if empty_p.len() <= cell_remaining {
                    cell_inner.push_str(empty_p);
                } else {
                    row_cut = true;
                }
            }
            if row_cut {
                break;
            }
            row_html.push_str(&cell_open);
            row_html.push_str(&cell_inner);
            row_html.push_str(&cell_close);
        }

        row_html.push_str("</tr>");
        if row_cut || table_overhead + body_rows.len() + row_html.len() > limit {
            full = true;
            break;
        }
        body_rows.push_str(&row_html);
    }

    if body_rows.is_empty() {
        return (prefix, full);
    }
    let mut result = prefix;
    result.push_str(&table_open);
    result.push_str(&body_rows);
    result.push_str(table_close);
    (result, full)
}

/// Nearest ancestor `<span data-color="...">` hex color outside signature boundaries.
fn ancestor_text_color(element: ElementRef<'_>) -> Option<&'static str> {
    for ancestor in element.ancestors().filter_map(ElementRef::wrap) {
        if is_signature_div(ancestor) {
            break;
        }
        if ancestor.value().name() == "span"
            && let Some(hex) = ancestor
                .value()
                .attr("data-color")
                .and_then(|name| palette_color(TEXT_COLORS, name))
        {
            return Some(hex);
        }
    }
    None
}

/// Effective uniform text color for an outgoing `<a>` element: either inherited
/// from an enclosing `<span data-color>`, or shared across every non-whitespace
/// text node inside the link. Keeps underlines and link text colored across mail
/// clients that override `a` with default link blue.
fn effective_link_color(element: ElementRef<'_>) -> Option<&'static str> {
    if let Some(hex) = ancestor_text_color(element) {
        return Some(hex);
    }
    let link_id = element.id();
    let mut uniform: Option<&'static str> = None;
    let mut saw_text = false;
    for node in element.descendants() {
        let Node::Text(text) = node.value() else {
            continue;
        };
        if text.text.chars().all(char::is_whitespace) {
            continue;
        }
        saw_text = true;
        let mut found: Option<&'static str> = None;
        for ancestor in node.ancestors() {
            if ancestor.id() == link_id {
                break;
            }
            if let Some(el) = ElementRef::wrap(ancestor)
                && el.value().name() == "span"
                && let Some(hex) = el
                    .value()
                    .attr("data-color")
                    .and_then(|name| palette_color(TEXT_COLORS, name))
            {
                found = Some(hex);
                break;
            }
        }
        let hex = found?;
        match uniform {
            None => uniform = Some(hex),
            Some(existing) if existing == hex => {}
            Some(_) => return None,
        }
    }
    saw_text.then_some(uniform).flatten()
}

#[allow(clippy::too_many_arguments)]
fn serialize_nodes(
    nodes: &[ego_tree::NodeRef<'_, Node>],
    mode: Mode,
    links: Option<&[String]>,
    limit: usize,
    known: Option<&HashSet<&str>>,
    // Old Content-ID to the forward's own copy of that image, for quoted
    // images that are kept.
    images: Option<&HashMap<String, String>>,
    allow_tables: bool,
    in_table_cell: bool,
    inherited_align: Option<&str>,
) -> String {
    let quoting = matches!(mode, Mode::Quote(..));
    let edit_as_new = mode == Mode::EditAsNew;
    let draft_like = mode == Mode::Draft;
    let editor_attrs = draft_like || edit_as_new;
    let mut output = String::new();
    let mut reserved = 0usize;
    let mut full = false;
    let mut pending: Vec<(ego_tree::NodeRef<'_, Node>, Option<String>)> =
        nodes.iter().rev().map(|node| (*node, None)).collect();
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
            if original == "table"
                && allow_tables
                && !in_table_cell
                && !inside_signature(element)
                && (!(quoting || edit_as_new) || is_data_table(element))
            {
                let remaining = limit.saturating_sub(output.len()).saturating_sub(reserved);
                let (table_html, table_full) =
                    serialize_table(element, mode, links, remaining, known, images);
                output.push_str(&table_html);
                if table_full {
                    full = true;
                }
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
            if edit_as_new && original == "img" {
                // The cached reader body names an inline image by its
                // Content-ID in a slot, never as a `cid:` src the composer
                // accepts. Keep the draft's own copy under its new Content-ID;
                // an image that was not copied (remote, data, or missing from
                // the original) keeps its alt text instead.
                let cid = element
                    .value()
                    .attr("data-mailx-cid")
                    .filter(|cid| !cid.is_empty() && !cid.chars().any(char::is_control))
                    .or_else(|| element.value().attr("src").and_then(cid_of));
                let kept = cid
                    .and_then(|cid| images.and_then(|images| images.get(cid)))
                    .map(|new| format!("cid:{new}"));
                if let Some(src) = kept {
                    quote_src = Some(src);
                } else {
                    if let Some(alt) = element
                        .value()
                        .attr("alt")
                        .filter(|alt| !alt.trim().is_empty())
                    {
                        full = !escape_into(alt, &mut output, limit.saturating_sub(reserved));
                    }
                    continue;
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
            let tag = if (quoting || edit_as_new) && matches!(original, "h4" | "h5" | "h6") {
                "h3"
            } else {
                canonical_tag(original)
            };
            // An edit-as-new draft starts from the reader's cached HTML, where
            // MailX's outgoing mail carries controlled inline styles instead of
            // editor attributes. Only those fixed values are read back.
            let style = edit_as_new
                .then(|| element.value().attr("style"))
                .flatten()
                .unwrap_or_default();
            // Quoted mail keeps its heading structure, but never imports the
            // sender's alignment, indentation, colors, highlights, or palette attributes.
            let align = (!quoting && matches!(tag, "p" | "h1" | "h2" | "h3"))
                .then(|| {
                    element
                        .value()
                        .attr("data-align")
                        .and_then(alignment)
                        .or_else(|| style_property(style, "text-align").and_then(alignment))
                        .or_else(|| {
                            inherited_align.filter(|_| {
                                element
                                    .parent()
                                    .and_then(ElementRef::wrap)
                                    .is_some_and(|p| matches!(p.value().name(), "td" | "th"))
                            })
                        })
                })
                .flatten();
            // A horizontal rule may carry the length, colour, thickness and alignment
            // of the line it was pasted as. They are validated again here so only
            // controlled values reach the outgoing inline style.
            let (rule_color, rule_width, rule_height, rule_align) = if tag == "hr" {
                let attr_color = element.value().attr("data-rule-color").and_then(rule_color);
                let attr_width = element.value().attr("data-rule-width").and_then(rule_width);
                let attr_height = element
                    .value()
                    .attr("data-rule-height")
                    .and_then(rule_height);
                let attr_align = element.value().attr("data-align").and_then(alignment);
                if edit_as_new {
                    let (style_color, style_width, style_height, style_align) =
                        rule_from_style(style);
                    (
                        attr_color.or(style_color),
                        attr_width.or(style_width),
                        attr_height.or(style_height),
                        attr_align.or(style_align),
                    )
                } else {
                    (attr_color, attr_width, attr_height, attr_align)
                }
            } else {
                (None, None, None, None)
            };
            let inside_li = matches!(tag, "p" | "h1" | "h2" | "h3")
                && element
                    .ancestors()
                    .filter_map(ElementRef::wrap)
                    .any(|ancestor| ancestor.value().name() == "li");
            let indent = (!quoting && matches!(tag, "p" | "h1" | "h2" | "h3") && !inside_li)
                .then(|| {
                    element
                        .value()
                        .attr("data-indent")
                        .and_then(block_indent)
                        .or_else(|| style_indent(style))
                })
                .flatten();
            // A first-line indent belongs to a body paragraph only: a heading or a
            // list item does not take one.
            let first_indent = tag == "p"
                && !quoting
                && !inside_li
                && (element
                    .value()
                    .attr("data-first-indent")
                    .is_some_and(|value| value == "1")
                    || style_property(style, "text-indent")
                        .is_some_and(|value| value.eq_ignore_ascii_case("2em")));
            let color = (!quoting && tag == "span")
                .then(|| {
                    element
                        .value()
                        .attr("data-color")
                        .filter(|name| palette_color(TEXT_COLORS, name).is_some())
                        .or_else(|| {
                            style_property(style, "color")
                                .and_then(|value| palette_name(TEXT_COLORS, value))
                        })
                })
                .flatten();
            let font = (!quoting && tag == "span")
                .then(|| {
                    element
                        .value()
                        .attr("data-font")
                        .filter(|name| allowed_data_font(name))
                        .map(Cow::Borrowed)
                        .or_else(|| {
                            style_property(style, "font-family").and_then(recover_style_font)
                        })
                })
                .flatten();
            let size = (!quoting && tag == "span")
                .then(|| {
                    element
                        .value()
                        .attr("data-size")
                        .and_then(font_size)
                        .or_else(|| style_property(style, "font-size").and_then(font_size_px))
                })
                .flatten();
            let highlight = (!quoting && tag == "mark")
                .then(|| {
                    element
                        .value()
                        .attr("data-highlight")
                        .filter(|name| palette_color(HIGHLIGHT_COLORS, name).is_some())
                        .or_else(|| {
                            style_property(style, "background-color")
                                .and_then(|value| palette_name(HIGHLIGHT_COLORS, value))
                        })
                })
                .flatten();
            let variable = ((draft_like || mode == Mode::Email) && tag == "span")
                .then(|| variable_of(element))
                .flatten();
            // A variable whose value the app filled in. Once the user edits the
            // text it is ordinary text again (sending.md 17.11).
            let value_marked = ((draft_like || mode == Mode::Email) && tag == "span")
                .then(|| filled_value_of(element))
                .flatten();
            let filled_value = value_marked
                .clone()
                .filter(|(_, value)| *value == element.text().collect::<String>());
            let pending = variable.clone().filter(|_| value_marked.is_none());
            let legacy_filled = draft_like && is_filled_span(element);
            if let Some((_, fallback)) = &pending
                && mode == Mode::Email
            {
                // A value that never arrived: its fallback, or nothing.
                if let Some(fallback) = fallback {
                    let mut style = String::new();
                    if let Some(color) = color.and_then(|name| palette_color(TEXT_COLORS, name)) {
                        push_style(&mut style, &format!("color:{color}"));
                    }
                    if let Some(stack) = font.as_deref().and_then(email_font_stack) {
                        push_style(&mut style, &format!("font-family:{stack}"));
                    }
                    if let Some(size) = size {
                        push_style(&mut style, &format!("font-size:{size}px"));
                    }
                    if style.is_empty() {
                        full = !escape_into(fallback, &mut output, limit.saturating_sub(reserved));
                    } else {
                        let span_open = format!("<span style=\"{}\">", escape_attr_amp(&style));
                        let span_close = "</span>";
                        if span_open.len() + span_close.len()
                            <= limit.saturating_sub(output.len()).saturating_sub(reserved)
                        {
                            output.push_str(&span_open);
                            full = !escape_into(
                                fallback,
                                &mut output,
                                limit.saturating_sub(reserved + span_close.len()),
                            );
                            output.push_str(span_close);
                        } else {
                            full = true;
                        }
                    }
                }
                continue;
            }
            let signature_attr = (!quoting && !in_table_cell && tag == "div")
                .then(|| element.value().attr("data-mailx-signature"))
                .flatten()
                .and_then(|value| signature_id_attr(value).map(Cow::into_owned));
            if (quoting || edit_as_new || in_table_cell)
                && matches!(tag, "div" | "td" | "th")
                && !has_block_children(element)
            {
                open.push_str("<p>");
                close.push_str("</p>");
            } else if TAGS.contains(&tag)
                && !TABLE_TAGS.contains(&tag)
                && (tag != "div" || signature_attr.is_some())
                && (tag != "span"
                    || color.is_some()
                    || font.is_some()
                    || size.is_some()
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
                    if element.value().attr("data-mailx-signature-mode") == Some("visual") {
                        open.push_str(" data-mailx-signature-mode=\"visual\"");
                    }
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
                if editor_attrs {
                    let indent_str = indent.map(|level| level.to_string());
                    for (attribute, value) in [
                        ("data-align", align),
                        ("data-indent", indent_str.as_deref()),
                        ("data-first-indent", first_indent.then_some("1")),
                        ("data-color", color),
                        ("data-font", font.as_deref()),
                        ("data-size", size),
                        ("data-highlight", highlight),
                    ] {
                        if let Some(value) = value {
                            open.push_str(&format!(" {attribute}=\"{}\"", escape_attr_amp(value)));
                        }
                    }
                    if tag == "hr" {
                        for (attribute, value) in [
                            ("data-align", rule_align),
                            ("data-rule-color", rule_color.as_deref()),
                            ("data-rule-width", rule_width.as_deref()),
                            ("data-rule-height", rule_height.as_deref()),
                        ] {
                            if let Some(value) = value {
                                open.push_str(&format!(
                                    " {attribute}=\"{}\"",
                                    escape_attr_amp(value)
                                ));
                            }
                        }
                    }
                }
                if mode == Mode::Email {
                    let inside_pre = tag == "code"
                        && element
                            .ancestors()
                            .filter_map(ElementRef::wrap)
                            .any(|ancestor| ancestor.value().name() == "pre");
                    let mut style = match (tag, indent) {
                        ("p", None) => "margin:0".to_owned(),
                        ("p", Some(level)) => format!("margin:0 0 0 {}em", u16::from(level) * 2),
                        ("hr", _) => rule_email_style(
                            rule_color.as_deref(),
                            rule_width.as_deref(),
                            rule_height.as_deref(),
                            rule_align,
                        ),
                        ("h1", None) => "margin:0;font-size:20px;font-weight:bold".to_owned(),
                        ("h1", Some(level)) => {
                            format!(
                                "margin:0 0 0 {}em;font-size:20px;font-weight:bold",
                                u16::from(level) * 2
                            )
                        }
                        ("h2", None) => "margin:0;font-size:18px;font-weight:bold".to_owned(),
                        ("h2", Some(level)) => {
                            format!(
                                "margin:0 0 0 {}em;font-size:18px;font-weight:bold",
                                u16::from(level) * 2
                            )
                        }
                        ("h3", None) => "margin:0;font-size:16px;font-weight:bold".to_owned(),
                        ("h3", Some(level)) => {
                            format!(
                                "margin:0 0 0 {}em;font-size:16px;font-weight:bold",
                                u16::from(level) * 2
                            )
                        }
                        ("code", _) if !inside_pre => {
                            "font-family:'SF Mono',Menlo,Consolas,'Courier New',monospace;font-size:0.9em;background-color:#f3f4f6;padding:1px 4px;border-radius:3px"
                                .to_owned()
                        }
                        ("pre", _) => {
                            "margin:6px 0;padding:10px 12px;background-color:#f3f4f6;border-radius:6px;font-family:'SF Mono',Menlo,Consolas,'Courier New',monospace;font-size:13px;line-height:1.5;overflow-x:auto;white-space:pre-wrap"
                                .to_owned()
                        }
                        ("blockquote", _) => {
                            "margin:0 0 0 0.8ex;border-left:1px solid #ccc;padding-left:1ex"
                                .to_owned()
                        }
                        ("ul" | "ol", _) => "margin-top:0;margin-bottom:0".to_owned(),
                        ("img", _) => "max-width: 100%; height: auto".to_owned(),
                        _ => String::new(),
                    };
                    if let Some(align) = align {
                        push_style(&mut style, &format!("text-align:{align}"));
                    }
                    // A first-line indent on a centered or right-aligned paragraph would
                    // shift its line off the alignment, so the alignment wins.
                    if first_indent && align.is_none() {
                        push_style(&mut style, "text-indent:2em");
                    }
                    if let Some(color) = color.and_then(|name| palette_color(TEXT_COLORS, name)) {
                        push_style(&mut style, &format!("color:{color}"));
                    }
                    if tag == "a"
                        && let Some(link_color) = effective_link_color(element)
                    {
                        push_style(&mut style, &format!("color:{link_color}"));
                    }
                    if let Some(stack) = font.as_deref().and_then(email_font_stack) {
                        push_style(&mut style, &format!("font-family:{stack}"));
                    }
                    if let Some(size) = size {
                        push_style(&mut style, &format!("font-size:{size}px"));
                    }
                    if let Some(bg) =
                        highlight.and_then(|name| palette_color(HIGHLIGHT_COLORS, name))
                    {
                        // Write the concrete ancestor text color on `<mark>` when present so
                        // webmail sanitizers that drop `color:inherit` do not fall back to
                        // browser UA `mark { color: MarkText }` (black).
                        let fg = color
                            .and_then(|name| palette_color(TEXT_COLORS, name))
                            .or_else(|| ancestor_text_color(element))
                            .unwrap_or("inherit");
                        push_style(&mut style, &format!("background-color:{bg};color:{fg}"));
                    }
                    if !style.is_empty() {
                        open.push_str(&format!(" style=\"{}\"", escape_attr_amp(&style)));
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
                if !matches!(tag, "br" | "img" | "hr") {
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

/// Serializes nodes, letting source signature blocks and `<div data-mailx-html-block>`
/// blocks (at top level or inside nested `<blockquote>` up to depth 8) use their own
/// profile. Without one it is the same single pass as `serialize`.
fn serialize_document_with_signatures(
    document: &Html,
    mode: Mode,
    known: Option<&HashSet<&str>>,
) -> String {
    let nodes = top_level_nodes(document);
    if !contains_special_block(&nodes, None, 0) {
        return serialize(document, mode, None, usize::MAX, known, None);
    }
    serialize_partitioned_nodes(&nodes, mode, known, 0)
}

fn serialize_partitioned_nodes(
    nodes: &[ego_tree::NodeRef<'_, Node>],
    mode: Mode,
    known: Option<&HashSet<&str>>,
    depth: usize,
) -> String {
    let mut output = String::new();
    let mut run: Vec<ego_tree::NodeRef<'_, Node>> = Vec::new();
    for &node in nodes {
        if let Some(element) = ElementRef::wrap(node) {
            if let Some(block) = special_block(element, None, depth) {
                if !run.is_empty() {
                    output.push_str(&serialize_nodes(
                        &run,
                        mode,
                        None,
                        usize::MAX,
                        known,
                        None,
                        true,
                        false,
                        None,
                    ));
                    run.clear();
                }
                output.push_str(&serialize_special_block(node, block, mode, known));
                continue;
            }
            if depth < MAX_BLOCKQUOTE_PARTITION_DEPTH && element.value().name() == "blockquote" {
                let children: Vec<_> = node.children().collect();
                if contains_special_block(&children, None, depth + 1) {
                    if !run.is_empty() {
                        output.push_str(&serialize_nodes(
                            &run,
                            mode,
                            None,
                            usize::MAX,
                            known,
                            None,
                            true,
                            false,
                            None,
                        ));
                        run.clear();
                    }
                    match mode {
                        Mode::Email => output.push_str(
                            "<blockquote style=\"margin:0 0 0 0.8ex;border-left:1px solid #ccc;padding-left:1ex\">",
                        ),
                        _ => output.push_str("<blockquote>"),
                    }
                    output.push_str(&serialize_partitioned_nodes(
                        &children,
                        mode,
                        known,
                        depth + 1,
                    ));
                    output.push_str("</blockquote>");
                    continue;
                }
            }
        }
        run.push(node);
    }
    if !run.is_empty() {
        output.push_str(&serialize_nodes(
            &run,
            mode,
            None,
            usize::MAX,
            known,
            None,
            true,
            false,
            None,
        ));
    }
    output
}

fn serialize_special_block(
    node: ego_tree::NodeRef<'_, Node>,
    block: SpecialBlock,
    mode: Mode,
    known: Option<&HashSet<&str>>,
) -> String {
    match block {
        SpecialBlock::SourceSignature { id, style_mode } => {
            serialize_source_block(node, &id, mode, known, style_mode)
        }
        SpecialBlock::RichHtml => serialize_rich_html_block(node, mode, known),
    }
}

/// The signature block itself. A draft keeps the identifier that tells a later
/// save which profile to use; a sent message keeps the block but none of the
/// application's attributes.
fn serialize_source_block(
    node: ego_tree::NodeRef<'_, Node>,
    id: &str,
    mode: Mode,
    known: Option<&HashSet<&str>>,
    style_mode: signature_profile::StyleProfileMode,
) -> String {
    let inner = serialize_profile_children(node, known, style_mode);
    match mode {
        Mode::Email => format!("<div style=\"white-space:normal\">{inner}</div>"),
        _ => format!(
            "<div data-mailx-signature=\"{id}\" data-mailx-signature-mode=\"source\">{inner}</div>"
        ),
    }
}

/// An isolated rich HTML block (`<div data-mailx-html-block>`). Drafts keep the
/// marker for Tiptap and subsequent saves; outgoing mail strips the marker and
/// resets `white-space:normal` so table layouts do not inherit `pre-wrap`.
fn serialize_rich_html_block(
    node: ego_tree::NodeRef<'_, Node>,
    mode: Mode,
    known: Option<&HashSet<&str>>,
) -> String {
    let inner =
        serialize_profile_children(node, known, signature_profile::StyleProfileMode::RichBlock);
    match mode {
        Mode::Email => format!("<div style=\"white-space:normal\">{inner}</div>"),
        _ => format!("<div data-mailx-html-block=\"\">{inner}</div>"),
    }
}

/// Source formatting in a signature (indentation and line breaks between tags)
/// is not text the author wrote. Outside `<pre>`, a whitespace run that holds a
/// line break becomes one space, and is dropped at the start or end of its
/// parent, so a pretty-printed signature leaves no blank lines in its text.
fn collapse_source_whitespace(text: &str, trim_start: bool, trim_end: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    while let Some((index, character)) = chars.next() {
        if !character.is_ascii_whitespace() {
            out.push(character);
            continue;
        }
        let mut end = index + character.len_utf8();
        while let Some(&(next, following)) = chars.peek() {
            if !following.is_ascii_whitespace() {
                break;
            }
            end = next + following.len_utf8();
            chars.next();
        }
        let run = &text[index..end];
        if run.contains(['\n', '\r']) {
            let at_start = index == 0 && trim_start;
            let at_end = end == text.len() && trim_end;
            if !at_start && !at_end {
                out.push(' ');
            }
        } else {
            out.push_str(run);
        }
    }
    out
}

fn serialize_signature_children(
    root: ego_tree::NodeRef<'_, Node>,
    known: Option<&HashSet<&str>>,
) -> String {
    serialize_profile_children(root, known, signature_profile::StyleProfileMode::Signature)
}

/// Rebuilds a source signature's or rich HTML block's descendants from a passive
/// vocabulary. Text is escaped; only allowlisted tags, validated attributes and
/// sanitized styles come out. Both `data-mailx-signature` and
/// `data-mailx-html-block` on nested divs are dropped, so blocks never nest.
fn serialize_profile_children(
    root: ego_tree::NodeRef<'_, Node>,
    known: Option<&HashSet<&str>>,
    style_mode: signature_profile::StyleProfileMode,
) -> String {
    let mut output = String::new();
    let mut pending: Vec<(ego_tree::NodeRef<'_, Node>, Option<String>, bool)> = root
        .children()
        .rev()
        .map(|child| (child, None, false))
        .collect();
    while let Some((node, close, shrunk_ancestor)) = pending.pop() {
        if let Some(close) = close {
            output.push_str(&close);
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
            let preformatted = node
                .ancestors()
                .filter_map(ElementRef::wrap)
                .any(|ancestor| ancestor.value().name() == "pre");
            if preformatted {
                escape_into(&text.text, &mut output, usize::MAX);
            } else {
                let collapsed = collapse_source_whitespace(
                    &text.text,
                    node.prev_sibling().is_none(),
                    node.next_sibling().is_none(),
                );
                escape_into(&collapsed, &mut output, usize::MAX);
            }
            continue;
        }
        let Some(element) = ElementRef::wrap(node) else {
            pending.extend(
                node.children()
                    .rev()
                    .map(|child| (child, None, shrunk_ancestor)),
            );
            continue;
        };
        let original = element.value().name();
        if DROP_CONTENT.contains(&original) {
            continue;
        }
        if original == "img" {
            // A signature image must resolve to a staged copy; a remote or
            // malformed source leaves no stub behind.
            let cid = element.value().attr("src").and_then(cid_of);
            if cid.is_none_or(|cid| known.is_some_and(|known| !known.contains(cid))) {
                continue;
            }
        }
        let tag = canonical_tag(original);
        // Inside RichBlock, UA default stylesheets render `<small>`, `<sub>`,
        // and `<sup>` as `font-size: smaller` (~0.83x per nesting level). Cap
        // these tags to a single nesting level so chained tags cannot compound
        // text down to sub-pixel sizes while preserving legitimate single-level
        // footnotes, subscripts, and captions.
        let is_shrink_tag = matches!(tag, "small" | "sub" | "sup");
        let allow_tag = signature_tag_allowed(tag)
            && !(style_mode == signature_profile::StyleProfileMode::RichBlock
                && is_shrink_tag
                && shrunk_ancestor);
        let child_shrunk = shrunk_ancestor || (is_shrink_tag && allow_tag);
        let mut open = String::new();
        let mut close = String::new();
        if allow_tag {
            open.push('<');
            open.push_str(tag);
            for (name, value) in element.value().attrs() {
                if let Some(value) = signature_attribute(tag, name, value, style_mode) {
                    open.push(' ');
                    open.push_str(name);
                    open.push_str("=\"");
                    escape_into(&value, &mut open, usize::MAX);
                    open.push('"');
                }
            }
            open.push('>');
            if !signature_profile::VOID_TAGS.contains(&tag) {
                close = format!("</{tag}>");
            }
        }
        output.push_str(&open);
        if !close.is_empty() {
            pending.push((node, Some(close), shrunk_ancestor));
        }
        pending.extend(
            node.children()
                .rev()
                .map(|child| (child, None, child_shrunk)),
        );
    }
    output
}

/// Attributes allowed on a source signature or rich HTML block, with their values validated.
fn signature_attribute<'a>(
    tag: &str,
    name: &str,
    value: &'a str,
    style_mode: signature_profile::StyleProfileMode,
) -> Option<Cow<'a, str>> {
    if name == "style" {
        return signature_profile::STYLE_TAGS
            .contains(&tag)
            .then(|| signature_profile::style_with_mode(value, style_mode))
            .flatten()
            .map(Cow::Owned);
    }
    match (tag, name) {
        ("a", "href") => allowed_href(value).map(Cow::Borrowed),
        ("ol", "start") => value
            .trim()
            .parse::<i64>()
            .ok()
            .map(|n| Cow::Owned(n.to_string())),
        ("img", "src") => cid_of(value).map(|_| Cow::Borrowed(value)),
        ("img", "alt") => Some(Cow::Owned(image_alt(value))),
        ("img" | "table" | "td" | "th", "width" | "height") => {
            signature_dimension(value).map(Cow::Owned)
        }
        ("table", "border") => bounded_digits(value, 0, 100),
        ("table", "cellpadding" | "cellspacing") => bounded_digits(value, 0, 1000),
        ("table" | "td" | "th", "align") => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "left" | "center" | "right" | "justify"
        )
        .then(|| Cow::Borrowed(value.trim())),
        ("td" | "th", "valign") => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "top" | "middle" | "bottom" | "baseline"
        )
        .then(|| Cow::Borrowed(value.trim())),
        ("table" | "td" | "th", "bgcolor") => clean_bg_color(value, style_mode).map(Cow::Owned),
        ("td" | "th", "colspan" | "rowspan") => bounded_digits(value, 1, 1000),
        ("td" | "th", "nowrap") => {
            matches!(value.trim().to_ascii_lowercase().as_str(), "" | "nowrap")
                .then_some(Cow::Borrowed("nowrap"))
        }
        ("font", "color") => clean_color(value, style_mode).map(Cow::Owned),
        ("font", "size") => clean_font_size(value, style_mode).map(Cow::Owned),
        ("font", "face") => clean_font_family(value).map(Cow::Owned),
        ("hr", "color") => clean_bg_color(value, style_mode).map(Cow::Owned),
        ("hr", "width") => signature_dimension(value).map(Cow::Owned),
        ("hr", "size") => bounded_digits(value, 1, 10),
        ("hr", "align") => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "left" | "center" | "right"
        )
        .then(|| Cow::Borrowed(value.trim())),
        _ => None,
    }
}

fn bounded_digits(value: &str, min: u32, max: u32) -> Option<Cow<'_, str>> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number = value.parse::<u32>().ok()?;
    (min..=max)
        .contains(&number)
        .then(|| Cow::Owned(number.to_string()))
}

/// `600`, `100%` or the same in pixels; bounded so a table cannot claim an
/// absurd canvas.
fn signature_dimension(value: &str) -> Option<String> {
    let value = value.trim();
    if let Some(percent) = value.strip_suffix('%') {
        let number = bounded_digits(percent, 1, 1000)?;
        return Some(format!("{number}%"));
    }
    if let Some(px) = value
        .strip_suffix("px")
        .or_else(|| value.strip_suffix("PX"))
        && !px.is_empty()
    {
        return bounded_digits(px, 1, 4096).map(|n| format!("{n}px"));
    }
    bounded_digits(value, 1, 4096).map(Cow::into_owned)
}

fn clean_color(value: &str, style_mode: signature_profile::StyleProfileMode) -> Option<String> {
    if value.contains(';') || value.len() > 128 {
        return None;
    }
    let cleaned = signature_profile::style_with_mode(&format!("color:{value}"), style_mode)?;
    cleaned
        .strip_prefix("color:")
        .map(|value| value.trim().to_owned())
}

fn clean_bg_color(value: &str, style_mode: signature_profile::StyleProfileMode) -> Option<String> {
    if value.contains(';') || value.len() > 128 {
        return None;
    }
    let cleaned =
        signature_profile::style_with_mode(&format!("background-color:{value}"), style_mode)?;
    cleaned
        .strip_prefix("background-color:")
        .map(|value| value.trim().to_owned())
}

fn clean_font_size(value: &str, style_mode: signature_profile::StyleProfileMode) -> Option<String> {
    let value = value.trim();
    let (sign, digits) = match value.strip_prefix('+') {
        Some(digits) => ('+', digits),
        None => match value.strip_prefix('-') {
            Some(digits) => ('-', digits),
            None => (' ', value),
        },
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number = digits.parse::<u8>().ok()?;
    if style_mode == signature_profile::StyleProfileMode::RichBlock {
        // Prevent compounding `<font size="-3">` or tiny `<font size="1">` in rich blocks.
        if sign == '-' {
            return None;
        }
        let ok = if sign == '+' {
            (1..=4).contains(&number)
        } else {
            (2..=7).contains(&number)
        };
        return ok.then(|| {
            if sign == ' ' {
                number.to_string()
            } else {
                format!("{sign}{number}")
            }
        });
    }
    (1..=7).contains(&number).then(|| {
        if sign == ' ' {
            number.to_string()
        } else {
            format!("{sign}{number}")
        }
    })
}

fn clean_font_family(value: &str) -> Option<String> {
    if value.len() > 256 || value.contains(';') {
        return None;
    }
    let cleaned = signature_profile::style(&format!("font-family:{value}"))?;
    cleaned
        .strip_prefix("font-family:")
        .map(|value| value.trim().to_owned())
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
    /// Depth inside `<td>` / `<th>` so block tags inside cells keep one row on one line.
    cell_depth: usize,
    /// A table cell ended: the next text on this line is separated by one space.
    pending_space: bool,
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
                if self.pending_space {
                    self.pending_space = false;
                    if !self.line.is_empty() {
                        self.check(self.line.len() + 1)?;
                        self.line.push(' ');
                    }
                }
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

    /// Separates the next text on this line, without trailing whitespace when
    /// nothing follows on it (a table cell boundary).
    fn space(&mut self) {
        self.pending_space = true;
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
        self.pending_space = false;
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
                "p" | "h1" | "h2" | "h3" => {
                    if writer.cell_depth > 0 {
                        writer.space();
                    } else {
                        writer.flush(true)?;
                    }
                }
                "pre" => {
                    if writer.cell_depth > 0 {
                        writer.space();
                    } else {
                        writer.flush(false)?;
                    }
                }
                // Table text: cells on one line, one row per line.
                "td" | "th" => {
                    writer.cell_depth = writer.cell_depth.saturating_sub(1);
                    writer.space();
                }
                "tr" => writer.flush(false)?,
                "table" => writer.flush(false)?,
                "caption" => writer.flush(true)?,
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
            "p" | "h1" | "h2" | "h3" | "pre" => {
                if writer.cell_depth == 0 {
                    writer.flush(false)?;
                }
            }
            "hr" => {
                if writer.cell_depth > 0 {
                    writer.space();
                    writer.text("---")?;
                    writer.space();
                } else {
                    writer.flush(false)?;
                    writer.text("---")?;
                    writer.flush(true)?;
                }
                continue;
            }
            "table" | "caption" => writer.flush(false)?,
            "td" | "th" => {
                writer.cell_depth += 1;
            }
            "br" => {
                if writer.cell_depth > 0 {
                    writer.space();
                } else {
                    writer.flush(true)?;
                }
            }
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
    fn source_signature_indentation_and_line_breaks_do_not_leak_into_text() {
        let pretty = "<p>\n    Alice\n  </p>\n<p>\n    <b style=\"color:red\">Bold</b>\n    and more\n  </p>";
        let saved = normalize_signature(pretty, SignatureEditorMode::Source).unwrap();
        assert_eq!(
            saved.html,
            "<p>Alice</p><p><strong style=\"color:red\">Bold</strong> and more</p>"
        );
        assert_eq!(saved.text, "Alice\nBold and more");
        assert_eq!(
            normalize_signature(&saved.html, SignatureEditorMode::Source).unwrap(),
            saved
        );

        // The same markup in a draft's signature block reaches the message
        // without blank or space-only lines in either part.
        let id = "3f2b8c1e-5a47-4d0b-9c1e-7a6d2e4f8b10";
        let block = format!(
            "<div data-mailx-signature=\"{id}\" data-mailx-signature-mode=\"source\">{pretty}</div>"
        );
        let outgoing = outgoing_body(&block, &[]).unwrap();
        assert_eq!(outgoing.text, "Alice\nBold and more");
        assert!(!outgoing.html.contains('\n'), "{}", outgoing.html);

        // Inside <pre> the author's line breaks and indentation are kept.
        let pre = normalize_signature("<pre>a\n  b</pre>", SignatureEditorMode::Source).unwrap();
        assert_eq!(pre.html, "<pre>a\n  b</pre>");
        assert_eq!(pre.text, "a\n  b");
    }

    #[test]
    fn source_signature_keeps_style_on_renamed_tags_and_drops_priority() {
        let body = normalize_signature(
            "<p style=\"color:red !important\"><b style=\"font-weight:700\">x</b><i style=\"color:#333\">y</i><del style=\"color:#999\">z</del></p>",
            SignatureEditorMode::Source,
        )
        .unwrap();
        assert_eq!(
            body.html,
            "<p style=\"color:red\"><strong style=\"font-weight:700\">x</strong><em style=\"color:#333\">y</em><s style=\"color:#999\">z</s></p>"
        );
        assert_eq!(
            normalize_signature(&body.html, SignatureEditorMode::Source).unwrap(),
            body
        );
    }

    #[test]
    fn source_signature_keeps_a_styled_horizontal_rule() {
        let body = normalize_signature(
            "<hr color=\"#b5c4df\" size=\"1\" align=\"left\" style=\"height: 1px; width: 210px; background-color: rgb(181, 196, 223); border-color: rgb(181, 196, 223)\"><p>Alice</p>",
            SignatureEditorMode::Source,
        )
        .unwrap();
        for expected in [
            "align=\"left\"",
            "color=\"#b5c4df\"",
            "size=\"1\"",
            "width:210px",
            "height:1px",
            "background-color:rgb(181, 196, 223)",
        ] {
            assert!(body.html.contains(expected), "{expected}\n{}", body.html);
        }
        assert_eq!(body.text, "---\nAlice");
        assert_eq!(source_signature(&body.html), body);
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
    fn quoted_mail_keeps_data_tables_downgrades_layout_and_keeps_alt_text() {
        let html = quote_source(
            Some(
                "<h2>标题</h2><table><tr><td>甲</td><td><p>乙</p><p>丙</p></td></tr></table><table role='presentation'><tr><td>壳甲</td><td>壳乙</td></tr></table><p><img src='https://bad' alt='图 &amp; &lt;x&gt;'></p><script>no</script>",
            ),
            "fallback",
        );
        assert!(
            html.starts_with(
                "<h2>标题</h2><table><tbody><tr><td><p>甲</p></td><td><p>乙</p><p>丙</p></td></tr></tbody></table><p>壳甲</p><p>壳乙</p>"
            ),
            "{html}"
        );
        assert_eq!(
            normalize(&html).unwrap().text,
            "标题\n甲 乙 丙\n壳甲\n壳乙\n[图片：图 & <x>]"
        );
        assert!(!html.contains("img") && !html.contains("script") && !html.contains("role="));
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
            assert!(html.contains(&format!("<span style=\"color:#9333ea\"><mark style=\"background-color:{expected};color:#9333ea\"><strong>Both</strong></mark></span>")));
            assert!(!html.contains("data-"));
        }
        // Standalone highlight without an enclosing text color keeps `color:inherit`.
        let standalone = normalize("<p><mark data-highlight='yellow'>Only</mark></p>").unwrap();
        assert!(
            email_document(&standalone.html)
                .contains("<mark style=\"background-color:#fef08a;color:inherit\">Only</mark>")
        );
        // Colored highlight round-trips cleanly through EditAsNew without extra spans.
        let colored_highlight = email_document(
            "<p><span data-color=\"red\"><mark data-highlight=\"yellow\">Warm</mark></span></p>",
        );
        assert!(colored_highlight.contains(
            "<span style=\"color:#dc2626\"><mark style=\"background-color:#fef08a;color:#dc2626\">Warm</mark></span>"
        ));
        assert_eq!(
            edit_cached_source(Some(&colored_highlight), &[], "", &HashMap::new()).html,
            "<p><span data-color=\"red\"><mark data-highlight=\"yellow\">Warm</mark></span></p>"
        );
    }

    #[test]
    fn colored_links_emit_inline_color_on_anchor_and_round_trip_edit_as_new() {
        let inner = normalize(
            "<p><a href=\"https://example.com\"><span data-color=\"red\">红色链接</span></a></p>",
        )
        .unwrap();
        let inner_email = email_document(&inner.html);
        assert!(
            inner_email.contains(
                "<a href=\"https://example.com\" style=\"color:#dc2626\"><span style=\"color:#dc2626\">红色链接</span></a>"
            ),
            "{inner_email}"
        );
        let preview = crate::mail::render::sanitize_document(&inner_email);
        assert_eq!(
            edit_cached_source(Some(&preview.html), &preview.links, "", &HashMap::new(),).html,
            "<p><a href=\"https://example.com/\"><span data-color=\"red\">红色链接</span></a></p>"
        );

        let outer = normalize(
            "<p><span data-color=\"red\"><a href=\"https://example.com\">外包链接</a></span></p>",
        )
        .unwrap();
        let outer_email = email_document(&outer.html);
        assert!(
            outer_email.contains(
                "<span style=\"color:#dc2626\"><a href=\"https://example.com\" style=\"color:#dc2626\">外包链接</a></span>"
            ),
            "{outer_email}"
        );

        // Uncolored and partially colored links leave the `<a>` element unstyled.
        let plain = normalize("<p><a href=\"https://example.com\">普通链接</a></p>").unwrap();
        assert!(
            email_document(&plain.html).contains("<a href=\"https://example.com\">普通链接</a>")
        );
        let mixed = normalize(
            "<p><a href=\"https://example.com\">普通<span data-color=\"red\">标红</span></a></p>",
        )
        .unwrap();
        assert!(email_document(&mixed.html).contains(
            "<a href=\"https://example.com\">普通<span style=\"color:#dc2626\">标红</span></a>"
        ));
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
    fn font_family_and_size_round_trip_and_project_to_email_and_preview() {
        for &(name, expected_stack) in FONT_FAMILIES {
            let body = normalize(&format!(
                "<p><span data-font='{name}' style='font-family:Comic Sans MS'>Font</span></p>"
            ))
            .unwrap();
            assert_eq!(
                body.html,
                format!("<p><span data-font=\"{name}\">Font</span></p>")
            );
            assert_eq!(body.text, "Font");
            let email = email_document(&body.html);
            assert!(
                email.contains(&format!(
                    "<span style=\"font-family:{expected_stack}\">Font</span>"
                )),
                "{name}: {email}"
            );
            assert!(!email.contains("data-"));
            let preview = crate::mail::render::sanitize_document(&email);
            assert!(
                preview.html.contains("font-family:"),
                "preview dropped font-family for {name}: {}",
                preview.html
            );
        }

        for &size in FONT_SIZES {
            let body = normalize(&format!(
                "<p><span data-size='{size}' style='font-size:99px'>Size</span></p>"
            ))
            .unwrap();
            assert_eq!(
                body.html,
                format!("<p><span data-size=\"{size}\">Size</span></p>")
            );
            assert_eq!(body.text, "Size");
            let email = email_document(&body.html);
            assert!(
                email.contains(&format!("<span style=\"font-size:{size}px\">Size</span>")),
                "{size}: {email}"
            );
            let preview = crate::mail::render::sanitize_document(&email);
            assert!(
                preview.html.contains(&format!("font-size:{size}px")),
                "preview dropped font-size for {size}: {}",
                preview.html
            );
        }

        // Combined attributes on one span and nested spans both emit every declaration.
        let combined = normalize(
            "<p><span data-color='blue' data-font='serif' data-size='20'>Combined</span></p>",
        )
        .unwrap();
        assert_eq!(
            combined.html,
            "<p><span data-color=\"blue\" data-font=\"serif\" data-size=\"20\">Combined</span></p>"
        );
        let combined_email = email_document(&combined.html);
        assert!(combined_email.contains(
            "<span style=\"color:#2563eb;font-family:'Songti SC','SimSun','Noto Serif CJK SC',Georgia,serif;font-size:20px\">Combined</span>"
        ));

        let nested = normalize(
            "<p><span data-font='mono'><span data-size='16'><span data-color='red'>Nested</span></span></span></p>",
        )
        .unwrap();
        let nested_email = email_document(&nested.html);
        assert!(nested_email.contains(
            "<span style=\"font-family:'SF Mono',Menlo,Consolas,'Courier New',monospace\"><span style=\"font-size:16px\"><span style=\"color:#dc2626\">Nested</span></span></span>"
        ));

        // Templates and visual signatures share the exact same whitelist, including around variables.
        let template = normalize_template(
            "<p><span data-font='kai'><span data-size='18'><span data-mailx-var='recipientName' data-fallback='各位'>收件人</span></span></span></p>",
        )
        .unwrap();
        assert_eq!(
            template.html,
            "<p><span data-font=\"kai\"><span data-size=\"18\"><span data-mailx-var=\"recipientName\" data-fallback=\"各位\">收件人</span></span></span></p>"
        );
        let template_email = email_document(&template.html);
        assert!(template_email.contains(
            "<span style=\"font-family:'Kaiti SC','STKaiti','KaiTi','Noto Serif CJK SC',serif\"><span style=\"font-size:18px\">各位</span></span>"
        ));

        // Even a single span carrying both a pending variable and formatting preserves styles on its fallback.
        let combined_pending = normalize_template(
            "<p><span data-mailx-var='recipientName' data-fallback='各位' data-color='blue' data-font='kai' data-size='18'>收件人</span></p>",
        )
        .unwrap();
        let combined_pending_email = email_document(&combined_pending.html);
        assert!(combined_pending_email.contains(
            "<span style=\"color:#2563eb;font-family:'Kaiti SC','STKaiti','KaiTi','Noto Serif CJK SC',serif;font-size:18px\">各位</span>"
        ));

        let visual_sig = normalize_signature(
            "<p><span data-font='georgia'><span data-size='12'>Signed</span></span></p>",
            SignatureEditorMode::Visual,
        )
        .unwrap();
        assert_eq!(
            visual_sig.html,
            "<p><span data-font=\"georgia\"><span data-size=\"12\">Signed</span></span></p>"
        );

        // Installed/custom system fonts use the `family:` prefix, serialize safely to email,
        // survive reader sanitization, and work in templates and visual signatures.
        for (family, expected_attr, expected_style, survives_reader_css) in [
            (
                "FangSong_GB2312",
                "family:FangSong_GB2312",
                "'FangSong_GB2312',sans-serif",
                true,
            ),
            ("华文仿宋", "family:华文仿宋", "'华文仿宋',sans-serif", true),
            (
                "FZFangSong-Z02",
                "family:FZFangSong-Z02",
                "'FZFangSong-Z02',sans-serif",
                true,
            ),
            (
                "B&H Lucida",
                "family:B&amp;H Lucida",
                "'B&amp;H Lucida',sans-serif",
                false,
            ),
        ] {
            let input = format!(
                "<p><span data-font=\"family:{}\">公文正文</span></p>",
                escape_attr_amp(family)
            );
            let body = normalize(&input).unwrap();
            assert_eq!(
                body.html,
                format!("<p><span data-font=\"{expected_attr}\">公文正文</span></p>")
            );
            let email = email_document(&body.html);
            assert!(
                email.contains(&format!(
                    "<span style=\"font-family:{expected_style}\">公文正文</span>"
                )),
                "{family}: {email}"
            );
            if survives_reader_css {
                let preview = crate::mail::render::sanitize_document(&email);
                assert!(
                    preview.html.contains(family),
                    "preview dropped custom font-family for {family}: {}",
                    preview.html
                );
                let restored =
                    edit_cached_source(Some(&preview.html), &[], "", &HashMap::new()).html;
                assert_eq!(
                    restored,
                    format!("<p><span data-font=\"{expected_attr}\">公文正文</span></p>"),
                    "edit-as-new failed to restore custom font {family}"
                );
            } else {
                let restored = edit_cached_source(Some(&email), &[], "", &HashMap::new()).html;
                assert_eq!(
                    restored,
                    format!("<p><span data-font=\"{expected_attr}\">公文正文</span></p>"),
                    "edit-as-new failed to restore custom font {family}"
                );
            }
            let tpl = normalize_template(&input).unwrap();
            assert_eq!(tpl.html, body.html);
            let sig = normalize_signature(&input, SignatureEditorMode::Visual).unwrap();
            assert_eq!(sig.html, body.html);
        }
    }

    #[test]
    fn invalid_font_and_size_attributes_are_stripped() {
        let too_long = format!("family:{}", "A".repeat(MAX_CUSTOM_FONT_CHARS + 1));
        for value in [
            "",
            "SERIF",
            "serif ",
            "PingFang SC",
            "url(https://evil.invalid)",
            "serif;color:red",
            "family:",
            "family: ",
            "family: FangSong",
            "family:FangSong ",
            "family:FangSong;color:red",
            "family:a'b",
            "family:a\"b",
            "family:a,b",
            "family:url(https://evil.invalid)",
            "family:inherit",
            "family:sans-serif",
            "family:fangsong",
            too_long.as_str(),
        ] {
            let mut escaped = String::new();
            escape_into(value, &mut escaped, usize::MAX);
            let body =
                normalize(&format!("<p><span data-font=\"{escaped}\">Keep</span></p>")).unwrap();
            assert_eq!(body.html, "<p>Keep</p>", "{value}");
        }
        for value in ["", "12px", "10", "13", "32", "999", " 14", "16;color:red"] {
            let body = normalize(&format!("<p><span data-size='{value}'>Keep</span></p>")).unwrap();
            assert_eq!(body.html, "<p>Keep</p>", "{value}");
        }
        let wrong_tags =
            normalize("<p data-font='serif' data-size='18'><mark data-font='mono' data-size='12'>Text</mark></p>")
                .unwrap();
        assert_eq!(wrong_tags.html, "<p>Text</p>");

        let quoted = quote_source(
            Some(
                "<p><span data-font='serif' data-size='20' style='font-family:Georgia;font-size:20px'>Quoted</span></p>",
            ),
            "",
        );
        assert_eq!(quoted, "<p>Quoted</p>");
    }

    #[test]
    fn horizontal_rule_inline_code_and_code_blocks_round_trip_and_project_to_email() {
        let raw = "<p>Run <code class='lang-sh' style='color:red'>cargo test</code> now</p><hr class='bad' style='height:9px'><pre class='lang-rust'><code class='lang-rust'>fn main() {\n    println!(\"hi\");\n}</code></pre><p>Done</p>";
        let body = normalize(raw).unwrap();
        assert_eq!(
            body.html,
            "<p>Run <code>cargo test</code> now</p><hr><pre><code>fn main() {\n    println!(&quot;hi&quot;);\n}</code></pre><p>Done</p>"
        );
        assert_eq!(
            body.text,
            "Run cargo test now\n---\nfn main() {\n    println!(\"hi\");\n}\nDone"
        );
        assert_eq!(normalize(&body.html).unwrap(), body);

        let email = email_document(&body.html);
        assert!(
            email.contains("<hr style=\"border:none;border-top:1px solid #d1d5db;margin:12px 0\">")
        );
        assert!(!email.contains("</hr>"));
        assert!(email.contains(
            "<code style=\"font-family:'SF Mono',Menlo,Consolas,'Courier New',monospace;font-size:0.9em;background-color:#f3f4f6;padding:1px 4px;border-radius:3px\">cargo test</code>"
        ));
        assert!(email.contains(
            "<pre style=\"margin:6px 0;padding:10px 12px;background-color:#f3f4f6;border-radius:6px;font-family:'SF Mono',Menlo,Consolas,'Courier New',monospace;font-size:13px;line-height:1.5;overflow-x:auto;white-space:pre-wrap\"><code>fn main() {"
        ));
        // Draft preview sanitization preserves hr, code and pre styles.
        let preview = crate::mail::render::sanitize_document(&email);
        assert!(preview.html.contains("<hr"), "{}", preview.html);
        assert!(preview.html.contains("<pre"), "{}", preview.html);
        assert!(preview.html.contains("<code>fn main()"), "{}", preview.html);

        // Quoted mail preserves code, pre and hr structurally while dropping attributes/styles.
        let quoted = quote_source(Some(raw), "");
        assert_eq!(normalize(&quoted).unwrap(), body);
        assert!(!quoted.contains("class=") && !quoted.contains("style="));

        // Edge cases: empty <pre>, trailing newline in <pre>, and leading/trailing/consecutive <hr>.
        assert_eq!(
            normalize("<p>a</p><pre><code></code></pre><p>b</p>")
                .unwrap()
                .text,
            "a\nb"
        );
        assert_eq!(
            normalize("<pre><code>line1\nline2\n</code></pre><p>next</p>")
                .unwrap()
                .text,
            "line1\nline2\nnext"
        );
        assert_eq!(
            normalize("<hr><p>mid</p><hr><hr>").unwrap().text,
            "---\nmid\n---\n---"
        );
    }

    #[test]
    fn horizontal_rule_colours_are_strict_and_attributes_escape_quotes() {
        assert_eq!(
            normalize("<hr data-rule-color='#ABC'>").unwrap().html,
            "<hr data-rule-color=\"#aabbcc\">"
        );
        assert_eq!(
            normalize("<hr data-rule-color='rgb(181, 196, 223)'>")
                .unwrap()
                .html,
            "<hr data-rule-color=\"#b5c4df\">"
        );
        assert_eq!(
            normalize("<hr data-rule-color='rgba(0, 0, 0, 1)'>")
                .unwrap()
                .html,
            "<hr data-rule-color=\"#000000\">"
        );
        for bad in [
            "red",
            "10px",
            "linear-gradient(red, blue)",
            "rgba(0, 0, 0, 0)",
            "&quot;#b5c4df&quot; onmouseover=&quot;x",
        ] {
            let html = normalize(&format!("<hr data-rule-color='{bad}'>"))
                .unwrap()
                .html;
            assert_eq!(html, "<hr>", "{bad}");
        }
        assert_eq!(escape_attr_amp("a\"b&c"), "a&quot;b&amp;c");
    }

    #[test]
    fn edit_as_new_keeps_a_plain_rule_bare_and_reads_four_value_centred_margins() {
        let body = normalize("<p>x</p><hr>").unwrap();
        let email = email_document(&body.html);
        assert!(
            email.contains("<hr style=\"border:none;border-top:1px solid #d1d5db;margin:12px 0\">"),
            "{email}"
        );
        let reedited = edit_cached_source(Some(&email), &[], "", &HashMap::new()).html;
        assert_eq!(reedited, "<p>x</p><hr>");

        assert_eq!(
            rule_from_style(
                "border:none;border-top:1px solid #b5c4df;width:50%;margin:12px auto 12px auto"
            ),
            (
                Some("#b5c4df".to_owned()),
                Some("50%".to_owned()),
                Some("1px".to_owned()),
                Some("center"),
            )
        );
        assert_eq!(
            rule_from_style(
                "border:none;border-top:1px solid #b5c4df;width:50%;margin:12px 0 12px auto"
            ),
            (
                Some("#b5c4df".to_owned()),
                Some("50%".to_owned()),
                Some("1px".to_owned()),
                Some("right"),
            )
        );
    }

    #[test]
    fn edit_as_new_restores_a_styled_horizontal_rule_from_the_sent_html() {
        let body = normalize(
            "<p>x</p><hr data-rule-color='#b5c4df' data-rule-width='50%' data-rule-height='2px' data-align='center'>",
        )
        .unwrap();
        let email = email_document(&body.html);
        assert!(email.contains("max-width:100%"), "{email}");
        let reedited = edit_cached_source(Some(&email), &[], "", &HashMap::new()).html;
        assert_eq!(
            reedited,
            "<p>x</p><hr data-align=\"center\" data-rule-color=\"#b5c4df\" data-rule-width=\"50%\" data-rule-height=\"2px\">"
        );
    }

    #[test]
    fn a_horizontal_rule_keeps_its_length_colour_thickness_and_alignment() {
        let rule = "<hr data-rule-color='#b5c4df' data-rule-width='210px' data-rule-height='1px'>";
        let body = normalize(&format!("<p>签名</p>{rule}")).unwrap();
        assert_eq!(
            body.html,
            "<p>签名</p><hr data-rule-color=\"#b5c4df\" data-rule-width=\"210px\" data-rule-height=\"1px\">"
        );
        assert_eq!(body.text, "签名\n---");
        assert_eq!(normalize(&body.html).unwrap(), body);

        let email = email_document(&body.html);
        assert!(
            email.contains(
                "<hr style=\"border:none;border-top:1px solid #b5c4df;width:210px;max-width:100%;margin:12px 0\">"
            ),
            "{email}"
        );

        // Alignment only moves a rule that is shorter than the available width.
        let centred = normalize("<hr data-rule-width='50%' data-align='center'>").unwrap();
        assert_eq!(
            centred.html,
            "<hr data-align=\"center\" data-rule-width=\"50%\">"
        );
        let email = email_document(&centred.html);
        assert!(
            email.contains(
                "<hr style=\"border:none;border-top:1px solid #d1d5db;width:50%;max-width:100%;margin:12px auto\">"
            ),
            "{email}"
        );
        let right =
            normalize("<hr data-rule-width='90px' data-rule-height='2px' data-align='right'>")
                .unwrap();
        let email = email_document(&right.html);
        assert!(
            email.contains(
                "<hr style=\"border:none;border-top:2px solid #d1d5db;width:90px;max-width:100%;margin:12px 0 12px auto\">"
            ),
            "{email}"
        );

        // Quoted mail drops the sender's rule styling like every other controlled attribute.
        assert_eq!(quote_source(Some(rule), ""), "<hr>");

        // Values outside the controlled vocabulary are dropped; the rule itself stays.
        let dropped = normalize(
            "<hr data-rule-color='url(https://tracker.example/x)' data-rule-width='9000px' data-rule-height='0px' data-align='justify' style='width:10px'>",
        )
        .unwrap();
        assert_eq!(dropped.html, "<hr>");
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
        let body = normalize(&format!(
            "<p><img src=\"{CID}\" width=\"260\" height=\"130\"></p>"
        ))
        .unwrap();
        assert!(email_document(&body.html).contains(&format!(
            "<img src=\"{CID}\" width=\"260\" height=\"130\" style=\"max-width: 100%; height: auto\">"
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

    const SIG_ID: &str = "6f1f7f5e-0f4a-4f77-9a3e-6b6f0f1d2c3b";

    fn source_signature(html: &str) -> NormalizedBody {
        normalize_signature(html, SignatureEditorMode::Source).unwrap()
    }

    fn source_block(inner: &str) -> String {
        format!(
            "<div data-mailx-signature=\"{SIG_ID}\" data-mailx-signature-mode=\"source\">{inner}</div>"
        )
    }

    #[test]
    fn source_signatures_keep_tables_fonts_centering_and_controlled_styles() {
        let body = source_signature(
            r##"<table width="600" cellpadding="0" cellspacing="4" border="1" align="center" bgcolor="#ffffff" style="border-collapse:collapse;width:600px">
                 <tr><td width="100%" height="40" align="left" valign="middle" bgcolor="#f5f5f5" colspan="2" style="padding:0 12px;background-color:#f5f5f5">
                   <font color="#333333" face="Arial" size="2"><center><big>Alice</big> <small>Example</small></center></font>
                 </td></tr>
                 <tr><td>one</td><td>two</td></tr>
               </table>
               <p style="margin:0;color:#333;font-family:'Helvetica Neue',Arial;line-height:1.4">Product Design</p>"##,
        );
        for expected in [
            "<table align=\"center\" bgcolor=\"#ffffff\" border=\"1\" cellpadding=\"0\" cellspacing=\"4\" style=\"border-collapse:collapse;width:600px\" width=\"600\">",
            "<td align=\"left\" bgcolor=\"#f5f5f5\" colspan=\"2\" height=\"40\" style=\"padding:0 12px;background-color:#f5f5f5\" valign=\"middle\" width=\"100%\">",
            "<font color=\"#333333\" face=\"Arial\" size=\"2\"><center><big>Alice</big> <small>Example</small></center></font>",
            "<p style=\"margin:0;color:#333;font-family:&quot;Helvetica Neue&quot;,Arial;line-height:1.4\">Product Design</p>",
        ] {
            assert!(body.html.contains(expected), "{expected}\n{}", body.html);
        }
        assert!(!body.html.contains("data-mailx"), "{}", body.html);
        // Saving the same source twice produces the same bytes.
        assert_eq!(source_signature(&body.html), body);
    }

    #[test]
    fn source_signatures_drop_layout_hiding_and_resource_constructs() {
        let body = source_signature(&format!(
            concat!(
                r#"<p onclick="steal()" style="position:fixed;top:0;z-index:9;color:red">Keep</p>"#,
                r#"<p style="display:none;opacity:0">Hidden</p>"#,
                r#"<p style="background-image:url(https://tracker.example/p.gif)">Text</p>"#,
                r#"<p style="width:expression(alert(1))">Scriptish</p>"#,
                r#"<a href="javascript:alert(1)">link</a><a href="https://example.com" target="_blank">site</a>"#,
                r#"<img src="https://tracker.example/a.png" alt="remote">"#,
                r#"<img src="data:image/png;base64,AAAA" alt="inline">"#,
                r#"<img src="{}" alt="kept" onerror="steal()">"#,
                r#"<span data-mailx-var="date">{{date}}</span>"#,
                r#"<script>alert(1)</script><style>p{{color:red}}</style>"#,
            ),
            CID
        ));
        assert!(
            body.html.contains("<p style=\"color:red\">Keep</p>"),
            "{}",
            body.html
        );
        assert!(body.html.contains("<p>Hidden</p>"), "{}", body.html);
        assert!(body.html.contains("<p>Text</p>"), "{}", body.html);
        assert!(body.html.contains("<p>Scriptish</p>"), "{}", body.html);
        assert!(
            body.html
                .contains("<a href=\"https://example.com\">site</a>")
        );
        assert!(!body.html.contains("javascript:"));
        assert!(!body.html.contains("target"));
        assert!(!body.html.contains("tracker.example"));
        assert!(!body.html.contains("base64"));
        assert!(!body.html.contains("data-mailx"));
        assert!(!body.html.contains("script") && !body.html.contains("style>"));
        assert_eq!(
            body.text,
            "Keep\nHidden\nText\nScriptish\nlinksite <https://example.com>[kept]{date}"
        );
    }

    #[test]
    fn nested_signature_blocks_lose_their_marker_and_profile() {
        let id = "11111111-2222-4333-8444-555555555555";
        let body = source_signature(&format!(
            "<div><div data-mailx-signature=\"{id}\" data-mailx-signature-mode=\"source\"><table><tr><td>nested</td></tr></table></div></div>"
        ));
        assert!(!body.html.contains("data-mailx"), "{}", body.html);
        // The outer div unwraps too; only the table content remains.
        assert_eq!(
            body.html,
            "<div><div><table><tbody><tr><td>nested</td></tr></tbody></table></div></div>"
        );
        assert_eq!(body.text, "nested");
    }

    #[test]
    fn draft_source_blocks_keep_layout_while_visual_blocks_stay_strict() {
        let source = source_block("<table><tr><td>A</td><td>B</td></tr></table>");
        let visual = format!(
            "<div data-mailx-signature=\"{SIG_ID}\" data-mailx-signature-mode=\"visual\"><table><tr><td>A</td><td>B</td></tr></table><p>Vi</p></div>"
        );
        let body = normalize(&format!("<p>Hello</p>{source}{visual}")).unwrap();
        assert!(
            body.html
                .contains("<table><tbody><tr><td>A</td><td>B</td></tr></tbody></table>"),
            "{}",
            body.html
        );
        assert!(body.html.contains(&format!(
            "<div data-mailx-signature=\"{SIG_ID}\" data-mailx-signature-mode=\"source\">"
        )));
        assert!(body.html.contains(&format!(
            "<div data-mailx-signature=\"{SIG_ID}\" data-mailx-signature-mode=\"visual\">"
        )));
        // Everything inside the visual block crosses the strict profile.
        assert!(!body.html.contains("visual\"><table"), "{}", body.html);
        assert!(
            body.html.contains("visual\">AB<p>Vi</p></div>"),
            "{}",
            body.html
        );
        assert_eq!(body.text, "Hello\nA B\nAB\nVi");
        assert_eq!(normalize(&body.html).unwrap(), body);
    }

    #[test]
    fn source_profile_needs_a_real_id_either_on_the_block_or_in_storage() {
        let inner = "<table><tr><td>A</td><td>B</td></tr></table>";
        let set: HashSet<String> = [SIG_ID.to_owned()].into_iter().collect();
        // No mode on the block, but the id is a stored source signature.
        let id_only = format!("<div data-mailx-signature=\"{SIG_ID}\">{inner}</div><p>x</p>");
        let body = normalize_with_source_ids(&id_only, &set).unwrap();
        assert!(body.html.contains("<table>"), "{}", body.html);
        assert!(body.html.contains("data-mailx-signature-mode=\"source\""));
        // Unknown and empty ids are ordinary divs: strict profile.
        let unknown = format!(
            "<div data-mailx-signature=\"22222222-2222-4222-8222-222222222222\">{inner}</div>"
        );
        assert!(!normalize(&unknown).unwrap().html.contains("<table>"));
        let empty = format!(
            "<div data-mailx-signature=\"\" data-mailx-signature-mode=\"source\">{inner}</div>"
        );
        assert!(!normalize(&empty).unwrap().html.contains("<table>"));
        // The mode attribute alone is enough, as a self-declared block.
        let declared = source_block(inner);
        assert!(normalize(&declared).unwrap().html.contains("<table>"));
    }

    #[test]
    fn a_source_block_below_the_top_level_is_just_content() {
        let inner = format!(
            "<div class=\"frame\">{}</div>",
            source_block("<table><tr><td>A</td></tr></table>")
        );
        let body = normalize(&inner).unwrap();
        assert!(!body.html.contains("<table>"), "{}", body.html);
        assert!(!body.html.contains("data-mailx-signature-mode"));
        assert_eq!(body.text, "A");
    }

    #[test]
    fn sent_signatures_keep_layout_but_no_application_attributes_or_default_styles() {
        let body = normalize(&format!(
            "<p>Hi</p>{}",
            source_block(
                "<table width=\"600\" style=\"border-collapse:collapse\"><tr><td style=\"padding:0\">A</td><td>B</td></tr></table><p style=\"margin:0;color:#333\">Sig</p><p></p>"
            )
        ))
        .unwrap();
        let html = email_document(&body.html);
        assert!(!html.contains("data-mailx"), "{html}");
        assert!(
            html.contains("<div style=\"white-space:normal\">"),
            "{html}"
        );
        assert!(
            html.contains("<table style=\"border-collapse:collapse\" width=\"600\">"),
            "{html}"
        );
        assert!(html.contains("<td style=\"padding:0\">A</td>"), "{html}");
        assert!(
            html.contains("<p style=\"margin:0;color:#333\">Sig</p>"),
            "{html}"
        );
        // No application defaults inside the block: the author's empty
        // paragraph stays empty and its paragraphs keep their own styles.
        assert!(html.contains("</p><p></p></div>"), "{html}");
        assert!(!html.contains("max-width: 100%"), "{html}");
        assert_eq!(normalize(&body.html).unwrap(), body);
    }

    #[test]
    fn outgoing_source_signature_drops_dangling_images_keeps_styles_and_reads_tables() {
        let a = "0123456789abcdef0123456789abcdef@x.io";
        let b = "fedcba9876543210fedcba9876543210@x.io";
        let block = source_block(&format!(
            "<table><tr><td style=\"color:#333\">W</td><td>X</td></tr><tr><td>Y</td><td>Z</td></tr></table><img src=\"cid:{a}\"><img src=\"cid:{b}\" alt=\"gone\">"
        ));
        let body = normalize(&format!("<p>Hi</p>{block}")).unwrap();
        assert!(body.html.contains(&format!("cid:{a}")) && body.html.contains(&format!("cid:{b}")));
        assert_eq!(body.text, "Hi\nW X\nY Z\n[image][gone]");
        let out = outgoing_body(&body.html, &[(a.to_owned(), "logo.png".to_owned())]).unwrap();
        assert!(
            out.html.contains(a) && !out.html.contains(b),
            "{}",
            out.html
        );
        assert!(out.html.contains("style=\"color:#333\""));
        assert_eq!(out.text, "Hi\nW X\nY Z\n[logo.png]");
        // The intermediate draft form keeps the marker so the final serializer
        // knows which profile the block uses; the message itself has none.
        assert!(out.html.contains("data-mailx-signature-mode=\"source\""));
        let html = email_document(&out.html);
        assert!(
            !html.contains("data-mailx") && html.contains("<table>"),
            "{html}"
        );
        assert!(
            html.contains("<div style=\"white-space:normal\">"),
            "{html}"
        );
    }

    #[test]
    fn quoted_source_still_uses_the_strict_profile_when_it_has_tables_and_styles() {
        let data_html = quote_source(
            Some(
                "<table><tr><td style='color:red'>A</td><td>B</td></tr></table><p style='font-size:40px'>C</p>",
            ),
            "",
        );
        assert!(
            data_html.contains(
                "<table><tbody><tr><td><p>A</p></td><td><p>B</p></td></tr></tbody></table>"
            ) && !data_html.contains("style="),
            "{data_html}"
        );
        assert_eq!(normalize(&data_html).unwrap().text, "A B\nC");

        let layout_html = quote_source(
            Some(
                "<table border='0' width='600'><tr><td style='color:red'>A</td><td>B</td></tr></table><p style='font-size:40px'>C</p>",
            ),
            "",
        );
        assert!(
            !layout_html.contains("<table") && !layout_html.contains("style="),
            "{layout_html}"
        );
        assert_eq!(normalize(&layout_html).unwrap().text, "A\nB\nC");
    }

    #[test]
    fn visual_signatures_keep_their_palette_and_alignment() {
        let body = normalize_signature(
            "<p data-align=\"center\"><span data-color=\"red\"><mark data-highlight=\"yellow\"><strong>Alice</strong></mark></span></p>",
            SignatureEditorMode::Visual,
        )
        .unwrap();
        assert_eq!(
            body.html,
            "<p data-align=\"center\"><span data-color=\"red\"><mark data-highlight=\"yellow\"><strong>Alice</strong></mark></span></p>"
        );
        assert!(email_document(&body.html).contains(
            "<p style=\"margin:0;text-align:center\"><span style=\"color:#dc2626\"><mark style=\"background-color:#fef08a;color:#dc2626\"><strong>Alice</strong></mark></span></p>"
        ));
    }

    #[test]
    fn signature_block_writer_records_the_editor_mode() {
        assert!(
            signature_block_html(SIG_ID, "<p>x</p>", SignatureEditorMode::Source, true)
                .contains("data-mailx-signature-mode=\"source\"")
        );
        assert!(
            signature_block_html(SIG_ID, "<p>x</p>", SignatureEditorMode::Visual, true)
                .contains("data-mailx-signature-mode=\"visual\"")
        );
        assert_eq!(
            signature_block_html(SIG_ID, "   ", SignatureEditorMode::Source, true),
            ""
        );
    }

    #[test]
    fn signature_block_writer_prepends_divider_for_visual_only_with_dedup() {
        let with_divider =
            signature_block_html(SIG_ID, "<p>Alice</p>", SignatureEditorMode::Visual, true);
        assert_eq!(
            with_divider,
            format!(
                "<div data-mailx-signature=\"{SIG_ID}\" data-mailx-signature-mode=\"visual\">{DEFAULT_SIGNATURE_DIVIDER_HTML}<p>Alice</p></div>"
            )
        );
        let email = email_document(&with_divider);
        assert!(email.contains(
            "<hr style=\"border:none;border-top:1px solid #b5c4df;width:210px;max-width:100%;margin:12px 0\">"
        ));
        assert!(!email.contains("data-mailx-signature"));

        let outgoing = outgoing_body(&with_divider, &[]).unwrap();
        assert!(
            outgoing.text.contains("---\n\nAlice") || outgoing.text.contains("---\nAlice"),
            "expected plain-text divider above signature, got {:?}",
            outgoing.text
        );

        let without_divider =
            signature_block_html(SIG_ID, "<p>Alice</p>", SignatureEditorMode::Visual, false);
        assert!(!without_divider.contains("<hr"));

        let source =
            signature_block_html(SIG_ID, "<p>Alice</p>", SignatureEditorMode::Source, true);
        assert!(!source.contains("<hr"));

        for empty in ["<p></p>", "<p><br></p>", "<p>&nbsp;</p>", "<div></div>"] {
            let block = signature_block_html(SIG_ID, empty, SignatureEditorMode::Visual, true);
            assert!(
                !block.contains("<hr"),
                "empty visual signature must not get stray divider for {empty}: {block}"
            );
        }

        for existing in [
            "<hr><p>Alice</p>",
            "<p></p><hr data-rule-width=\"100px\"><p>Alice</p>",
            "<p><br></p><hr><p>Alice</p>",
            "<div><hr></div><p>Alice</p>",
            "<div></div><hr><p>Alice</p>",
            "<p>-- </p><p>Alice</p>",
            "<p>--</p><p>Alice</p>",
            "<p>--&nbsp;</p><p>Alice</p>",
            "<p>--&nbsp;Alice</p>",
            "<p>--&nbsp;<br>Alice</p>",
            "<p>--<br>Alice</p>",
            "<p>---<br>Alice</p>",
            "<p>---</p><p>Alice</p>",
            "<p>———</p><p>Alice</p>",
        ] {
            let block = signature_block_html(SIG_ID, existing, SignatureEditorMode::Visual, true);
            assert!(
                !block.contains(DEFAULT_SIGNATURE_DIVIDER_HTML),
                "unexpected duplicate divider for {existing}: {block}"
            );
        }

        let leading_text = signature_block_html(
            SIG_ID,
            "<p>Best regards,</p><hr><p>Alice</p>",
            SignatureEditorMode::Visual,
            true,
        );
        assert!(leading_text.contains(DEFAULT_SIGNATURE_DIVIDER_HTML));

        let leading_br = signature_block_html(
            SIG_ID,
            "<p><br>Alice</p>",
            SignatureEditorMode::Visual,
            true,
        );
        assert!(leading_br.contains(DEFAULT_SIGNATURE_DIVIDER_HTML));
    }

    #[test]
    fn block_indent_whitelist_email_styles_and_quote_stripping() {
        let input = concat!(
            "<p data-indent=\"1\">One</p>",
            "<h1 data-align=\"center\" data-indent=\"2\">Title</h1>",
            "<h2 data-indent=\"3\">Sub</h2>",
            "<h3 data-indent=\"6\">Deep</h3>",
            "<blockquote><p data-indent=\"2\">Quoted</p></blockquote>",
            "<p data-indent=\"0\">Zero</p>",
            "<p data-indent=\"7\">TooDeep</p>",
            "<p data-indent=\"-1\">Neg</p>",
            "<p data-indent=\"2em\">Unit</p>",
            "<p data-indent=\" 1\">Space</p>",
            "<ul><li><p data-indent=\"2\">Item</p></li></ul>",
        );
        let body = normalize(input).unwrap();
        assert_eq!(
            body.html,
            concat!(
                "<p data-indent=\"1\">One</p>",
                "<h1 data-align=\"center\" data-indent=\"2\">Title</h1>",
                "<h2 data-indent=\"3\">Sub</h2>",
                "<h3 data-indent=\"6\">Deep</h3>",
                "<blockquote><p data-indent=\"2\">Quoted</p></blockquote>",
                "<p>Zero</p>",
                "<p>TooDeep</p>",
                "<p>Neg</p>",
                "<p>Unit</p>",
                "<p>Space</p>",
                "<ul><li><p>Item</p></li></ul>",
            )
        );
        assert_eq!(
            body.text,
            "One\nTitle\nSub\nDeep\n> Quoted\nZero\nTooDeep\nNeg\nUnit\nSpace\n- Item"
        );

        let email = email_document(&body.html);
        assert!(
            email.contains("<p style=\"margin:0 0 0 2em\">One</p>"),
            "{email}"
        );
        assert!(
            email.contains(
                "<h1 style=\"margin:0 0 0 4em;font-size:20px;font-weight:bold;text-align:center\">Title</h1>"
            ),
            "{email}"
        );
        assert!(
            email.contains(
                "<h2 style=\"margin:0 0 0 6em;font-size:18px;font-weight:bold\">Sub</h2>"
            ),
            "{email}"
        );
        assert!(
            email.contains(
                "<h3 style=\"margin:0 0 0 12em;font-size:16px;font-weight:bold\">Deep</h3>"
            ),
            "{email}"
        );
        assert!(email.contains("<p style=\"margin:0\">Zero</p>"), "{email}");
        assert!(
            email.contains(
                "<ul style=\"margin-top:0;margin-bottom:0\"><li><p style=\"margin:0\">Item</p></li></ul>"
            ),
            "{email}"
        );

        let quoted = quote_source(Some("<p data-indent=\"2\">Original</p>"), "");
        assert_eq!(quoted, "<p>Original</p>");
    }

    #[test]
    fn first_line_indent_whitelist_email_style_and_quote_stripping() {
        let input = concat!(
            "<p data-first-indent=\"1\">First</p>",
            "<p data-first-indent=\"2\">Two</p>",
            "<p data-first-indent=\"\">Empty</p>",
            "<h1 data-first-indent=\"1\">Title</h1>",
            "<ul><li><p data-first-indent=\"1\">Item</p></li></ul>",
            "<p data-indent=\"1\" data-first-indent=\"1\">Both</p>",
            "<p data-align=\"center\" data-first-indent=\"1\">Centered</p>",
        );
        let body = normalize(input).unwrap();
        assert_eq!(
            body.html,
            concat!(
                "<p data-first-indent=\"1\">First</p>",
                "<p>Two</p>",
                "<p>Empty</p>",
                "<h1>Title</h1>",
                "<ul><li><p>Item</p></li></ul>",
                "<p data-indent=\"1\" data-first-indent=\"1\">Both</p>",
                "<p data-align=\"center\" data-first-indent=\"1\">Centered</p>",
            )
        );

        let email = email_document(&body.html);
        assert!(
            email.contains("<p style=\"margin:0;text-indent:2em\">First</p>"),
            "{email}"
        );
        // The block indent and the first-line indent compose.
        assert!(
            email.contains("<p style=\"margin:0 0 0 2em;text-indent:2em\">Both</p>"),
            "{email}"
        );
        // Alignment wins over the first-line indent.
        assert!(
            email.contains("<p style=\"margin:0;text-align:center\">Centered</p>"),
            "{email}"
        );

        let quoted = quote_source(Some("<p data-first-indent=\"1\">Original</p>"), "");
        assert_eq!(quoted, "<p>Original</p>");
    }

    #[test]
    fn composer_tables_canonicalize_project_to_email_and_roundtrip_edit_as_new() {
        let raw = concat!(
            "<table border=\"1\" style=\"width:999px\" onclick=\"bad()\">",
            "<caption>周报摘要</caption>",
            "<thead><tr><td align=\"center\" data-colwidth=\"120\">姓名</td><th align=\"right\" data-bg=\"blue\" data-colwidth=\"240\">工作内容</th></tr></thead>",
            "<tbody><tr><td>张三</td><td colspan=\"1\" rowspan=\"2\" data-bg=\"yellow\"><p>完成表格支持</p><p>补齐测试</p></td></tr>",
            "<tr><td></td></tr></tbody></table>",
        );
        let body = normalize(raw).unwrap();
        assert_eq!(
            body.html,
            concat!(
                "<p><strong>周报摘要</strong></p>",
                "<table><tbody>",
                "<tr><th data-colwidth=\"120\"><p data-align=\"center\">姓名</p></th><th data-colwidth=\"240\" data-bg=\"blue\"><p data-align=\"right\">工作内容</p></th></tr>",
                "<tr><td><p>张三</p></td><td rowspan=\"2\" data-bg=\"yellow\"><p>完成表格支持</p><p>补齐测试</p></td></tr>",
                "<tr><td><p></p></td></tr>",
                "</tbody></table>",
            )
        );
        assert!(!body.html.contains("style="));
        assert!(!body.html.contains("onclick"));
        // Normalization is byte-for-byte idempotent.
        assert_eq!(normalize(&body.html).unwrap(), body);
        assert_eq!(
            body.text,
            "周报摘要\n姓名 工作内容\n张三 完成表格支持 补齐测试"
        );

        // Outgoing email emits conservative inline table CSS and explicit widths.
        let email = email_document(&body.html);
        assert!(
            email.contains("<table style=\"border-collapse:collapse;width:360px;max-width:100%;margin:8px 0;white-space:normal\"><tbody>"),
            "{email}"
        );
        assert!(email.contains("background-color:#f9fafb"), "{email}");
        assert!(email.contains("background-color:#eff6ff"), "{email}");
        assert!(email.contains("background-color:#fefce8"), "{email}");
        assert!(email.contains("width:120px"), "{email}");
        assert!(email.contains("width:240px"), "{email}");
        assert!(email.contains("<p style=\"margin:0\"><br></p>"), "{email}");

        // EditAsNew recovers table structure, palette background, colwidth, rowspan, and alignment.
        let reedited = edit_cached_source(Some(&email), &[], "", &HashMap::new());
        assert!(reedited.html.contains("<table"), "{}", reedited.html);
        assert!(
            reedited.html.contains("data-colwidth=\"120\""),
            "{}",
            reedited.html
        );
        assert!(
            reedited.html.contains("data-colwidth=\"240\""),
            "{}",
            reedited.html
        );
        assert!(
            reedited.html.contains("data-bg=\"blue\""),
            "{}",
            reedited.html
        );
        assert!(
            reedited.html.contains("data-bg=\"yellow\""),
            "{}",
            reedited.html
        );
        assert!(reedited.html.contains("rowspan=\"2\""), "{}", reedited.html);
        assert!(
            reedited.html.contains("data-align=\"center\""),
            "{}",
            reedited.html
        );
        assert!(
            reedited.html.contains("data-align=\"right\""),
            "{}",
            reedited.html
        );
        assert!(!reedited.html.contains("style="), "{}", reedited.html);
    }

    #[test]
    fn nested_tables_flatten_in_drafts_and_outer_wrappers_unwrap_in_quotes() {
        let nested = normalize(
            "<table><tr><td><table><tr><td>内1</td><td>内2</td></tr></table></td><td>外</td></tr></table>",
        )
        .unwrap();
        assert_eq!(
            nested.html,
            "<table><tbody><tr><td><p>内1</p><p>内2</p></td><td><p>外</p></td></tr></tbody></table>"
        );
        assert_eq!(nested.text, "内1 内2 外");

        // Outer marketing wrapper table unwraps while the inner real data table survives.
        let marketing = concat!(
            "<table width=\"600\" border=\"0\" cellpadding=\"0\"><tr><td>",
            "<p>日报</p>",
            "<table border=\"1\"><tr><th>项目</th><th>状态</th></tr><tr><td>MailX</td><td>正常</td></tr></table>",
            "</td></tr></table>",
        );
        let quoted = quote_source(Some(marketing), "");
        assert_eq!(
            quoted,
            "<p>日报</p><table><tbody><tr><th><p>项目</p></th><th><p>状态</p></th></tr><tr><td><p>MailX</p></td><td><p>正常</p></td></tr></tbody></table>"
        );

        // 1x1 card wrapper without th unwraps in quote mode.
        let card = quote_source(Some("<table><tr><td>Solo card</td></tr></table>"), "");
        assert_eq!(card, "<p>Solo card</p>");
    }

    #[test]
    fn table_attributes_enforce_bounds_and_visual_signatures_reject_tables() {
        let bounded = normalize(
            "<table><tr><td colspan=\"999\" rowspan=\"0\" data-bg=\"neon\" data-colwidth=\"10,5000\">X</td><td colspan=\"2\" data-colwidth=\"120,180\">Y</td></tr></table>",
        )
        .unwrap();
        assert_eq!(
            bounded.html,
            "<table><tbody><tr><td><p>X</p></td><td colspan=\"2\" data-colwidth=\"120,180\"><p>Y</p></td></tr></tbody></table>"
        );

        // Empty table without valid cells is dropped.
        assert_eq!(normalize("<table><tr></tr></table>").unwrap().html, "");

        // Templates allow tables, visual standalone signatures do not.
        let tpl = normalize_template("<table><tr><th>A</th><th>B</th></tr></table>").unwrap();
        assert!(
            tpl.html.contains(
                "<table><tbody><tr><th><p>A</p></th><th><p>B</p></th></tr></tbody></table>"
            )
        );
        let visual_sig = normalize_signature(
            "<table><tr><th>A</th><th>B</th></tr></table>",
            SignatureEditorMode::Visual,
        )
        .unwrap();
        assert!(!visual_sig.html.contains("<table"), "{}", visual_sig.html);
        assert_eq!(visual_sig.text, "AB");
    }

    #[test]
    fn table_cells_affect_untouched_fingerprint_and_empty_table_plain_text() {
        let empty_table = "<table><tbody><tr><td><p></p></td><td><p></p></td></tr></tbody></table>";
        let body = normalize(empty_table).unwrap();
        assert_eq!(body.text, "");
        assert_eq!(table_cells_outside_signature(&body.html), 2);
        assert_ne!(
            untouched_fingerprint("", empty_table, 0, 0),
            untouched_fingerprint("", "<p></p>", 0, 0)
        );
        // Adding a row changes the fingerprint even before text is typed.
        let two_rows = "<table><tbody><tr><td><p></p></td><td><p></p></td></tr><tr><td><p></p></td><td><p></p></td></tr></tbody></table>";
        assert_ne!(
            untouched_fingerprint("", empty_table, 0, 0),
            untouched_fingerprint("", two_rows, 0, 0)
        );
    }

    #[test]
    fn merged_colwidth_zeros_signature_inside_cell_and_tight_table_budget_are_handled() {
        // Partial colwidth from prosemirror-tables on merged cells (0 = unset sub-column)
        // survives Draft normalization, while all-zero values are dropped and Email omits partial widths.
        let partial = normalize(concat!(
            "<table><tbody>",
            "<tr><td colspan=\"2\" data-colwidth=\"0,180\">Merged A</td><td data-colwidth=\"0\">B</td></tr>",
            "<tr><td colspan=\"2\" data-colwidth=\"120,0\">Merged C</td><td data-colwidth=\"0,0\">D</td></tr>",
            "</tbody></table>",
        ))
        .unwrap();
        assert_eq!(
            partial.html,
            concat!(
                "<table><tbody>",
                "<tr><td colspan=\"2\" data-colwidth=\"0,180\"><p>Merged A</p></td><td><p>B</p></td></tr>",
                "<tr><td colspan=\"2\" data-colwidth=\"120,0\"><p>Merged C</p></td><td><p>D</p></td></tr>",
                "</tbody></table>",
            )
        );
        let email = email_document(&partial.html);
        assert!(email.contains("width:100%"), "{email}");
        assert!(!email.contains("width:180px"), "{email}");
        assert!(!email.contains("width:120px"), "{email}");

        // A signature wrapper inside a table cell must be stripped so it cannot hijack signature stripping.
        let sig_in_cell = normalize(concat!(
            "<table><tbody><tr><td>",
            "<div data-mailx-signature=\"11111111-1111-4111-8111-111111111111\"><p>Inside</p></div>",
            "</td></tr></tbody></table>",
        ))
        .unwrap();
        assert!(
            !sig_in_cell.html.contains("data-mailx-signature"),
            "{}",
            sig_in_cell.html
        );
        assert_eq!(sig_in_cell.text, "Inside");

        // Under a tight serialization budget, a non-empty cell must never silently collapse to `<p></p>`.
        let doc = Html::parse_fragment(
            "<table><tr><td>RowOne</td><td>SecondCellValue</td></tr><tr><td>RowTwo</td><td>Tail</td></tr></table>",
        );
        let full_first_row = "<table><tbody><tr><td><p>RowOne</p></td><td><p>SecondCellValue</p></td></tr></tbody></table>";
        // Budget just short of fitting `<p>SecondCellValue</p>` inside the second cell.
        for limit in 40..full_first_row.len() {
            let cut = serialize(
                &doc,
                Mode::Quote(SupportedLocale::ZhCn, false),
                None,
                limit,
                None,
                None,
            );
            assert!(cut.len() <= limit, "limit={limit}, cut={cut}");
            assert!(
                !cut.contains("<td><p></p></td>"),
                "non-empty cell was silently wiped at limit={limit}: {cut}"
            );
        }
    }

    #[test]
    fn rich_html_block_round_trips_blocks_hidden_css_and_counts_as_user_content() {
        let cid = "0123456789abcdef0123456789abcdef@example.test";
        let raw = format!(
            concat!(
                "<div data-mailx-html-block=\"\">",
                "<table width=\"100%\" cellpadding=\"8\" style=\"border-collapse:collapse;background-color:#f8fafc\">",
                "<tr><td style=\"color:#1f2937;font-size:14px;margin-left:16px\">Summary<span style=\"font-size:0.875rem\">Note</span></td>",
                "<td style=\"color:transparent;font-size:0px;line-height:0;width:0;letter-spacing:-5px;position:fixed\">",
                "HiddenAttempt",
                "<font color=\"transparent\" size=\"-3\">FontHidden</font>",
                "<font size=\"1\">SmallFont</font>",
                "<span style=\"font-size:0.5em;line-height:0.5em;margin-left:4000px;padding-right:300px\">Compounding</span>",
                "</td></tr>",
                "</table>",
                "<img src=\"cid:{cid}\" alt=\"Chart\">",
                "<img src=\"https://tracker.invalid/pixel.gif\">",
                "<script>alert(1)</script>",
                "</div>",
            ),
            cid = cid,
        );
        let normalized = normalize(&raw).unwrap();
        assert!(
            normalized
                .html
                .starts_with("<div data-mailx-html-block=\"\">"),
            "{}",
            normalized.html
        );
        assert!(
            normalized.html.contains("border-collapse:collapse"),
            "{}",
            normalized.html
        );
        assert!(
            normalized
                .html
                .contains("color:#1f2937;font-size:14px;margin-left:16px"),
            "{}",
            normalized.html
        );
        assert!(
            normalized.html.contains("font-size:0.875rem"),
            "{}",
            normalized.html
        );
        assert!(
            !normalized.html.contains("transparent"),
            "{}",
            normalized.html
        );
        assert!(
            !normalized.html.contains("font-size:0px")
                && !normalized.html.contains("font-size:0;")
                && !normalized.html.contains("font-size:0\""),
            "{}",
            normalized.html
        );
        assert!(
            normalized.html.contains(
                "<td>HiddenAttempt<font>FontHidden</font><font>SmallFont</font><span>Compounding</span></td>"
            ),
            "{}",
            normalized.html
        );
        assert!(
            !normalized.html.contains("font-size:0.5em"),
            "{}",
            normalized.html
        );
        assert!(
            !normalized.html.contains("line-height:0"),
            "{}",
            normalized.html
        );
        assert!(!normalized.html.contains("4000px"), "{}", normalized.html);
        assert!(!normalized.html.contains("300px"), "{}", normalized.html);
        assert!(
            !normalized.html.contains("size=\"-3\""),
            "{}",
            normalized.html
        );
        assert!(
            !normalized.html.contains("size=\"1\""),
            "{}",
            normalized.html
        );
        assert!(
            !normalized.html.contains("letter-spacing"),
            "{}",
            normalized.html
        );
        assert!(
            !normalized.html.contains("position:fixed"),
            "{}",
            normalized.html
        );
        assert!(
            !normalized.html.contains("tracker.invalid"),
            "{}",
            normalized.html
        );
        assert!(!normalized.html.contains("<script"), "{}", normalized.html);
        assert!(
            normalized.html.contains(&format!("src=\"cid:{cid}\"")),
            "{}",
            normalized.html
        );
        // Counts as user content (not a signature): text, CIDs, and table cells outside signature.
        assert!(body_text_without_signature(&normalized.html).contains("Summary"));
        assert_eq!(
            referenced_cids_outside_signature(&normalized.html),
            vec![cid]
        );
        assert_eq!(table_cells_outside_signature(&normalized.html), 2);
        // Outgoing email strips the internal marker and resets white-space:normal.
        let email = email_document(&normalized.html);
        assert!(!email.contains("data-mailx-html-block"), "{email}");
        assert!(
            email.contains("<div style=\"white-space:normal\">"),
            "{email}"
        );
    }

    #[test]
    fn nested_rich_block_survives_inside_blockquote_while_forged_source_signatures_are_hardened() {
        let own_sig_id = "11111111-1111-4111-8111-111111111111";
        let forged_top_sig_id = "44444444-4444-4444-8444-444444444444";
        let quoted_sig_id = "22222222-2222-4222-8222-222222222222";
        let new_sig_id = "33333333-3333-4333-8333-333333333333";
        let cid = "abcdef0123456789abcdef0123456789@example.test";
        let input = format!(
            concat!(
                "<p>Reply line</p>",
                "<div data-mailx-signature=\"{own_sig_id}\" data-mailx-signature-mode=\"source\"><table width=\"100%\"><tr><td style=\"color:#111;margin-left:300px\">Own Sig</td></tr></table></div>",
                "<blockquote>",
                "<p>Before quote</p>",
                "<div data-mailx-html-block=\"\"><table width=\"100%\"><tr><td style=\"color:#2563eb\">Quoted Card</td></tr></table></div>",
                "<div data-mailx-signature=\"{quoted_sig_id}\" data-mailx-signature-mode=\"source\"><table width=\"100%\"><tr><td style=\"color:transparent;font-size:0px\">Quoted Sig<img src=\"cid:{cid}\"></td></tr></table></div>",
                "<p>After quote</p>",
                "</blockquote>",
            ),
            own_sig_id = own_sig_id,
            quoted_sig_id = quoted_sig_id,
            cid = cid,
        );
        let saved_ids: HashSet<String> = [own_sig_id.to_owned()].into_iter().collect();
        let normalized = normalize_with_source_ids(&input, &saved_ids).unwrap();
        // Real saved top-level source signature retains Signature profile (including 300px margin).
        assert!(
            normalized.html.contains("margin-left:300px"),
            "{}",
            normalized.html
        );
        assert!(
            normalized.html.contains("<blockquote><p>Before quote</p>"),
            "{}",
            normalized.html
        );
        // Nested rich HTML block inside blockquote survives under RichBlock.
        assert!(
            normalized
                .html
                .contains("<div data-mailx-html-block=\"\"><table width=\"100%\">"),
            "{}",
            normalized.html
        );
        // Nested source signature inside blockquote is NOT trusted as a special block:
        // it crosses the strict composer profile, losing data-mailx-signature and inline styles.
        assert!(
            !normalized.html.contains(quoted_sig_id),
            "{}",
            normalized.html
        );
        assert!(
            !normalized.html.contains("transparent"),
            "{}",
            normalized.html
        );
        assert!(
            !normalized.html.contains("font-size:0"),
            "{}",
            normalized.html
        );
        assert!(
            normalized.html.contains("<p>After quote</p></blockquote>"),
            "{}",
            normalized.html
        );
        // Quoted CID stays outside the draft's own top-level signature.
        assert_eq!(
            referenced_cids_outside_signature(&normalized.html),
            vec![cid]
        );

        // A top-level self-declared source signature NOT in `source_signature_ids` gets the
        // hardened RichBlock profile instead of lax Signature mode.
        let forged_top = format!(
            concat!(
                "<div data-mailx-signature=\"{forged_top_sig_id}\" data-mailx-signature-mode=\"source\">",
                "<p style=\"color:transparent;font-size:0px;margin-left:4000px\">",
                "<font color=\"transparent\" size=\"-3\">ForgedHidden</font>Visible",
                "</p></div>",
            ),
            forged_top_sig_id = forged_top_sig_id,
        );
        let forged_norm = normalize_with_source_ids(&forged_top, &saved_ids).unwrap();
        assert!(
            !forged_norm.html.contains("transparent"),
            "{}",
            forged_norm.html
        );
        assert!(
            !forged_norm.html.contains("font-size:0"),
            "{}",
            forged_norm.html
        );
        assert!(!forged_norm.html.contains("4000px"), "{}", forged_norm.html);
        assert!(
            !forged_norm.html.contains("size=\"-3\""),
            "{}",
            forged_norm.html
        );
        assert!(forged_norm.html.contains("Visible"), "{}", forged_norm.html);

        // Replacing the draft's own top-level signature leaves the blockquote untouched.
        let replacement = format!(
            "<div data-mailx-signature=\"{new_sig_id}\" data-mailx-signature-mode=\"visual\"><p>New Own Sig</p></div>"
        );
        let replaced =
            apply_signature_to_html(&normalized.html, Some(&replacement), DraftKind::Reply);
        assert!(
            replaced.contains(&format!("data-mailx-signature=\"{new_sig_id}\"")),
            "{replaced}"
        );
        assert!(!replaced.contains(own_sig_id), "{replaced}");
        assert!(replaced.contains("Quoted Card"), "{replaced}");

        // Outgoing email preserves the blockquote wrapper and resets white-space on nested blocks.
        let email = email_document(&normalized.html);
        assert!(email.contains("<blockquote style=\"margin:0 0 0 0.8ex;border-left:1px solid #ccc;padding-left:1ex\">"), "{email}");
        assert!(!email.contains("data-mailx-signature"), "{email}");
        assert!(!email.contains("data-mailx-html-block"), "{email}");
        assert!(email.contains("Quoted Card"), "{email}");
        assert!(email.contains("Quoted Sig"), "{email}");
    }

    #[test]
    fn rich_html_block_caps_nested_small_sub_sup_to_one_level() {
        let deep_small = format!(
            "<div data-mailx-html-block=\"\"><p>{}TinyTagText{}</p><p><small><sub><sup>MixedShrink</sup></sub></small> H<sub>2</sub>O</p></div>",
            "<small>".repeat(25),
            "</small>".repeat(25),
        );
        let normalized = normalize(&deep_small).unwrap();
        assert_eq!(
            normalized.html.matches("<small>").count(),
            2,
            "expected one <small> per independent top-level chain, got: {}",
            normalized.html
        );
        assert!(
            normalized
                .html
                .contains("<p><small>TinyTagText</small></p>"),
            "{}",
            normalized.html
        );
        assert!(
            normalized
                .html
                .contains("<p><small>MixedShrink</small> H<sub>2</sub>O</p>"),
            "{}",
            normalized.html
        );
        assert!(!normalized.html.contains("<sup>"), "{}", normalized.html);
    }

    #[test]
    fn wrap_rich_html_block_preserves_top_level_signature_and_blockquote() {
        let sig_id = "11111111-1111-4111-8111-111111111111";
        let raw = format!(
            concat!(
                "<p style=\"color:#2563eb\">Lead</p>",
                "<div data-mailx-html-block=\"\"><p style=\"color:#16a34a\">AlreadyWrapped</p></div>",
                "<div data-mailx-signature=\"{sig_id}\"><p>Sig</p></div>",
                "<blockquote style=\"border-left:3px solid #2563eb\"><p>Quoted</p></blockquote>",
            ),
            sig_id = sig_id,
        );
        // When updating an existing draft (`preserve_existing_structure = true`),
        // top-level signature divs and blockquotes remain outside the rich block.
        let wrapped_update = wrap_rich_html_block(&raw, true);
        let normalized = normalize(&wrapped_update).unwrap();
        assert!(
            normalized.html.contains(
                "<div data-mailx-html-block=\"\"><p style=\"color:#2563eb\">Lead</p></div>"
            ),
            "{}",
            normalized.html
        );
        assert!(
            normalized
                .html
                .contains("<div data-mailx-html-block=\"\"><p style=\"color:#16a34a\">AlreadyWrapped</p></div>"),
            "{}",
            normalized.html
        );
        assert!(
            normalized.html.contains(&format!(
                "<div data-mailx-signature=\"{sig_id}\"><p>Sig</p></div>"
            )),
            "{}",
            normalized.html
        );
        assert!(
            normalized
                .html
                .contains("<blockquote><p>Quoted</p></blockquote>"),
            "{}",
            normalized.html
        );

        // When creating a new draft or reply intro (`preserve_existing_structure = false`),
        // agent-authored top-level blockquotes are wrapped so their passive styles survive.
        let callout = "<blockquote><p style=\"color:#2563eb\">Callout</p></blockquote>";
        let wrapped_new = wrap_rich_html_block(callout, false);
        let norm_new = normalize(&wrapped_new).unwrap();
        assert!(
            norm_new.html.contains(
                "<div data-mailx-html-block=\"\"><blockquote><p style=\"color:#2563eb\">Callout</p></blockquote></div>"
            ),
            "{}",
            norm_new.html
        );
    }
}
