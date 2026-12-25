//! Account custom icon validation, raster normalization, and DB encoding.
//!
//! Three custom icon kinds are supported alongside the default provider logo /
//! initial fallback:
//! - `preset`: one of a curated whitelist of built-in semantic icons.
//! - `emoji`: a short user-chosen emoji grapheme.
//! - `custom`: a user-uploaded image stored in `BlobStore` (raster images are
//!   center-cropped and resized to 128x128 PNG, stripping EXIF metadata; SVGs
//!   are validated with `crate::ai::icons::valid_svg` and never injected into
//!   the DOM as markup).

use std::io::Cursor;

use base64::Engine;
use image::{ImageFormat, ImageReader, Limits, imageops::FilterType};

use crate::{AppError, ErrorCode, accounts::types::AccountIcon};

/// Maximum raw upload size accepted from the client (2 MiB).
pub(crate) const MAX_UPLOAD_BYTES: usize = 2 * 1024 * 1024;
/// Maximum pixel dimension allowed before decoding (guards against decompression bombs).
const MAX_DECODE_DIMENSION: u32 = 4096;
/// Maximum decoder allocation budget (64 MiB).
const MAX_DECODE_ALLOC_BYTES: u64 = 64 * 1024 * 1024;
/// Output square size for normalized raster icons.
const TARGET_ICON_SIZE: u32 = 128;
/// Maximum UTF-8 byte length for an emoji icon (covers ZWJ sequences / flags / skin tones).
const MAX_EMOJI_BYTES: usize = 32;
/// Maximum Unicode scalar values in an emoji icon.
const MAX_EMOJI_SCALARS: usize = 8;

/// Curated whitelist of built-in semantic icon identifiers.
/// Keep in sync with `frontend/src/features/accounts/account-icon-presets.ts`.
pub(crate) const PRESET_ICON_IDS: &[&str] = &[
    "briefcase",
    "building",
    "user",
    "home",
    "graduation",
    "book",
    "code",
    "terminal",
    "credit-card",
    "wallet",
    "shopping-bag",
    "package",
    "globe",
    "cloud",
    "shield",
    "lock",
    "star",
    "heart",
    "bookmark",
    "bell",
    "rocket",
    "plane",
    "music",
    "game",
    "camera",
    "palette",
    "coffee",
    "leaf",
    "flame",
    "bolt",
    "mail",
    "sparkles",
];

pub(crate) fn is_valid_preset_id(id: &str) -> bool {
    PRESET_ICON_IDS.contains(&id)
}

pub(crate) fn validate_preset_id(id: &str) -> Result<String, AppError> {
    let trimmed = id.trim();
    if is_valid_preset_id(trimmed) {
        Ok(trimmed.to_owned())
    } else {
        Err(AppError::validation("icon"))
    }
}

pub(crate) fn validate_emoji(value: &str) -> Result<String, AppError> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_EMOJI_BYTES
        || trimmed.chars().count() > MAX_EMOJI_SCALARS
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(AppError::validation("icon"));
    }
    Ok(trimmed.to_owned())
}

/// Decodes a base64-encoded image upload and normalizes it into safe bytes + MIME type.
pub(crate) fn normalize_uploaded_icon_base64(
    data_base64: &str,
) -> Result<(Vec<u8>, &'static str), AppError> {
    let trimmed = data_base64.trim();
    // Base64 expands 3 bytes into 4 chars; reject oversized strings before decoding.
    if trimmed.is_empty() || trimmed.len() > (MAX_UPLOAD_BYTES / 3 + 2) * 4 {
        return Err(AppError::validation("icon"));
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .map_err(|_| AppError::validation("icon"))?;
    normalize_uploaded_icon_bytes(&raw)
}

/// Validates and normalizes raw uploaded image bytes.
/// - Safe SVG documents (≤ 64 KiB, no `<script>` / `<foreignObject>` / DTD) are kept as `image/svg+xml`.
/// - Raster images (PNG, JPEG, WebP, GIF, BMP, ICO) are center-cropped to square,
///   resized to 128×128, and re-encoded as `image/png` (stripping EXIF metadata).
pub(crate) fn normalize_uploaded_icon_bytes(
    raw: &[u8],
) -> Result<(Vec<u8>, &'static str), AppError> {
    if raw.is_empty() || raw.len() > MAX_UPLOAD_BYTES {
        return Err(AppError::validation("icon"));
    }

    // Check SVG first when the payload looks like XML/SVG text.
    let leading = raw
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .take(5)
        .collect::<Vec<_>>();
    if leading.starts_with(b"<svg") || leading.starts_with(b"<?xml") {
        if crate::ai::icons::valid_svg(raw) {
            return Ok((raw.to_vec(), "image/svg+xml"));
        }
        return Err(AppError::validation("icon"));
    }

    let mut reader = ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .map_err(|_| AppError::validation("icon"))?;
    let Some(format) = reader.format() else {
        return Err(AppError::validation("icon"));
    };
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::WebP
            | ImageFormat::Gif
            | ImageFormat::Bmp
            | ImageFormat::Ico
    ) {
        return Err(AppError::validation("icon"));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_DIMENSION);
    limits.max_image_height = Some(MAX_DECODE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits);

    let decoded = reader.decode().map_err(|_| AppError::validation("icon"))?;
    let width = decoded.width();
    let height = decoded.height();
    if width == 0 || height == 0 {
        return Err(AppError::validation("icon"));
    }
    let side = width.min(height);
    let x = (width - side) / 2;
    let y = (height - side) / 2;
    let cropped = decoded.crop_imm(x, y, side, side);
    let resized = if side == TARGET_ICON_SIZE {
        cropped
    } else {
        cropped.resize_exact(TARGET_ICON_SIZE, TARGET_ICON_SIZE, FilterType::Lanczos3)
    };
    let mut encoded = Vec::new();
    resized
        .write_to(&mut Cursor::new(&mut encoded), ImageFormat::Png)
        .map_err(|_| AppError::new(ErrorCode::Internal))?;
    Ok((encoded, "image/png"))
}

