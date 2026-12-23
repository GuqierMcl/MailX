//! Coarse presentation hints from the local, sanitized document. Image URLs
//! are used to group repeated slots, never to infer importance from the sender.
use std::collections::{HashMap, HashSet};

use cssparser::{Delimiter, Parser, ParserInput, parse_important};
use ego_tree::iter::Edge;
use scraper::{Html, Node, node::Element};

use super::blocked_image::{is_positive_non_px_len, is_positive_percent, parse_px};
use super::html::{MAX_REMOTE_IMAGES, remote_slot_url};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub enum RemoteImageRole {
    Decorative,
    Content,
    Important,
}

#[derive(Clone)]
pub(crate) struct RemoteImageSlot {
    pub(crate) url: String,
    pub(crate) role: RemoteImageRole,
    /// A tiny declared image (≤2px on a side, such as a 0×0 or 1×1 tracking
    /// pixel, hidden by CSS or not). It is still indexed so the bound document
    /// stays aligned, but it is not fetched or reported. Larger hidden images
    /// can be revealed by responsive stylesheets and keep the normal fetch path.
    pub(crate) hidden_tracking: bool,
}

/// Retain the cascade among the few useful inline declarations. The CSS parser
/// skips separators in quoted strings and functions. Relative lengths remain unknown.
fn inline_hints(style: &str) -> HashMap<&str, (&str, bool)> {
    let mut hints = HashMap::new();
    let mut input = ParserInput::new(style);
    let mut parser = Parser::new(&mut input);
    while !parser.is_exhausted() {
        let _ = parser.parse_until_after(Delimiter::Semicolon, |decl| {
            let start = decl.position();
            decl.expect_ident()?;
            let name = decl.slice_from(start).trim();
            decl.expect_colon()?;
            let value = decl.parse_until_before(Delimiter::Bang, |value| {
                let start = value.position();
                while value.next().is_ok() {}
                Ok(value.slice_from(start).trim())
            })?;
            let important = decl.try_parse(parse_important).is_ok();
            decl.expect_exhausted()?;
            if matches!(
                name,
                "width" | "height" | "display" | "visibility" | "opacity"
            ) && (important || !matches!(hints.get(name), Some((_, true))))
            {
                hints.insert(name, (value, important));
            }
            Ok::<_, cssparser::ParseError<'_, ()>>(())
        });
    }
    hints
}

#[derive(Copy, Clone, Default)]
struct Visibility {
    suppressed: bool,
    invisible: bool,
}

impl Visibility {
    fn hidden(self) -> bool {
        self.suppressed || self.invisible
    }
}

/// One declared side of an image. Inline `style` wins over the HTML attribute,
/// exactly like the blocked-placeholder sizing in `blocked_image.rs`, so a slot
/// cannot change meaning once the host allows remote images.
#[derive(Copy, Clone, Default)]
struct Dimension {
    /// Declared pixel size, if the winning declaration is a px length or a
    /// bare number.
    px: Option<f32>,
    /// The inline style declares a positive non-px length (`100%`, `20rem`,
    /// `calc(...)`): the rendered size is unknown but definitely not tiny.
    relative: bool,
}

impl Dimension {
    fn tiny(&self) -> bool {
        self.px.is_some_and(|value| value <= 2.0)
    }

    fn zero(&self) -> bool {
        self.px == Some(0.0)
    }

    /// Large enough that a tiny sibling side cannot make this a tracking pixel.
    fn large(&self) -> bool {
        self.px.is_some_and(|value| value > 2.0) || self.relative
    }
}

struct ImageHints {
    width: Dimension,
    height: Dimension,
    has_alt: bool,
    qr_label: bool,
    hidden: bool,
    /// Legacy `<table background>` slot: a layout background, not an `<img>`.
    background: bool,
}

impl ImageHints {
    fn decorative(&self) -> bool {
        self.hidden
            || self.width.px.is_some_and(|w| w <= 2.0)
            || self.height.px.is_some_and(|h| h <= 2.0)
            || matches!((self.width.px, self.height.px), (Some(w), Some(h)) if w <= 8.0 && h <= 8.0)
    }

    fn hidden_tracking(&self) -> bool {
        // Same rules as the blocked placeholder so a slot never changes
        // meaning between the blocked and the allowed document.
        if self.hidden {
            // Hidden without any declared size is the open-tracking beacon
            // shape of an `<img>` (`<img style="display:none">`); a hidden
            // image that declares a size can be revealed by responsive styles
            // and keeps the normal fetch path.
            return self.width.tiny()
                || self.height.tiny()
                || (!self.background && !self.width.large() && !self.height.large());
        }
        self.width.zero()
            || self.height.zero()
            || (self.width.tiny() && !self.height.large())
            || (self.height.tiny() && !self.width.large())
    }

