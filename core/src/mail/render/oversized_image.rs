//! In-place notices for embedded images that are too large to show.
//!
//! Browser-native formats reach the WebView undecoded, so [`images::validate`]
//! refuses the ones over the pixel or byte limit. Such a `cid:` image used to
//! leave nothing behind, and a message made of one picture looked empty. At
//! serving time, after translation and before binding, its `<img>` slot becomes
//! a placeholder with the footprint of a blocked remote image that says why.
//! Stored `sanitized_html` is never changed, and any failure keeps the document
//! as it was (docs/architecture/reading-first.md).
use std::collections::HashMap;

use ego_tree::{NodeId, Tree};
use mail_parser::MimeHeaders;
use scraper::{
    Html, Node,
    node::{Element, Text},
};

use super::blocked_image::{Placeholder, html_qual, push_attr};
use super::html::{CID_SLOT, PART_SLOT};
use super::images::{self, OversizedReason};
use super::{Entity, RenderError, entities, entity_bytes, is_referable, normalize_cid, parse};
use crate::SupportedLocale;

/// A notice is many times the size of the slot it replaces. A message that
/// repeats one reference without end must not grow its document with it, so the
/// slots after this many stay as they are.
const MAX_NOTICES: usize = 200;

/// How a sanitized document names the part an embedded image comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmbeddedImage {
    ContentId(String),
    PartIndex(usize),
}

impl EmbeddedImage {
    fn from_slot(element: &Element) -> Option<Self> {
        if element.name() != "img" {
            return None;
        }
        if let Some(cid) = element.attr(CID_SLOT) {
            return Some(Self::ContentId(cid.to_owned()));
        }
        element.attr(PART_SLOT)?.parse().ok().map(Self::PartIndex)
    }

    /// The attribute by which the host script tells the image to save. The
    /// sanitizer drops every `data-*` attribute a message brings along, so only
    /// this module can put one into a document.
    fn mark(&self) -> (&'static str, String) {
        match self {
            Self::ContentId(cid) => ("data-oversized-cid", cid.clone()),
            Self::PartIndex(index) => ("data-oversized-part", index.to_string()),
        }
    }
}

/// The file a message carries, byte for byte. Unlike an `InlineImage` it was not
/// found fit to show: save it, never hand it to a WebView or a decoder.
pub struct OriginalImage {
    pub bytes: Vec<u8>,
    pub mime_type: &'static str,
}

/// Finds and classifies each referenced part once, however often a document
/// repeats the reference.
struct Parts<'e, 'a> {
    entities: &'e [Entity<'a>],
    by_cid: HashMap<String, usize>,
    reasons: HashMap<usize, Option<OversizedReason>>,
}

impl<'e, 'a> Parts<'e, 'a> {
    fn new(entities: &'e [Entity<'a>]) -> Self {
        let mut by_cid = HashMap::new();
        for entity in entities.iter().filter(|entity| is_referable(entity)) {
            if let Some(cid) = entity.part.content_id() {
                // The first part with a Content-ID wins, as in `inline_image`.
                by_cid
                    .entry(normalize_cid(cid).to_ascii_lowercase())
                    .or_insert(entity.index);
            }
        }
        Self {
            entities,
            by_cid,
            reasons: HashMap::new(),
        }
    }

    fn find(&self, image: &EmbeddedImage) -> Option<&'e Entity<'a>> {
        let index = match image {
            EmbeddedImage::ContentId(cid) => {
                *self.by_cid.get(&normalize_cid(cid).to_ascii_lowercase())?
            }
            EmbeddedImage::PartIndex(index) => *index,
        };
        self.entities
            .get(index)
            .filter(|entity| is_referable(entity))
    }

    fn reason(&mut self, image: &EmbeddedImage) -> Option<OversizedReason> {
        let entity = self.find(image)?;
        *self.reasons.entry(entity.index).or_insert_with(|| {
            let bytes = entity_bytes(entity);
            images::oversized(&bytes).map(|(reason, _)| reason)
        })
    }
}

