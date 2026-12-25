use std::io::{self, Cursor, Write};

use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits};

use super::{MAX_DATA_IMAGE_URL_BYTES, MAX_INLINE_IMAGE_BYTES, RenderError};

pub(crate) const MAX_IMAGE_DIMENSION: u32 = 32_768;
/// 36 megapixels: accommodates mobile long screenshots (e.g. 1080×32000) and 8K
/// imagery for zero-allocation browser-native passthrough while still rejecting
/// 8192×8192 (67.1 MP) decompression bombs.
const MAX_IMAGE_PIXELS: u64 = 36_000_000;
/// 16 megapixels / 64 MiB RGBA buffer for software fallback decoders (TIFF,
/// TGA, PNM, QOI, DDS, HDR, Farbfeld), keeping 4 concurrent decode workers
/// bounded.
const MAX_FALLBACK_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_DECODED_IMAGE_BYTES: u64 = MAX_FALLBACK_PIXELS * 4;
const MAX_REMOTE_IMAGE_INPUT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_REMOTE_IMAGE_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_SVG_BYTES: usize = 1024 * 1024;
const MAX_SVG_EXPANDED_NODES: usize = 20_000;
const MAX_DATA_SVG_EXPANDED_NODES: usize = 4_000;
pub(super) const MAX_DATA_TRANSCODES: usize = 16;

/// A validated passive image ready to serve to the reader or preview UI.
///
/// Browser-native raster formats (PNG/APNG, JPEG, GIF, WebP, AVIF, BMP, ICO)
/// keep their original format and animations without re-encoding to PNG.
/// Non-native raster formats (TIFF, TGA, PNM, QOI, DDS, HDR, Farbfeld) and
/// SVG vectors are converted to bounded static PNGs.
#[derive(Clone, PartialEq, Eq)]
pub struct InlineImage {
    pub bytes: Vec<u8>,
    pub mime_type: String,
}

/// Decoded RGBA8 bitmap ready to write to the native OS clipboard.
#[derive(Clone, PartialEq, Eq)]
pub struct DecodedRgbaImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decodes a validated passive image into bounded RGBA8 pixels for clipboard copy.
pub fn decode_rgba(image: &InlineImage) -> Result<DecodedRgbaImage, RenderError> {
    if image.bytes.len() > MAX_INLINE_IMAGE_BYTES {
        return Err(RenderError::TooLarge);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODED_IMAGE_BYTES);
    let mut reader = ImageReader::new(Cursor::new(&image.bytes))
        .with_guessed_format()
        .map_err(|_| RenderError::InvalidImage)?;
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(image_error)?;
    let (width, height) = decoder.dimensions();
    check_dimensions(width, height)?;
    if u64::from(width) * u64::from(height) > MAX_FALLBACK_PIXELS {
        return Err(RenderError::TooLarge);
    }
    limits.reserve(decoder.total_bytes()).map_err(image_error)?;
    decoder.set_limits(limits).map_err(image_error)?;
    let decoded = image::DynamicImage::from_decoder(decoder).map_err(image_error)?;
    let rgba = decoded.into_rgba8();
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(RenderError::TooLarge)?;
    let raw = rgba.into_raw();
    if raw.len() != expected {
        return Err(RenderError::InvalidImage);
    }
    Ok(DecodedRgbaImage {
        width,
        height,
        rgba: raw,
    })
}

/// Decodes a canonical `data:image/...;base64,...` URL produced by sanitization
/// and validates its payload into an [`InlineImage`].
pub(super) fn decode_data_url_image(value: &str) -> Result<InlineImage, RenderError> {
    if value.len() > MAX_DATA_IMAGE_URL_BYTES {
        return Err(RenderError::TooLarge);
    }
    let rest = value
        .strip_prefix("data:")
        .ok_or(RenderError::InvalidImage)?;
    let (metadata, data) = rest.split_once(',').ok_or(RenderError::InvalidImage)?;
    let mut fields = metadata.split(';');
    let mime = fields.next().ok_or(RenderError::InvalidImage)?.trim();
    let is_base64 = fields
        .next_back()
        .is_some_and(|param| param.trim().eq_ignore_ascii_case("base64"));
    if !is_base64 {
        return Err(RenderError::InvalidImage);
    }
    let bytes = STANDARD
        .decode(data)
        .map_err(|_| RenderError::InvalidImage)?;
    validate(&bytes, mime)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RemoteDecodeError {
    UnsupportedType,
    InvalidImage,
    TooLarge,
}

impl From<RenderError> for RemoteDecodeError {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::TooLarge => Self::TooLarge,
            _ => Self::InvalidImage,
        }
    }
}

fn check_dimensions(width: u32, height: u32) -> Result<(), RenderError> {
    if width == 0 || height == 0 {
        return Err(RenderError::InvalidImage);
    }
    if width > MAX_IMAGE_DIMENSION
        || height > MAX_IMAGE_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return Err(RenderError::TooLarge);
    }
    Ok(())
}

/// Leading-byte format recognition for browser-native passive image formats
/// allowed in outgoing inline uploads (composer, signatures, templates).
pub(crate) fn sniff_upload_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if matches!(sniff_isobmff_mime(bytes), Some("image/avif")) {
        Some("image/avif")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else if bytes.len() >= 22
        && bytes[..2] == [0x00, 0x00]
        && matches!(bytes[2..4], [0x01, 0x00] | [0x02, 0x00])
        && (1..=256).contains(&u16::from_le_bytes([bytes[4], bytes[5]]))
    {
        Some("image/x-icon")
    } else {
        None
    }
}

/// Structurally verifies cached image bytes against their stored MIME type
/// without allowing trailing bytes or allocating a copy.
pub(crate) fn validate_cached_image(bytes: &[u8], mime: &str) -> bool {
    let Some(expected) = sniff_upload_image_mime(bytes) else {
        return false;
    };
    expected == mime
        && validate_native_slice(bytes, expected).is_ok_and(|clean| clean.len() == bytes.len())
}

/// Structurally verified image sniffing for regular attachment content-type
/// detection (`by_content`): prevents plain text starting with `"BM"`, binary
/// files starting with `\0\0\x01\0`, or H.265 `.mp4` videos from being
/// mislabelled as images.
pub(crate) fn sniff_attachment_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"BM") {
        validate_bmp(bytes).ok().map(|_| "image/bmp")
    } else if bytes.len() >= 22
        && bytes[..2] == [0x00, 0x00]
        && matches!(bytes[2..4], [0x01, 0x00] | [0x02, 0x00])
        && (1..=256).contains(&u16::from_le_bytes([bytes[4], bytes[5]]))
    {
        validate_ico(bytes).ok().map(|_| "image/x-icon")
    } else if sniff_isobmff_mime(bytes).is_some() {
        validate_isobmff(bytes).ok().map(|(mime, _)| mime)
    } else {
        None
    }
}

/// Validate an inline (`cid:`, `Content-Location`, `data:`) or attachment
/// preview image strictly from its real bytes. Sender MIME labels are ignored;
/// output always carries our canonical MIME type.
pub fn validate(bytes: &[u8], _declared: &str) -> Result<InlineImage, RenderError> {
    if bytes.len() > MAX_INLINE_IMAGE_BYTES {
        return Err(RenderError::TooLarge);
    }
    decode_any_image(bytes, MAX_INLINE_IMAGE_BYTES, MAX_INLINE_IMAGE_BYTES).map_err(|error| {
        match error {
            RemoteDecodeError::TooLarge => RenderError::TooLarge,
            RemoteDecodeError::InvalidImage | RemoteDecodeError::UnsupportedType => {
                RenderError::InvalidImage
            }
        }
    })
}

/// Why [`validate`] withholds an image that is not broken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OversizedReason {
    /// More pixels, or a longer side, than the WebView may be asked to decode.
    Resolution,
    /// A file over [`MAX_INLINE_IMAGE_BYTES`].
    FileSize,
}

/// Tells an image that is only too large to show from one that is broken or of
/// an unsupported type, together with the MIME type its bytes really have. Reads
/// headers and container structure but never pixels, so it is safe on exactly
/// the images [`validate`] refuses. `None` also covers every image that can be
/// shown, and SVG, whose limits are about expansion rather than resolution.
pub(super) fn oversized(bytes: &[u8]) -> Option<(OversizedReason, &'static str)> {
    let (mime, checked) = match sniff_upload_image_mime(bytes) {
        Some(mime) => (mime, validate_native_slice(bytes, mime).map(|_| ())),
        None => {
            let format = fallback_raster_format(bytes)?;
            // Farbfeld has no image type of its own to report.
            let mime = Some(format.to_mime_type()).filter(|mime| mime.starts_with("image/"))?;
            (mime, fallback_decoder(bytes, format).map(|_| ()))
        }
    };
    match checked {
        Err(RenderError::TooLarge) => Some((OversizedReason::Resolution, mime)),
        Ok(()) if bytes.len() > MAX_INLINE_IMAGE_BYTES => Some((OversizedReason::FileSize, mime)),
        _ => None,
    }
}

/// Composition policy for outgoing inline images (drafts, signatures,
/// templates). Accepts browser-native formats that email clients broadly render
/// (`PNG`/APNG, `JPEG`, `GIF`, `WebP`, `AVIF`, `BMP`, `ICO`) whose declared
/// type matches the sniffed bytes; refuses SVG, TIFF, HEIC, and broken files.
pub fn validate_upload(bytes: &[u8], declared: &str) -> Result<InlineImage, RenderError> {
    if bytes.len() > MAX_INLINE_IMAGE_BYTES {
        return Err(RenderError::TooLarge);
    }
    let sniffed = sniff_upload_image_mime(bytes).ok_or(RenderError::InvalidImage)?;
    let declared = declared.trim();
    let matches = declared.eq_ignore_ascii_case(sniffed)
        || (sniffed == "image/x-icon" && declared.eq_ignore_ascii_case("image/vnd.microsoft.icon"));
    if !matches {
        return Err(RenderError::InvalidImage);
    }
    validate_native(bytes, sniffed)
}

/// Recognize non-native raster formats handled by `image-rs` fallback decoding,
/// plus browser-native formats recognized by `image::guess_format`.
pub(crate) fn remote_raster_format(bytes: &[u8]) -> Option<ImageFormat> {
    let format = image::guess_format(bytes).ok().or_else(|| {
        (bytes.len() >= 44 && bytes.ends_with(b"TRUEVISION-XFILE.\0")).then_some(ImageFormat::Tga)
    })?;
    matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Ico
            | ImageFormat::Bmp
            | ImageFormat::Tiff
            | ImageFormat::Pnm
            | ImageFormat::Qoi
            | ImageFormat::Dds
            | ImageFormat::Hdr
            | ImageFormat::Farbfeld
            | ImageFormat::Tga
    )
    .then_some(format)
}

/// Validate/decode a remote raster image under explicit input, dimension and
/// output limits. Browser-native formats pass through in their original format;
/// non-native raster formats are decoded and re-encoded as bounded static PNG.
pub fn decode_remote_raster(bytes: &[u8]) -> Result<InlineImage, RenderError> {
    if bytes.len() > MAX_REMOTE_IMAGE_INPUT_BYTES {
        return Err(RenderError::TooLarge);
    }
    if let Some(mime) = sniff_upload_image_mime(bytes) {
        return validate_native(bytes, mime);
    }
    decode_fallback_raster(
        bytes,
        MAX_REMOTE_IMAGE_INPUT_BYTES,
        MAX_REMOTE_IMAGE_OUTPUT_BYTES,
    )
}