    fn role(&self, sole_image_in_sparse_body: bool) -> RemoteImageRole {
        if self.decorative() {
            return RemoteImageRole::Decorative;
        }
        let cover = matches!(
            (self.width.px, self.height.px),
            (Some(w), Some(h)) if w >= 300.0 && h >= 160.0
        );
        let qr = self.qr_label
            && match (self.width.px, self.height.px) {
                (Some(w), Some(h)) => w.min(h) >= 24.0 && w.max(h) <= w.min(h) * 1.25,
                _ => true,
            };
        let substantial = self.width.px.is_some_and(|w| w >= 160.0)
            || self.height.px.is_some_and(|h| h >= 160.0)
            || (self.width.px.is_none() && self.height.px.is_none() && self.has_alt);
        if cover || qr || (sole_image_in_sparse_body && substantial) {
            RemoteImageRole::Important
        } else {
            RemoteImageRole::Content
        }
    }
}

fn qr_label(alt: &str) -> bool {
    alt.contains("二维码")
        || alt.contains("二維碼")
        || alt
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word.eq_ignore_ascii_case("qr") || word.eq_ignore_ascii_case("qrcode"))
}

/// Preserve the remote index ordering of the document protocol, including
/// hidden slots. This only measures author-declared layout, never a live DOM.
pub(crate) fn remote_image_slots(html: &str) -> Vec<RemoteImageSlot> {
    const TEXT_THRESHOLD: usize = 40;
    let document = Html::parse_fragment(html);
    let mut visibility = vec![Visibility::default()];
    let mut candidates = Vec::new();
    let mut text_length = 0;
    let mut other_visible_image = false;
    for edge in document.tree.root().traverse() {
        match edge {
            Edge::Open(node) => match node.value() {
                Node::Text(text)
                    if !visibility.last().unwrap().hidden() && text_length < TEXT_THRESHOLD =>
                {
                    text_length += text
                        .text
                        .chars()
                        .filter(|c| !c.is_whitespace())
                        .take(TEXT_THRESHOLD - text_length)
                        .count();
                }
                Node::Element(element) => {
                    let style = inline_hints(element.attr("style").unwrap_or(""));
                    let property = |name: &str| style.get(name).map(|&(value, _)| value);
                    let mut visible = *visibility.last().unwrap();
                    visible.suppressed |=
                        matches!(element.name(), "head" | "style" | "script" | "template")
                            || element.attr("hidden").is_some()
                            || property("display").is_some_and(|v| v.eq_ignore_ascii_case("none"))
                            || property("opacity")
                                .is_some_and(|v| v.trim_end_matches('%').parse::<f32>() == Ok(0.0));
                    match property("visibility") {
                        Some(v) if v.eq_ignore_ascii_case("visible") => visible.invisible = false,
                        Some(v)
                            if v.eq_ignore_ascii_case("hidden")
                                || v.eq_ignore_ascii_case("collapse") =>
                        {
                            visible.invisible = true
                        }
                        _ => {}
                    }
                    visibility.push(visible);
                    if element.name() == "img" {
                        let dimension = |name: &str| {
                            let style = property(name);
                            let attr = element.attr(name);
                            // An inline `width` that is not `auto` wins, even when it is
                            // not a pixel value (`100%`, `20rem`): falling back to a small
                            // HTML attribute would shrink a responsive banner into a
                            // tracking pixel.
                            let declared =
                                style.is_some_and(|value| !value.eq_ignore_ascii_case("auto"));
                            let px = if declared {
                                style.and_then(parse_px)
                            } else {
                                attr.and_then(parse_px)
                            };
                            let relative = match style {
                                Some(value) => is_positive_non_px_len(value),
                                None => attr.is_some_and(is_positive_percent),
                            };
                            Dimension { px, relative }
                        };
                        let alt = element.attr("alt").unwrap_or("").trim();
                        let hints = ImageHints {
                            width: dimension("width"),
                            height: dimension("height"),
                            has_alt: !alt.is_empty(),
                            qr_label: qr_label(alt),
                            hidden: visible.hidden(),
                            background: false,
                        };
                        if candidates.len() < MAX_REMOTE_IMAGES
                            && let Some(url) = remote_slot_url(element)
                        {
                            candidates.push((url, hints));
                        } else if has_local_source(element) && !hints.decorative() {
                            other_visible_image = true;
                        }
                    } else if candidates.len() < MAX_REMOTE_IMAGES
                        && let Some(url) = remote_slot_url(element)
                    {
                        // A legacy layout background (`<table background=...>`)
                        // declares no image size of its own, so it is ordinary
                        // content unless its element is hidden.
                        candidates.push((
                            url,
                            ImageHints {
                                width: Dimension::default(),
                                height: Dimension::default(),
                                has_alt: false,
                                qr_label: false,
                                hidden: visible.hidden(),
                                background: true,
                            },
                        ));
                    }
                }
                _ => {}
            },
            Edge::Close(node) if node.value().is_element() => {
                visibility.pop();
            }
            Edge::Close(_) => {}
        }
    }
    let distinct: HashSet<_> = candidates
        .iter()
        .filter(|(_, hints)| !hints.decorative())
        .map(|(url, _)| url)
        .collect();
    let sole = !other_visible_image && text_length < TEXT_THRESHOLD && distinct.len() == 1;
    candidates
        .into_iter()
        .map(|(url, hints)| RemoteImageSlot {
            url,
            role: hints.role(sole),
            hidden_tracking: hints.hidden_tracking(),
        })
        .collect()
}

fn has_local_source(element: &Element) -> bool {
    element.attr("data-mailx-cid").is_some() || element.attr("src").is_some()
}
