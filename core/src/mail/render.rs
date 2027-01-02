//! Pure MIME decoding and HTML preparation. This module never fetches resources.
//!
//! The parser can materialize the complete (at most 100 MiB) MIME message and
//! decoded parts before we retain 20 MiB of each body representation. The latter
//! is a retained-content limit, not a process-memory limit. HTML parsing likewise
//! has an input-byte budget rather than a claimed parser node-allocation limit.
use std::{borrow::Cow, fmt};

use mail_parser::{Encoding, Message, MessageParser, MessagePart, MimeHeaders, PartType};

mod blocked_image;
mod css;
mod html;
mod image_layout;
mod images;
mod oversized_image;
mod plain;
mod quotes;

pub(crate) use html::is_html_document;
pub(crate) use html::plain_text as html_plain_text;
pub(crate) use html::sanitize as sanitize_document;
pub(crate) use plain::to_html as plain_to_html;
pub use quotes::{fold_quotes, fold_quotes_for_unwrap, unwrap_folded_quotes};

pub use html::{
    ResourceBinding, bind_numbered_resources, bind_resources, bind_resources_with_prefix,
    data_image_at, is_allowed_link, prepare_autosize_html, remote_images,
};
pub(crate) use html::{bind_for_model, bind_print_resources, bind_print_resources_with_prefix};

/// Compute the CSP `'sha256-...'` source expression for a static host script.
pub fn csp_sha256_hash(script: &str) -> String {
    use base64::Engine;
    use sha2::Digest;
    let digest = sha2::Sha256::digest(script.as_bytes());
    format!(
        "'sha256-{}'",
        base64::engine::general_purpose::STANDARD.encode(digest)
    )
}
pub use image_layout::RemoteImageRole;
pub(crate) use image_layout::{RemoteImageSlot, remote_image_slots};
pub use images::{
    DecodedRgbaImage, InlineImage, MAX_REMOTE_IMAGE_OUTPUT_BYTES, OversizedReason,
    decode_remote_raster, decode_rgba, validate as validate_image, validate_upload,
};
pub(crate) use images::{
    RemoteDecodeError, decode_remote_image, sniff_attachment_image_mime, sniff_upload_image_mime,
    validate_cached_image,
};
pub use oversized_image::{EmbeddedImage, OriginalImage};
pub(crate) use oversized_image::{
    explain_oversized_images, has_embedded_images, oversized_original,
};

pub const SANITIZER_VERSION: u32 = 11;
pub const MAX_MESSAGE_BYTES: usize = 100 * 1024 * 1024;
pub const MAX_BODY_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_MIME_DEPTH: usize = 30;
pub const MAX_INLINE_IMAGE_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_DATA_IMAGE_URL_BYTES: usize = 4 * 1024 * 1024;
/// Upper bound on the size estimate a deferred attachment stub may carry. The
/// estimate comes from `BODYSTRUCTURE` octets through a synthetic header, so a
/// message could claim any value; it sits well above the whole-message bound
/// because the stub exists precisely for attachments that cannot be downloaded
/// whole.
pub const MAX_DEFERRED_ATTACHMENT_ESTIMATE: u64 = 16 * 1024 * 1024 * 1024;
/// Upper bound on the wire bytes read for one streamed deferred attachment
/// section. Accommodates a 16 GiB decoded attachment in Base64 with MIME CRLF
/// line breaks while bounding disk writes against an unbounded server literal.
pub const MAX_STREAMED_ATTACHMENT_SECTION_BYTES: u64 = 22 * 1024 * 1024 * 1024;
/// Upper bound for one on-demand deferred attachment section. It sits above
/// the whole-message bound because a deferred stub exists precisely for
/// attachments that cannot be downloaded together with the whole message.
pub const MAX_ATTACHMENT_SECTION_BYTES: usize = 256 * 1024 * 1024;

/// Deliberately no Debug/Serialize: message contents are not diagnostics or IPC.
#[derive(Clone, PartialEq, Eq)]
pub struct Rendered {
    pub plain_text: Option<String>,
    /// Only this renderer creates the structural resource attributes in this
    /// document. The host must call `bind_resources` before serving it.
    pub sanitized_html: Option<String>,
    pub links: Vec<String>,
    pub remote_images_blocked: u32,
    pub truncated: bool,
    pub parts: Vec<RenderedPart>,
    /// Sanitized `List-Unsubscribe` header extracted from raw MIME, if valid.
    pub list_unsubscribe: Option<String>,
    /// Verified RFC 8058 One-Click capability from `List-Unsubscribe-Post` + `https://:443`.
    pub list_unsubscribe_post: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct RenderedPart {
    /// Stable pre-order entity index, including containers and nested messages.
    pub part_index: usize,
    pub content_id: Option<String>,
    pub filename: Option<String>,
    pub mime_type: String,
    pub size: u64,
    pub is_inline: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderError {
    TooLarge,
    Protocol,
    InvalidImage,
    MissingPart,
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "message exceeds the supported size",
            Self::Protocol => "message structure cannot be processed",
            Self::InvalidImage => "image cannot be provided",
            Self::MissingPart => "attachment is not part of this message",
        })
    }
}

impl std::error::Error for RenderError {}

/// Parse real MIME body types, preserving only passive HTML and resource slots.
/// `message_id` identifies the owner's scope; actual URL authority and document
/// tokens belong to the host, and never come from the message itself.
pub fn render(raw: &[u8], message_id: &str) -> Result<Rendered, RenderError> {
    render_stored(raw, message_id, false)
}