/// Unified remote image decoder: handles browser-native passthrough formats,
/// non-native raster fallback formats, and SVG vector rasterization via `resvg`.
pub(crate) fn decode_remote_image(bytes: &[u8]) -> Result<InlineImage, RemoteDecodeError> {
    if bytes.len() > MAX_REMOTE_IMAGE_INPUT_BYTES {
        return Err(RemoteDecodeError::TooLarge);
    }
    decode_any_image(
        bytes,
        MAX_REMOTE_IMAGE_INPUT_BYTES,
        MAX_REMOTE_IMAGE_OUTPUT_BYTES,
    )
}

fn decode_any_image(
    bytes: &[u8],
    input_limit: usize,
    output_limit: usize,
) -> Result<InlineImage, RemoteDecodeError> {
    if bytes.len() > input_limit {
        return Err(RemoteDecodeError::TooLarge);
    }
    if let Some(mime) = sniff_upload_image_mime(bytes) {
        return validate_native(bytes, mime).map_err(RemoteDecodeError::from);
    }
    if fallback_raster_format(bytes).is_some() {
        return decode_fallback_raster(bytes, input_limit, output_limit)
            .map_err(RemoteDecodeError::from);
    }
    if is_known_unsupported_image(bytes) {
        return Err(RemoteDecodeError::UnsupportedType);
    }
    rasterize_svg(bytes, output_limit)
}

/// Recognize image containers that we intentionally do not decode. Empty
/// responses, HTML error pages, corrupt data and arbitrary binary payloads are
/// invalid images rather than unsupported formats.
fn is_known_unsupported_image(bytes: &[u8]) -> bool {
    // JPEG XL codestream/container, JPEG 2000 codestream/container and OpenEXR.
    if bytes.starts_with(&[0xff, 0x0a])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0c, 0x4a, 0x58, 0x4c, 0x20, 0x0d, 0x0a, 0x87, 0x0a,
        ])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0c, 0x6a, 0x50, 0x20, 0x20, 0x0d, 0x0a, 0x87, 0x0a,
        ])
        || bytes.starts_with(&[0x76, 0x2f, 0x31, 0x01])
    {
        return true;
    }
    // HEIC/HEIF use ISOBMFF, but their HEVC payload cannot be decoded here.
    // AVIF is handled by the native path above and excluded from this check.
    let Ok(Some((kind, payload_start, end))) = next_isobmff_box(bytes, 0) else {
        return false;
    };
    if &kind != b"ftyp" || end.saturating_sub(payload_start) < 8 {
        return false;
    }
    let payload = &bytes[payload_start..end];
    let major = &payload[..4];
    let brands = std::iter::once(major).chain(payload[8..].chunks_exact(4));
    let is_avif = brands
        .clone()
        .any(|brand| matches!(brand, b"avif" | b"avis"));
    if is_avif {
        return false;
    }
    matches!(
        major,
        b"heic"
            | b"heix"
            | b"hevc"
            | b"hevx"
            | b"heim"
            | b"heis"
            | b"hevm"
            | b"hevs"
            | b"heif"
            | b"mif1"
            | b"msf1"
    )
}

fn validate_native_slice<'a>(bytes: &'a [u8], mime: &'static str) -> Result<&'a [u8], RenderError> {
    match mime {
        "image/jpeg" => validate_jpeg(bytes),
        "image/png" => validate_png(bytes),
        "image/gif" => validate_gif(bytes),
        "image/webp" => validate_webp(bytes),
        "image/bmp" => validate_bmp(bytes),
        "image/x-icon" => validate_ico(bytes),
        "image/avif" => validate_isobmff(bytes).map(|(_, clean)| clean),
        _ => Err(RenderError::InvalidImage),
    }
}

fn validate_native(bytes: &[u8], mime: &'static str) -> Result<InlineImage, RenderError> {
    let clean = validate_native_slice(bytes, mime)?;
    Ok(InlineImage {
        bytes: clean.to_vec(),
        mime_type: mime.to_owned(),
    })
}

/// Non-browser-native raster formats that WebView2 / WebKitGTK cannot render in
/// `<img>` directly and therefore transcode to static PNG.
fn fallback_raster_format(bytes: &[u8]) -> Option<ImageFormat> {
    let format = remote_raster_format(bytes)?;
    matches!(
        format,
        ImageFormat::Tiff
            | ImageFormat::Pnm
            | ImageFormat::Qoi
            | ImageFormat::Dds
            | ImageFormat::Hdr
            | ImageFormat::Farbfeld
            | ImageFormat::Tga
    )
    .then_some(format)
}

/// Opens a non-native raster under the fallback limits. Only its header has been
/// read when this returns, no pixels.
fn fallback_decoder(
    bytes: &[u8],
    format: ImageFormat,
) -> Result<impl ImageDecoder + '_, RenderError> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODED_IMAGE_BYTES);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(image_error)?;
    let (width, height) = decoder.dimensions();
    check_dimensions(width, height)?;
    if u64::from(width) * u64::from(height) > MAX_FALLBACK_PIXELS {
        return Err(RenderError::TooLarge);
    }
    limits.reserve(decoder.total_bytes()).map_err(image_error)?;
    decoder.set_limits(limits).map_err(image_error)?;
    Ok(decoder)
}

fn decode_fallback_raster(
    bytes: &[u8],
    input_limit: usize,
    output_limit: usize,
) -> Result<InlineImage, RenderError> {
    if bytes.len() > input_limit {
        return Err(RenderError::TooLarge);
    }
    let format = fallback_raster_format(bytes).ok_or(RenderError::InvalidImage)?;
    let decoder = fallback_decoder(bytes, format)?;
    let decoded = image::DynamicImage::from_decoder(decoder).map_err(image_error)?;
    let rgba = decoded.into_rgba8();
    let mut output = BoundedOutput::new(output_limit);
    image::codecs::png::PngEncoder::new(&mut output)
        .write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|error| {
            if output.exceeded {
                RenderError::TooLarge
            } else {
                image_error(error)
            }
        })?;
    Ok(InlineImage {
        bytes: output.bytes,
        mime_type: "image/png".into(),
    })
}

/// Rasterize static SVG shapes via `resvg` into a bounded PNG. Raw SVG XML
/// never reaches the WebView; scripts, DTDs, external/local/data images, and
/// fonts are not resolved. Expensive filter primitives, unbounded `<pattern>`
/// tiles, and `<use>` tree expansion bombs are rejected by walking the entire
/// expanded `usvg::Tree`.
fn rasterize_svg(bytes: &[u8], output_limit: usize) -> Result<InlineImage, RemoteDecodeError> {
    rasterize_svg_with_limits(
        bytes,
        MAX_SVG_BYTES,
        4096,
        4 * 1024 * 1024,
        MAX_SVG_EXPANDED_NODES,
        output_limit,
    )
}

struct SvgValidationState {
    expanded_nodes: usize,
    max_expanded_nodes: usize,
    filters: usize,
    primitives: usize,
    pattern_uses: usize,
}

impl SvgValidationState {
    fn visit_node(&mut self) -> Result<(), RemoteDecodeError> {
        self.expanded_nodes += 1;
        if self.expanded_nodes > self.max_expanded_nodes {
            return Err(RemoteDecodeError::TooLarge);
        }
        Ok(())
    }
}

fn validate_svg_paint(
    paint: &resvg::usvg::Paint,
    transform: resvg::tiny_skia::Transform,
    depth: usize,
    state: &mut SvgValidationState,
) -> Result<(), RemoteDecodeError> {
    use resvg::{tiny_skia, usvg::Paint};

    const MAX_PATTERN_USES: usize = 32;
    const MAX_PATTERN_SIDE: f32 = 2048.0;
    const MAX_PATTERN_PIXELS: f32 = 1_048_576.0;

    if let Paint::Pattern(pattern) = paint {
        state.pattern_uses += 1;
        if state.pattern_uses > MAX_PATTERN_USES {
            return Err(RemoteDecodeError::InvalidImage);
        }
        let rect = pattern.rect();
        let (sx, sy) = transform.pre_concat(pattern.transform()).get_scale();
        if !rect.width().is_finite()
            || !rect.height().is_finite()
            || !sx.is_finite()
            || !sy.is_finite()
        {
            return Err(RemoteDecodeError::InvalidImage);
        }
        let scaled_w = rect.width() * sx;
        let scaled_h = rect.height() * sy;
        if !scaled_w.is_finite() || !scaled_h.is_finite() {
            return Err(RemoteDecodeError::InvalidImage);
        }
        if rect.width() > MAX_PATTERN_SIDE
            || rect.height() > MAX_PATTERN_SIDE
            || rect.width() * rect.height() > MAX_PATTERN_PIXELS
            || scaled_w > MAX_PATTERN_SIDE
            || scaled_h > MAX_PATTERN_SIDE
            || scaled_w * scaled_h > MAX_PATTERN_PIXELS
        {
            return Err(RemoteDecodeError::TooLarge);
        }
        validate_svg_group(
            pattern.root(),
            tiny_skia::Transform::from_scale(sx, sy),
            depth + 1,
            state,
        )?;
    }
    Ok(())
}

fn validate_svg_clip_path(
    clip: &resvg::usvg::ClipPath,
    transform: resvg::tiny_skia::Transform,
    depth: usize,
    state: &mut SvgValidationState,
) -> Result<(), RemoteDecodeError> {
    const MAX_TREE_DEPTH: usize = 32;
    if depth > MAX_TREE_DEPTH {
        return Err(RemoteDecodeError::InvalidImage);
    }
    state.visit_node()?;
    validate_svg_group(clip.root(), transform, depth + 1, state)?;
    if let Some(nested) = clip.clip_path() {
        validate_svg_clip_path(nested, transform, depth + 1, state)?;
    }
    Ok(())
}

fn validate_svg_mask(
    mask: &resvg::usvg::Mask,
    transform: resvg::tiny_skia::Transform,
    depth: usize,
    state: &mut SvgValidationState,
) -> Result<(), RemoteDecodeError> {
    const MAX_TREE_DEPTH: usize = 32;
    const MAX_MASK_PIXELS: f32 = 4_194_304.0;
    if depth > MAX_TREE_DEPTH {
        return Err(RemoteDecodeError::InvalidImage);
    }
    state.visit_node()?;
    let rect = mask.rect();
    if !rect.width().is_finite() || !rect.height().is_finite() {
        return Err(RemoteDecodeError::InvalidImage);
    }
    if rect.width() * rect.height() > MAX_MASK_PIXELS {
        return Err(RemoteDecodeError::TooLarge);
    }
    validate_svg_group(mask.root(), transform, depth + 1, state)?;
    if let Some(nested) = mask.mask() {
        validate_svg_mask(nested, transform, depth + 1, state)?;
    }
    Ok(())
}

