//! Declarative self-hosted Web instance brand identity and `/custom/*` assets.
//!
//! Lets self-hosted or derivative deployments (see `TRADEMARKS.md`) configure
//! brand name, document title, description, icons, and social preview image
//! without forking the frontend or injecting `<script>` / `<style>` tags.

use std::collections::HashMap;
use std::convert::Infallible;
use std::fs;
use std::future::{Ready, ready};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::body::Body;
use axum::response::Response;
use bytes::Bytes;
use http::{Method, Request, StatusCode, header};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::Service;

const MAX_CUSTOM_ASSET_BYTES: u64 = 16 * 1024 * 1024;

/// Strict sandbox CSP for allowlisted `/custom/*` brand image responses so even
/// direct top-level navigation to an `.svg` icon can never execute script on
/// the main MailX origin.
pub const CUSTOM_ASSET_CSP: &str =
    "default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'; sandbox";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomBrandAsset {
    pub bytes: Bytes,
    pub content_type: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebBrandingDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brand_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_dark_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apple_touch_icon_url: Option<String>,
}

impl WebBrandingDto {
    pub fn is_empty(&self) -> bool {
        self.app_title.is_none()
            && self.brand_name.is_none()
            && self.icon_url.is_none()
            && self.icon_dark_url.is_none()
            && self.apple_touch_icon_url.is_none()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebBrandingConfig {
    pub custom_static_dir: Option<PathBuf>,
    pub brand_name: Option<String>,
    pub app_title: Option<String>,
    pub app_description: Option<String>,
    pub icon_url: Option<String>,
    pub icon_dark_url: Option<String>,
    pub apple_touch_icon_url: Option<String>,
    pub og_image_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedWebBranding {
    pub dto: Option<WebBrandingDto>,
    pub brand_name: Option<String>,
    pub app_description: Option<String>,
    pub og_image_url: Option<String>,
    /// Startup-loaded allowlist of explicitly configured `/custom/<file>` image
    /// assets. Unlisted paths in `MAILX_CUSTOM_STATIC_DIR` are never served.
    pub assets: HashMap<String, CustomBrandAsset>,
}

impl ResolvedWebBranding {
    pub fn has_head_overrides(&self) -> bool {
        self.app_description.is_some()
            || self.og_image_url.is_some()
            || self.dto.as_ref().is_some_and(|d| {
                d.app_title.is_some()
                    || d.icon_url.is_some()
                    || d.icon_dark_url.is_some()
                    || d.apple_touch_icon_url.is_some()
            })
    }
}

pub fn validate_plain_text(raw: &str, name: &str, max_chars: usize) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() || s.chars().any(char::is_control) || s.chars().count() > max_chars {
        return Err(format!(
            "{name} must be 1..={max_chars} printable characters"
        ));
    }
    Ok(s.to_owned())
}

fn image_mime_checked(url: &str) -> Option<&'static str> {
    let ext = url
        .split('?')
        .next()?
        .rsplit_once('.')
        .map(|(_, ext)| ext)?;
    if ext.eq_ignore_ascii_case("png") {
        Some("image/png")
    } else if ext.eq_ignore_ascii_case("webp") {
        Some("image/webp")
    } else if ext.eq_ignore_ascii_case("svg") {
        Some("image/svg+xml")
    } else if ext.eq_ignore_ascii_case("ico") {
        Some("image/x-icon")
    } else if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
        Some("image/jpeg")
    } else {
        None
    }
}

fn validate_custom_path(raw: &str, name: &str, has_dir: bool) -> Result<String, String> {
    if !has_dir {
        return Err(format!("{name} requires MAILX_CUSTOM_STATIC_DIR"));
    }
    let s = raw.trim();
    let Some(rest) = s.strip_prefix("/custom/") else {
        return Err(format!("{name} must start with '/custom/'"));
    };
    if rest.is_empty()
        || rest.ends_with('/')
        || s.chars()
            .any(|c| c.is_control() || matches!(c, '?' | '#' | '\\'))
        || rest
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(format!("{name} must be a normalized '/custom/<file>' path"));
    }
    if image_mime_checked(s).is_none() {
        return Err(format!(
            "{name} must reference an allowed image extension (.png, .webp, .svg, .ico, .jpg, .jpeg)"
        ));
    }
    Ok(s.to_owned())
}