pub(crate) fn render_stored(
    raw: &[u8],
    message_id: &str,
    allow_deferred_stubs: bool,
) -> Result<Rendered, RenderError> {
    if message_id.is_empty() {
        return Err(RenderError::Protocol);
    }
    let message = parse_with_repair(raw, !allow_deferred_stubs)?;
    let entities = entities(&message)?;
    let mut truncated = false;
    let mut plain_text = collect_body(&message, false, &mut truncated);
    // Some senders put a complete HTML document into the text/plain part, so
    // that "plain text" is markup with no readable text of its own.
    let plain_is_document = plain_text.as_deref().is_some_and(html::is_html_document);
    let mut raw_html = collect_body(&message, true, &mut truncated);
    if raw_html.is_none()
        && let Some(text) = plain_text.as_deref().filter(|text| !text.trim().is_empty())
    {
        raw_html = Some(if plain_is_document {
            text.to_owned()
        } else {
            plain::to_html(text)
        });
    }
    let mut links = Vec::new();
    let mut remote_images_blocked = 0;
    let sanitized_html = raw_html.map(|body| {
        // A document nested verbatim inside a `<pre>` (verification-code and
        // notification templates often do this) reads as preformatted source;
        // unwrap it so the real layout applies.
        let body = html::unwrap_pre_wrapped_document(&body);
        let sanitized = html::sanitize(&body);
        links = sanitized.links;
        remote_images_blocked = sanitized.remote_images_blocked;
        // Derive the readable text from the rendered document when there is no
        // plain part (or only a whitespace stub), and when the plain part only
        // carried HTML source.
        if plain_text
            .as_deref()
            .is_none_or(|text| text.trim().is_empty())
            || plain_is_document
        {
            let text = html::plain_text(&sanitized.html);
            plain_text = Some(truncate(text, &mut truncated));
        }
        sanitized.html
    });
    let mut references = Vec::new();
    let mut parts = Vec::new();
    for entity in entities {
        if entity.is_body || matches!(entity.part.body, PartType::Multipart(_)) {
            continue;
        }
        let content_id = entity.part.content_id().map(normalize_cid);
        let bytes = entity_bytes(&entity);
        let mime_type = entity_mime_type(&entity, &bytes);
        let filename = part_filename(entity.part, &mime_type);
        references.push(html::PartReference {
            part_index: entity.index,
            content_id: content_id.clone(),
            filename: filename.clone(),
            content_location: entity.part.content_location().map(str::to_owned),
        });
        let mut size = bytes.len() as u64;
        if allow_deferred_stubs
            && bytes.is_empty()
            && entity
                .part
                .content_disposition()
                .is_some_and(|value| value.ctype().eq_ignore_ascii_case("attachment"))
            && let Some(estimate) = entity
                .part
                .headers()
                .iter()
                .rfind(|header| {
                    header
                        .name()
                        .eq_ignore_ascii_case("X-MailX-Deferred-Attachment")
                })
                .and_then(|header| header.value().as_text())
                .and_then(|value| value.trim().parse::<u64>().ok())
                .filter(|size| *size <= MAX_DEFERRED_ATTACHMENT_ESTIMATE)
        {
            size = estimate;
        }
        parts.push(RenderedPart {
            part_index: entity.index,
            content_id,
            filename,
            mime_type,
            size,
            is_inline: is_inline(entity.part),
        });
    }
    // Some senders reference a related part by its file name or Content-Location
    // instead of a `cid:` URL. Those references can only be resolved here, where
    // the MIME tree is available; the result is an ordinary part slot.
    let sanitized_html =
        sanitized_html.map(|html| html::resolve_part_references(&html, &references));
    let (list_unsubscribe, list_unsubscribe_post) =
        crate::mail::unsubscribe::extract_unsubscribe_headers(&message);
    Ok(Rendered {
        plain_text,
        sanitized_html,
        links,
        remote_images_blocked,
        truncated,
        parts,
        list_unsubscribe,
        list_unsubscribe_post,
    })
}

/// Text of a message cut off somewhere in its body: the first text part, else
/// the sanitized HTML flattened to text, with whitespace collapsed. Empty when
/// the visible text is empty. The cut may fall inside any encoded section.
pub fn partial_text(raw: &[u8]) -> Result<String, RenderError> {
    match parse(raw) {
        Ok(message) => {
            let text = extract_partial_text(&message, false);
            drop_nested_messages(message);
            Ok(text)
        }
        Err(RenderError::Protocol) => partial_text_from_truncated(raw),
        Err(error) => Err(error),
    }
}

fn partial_text_from_truncated(raw: &[u8]) -> Result<String, RenderError> {
    if raw.len() > MAX_MESSAGE_BYTES {
        return Err(RenderError::TooLarge);
    }
    let message = MessageParser::default()
        .parse(raw)
        .ok_or(RenderError::Protocol)?;
    if !tree_depth_within_limit(&message, 0, 1) {
        drop_nested_messages(message);
        return Err(RenderError::Protocol);
    }
    let text = extract_partial_text(&message, true);
    drop_nested_messages(message);
    if text.is_empty() {
        Err(RenderError::Protocol)
    } else {
        Ok(text)
    }
}

fn tree_depth_within_limit(message: &Message<'_>, id: u32, depth: usize) -> bool {
    if depth > MAX_MIME_DEPTH {
        return false;
    }
    let Some(part) = message.parts.get(id as usize) else {
        return false;
    };
    match &part.body {
        PartType::Multipart(children) => children
            .iter()
            .all(|&child| tree_depth_within_limit(message, child, depth + 1)),
        PartType::Message(nested) => tree_depth_within_limit(nested, 0, depth + 1),
        _ => true,
    }
}