/// Whether a sanitized document has embedded image slots at all. Without one the
/// raw message need not be read, which is the case for most mail.
pub(crate) fn has_embedded_images(html: &str) -> bool {
    html.contains(CID_SLOT) || html.contains(PART_SLOT)
}

/// Replaces every `<img>` slot whose part is too large to show with a notice.
/// `Ok(None)` means nothing was replaced and the caller's document stands.
/// Backgrounds are left alone: they have no place of their own to put a notice in.
///
/// `can_save` offers to save the original file. Only a host whose script handles
/// that action may ask for it.
pub(crate) fn explain_oversized_images(
    html: &str,
    raw: &[u8],
    locale: SupportedLocale,
    can_save: bool,
) -> Result<Option<String>, RenderError> {
    crate::diagnostics::addon(|| explain(html, raw, locale, can_save), || Ok(None))
}

fn explain(
    html: &str,
    raw: &[u8],
    locale: SupportedLocale,
    can_save: bool,
) -> Result<Option<String>, RenderError> {
    let message = parse(raw)?;
    let entities = entities(&message)?;
    let mut parts = Parts::new(&entities);
    let mut document = Html::parse_fragment(html);
    let slots: Vec<_> = document
        .tree
        .root()
        .descendants()
        .filter_map(|node| match node.value() {
            Node::Element(element) => Some((node.id(), EmbeddedImage::from_slot(element)?)),
            _ => None,
        })
        .collect();
    let mut notices = 0;
    for (id, image) in slots {
        if notices == MAX_NOTICES {
            break;
        }
        if let Some(reason) = parts.reason(&image)
            && replace(&mut document.tree, id, &image, reason, locale, can_save)
        {
            notices += 1;
        }
    }
    Ok((notices > 0).then(|| document.root_element().inner_html()))
}

fn replace(
    tree: &mut Tree<Node>,
    id: NodeId,
    image: &EmbeddedImage,
    reason: OversizedReason,
    locale: SupportedLocale,
    can_save: bool,
) -> bool {
    let Some(node) = tree.get(id) else {
        return false;
    };
    let Node::Element(element) = node.value() else {
        return false;
    };
    let mut placeholder = Placeholder::from_img(element);
    // Hidden images, tracking pixels and spacers leave no gap to explain.
    if !placeholder.has_icon {
        return false;
    }
    // Inside a link a click already means something else, and one control cannot
    // contain another. The context menu still saves such an image.
    let in_control = node.ancestors().any(|ancestor| {
        matches!(ancestor.value(), Node::Element(parent) if matches!(parent.name(), "a" | "summary"))
    });
    let save = (can_save && !in_control).then(|| locale.save_original_image_label());
    let reason = locale.oversized_image_label(reason);
    let compact = placeholder.classes.contains("mailx-blocked-image--compact");

    // Small or clipped notices do not show all of their text, so the tooltip
    // and the accessible name always carry it, after the sender's own wording.
    let mut label = match placeholder.aria_label.take() {
        Some(description) => format!("{description} · {reason}"),
        None => reason.to_owned(),
    };
    if let Some(save) = save {
        label.push_str(" · ");
        label.push_str(save);
    }
    // A wide image shrinks with the window and soon has no room for the stacked
    // layout of a large placeholder, so the text always stands beside the icon.
    placeholder.classes = placeholder
        .classes
        .replace(" mailx-blocked-image--tall", "");
    placeholder.classes.push_str(" mailx-oversized-image");
    placeholder.role = Some(if save.is_some() { "button" } else { "img" });
    placeholder.aria_hidden = false;
    placeholder.title = Some(label.clone());
    placeholder.aria_label = Some(label);
    placeholder.caption = (!compact).then(|| reason.to_owned());

    let mut marks = Vec::new();
    if can_save {
        marks.push(image.mark());
    }
    if save.is_some() {
        marks.push(("tabindex", "0".to_owned()));
    }
    placeholder.replace(tree, id, &marks);
    // The action ends the text and wraps with it.
    if let Some(save) = save.filter(|_| !compact)
        && let Some(mut outer) = tree.get_mut(id)
        && let Some(mut text) = outer.last_child()
    {
        text.append(Node::Text(Text { text: " ".into() }));
        let mut action = Element::new(html_qual("span"), Vec::new());
        push_attr(&mut action, "class", "mailx-oversized-image__save");
        text.append(Node::Element(action))
            .append(Node::Text(Text { text: save.into() }));
    }
    true
}