fn validate_svg_group(
    group: &resvg::usvg::Group,
    parent_transform: resvg::tiny_skia::Transform,
    depth: usize,
    state: &mut SvgValidationState,
) -> Result<(), RemoteDecodeError> {
    use resvg::usvg::{Node, filter::Kind};

    const MAX_TREE_DEPTH: usize = 32;
    const MAX_FILTERS: usize = 8;
    const MAX_FILTER_PRIMITIVES: usize = 16;
    const MAX_BLUR_STD_DEV: f32 = 32.0;
    const MAX_FILTER_PIXELS: f32 = 4_194_304.0;

    if depth > MAX_TREE_DEPTH {
        return Err(RemoteDecodeError::InvalidImage);
    }
    state.visit_node()?;
    let transform = parent_transform.pre_concat(group.transform());
    let (sx, sy) = transform.get_scale();
    for filter in group.filters() {
        state.filters += 1;
        if state.filters > MAX_FILTERS {
            return Err(RemoteDecodeError::InvalidImage);
        }
        let rect = filter.rect();
        if !rect.width().is_finite() || !rect.height().is_finite() {
            return Err(RemoteDecodeError::InvalidImage);
        }
        if rect.width() * rect.height() > MAX_FILTER_PIXELS {
            return Err(RemoteDecodeError::TooLarge);
        }
        for primitive in filter.primitives() {
            state.primitives += 1;
            if state.primitives > MAX_FILTER_PRIMITIVES {
                return Err(RemoteDecodeError::InvalidImage);
            }
            match primitive.kind() {
                Kind::GaussianBlur(fe) => {
                    let dx = fe.std_dev_x().get();
                    let dy = fe.std_dev_y().get();
                    if dx > MAX_BLUR_STD_DEV
                        || dy > MAX_BLUR_STD_DEV
                        || dx * sx > MAX_BLUR_STD_DEV
                        || dy * sy > MAX_BLUR_STD_DEV
                    {
                        return Err(RemoteDecodeError::InvalidImage);
                    }
                }
                Kind::DropShadow(fe) => {
                    let dx = fe.std_dev_x().get();
                    let dy = fe.std_dev_y().get();
                    if dx > MAX_BLUR_STD_DEV
                        || dy > MAX_BLUR_STD_DEV
                        || dx * sx > MAX_BLUR_STD_DEV
                        || dy * sy > MAX_BLUR_STD_DEV
                    {
                        return Err(RemoteDecodeError::InvalidImage);
                    }
                }
                Kind::Blend(_)
                | Kind::ColorMatrix(_)
                | Kind::ComponentTransfer(_)
                | Kind::Composite(_)
                | Kind::Flood(_)
                | Kind::Merge(_)
                | Kind::Offset(_) => {}
                Kind::ConvolveMatrix(_)
                | Kind::DiffuseLighting(_)
                | Kind::DisplacementMap(_)
                | Kind::Image(_)
                | Kind::Morphology(_)
                | Kind::SpecularLighting(_)
                | Kind::Tile(_)
                | Kind::Turbulence(_) => {
                    return Err(RemoteDecodeError::InvalidImage);
                }
            }
        }
    }
    if let Some(clip) = group.clip_path() {
        validate_svg_clip_path(clip, transform, depth + 1, state)?;
    }
    if let Some(mask) = group.mask() {
        validate_svg_mask(mask, transform, depth + 1, state)?;
    }
    for child in group.children() {
        match child {
            Node::Group(sub) => {
                validate_svg_group(sub, transform, depth + 1, state)?;
            }
            Node::Path(path) => {
                state.visit_node()?;
                if let Some(fill) = path.fill() {
                    validate_svg_paint(fill.paint(), transform, depth + 1, state)?;
                }
                if let Some(stroke) = path.stroke() {
                    validate_svg_paint(stroke.paint(), transform, depth + 1, state)?;
                }
            }
            Node::Text(text) => {
                validate_svg_group(text.flattened(), transform, depth + 1, state)?;
            }
            Node::Image(_) => {
                return Err(RemoteDecodeError::InvalidImage);
            }
        }
    }
    Ok(())
}

fn check_svg_xml_expansion(
    xml: &resvg::usvg::roxmltree::Document<'_>,
    max_expanded_nodes: usize,
) -> Result<(), RemoteDecodeError> {
    use std::collections::HashMap;

    const MAX_EXPANDED_XML_DEPTH: usize = 64;

    let mut id_map: HashMap<&str, resvg::usvg::roxmltree::Node<'_, '_>> = HashMap::new();
    for node in xml.descendants().filter(|n| n.is_element()) {
        if let Some(id) = node.attribute("id").filter(|id| !id.is_empty()) {
            id_map.entry(id).or_insert(node);
        }
    }

    fn visit<'a, 'input>(
        node: resvg::usvg::roxmltree::Node<'a, 'input>,
        depth: usize,
        max_expanded_nodes: usize,
        id_map: &HashMap<&str, resvg::usvg::roxmltree::Node<'a, 'input>>,
        memo: &mut HashMap<usize, Option<(usize, usize)>>,
    ) -> Result<(usize, usize), RemoteDecodeError> {
        if depth > MAX_EXPANDED_XML_DEPTH {
            return Err(RemoteDecodeError::InvalidImage);
        }
        let key = node.range().start;
        if let Some(&entry) = memo.get(&key) {
            return match entry {
                Some((cached_count, cached_height)) => {
                    if depth + cached_height > MAX_EXPANDED_XML_DEPTH {
                        return Err(RemoteDecodeError::InvalidImage);
                    }
                    Ok((cached_count, cached_height))
                }
                None => Err(RemoteDecodeError::InvalidImage),
            };
        }
        memo.insert(key, None);

        let mut count = 1usize;
        let mut max_child_height = 0usize;
        for child in node.children().filter(|n| n.is_element()) {
            let (child_count, child_height) =
                visit(child, depth + 1, max_expanded_nodes, id_map, memo)?;
            count = count
                .checked_add(child_count)
                .filter(|&total| total <= max_expanded_nodes)
                .ok_or(RemoteDecodeError::TooLarge)?;
            max_child_height = max_child_height.max(child_height + 1);
        }

        if node.tag_name().name() == "use"
            && let Some(target_id) = node
                .attributes()
                .find(|attr| attr.name() == "href")
                .map(|attr| attr.value().trim())
                .and_then(|value| value.strip_prefix('#'))
            && let Some(&target) = id_map.get(target_id)
        {
            let (target_count, target_height) =
                visit(target, depth + 1, max_expanded_nodes, id_map, memo)?;
            count = count
                .checked_add(target_count)
                .filter(|&total| total <= max_expanded_nodes)
                .ok_or(RemoteDecodeError::TooLarge)?;
            max_child_height = max_child_height.max(target_height + 1);
        }

        memo.insert(key, Some((count, max_child_height)));
        Ok((count, max_child_height))
    }

    let mut memo = HashMap::new();
    let _ = visit(
        xml.root_element(),
        0,
        max_expanded_nodes,
        &id_map,
        &mut memo,
    )?;
    Ok(())
}

fn rasterize_svg_with_limits(
    bytes: &[u8],
    max_input_bytes: usize,
    max_side: u32,
    max_pixels: u64,
    max_expanded_nodes: usize,
    output_limit: usize,
) -> Result<InlineImage, RemoteDecodeError> {
    use resvg::{tiny_skia, usvg};

    let text = std::str::from_utf8(bytes).map_err(|_| RemoteDecodeError::InvalidImage)?;
    if !text
        .trim_start_matches(['\u{feff}', ' ', '\r', '\n', '\t'])
        .starts_with('<')
    {
        return Err(RemoteDecodeError::InvalidImage);
    }
    if bytes.len() > max_input_bytes {
        return Err(RemoteDecodeError::TooLarge);
    }
    let xml = usvg::roxmltree::Document::parse_with_options(
        text,
        usvg::roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 20_000,
            ..Default::default()
        },
    )
    .map_err(|_| RemoteDecodeError::InvalidImage)?;
    let root = xml.root_element();
    if root.tag_name().name() != "svg"
        || root.tag_name().namespace() != Some("http://www.w3.org/2000/svg")
    {
        return Err(RemoteDecodeError::InvalidImage);
    }
    if xml.descendants().any(|node| node.ancestors().count() > 32) {
        return Err(RemoteDecodeError::InvalidImage);
    }
    check_svg_xml_expansion(&xml, max_expanded_nodes)?;
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, _, _| None),
        },
        ..Default::default()
    };
    let tree =
        usvg::Tree::from_xmltree(&xml, &options).map_err(|_| RemoteDecodeError::InvalidImage)?;
    let size = tree.size().to_int_size();
    if size.width() > max_side
        || size.height() > max_side
        || u64::from(size.width()) * u64::from(size.height()) > max_pixels
        || !tree.root().has_children()
    {
        return Err(RemoteDecodeError::TooLarge);
    }
    let mut state = SvgValidationState {
        expanded_nodes: 0,
        max_expanded_nodes,
        filters: 0,
        primitives: 0,
        pattern_uses: 0,
    };
    validate_svg_group(tree.root(), tiny_skia::Transform::identity(), 0, &mut state)?;
    let mut pixmap =
        tiny_skia::Pixmap::new(size.width(), size.height()).ok_or(RemoteDecodeError::TooLarge)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    let encoded = pixmap
        .encode_png()
        .map_err(|_| RemoteDecodeError::InvalidImage)?;
    if encoded.len() > output_limit {
        return Err(RemoteDecodeError::TooLarge);
    }
    Ok(InlineImage {
        bytes: encoded,
        mime_type: "image/png".into(),
    })
}

/// Walk one JPEG stream from SOI (`FF D8`) through its marker framing and
/// entropy scans to its matching EOI (`FF D9`), returning the exclusive end
/// offset. Skipping marker payloads by length keeps embedded EXIF thumbnails
/// from confusing the outer EOI.
fn scan_single_jpeg(bytes: &[u8]) -> Result<usize, RenderError> {
    if !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err(RenderError::InvalidImage);
    }
    let mut pos = 2usize;
    let mut sof_width: Option<u32> = None;
    let mut sof_height: Option<u32> = None;
    let mut saw_sos = false;

    while pos < bytes.len() {
        if bytes[pos] != 0xff {
            return Err(RenderError::InvalidImage);
        }
        while pos < bytes.len() && bytes[pos] == 0xff {
            pos += 1;
        }
        if pos >= bytes.len() {
            return Err(RenderError::InvalidImage);
        }
        let marker = bytes[pos];
        pos += 1;

        if marker == 0xd9 {
            return if saw_sos && sof_width.is_some() && sof_height.is_some_and(|h| h > 0) {
                Ok(pos)
            } else {
                Err(RenderError::InvalidImage)
            };
        }
        if marker == 0x00 || marker == 0x01 || (0xd0..=0xd8).contains(&marker) {
            continue;
        }

        if pos + 2 > bytes.len() {
            return Err(RenderError::InvalidImage);
        }
        let len = usize::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
        if len < 2 || pos.checked_add(len).is_none_or(|end| end > bytes.len()) {
            return Err(RenderError::InvalidImage);
        }

        if matches!(
            marker,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf
        ) {
            if len < 8 {
                return Err(RenderError::InvalidImage);
            }
            let height = u32::from(u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]));
            let width = u32::from(u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]));
            if width == 0 {
                return Err(RenderError::InvalidImage);
            }
            if height > 0 {
                check_dimensions(width, height)?;
            } else if width > MAX_IMAGE_DIMENSION {
                return Err(RenderError::TooLarge);
            }
            sof_width = Some(width);
            sof_height = Some(height);
            pos += len;
        } else if marker == 0xdc {
            if len != 4 {
                return Err(RenderError::InvalidImage);
            }
            let height = u32::from(u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]));
            if let Some(width) = sof_width {
                check_dimensions(width, height)?;
                sof_height = Some(height);
            }
            pos += len;
        } else if marker == 0xda {
            if sof_width.is_none() {
                return Err(RenderError::InvalidImage);
            }
            saw_sos = true;
            pos += len;
            // Scan entropy-coded bytes until a real non-restart marker appears.
            loop {
                let Some(rel) = bytes[pos..].iter().position(|&b| b == 0xff) else {
                    return Err(RenderError::InvalidImage);
                };
                pos += rel;
                let marker_start = pos;
                while pos < bytes.len() && bytes[pos] == 0xff {
                    pos += 1;
                }
                if pos >= bytes.len() {
                    return Err(RenderError::InvalidImage);
                }
                let next = bytes[pos];
                if next == 0x00 || (0xd0..=0xd7).contains(&next) {
                    pos += 1;
                    continue;
                }
                pos = marker_start;
                break;
            }
        } else {
            pos += len;
        }
    }
    Err(RenderError::InvalidImage)
}