fn extract_partial_text(message: &Message<'_>, skip_encoding_problems: bool) -> String {
    let mut truncated = false;
    let plain = collect_body_filtered(message, false, &mut truncated, skip_encoding_problems);
    let plain_is_document = plain.as_deref().is_some_and(html::is_html_document);
    let html_body = collect_body_filtered(message, true, &mut truncated, skip_encoding_problems)
        .or_else(|| plain_is_document.then(|| plain.clone()).flatten());
    let text = match plain {
        Some(text) if !plain_is_document && !text.trim().is_empty() => text,
        _ => html_body
            .map(|body| {
                let body = html::unwrap_pre_wrapped_document(&body);
                html::plain_text(&html::sanitize(&body).html)
            })
            .unwrap_or_default(),
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A deferred attachment stub inside a cached partial body: where the raw
/// part lives on the IMAP server and the MIME headers needed to decode it.
pub struct DeferredAttachment {
    /// The IMAP `BODY[...]` section path of the part, e.g. `1.2`.
    pub section: String,
    /// The decoded size estimate from the stub, used as a timeout hint.
    pub size: Option<u64>,
    /// `Content-*` headers of the stub, already terminated by a blank line.
    pub headers: Vec<u8>,
    /// The lower-cased `Content-Transfer-Encoding` the stub declared.
    pub encoding: Option<String>,
    /// A text part needs the MIME parser's charset conversion, so it keeps
    /// the buffered decode path instead of streaming.
    pub is_text: bool,
}

/// Decodes a deferred attachment's transferred bytes while they stream in.
///
/// Only payloads that need no MIME parsing stream: a text part keeps the
/// buffered path for its charset conversion, and quoted-printable stays
/// buffered as well. Base64 decodes incrementally with the same rules the
/// MIME parser applies (whitespace is skipped, `=` flushes, anything else is
/// a protocol error).
pub struct DeferredSectionDecoder {
    base64: Option<Base64State>,
}

struct Base64State {
    chunk: u32,
    count: u8,
    padded: bool,
}

impl DeferredSectionDecoder {
    /// `None` when this part must take the buffered decode path.
    pub fn for_deferred(deferred: &DeferredAttachment) -> Option<Self> {
        if deferred.is_text {
            return None;
        }
        match deferred
            .encoding
            .as_deref()
            .unwrap_or("7bit")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "base64" => Some(Self {
                base64: Some(Base64State {
                    chunk: 0,
                    count: 0,
                    padded: false,
                }),
            }),
            "7bit" | "8bit" | "binary" => Some(Self { base64: None }),
            _ => None,
        }
    }

    /// Decodes one chunk into `out` (clearing `out` first).
    pub fn decode_chunk(&mut self, bytes: &[u8], out: &mut Vec<u8>) -> Result<(), crate::AppError> {
        out.clear();
        let Some(state) = self.base64.as_mut() else {
            out.extend_from_slice(bytes);
            return Ok(());
        };
        out.reserve(bytes.len() / 4 * 3 + 3);
        for &byte in bytes {
            if let Some(value) = base64_value(byte) {
                if state.padded {
                    return Err(crate::AppError::new(crate::ErrorCode::Protocol));
                }
                state.chunk = (state.chunk << 6) | u32::from(value);
                state.count = (state.count + 1) & 3;
                if state.count == 0 {
                    out.extend_from_slice(&state.chunk.to_be_bytes()[1..]);
                }
            } else if byte == b'=' {
                state.padded = true;
                flush_base64(state, out);
            } else if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
            } else {
                return Err(crate::AppError::new(crate::ErrorCode::Protocol));
            }
        }
        Ok(())
    }

    /// Flushes any final incomplete Base64 group into `out` (clearing `out` first).
    pub fn finish_into(&mut self, out: &mut Vec<u8>) {
        out.clear();
        if let Some(state) = self.base64.as_mut() {
            flush_base64(state, out);
        }
    }

    /// Decodes one chunk and hands whatever it completes to `sink`.
    #[cfg(test)]
    pub fn push(
        &mut self,
        bytes: &[u8],
        sink: &mut dyn FnMut(&[u8]) -> Result<(), crate::AppError>,
    ) -> Result<(), crate::AppError> {
        if self.base64.is_none() {
            return sink(bytes);
        }
        let mut out = Vec::new();
        self.decode_chunk(bytes, &mut out)?;
        if out.is_empty() { Ok(()) } else { sink(&out) }
    }

    /// Flushes a final incomplete group and ends the stream.
    #[cfg(test)]
    pub fn finish(
        mut self,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), crate::AppError>,
    ) -> Result<(), crate::AppError> {
        let mut out = Vec::new();
        self.finish_into(&mut out);
        if !out.is_empty() {
            sink(&out)?;
        }
        Ok(())
    }
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn flush_base64(state: &mut Base64State, out: &mut Vec<u8>) {
    match state.count {
        2 => out.push((state.chunk >> 4) as u8),
        3 => out.extend_from_slice(&[(state.chunk >> 10) as u8, (state.chunk >> 2) as u8]),
        _ => {}
    }
    state.count = 0;
}

/// Returns `true` when `part_index` is a listed deferred attachment stub
/// (empty payload carrying `X-MailX-Deferred-Attachment`), whether or not it
/// also carries `X-MailX-Section`.
pub fn is_deferred_attachment_stub(raw: &[u8], part_index: usize) -> bool {
    let Ok(message) = parse_with_repair(raw, false) else {
        return false;
    };
    let Ok(entities) = entities(&message) else {
        return false;
    };
    entities
        .into_iter()
        .find(|entity| entity.index == part_index)
        .is_some_and(|entity| listed_attachment(&entity) && entity_has_deferred_stub(&entity))
}

fn has_deferred_attachment_header(part: &MessagePart<'_>) -> bool {
    part.headers()
        .iter()
        .rfind(|header| {
            header
                .name()
                .eq_ignore_ascii_case("X-MailX-Deferred-Attachment")
        })
        .is_some()
}

fn entity_has_deferred_stub(entity: &Entity<'_>) -> bool {
    has_deferred_attachment_header(entity.part)
        && (entity.part.offset_body == entity.part.offset_end || entity_bytes(entity).is_empty())
}

/// Reads the deferred stub of one listed attachment, when the cached body is a
/// partial plan and the part's bytes have not been downloaded yet.
pub fn deferred_attachment(raw: &[u8], part_index: usize) -> Option<DeferredAttachment> {
    let message = parse_with_repair(raw, false).ok()?;
    let entities = entities(&message).ok()?;
    let entity = entities
        .into_iter()
        .find(|entity| entity.index == part_index)?;
    if !listed_attachment(&entity) {
        return None;
    }
    deferred_attachment_of(&entity)
}