/// The original file of an embedded image that is too large to show. Every other
/// part is refused: what can be shown is served validated instead, and what is
/// not an image is an attachment at most.
pub(crate) fn oversized_original(
    raw: &[u8],
    image: &EmbeddedImage,
) -> Result<OriginalImage, RenderError> {
    let message = parse(raw)?;
    let entities = entities(&message)?;
    let entity = Parts::new(&entities)
        .find(image)
        .ok_or(RenderError::MissingPart)?;
    let bytes = entity_bytes(entity);
    let (_, mime_type) = images::oversized(&bytes).ok_or(RenderError::InvalidImage)?;
    Ok(OriginalImage {
        bytes: bytes.into_owned(),
        mime_type,
    })
}

#[cfg(test)]
mod tests {
    use base64::{Engine, engine::general_purpose::STANDARD};

    use super::*;
    use crate::MailxCore;
    use crate::mail::render::{bind_resources, inline_image, sanitize_document};

    fn png(width: u32, height: u32) -> Vec<u8> {
        MailxCore::body_test_png(width, height)
    }

    /// Part 0 is the container, part 1 the body, and the images follow.
    fn message(images: &[(&str, &[u8])]) -> Vec<u8> {
        let mut raw = String::from(
            "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=rel\r\n\r\n\
             --rel\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Body</p>\r\n",
        );
        for (headers, bytes) in images {
            raw.push_str(&format!(
                "--rel\r\nContent-Type: image/png\r\n{headers}\
                 Content-Transfer-Encoding: base64\r\n\r\n{}\r\n",
                STANDARD.encode(bytes)
            ));
        }
        raw.push_str("--rel--\r\n");
        raw.into_bytes()
    }

    fn cid(value: &str) -> String {
        format!("Content-ID: <{value}>\r\nContent-Disposition: inline\r\n")
    }

    const LARGE: (u32, u32) = (6000, 6100);
    const PAGE: &str =
        r#"<p>Body</p><img data-mailx-cid="demo@example.invalid" width="600" alt="">"#;

    fn large_message() -> Vec<u8> {
        message(&[(&cid("demo@example.invalid"), &png(LARGE.0, LARGE.1))])
    }

    fn explained(html: &str, raw: &[u8], can_save: bool) -> Option<String> {
        explain_oversized_images(html, raw, SupportedLocale::ZhCn, can_save).unwrap()
    }

    #[test]
    fn an_image_over_the_pixel_limit_says_so_and_offers_the_original() {
        let html = explained(PAGE, &large_message(), true).unwrap();
        assert!(html.starts_with("<p>Body</p><span "), "{html}");
        for expected in [
            r#"class="mailx-blocked-image mailx-blocked-image--unsized mailx-oversized-image""#,
            r#"data-oversized-cid="demo@example.invalid""#,
            r#"role="button""#,
            r#"tabindex="0""#,
            r#"title="图片分辨率过高，无法直接预览 · 保存原图""#,
            r#"aria-label="图片分辨率过高，无法直接预览 · 保存原图""#,
            // The declared width keeps the layout of the message.
            r#"style="width:600px""#,
            r#"<span class="mailx-blocked-image__alt">图片分辨率过高，无法直接预览 <span class="mailx-oversized-image__save">保存原图</span></span>"#,
        ] {
            assert!(html.contains(expected), "missing {expected}: {html}");
        }
        assert!(!html.contains("<img"), "{html}");

        // Binding adds the resource URLs of other images and keeps the notice.
        let bound = bind_resources(&html, |_| None);
        assert!(bound.contains("data-oversized-cid"), "{bound}");
        assert!(!bound.contains("data-blocked-remote"), "{bound}");

        let english = explain_oversized_images(PAGE, &large_message(), SupportedLocale::En, true)
            .unwrap()
            .unwrap();
        assert!(
            english.contains("Image resolution is too high to preview · Save original"),
            "{english}"
        );
    }