impl WebBrandingConfig {
    pub fn from_lookup<F: Fn(&str) -> Option<String>>(get: &F) -> Result<Self, String> {
        let custom_static_dir = get("MAILX_CUSTOM_STATIC_DIR").map(PathBuf::from);
        let has_dir = custom_static_dir.is_some();
        let text = |k, max| get(k).map(|v| validate_plain_text(&v, k, max)).transpose();
        let asset = |k| {
            get(k)
                .map(|v| validate_custom_path(&v, k, has_dir))
                .transpose()
        };
        Ok(Self {
            custom_static_dir,
            brand_name: text("MAILX_BRAND_NAME", 128)?,
            app_title: text("MAILX_APP_TITLE", 256)?,
            app_description: text("MAILX_APP_DESCRIPTION", 512)?,
            icon_url: asset("MAILX_CUSTOM_ICON_URL")?,
            icon_dark_url: asset("MAILX_CUSTOM_ICON_DARK_URL")?,
            apple_touch_icon_url: asset("MAILX_CUSTOM_APPLE_TOUCH_ICON_URL")?,
            og_image_url: asset("MAILX_CUSTOM_OG_IMAGE_URL")?,
        })
    }

    pub fn resolve(&self) -> Result<ResolvedWebBranding, String> {
        let mut assets = HashMap::new();
        let dir = self.custom_static_dir.as_deref();
        let mut load = |u: &Option<String>| -> Result<Option<String>, String> {
            match u.as_deref() {
                Some(path) => Ok(Some(load_and_fingerprint_asset(path, dir, &mut assets)?)),
                None => Ok(None),
            }
        };
        let icon_url = load(&self.icon_url)?;
        let icon_dark_url = load(&self.icon_dark_url)?;
        let apple_touch_icon_url = load(&self.apple_touch_icon_url)?;
        let og_image_url = load(&self.og_image_url)?;

        let dto = WebBrandingDto {
            app_title: self.app_title.clone().or_else(|| self.brand_name.clone()),
            brand_name: self.brand_name.clone(),
            icon_url,
            icon_dark_url,
            apple_touch_icon_url,
        };
        Ok(ResolvedWebBranding {
            brand_name: self.brand_name.clone(),
            app_description: self.app_description.clone(),
            og_image_url,
            dto: (!dto.is_empty()).then_some(dto),
            assets,
        })
    }
}

fn load_and_fingerprint_asset(
    url_path: &str,
    dir: Option<&Path>,
    assets: &mut HashMap<String, CustomBrandAsset>,
) -> Result<String, String> {
    let Some(rel) = url_path.strip_prefix("/custom/") else {
        return Ok(url_path.to_owned());
    };
    let Some(base_dir) = dir else {
        return Ok(url_path.to_owned());
    };
    let Some(content_type) = image_mime_checked(url_path) else {
        return Err(format!("unsupported custom brand asset type: {url_path}"));
    };
    let file = base_dir.join(rel);
    // Reject symlinks along the path or at the target file so mounted directories
    // cannot escape `MAILX_CUSTOM_STATIC_DIR`.
    let mut cursor = base_dir.to_path_buf();
    for component in rel.split('/') {
        cursor.push(component);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "custom brand asset '{url_path}' must not traverse symlinks"
                    ));
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(url_path.to_owned()),
            Err(err) => {
                return Err(format!(
                    "failed to inspect custom brand asset '{url_path}': {err}"
                ));
            }
        }
    }
    let meta = fs::symlink_metadata(&file)
        .map_err(|err| format!("failed to inspect custom brand asset '{url_path}': {err}"))?;
    if !meta.is_file() {
        return Err(format!(
            "custom brand asset '{url_path}' must be a regular file"
        ));
    }
    if meta.len() > MAX_CUSTOM_ASSET_BYTES {
        return Err(format!(
            "custom brand asset '{url_path}' exceeds maximum size of {MAX_CUSTOM_ASSET_BYTES} bytes"
        ));
    }
    let bytes = fs::read(&file)
        .map_err(|err| format!("failed to read custom brand asset '{url_path}': {err}"))?;
    let hash = hex::encode(&Sha256::digest(&bytes)[..4]);
    assets
        .entry(url_path.to_owned())
        .or_insert_with(|| CustomBrandAsset {
            bytes: Bytes::from(bytes),
            content_type,
        });
    Ok(format!("{url_path}?v={hash}"))
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn image_mime(url: &str) -> &'static str {
    image_mime_checked(url).unwrap_or("image/png")
}

