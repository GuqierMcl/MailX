use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use html5ever::QualName;
use scraper::{Html, Node, node::Text};
use url::Url;

use super::{css, images};

pub(super) const CID_SLOT: &str = "data-mailx-cid";
pub(super) const PART_SLOT: &str = "data-mailx-part";
const BG_CID_SLOT: &str = "data-mailx-bg-cid";
const BG_PART_SLOT: &str = "data-mailx-bg-part";
const BG_REMOTE_SLOT: &str = "data-mailx-bg-remote";
const REL_SLOT: &str = "data-mailx-rel";
const BG_REL_SLOT: &str = "data-mailx-bg-rel";
const LINK_SLOT: &str = "data-mailx-link";
const ACTION_SLOT: &str = "data-mailx-action";
const REMOTE_SLOT: &str = "data-mailx-remote";
const DATA_SLOT: &str = "data-mailx-data";
const BODY_MARK: &str = "data-mailx-body";
/// Table elements whose legacy `background` attribute browsers still render.
/// Inline elements are deliberately excluded: translation may clone or drop
/// them, which would duplicate or skip a remote slot and shift every later
/// image index.
const LEGACY_BACKGROUND_TAGS: &[&str] = &["table", "thead", "tbody", "tfoot", "tr", "td", "th"];

fn legacy_background_tag(tag: &str) -> bool {
    LEGACY_BACKGROUND_TAGS.contains(&tag)
}

pub(crate) struct Sanitized {
    pub html: String,
    pub links: Vec<String>,
    pub remote_images_blocked: u32,
}

/// One non-body MIME part a relative reference can be matched against. Senders
/// that do not use `cid:` usually name the part in `Content-Location` or in the
/// part's file name instead.
pub(crate) struct PartReference {
    pub part_index: usize,
    pub content_id: Option<String>,
    pub filename: Option<String>,
    pub content_location: Option<String>,
}

/// These values can only originate in renderer-created DOM attributes. The host
/// resolves them to an owner- and document-token-scoped URL, never by replacing
/// matching text strings in the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceBinding<'a> {
    Part { content_id: &'a str },
    PartIndex { index: usize },
    Link { index: usize },
    Action { index: usize },
    Remote { index: usize },
}

/// Strip viewport-height CSS units, `position: fixed/sticky`, and
/// height/orientation/aspect-ratio `@media` rules from an already-sanitized
/// fragment so an auto-sized iframe cannot enter a layout feedback loop.
pub fn prepare_autosize_html(sanitized_html: &str) -> String {
    let mut document = Html::parse_fragment(sanitized_html);
    let ids: Vec<_> = document
        .tree
        .root()
        .descendants()
        .map(|node| node.id())
        .collect();
    for id in ids {
        let style_content = {
            let Some(node) = document.tree.get(id) else {
                continue;
            };
            if matches!(node.value(), Node::Element(element) if element.name() == "style") {
                Some(
                    node.children()
                        .filter_map(|child| child.value().as_text())
                        .map(|text| text.text.as_ref())
                        .collect::<String>(),
                )
            } else {
                None
            }
        };
        if let Some(content) = style_content {
            let clean = css::stylesheet_for_autosize(&content);
            let children: Vec<_> = document
                .tree
                .get(id)
                .unwrap()
                .children()
                .map(|child| child.id())
                .collect();
            for child in children {
                document.tree.get_mut(child).unwrap().detach();
            }
            if !clean.is_empty() {
                document
                    .tree
                    .get_mut(id)
                    .unwrap()
                    .append(Node::Text(Text { text: clean.into() }));
            }
            continue;
        }
        let Some(mut node) = document.tree.get_mut(id) else {
            continue;
        };
        let Node::Element(element) = node.value() else {
            continue;
        };
        if let Some(style) = element.attr("style").map(str::to_owned) {
            let clean = css::declarations_for_autosize(&style);
            if clean.is_empty() {
                element
                    .attrs
                    .retain(|(name, _)| !(name.ns.is_empty() && name.local.as_ref() == "style"));
            } else {
                set_attr(element, "style", &clean);
            }
        }
    }
    document.root_element().inner_html()
}