    #[test]
    fn an_image_at_the_pixel_limit_is_left_to_the_reader() {
        let raw = message(&[(&cid("demo@example.invalid"), &png(6000, 6000))]);
        assert_eq!(explained(PAGE, &raw, true), None);
        assert!(inline_image(&raw, 2, "demo@example.invalid").is_ok());
        assert_eq!(
            oversized_original(
                &raw,
                &EmbeddedImage::ContentId("demo@example.invalid".into())
            )
            .err(),
            Some(RenderError::InvalidImage)
        );
    }

    #[test]
    fn a_host_that_cannot_save_only_explains() {
        let html = explained(PAGE, &large_message(), false).unwrap();
        assert!(html.contains(r#"role="img""#), "{html}");
        assert!(
            html.contains(r#"aria-label="图片分辨率过高，无法直接预览""#),
            "{html}"
        );
        for absent in ["保存原图", "data-oversized", "tabindex", "button"] {
            assert!(!html.contains(absent), "unexpected {absent}: {html}");
        }
    }

    #[test]
    fn a_link_keeps_its_click_and_the_context_menu_keeps_the_image() {
        let linked = format!(r#"<a data-mailx-link="0"><b>{PAGE}</b></a>"#);
        let html = explained(&linked, &large_message(), true).unwrap();
        assert!(html.contains("data-oversized-cid"), "{html}");
        assert!(html.contains(r#"role="img""#), "{html}");
        assert!(!html.contains("tabindex"), "{html}");
        assert!(!html.contains("保存原图"), "{html}");
    }

    #[test]
    fn small_images_get_an_icon_and_invisible_ones_stay_as_they_are() {
        let raw = large_message();
        let icon = explained(
            r#"<img data-mailx-cid="demo@example.invalid" width="40" height="40" alt="Logo">"#,
            &raw,
            true,
        )
        .unwrap();
        assert!(icon.contains("mailx-blocked-image--compact"), "{icon}");
        assert!(
            icon.contains(r#"title="Logo · 图片分辨率过高，无法直接预览 · 保存原图""#),
            "{icon}"
        );
        assert!(!icon.contains("__alt"), "{icon}");
        assert!(!icon.contains("__save"), "{icon}");

        for invisible in [
            r#"<img data-mailx-cid="demo@example.invalid" width="1" height="1">"#,
            r#"<img data-mailx-cid="demo@example.invalid" width="600" height="4">"#,
            r#"<img data-mailx-cid="demo@example.invalid" style="display:none">"#,
            r#"<td data-mailx-bg-cid="demo@example.invalid">Cell</td>"#,
        ] {
            assert_eq!(explained(invisible, &raw, true), None, "{invisible}");
        }
    }

    #[test]
    fn a_large_image_keeps_its_place_but_not_the_stacked_layout() {
        for (size, place) in [
            (
                r#"width="1200" height="120""#,
                "width:1200px;aspect-ratio:1200/120",
            ),
            (r#"height="400""#, "height:400px"),
        ] {
            let page = format!(r#"<img data-mailx-cid="demo@example.invalid" {size}>"#);
            let html = explained(&page, &large_message(), true).unwrap();
            assert!(
                html.contains(r#"class="mailx-blocked-image mailx-oversized-image""#),
                "{html}"
            );
            assert!(html.contains(&format!(r#"style="{place}""#)), "{html}");
        }
    }

    #[test]
    fn a_reference_repeated_without_end_gets_a_limited_number_of_notices() {
        let slot = r#"<img data-mailx-cid="demo@example.invalid">"#;
        let page = format!("{}<p>Body</p>", slot.repeat(MAX_NOTICES + 5));
        let html = explained(&page, &large_message(), true).unwrap();
        assert_eq!(html.matches("data-oversized-cid").count(), MAX_NOTICES);
        assert!(html.ends_with(&format!("{}<p>Body</p>", slot.repeat(5))));
    }

    #[test]
    fn references_resolve_like_the_image_itself() {
        let small = png(10, 10);
        let large = png(LARGE.0, LARGE.1);
        let raw = message(&[
            (&cid("Twice@Example.invalid"), &large),
            (&cid("twice@example.invalid"), &small),
            ("Content-Location: scan.png\r\n", &large),
        ]);
        let html = explained(
            r#"<img data-mailx-cid="TWICE@example.INVALID"><img data-mailx-part="4"><img data-mailx-part="3"><img data-mailx-part="1"><img data-mailx-part="99"><img data-mailx-cid="unknown">"#,
            &raw,
            true,
        )
        .unwrap();
        assert!(html.contains(r#"data-oversized-cid="TWICE@example.INVALID""#));
        assert!(html.contains(r#"data-oversized-part="4""#), "{html}");
        for kept in [
            r#"<img data-mailx-part="3">"#,
            r#"<img data-mailx-part="1">"#,
            r#"<img data-mailx-part="99">"#,
            r#"<img data-mailx-cid="unknown">"#,
        ] {
            assert!(html.contains(kept), "lost {kept}: {html}");
        }

        let original = oversized_original(&raw, &EmbeddedImage::PartIndex(4)).unwrap();
        assert_eq!(original.bytes, large);
        assert_eq!(original.mime_type, "image/png");
        assert_eq!(
            oversized_original(&raw, &EmbeddedImage::PartIndex(3)).err(),
            Some(RenderError::InvalidImage)
        );
        assert_eq!(
            oversized_original(&raw, &EmbeddedImage::PartIndex(1)).err(),
            Some(RenderError::MissingPart)
        );
    }

    #[test]
    fn the_original_keeps_every_byte_after_the_image() {
        let mut file = png(LARGE.0, LARGE.1);
        file.extend(b"camera maker's trailer");
        let raw = message(&[(&cid("demo@example.invalid"), &file)]);
        let original = oversized_original(
            &raw,
            &EmbeddedImage::ContentId("DEMO@example.invalid".into()),
        )
        .unwrap();
        assert_eq!(original.bytes, file);
    }

    #[test]
    fn a_message_that_cannot_be_checked_keeps_its_document() {
        let raw = large_message();
        for broken in [
            b"".as_slice(),
            b"Content-Type: multipart/related; boundary=x\r\n\r\n--y\r\n",
            &raw[..raw.len() / 2],
        ] {
            let html = explain_oversized_images(PAGE, broken, SupportedLocale::ZhCn, true);
            assert!(
                html.ok()
                    .flatten()
                    .is_none_or(|html| html.starts_with("<p>Body</p>")),
                "the text must stay readable"
            );
        }
        let corrupt = message(&[(&cid("demo@example.invalid"), b"not an image")]);
        assert_eq!(explained(PAGE, &corrupt, true), None);
    }

    #[test]
    fn a_message_cannot_forge_a_save_action() {
        let sanitized = sanitize_document(
            r#"<span class="mailx-blocked-image mailx-oversized-image" role="button" tabindex="0" data-oversized-cid="demo@example.invalid" data-oversized-part="2">Save</span>"#,
        );
        assert!(
            !sanitized.html.contains("data-oversized"),
            "{}",
            sanitized.html
        );
        assert!(!sanitized.html.contains("tabindex"), "{}", sanitized.html);
    }

    #[test]
    fn only_embedded_image_slots_need_the_raw_message() {
        assert!(has_embedded_images(PAGE));
        assert!(has_embedded_images(r#"<img data-mailx-part="4">"#));
        for plain in [
            "<p>Text</p>",
            r#"<img data-mailx-remote="https://images.example/a.png">"#,
            r#"<td data-mailx-bg-cid="a"></td><td data-mailx-bg-part="2"></td>"#,
        ] {
            assert!(!has_embedded_images(plain), "{plain}");
        }
    }
}