/// Validates JPEG structure and dimensions, preserves consecutive MPF/UltraHDR
/// JPEG streams, and strips any trailing non-JPEG bytes (such as WeChat's
/// 24-byte MD5 trailer or appended markup) after the final EOI.
fn validate_jpeg(bytes: &[u8]) -> Result<&[u8], RenderError> {
    let mut end = scan_single_jpeg(bytes)?;
    while bytes[end..].starts_with(&[0xff, 0xd8, 0xff]) {
        if let Ok(next) = scan_single_jpeg(&bytes[end..]) {
            end += next;
        } else {
            break;
        }
    }
    Ok(&bytes[..end])
}

/// Validates PNG/APNG chunk framing and IHDR dimensions, preserves animation
/// chunks (`acTL`/`fcTL`/`fdAT`), and trims any trailing bytes after `IEND`.
fn validate_png(bytes: &[u8]) -> Result<&[u8], RenderError> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(RenderError::InvalidImage);
    }
    let mut offset = 8usize;
    let mut saw_ihdr = false;
    let mut saw_idat = false;
    while let Some(header) = bytes.get(offset..offset.saturating_add(8)) {
        let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let end = offset
            .checked_add(size)
            .and_then(|end| end.checked_add(12))
            .filter(|&end| end <= bytes.len())
            .ok_or(RenderError::InvalidImage)?;
        let kind = &header[4..8];
        if !saw_ihdr {
            if kind != b"IHDR" || size != 13 {
                return Err(RenderError::InvalidImage);
            }
            let width = u32::from_be_bytes(bytes[offset + 8..offset + 12].try_into().unwrap());
            let height = u32::from_be_bytes(bytes[offset + 12..offset + 16].try_into().unwrap());
            check_dimensions(width, height)?;
            saw_ihdr = true;
        } else if kind == b"IDAT" {
            saw_idat = true;
        } else if kind == b"IEND" {
            return if size == 0 && saw_idat {
                Ok(&bytes[..end])
            } else {
                Err(RenderError::InvalidImage)
            };
        }
        offset = end;
    }
    Err(RenderError::InvalidImage)
}

fn skip_gif_sub_blocks(bytes: &[u8], pos: &mut usize) -> Result<(), RenderError> {
    loop {
        let &len = bytes.get(*pos).ok_or(RenderError::InvalidImage)?;
        *pos += 1;
        if len == 0 {
            return Ok(());
        }
        *pos = pos
            .checked_add(usize::from(len))
            .filter(|&end| end <= bytes.len())
            .ok_or(RenderError::InvalidImage)?;
    }
}

/// Validates GIF87a/GIF89a block framing and logical/frame dimensions without
/// decoding frames, preserving animated GIFs and trimming trailing bytes after
/// the `0x3B` trailer.
fn validate_gif(bytes: &[u8]) -> Result<&[u8], RenderError> {
    if bytes.len() < 14 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Err(RenderError::InvalidImage);
    }
    let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    check_dimensions(width, height)?;

    let packed = bytes[10];
    let mut pos = 13usize;
    if packed & 0x80 != 0 {
        pos += 3 * (1usize << (usize::from(packed & 0x07) + 1));
    }
    if pos >= bytes.len() {
        return Err(RenderError::InvalidImage);
    }

    let mut has_frame = false;
    while pos < bytes.len() {
        match bytes[pos] {
            0x3b => {
                return if has_frame {
                    Ok(&bytes[..=pos])
                } else {
                    Err(RenderError::InvalidImage)
                };
            }
            0x21 => {
                if pos + 2 > bytes.len() {
                    return Err(RenderError::InvalidImage);
                }
                pos += 2;
                skip_gif_sub_blocks(bytes, &mut pos)?;
            }
            0x2c => {
                if pos + 10 > bytes.len() {
                    return Err(RenderError::InvalidImage);
                }
                let fw = u32::from(u16::from_le_bytes([bytes[pos + 5], bytes[pos + 6]]));
                let fh = u32::from(u16::from_le_bytes([bytes[pos + 7], bytes[pos + 8]]));
                check_dimensions(fw, fh)?;
                let lct = bytes[pos + 9];
                pos += 10;
                if lct & 0x80 != 0 {
                    pos += 3 * (1usize << (usize::from(lct & 0x07) + 1));
                }
                if pos >= bytes.len() {
                    return Err(RenderError::InvalidImage);
                }
                // LZW minimum code size.
                pos += 1;
                skip_gif_sub_blocks(bytes, &mut pos)?;
                has_frame = true;
            }
            0x00 => pos += 1,
            _ => return Err(RenderError::InvalidImage),
        }
    }
    Err(RenderError::InvalidImage)
}

/// Validates RIFF/WEBP chunk structure and dimensions (VP8, VP8L, VP8X /
/// animated WebP), trimming any trailing bytes past the RIFF container length.
fn validate_webp(bytes: &[u8]) -> Result<&[u8], RenderError> {
    if bytes.len() < 20 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return Err(RenderError::InvalidImage);
    }
    let riff_size = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let end = 8usize
        .checked_add(riff_size)
        .filter(|&end| end >= 20 && end <= bytes.len())
        .ok_or(RenderError::InvalidImage)?;

    let first_fourcc = &bytes[12..16];
    let first_len = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
    if 20usize
        .checked_add(first_len)
        .is_none_or(|chunk_end| chunk_end > end)
    {
        return Err(RenderError::InvalidImage);
    }

    let (width, height) = match first_fourcc {
        b"VP8 " => {
            if first_len < 10 || bytes[20] & 1 != 0 || bytes[23..26] != [0x9d, 0x01, 0x2a] {
                return Err(RenderError::InvalidImage);
            }
            let w = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff);
            let h = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff);
            (w, h)
        }
        b"VP8L" => {
            if first_len < 5 || bytes[20] != 0x2f {
                return Err(RenderError::InvalidImage);
            }
            let bits = u32::from_le_bytes(bytes[21..25].try_into().unwrap());
            let w = (bits & 0x3fff) + 1;
            let h = ((bits >> 14) & 0x3fff) + 1;
            (w, h)
        }
        b"VP8X" => {
            if first_len != 10 {
                return Err(RenderError::InvalidImage);
            }
            let w =
                (u32::from(bytes[24]) | (u32::from(bytes[25]) << 8) | (u32::from(bytes[26]) << 16))
                    + 1;
            let h =
                (u32::from(bytes[27]) | (u32::from(bytes[28]) << 8) | (u32::from(bytes[29]) << 16))
                    + 1;
            (w, h)
        }
        _ => return Err(RenderError::InvalidImage),
    };
    check_dimensions(width, height)?;

    let mut offset = 12usize;
    let mut has_image_data = false;
    while offset < end {
        if offset + 8 > end {
            return Err(RenderError::InvalidImage);
        }
        let fourcc = &bytes[offset..offset + 4];
        let chunk_len =
            u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let payload_end = offset
            .checked_add(8)
            .and_then(|start| start.checked_add(chunk_len))
            .filter(|&chunk_end| chunk_end <= end)
            .ok_or(RenderError::InvalidImage)?;
        if matches!(fourcc, b"VP8 " | b"VP8L" | b"ANMF") {
            has_image_data = true;
        }
        let padded = payload_end.saturating_add(chunk_len & 1);
        offset = if padded <= end { padded } else { payload_end };
    }
    if !has_image_data {
        return Err(RenderError::InvalidImage);
    }
    Ok(&bytes[..end])
}

fn next_isobmff_box(
    slice: &[u8],
    offset: usize,
) -> Result<Option<([u8; 4], usize, usize)>, RenderError> {
    if offset == slice.len() {
        return Ok(None);
    }
    if offset + 8 > slice.len() {
        return Err(RenderError::InvalidImage);
    }
    let raw_size = u32::from_be_bytes(slice[offset..offset + 4].try_into().unwrap());
    let kind: [u8; 4] = slice[offset + 4..offset + 8].try_into().unwrap();
    let (payload_start, end) = match raw_size {
        0 => (offset + 8, slice.len()),
        1 => {
            if offset + 16 > slice.len() {
                return Err(RenderError::InvalidImage);
            }
            let large = u64::from_be_bytes(slice[offset + 8..offset + 16].try_into().unwrap());
            if large < 16 {
                return Err(RenderError::InvalidImage);
            }
            let len = usize::try_from(large).map_err(|_| RenderError::InvalidImage)?;
            let end = offset
                .checked_add(len)
                .filter(|&end| end <= slice.len())
                .ok_or(RenderError::InvalidImage)?;
            (offset + 16, end)
        }
        size if size >= 8 => {
            let end = offset
                .checked_add(size as usize)
                .filter(|&end| end <= slice.len())
                .ok_or(RenderError::InvalidImage)?;
            (offset + 8, end)
        }
        _ => return Err(RenderError::InvalidImage),
    };
    Ok(Some((kind, payload_start, end)))
}

fn sniff_isobmff_mime(bytes: &[u8]) -> Option<&'static str> {
    let Ok(Some((kind, payload_start, end))) = next_isobmff_box(bytes, 0) else {
        return None;
    };
    if &kind != b"ftyp" || end.saturating_sub(payload_start) < 8 {
        return None;
    }
    let payload = &bytes[payload_start..end];
    let major = &payload[..4];
    // Only recognize AVIF (`avif`/`avis`), which renders natively across
    // WKWebView, WebView2, and WebKitGTK. Require the major brand to be an
    // AVIF/HEIF image container brand so MP4/QuickTime videos (`isom`, `mp42`,
    // `qt  `) are never misidentified as images. HEIC/HEIF (`heic`/`heix`/
    // `hevc`/`heif` without AVIF) is intentionally excluded because Windows
    // WebView2 and Linux WebKitGTK cannot render HEIC in `<img>`.
    if !matches!(major, b"avif" | b"avis" | b"mif1" | b"msf1") {
        return None;
    }
    let is_avif = std::iter::once(major)
        .chain(payload[8..].chunks_exact(4))
        .any(|brand| matches!(brand, b"avif" | b"avis"));
    is_avif.then_some("image/avif")
}