/// Removes existing `<link ...>` tags matching any `rel="..."` in `rels`
/// (e.g. built-in `/favicon.ico`, `/favicon.svg`, `/safari-pinned-tab.svg`) so
/// browsers do not prefer the built-in `type="image/svg+xml" sizes="any"` icon
/// over a configured custom icon.
fn strip_link_rels(html: &str, rels: &[&str]) -> String {
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0;
    while let Some(rel_offset) = html[cursor..].find("<link") {
        let tag_start = cursor + rel_offset;
        let Some(end_offset) = html[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + end_offset + 1;
        let tag = &html[tag_start..tag_end];
        let matches_rel = rels.iter().any(|rel| {
            tag.contains(&format!("rel=\"{rel}\"")) || tag.contains(&format!("rel='{rel}'"))
        });
        if matches_rel {
            out.push_str(&html[cursor..tag_start]);
            // Trim trailing indentation before the removed tag if it was alone on its line,
            // and consume one trailing newline if present.
            let trimmed_len = out.trim_end_matches([' ', '\t']).len();
            if trimmed_len == 0 || out.as_bytes()[trimmed_len - 1] == b'\n' {
                out.truncate(trimmed_len);
            }
            cursor = tag_end;
            if html[cursor..].starts_with("\r\n") {
                cursor += 2;
            } else if html[cursor..].starts_with('\n') {
                cursor += 1;
            }
        } else {
            out.push_str(&html[cursor..tag_end]);
            cursor = tag_end;
        }
    }
    out.push_str(&html[cursor..]);
    out
}

pub fn render_branded_index_html(base_html: &str, b: &ResolvedWebBranding, origin: &str) -> String {
    let mut html = base_html.to_owned();
    let dto = b.dto.as_ref();
    let mut meta = Vec::new();
    if let Some(title) = dto.and_then(|d| d.app_title.as_deref()) {
        let esc = escape_html(title);
        if let (Some(s), Some(e)) = (html.find("<title>"), html.find("</title>"))
            && s < e
        {
            html.replace_range(s..e + 8, &format!("<title>{esc}</title>"));
        } else {
            meta.push(format!("    <title>{esc}</title>"));
        }
        meta.push(format!(
            "    <meta property=\"og:title\" content=\"{esc}\" />"
        ));
    }

    let light_icon = dto.and_then(|d| d.icon_url.as_deref());
    let dark_icon = dto.and_then(|d| d.icon_dark_url.as_deref());
    if light_icon.is_some() || dark_icon.is_some() {
        html = strip_link_rels(&html, &["icon", "mask-icon"]);
        match (light_icon, dark_icon) {
            (Some(light), Some(dark)) if light != dark => {
                meta.push(format!(
                    "    <link rel=\"icon\" type=\"{}\" media=\"(prefers-color-scheme: light)\" href=\"{}\" />",
                    image_mime(light),
                    escape_html(light)
                ));
                meta.push(format!(
                    "    <link rel=\"icon\" type=\"{}\" media=\"(prefers-color-scheme: dark)\" href=\"{}\" />",
                    image_mime(dark),
                    escape_html(dark)
                ));
            }
            (Some(single), _) | (None, Some(single)) => {
                meta.push(format!(
                    "    <link rel=\"icon\" type=\"{}\" href=\"{}\" />",
                    image_mime(single),
                    escape_html(single)
                ));
            }
            (None, None) => {}
        }
        if let Some(splash_icon) = light_icon.or(dark_icon)
            && let Some(sp) = html.find("class=\"boot-splash-logo\"")
            && let Some(lp) = html[..sp].rfind("logo.svg\"")
            && let Some(qs) = html[..lp].rfind('"')
        {
            html.replace_range(qs + 1..lp + 8, &escape_html(splash_icon));
        }
    }

    if let Some(apple) = dto.and_then(|d| d.apple_touch_icon_url.as_deref()) {
        let tag = format!(
            "<link rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"{}\" />",
            escape_html(apple)
        );
        if let Some(s) = html.find("<link rel=\"apple-touch-icon\"")
            && let Some(rel_end) = html[s..].find('>')
        {
            html.replace_range(s..s + rel_end + 1, &tag);
        } else {
            meta.push(format!("    {tag}"));
        }
    }
    if let Some(desc) = &b.app_description {
        let esc = escape_html(desc);
        meta.push(format!(
            "    <meta name=\"description\" content=\"{esc}\" />"
        ));
        meta.push(format!(
            "    <meta property=\"og:description\" content=\"{esc}\" />"
        ));
    }
    if let Some(og) = &b.og_image_url {
        let esc = escape_html(&format!("{origin}{og}"));
        meta.push("    <meta property=\"og:type\" content=\"website\" />".to_owned());
        meta.push(format!(
            "    <meta property=\"og:image\" content=\"{esc}\" />"
        ));
        meta.push("    <meta name=\"twitter:card\" content=\"summary_large_image\" />".to_owned());
        meta.push(format!(
            "    <meta name=\"twitter:image\" content=\"{esc}\" />"
        ));
    }
    if !meta.is_empty() {
        let block = format!("{}\n", meta.join("\n"));
        if let Some(end) = html.find("</head>") {
            html.insert_str(end, &block);
        } else {
            html.push_str(&block);
        }
    }
    html
}

pub fn render_branded_manifest_json(base_json: &str, b: &ResolvedWebBranding) -> Option<String> {
    let dto = b.dto.as_ref()?;
    let mut manifest: Value = serde_json::from_str(base_json).ok()?;
    let obj = manifest.as_object_mut()?;
    if let Some(name) = dto.app_title.as_deref().or(dto.brand_name.as_deref()) {
        obj.insert("name".to_owned(), json!(name));
    }
    if let Some(short) = dto.brand_name.as_deref().or(dto.app_title.as_deref()) {
        obj.insert("short_name".to_owned(), json!(short));
    }
    if let Some(icon) = dto
        .apple_touch_icon_url
        .as_deref()
        .or(dto.icon_url.as_deref())
        .or(dto.icon_dark_url.as_deref())
    {
        obj.insert(
            "icons".to_owned(),
            json!([{ "src": icon, "sizes": "any", "type": image_mime(icon), "purpose": "any" }]),
        );
    }
    serde_json::to_string(&manifest).ok()
}

#[derive(Clone)]
pub struct StaticDocService {
    content: DocContent,
    mime: &'static str,
}

#[derive(Clone)]
enum DocContent {
    Manifest(Bytes),
    Index(Arc<str>, Arc<crate::state::AppState>),
}

impl StaticDocService {
    pub fn html(s: String, state: Arc<crate::state::AppState>) -> Self {
        Self {
            content: DocContent::Index(s.into(), state),
            mime: "text/html; charset=utf-8",
        }
    }
    pub fn manifest(s: String) -> Self {
        Self {
            content: DocContent::Manifest(s.into()),
            mime: "application/manifest+json; charset=utf-8",
        }
    }
}

impl<B> Service<Request<B>> for StaticDocService {
    type Response = Response;
    type Error = Infallible;
    type Future = Ready<Result<Response, Infallible>>;
    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, req: Request<B>) -> Self::Future {
        let resp = match *req.method() {
            Method::GET => Response::builder()
                .header(header::CONTENT_TYPE, self.mime)
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(Body::from(match &self.content {
                    DocContent::Manifest(bytes) => bytes.clone(),
                    DocContent::Index(index, state) => Bytes::from(render_branded_index_html(
                        index,
                        &state.branding,
                        &state.public_origin(),
                    )),
                }))
                .unwrap(),
            Method::HEAD => Response::builder()
                .header(header::CONTENT_TYPE, self.mime)
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(Body::empty())
                .unwrap(),
            _ => Response::builder()
                .status(StatusCode::METHOD_NOT_ALLOWED)
                .body(Body::empty())
                .unwrap(),
        };
        ready(Ok(resp))
    }
}