fn deferred_attachment_of(entity: &Entity<'_>) -> Option<DeferredAttachment> {
    if !entity_has_deferred_stub(entity) {
        return None;
    }
    let header = |name: &str| -> Option<&str> {
        entity
            .part
            .headers()
            .iter()
            .rfind(|header| header.name().eq_ignore_ascii_case(name))
            .and_then(|header| header.value().as_text())
    };
    let section = header("X-MailX-Section").map(str::trim)?;
    if section.is_empty()
        || !section
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return None;
    }
    let size = header("X-MailX-Deferred-Attachment")
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|size| *size <= MAX_DEFERRED_ATTACHMENT_ESTIMATE);
    let encoding = entity
        .part
        .content_transfer_encoding()
        .map(|value| value.trim().to_ascii_lowercase());
    let is_text = needs_charset_conversion_hint(entity.part);
    // The section fetch returns only the part's body, so the MIME headers that
    // describe its encoding travel with the stub. mail-parser keeps Content-Type
    // structured, so it is written back out here.
    let mut headers = Vec::new();
    if let Some(content_type) = entity.part.content_type() {
        let mut line = format!(
            "Content-Type: {}/{}",
            content_type.ctype(),
            content_type.subtype().unwrap_or("octet-stream")
        );
        if let Some(attributes) = content_type.attributes() {
            for attribute in attributes {
                let value = attribute
                    .value
                    .replace(['\r', '\n'], " ")
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"");
                line.push_str(&format!("; {}=\"{value}\"", attribute.name));
            }
        }
        line.push_str("\r\n");
        headers.extend_from_slice(line.as_bytes());
    }
    if let Some(disposition) = entity.part.content_disposition() {
        let mut line = format!("Content-Disposition: {}", disposition.ctype());
        if let Some(attributes) = disposition.attributes() {
            for attribute in attributes {
                let value = attribute
                    .value
                    .replace(['\r', '\n'], " ")
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"");
                line.push_str(&format!("; {}=\"{value}\"", attribute.name));
            }
        }
        line.push_str("\r\n");
        headers.extend_from_slice(line.as_bytes());
    }
    if let Some(encoding) = entity.part.content_transfer_encoding() {
        headers.extend_from_slice(format!("Content-Transfer-Encoding: {encoding}\r\n").as_bytes());
    }
    headers.extend_from_slice(b"\r\n");
    Some(DeferredAttachment {
        section: section.to_owned(),
        size,
        headers,
        encoding,
        is_text,
    })
}

/// Decodes one fetched MIME section with the stub's MIME headers: the same
/// transfer-decoded payload a complete body would have yielded for that part.
pub fn decode_deferred_attachment(
    deferred: &DeferredAttachment,
    encoded: &[u8],
) -> Result<Vec<u8>, RenderError> {
    let total = deferred.headers.len().saturating_add(encoded.len());
    if total > MAX_ATTACHMENT_SECTION_BYTES {
        return Err(RenderError::TooLarge);
    }
    let mut raw = Vec::with_capacity(total);
    raw.extend_from_slice(&deferred.headers);
    raw.extend_from_slice(encoded);
    let message = MessageParser::default()
        .parse(&raw)
        .ok_or(RenderError::Protocol)?;
    let entities = entities(&message)?;
    let entity = entities
        .into_iter()
        .next()
        .ok_or(RenderError::MissingPart)?;
    if !deferred.is_text {
        return Ok(raw_transfer_decoded_bytes(&entity)
            .unwrap_or_else(|| entity_bytes(&entity))
            .into_owned());
    }
    Ok(entity_bytes(&entity).into_owned())
}

/// A single-line list excerpt, counted in Unicode scalar values rather than
/// UTF-8 bytes. Body text can span lines; the excerpt never does.
pub fn preview(text: Option<&str>) -> String {
    let mut out = String::new();
    let mut count = 0;
    for word in text.unwrap_or_default().split_whitespace() {
        if count > 0 {
            out.push(' ');
            count += 1;
        }
        for c in word.chars() {
            if count == 200 {
                return out;
            }
            out.push(c);
            count += 1;
        }
    }
    out
}

/// Re-read one inline entity from its owning raw MIME. The reference may point
/// at a part a sender labelled as an attachment, and Content-IDs are compared
/// case-insensitively: providers disagree on both. A duplicate Content-ID always
/// resolves to the first such entity in pre-order; another index with that CID is
/// refused rather than letting callers select a different payload.
pub fn inline_image(
    raw: &[u8],
    part_index: usize,
    content_id: &str,
) -> Result<InlineImage, RenderError> {
    let message = parse(raw)?;
    let entities = entities(&message)?;
    let cid = normalize_cid(content_id);
    let entity = entities
        .into_iter()
        .find(|entity| {
            is_referable(entity)
                && entity
                    .part
                    .content_id()
                    .map(normalize_cid)
                    .is_some_and(|value| value.eq_ignore_ascii_case(&cid))
        })
        .filter(|entity| entity.index == part_index)
        .ok_or(RenderError::InvalidImage)?;
    let bytes = entity_bytes(&entity);
    images::validate(&bytes, &entity_mime_type(&entity, &bytes))
}

/// Re-read one referenced part by its stable index. Used when a message points
/// at a related part by file name or Content-Location, so no Content-ID exists to
/// name it. The bytes still have to validate as an image; anything else is refused.
pub(crate) fn inline_image_at(raw: &[u8], part_index: usize) -> Result<InlineImage, RenderError> {
    let message = parse(raw)?;
    let entities = entities(&message)?;
    let entity = entities
        .into_iter()
        .filter(is_referable)
        .find(|entity| entity.index == part_index)
        .ok_or(RenderError::InvalidImage)?;
    let bytes = entity_bytes(&entity);
    images::validate(&bytes, &entity_mime_type(&entity, &bytes))
}

/// The decoded bytes of one listed attachment (see `RenderedPart::is_inline`).
pub struct AttachmentContent {
    pub bytes: Vec<u8>,
}

/// Decoded bytes and freshly derived metadata of one listed attachment.
pub(crate) struct AttachmentContentWithMeta {
    pub bytes: Vec<u8>,
    pub file_name: Option<String>,
    pub mime_type: String,
}