/// Decodes the 4 icon columns on `accounts` into the public `Option<AccountIcon>`.
pub(crate) fn decode_icon_columns(
    custom_icon: Option<&str>,
    blob_hash: Option<&str>,
    blob_mime: Option<&str>,
) -> Option<AccountIcon> {
    let raw = custom_icon?.trim();
    if let Some(id) = raw.strip_prefix("preset:") {
        return (!id.is_empty()).then(|| AccountIcon::Preset { id: id.to_owned() });
    }
    if let Some(value) = raw.strip_prefix("emoji:") {
        return (!value.is_empty()).then(|| AccountIcon::Emoji {
            value: value.to_owned(),
        });
    }
    if raw == "blob" {
        let hash = blob_hash?.trim();
        let mime = blob_mime?.trim();
        if !hash.is_empty() && !mime.is_empty() {
            return Some(AccountIcon::Custom {
                hash: hash.to_owned(),
                mime_type: mime.to_owned(),
            });
        }
    }
    None
}

/// Encodes `Option<&AccountIcon>` + optional blob size into the 4 DB columns.
pub(crate) fn encode_icon_columns(
    icon: Option<&AccountIcon>,
    blob_size: Option<u64>,
) -> (Option<String>, Option<String>, Option<String>, Option<i64>) {
    match icon {
        None => (None, None, None, None),
        Some(AccountIcon::Preset { id }) => (Some(format!("preset:{id}")), None, None, None),
        Some(AccountIcon::Emoji { value }) => (Some(format!("emoji:{value}")), None, None, None),
        Some(AccountIcon::Custom { hash, mime_type }) => (
            Some("blob".to_owned()),
            Some(hash.clone()),
            Some(mime_type.clone()),
            blob_size.and_then(|s| i64::try_from(s).ok()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_rectangular_png_to_128_square() {
        let img = image::RgbaImage::from_pixel(200, 100, image::Rgba([37, 99, 235, 255]));
        let mut raw = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut raw), ImageFormat::Png)
            .unwrap();
        let (out, mime) = normalize_uploaded_icon_bytes(&raw).unwrap();
        assert_eq!(mime, "image/png");
        let parsed = image::load_from_memory(&out).unwrap();
        assert_eq!((parsed.width(), parsed.height()), (128, 128));
    }

    #[test]
    fn accepts_safe_svg_and_rejects_script_svg() {
        let good = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="10"/></svg>"#;
        let (out, mime) = normalize_uploaded_icon_bytes(good).unwrap();
        assert_eq!(mime, "image/svg+xml");
        assert_eq!(out, good);

        let evil = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
        assert!(normalize_uploaded_icon_bytes(evil).is_err());
    }

    #[test]
    fn validates_presets_and_emojis() {
        assert_eq!(validate_preset_id("briefcase").unwrap(), "briefcase");
        assert!(validate_preset_id("not-a-preset").is_err());

        assert_eq!(validate_emoji("💼").unwrap(), "💼");
        assert_eq!(validate_emoji(" 🎓 ").unwrap(), "🎓");
        assert!(validate_emoji("").is_err());
        assert!(validate_emoji("hello world").is_err());
        assert!(validate_emoji("123456789").is_err());
    }
}