fn is_valid_isobmff_box_type(kind: &[u8; 4]) -> bool {
    kind.iter().all(|&b| b.is_ascii_graphic() || b == b' ')
}

fn validate_isobmff_moov(moov: &[u8]) -> Result<usize, RenderError> {
    let mut offset = 0usize;
    let mut track_dims = 0usize;
    while let Some((kind, start, end)) = next_isobmff_box(moov, offset)? {
        if &kind == b"trak" {
            let trak = &moov[start..end];
            let mut toff = 0usize;
            while let Some((tkind, tstart, tend)) = next_isobmff_box(trak, toff)? {
                if &tkind == b"tkhd" {
                    let tkhd = &trak[tstart..tend];
                    if tkhd.len() >= 84 {
                        let version = tkhd[0];
                        let dim_offset = if version == 1 { 88 } else { 76 };
                        if dim_offset + 8 <= tkhd.len() {
                            let w = u32::from_be_bytes(
                                tkhd[dim_offset..dim_offset + 4].try_into().unwrap(),
                            ) >> 16;
                            let h = u32::from_be_bytes(
                                tkhd[dim_offset + 4..dim_offset + 8].try_into().unwrap(),
                            ) >> 16;
                            if w > 0 || h > 0 {
                                check_dimensions(w, h)?;
                                track_dims += 1;
                            }
                        }
                    }
                } else if &tkind == b"mdia" {
                    let mdia = &trak[tstart..tend];
                    let mut moff = 0usize;
                    while let Some((mkind, mstart, mend)) = next_isobmff_box(mdia, moff)? {
                        if &mkind == b"minf" {
                            let minf = &mdia[mstart..mend];
                            let mut ioff = 0usize;
                            while let Some((ikind, istart, iend)) = next_isobmff_box(minf, ioff)? {
                                if &ikind == b"stbl" {
                                    let stbl = &minf[istart..iend];
                                    let mut soff = 0usize;
                                    while let Some((skind, sstart, send)) =
                                        next_isobmff_box(stbl, soff)?
                                    {
                                        if &skind == b"stsd" {
                                            let stsd = &stbl[sstart..send];
                                            if stsd.len() >= 8 {
                                                let mut eoff = 8usize;
                                                while let Some((_, estart, eend)) =
                                                    next_isobmff_box(stsd, eoff)?
                                                {
                                                    let entry = &stsd[estart..eend];
                                                    if entry.len() >= 28 {
                                                        let w = u32::from(u16::from_be_bytes([
                                                            entry[24], entry[25],
                                                        ]));
                                                        let h = u32::from(u16::from_be_bytes([
                                                            entry[26], entry[27],
                                                        ]));
                                                        if w > 0 || h > 0 {
                                                            check_dimensions(w, h)?;
                                                            track_dims += 1;
                                                        }
                                                    }
                                                    eoff = eend;
                                                }
                                            }
                                        }
                                        soff = send;
                                    }
                                }
                                ioff = iend;
                            }
                        }
                        moff = mend;
                    }
                }
                toff = tend;
            }
        }
        offset = end;
    }
    Ok(track_dims)
}

fn validate_isobmff(bytes: &[u8]) -> Result<(&'static str, &[u8]), RenderError> {
    let mime = sniff_isobmff_mime(bytes).ok_or(RenderError::InvalidImage)?;
    let mut offset = 0usize;
    let mut saw_meta = false;
    let mut saw_moov = false;
    let mut saw_pixels = false;
    let mut ispe_count = 0usize;
    let mut track_dim_count = 0usize;

    while offset < bytes.len() {
        let complete =
            saw_pixels && ((saw_meta && ispe_count > 0) || (saw_moov && track_dim_count > 0));
        let Some((kind, payload_start, end)) = (match next_isobmff_box(bytes, offset) {
            Ok(Some((kind, payload_start, end))) => {
                // Once a complete image container (`meta`+`ispe` or `moov`+track
                // dimensions plus `mdat`/`idat`) has already been validated,
                // trim any trailing non-box bytes or unbounded trailing box.
                let raw_size = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap());
                if complete && (!is_valid_isobmff_box_type(&kind) || raw_size == 0) {
                    break;
                }
                Some((kind, payload_start, end))
            }
            Ok(None) => None,
            Err(_) if complete => break,
            Err(error) => return Err(error),
        }) else {
            break;
        };
        match &kind {
            b"mdat" => {
                if end > payload_start {
                    saw_pixels = true;
                }
            }
            b"moov" => {
                saw_moov = true;
                track_dim_count += validate_isobmff_moov(&bytes[payload_start..end])?;
            }
            b"meta" => {
                saw_meta = true;
                // `meta` is a FullBox: skip 4-byte version + flags.
                if payload_start + 4 > end {
                    return Err(RenderError::InvalidImage);
                }
                let meta_body = &bytes[payload_start + 4..end];
                let mut moff = 0usize;
                while let Some((mkind, mstart, mend)) = next_isobmff_box(meta_body, moff)? {
                    if &mkind == b"idat" && mend > mstart {
                        saw_pixels = true;
                    } else if &mkind == b"iprp" {
                        let iprp = &meta_body[mstart..mend];
                        let mut poff = 0usize;
                        while let Some((pkind, pstart, pend)) = next_isobmff_box(iprp, poff)? {
                            if &pkind == b"ipco" {
                                let ipco = &iprp[pstart..pend];
                                let mut coff = 0usize;
                                while let Some((ckind, cstart, cend)) =
                                    next_isobmff_box(ipco, coff)?
                                {
                                    if &ckind == b"ispe" {
                                        let ispe = &ipco[cstart..cend];
                                        if ispe.len() < 12 {
                                            return Err(RenderError::InvalidImage);
                                        }
                                        let width =
                                            u32::from_be_bytes(ispe[4..8].try_into().unwrap());
                                        let height =
                                            u32::from_be_bytes(ispe[8..12].try_into().unwrap());
                                        check_dimensions(width, height)?;
                                        ispe_count += 1;
                                    }
                                    coff = cend;
                                }
                            }
                            poff = pend;
                        }
                    }
                    moff = mend;
                }
            }
            _ => {}
        }
        offset = end;
    }

    let valid_still = saw_meta && ispe_count > 0;
    let valid_sequence = saw_moov && track_dim_count > 0;
    if saw_pixels && (valid_still || valid_sequence) {
        Ok((mime, &bytes[..offset]))
    } else {
        Err(RenderError::InvalidImage)
    }
}

fn validate_bmp(bytes: &[u8]) -> Result<&[u8], RenderError> {
    if bytes.len() < 26 || &bytes[..2] != b"BM" {
        return Err(RenderError::InvalidImage);
    }
    let file_size = u32::from_le_bytes(bytes[2..6].try_into().unwrap()) as usize;
    let pixel_offset = u32::from_le_bytes(bytes[10..14].try_into().unwrap()) as usize;
    let dib_size = u32::from_le_bytes(bytes[14..18].try_into().unwrap()) as usize;
    if !matches!(dib_size, 12 | 40 | 52 | 56 | 64 | 108 | 124) {
        return Err(RenderError::InvalidImage);
    }
    let header_end = 14usize
        .checked_add(dib_size)
        .filter(|&end| end <= bytes.len())
        .ok_or(RenderError::InvalidImage)?;
    if pixel_offset < header_end || pixel_offset >= bytes.len() {
        return Err(RenderError::InvalidImage);
    }
    if file_size > 0 && (file_size > bytes.len() || file_size <= pixel_offset) {
        return Err(RenderError::InvalidImage);
    }
    let (width, height) = if dib_size == 12 {
        (
            u32::from(u16::from_le_bytes([bytes[18], bytes[19]])),
            u32::from(u16::from_le_bytes([bytes[20], bytes[21]])),
        )
    } else {
        let w = i32::from_le_bytes(bytes[18..22].try_into().unwrap());
        let h = i32::from_le_bytes(bytes[22..26].try_into().unwrap());
        if w <= 0 || h == 0 {
            return Err(RenderError::InvalidImage);
        }
        (w as u32, h.unsigned_abs())
    };
    check_dimensions(width, height)?;
    let actual_end = if file_size > pixel_offset {
        file_size
    } else {
        bytes.len()
    };
    if dib_size >= 40 {
        let bpp = u16::from_le_bytes([bytes[28], bytes[29]]);
        let compression = u32::from_le_bytes(bytes[30..34].try_into().unwrap());
        if compression == 0 && matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
            let row_stride = (u64::from(width) * u64::from(bpp)).div_ceil(32) * 4;
            let min_pixels = row_stride.saturating_mul(u64::from(height));
            if ((actual_end - pixel_offset) as u64) < min_pixels {
                return Err(RenderError::InvalidImage);
            }
        }
    }
    Ok(&bytes[..actual_end])
}

fn validate_ico(bytes: &[u8]) -> Result<&[u8], RenderError> {
    if bytes.len() < 22
        || bytes[..2] != [0x00, 0x00]
        || !matches!(bytes[2..4], [0x01, 0x00] | [0x02, 0x00])
    {
        return Err(RenderError::InvalidImage);
    }
    let count = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
    if !(1..=256).contains(&count) {
        return Err(RenderError::InvalidImage);
    }
    let dir_end = 6 + count * 16;
    if dir_end > bytes.len() {
        return Err(RenderError::InvalidImage);
    }
    let mut ranges = Vec::with_capacity(count);
    for index in 0..count {
        let entry = &bytes[6 + index * 16..6 + (index + 1) * 16];
        let size = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        let end = offset
            .checked_add(size)
            .filter(|&end| size >= 16 && offset >= dir_end && end <= bytes.len())
            .ok_or(RenderError::InvalidImage)?;
        ranges.push((offset, end));
    }
    ranges.sort_unstable();
    ranges.dedup();
    for pair in ranges.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err(RenderError::InvalidImage);
        }
    }
    let max_end = ranges.last().map_or(dir_end, |&(_, end)| end);
    for (offset, end) in ranges {
        let sub = &bytes[offset..end];
        if sub.starts_with(b"\x89PNG\r\n\x1a\n") {
            validate_png(sub)?;
        } else {
            if sub.len() < 40 || u32::from_le_bytes(sub[..4].try_into().unwrap()) != 40 {
                return Err(RenderError::InvalidImage);
            }
            let w = i32::from_le_bytes(sub[4..8].try_into().unwrap());
            let h_total = i32::from_le_bytes(sub[8..12].try_into().unwrap());
            let h_abs = h_total.unsigned_abs();
            if w <= 0 || h_abs < 2 {
                return Err(RenderError::InvalidImage);
            }
            check_dimensions(w as u32, h_abs / 2)?;
        }
    }
    Ok(&bytes[..max_end])
}

fn image_error(error: image::ImageError) -> RenderError {
    match error {
        image::ImageError::Limits(_) => RenderError::TooLarge,
        _ => RenderError::InvalidImage,
    }
}