/// Re-reads one attachment from its raw message. The index must name a part the
/// message lists as an attachment: not a body, container or inline resource.
/// Explicit `text/*` parts with a declared non-UTF-8 charset and non-binary
/// payload come back as UTF-8 when conversion is lossless; every other part
/// (including untyped parts, binary payloads, and UTF-8/unlabelled text parts)
/// returns its exact transfer-decoded bytes.
pub fn attachment_content(raw: &[u8], part_index: usize) -> Result<AttachmentContent, RenderError> {
    attachment_content_with_meta(raw, part_index).map(|content| AttachmentContent {
        bytes: content.bytes,
    })
}

pub(crate) fn attachment_content_with_meta(
    raw: &[u8],
    part_index: usize,
) -> Result<AttachmentContentWithMeta, RenderError> {
    let message = parse(raw)?;
    let entities = entities(&message)?;
    let entity = entities
        .into_iter()
        .find(|entity| entity.index == part_index)
        // An inline image is exportable too: a caller that saw its id in the
        // message's parts can save it like any other file.
        .filter(|entity| listed_attachment(entity) || (!entity.is_body && is_inline(entity.part)))
        .ok_or(RenderError::MissingPart)?;
    let bytes = entity_bytes(&entity).into_owned();
    let mime_type = entity_mime_type(&entity, &bytes);
    let file_name = part_filename(entity.part, &mime_type);
    Ok(AttachmentContentWithMeta {
        bytes,
        file_name,
        mime_type,
    })
}

/// One inline resource of a message: the bytes a `cid:` reference points at,
/// with the Content-ID as `render` normalizes it.
pub struct DecodedInline {
    pub content_id: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// Every inline resource of a message, in pre-order, for a forward that carries
/// the images over (sending.md 16.11.11).
pub fn inline_contents(raw: &[u8]) -> Result<Vec<DecodedInline>, RenderError> {
    let message = parse(raw)?;
    Ok(entities(&message)?
        .into_iter()
        .filter(|entity| !entity.is_body && is_inline(entity.part))
        .filter_map(|entity| {
            let content_id = entity.part.content_id().map(normalize_cid)?;
            (!content_id.is_empty()).then(|| {
                let bytes = entity_bytes(&entity).into_owned();
                let mime_type = entity_mime_type(&entity, &bytes);
                DecodedInline {
                    content_id,
                    mime_type,
                    bytes,
                }
            })
        })
        .collect())
}

/// The parts a body can point at, whatever the sender labelled them.
fn is_referable(entity: &Entity<'_>) -> bool {
    !entity.is_body && !matches!(entity.part.body, PartType::Multipart(_))
}

/// The parts `render` lists as attachments: not a body, inline resource or container.
fn listed_attachment(entity: &Entity<'_>) -> bool {
    !entity.is_body
        && !is_inline(entity.part)
        && !matches!(entity.part.body, PartType::Multipart(_))
}

/// One attachment decoded from a message: the same parts
/// [`attachment_content`] accepts, read without an index.
pub struct DecodedAttachment {
    pub file_name: Option<String>,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// One listed attachment of a message: its decoded bytes and, for a deferred
/// stub in a partial body, where the bytes still live on the server.
pub struct ListedAttachment {
    pub part_index: usize,
    pub file_name: Option<String>,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    /// `Some` when the cached body is a partial plan and this part was not
    /// downloaded with it and carries an `X-MailX-Section` path; `bytes` is empty then.
    pub deferred: Option<DeferredAttachment>,
    /// `true` whenever the part is a deferred stub (`X-MailX-Deferred-Attachment`
    /// with empty payload), even if an older cached partial body lacks `X-MailX-Section`.
    pub is_deferred_stub: bool,
}

/// Every listed attachment of a message, in one parse, with the part index and
/// deferred stub information of each. Inline resources and the body are left
/// out, exactly as `render` lists a message's attachments.
pub fn listed_attachments(raw: &[u8]) -> Result<Vec<ListedAttachment>, RenderError> {
    let message = parse(raw)?;
    Ok(entities(&message)?
        .into_iter()
        .filter(listed_attachment)
        .map(|entity| {
            let bytes = entity_bytes(&entity).into_owned();
            let mime_type = entity_mime_type(&entity, &bytes);
            let is_deferred_stub = bytes.is_empty() && has_deferred_attachment_header(entity.part);
            ListedAttachment {
                part_index: entity.index,
                file_name: part_filename(entity.part, &mime_type),
                mime_type,
                bytes,
                deferred: is_deferred_stub
                    .then(|| deferred_attachment_of(&entity))
                    .flatten(),
                is_deferred_stub,
            }
        })
        .collect())
}

/// Every listed attachment of a message, in one parse, for a caller that wants
/// them all (a forward carries them over). Inline resources and the body are
/// left out, exactly as `render` lists a message's attachments.
pub fn attachment_contents(raw: &[u8]) -> Result<Vec<DecodedAttachment>, RenderError> {
    Ok(listed_attachments(raw)?
        .into_iter()
        .map(|attachment| DecodedAttachment {
            file_name: attachment.file_name,
            mime_type: attachment.mime_type,
            bytes: attachment.bytes,
        })
        .collect())
}

fn part_filename(part: &mail_parser::MessagePart<'_>, mime_type: &str) -> Option<String> {
    part.attachment_name()
        .map(|name| crate::mail::filename::repair_attachment_name(name, mime_type))
}

pub(crate) fn parse(raw: &[u8]) -> Result<Message<'_>, RenderError> {
    parse_with_repair(raw, true)
}

fn drop_nested_messages(message: Message<'_>) {
    // mail-parser uses a stack for unencoded nested message/rfc822 parts.
    // Do not recursively drop an adversarially deep tree on rejection.
    let mut pending = vec![message];
    while let Some(mut message) = pending.pop() {
        for part in message.parts.drain(..) {
            if let PartType::Message(nested) = part.body {
                pending.push(nested);
            }
        }
    }
}

/// Checks whether `body` contains at least one opening `--<boundary>` delimiter
/// line and whether a closing `--<boundary>--` delimiter line already exists.
fn multipart_boundary_presence(body: &[u8], boundary: &[u8]) -> (bool, bool) {
    let mut has_opening = false;
    let mut has_closing = false;
    for line in body.split(|&byte| byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(after_dashes) = line.strip_prefix(b"--") else {
            continue;
        };
        let Some(rest) = after_dashes.strip_prefix(boundary) else {
            continue;
        };
        if let Some(after_close) = rest.strip_prefix(b"--") {
            if after_close
                .iter()
                .all(|&byte| byte == b' ' || byte == b'\t')
            {
                has_closing = true;
            }
        } else if rest.iter().all(|&byte| byte == b' ' || byte == b'\t') {
            has_opening = true;
        }
    }
    (has_opening, has_closing)
}

/// Collects unclosed `multipart/*` boundaries from the root message tree (depth
/// bounded by `MAX_MIME_DEPTH`) when at least one opening `--<boundary>` line
/// exists in the body but the closing `--<boundary>--` delimiter is missing.
fn repair_unclosed_multipart(raw: &[u8], message: &Message<'_>) -> Option<Vec<u8>> {
    if !message.parts.iter().any(|part| part.is_encoding_problem) {
        return None;
    }
    let mut unclosed: Vec<&[u8]> = Vec::new();
    let mut stack: Vec<(u32, usize)> = vec![(0, 1)];
    while let Some((id, depth)) = stack.pop() {
        if depth > MAX_MIME_DEPTH || unclosed.len() >= MAX_MIME_DEPTH {
            return None;
        }
        let part = message.parts.get(id as usize)?;
        if let PartType::Multipart(children) = &part.body {
            // Only a multipart container that still reaches EOF can be repaired
            // by appending closing delimiters at EOF; skip already-closed
            // earlier siblings so wide trees never cause quadratic scans.
            if part.offset_end != 0 && (part.offset_end as usize) < raw.len() {
                continue;
            }
            if mime_type(part).starts_with("multipart/")
                && let Some(boundary) = part
                    .content_type()
                    .and_then(|ct| ct.attribute("boundary"))
                    .map(str::as_bytes)
                && !boundary.is_empty()
                && boundary.len() <= 128
                && !boundary.iter().any(|&b| b == b'\r' || b == b'\n')
                && boundary.iter().any(|&b| b != b' ' && b != b'\t')
                && let Some(body) = raw.get(part.offset_body as usize..)
            {
                let (has_opening, has_closing) = multipart_boundary_presence(body, boundary);
                if has_opening && !has_closing && !unclosed.contains(&boundary) {
                    unclosed.push(boundary);
                }
            }
            for &child in children.iter().rev() {
                stack.push((child, depth + 1));
            }
        }
    }
    if unclosed.is_empty() {
        return None;
    }
    let mut suffix = Vec::new();
    if !raw.ends_with(b"\n") {
        suffix.extend_from_slice(b"\r\n");
    }
    for boundary in unclosed.into_iter().rev() {
        suffix.extend_from_slice(b"--");
        suffix.extend_from_slice(boundary);
        suffix.extend_from_slice(b"--\r\n");
    }
    let total = raw.len().checked_add(suffix.len())?;
    if total > MAX_MESSAGE_BYTES {
        return None;
    }
    let mut repaired = Vec::with_capacity(total);
    repaired.extend_from_slice(raw);
    repaired.extend_from_slice(&suffix);
    Some(repaired)
}

fn parse_with_repair(raw: &[u8], allow_unclosed_repair: bool) -> Result<Message<'_>, RenderError> {
    if raw.len() > MAX_MESSAGE_BYTES {
        return Err(RenderError::TooLarge);
    }
    let message = MessageParser::default()
        .parse(raw)
        .ok_or(RenderError::Protocol)?;
    if let Err(error) = entities(&message) {
        let repaired = allow_unclosed_repair
            .then(|| repair_unclosed_multipart(raw, &message))
            .flatten();
        drop_nested_messages(message);
        if let Some(repaired) = repaired
            && let Some(reparsed) = MessageParser::default().parse(&repaired)
        {
            match entities(&reparsed) {
                Ok(_) => return Ok(reparsed.into_owned()),
                Err(_) => drop_nested_messages(reparsed),
            }
        }
        return Err(error);
    }
    Ok(message)
}