/// Bind a trusted renderer result at serving time. Unresolved slots are removed.
/// Host-generated URLs must use one of Tauri's two supported protocol origins and
/// the matching resource route. Email text is never inspected or substituted.
pub fn bind_resources(
    sanitized_html: &str,
    resolve: impl FnMut(ResourceBinding<'_>) -> Option<String>,
) -> String {
    bind(sanitized_html, false, true, resolve, valid_desktop_binding)
}

/// Bind cached sanitized HTML for model/tool consumption (`mail_read`):
/// strips every internal `data-mailx-*` slot attribute (including remote
/// tracking-image URLs in `data-mailx-remote` / `data-mailx-bg-remote`) and
/// host-only `data-blocked-remote` markers, binding only validated
/// `http:` / `https:` / `mailto:` link targets from `links`.
pub(crate) fn bind_for_model(sanitized_html: &str, links: &[String]) -> String {
    bind(
        sanitized_html,
        false,
        false,
        |binding| match binding {
            ResourceBinding::Link { index } => links.get(index).cloned(),
            ResourceBinding::Remote { .. }
            | ResourceBinding::Part { .. }
            | ResourceBinding::PartIndex { .. }
            | ResourceBinding::Action { .. } => None,
        },
        |value, binding| match binding {
            ResourceBinding::Link { .. } => is_allowed_link(value),
            _ => false,
        },
    )
}

/// Bind print document resources on desktop: image slots must match the
/// desktop body protocol authority while link slots accept validated external
/// URLs (`https:`, `http:`, `mailto:`) so exported PDFs keep clickable links.
pub(crate) fn bind_print_resources(
    sanitized_html: &str,
    resolve: impl FnMut(ResourceBinding<'_>) -> Option<String>,
) -> String {
    bind(
        sanitized_html,
        false,
        true,
        resolve,
        |value, binding| match binding {
            ResourceBinding::Link { .. } => is_allowed_link(value),
            ResourceBinding::Action { .. } => false,
            ResourceBinding::Remote { .. }
            | ResourceBinding::Part { .. }
            | ResourceBinding::PartIndex { .. } => valid_desktop_binding(value, binding),
        },
    )
}

/// Bind print document resources under an HTTP(S) prefix (self-hosted server):
/// image slots stay scoped to `allowed_prefix`, link slots accept validated
/// external URLs, and action slots are stripped.
pub(crate) fn bind_print_resources_with_prefix(
    sanitized_html: &str,
    allowed_prefix: &str,
    resolve: impl FnMut(ResourceBinding<'_>) -> Option<String>,
) -> String {
    let prefix_is_relative = allowed_prefix.starts_with('/');
    let prefix = http_resource_url(allowed_prefix.trim_end_matches('/'));
    bind(sanitized_html, false, true, resolve, |value, binding| {
        if matches!(binding, ResourceBinding::Link { .. }) {
            return is_allowed_link(value);
        }
        if matches!(binding, ResourceBinding::Action { .. }) {
            return false;
        }
        if value.starts_with('/') != prefix_is_relative {
            return false;
        }
        let Some((prefix, url)) = prefix.as_ref().zip(http_resource_url(value)) else {
            return false;
        };
        if url.origin() != prefix.origin() {
            return false;
        }
        let route = match binding {
            ResourceBinding::Remote { .. } => "/remote/",
            ResourceBinding::Part { .. } => "/part/",
            ResourceBinding::PartIndex { .. } => "/partindex/",
            ResourceBinding::Link { .. } | ResourceBinding::Action { .. } => return false,
        };
        url.path()
            .strip_prefix(prefix.path().trim_end_matches('/'))
            .and_then(|suffix| suffix.strip_prefix(route))
            .is_some_and(|resource| !resource.is_empty())
    })
}

/// Bind a trusted renderer result to routes under one HTTP(S) document prefix.
/// Unresolved slots and URLs outside that document's resource routes are removed.
pub fn bind_resources_with_prefix(
    sanitized_html: &str,
    allowed_prefix: &str,
    resolve: impl FnMut(ResourceBinding<'_>) -> Option<String>,
) -> String {
    let prefix_is_relative = allowed_prefix.starts_with('/');
    let prefix = http_resource_url(allowed_prefix.trim_end_matches('/'));
    bind(sanitized_html, false, true, resolve, |value, binding| {
        if value.starts_with('/') != prefix_is_relative {
            return false;
        }
        let Some((prefix, url)) = prefix.as_ref().zip(http_resource_url(value)) else {
            return false;
        };
        if url.origin() != prefix.origin() {
            return false;
        }
        let route = match binding {
            ResourceBinding::Remote { .. } => "/remote/",
            ResourceBinding::Part { .. } => "/part/",
            ResourceBinding::PartIndex { .. } => "/partindex/",
            ResourceBinding::Link { .. } => "/link/",
            ResourceBinding::Action { .. } => "/action/",
        };
        url.path()
            .strip_prefix(prefix.path().trim_end_matches('/'))
            .and_then(|suffix| suffix.strip_prefix(route))
            .is_some_and(|resource| !resource.is_empty())
    })
}

/// Bind images while replacing link slots with passive, one-based text labels.
/// The trusted parent presents the corresponding database URLs. No email anchor
/// retains an href, and literal email text cannot create or alter a link slot.
pub fn bind_numbered_resources(
    sanitized_html: &str,
    resolve: impl FnMut(ResourceBinding<'_>) -> Option<String>,
) -> String {
    bind(sanitized_html, true, true, resolve, valid_desktop_binding)
}

fn bind(
    sanitized_html: &str,
    numbered_links: bool,
    include_blocked_marker: bool,
    mut resolve: impl FnMut(ResourceBinding<'_>) -> Option<String>,
    validate: impl Fn(&str, ResourceBinding<'_>) -> bool,
) -> String {
    let mut resolve =
        |binding: ResourceBinding<'_>| resolve(binding).filter(|url| validate(url, binding));
    let mut document = Html::parse_fragment(sanitized_html);
    let ids: Vec<_> = document
        .tree
        .root()
        .descendants()
        .map(|node| node.id())
        .collect();
    let mut remote_index = 0;
    let mut data_index = 0;
    for id in ids {
        let blocked_remote = {
            let mut node = document.tree.get_mut(id).unwrap();
            let Node::Element(element) = node.value() else {
                continue;
            };
            // `<img src>` and legacy `background` attributes (tables and
            // cells) carry remote slots. `remote_slot_url` enumerates them
            // with the same rule, so both sides agree on every index.
            let remote_attr = if element.name() == "img" {
                element.attr(REMOTE_SLOT).is_some().then_some("src")
            } else if legacy_background_tag(element.name())
                && element.attr(BG_REMOTE_SLOT).is_some()
            {
                Some("background")
            } else {
                None
            };
            let mut blocked_remote = None;
            if let Some(attr) = remote_attr {
                let current_index = remote_index;
                let resolved = resolve(ResourceBinding::Remote {
                    index: current_index,
                });
                remote_index += 1;
                if let Some(url) = resolved {
                    set_attr(element, attr, &url);
                } else if attr == "src" {
                    blocked_remote = Some(current_index);
                }
            }
            blocked_remote
        };
        if let Some(current_index) = blocked_remote {
            super::blocked_image::replace_unresolved_remote_img(
                &mut document.tree,
                id,
                current_index,
            );
            if !include_blocked_marker
                && let Some(mut node) = document.tree.get_mut(id)
                && let Node::Element(element) = node.value()
            {
                element
                    .attrs
                    .retain(|(name, _)| name.local.as_ref() != "data-blocked-remote");
            }
            continue;
        }
        let mut node = document.tree.get_mut(id).unwrap();
        let Node::Element(element) = node.value() else {
            continue;
        };
        let slot = match element.name() {
            "img" => element
                .attr(CID_SLOT)
                .map(str::to_owned)
                .map(|cid| (cid, SlotKind::Part))
                .or_else(|| {
                    element
                        .attr(PART_SLOT)
                        .map(str::to_owned)
                        .map(|index| (index, SlotKind::PartIndex))
                }),
            "a" => element
                .attr(LINK_SLOT)
                .map(str::to_owned)
                .map(|index| (index, SlotKind::Link))
                .or_else(|| {
                    element
                        .attr(ACTION_SLOT)
                        .map(str::to_owned)
                        .map(|index| (index, SlotKind::Action))
                }),
            _ => None,
        };
        let background = element
            .attr(BG_CID_SLOT)
            .map(str::to_owned)
            .map(|cid| (cid, SlotKind::Part))
            .or_else(|| {
                element
                    .attr(BG_PART_SLOT)
                    .map(str::to_owned)
                    .map(|index| (index, SlotKind::PartIndex))
            });
        element.attrs.retain(|(name, _)| {
            !name.local.starts_with("data-mailx-")
                && !matches!(
                    name.local.as_ref(),
                    "data-inline-image" | "data-blocked-remote"
                )
        });
        if element.name() == "img"
            && slot.is_none()
            && element
                .attr("src")
                .is_some_and(|src| src.starts_with("data:image/"))
        {
            set_attr(element, "data-inline-image", &data_index.to_string());
            data_index += 1;
        }
        if numbered_links && element.name() == "a" {
            element
                .attrs
                .retain(|(name, _)| name.local.as_ref() != "href");
        }
        if let Some((value, kind)) = background {
            let resolved = match kind {
                SlotKind::Part => resolve(ResourceBinding::Part { content_id: &value }),
                SlotKind::PartIndex => value
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| resolve(ResourceBinding::PartIndex { index })),
                SlotKind::Link | SlotKind::Action => None,
            };
            if let Some(url) = resolved {
                set_attr(element, "background", &url);
            }
        }
        let Some((value, kind)) = slot else { continue };
        if numbered_links && kind == SlotKind::Action {
            continue;
        }
        if numbered_links && kind == SlotKind::Link {
            if let Some(number) = value
                .parse::<usize>()
                .ok()
                .and_then(|index| index.checked_add(1))
            {
                node.append(Node::Text(scraper::node::Text {
                    text: format!(" [{number}]").into(),
                }));
            }
            continue;
        }
        let resolved = match kind {
            SlotKind::Part => resolve(ResourceBinding::Part { content_id: &value }),
            SlotKind::PartIndex => value
                .parse::<usize>()
                .ok()
                .and_then(|index| resolve(ResourceBinding::PartIndex { index })),
            SlotKind::Link => value
                .parse::<usize>()
                .ok()
                .and_then(|index| resolve(ResourceBinding::Link { index })),
            SlotKind::Action => value
                .parse::<usize>()
                .ok()
                .and_then(|index| resolve(ResourceBinding::Action { index })),
        };
        let is_part = matches!(kind, SlotKind::Part | SlotKind::PartIndex);
        if let Some(url) = resolved {
            set_attr(element, if is_part { "src" } else { "href" }, &url);
        }
    }
    document.root_element().inner_html()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotKind {
    Part,
    PartIndex,
    Link,
    Action,
}

fn valid_desktop_binding(value: &str, binding: ResourceBinding<'_>) -> bool {
    match binding {
        ResourceBinding::Remote { .. } => {
            valid_resource_url(value, true)
                && Url::parse(value).is_ok_and(|url| url.path().starts_with("/remote/"))
        }
        ResourceBinding::Part { .. } | ResourceBinding::PartIndex { .. } => {
            valid_resource_url(value, true)
        }
        ResourceBinding::Link { .. } | ResourceBinding::Action { .. } => {
            valid_resource_url(value, false)
        }
    }
}

fn http_resource_url(value: &str) -> Option<Url> {
    if let Some(rel_path) = value.strip_prefix('/') {
        if rel_path.is_empty()
            || rel_path.starts_with('/')
            || value.contains('\\')
            || value
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return None;
        }
        let synthetic = format!("http://mailx-relative.invalid/{rel_path}");
        let url = Url::parse(&synthetic).ok()?;
        return (url.query().is_none()
            && url.fragment().is_none()
            && url.path().strip_prefix('/') == Some(rel_path))
        .then_some(url);
    }
    let (_, rest) = value.split_once("://")?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if authority.is_empty()
        || authority.contains('@')
        || value.contains('\\')
        || value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return None;
    }
    let url = Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        // Reject paths that the URL parser would normalize before requesting.
        && url.path().strip_prefix('/') == Some(path))
    .then_some(url)
}

fn valid_resource_url(value: &str, part: bool) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    let authority = (url.scheme() == "mailx-body" && url.host_str() == Some("localhost"))
        || (url.scheme() == "http" && url.host_str() == Some("mailx-body.localhost"));
    authority
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && if part {
            url.path().starts_with("/remote/")
                || url.path().starts_with("/part/")
                || url.path().starts_with("/partindex/")
        } else {
            url.path().starts_with("/link/") || url.path().starts_with("/action/")
        }
}

pub fn is_allowed_link(value: &str) -> bool {
    canonical_link(value).is_some()
}

/// Extracts and validates the `index`-th inline `data:image/...` `<img>` from a
/// sanitized body document in pre-order (matching `data-inline-image="{index}"`).
pub fn data_image_at(
    sanitized_html: &str,
    index: usize,
) -> Result<images::InlineImage, super::RenderError> {
    let document = Html::parse_fragment(sanitized_html);
    let mut seen = 0usize;
    for node in document.tree.root().descendants() {
        let Node::Element(element) = node.value() else {
            continue;
        };
        if element.name() != "img" {
            continue;
        }
        let Some(src) = element.attr("src") else {
            continue;
        };
        if !src.starts_with("data:image/") {
            continue;
        }
        if seen == index {
            return images::decode_data_url_image(src);
        }
        seen += 1;
    }
    Err(super::RenderError::MissingPart)
}

fn canonical_link(value: &str) -> Option<String> {
    if value.chars().any(char::is_control) {
        return None;
    }
    let url = Url::parse(value.trim()).ok()?;
    match url.scheme() {
        "http" | "https" if url.host_str().is_some() => Some(url.to_string()),
        "mailto" if !url.path().is_empty() => Some(url.to_string()),
        _ => None,
    }
}

pub const MAX_REMOTE_IMAGES: usize = 32;
/// Bound on how many file-name/Content-Location references one body may resolve,
/// so a crafted message cannot turn render into unbounded resolution work.
const MAX_RELATIVE_IMAGES: usize = 128;

/// A `cid:` reference normalized to the same form `render` stores in
/// `RenderedPart::content_id`. Percent escapes are decoded because senders
/// routinely encode the `@` in a Content-ID.
fn cid_reference(value: &str) -> Option<String> {
    let value = value.trim();
    if !value
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("cid:"))
    {
        return None;
    }
    let cid = images::percent_decode(&value[4..])
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|cid| super::normalize_cid(&cid))?;
    (!cid.is_empty() && !cid.chars().any(char::is_control)).then_some(cid)
}

/// A reference that is neither absolute nor a `cid:`/`data:` URL. Senders that
/// do not use `cid:` point at the related part by file name or Content-Location.
/// Only the reference text is kept; whether it names a real part is decided
/// against the parsed MIME tree, never by the HTML alone.
fn relative_reference(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 1024
        || value.starts_with('#')
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
        || Url::parse(value).is_ok()
    {
        return None;
    }
    Some(value.to_owned())
}

fn reference_key(value: &str) -> Option<String> {
    let decoded = images::percent_decode(value).and_then(|bytes| String::from_utf8(bytes).ok())?;
    let path = decoded.trim().split(['?', '#']).next().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or_default().trim();
    (!name.is_empty()).then(|| name.to_ascii_lowercase())
}

/// Resolve the relative references a sanitized document kept against the parts
/// of the message it came from. A match becomes an ordinary CID slot when the
/// part has one, otherwise a part-index slot. Unmatched references are removed,
/// so a message can never name a part it does not carry. Matching is indexed
/// once, and the number of resolved images is bounded like remote slots.
pub(crate) fn resolve_part_references(html: &str, references: &[PartReference]) -> String {
    let mut lookup: HashMap<String, &PartReference> = HashMap::new();
    for reference in references {
        for name in [
            reference.filename.as_deref(),
            reference.content_location.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(key) = reference_key(name) {
                lookup.entry(key).or_insert(reference);
            }
        }
    }
    if lookup.is_empty() {
        return html.to_owned();
    }
    let mut document = Html::parse_fragment(html);
    let ids: Vec<_> = document
        .tree
        .root()
        .descendants()
        .map(|node| node.id())
        .collect();
    let mut resolved = 0usize;
    for id in ids {
        let mut node = document.tree.get_mut(id).unwrap();
        let Node::Element(element) = node.value() else {
            continue;
        };
        for (from, to_cid, to_part) in [
            (REL_SLOT, CID_SLOT, PART_SLOT),
            (BG_REL_SLOT, BG_CID_SLOT, BG_PART_SLOT),
        ] {
            let Some(value) = element.attr(from).map(str::to_owned) else {
                continue;
            };
            element
                .attrs
                .retain(|(name, _)| name.local.as_ref() != from);
            if resolved >= MAX_RELATIVE_IMAGES {
                continue;
            }
            let Some(key) = reference_key(&value) else {
                continue;
            };
            let Some(reference) = lookup.get(&key) else {
                continue;
            };
            resolved += 1;
            match reference
                .content_id
                .as_deref()
                .filter(|cid| !cid.is_empty())
            {
                Some(cid) => set_attr(element, to_cid, cid),
                None => set_attr(element, to_part, &reference.part_index.to_string()),
            }
        }
    }
    document.root_element().inner_html()
}

fn remote_url(value: &str) -> Option<String> {
    if value.len() > 8192 || value.chars().any(char::is_control) {
        return None;
    }
    let value = value.trim();
    let url = Url::parse(&if value.starts_with("//") {
        format!("https:{value}")
    } else {
        value.to_owned()
    })
    .ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

/// Only read from a versioned sanitizer result; these slots never reach the WebView.
pub fn remote_images(html: &str) -> Vec<String> {
    Html::parse_fragment(html)
        .tree
        .root()
        .descendants()
        .filter_map(|node| {
            let Node::Element(element) = node.value() else {
                return None;
            };
            remote_slot_url(element)
        })
        .take(MAX_REMOTE_IMAGES)
        .collect()
}

pub(super) fn remote_slot_url(element: &scraper::node::Element) -> Option<String> {
    let slot = if element.name() == "img" {
        REMOTE_SLOT
    } else if legacy_background_tag(element.name()) {
        BG_REMOTE_SLOT
    } else {
        return None;
    };
    element.attr(slot).and_then(remote_url)
}

pub(super) fn is_remote(value: &str) -> bool {
    // HTML's URL parser removes ASCII tabs/newlines before recognizing schemes.
    let normalized: String = value
        .trim()
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    normalized.starts_with("//")
        || Url::parse(&normalized).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// True when text that arrived as `text/plain` is really a complete HTML
/// document. Some senders put their markup into the plain part, and their
/// HTML part may echo the same document inside a `<pre>`. Only a document
/// root with a closing `</html>` counts: prose that merely mentions `<b>` or
/// starts with something like `<html is a tag>` stays literal plain text.
pub(crate) fn is_html_document(text: &str) -> bool {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let trimmed = text.trim();
    let head = trimmed.as_bytes();
    let document_root = starts_with_ascii_ci(head, b"<!doctype html")
        || (starts_with_ascii_ci(head, b"<html")
            && matches!(
                head.get(b"<html".len()),
                Some(b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')
            ));
    document_root && find_ascii_ci(head, 0, b"</html>").is_some()
}

/// Some senders wrap their whole HTML document in `<pre>` (a template that
/// nests one document inside another). Left as is, the reader lays the message
/// out as preformatted text: preserved indentation between blocks, monospace
/// fallbacks and a fixed-width page. Unwrap only when a `<pre>` holds one
/// complete HTML document; ordinary preformatted text is kept unchanged.
pub(crate) fn unwrap_pre_wrapped_document(value: &str) -> Cow<'_, str> {
    let bytes = value.as_bytes();
    let mut search = 0;
    while let Some(pre) = find_ascii_ci(bytes, search, b"<pre") {
        let after_name = pre + b"<pre".len();
        if !matches!(
            bytes.get(after_name),
            Some(b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')
        ) {
            search = after_name;
            continue;
        }
        let Some(open_end) = tag_end(bytes, after_name) else {
            break;
        };
        let inner_from = open_end + 1;
        let rest = &value[inner_from..];
        let trimmed = rest.trim_start();
        if !is_html_document(trimmed) {
            search = inner_from;
            continue;
        }
        let inner_start = inner_from + (rest.len() - trimmed.len());
        let Some(close) = find_ascii_ci(bytes, inner_start, b"</pre") else {
            break;
        };
        let Some(close_end) = tag_end(bytes, close + b"</pre".len()) else {
            break;
        };
        let inner = value[inner_start..close].trim_end();
        if !ends_with_ascii_ci(inner.as_bytes(), b"</html>") {
            search = inner_from;
            continue;
        }
        let mut out = String::with_capacity(value.len());
        out.push_str(&value[..pre]);
        out.push_str(inner);
        out.push_str(&value[close_end + 1..]);
        return Cow::Owned(out);
    }
    Cow::Borrowed(value)
}

fn find_ascii_ci(haystack: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() || haystack.len() - from < needle.len() {
        return None;
    }
    (from..=haystack.len() - needle.len())
        .find(|&index| haystack[index..index + needle.len()].eq_ignore_ascii_case(needle))
}

fn starts_with_ascii_ci(haystack: &[u8], prefix: &[u8]) -> bool {
    haystack.len() >= prefix.len() && haystack[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn ends_with_ascii_ci(haystack: &[u8], suffix: &[u8]) -> bool {
    haystack.len() >= suffix.len()
        && haystack[haystack.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// Index of the `>` closing a tag whose name ends just before `from`,
/// skipping quoted attribute values that may contain `>`.
fn tag_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut quote = None;
    for (offset, &byte) in bytes.iter().enumerate().skip(from) {
        match (quote, byte) {
            (Some(q), b) if b == q => quote = None,
            (None, b'"' | b'\'') => quote = Some(byte),
            (None, b'>') => return Some(offset),
            _ => {}
        }
    }
    None
}

/// HTML elements that never have content; a trailing slash is plain syntax.
const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Elements whose content the HTML parser reads as text, not markup.
const RAW_TEXT_ELEMENTS: &[&str] = &[
    "script",
    "style",
    "textarea",
    "title",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
];

/// Senders sometimes write XML-style self-closing tags for HTML elements, as in
/// `<div style="height:3px; background-image:..."/>`. HTML ignores the slash on
/// non-void elements, so such a divider stays open and nests every following
/// block inside a 3px-tall box. With the autosized document's scrolling root,
/// WebKit clips that overflow away and the whole message disappears. Rewrite
/// those start tags as explicit empty elements, which is what the sender meant.
pub(super) fn expand_self_closing_tags(value: &str) -> Cow<'_, str> {
    let bytes = value.as_bytes();
    let mut out: Option<String> = None;
    let mut flushed = 0usize;
    let mut at = 0usize;
    while at < bytes.len() {
        let Some(offset) = bytes[at..].iter().position(|&b| b == b'<') else {
            break;
        };
        let lt = at + offset;
        if bytes[lt..].starts_with(b"<!--") {
            at = find_ascii_ci(bytes, lt + 4, b"-->").map_or(bytes.len(), |end| end + 3);
            continue;
        }
        if matches!(bytes.get(lt + 1), Some(b'!' | b'?')) {
            at = tag_end(bytes, lt + 2).map_or(bytes.len(), |end| end + 1);
            continue;
        }
        if bytes.get(lt + 1) == Some(&b'/') {
            at = tag_end(bytes, lt + 2).map_or(bytes.len(), |end| end + 1);
            continue;
        }
        if !bytes.get(lt + 1).is_some_and(u8::is_ascii_alphabetic) {
            at = lt + 1;
            continue;
        }
        let mut name_end = lt + 2;
        while name_end < bytes.len() && is_tag_name_byte(bytes[name_end]) {
            name_end += 1;
        }
        let Some(close) = tag_end(bytes, name_end) else {
            break;
        };
        let name = value[lt + 1..name_end].to_ascii_lowercase();
        let mut slash = close;
        while slash > name_end && bytes[slash - 1].is_ascii_whitespace() {
            slash -= 1;
        }
        let self_closing = slash > name_end
            && bytes[slash - 1] == b'/'
            && slash_is_self_closing_marker(bytes, name_end, slash - 1);
        let raw_text = RAW_TEXT_ELEMENTS.contains(&name.as_str());
        if self_closing && !raw_text && !VOID_ELEMENTS.contains(&name.as_str()) {
            let buffer = out.get_or_insert_with(|| String::with_capacity(value.len() + 16));
            buffer.push_str(&value[flushed..slash - 1]);
            buffer.push_str("></");
            buffer.push_str(&name);
            buffer.push('>');
            flushed = close + 1;
            at = close + 1;
            continue;
        }
        at = close + 1;
        if raw_text {
            if name == "plaintext" {
                break;
            }
            let needle = format!("</{name}");
            at = match find_ascii_ci(bytes, at, needle.as_bytes()) {
                Some(end) => tag_end(bytes, end + needle.len()).map_or(bytes.len(), |gt| gt + 1),
                None => bytes.len(),
            };
        }
    }
    match out {
        Some(mut buffer) => {
            buffer.push_str(&value[flushed..]);
            Cow::Owned(buffer)
        }
        None => Cow::Borrowed(value),
    }
}

fn is_tag_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':' | b'.')
}

/// Whether the `/` at `slash` is the tag's self-closing marker rather than
/// part of an unquoted attribute value such as `href=https://example.com/`.
/// HTML keeps a `/` inside an unquoted value and only treats it as self-closing
/// after a tag name, whitespace, a closed quote or another attribute name.
fn slash_is_self_closing_marker(bytes: &[u8], name_end: usize, slash: usize) -> bool {
    #[derive(Clone, Copy)]
    enum State {
        BeforeAttributeName,
        AttributeName,
        AfterAttributeName,
        BeforeAttributeValue,
        AttributeValueUnquoted,
        AttributeValueDoubleQuoted,
        AttributeValueSingleQuoted,
        AfterAttributeValue,
    }
    let mut state = State::BeforeAttributeName;
    for &byte in &bytes[name_end..slash] {
        state = match state {
            State::BeforeAttributeName => match byte {
                b if b.is_ascii_whitespace() => State::BeforeAttributeName,
                b'/' => State::BeforeAttributeName,
                b'>' => break,
                _ => State::AttributeName,
            },
            State::AttributeName => match byte {
                b if b.is_ascii_whitespace() => State::AfterAttributeName,
                b'/' => State::BeforeAttributeName,
                b'=' => State::BeforeAttributeValue,
                b'>' => break,
                _ => State::AttributeName,
            },
            State::AfterAttributeName => match byte {
                b if b.is_ascii_whitespace() => State::AfterAttributeName,
                b'/' => State::BeforeAttributeName,
                b'=' => State::BeforeAttributeValue,
                _ => State::AttributeName,
            },
            State::BeforeAttributeValue => match byte {
                b if b.is_ascii_whitespace() => State::BeforeAttributeValue,
                b'"' => State::AttributeValueDoubleQuoted,
                b'\'' => State::AttributeValueSingleQuoted,
                b'>' => break,
                _ => State::AttributeValueUnquoted,
            },
            State::AttributeValueUnquoted => match byte {
                b if b.is_ascii_whitespace() => State::BeforeAttributeName,
                b'>' => break,
                _ => State::AttributeValueUnquoted,
            },
            State::AttributeValueDoubleQuoted => {
                if byte == b'"' {
                    State::AfterAttributeValue
                } else {
                    State::AttributeValueDoubleQuoted
                }
            }
            State::AttributeValueSingleQuoted => {
                if byte == b'\'' {
                    State::AfterAttributeValue
                } else {
                    State::AttributeValueSingleQuoted
                }
            }
            State::AfterAttributeValue => match byte {
                b if b.is_ascii_whitespace() => State::BeforeAttributeName,
                _ => State::AttributeName,
            },
        };
    }
    !matches!(
        state,
        State::BeforeAttributeValue | State::AttributeValueUnquoted
    )
}

/// Fragment parsing discards `<body>`, and with it the page-level `style`,
/// `align` and `bgcolor` that many layouts rely on for centering. Keep them on
/// a `div` that goes through the same attribute sanitization as any other.
fn body_as_div(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    let mut out = String::with_capacity(value.len());
    let mut at = 0;
    while let Some(found) = lower[at..].find("<body") {
        let start = at + found;
        let after = start + "<body".len();
        if !matches!(
            lower.as_bytes().get(after),
            Some(b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')
        ) {
            out.push_str(&value[at..after]);
            at = after;
            continue;
        }
        let mut quote = None;
        let mut end = None;
        for (offset, byte) in value.bytes().enumerate().skip(after) {
            match (quote, byte) {
                (Some(q), b) if b == q => quote = None,
                (None, b'"' | b'\'') => quote = Some(byte),
                (None, b'>') => {
                    end = Some(offset);
                    break;
                }
                _ => {}
            }
        }
        let Some(end) = end else { break };
        out.push_str(&value[at..start]);
        out.push_str("<div data-mailx-body");
        out.push_str(&value[after..end]);
        out.push('>');
        at = end + 1;
    }
    out.push_str(&value[at..]);
    out.replace("</body>", "</div>")
        .replace("</BODY>", "</div>")
}

pub(crate) fn sanitize(value: &str) -> Sanitized {
    let value = expand_self_closing_tags(value);
    let value = body_as_div(&value);
    let mut document = Html::parse_fragment(&value);
    let mut links = Vec::new();
    let mut data_images = Vec::new();
    let mut data_transcodes = images::MAX_DATA_TRANSCODES;
    let mut blocked = 0u32;
    // Remove entire active/foreign subtrees before creating any trusted slots.
    // Pre-existing slot attributes are removed from every retained element below.
    let ids: Vec<_> = document
        .tree
        .root()
        .descendants()
        .map(|node| node.id())
        .collect();
    for id in ids {
        let node = document.tree.get(id).unwrap();
        let remove = match node.value() {
            Node::Element(element) => {
                element.name.ns.as_ref() != "http://www.w3.org/1999/xhtml"
                    || matches!(
                        element.name(),
                        "script"
                            | "iframe"
                            | "object"
                            | "embed"
                            | "form"
                            | "input"
                            | "button"
                            | "meta"
                            | "title"
                            | "base"
                            | "link"
                            | "svg"
                            | "math"
                            | "template"
                            | "noscript"
                            | "textarea"
                            | "select"
                            | "audio"
                            | "video"
                    )
            }
            Node::Comment(_) | Node::ProcessingInstruction(_) => true,
            _ => false,
        };
        if remove {
            // Posters and image inputs are still image references even though
            // their active containing elements will not survive.
            if let Node::Element(element) = node.value() {
                for (name, value) in &element.attrs {
                    if (name.local.as_ref() == "poster"
                        || (element.name() == "input"
                            && element.attr("type") == Some("image")
                            && name.local.as_ref() == "src"))
                        && is_remote(value)
                    {
                        blocked = blocked.saturating_add(1);
                    }
                }
            }
            document.tree.get_mut(id).unwrap().detach();
        }
    }
    let ids: Vec<_> = document
        .tree
        .root()
        .descendants()
        .map(|node| node.id())
        .collect();
    for id in ids {
        let style_content = {
            let node = document.tree.get(id).unwrap();
            if matches!(node.value(), Node::Element(element) if element.name() == "style") {
                Some(
                    node.children()
                        .filter_map(|node| node.value().as_text())
                        .map(|text| text.text.as_ref())
                        .collect::<String>(),
                )
            } else {
                None
            }
        };
        if let Some(content) = style_content {
            let (clean, count) = css::stylesheet(&content);
            blocked = blocked.saturating_add(count);
            let children: Vec<_> = document
                .tree
                .get(id)
                .unwrap()
                .children()
                .map(|node| node.id())
                .collect();
            for child in children {
                document.tree.get_mut(child).unwrap().detach();
            }
            document
                .tree
                .get_mut(id)
                .unwrap()
                .append(Node::Text(Text { text: clean.into() }));
        }
        let mut node = document.tree.get_mut(id).unwrap();
        let Node::Element(element) = node.value() else {
            continue;
        };
        let tag = element.name().to_owned();
        let attrs = std::mem::take(&mut element.attrs);
        let mut is_body = false;
        for (name, value) in attrs {
            let attr = name.local.as_ref();
            if !name.ns.is_empty() || attr.starts_with("data-mailx-") {
                is_body |= name.local.as_ref() == BODY_MARK;
                continue;
            }
            match attr {
                "style" => {
                    let (clean, count) = css::declarations(&value);
                    blocked = blocked.saturating_add(count);
                    if !clean.is_empty() {
                        set_attr(element, "style", &clean);
                    }
                }
                "srcset" => blocked = blocked.saturating_add(srcset_remote_count(&value)),
                "background" | "poster" => {
                    if is_remote(&value) {
                        // Legacy layout backgrounds (`<table background=...>`)
                        // follow the same policy as `<img src>`: an inert
                        // remote slot that only the host can bind. Browsers
                        // ignore `background` on images, so those stay
                        // blocked-only.
                        if attr == "background"
                            && legacy_background_tag(&tag)
                            && blocked < MAX_REMOTE_IMAGES as u32
                            && let Some(url) = remote_url(&value)
                        {
                            set_attr(element, BG_REMOTE_SLOT, &url);
                        }
                        blocked = blocked.saturating_add(1);
                    } else if attr == "background" {
                        if let Some(cid) = cid_reference(&value) {
                            set_attr(element, BG_CID_SLOT, &cid);
                        } else if let Some(relative) = relative_reference(&value) {
                            set_attr(element, BG_REL_SLOT, &relative);
                        }
                    }
                }
                "src" if tag == "img" => {
                    if let Some(url) = remote_url(&value) {
                        // Keep a provenance-marked inert URL; never an external src.
                        if blocked < MAX_REMOTE_IMAGES as u32 {
                            set_attr(element, REMOTE_SLOT, &url);
                        }
                        blocked = blocked.saturating_add(1);
                    } else if let Some(cid) = cid_reference(&value) {
                        set_attr(element, CID_SLOT, &cid);
                    } else if data_images.len() < 128
                        && let Some(data) =
                            images::data_url_with_budget(&value, &mut data_transcodes)
                    {
                        set_attr(element, DATA_SLOT, &data_images.len().to_string());
                        data_images.push(data);
                    } else if let Some(relative) = relative_reference(&value) {
                        // Resolved against the MIME parts after sanitizing.
                        set_attr(element, REL_SLOT, &relative);
                    }
                }
                "href" if tag == "a" => {
                    if let Some(link) = canonical_link(&value) {
                        set_attr(element, LINK_SLOT, &links.len().to_string());
                        set_attr(element, "title", &link);
                        links.push(link);
                    }
                }
                // Only the branches above can authorize a URL. Strip legacy,
                // media and navigation URL attributes regardless of tag.
                "href" | "src" | "action" | "formaction" | "ping" | "data" | "cite"
                | "longdesc" | "usemap" | "profile" | "manifest" | "codebase" | "archive"
                | "lowsrc" | "dynsrc" => {}
                _ => element.attrs.push((name, value)),
            }
        }
        if is_body {
            let class = element
                .attr("class")
                .map_or("mailx-body".to_owned(), |class| {
                    format!("mailx-body {class}")
                });
            set_attr(element, "class", &class);
        }
        if tag == "a"
            && let Some(link) = element
                .attr(LINK_SLOT)
                .and_then(|v| v.parse::<usize>().ok())
                .and_then(|i| links.get(i))
        {
            set_attr(element, "title", link);
        }
    }
    let mut builder = ammonia::Builder::default();
    builder
        .url_schemes(
            ["http", "https", "mailto", "cid"]
                .into_iter()
                .collect::<HashSet<_>>(),
        )
        .url_relative(ammonia::UrlRelative::Deny)
        .add_tags(&[
            "style", "font", "big", "tfoot", "section", "main", "address", "nobr", "dir", "menu",
            "label",
        ])
        .rm_clean_content_tags(&["style"])
        .add_generic_attributes(&[
            "style",
            "class",
            "align",
            "valign",
            "bgcolor",
            "width",
            "height",
            "border",
            "cellpadding",
            "cellspacing",
            "nowrap",
            "hspace",
            "vspace",
            "bordercolor",
            "dir",
            "id",
            "role",
            REL_SLOT,
            PART_SLOT,
            BG_REL_SLOT,
            BG_CID_SLOT,
            BG_PART_SLOT,
        ])
        .add_generic_attribute_prefixes(&["aria-"])
        .add_tag_attributes("font", &["color", "size", "face"])
        .add_tag_attributes("ol", &["type", "reversed"])
        .add_tag_attributes("ul", &["type"])
        .add_tag_attributes("li", &["type", "value"])
        .add_tag_attributes("table", &["frame", "rules", BG_REMOTE_SLOT])
        .add_tag_attributes("thead", &[BG_REMOTE_SLOT])
        .add_tag_attributes("tbody", &[BG_REMOTE_SLOT])
        .add_tag_attributes("tfoot", &[BG_REMOTE_SLOT])
        .add_tag_attributes("tr", &[BG_REMOTE_SLOT])
        .add_tag_attributes("td", &[BG_REMOTE_SLOT])
        .add_tag_attributes("th", &[BG_REMOTE_SLOT])
        .add_tag_attributes("hr", &["color", "noshade"])
        .add_tag_attributes("br", &["clear"])
        .add_tag_attributes("img", &[CID_SLOT, DATA_SLOT, REMOTE_SLOT])
        .add_tag_attributes("a", &[LINK_SLOT])
        // Apple Mail and Thunderbird mark quotes with `blockquote type="cite"`.
        .add_tag_attributes("blockquote", &["type"])
        .link_rel(Some("noopener noreferrer"))
        .strip_comments(true);
    let cleaned = builder
        .clean(&document.root_element().inner_html())
        .to_string();
    let mut document = Html::parse_fragment(&cleaned);
    // Validated data: images pass through a provenance slot, never a globally
    // permitted data: scheme. Attacker-supplied slot attributes were removed.
    let ids: Vec<_> = document
        .tree
        .root()
        .descendants()
        .map(|node| node.id())
        .collect();
    for id in ids {
        let mut node = document.tree.get_mut(id).unwrap();
        if let Node::Element(element) = node.value() {
            let data = (element.name() == "img")
                .then(|| element.attr(DATA_SLOT))
                .flatten()
                .and_then(|value| value.parse::<usize>().ok())
                .and_then(|index| data_images.get(index))
                .cloned();
            element
                .attrs
                .retain(|(name, _)| name.local.as_ref() != DATA_SLOT);
            if let Some(data) = data {
                set_attr(element, "src", &data);
            }
        }
    }
    Sanitized {
        html: document.root_element().inner_html(),
        links,
        remote_images_blocked: blocked,
    }
}

fn set_attr(element: &mut scraper::node::Element, name: &str, value: &str) {
    element.attrs.retain(|(key, _)| key.local.as_ref() != name);
    element
        .attrs
        .push((QualName::new(None, "".into(), name.into()), value.into()));
}

fn srcset_remote_count(value: &str) -> u32 {
    let mut remaining = value;
    let mut count = 0u32;
    while !remaining.is_empty() {
        remaining = remaining.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        let end = remaining
            .find(char::is_whitespace)
            .unwrap_or(remaining.len());
        let candidate = &remaining[..end];
        remaining = &remaining[end..];
        if is_remote(candidate.trim_end_matches(',')) {
            count = count.saturating_add(1);
        }
        if !candidate.ends_with(',') {
            remaining = remaining.split_once(',').map_or("", |(_, tail)| tail);
        }
    }
    count
}

/// Flatten sanitized HTML to readable text: block elements and `<br>` become
/// line breaks, list items get a `- ` prefix (indented two spaces per nesting
/// level), table cells are separated by a space, `<pre>` keeps its line breaks,
/// and every other run of whitespace collapses to one space. Lines are trimmed
/// and blank-line runs shrink to a single blank line. Style, script, head and
/// title content is not text of the message.
pub(crate) fn plain_text(html: &str) -> String {
    enum Visit<'a> {
        Enter(ego_tree::NodeRef<'a, Node>),
        Exit(&'a str),
    }

    let document = Html::parse_fragment(html);
    let mut out = TextOut::default();
    let mut stack = vec![Visit::Enter(document.tree.root())];
    while let Some(visit) = stack.pop() {
        match visit {
            Visit::Enter(node) => match node.value() {
                Node::Text(text) => out.text(text.text.as_ref()),
                Node::Element(element) => {
                    let name = element.name();
                    if matches!(name, "style" | "script" | "head" | "title" | "template") {
                        continue;
                    }
                    out.enter(name);
                    stack.push(Visit::Exit(name));
                    let children: Vec<_> = node.children().collect();
                    stack.extend(children.into_iter().rev().map(Visit::Enter));
                }
                _ => {
                    let children: Vec<_> = node.children().collect();
                    stack.extend(children.into_iter().rev().map(Visit::Enter));
                }
            },
            Visit::Exit(name) => out.exit(name),
        }
    }
    out.finish()
}

#[derive(Default)]
struct TextOut {
    buf: String,
    /// Line breaks owed before the next text (1 = new line, 2 = blank line).
    pending: u8,
    /// A collapsed inline space is owed before the next word.
    space: bool,
    prefix: Option<String>,
    /// Breaks owed when the current list item opened; nested blocks cannot add more.
    prefix_cap: u8,
    list_depth: usize,
    pre_depth: usize,
}

impl TextOut {
    fn breaks(&mut self, count: u8) {
        self.pending = self.pending.max(count);
        self.space = false;
    }

    fn enter(&mut self, name: &str) {
        match name {
            "br" => {
                self.pending = (self.pending + 1).min(2);
                self.space = false;
            }
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "hr" => self.breaks(2),
            "pre" => {
                self.breaks(2);
                self.pre_depth += 1;
            }
            "ul" | "ol" | "menu" => {
                self.breaks(1);
                self.list_depth += 1;
            }
            "li" => {
                self.breaks(1);
                self.prefix_cap = self.pending;
                self.prefix = Some(format!(
                    "{}- ",
                    "  ".repeat(self.list_depth.saturating_sub(1))
                ));
            }
            "td" | "th" => self.space = true,
            "div" | "tr" | "table" | "section" | "article" | "header" | "footer" | "nav"
            | "aside" | "main" | "address" | "figure" | "figcaption" | "dl" | "dt" | "dd"
            | "fieldset" | "form" | "details" | "summary" | "caption" | "thead" | "tbody"
            | "tfoot" | "center" => self.breaks(1),
            _ => {}
        }
    }

    fn exit(&mut self, name: &str) {
        match name {
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" => self.breaks(2),
            "pre" => {
                self.pre_depth = self.pre_depth.saturating_sub(1);
                self.breaks(2);
            }
            "ul" | "ol" | "menu" => {
                self.list_depth = self.list_depth.saturating_sub(1);
                self.breaks(1);
            }
            "td" | "th" => self.space = true,
            "li" | "div" | "tr" | "table" | "section" | "article" | "header" | "footer" | "nav"
            | "aside" | "main" | "address" | "figure" | "figcaption" | "dl" | "dt" | "dd"
            | "fieldset" | "form" | "details" | "summary" | "caption" | "thead" | "tbody"
            | "tfoot" | "center" => self.breaks(1),
            _ => {}
        }
    }

    /// Write owed breaks, list prefix and inline space ahead of visible text.
    fn start_text(&mut self) {
        if self.prefix.is_some() {
            self.pending = self.pending.min(self.prefix_cap);
        }
        if !self.buf.is_empty() {
            for _ in 0..self.pending {
                self.buf.push('\n');
            }
        }
        let line_start = self.buf.is_empty() || self.buf.ends_with('\n');
        self.pending = 0;
        if let Some(prefix) = self.prefix.take() {
            self.buf.push_str(&prefix);
        } else if self.space && !line_start {
            self.buf.push(' ');
        }
        self.space = false;
    }

    fn text(&mut self, text: &str) {
        if self.pre_depth > 0 {
            if text.is_empty() {
                return;
            }
            self.start_text();
            let mut lines = text.split('\n').peekable();
            while let Some(line) = lines.next() {
                self.buf.push_str(line.trim_end_matches('\r'));
                if lines.peek().is_some() {
                    self.buf.push('\n');
                }
            }
            return;
        }
        if text.starts_with(char::is_whitespace) {
            self.space = true;
        }
        for (index, word) in text.split_whitespace().enumerate() {
            if index > 0 {
                self.space = true;
            }
            self.start_text();
            self.buf.push_str(word);
        }
        if text.ends_with(char::is_whitespace) {
            self.space = true;
        }
    }

    fn finish(self) -> String {
        let mut result = String::with_capacity(self.buf.len());
        let mut blank = false;
        for line in self.buf.split('\n') {
            let line = line.trim_end();
            if line.is_empty() {
                blank = !result.is_empty();
                continue;
            }
            if !result.is_empty() {
                result.push('\n');
                if blank {
                    result.push('\n');
                }
            }
            blank = false;
            result.push_str(line);
        }
        result
    }
}