struct BoundedOutput {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl BoundedOutput {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
            exceeded: false,
        }
    }
}

impl Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            self.exceeded = true;
            return Err(io::Error::other("image output exceeds its limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn data_url(value: &str) -> Option<String> {
    let mut transcodes = MAX_DATA_TRANSCODES;
    data_url_with_budget(value, &mut transcodes)
}

pub(super) fn data_url_with_budget(value: &str, transcode_remaining: &mut usize) -> Option<String> {
    if value.len() > MAX_DATA_IMAGE_URL_BYTES || !value.get(..5)?.eq_ignore_ascii_case("data:") {
        return None;
    }
    let (metadata, data) = value[5..].split_once(',')?;
    let mut fields = metadata.split(';');
    let _mime = fields.next()?.trim();
    let encoded = fields
        .next_back()
        .is_some_and(|param| param.trim().eq_ignore_ascii_case("base64"));
    let bytes = if encoded {
        if data.bytes().any(|b| b.is_ascii_whitespace()) {
            let cleaned: String = data
                .chars()
                .filter(|ch| !ch.is_ascii_whitespace())
                .collect();
            STANDARD.decode(cleaned).ok()?
        } else {
            STANDARD.decode(data).ok()?
        }
    } else {
        percent_decode(data)?
    };
    let image = if let Some(mime) = sniff_upload_image_mime(&bytes) {
        validate_native(&bytes, mime).ok()?
    } else if fallback_raster_format(&bytes).is_some() {
        if *transcode_remaining == 0 {
            return None;
        }
        *transcode_remaining -= 1;
        decode_fallback_raster(&bytes, MAX_DATA_IMAGE_URL_BYTES, MAX_DATA_IMAGE_URL_BYTES).ok()?
    } else {
        let looks_like_xml = std::str::from_utf8(&bytes).is_ok_and(|text| {
            text.trim_start_matches(['\u{feff}', ' ', '\r', '\n', '\t'])
                .starts_with('<')
        });
        if !looks_like_xml || *transcode_remaining == 0 {
            return None;
        }
        *transcode_remaining -= 1;
        // `data:` SVG runs synchronously during HTML sanitization, so apply a
        // tighter input/pixel/node budget than async remote/cid SVG rasterization.
        rasterize_svg_with_limits(
            &bytes,
            256 * 1024,
            1024,
            1024 * 1024,
            MAX_DATA_SVG_EXPANDED_NODES,
            MAX_DATA_IMAGE_URL_BYTES,
        )
        .ok()?
    };
    let canonical = format!(
        "data:{};base64,{}",
        image.mime_type,
        STANDARD.encode(image.bytes)
    );
    (canonical.len() <= MAX_DATA_IMAGE_URL_BYTES).then_some(canonical)
}

pub(super) fn percent_decode(value: &str) -> Option<Vec<u8>> {
    let raw = value.as_bytes();
    let mut bytes = Vec::with_capacity(raw.len());
    let mut index = 0usize;
    while index < raw.len() {
        if raw[index] == b'%'
            && index + 2 < raw.len()
            && let (Some(high), Some(low)) = (
                (raw[index + 1] as char).to_digit(16),
                (raw[index + 2] as char).to_digit(16),
            )
        {
            bytes.push((high * 16 + low) as u8);
            index += 3;
        } else {
            bytes.push(raw[index]);
            index += 1;
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod remote_tests {
    use super::*;
    use image::{DynamicImage, Rgb, RgbImage};

    fn encoded(format: ImageFormat, width: u32, height: u32) -> Vec<u8> {
        let image = DynamicImage::ImageRgb8(RgbImage::from_pixel(width, height, Rgb([255, 0, 0])));
        let image = match format {
            ImageFormat::Ico => DynamicImage::ImageRgba8(image.into_rgba8()),
            ImageFormat::Hdr => DynamicImage::ImageRgb32F(image.into_rgb32f()),
            ImageFormat::Farbfeld => DynamicImage::ImageRgba16(image.into_rgba16()),
            _ => image,
        };
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, format).unwrap();
        let mut bytes = bytes.into_inner();
        if format == ImageFormat::Tga {
            // image-rs emits the v1 body. Add the standard v2 footer so that
            // detection does not mistake arbitrary short binary input for TGA.
            bytes.extend_from_slice(&[0; 8]);
            bytes.extend_from_slice(b"TRUEVISION-XFILE.\0");
        }
        bytes
    }

    fn isobmff_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = ((8 + payload.len()) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }

    fn synthetic_isobmff(major: &[u8; 4], width: u32, height: u32) -> Vec<u8> {
        let mut ftyp_payload = Vec::new();
        ftyp_payload.extend_from_slice(major);
        ftyp_payload.extend_from_slice(&0u32.to_be_bytes());
        ftyp_payload.extend_from_slice(b"mif1");
        ftyp_payload.extend_from_slice(major);

        let mut ispe_payload = vec![0, 0, 0, 0];
        ispe_payload.extend_from_slice(&width.to_be_bytes());
        ispe_payload.extend_from_slice(&height.to_be_bytes());
        let ispe = isobmff_box(b"ispe", &ispe_payload);
        let ipco = isobmff_box(b"ipco", &ispe);
        let iprp = isobmff_box(b"iprp", &ipco);
        let mut meta_payload = vec![0, 0, 0, 0];
        meta_payload.extend_from_slice(&iprp);
        let meta = isobmff_box(b"meta", &meta_payload);
        let mdat = isobmff_box(b"mdat", &[1, 2, 3, 4]);

        let mut out = isobmff_box(b"ftyp", &ftyp_payload);
        out.extend_from_slice(&meta);
        out.extend_from_slice(&mdat);
        out
    }

    #[test]
    fn remote_rasters_preserve_native_formats_and_transcode_non_native_ones() {
        for (format, expected_mime, preserved) in [
            (ImageFormat::Png, "image/png", true),
            (ImageFormat::Jpeg, "image/jpeg", true),
            (ImageFormat::Gif, "image/gif", true),
            (ImageFormat::WebP, "image/webp", true),
            (ImageFormat::Bmp, "image/bmp", true),
            (ImageFormat::Ico, "image/x-icon", true),
            (ImageFormat::Tiff, "image/png", false),
            (ImageFormat::Pnm, "image/png", false),
            (ImageFormat::Qoi, "image/png", false),
            (ImageFormat::Hdr, "image/png", false),
            (ImageFormat::Farbfeld, "image/png", false),
            (ImageFormat::Tga, "image/png", false),
        ] {
            let bytes = encoded(format, 3, 2);
            assert_eq!(remote_raster_format(&bytes), Some(format));
            let image =
                decode_remote_raster(&bytes).unwrap_or_else(|error| panic!("{format:?}: {error}"));
            let displayed = image::load_from_memory(&image.bytes).unwrap().to_rgb8();
            assert_eq!(displayed.dimensions(), (3, 2), "{format:?}");
            assert!(
                displayed
                    .pixels()
                    .all(|pixel| pixel[0] >= 250 && pixel[1] <= 5 && pixel[2] <= 5),
                "{format:?}"
            );
            assert_eq!(image.mime_type, expected_mime, "{format:?}");
            if preserved {
                assert_eq!(image.bytes, bytes, "{format:?}");
            }
            // A format signature cannot rescue a truncated image.
            assert!(
                decode_remote_raster(&bytes[..bytes.len() / 2]).is_err(),
                "{format:?}"
            );
        }
    }

    #[test]
    fn dds_dxt1_is_decoded_and_unsupported_compression_is_rejected() {
        let mut bytes = vec![0; 136];
        bytes[..4].copy_from_slice(b"DDS ");
        for (offset, value) in [
            (4, 124u32),
            (8, 0x1007),
            (12, 4),
            (16, 4),
            (76, 32),
            (80, 4),
            (108, 0x1000),
        ] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[84..88].copy_from_slice(b"DXT1");
        let image = decode_remote_raster(&bytes).unwrap();
        let displayed = image::load_from_memory(&image.bytes).unwrap().to_rgb8();
        assert_eq!(displayed.dimensions(), (4, 4));
        assert!(displayed.pixels().all(|pixel| pixel.0 == [0, 0, 0]));
        assert!(decode_remote_raster(&bytes[..135]).is_err());
        bytes[84..88].copy_from_slice(b"DXT9");
        assert!(decode_remote_raster(&bytes).is_err());
    }

    fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut bytes = (data.len() as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(data);
        let mut crc = u32::MAX;
        for byte in &bytes[4..] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320u32.wrapping_mul(crc & 1));
            }
        }
        bytes.extend_from_slice(&(!crc).to_be_bytes());
        bytes
    }

    #[test]
    fn apng_animation_chunks_are_preserved_across_reading_and_uploads() {
        let png = encoded(ImageFormat::Png, 3, 2);
        let mut apng = png[..33].to_vec();
        apng.extend(png_chunk(b"acTL", &[0, 0, 0, 1, 0, 0, 0, 0]));
        let mut control = vec![0; 26];
        control[4..8].copy_from_slice(&3u32.to_be_bytes());
        control[8..12].copy_from_slice(&2u32.to_be_bytes());
        control[20..22].copy_from_slice(&1u16.to_be_bytes());
        control[22..24].copy_from_slice(&10u16.to_be_bytes());
        apng.extend(png_chunk(b"fcTL", &control));
        apng.extend_from_slice(&png[33..]);
        let image = decode_remote_raster(&apng).unwrap();
        assert_eq!(image.mime_type, "image/png");
        assert!(image.bytes.windows(4).any(|part| part == b"acTL"));
        let inline = validate(&apng, "image/png").unwrap();
        assert_eq!(inline.mime_type, "image/png");
        assert!(inline.bytes.windows(4).any(|part| part == b"acTL"));
        let uploaded = validate_upload(&apng, "image/png").unwrap();
        assert_eq!(uploaded.mime_type, "image/png");
        assert!(uploaded.bytes.windows(4).any(|part| part == b"acTL"));
        assert!(decode_remote_raster(&apng[..apng.len() - 1]).is_err());
    }

    #[test]
    fn jpeg_with_wechat_md5_trailer_and_png_gif_webp_trailing_bytes_are_trimmed() {
        let jpeg = encoded(ImageFormat::Jpeg, 8, 6);
        let mut with_wechat_trailer = jpeg.clone();
        // Exact 24-byte trailer pattern appended after JPEG EOI (0xFF 0xD9) by WeChat.
        with_wechat_trailer.extend_from_slice(&[
            0x7e, 0xdd, 0x53, 0x09, 0x00, 0x00, 0x00, 0x00, 0x46, 0x34, 0xc2, 0x90, 0xa3, 0x6f,
            0x4d, 0xf2, 0x13, 0x9b, 0x28, 0x74, 0xe6, 0xac, 0xfb, 0x04,
        ]);
        let validated = validate(&with_wechat_trailer, "image/jpeg").unwrap();
        assert_eq!(validated.mime_type, "image/jpeg");
        assert_eq!(validated.bytes, jpeg);
        let uploaded = validate_upload(&with_wechat_trailer, "image/jpeg").unwrap();
        assert_eq!(uploaded.bytes, jpeg);

        for (format, mime) in [
            (ImageFormat::Png, "image/png"),
            (ImageFormat::Gif, "image/gif"),
            (ImageFormat::WebP, "image/webp"),
        ] {
            let base = encoded(format, 4, 4);
            let mut trailing = base.clone();
            trailing.extend_from_slice(b"<script>trailing()</script>");
            let cleaned = validate(&trailing, mime).unwrap();
            assert_eq!(cleaned.mime_type, mime);
            assert_eq!(cleaned.bytes, base);
        }
    }

    #[test]
    fn avif_isobmff_containers_validate_trim_and_exclude_heic() {
        let avif = synthetic_isobmff(b"avif", 640, 480);
        let decoded = decode_remote_image(&avif).unwrap();
        assert_eq!(decoded.mime_type, "image/avif");
        assert_eq!(decoded.bytes, avif);
        assert_eq!(sniff_upload_image_mime(&avif), Some("image/avif"));
        assert!(validate_upload(&avif, "image/avif").is_ok());
        assert!(validate_cached_image(&avif, "image/avif"));

        // M1: Trailing non-box junk and short padding after a complete AVIF are trimmed cleanly.
        for trailer in [
            b"<script>trailing()</script>".as_slice(),
            b"12345".as_slice(),
        ] {
            let mut with_trailer = avif.clone();
            with_trailer.extend_from_slice(trailer);
            let cleaned = decode_remote_image(&with_trailer).unwrap();
            assert_eq!(cleaned.mime_type, "image/avif");
            assert_eq!(cleaned.bytes, avif);
            assert!(!validate_cached_image(&with_trailer, "image/avif"));
        }

        // M2: HEIC/HEIF does not render on Windows WebView2 / Linux WebKitGTK and
        // must report UnsupportedType rather than passing through silently.
        let heic = synthetic_isobmff(b"heic", 1200, 900);
        assert_eq!(
            decode_remote_image(&heic).err(),
            Some(RemoteDecodeError::UnsupportedType)
        );
        assert_eq!(sniff_upload_image_mime(&heic), None);
        assert!(validate_upload(&heic, "image/heic").is_err());

        let huge_avif = synthetic_isobmff(b"avif", 8192, 8192);
        assert_eq!(
            decode_remote_image(&huge_avif).err(),
            Some(RemoteDecodeError::TooLarge)
        );

        // Sequence-only animated AVIF (`avis` + `moov`/`tkhd` + `mdat`) validates track dimensions.
        let make_avis = |w: u32, h: u32| {
            let mut ftyp_payload = Vec::new();
            ftyp_payload.extend_from_slice(b"avis");
            ftyp_payload.extend_from_slice(&0u32.to_be_bytes());
            ftyp_payload.extend_from_slice(b"msf1avis");
            let mut tkhd_payload = vec![0u8; 84];
            tkhd_payload[76..80].copy_from_slice(&(w << 16).to_be_bytes());
            tkhd_payload[80..84].copy_from_slice(&(h << 16).to_be_bytes());
            let tkhd = isobmff_box(b"tkhd", &tkhd_payload);
            let trak = isobmff_box(b"trak", &tkhd);
            let moov = isobmff_box(b"moov", &trak);
            let mdat = isobmff_box(b"mdat", &[1, 2, 3, 4]);
            let mut out = isobmff_box(b"ftyp", &ftyp_payload);
            out.extend_from_slice(&moov);
            out.extend_from_slice(&mdat);
            out
        };
        let avis = make_avis(320, 240);
        assert_eq!(decode_remote_image(&avis).unwrap().mime_type, "image/avif");
        let huge_avis = make_avis(8192, 8192);
        assert_eq!(
            decode_remote_image(&huge_avis).err(),
            Some(RemoteDecodeError::TooLarge)
        );

        // MP4 video (`mp42` major brand with `hevc` compatible brand) is never misidentified.
        let mp4 = synthetic_isobmff(b"mp42", 1920, 1080);
        assert_eq!(sniff_isobmff_mime(&mp4), None);
        assert_eq!(sniff_attachment_image_mime(&mp4), None);
        assert_eq!(
            decode_remote_image(&mp4).err(),
            Some(RemoteDecodeError::InvalidImage)
        );
    }

    #[test]
    fn only_images_withheld_for_their_size_count_as_oversized() {
        use OversizedReason::{FileSize, Resolution};

        let png = |width: u32, height: u32| {
            let mut bytes = encoded(ImageFormat::Png, 1, 1);
            bytes[16..20].copy_from_slice(&width.to_be_bytes());
            bytes[20..24].copy_from_slice(&height.to_be_bytes());
            bytes
        };
        let mut jpeg = encoded(ImageFormat::Jpeg, 8, 8);
        let frame = jpeg
            .windows(2)
            .position(|marker| marker == [0xff, 0xc0])
            .unwrap();
        jpeg[frame + 5..frame + 9].copy_from_slice(&[0x20, 0x00, 0x20, 0x00]);
        let mut gif = encoded(ImageFormat::Gif, 1, 1);
        gif[6..10].copy_from_slice(&[0x00, 0x20, 0x00, 0x20]);
        let mut bmp = encoded(ImageFormat::Bmp, 1, 1);
        bmp[18..22].copy_from_slice(&8192i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&8192i32.to_le_bytes());
        let mut webp = encoded(ImageFormat::WebP, 1, 1);
        assert_eq!(&webp[12..16], b"VP8L");
        webp[21..25].copy_from_slice(&(8191u32 | (8191 << 14)).to_le_bytes());
        // The software decoders stop at fewer pixels: an A3 scan at 300 dpi is
        // already too much for them. Its own type is reported, not PNG.
        let tiff = |width: u32, height: u32| {
            let mut bytes = b"II*\0\x08\0\0\0\x08\0".to_vec();
            for (tag, value) in [
                (256u16, width),
                (257, height),
                (258, 8),
                (259, 1),
                (262, 1),
                (273, 8),
                (278, height),
                (279, width * height),
            ] {
                bytes.extend(tag.to_le_bytes());
                bytes.extend(4u16.to_le_bytes());
                bytes.extend(1u32.to_le_bytes());
                bytes.extend(value.to_le_bytes());
            }
            bytes.extend([0; 4]);
            bytes
        };
        for (bytes, mime) in [
            (png(6000, 6001), "image/png"),
            (png(MAX_IMAGE_DIMENSION + 1, 1), "image/png"),
            (jpeg, "image/jpeg"),
            (gif, "image/gif"),
            (bmp, "image/bmp"),
            (webp, "image/webp"),
            (synthetic_isobmff(b"avif", 8192, 8192), "image/avif"),
            (tiff(3508, 4961), "image/tiff"),
            (b"P6\n5000 4000\n255\n".to_vec(), "image/x-portable-anymap"),
        ] {
            assert_eq!(oversized(&bytes), Some((Resolution, mime)), "{mime}");
            assert_eq!(
                validate(&bytes, mime).err(),
                Some(RenderError::TooLarge),
                "{mime}"
            );
        }

        for (bytes, what) in [
            (png(6000, 6000), "at the limit"),
            (tiff(3000, 4000), "a scan the decoder accepts"),
            (png(0, 9000), "no pixels"),
            (png(9000, 9000)[..20].to_vec(), "a cut header"),
            (
                synthetic_isobmff(b"heic", 9000, 9000),
                "an unsupported type",
            ),
            (
                br#"<svg xmlns="http://www.w3.org/2000/svg" width="90000" height="90000"/>"#
                    .to_vec(),
                "a vector image",
            ),
            (b"BM is how this text starts".to_vec(), "no image"),
            (Vec::new(), "nothing"),
        ] {
            assert_eq!(oversized(&bytes), None, "{what}");
        }

        // A file can also be too large whatever its resolution is.
        let mut heavy = png(10, 10)[..33].to_vec();
        heavy.extend((MAX_INLINE_IMAGE_BYTES as u32).to_be_bytes());
        heavy.extend(b"IDAT");
        heavy.resize(heavy.len() + MAX_INLINE_IMAGE_BYTES + 4, 0);
        heavy.extend(png_chunk(b"IEND", b""));
        assert_eq!(oversized(&heavy), Some((FileSize, "image/png")));
        assert_eq!(
            validate(&heavy, "image/png").err(),
            Some(RenderError::TooLarge)
        );
    }

    #[test]
    fn uncompressed_tga_v2_is_not_hijacked_as_ico_and_ico_and_bmp_guards_hold() {
        // Uncompressed 2x2 true-color TGA v2 starts with 00 00 02 00 00 00 (same prefix as CUR).
        let mut tga = vec![0u8; 18];
        tga[2] = 2; // uncompressed true-color
        tga[12..14].copy_from_slice(&2u16.to_le_bytes());
        tga[14..16].copy_from_slice(&2u16.to_le_bytes());
        tga[16] = 24;
        tga.extend_from_slice(&[0, 0, 255].repeat(4));
        tga.extend_from_slice(&[0; 8]);
        tga.extend_from_slice(b"TRUEVISION-XFILE.\0");
        assert_eq!(sniff_upload_image_mime(&tga), None);
        let decoded = decode_remote_raster(&tga).unwrap();
        assert_eq!(decoded.mime_type, "image/png");

        // ICO trailing junk is stripped.
        let ico = encoded(ImageFormat::Ico, 4, 4);
        let mut ico_trailing = ico.clone();
        ico_trailing.extend_from_slice(b"<script>bad()</script>");
        let cleaned = validate(&ico_trailing, "image/x-icon").unwrap();
        assert_eq!(cleaned.mime_type, "image/x-icon");
        assert_eq!(cleaned.bytes, ico);

        // M4: ICO with 256 duplicate directory entries pointing to one PNG
        // validates once in O(bytes), while partially overlapping ranges fail.
        let png_payload = encoded(ImageFormat::Png, 4, 4);
        let dir_end = 6 + 256 * 16;
        let mut dup_ico = Vec::with_capacity(dir_end + png_payload.len());
        dup_ico.extend_from_slice(&[0x00, 0x00, 0x01, 0x00]);
        dup_ico.extend_from_slice(&256u16.to_le_bytes());
        for _ in 0..256 {
            dup_ico.extend_from_slice(&[4, 4, 0, 0, 1, 0, 32, 0]);
            dup_ico.extend_from_slice(&(png_payload.len() as u32).to_le_bytes());
            dup_ico.extend_from_slice(&(dir_end as u32).to_le_bytes());
        }
        dup_ico.extend_from_slice(&png_payload);
        assert_eq!(validate(&dup_ico, "image/x-icon").unwrap().bytes, dup_ico);

        let mut overlap_ico = Vec::new();
        overlap_ico.extend_from_slice(&[0x00, 0x00, 0x01, 0x00, 2, 0]);
        let overlap_dir_end = 6 + 2 * 16;
        // Entry 0: [overlap_dir_end .. overlap_dir_end + png_len]
        overlap_ico.extend_from_slice(&[4, 4, 0, 0, 1, 0, 32, 0]);
        overlap_ico.extend_from_slice(&(png_payload.len() as u32).to_le_bytes());
        overlap_ico.extend_from_slice(&(overlap_dir_end as u32).to_le_bytes());
        // Entry 1: partially overlaps Entry 0 starting 4 bytes inside it.
        overlap_ico.extend_from_slice(&[4, 4, 0, 0, 1, 0, 32, 0]);
        overlap_ico.extend_from_slice(&(png_payload.len() as u32).to_le_bytes());
        overlap_ico.extend_from_slice(&((overlap_dir_end + 4) as u32).to_le_bytes());
        overlap_ico.extend_from_slice(&png_payload);
        overlap_ico.extend_from_slice(&[0u8; 4]);
        assert!(validate(&overlap_ico, "image/x-icon").is_err());

        // Plain text starting with "BM" and truncated uncompressed BMPs are rejected.
        assert_eq!(sniff_attachment_image_mime(b"BM25 ranking notes"), None);
        let mut fake_bmp = vec![0u8; 60];
        fake_bmp[..2].copy_from_slice(b"BM");
        fake_bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
        fake_bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        fake_bmp[18..22].copy_from_slice(&5000i32.to_le_bytes());
        fake_bmp[22..26].copy_from_slice(&5000i32.to_le_bytes());
        fake_bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        assert!(validate(&fake_bmp, "image/bmp").is_err());
    }

    #[test]
    fn inline_and_data_svg_with_filters_rasterize_to_png() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
            <defs><filter id="shadow"><feDropShadow dx="1" dy="1" stdDeviation="1"/></filter></defs>
            <rect width="6" height="6" fill="red" filter="url(#shadow)"/>
        </svg>"#;
        let inline = validate(svg, "image/svg+xml").unwrap();
        assert_eq!(inline.mime_type, "image/png");
        let rgba = image::load_from_memory(&inline.bytes).unwrap().into_rgba8();
        assert_eq!(rgba.dimensions(), (8, 8));

        let folded_b64 = format!(
            "{}\r\n{}",
            &STANDARD.encode(svg)[..20],
            &STANDARD.encode(svg)[20..]
        );
        let data = data_url(&format!(
            "data:image/svg+xml;charset=utf-8;base64,{folded_b64}"
        ))
        .expect("folded data svg rasterizes");
        assert!(data.starts_with("data:image/png;base64,"));
        assert!(!data.contains("image/svg"));
    }

    #[test]
    fn svg_rejects_pattern_filter_bypass_oversized_pattern_and_use_bomb() {
        // B1: Expensive filter hidden inside a <pattern> paint server must be rejected.
        let pattern_filter = br#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">
            <defs>
                <filter id="slow"><feMorphology operator="dilate" radius="40"/></filter>
                <pattern id="p" width="16" height="16" patternUnits="userSpaceOnUse">
                    <rect width="16" height="16" fill="red" filter="url(#slow)"/>
                </pattern>
            </defs>
            <rect width="64" height="64" fill="url(#p)"/>
        </svg>"#;
        assert_eq!(
            decode_remote_image(pattern_filter).err(),
            Some(RemoteDecodeError::InvalidImage)
        );
        assert!(validate(pattern_filter, "image/svg+xml").is_err());

        // B1 (turbulence inside pattern stroke): also rejected.
        let pattern_turbulence =
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">
            <defs>
                <filter id="turb"><feTurbulence baseFrequency="0.05" numOctaves="4"/></filter>
                <pattern id="p" width="16" height="16" patternUnits="userSpaceOnUse">
                    <rect width="16" height="16" fill="blue" filter="url(#turb)"/>
                </pattern>
            </defs>
            <rect width="64" height="64" fill="none" stroke="url(#p)" stroke-width="4"/>
        </svg>"#;
        assert_eq!(
            decode_remote_image(pattern_turbulence).err(),
            Some(RemoteDecodeError::InvalidImage)
        );

        // B2: Huge <pattern> tile (direct or via scale transform) must fail without OOM.
        let huge_pattern = br#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">
            <defs>
                <pattern id="big" width="8192" height="8192" patternUnits="userSpaceOnUse">
                    <rect width="10" height="10" fill="green"/>
                </pattern>
            </defs>
            <rect width="64" height="64" fill="url(#big)"/>
        </svg>"#;
        assert_eq!(
            decode_remote_image(huge_pattern).err(),
            Some(RemoteDecodeError::TooLarge)
        );

        let scaled_pattern = br#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">
            <defs>
                <pattern id="scaled" width="64" height="64" patternUnits="userSpaceOnUse" patternTransform="scale(200)">
                    <rect width="10" height="10" fill="green"/>
                </pattern>
            </defs>
            <rect width="64" height="64" fill="url(#scaled)"/>
        </svg>"#;
        assert_eq!(
            decode_remote_image(scaled_pattern).err(),
            Some(RemoteDecodeError::TooLarge)
        );

        // B3: 16-level doubling <use> tree bomb (2^16 = 65,536 expanded nodes) must be rejected.
        let mut use_bomb = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><defs><rect id="u0" width="4" height="4" fill="red"/>"#,
        );
        for level in 1..=16 {
            use_bomb.push_str(&format!(
                r##"<g id="u{level}"><use href="#u{prev}"/><use href="#u{prev}"/></g>"##,
                prev = level - 1
            ));
        }
        use_bomb.push_str(r##"</defs><use href="#u16"/></svg>"##);
        assert_eq!(
            decode_remote_image(use_bomb.as_bytes()).err(),
            Some(RemoteDecodeError::TooLarge)
        );
        assert!(validate(use_bomb.as_bytes(), "image/svg+xml").is_err());

        // B3 (wide shallow fan-out): 8-level 10x <use> bomb (10^8 nodes at depth ~18)
        // must be rejected before usvg::Tree::from_xmltree expands it.
        let mut wide_bomb = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><defs><rect id="w0" width="4" height="4" fill="red"/>"#,
        );
        for level in 1..=8 {
            wide_bomb.push_str(&format!(r#"<g id="w{level}">"#));
            for _ in 0..10 {
                wide_bomb.push_str(&format!(r##"<use href="#w{prev}"/>"##, prev = level - 1));
            }
            wide_bomb.push_str("</g>");
        }
        wide_bomb.push_str(r##"</defs><use href="#w8"/></svg>"##);
        assert_eq!(
            decode_remote_image(wide_bomb.as_bytes()).err(),
            Some(RemoteDecodeError::TooLarge)
        );

        // Safe small <pattern> still rasterizes cleanly.
        let safe_pattern = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">
            <defs>
                <pattern id="ok" width="8" height="8" patternUnits="userSpaceOnUse">
                    <rect width="4" height="4" fill="red"/>
                </pattern>
            </defs>
            <rect width="16" height="16" fill="url(#ok)"/>
        </svg>"#;
        assert_eq!(
            decode_remote_image(safe_pattern).unwrap().mime_type,
            "image/png"
        );

        // Per-document `data:` transcode budget caps synchronous SVG/fallback transcodes
        // without blocking lightweight native passthrough `data:` images.
        let svg_uri = format!(
            "data:image/svg+xml;base64,{}",
            STANDARD.encode(safe_pattern)
        );
        let png_uri = format!(
            "data:image/png;base64,{}",
            STANDARD.encode(encoded(ImageFormat::Png, 2, 2))
        );
        let mut budget = MAX_DATA_TRANSCODES;
        for _ in 0..MAX_DATA_TRANSCODES {
            assert!(data_url_with_budget(&svg_uri, &mut budget).is_some());
        }
        assert_eq!(budget, 0);
        assert!(data_url_with_budget(&svg_uri, &mut budget).is_none());
        assert!(data_url_with_budget(&png_uri, &mut budget).is_some());
    }

    #[test]
    fn long_screenshots_up_to_32768px_pass_while_pixel_bombs_fail() {
        let tall = encoded(ImageFormat::Png, 16, 12_000);
        let ok = validate(&tall, "image/png").unwrap();
        assert_eq!(ok.mime_type, "image/png");
        assert_eq!(ok.bytes, tall);

        let too_tall = encoded(ImageFormat::Png, 1, MAX_IMAGE_DIMENSION + 1);
        assert_eq!(
            validate(&too_tall, "image/png").err(),
            Some(RenderError::TooLarge)
        );
    }

    #[test]
    fn malformed_ambiguous_and_unsupported_bytes_do_not_become_images() {
        for bytes in [
            b"<html><img src='private'></html>".as_slice(),
            b"<svg xmlns='http://www.w3.org/2000/svg'/>".as_slice(),
            b"BMnot a bitmap".as_slice(),
            b"qoifnot an image".as_slice(),
            b"\x76\x2f\x31\x01unsupported exr".as_slice(),
            b"\0\0\0\x20ftypavifunsupported avif".as_slice(),
        ] {
            assert!(decode_remote_raster(bytes).is_err());
        }
        // Empty and HTML responses are invalid image data, not unsupported
        // image formats; known unsupported image containers stay distinct.
        assert_eq!(
            decode_remote_image(b"").err(),
            Some(RemoteDecodeError::InvalidImage)
        );
        assert_eq!(
            decode_remote_image(b"<html>not an image</html>").err(),
            Some(RemoteDecodeError::InvalidImage)
        );
        assert_eq!(
            decode_remote_image(b"\xff\x0ajpeg-xl").err(),
            Some(RemoteDecodeError::UnsupportedType)
        );
        assert_eq!(
            decode_remote_image(b"\x76\x2f\x31\x01unsupported exr").err(),
            Some(RemoteDecodeError::UnsupportedType)
        );
        let tga = encoded(ImageFormat::Tga, 3, 2);
        assert!(remote_raster_format(&tga[..tga.len() - 26]).is_none());
        assert!(remote_raster_format(b"\x76\x2f\x31\x01unsupported exr").is_none());
    }

    #[test]
    fn dimensions_and_pixel_budget_are_checked_for_new_decoders() {
        for format in [
            ImageFormat::Bmp,
            ImageFormat::Tiff,
            ImageFormat::Pnm,
            ImageFormat::Qoi,
            ImageFormat::Hdr,
            ImageFormat::Farbfeld,
            ImageFormat::Tga,
        ] {
            let bytes = encoded(format, MAX_IMAGE_DIMENSION + 1, 1);
            assert!(
                matches!(decode_remote_raster(&bytes), Err(RenderError::TooLarge)),
                "{format:?}"
            );
        }
        // The dimensions fit individually, but allocating their pixel matrix
        // exceeds the Tier B fallback budget (16 MP / 64 MiB). No pixel payload
        // is needed to reject these headers.
        assert!(matches!(
            decode_remote_raster(b"P6\n5000 5000\n255\n"),
            Err(RenderError::TooLarge)
        ));
        assert!(matches!(
            decode_remote_raster(b"P6\n8192 8192\n255\n"),
            Err(RenderError::TooLarge)
        ));
        assert!(matches!(
            decode_remote_raster(&vec![0; MAX_REMOTE_IMAGE_INPUT_BYTES + 1]),
            Err(RenderError::TooLarge)
        ));
    }

    #[test]
    fn normalized_output_has_a_hard_byte_bound() {
        let mut output = BoundedOutput::new(64);
        let pixels = vec![255; 4 * 4 * 4];
        assert!(
            image::codecs::png::PngEncoder::new(&mut output)
                .write_image(&pixels, 4, 4, image::ExtendedColorType::Rgba8)
                .is_err()
        );
        assert!(output.exceeded);
        assert!(output.bytes.len() <= 64);
    }
}