pub(super) struct Entity<'a> {
    pub(super) index: usize,
    pub(super) part: &'a MessagePart<'a>,
    pub(super) raw_message: &'a [u8],
    pub(super) is_body: bool,
}

fn entities<'a>(message: &'a Message<'a>) -> Result<Vec<Entity<'a>>, RenderError> {
    let mut out = Vec::new();
    visit(message, 0, 1, true, &mut out)?;
    Ok(out)
}

fn visit<'a>(
    message: &'a Message<'a>,
    id: u32,
    depth: usize,
    root_message: bool,
    out: &mut Vec<Entity<'a>>,
) -> Result<(), RenderError> {
    if depth > MAX_MIME_DEPTH {
        return Err(RenderError::Protocol);
    }
    let part = message
        .parts
        .get(id as usize)
        .ok_or(RenderError::Protocol)?;
    if part.is_encoding_problem {
        return Err(RenderError::Protocol);
    }
    let mime = mime_type(part);
    if (mime.starts_with("multipart/") && !matches!(part.body, PartType::Multipart(_)))
        || (matches!(mime.as_str(), "message/rfc822" | "message/global")
            && !matches!(part.body, PartType::Message(_)))
    {
        return Err(RenderError::Protocol);
    }
    out.push(Entity {
        index: out.len(),
        part,
        raw_message: message.raw_message.as_ref(),
        is_body: root_message
            && ((message.text_body.contains(&id) && matches!(part.body, PartType::Text(_)))
                || (message.html_body.contains(&id) && matches!(part.body, PartType::Html(_)))),
    });
    match &part.body {
        PartType::Multipart(children) => {
            if children.is_empty() {
                return Err(RenderError::Protocol);
            }
            for child in children {
                visit(message, *child, depth + 1, root_message, out)?;
            }
        }
        PartType::Message(nested) => visit(nested, 0, depth + 1, false, out)?,
        _ => {}
    }
    Ok(())
}

