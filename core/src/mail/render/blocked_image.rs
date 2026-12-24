//! Passive, layout-preserving placeholders for locally blocked remote images.
//!
//! Only invoked at serving time inside `bind(...)` when a provenance-marked
//! `data-mailx-remote` `<img>` slot is not resolved to a bound URL. Stored
//! `sanitized_html` remains untouched so image-slot analysis, quote folding,
//! translation, and later one-time loading continue to operate on the original
//! sanitized `<img>` nodes.
use std::collections::HashMap;

use cssparser::{Delimiter, Parser, ParserInput, Token, parse_important};
use ego_tree::{NodeId, Tree};
use html5ever::QualName;
use scraper::{
    Node,
    node::{Element, Text},
};

const MAX_LABEL_CHARS: usize = 200;

const SAFE_LAYOUT_PROPS: &[&str] = &[
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "float",
    "clear",
    "vertical-align",
    "min-width",
    "max-width",
    "min-height",
    "max-height",
    "border-radius",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-bottom-right-radius",
    "border-bottom-left-radius",
    "align-self",
    "flex",
    "flex-grow",
    "flex-shrink",
    "flex-basis",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Placeholder {
    classes: String,
    style: Option<String>,
    role: Option<&'static str>,
    aria_hidden: bool,
    aria_label: Option<String>,
    title: Option<String>,
    has_icon: bool,
    caption: Option<String>,
}

struct StyleDecls {
    values: HashMap<String, (String, bool)>,
    order: Vec<String>,
}

impl StyleDecls {
    fn parse(style: &str) -> Self {
        let mut values: HashMap<String, (String, bool)> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        let mut input = ParserInput::new(style);
        let mut parser = Parser::new(&mut input);
        while !parser.is_exhausted() {
            let _ = parser.parse_until_after(Delimiter::Semicolon, |decl| {
                let name = decl.expect_ident()?.to_ascii_lowercase();
                decl.expect_colon()?;
                let value = decl.parse_until_before(Delimiter::Bang, |value| {
                    let start = value.position();
                    if !validate_value_tokens(value) {
                        return Err(value.new_custom_error(()));
                    }
                    Ok(value.slice_from(start).trim().to_owned())
                })?;
                let important = decl.try_parse(parse_important).is_ok();
                decl.expect_exhausted()?;
                if !name.is_empty()
                    && is_safe_css_text(&value)
                    && (important || !matches!(values.get(&name), Some((_, true))))
                {
                    order.retain(|existing| existing != &name);
                    order.push(name.clone());
                    values.insert(name, (value, important));
                }
                Ok::<_, cssparser::ParseError<'_, ()>>(())
            });
        }
        Self { values, order }
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(|(value, _)| value.as_str())
    }

    fn get_entry(&self, name: &str) -> Option<(&str, bool)> {
        self.values
            .get(name)
            .map(|(value, important)| (value.as_str(), *important))
    }

    fn has(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }
}

/// Replace an unresolved remote `<img>` node in-place under a Reading-First
/// panic boundary. If anything unexpectedly fails, falls back to stripping
/// `data-mailx-*` attributes from the original element so the body stays readable.
pub(super) fn replace_unresolved_remote_img(
    tree: &mut Tree<Node>,
    id: NodeId,
    remote_index: usize,
) {
    let ok = crate::diagnostics::addon(
        || {
            let hidden = hidden_in_tree(tree, id);
            let placeholder = {
                let node = tree.get(id)?;
                let Node::Element(element) = node.value() else {
                    return Some(());
                };
                Placeholder::from_img(element, hidden)
            };
            placeholder.apply(tree, id, remote_index);
            Some(())
        },
        || None,
    )
    .is_some();

    if !ok
        && let Some(mut node) = tree.get_mut(id)
        && let Node::Element(element) = node.value()
    {
        element
            .attrs
            .retain(|(name, _)| !name.local.starts_with("data-mailx-"));
    }
}

/// Whether the element or an ancestor hides it (`display:none`, `hidden`,
/// zero opacity, `visibility:hidden`, or inside `head` / `style` / `script` /
/// `template`). Mirrors the inheritance in `image_layout::remote_image_slots`,
/// including a descendant's `visibility:visible` override, so the blocked
/// placeholder and the loaded document agree on which slots are hidden.
fn hidden_in_tree(tree: &Tree<Node>, id: NodeId) -> bool {
    let mut suppressed = false;
    let mut visibility: Option<bool> = None;
    let mut cursor = tree.get(id);
    while let Some(node) = cursor {
        if let Node::Element(element) = node.value() {
            let style = StyleDecls::parse(element.attr("style").unwrap_or(""));
            suppressed |= matches!(element.name(), "head" | "style" | "script" | "template")
                || element.attr("hidden").is_some()
                || style
                    .get("display")
                    .is_some_and(|v| v.eq_ignore_ascii_case("none"))
                || style
                    .get("opacity")
                    .is_some_and(|v| v.trim_end_matches('%').trim().parse::<f32>() == Ok(0.0));
            if visibility.is_none() {
                match style.get("visibility") {
                    Some(v) if v.eq_ignore_ascii_case("visible") => visibility = Some(false),
                    Some(v)
                        if v.eq_ignore_ascii_case("hidden")
                            || v.eq_ignore_ascii_case("collapse") =>
                    {
                        visibility = Some(true)
                    }
                    _ => {}
                }
            }
        }
        cursor = node.parent();
    }
    suppressed || visibility.unwrap_or(false)
}

impl Placeholder {
    pub(super) fn from_img(element: &Element, hidden_in_document: bool) -> Self {
        let style = StyleDecls::parse(element.attr("style").unwrap_or(""));

        let display = style.get("display");
        let is_display_none = display.is_some_and(|v| v.eq_ignore_ascii_case("none"));
        let is_display_block = display.is_some_and(|v| v.eq_ignore_ascii_case("block"));
        let is_visibility_hidden = style.get("visibility").is_some_and(|v| {
            v.eq_ignore_ascii_case("hidden") || v.eq_ignore_ascii_case("collapse")
        });
        let is_opacity_zero = style
            .get("opacity")
            .is_some_and(|v| v.trim_end_matches('%').trim().parse::<f32>() == Ok(0.0));
        let hidden = hidden_in_document
            || element.attr("hidden").is_some()
            || is_display_none
            || is_visibility_hidden
            || is_opacity_zero;

        let style_width_entry = style.get_entry("width");
        let style_height_entry = style.get_entry("height");
        let style_width_raw = style_width_entry.map(|(v, _)| v);
        let style_height_raw = style_height_entry.map(|(v, _)| v);
        let style_width_px = style_width_raw.and_then(parse_px);
        let style_height_px = style_height_raw.and_then(parse_px);

        let attr_width_raw = element.attr("width");
        let attr_height_raw = element.attr("height");
        let attr_width_px = attr_width_raw.and_then(parse_px);
        let attr_height_px = attr_height_raw.and_then(parse_px);

        // When inline `style` explicitly sets `width` (e.g. `width:100%`), do
        // not fall back to a small HTML `width` attribute for size bucketing.
        let effective_width_px = if style_width_raw.is_some_and(|v| !v.eq_ignore_ascii_case("auto"))
        {
            style_width_px
        } else {
            attr_width_px
        };
        let effective_height_px =
            if style_height_raw.is_some_and(|v| !v.eq_ignore_ascii_case("auto")) {
                style_height_px
            } else {
                attr_height_px
            };

        let has_non_zero_width = effective_width_px.is_some_and(|w| w > 2.0)
            || if style_width_raw.is_some_and(|v| !v.eq_ignore_ascii_case("auto")) {
                style_width_raw.is_some_and(is_positive_non_px_len)
            } else {
                attr_width_raw.is_some_and(is_positive_percent)
            };
        let has_non_zero_height = effective_height_px.is_some_and(|h| h > 2.0)
            || if style_height_raw.is_some_and(|v| !v.eq_ignore_ascii_case("auto")) {
                style_height_raw.is_some_and(is_positive_non_px_len)
            } else {
                attr_height_raw.is_some_and(is_positive_percent)
            };

        let is_pixel = hidden
            || effective_width_px == Some(0.0)
            || effective_height_px == Some(0.0)
            || (effective_width_px.is_some_and(|w| w <= 2.0) && !has_non_zero_height)
            || (effective_height_px.is_some_and(|h| h <= 2.0) && !has_non_zero_width);

        if is_pixel {
            return Self {
                classes: "mailx-blocked-pixel".to_owned(),
                style: None,
                role: None,
                aria_hidden: true,
                aria_label: None,
                title: None,
                has_icon: false,
                caption: None,
            };
        }

        let is_spacer = effective_width_px.is_some_and(|w| w <= 8.0)
            || effective_height_px.is_some_and(|h| h <= 8.0);

        if is_spacer {
            let mut classes = String::from("mailx-blocked-spacer");
            if is_display_block {
                classes.push_str(" mailx-blocked-spacer--block");
            }
            let mut decls = Vec::new();
            push_width_decl(&mut decls, style_width_entry, attr_width_raw);
            push_height_decl(&mut decls, style_height_entry, attr_height_raw);
            push_legacy_layout_attrs(&mut decls, element, &style);
            push_safe_layout_decls(&mut decls, &style, false);
            return Self {
                classes,
                style: (!decls.is_empty()).then(|| decls.join(";")),
                role: None,
                aria_hidden: true,
                aria_label: None,
                title: None,
                has_icon: false,
                caption: None,
            };
        }

        let alt = element.attr("alt").and_then(normalize_label);
        let title_attr = element.attr("title").and_then(normalize_label);

        let is_compact = effective_width_px.is_some_and(|w| w < 80.0)
            || effective_height_px.is_some_and(|h| h < 28.0);

        if is_compact {
            let mut classes = String::from("mailx-blocked-image mailx-blocked-image--compact");
            if effective_width_px.is_some_and(|w| w < 22.0)
                || effective_height_px.is_some_and(|h| h < 22.0)
            {
                classes.push_str(" mailx-blocked-image--tiny");
            }
            if is_display_block {
                classes.push_str(" mailx-blocked-image--block");
            }

            let mut decls = Vec::new();
            push_width_decl(&mut decls, style_width_entry, attr_width_raw);
            if style_height_raw.is_some_and(|v| v.eq_ignore_ascii_case("auto"))
                && let (Some(w), Some(h)) = (attr_width_px, attr_height_px)
                && w > 0.0
                && h > 0.0
            {
                decls.push(format!(
                    "aspect-ratio:{}/{}",
                    format_number(w),
                    format_number(h)
                ));
                push_height_decl(&mut decls, style_height_entry, None);
            } else {
                push_height_decl(&mut decls, style_height_entry, attr_height_raw);
            }
            push_legacy_layout_attrs(&mut decls, element, &style);
            push_safe_layout_decls(&mut decls, &style, true);

            let accessible = alt.clone().or_else(|| title_attr.clone());
            let title = title_attr.or(alt);
            return Self {
                classes,
                style: (!decls.is_empty()).then(|| decls.join(";")),
                role: accessible.as_ref().map(|_| "img"),
                aria_hidden: accessible.is_none(),
                aria_label: accessible,
                title,
                has_icon: true,
                caption: None,
            };
        }

        let width_is_auto = style_width_raw.is_some_and(|v| v.eq_ignore_ascii_case("auto"));
        let height_is_auto_or_unset =
            style_height_raw.is_none_or(|v| v.eq_ignore_ascii_case("auto"));

        let aspect_ratio = match (style_width_px, style_height_px) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((w, h)),
            _ if height_is_auto_or_unset => match (attr_width_px, attr_height_px) {
                (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((w, h)),
                _ => match (effective_width_px, effective_height_px) {
                    (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((w, h)),
                    _ => None,
                },
            },
            _ if width_is_auto && style_height_px.is_some_and(|h| h > 0.0) => {
                match (attr_width_px, attr_height_px) {
                    (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((w, h)),
                    _ => None,
                }
            }
            _ => None,
        };

        let has_declared_height = aspect_ratio.is_some()
            || style_height_raw.is_some_and(|v| !v.eq_ignore_ascii_case("auto"))
            || attr_height_raw.and_then(attr_css_len).is_some();

        let mut classes = String::from("mailx-blocked-image");
        if is_display_block {
            classes.push_str(" mailx-blocked-image--block");
        }
        if effective_height_px.is_some_and(|h| h >= 88.0)
            && effective_width_px.is_none_or(|w| w >= 120.0)
        {
            classes.push_str(" mailx-blocked-image--tall");
        } else if !has_declared_height {
            classes.push_str(" mailx-blocked-image--unsized");
        }

        let mut decls = Vec::new();
        push_width_decl(&mut decls, style_width_entry, attr_width_raw);

        if let Some((w, h)) = aspect_ratio {
            decls.push(format!(
                "aspect-ratio:{}/{}",
                format_number(w),
                format_number(h)
            ));
            if style_height_raw.is_some_and(|v| v.eq_ignore_ascii_case("auto"))
                || (width_is_auto && style_height_px.is_some_and(|h| h > 0.0))
            {
                push_height_decl(&mut decls, style_height_entry, None);
            }
        } else {
            push_height_decl(&mut decls, style_height_entry, attr_height_raw);
        }

        push_legacy_layout_attrs(&mut decls, element, &style);
        push_safe_layout_decls(&mut decls, &style, true);

        let accessible = alt.clone().or_else(|| title_attr.clone());
        let title = title_attr.or_else(|| alt.clone());

        Self {
            classes,
            style: (!decls.is_empty()).then(|| decls.join(";")),
            role: accessible.as_ref().map(|_| "img"),
            aria_hidden: accessible.is_none(),
            aria_label: accessible,
            title,
            has_icon: true,
            caption: alt,
        }
    }

    pub(super) fn apply(self, tree: &mut Tree<Node>, id: NodeId, remote_index: usize) {
        let mut outer = Element::new(html_qual("span"), Vec::new());
        push_attr(&mut outer, "class", &self.classes);
        if self.classes.starts_with("mailx-blocked-image") {
            push_attr(&mut outer, "data-blocked-remote", &remote_index.to_string());
        }
        if let Some(role) = self.role {
            push_attr(&mut outer, "role", role);
        }
        if self.aria_hidden {
            push_attr(&mut outer, "aria-hidden", "true");
        }
        if let Some(label) = self.aria_label {
            push_attr(&mut outer, "aria-label", &label);
        }
        if let Some(title) = self.title {
            push_attr(&mut outer, "title", &title);
        }
        if let Some(style) = self.style {
            push_attr(&mut outer, "style", &style);
        }

        let existing_children: Vec<NodeId> = tree
            .get(id)
            .map(|node| node.children().map(|child| child.id()).collect())
            .unwrap_or_default();
        for child_id in existing_children {
            if let Some(mut child) = tree.get_mut(child_id) {
                child.detach();
            }
        }

        let Some(mut node) = tree.get_mut(id) else {
            return;
        };
        *node.value() = Node::Element(outer);

        if self.has_icon {
            let mut icon = Element::new(html_qual("span"), Vec::new());
            push_attr(&mut icon, "class", "mailx-blocked-image__icon");
            push_attr(&mut icon, "aria-hidden", "true");
            node.append(Node::Element(icon));
        }

        if let Some(caption) = self.caption {
            let mut alt_el = Element::new(html_qual("span"), Vec::new());
            push_attr(&mut alt_el, "class", "mailx-blocked-image__alt");
            let mut alt_node = node.append(Node::Element(alt_el));
            alt_node.append(Node::Text(Text {
                text: caption.into(),
            }));
        }
    }
}

fn validate_value_tokens<'i, 't>(parser: &mut Parser<'i, 't>) -> bool {
    while let Ok(token) = parser.next() {
        match token {
            Token::UnquotedUrl(_)
            | Token::BadUrl(_)
            | Token::BadString(_)
            | Token::CurlyBracketBlock => return false,
            Token::Function(name) => {
                if !matches!(
                    name.to_ascii_lowercase().as_str(),
                    "calc" | "min" | "max" | "clamp"
                ) {
                    return false;
                }
                let ok = parser
                    .parse_nested_block(|nested| {
                        if validate_value_tokens(nested) {
                            Ok::<_, cssparser::ParseError<'i, ()>>(())
                        } else {
                            Err(nested.new_custom_error(()))
                        }
                    })
                    .is_ok();
                if !ok {
                    return false;
                }
            }
            Token::ParenthesisBlock | Token::SquareBracketBlock => {
                let ok = parser
                    .parse_nested_block(|nested| {
                        if validate_value_tokens(nested) {
                            Ok::<_, cssparser::ParseError<'i, ()>>(())
                        } else {
                            Err(nested.new_custom_error(()))
                        }
                    })
                    .is_ok();
                if !ok {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

fn is_safe_css_text(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && !trimmed
            .chars()
            .any(|c| matches!(c, ';' | '{' | '}' | '<' | '>' | '\r' | '\n'))
}

fn html_qual(name: &str) -> QualName {
    QualName::new(
        None,
        "http://www.w3.org/1999/xhtml".into(),
        name.to_owned().into(),
    )
}

fn push_attr(element: &mut Element, name: &str, value: &str) {
    element
        .attrs
        .push((QualName::new(None, "".into(), name.into()), value.into()));
}

pub(super) fn parse_px(value: &str) -> Option<f32> {
    let trimmed = value.trim();
    let bytes = trimmed.as_bytes();
    let numeric = if bytes.len() >= 2 && bytes[bytes.len() - 2..].eq_ignore_ascii_case(b"px") {
        trimmed[..trimmed.len() - 2].trim()
    } else {
        trimmed
    };
    let number = numeric.parse::<f32>().ok()?;
    (number.is_finite() && number >= 0.0).then_some(number)
}

pub(super) fn is_positive_percent(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed
        .strip_suffix('%')
        .and_then(|pct| pct.trim().parse::<f32>().ok())
        .is_some_and(|n| n.is_finite() && n > 0.0)
}

pub(super) fn is_positive_non_px_len(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.eq_ignore_ascii_case("initial")
        || trimmed.eq_ignore_ascii_case("inherit")
        || trimmed.eq_ignore_ascii_case("unset")
        || parse_px(trimmed).is_some()
    {
        return false;
    }
    if let Some(pct) = trimmed.strip_suffix('%') {
        return pct
            .trim()
            .parse::<f32>()
            .ok()
            .is_some_and(|n| n.is_finite() && n > 0.0);
    }
    // Non-px CSS units such as `em`, `rem`, `vw`, `calc(...)` with a non-zero leading number.
    let prefix: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '+' || *c == '-')
        .collect();
    if !prefix.is_empty() {
        return prefix
            .parse::<f32>()
            .ok()
            .is_some_and(|n| n.is_finite() && n > 0.0);
    }
    true
}

fn attr_css_len(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if let Some(px) = parse_px(trimmed) {
        return Some(format!("{}px", format_number(px)));
    }
    if let Some(pct) = trimmed.strip_suffix('%') {
        let number = pct.trim().parse::<f32>().ok()?;
        if number.is_finite() && number >= 0.0 {
            return Some(format!("{}%", format_number(number)));
        }
    }
    None
}

fn format_number(n: f32) -> String {
    let rounded = n.round();
    if (n - rounded).abs() < 1e-4 && (0.0..=1_000_000.0).contains(&rounded) {
        format!("{}", rounded as u32)
    } else {
        let formatted = format!("{n:.2}");
        formatted
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

fn format_decl(name: &str, value: &str, important: bool) -> String {
    if important {
        format!("{name}:{value}!important")
    } else {
        format!("{name}:{value}")
    }
}

fn push_width_decl(
    decls: &mut Vec<String>,
    style_width: Option<(&str, bool)>,
    attr_width: Option<&str>,
) {
    if let Some((w, important)) = style_width {
        decls.push(format_decl("width", w, important));
    } else if let Some(w) = attr_width.and_then(attr_css_len) {
        decls.push(format!("width:{w}"));
    }
}

fn push_height_decl(
    decls: &mut Vec<String>,
    style_height: Option<(&str, bool)>,
    attr_height: Option<&str>,
) {
    if let Some((h, important)) = style_height {
        decls.push(format_decl("height", h, important));
    } else if let Some(h) = attr_height.and_then(attr_css_len) {
        decls.push(format!("height:{h}"));
    }
}

fn push_legacy_layout_attrs(decls: &mut Vec<String>, element: &Element, style: &StyleDecls) {
    if let Some(align) = element.attr("align").map(str::trim) {
        if align.eq_ignore_ascii_case("left") && !style.has("float") {
            decls.push("float:left".to_owned());
        } else if align.eq_ignore_ascii_case("right") && !style.has("float") {
            decls.push("float:right".to_owned());
        } else if !style.has("vertical-align") {
            if align.eq_ignore_ascii_case("middle")
                || align.eq_ignore_ascii_case("absmiddle")
                || align.eq_ignore_ascii_case("center")
            {
                decls.push("vertical-align:middle".to_owned());
            } else if align.eq_ignore_ascii_case("top") || align.eq_ignore_ascii_case("texttop") {
                decls.push("vertical-align:top".to_owned());
            } else if align.eq_ignore_ascii_case("bottom")
                || align.eq_ignore_ascii_case("absbottom")
                || align.eq_ignore_ascii_case("baseline")
            {
                decls.push("vertical-align:bottom".to_owned());
            }
        }
    }

    if let Some(hspace) = element.attr("hspace").and_then(parse_px)
        && !style.has("margin")
        && !style.has("margin-left")
        && !style.has("margin-right")
    {
        let px = format_number(hspace);
        decls.push(format!("margin-left:{px}px"));
        decls.push(format!("margin-right:{px}px"));
    }

    if let Some(vspace) = element.attr("vspace").and_then(parse_px)
        && !style.has("margin")
        && !style.has("margin-top")
        && !style.has("margin-bottom")
    {
        let px = format_number(vspace);
        decls.push(format!("margin-top:{px}px"));
        decls.push(format!("margin-bottom:{px}px"));
    }
}

fn push_safe_layout_decls(decls: &mut Vec<String>, style: &StyleDecls, allow_radius: bool) {
    for name in &style.order {
        if !SAFE_LAYOUT_PROPS.contains(&name.as_str()) {
            continue;
        }
        if !allow_radius && name.contains("radius") {
            continue;
        }
        if let Some((value, important)) = style.values.get(name)
            && is_safe_css_text(value)
        {
            decls.push(format_decl(name, value, *important));
        }
    }
}

fn normalize_label(raw: &str) -> Option<String> {
    let mut normalized = String::new();
    let mut count = 0usize;
    let mut truncated = false;
    for word in raw.split_whitespace() {
        if !normalized.is_empty() {
            if count >= MAX_LABEL_CHARS {
                truncated = true;
                break;
            }
            normalized.push(' ');
            count += 1;
        }
        for ch in word.chars() {
            if count >= MAX_LABEL_CHARS {
                truncated = true;
                break;
            }
            normalized.push(ch);
            count += 1;
        }
        if truncated {
            break;
        }
    }
    if normalized.is_empty() {
        return None;
    }
    if truncated {
        normalized.push('…');
    }
    Some(normalized)
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    fn placeholder_html(img_html: &str) -> String {
        let mut doc = Html::parse_fragment(img_html);
        let id = doc
            .tree
            .root()
            .descendants()
            .find(|node| matches!(node.value(), Node::Element(el) if el.name() == "img"))
            .expect("img node")
            .id();
        replace_unresolved_remote_img(&mut doc.tree, id, 0);
        doc.root_element().inner_html()
    }

    #[test]
    fn hidden_attribute_and_one_sided_pixel_collapse() {
        assert_eq!(
            placeholder_html(r#"<img hidden width="300" height="200">"#),
            r#"<span class="mailx-blocked-pixel" aria-hidden="true"></span>"#
        );
        assert_eq!(
            placeholder_html(r#"<img width="1">"#),
            r#"<span class="mailx-blocked-pixel" aria-hidden="true"></span>"#
        );
        assert_eq!(
            placeholder_html(r#"<img height="2">"#),
            r#"<span class="mailx-blocked-pixel" aria-hidden="true"></span>"#
        );
    }

    #[test]
    fn ancestor_hidden_images_collapse_and_style_auto_falls_back_to_attribute_width() {
        assert_eq!(
            placeholder_html(
                r#"<div style="display:none"><img width="300" height="200" src="https://example.com/hidden.png"></div>"#
            ),
            r#"<div style="display:none"><span class="mailx-blocked-pixel" aria-hidden="true"></span></div>"#
        );
        assert_eq!(
            placeholder_html(
                r#"<div style="visibility:hidden"><img width="300" height="200" src="https://example.com/hidden.png"></div>"#
            ),
            r#"<div style="visibility:hidden"><span class="mailx-blocked-pixel" aria-hidden="true"></span></div>"#
        );
        // A descendant that restores visibility is not hidden.
        let restored = placeholder_html(
            r#"<div style="visibility:hidden"><img width="300" height="200" style="visibility:visible" src="https://example.com/visible.png"></div>"#,
        );
        assert!(restored.contains("mailx-blocked-image"), "{restored}");
        // `style="width:auto"` falls back to the HTML width attribute for the
        // relative-length check as well as for pixels.
        let auto = placeholder_html(
            r#"<img width="100%" height="2" style="width:auto" src="https://example.com/auto.png">"#,
        );
        assert!(auto.contains("mailx-blocked-spacer"), "{auto}");
    }

    #[test]
    fn tiny_icons_legacy_align_and_fluid_newsletter_images_preserve_layout() {
        let tiny = placeholder_html(r#"<img width="16" height="16" alt="Info">"#);
        assert!(tiny.contains("mailx-blocked-image--compact mailx-blocked-image--tiny"));
        assert!(tiny.contains(r#"aria-label="Info""#));
        assert!(!tiny.contains("mailx-blocked-image__alt"));

        let aligned =
            placeholder_html(r#"<img width="120" height="60" align="left" hspace="8" vspace="4">"#);
        assert!(aligned.contains("float:left"), "{aligned}");
        assert!(
            aligned.contains("margin-left:8px;margin-right:8px"),
            "{aligned}"
        );
        assert!(
            aligned.contains("margin-top:4px;margin-bottom:4px"),
            "{aligned}"
        );

        let fluid = placeholder_html(
            r#"<img width="600" height="240" style="width:100%;max-width:600px;height:auto" alt="Hero">"#,
        );
        assert!(fluid.contains("mailx-blocked-image--tall"), "{fluid}");
        assert!(
            fluid.contains("width:100%;aspect-ratio:600/240;height:auto;max-width:600px"),
            "{fluid}"
        );
    }

    #[test]
    fn retina_scaled_and_auto_width_images_preserve_intrinsic_aspect_ratio() {
        let retina = placeholder_html(
            r#"<img width="600" height="300" style="width:300px;height:auto" alt="Retina">"#,
        );
        assert!(
            retina.contains("width:300px;aspect-ratio:600/300;height:auto"),
            "{retina}"
        );

        let auto_width = placeholder_html(
            r#"<img width="600" height="200" style="width:auto;height:100px" alt="Logo">"#,
        );
        assert!(
            auto_width.contains("width:auto;aspect-ratio:600/200;height:100px"),
            "{auto_width}"
        );
    }

    #[test]
    fn fluid_inline_width_overrides_small_html_width_and_preserves_full_width_rules() {
        let fluid_override = placeholder_html(
            r#"<img width="1" height="240" style="width:100%;height:240px" alt="Banner">"#,
        );
        assert!(
            fluid_override.contains("mailx-blocked-image mailx-blocked-image--tall"),
            "{fluid_override}"
        );
        assert!(
            fluid_override.contains("Banner</span></span>"),
            "{fluid_override}"
        );

        let fluid_compact = placeholder_html(
            r#"<img width="50" height="50" style="width:100%;height:auto" alt="Fluid">"#,
        );
        assert!(
            !fluid_compact.contains("mailx-blocked-image--compact"),
            "{fluid_compact}"
        );
        assert!(
            fluid_compact.contains("Fluid</span></span>"),
            "{fluid_compact}"
        );

        let divider = placeholder_html(r#"<img width="100%" height="1" style="display:block">"#);
        assert_eq!(
            divider,
            r#"<span class="mailx-blocked-spacer mailx-blocked-spacer--block" aria-hidden="true" style="width:100%;height:1px"></span>"#
        );
    }

    #[test]
    fn style_cascade_order_important_and_escaped_css_functions_are_handled_safely() {
        let cascaded = placeholder_html(
            r#"<img width="120" height="60" style="margin-left:20px;margin:0 auto;margin-left:8px">"#,
        );
        assert!(
            cascaded.contains("margin:0 auto;margin-left:8px"),
            "{cascaded}"
        );

        let important = placeholder_html(
            r#"<img width="120" height="60" style="margin-left:20px!important;margin:0 auto">"#,
        );
        assert!(
            important.contains("margin-left:20px!important;margin:0 auto"),
            "{important}"
        );

        let hostile_css = placeholder_html(
            r#"<img width="120" height="60" style="margin:\75rl('https://evil.invalid/x');max-width:image-set('https://evil.invalid/y' 1x);min-width:calc(100% - 16px)">"#,
        );
        assert!(!hostile_css.contains("evil.invalid"), "{hostile_css}");
        assert!(
            hostile_css.contains("min-width:calc(100% - 16px)"),
            "{hostile_css}"
        );
    }

    #[test]
    fn long_multibyte_alt_text_truncates_on_char_boundary() {
        let long_alt = "产品截图".repeat(80);
        let normalized = normalize_label(&long_alt).expect("normalized label");
        assert_eq!(normalized.chars().count(), MAX_LABEL_CHARS + 1);
        assert!(normalized.ends_with('…'));
        let html = placeholder_html(&format!(
            r#"<img width="300" height="120" alt="{long_alt}">"#
        ));
        assert!(
            html.contains(&format!(">{normalized}</span></span>")),
            "{html}"
        );
    }

    #[test]
    fn malformed_attributes_and_addon_fallback_keep_message_readable() {
        let html = concat!(
            r#"<p>Important text</p>"#,
            r#"<img data-mailx-remote="https://cdn.example/x.png" width="３００" height="NaN" style=";;;width:;;;" alt="🚀   Emoji   ">"#,
        );
        let bound = super::super::bind_resources(html, |_| None);
        assert!(bound.contains("Important text"), "{bound}");
        assert!(bound.contains("mailx-blocked-image--unsized"), "{bound}");
        assert!(bound.contains("🚀 Emoji</span></span>"), "{bound}");
        assert!(!bound.contains("data-mailx-remote"), "{bound}");
    }
}