fn collect_body(message: &Message<'_>, html: bool, truncated: &mut bool) -> Option<String> {
    collect_body_filtered(message, html, truncated, false)
}

fn collect_body_filtered(
    message: &Message<'_>,
    html: bool,
    truncated: &mut bool,
    skip_encoding_problems: bool,
) -> Option<String> {
    let ids = if html {
        &message.html_body
    } else {
        &message.text_body
    };
    let mut result = None;
    for id in ids {
        let part = message.parts.get(*id as usize)?;
        if skip_encoding_problems {
            let mime = mime_type(part);
            if part.is_encoding_problem
                || mime.starts_with("multipart/")
                || matches!(mime.as_str(), "message/rfc822" | "message/global")
            {
                continue;
            }
        }
        // Do not call body_html/body_text: they synthesize the other format.
        let text = match &part.body {
            PartType::Html(value) if html => value.as_ref(),
            PartType::Text(value) if !html => value.as_ref(),
            _ => continue,
        };
        let joined = result.get_or_insert_with(String::new);
        if !joined.is_empty() && joined.len() < MAX_BODY_BYTES {
            joined.push('\n');
        }
        let available = MAX_BODY_BYTES.saturating_sub(joined.len());
        let mut end = text.len().min(available);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        joined.push_str(&text[..end]);
        *truncated |= end < text.len();
    }
    result
}

fn truncate(mut value: String, truncated: &mut bool) -> String {
    if value.len() > MAX_BODY_BYTES {
        let mut end = MAX_BODY_BYTES;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
        *truncated = true;
    }
    value
}

fn mime_type(part: &MessagePart<'_>) -> String {
    part.content_type()
        .map(|content_type| {
            format!(
                "{}/{}",
                content_type.ctype(),
                content_type.subtype().unwrap_or("octet-stream")
            )
            .to_ascii_lowercase()
        })
        .unwrap_or_else(|| match part.body {
            PartType::Text(_) => "text/plain".to_owned(),
            PartType::Html(_) => "text/html".to_owned(),
            _ => "application/octet-stream".to_owned(),
        })
}

fn normalize_cid(cid: &str) -> String {
    cid.trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .to_owned()
}

/// A part is an embedded resource only when the body can point at it: by a
/// `Content-ID` (`cid:`), or by `Content-Location`, which some senders use for
/// relative references. An `inline` label alone is not enough — clients also
/// label ordinary image attachments inline, and hiding those loses the file.
/// Such a part is listed as an attachment instead.
fn is_inline(part: &MessagePart<'_>) -> bool {
    if let Some(disposition) = part.content_disposition()
        && disposition.ctype().eq_ignore_ascii_case("attachment")
    {
        return false;
    }
    part.content_id()
        .is_some_and(|id| !normalize_cid(id).is_empty())
        || part
            .content_location()
            .is_some_and(|location| !location.trim().is_empty())
}

fn explicit_non_utf8_text_charset<'a>(part: &'a MessagePart<'a>) -> Option<&'a str> {
    let content_type = part.content_type()?;
    if !content_type.ctype().eq_ignore_ascii_case("text") {
        return None;
    }
    let charset = content_type.attribute("charset")?.trim();
    if charset.is_empty()
        || charset.eq_ignore_ascii_case("utf-8")
        || charset.eq_ignore_ascii_case("utf8")
        || charset.eq_ignore_ascii_case("utf_8")
    {
        return None;
    }
    Some(charset)
}

fn needs_charset_conversion_hint(part: &MessagePart<'_>) -> bool {
    explicit_non_utf8_text_charset(part).is_some()
        && !part
            .attachment_name()
            .is_some_and(has_known_binary_extension)
}

fn normalized_charset(charset: &str) -> String {
    charset
        .trim()
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' => (b + 32) as char,
            b'-' => '_',
            _ => b as char,
        })
        .collect()
}

fn is_wide_unicode_charset(charset: &str) -> bool {
    let normalized = normalized_charset(charset);
    normalized.starts_with("utf_16")
        || normalized.starts_with("utf16")
        || normalized.starts_with("csutf16")
        || normalized.starts_with("utf_32")
        || normalized.starts_with("utf32")
        || normalized.starts_with("ucs_2")
        || normalized.starts_with("ucs2")
        || normalized.starts_with("ucs_4")
        || normalized.starts_with("ucs4")
        || normalized.starts_with("csunicode")
        || normalized.starts_with("iso_10646_ucs")
        || matches!(normalized.as_str(), "unicodefffe" | "unicodefeff")
}

fn is_iso2022_charset(charset: &str) -> bool {
    let normalized = normalized_charset(charset);
    normalized.starts_with("iso_2022") || normalized.starts_with("csiso2022")
}

fn has_known_binary_extension(name: &str) -> bool {
    let repaired = crate::mail::filename::repair_attachment_name(name, "application/octet-stream");
    let last = repaired.rsplit(['/', '\\']).next().unwrap_or("");
    let trimmed = last.trim_end_matches([' ', '\t', '.']);
    let Some(dot) = trimmed.rfind('.') else {
        return false;
    };
    if dot == 0 || dot + 1 >= trimmed.len() {
        return false;
    }
    let ext = trimmed[dot + 1..].to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "pdf"
            | "ofd"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
            | "wps"
            | "et"
            | "dps"
            | "odt"
            | "ods"
            | "odp"
            | "pages"
            | "numbers"
            | "key"
            | "zip"
            | "rar"
            | "7z"
            | "gz"
            | "tgz"
            | "bz2"
            | "xz"
            | "tar"
            | "epub"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "avif"
            | "heic"
            | "heif"
            | "bmp"
            | "tif"
            | "tiff"
            | "ico"
            | "mp3"
            | "wav"
            | "m4a"
            | "flac"
            | "ogg"
            | "opus"
            | "aac"
            | "mp4"
            | "mov"
            | "avi"
            | "mkv"
            | "webm"
            | "exe"
            | "msi"
            | "dmg"
            | "pkg"
            | "deb"
            | "rpm"
            | "apk"
            | "bin"
            | "dat"
            | "iso"
            | "so"
            | "dll"
            | "dylib"
            | "wasm"
            | "db"
            | "sqlite"
            | "ttf"
            | "otf"
            | "woff"
            | "woff2"
            | "psd"
            | "ai"
    )
}

fn has_binary_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"%PDF-")
        || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xFF\xD8\xFF")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"PK\x05\x06")
        || bytes.starts_with(b"PK\x07\x08")
        || bytes.starts_with(b"Rar!\x1A\x07")
        || bytes.starts_with(b"7z\xBC\xAF\x27\x1C")
        || bytes.starts_with(b"\x1F\x8B")
        || bytes.starts_with(b"\xFD7zXZ\x00")
        || (bytes.len() >= 10
            && bytes.starts_with(b"BZh")
            && matches!(bytes[3], b'1'..=b'9')
            && &bytes[4..10] == b"\x31\x41\x59\x26\x53\x59")
        || bytes.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1")
        || (bytes.len() >= 12
            && bytes.starts_with(b"RIFF")
            && matches!(&bytes[8..12], b"WEBP" | b"WAVE" | b"AVI "))
        || (bytes.len() >= 12 && &bytes[4..8] == b"ftyp")
        || bytes.starts_with(b"\x7FELF")
        || bytes.starts_with(b"\xCA\xFE\xBA\xBE")
        || bytes.starts_with(b"\xCF\xFA\xED\xFE")
        || bytes.starts_with(b"\xFE\xED\xFA\xCE")
        || bytes.starts_with(b"\xFE\xED\xFA\xCF")
        || bytes.starts_with(b"\xCE\xFA\xED\xFE")
        || bytes.starts_with(b"\x00asm")
        || bytes.starts_with(b"SQLite format 3\x00")
        || bytes.starts_with(b"OggS")
        || bytes.starts_with(b"fLaC")
        || bytes.starts_with(b"wOFF")
        || bytes.starts_with(b"wOF2")
}

fn has_disallowed_control_bytes(bytes: &[u8], allow_iso2022_shifts: bool) -> bool {
    let body = bytes.strip_suffix(b"\x1A").unwrap_or(bytes);
    body.iter().any(|&b| {
        if allow_iso2022_shifts && matches!(b, 0x0E | 0x0F) {
            return false;
        }
        matches!(b, 0x00..=0x08 | 0x0E..=0x1A | 0x1C..=0x1F)
    })
}

fn raw_transfer_decoded_bytes<'a>(entity: &Entity<'a>) -> Option<Cow<'a, [u8]>> {
    let start = entity.part.offset_body as usize;
    let end = entity.part.offset_end as usize;
    let raw_slice = entity.raw_message.get(start..end)?;
    match entity.part.encoding {
        Encoding::None => Some(Cow::Borrowed(raw_slice)),
        Encoding::Base64 => mail_parser::decoders::base64::base64_decode(raw_slice).map(Cow::Owned),
        Encoding::QuotedPrintable => {
            let adjusted = if matches!(entity.raw_message.get(end), Some(b'\r' | b'\n')) {
                let line_start = raw_slice
                    .iter()
                    .rposition(|&b| b == b'\n')
                    .map_or(0, |pos| pos + 1);
                let mut trim_end = raw_slice.len();
                while trim_end > line_start && matches!(raw_slice[trim_end - 1], b' ' | b'\t') {
                    trim_end -= 1;
                }
                if trim_end > line_start && raw_slice[trim_end - 1] == b'=' {
                    trim_end -= 1;
                }
                &raw_slice[..trim_end]
            } else {
                raw_slice
            };
            let (offset, decoded) = mail_parser::parsers::MessageStream::new(adjusted)
                .decode_quoted_printable_mime(b"");
            (offset != usize::MAX).then(|| Cow::Owned(decoded.into_owned()))
        }
    }
}

pub(super) fn entity_bytes<'a>(entity: &Entity<'a>) -> Cow<'a, [u8]> {
    match &entity.part.body {
        PartType::Text(value) | PartType::Html(value) => {
            let Some(raw) = raw_transfer_decoded_bytes(entity) else {
                return Cow::Borrowed(value.as_bytes());
            };
            let keep_utf8 = explicit_non_utf8_text_charset(entity.part).is_some_and(|charset| {
                !entity
                    .part
                    .attachment_name()
                    .is_some_and(has_known_binary_extension)
                    && !has_binary_magic(&raw)
                    && (is_wide_unicode_charset(charset)
                        || !has_disallowed_control_bytes(&raw, is_iso2022_charset(charset)))
                    && (!value.contains('\u{FFFD}') || raw.windows(3).any(|w| w == b"\xEF\xBF\xBD"))
            });
            if keep_utf8 {
                Cow::Borrowed(value.as_bytes())
            } else {
                raw
            }
        }
        PartType::Binary(value) | PartType::InlineBinary(value) => Cow::Borrowed(value.as_ref()),
        PartType::Message(message) => {
            if entity.part.encoding == Encoding::None
                && let Some(slice) = entity
                    .raw_message
                    .get(entity.part.offset_body as usize..entity.part.offset_end as usize)
            {
                return Cow::Borrowed(slice);
            }
            Cow::Borrowed(message.raw_message.as_ref())
        }
        PartType::Multipart(_) => Cow::Borrowed(&[]),
    }
}

pub(super) fn entity_mime_type(entity: &Entity<'_>, bytes: &[u8]) -> String {
    if entity.part.content_type().is_some() {
        return mime_type(entity.part);
    }
    if entity
        .part
        .attachment_name()
        .is_some_and(has_known_binary_extension)
        || has_binary_magic(bytes)
        || has_disallowed_control_bytes(bytes, false)
        || std::str::from_utf8(bytes).is_err()
    {
        return "application/octet-stream".to_owned();
    }
    mime_type(entity.part)
}

mod archive;
pub(crate) use archive::attachment_archive;

#[cfg(test)]
mod tests;
