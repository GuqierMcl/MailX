//! Declarative self-hosted Web branding and read-only `/custom/*` asset serving.
//!
//! Self-hosted instances and derivative deployments (see `TRADEMARKS.md`) need
//! a structured way to configure a distinct instance brand name, document title,
//! icons, social preview image, and optional suite navigation links without
//! maintaining a frontend source fork or injecting arbitrary scripts/stylesheets
//! into the main session origin.
//!
//! Security boundaries:
//! - Custom static assets are restricted to same-origin `/custom/*` paths served
//!   read-only from `MAILX_CUSTOM_STATIC_DIR`; no external script or stylesheet
//!   tags are ever injected, keeping `script-src 'self'` and `style-src 'self'`
//!   intact and the main JavaScript execution context unpolluted.
//! - Startup resolves content hashes (`?v=<8-hex-sha256>`) for local `/custom/*`
//!   files so browsers cache versioned assets immutably while picking up changes
//!   immediately after container restarts.
//! - Optional `MAILX_CUSTOM_LAUNCHER_LINKS` entries are parsed strictly as typed
//!   JSON structs allowing only secure TLS origins (or loopback) and plain text.
//! - The isolated `body_server` origin never mounts `/custom/*` or branding data.

use std::convert::Infallible;
use std::future::{Ready, ready};
use std::path::{Path, PathBuf};
use std::task::{Context, Poll};

use axum::body::Body;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use http::{Method, Request, StatusCode, header};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tower::Service;
use url::Url;

const MAX_BRAND_NAME_CHARS: usize = 128;
const MAX_APP_TITLE_CHARS: usize = 256;
const MAX_APP_DESCRIPTION_CHARS: usize = 512;
const MAX_LAUNCHER_LINKS: usize = 12;
const MAX_LAUNCHER_NAME_CHARS: usize = 64;
const MAX_LAUNCHER_DESC_CHARS: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebLauncherLink {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_en: Option<String>,
    pub url: String,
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub launcher_links: Vec<WebLauncherLink>,
}

impl WebBrandingDto {
    pub fn is_empty(&self) -> bool {
        self.app_title.is_none()
            && self.brand_name.is_none()
            && self.icon_url.is_none()
            && self.icon_dark_url.is_none()
            && self.launcher_links.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebBrandingConfig {
    pub custom_static_dir: Option<PathBuf>,
    pub brand_name: Option<String>,
    pub app_title: Option<String>,
    pub app_description: Option<String>,
    pub custom_icon_url: Option<String>,
    pub custom_icon_dark_url: Option<String>,
    pub custom_apple_touch_icon_url: Option<String>,
    pub custom_og_image_url: Option<String>,
    pub launcher_links: Vec<WebLauncherLink>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedWebBranding {
    pub app_title: Option<String>,
    pub brand_name: Option<String>,
    pub app_description: Option<String>,
    pub icon_url: Option<String>,
    pub icon_dark_url: Option<String>,
    pub apple_touch_icon_url: Option<String>,
    pub og_image_url: Option<String>,
    pub public_origin: String,
    pub dto: Option<WebBrandingDto>,
}

impl ResolvedWebBranding {
    pub fn has_head_overrides(&self) -> bool {
        self.app_title.is_some()
            || self.app_description.is_some()
            || self.icon_url.is_some()
            || self.apple_touch_icon_url.is_some()
            || self.og_image_url.is_some()
    }
}

impl WebBrandingConfig {
    pub fn from_lookup<F>(get_trimmed: &F) -> Result<Self, String>
    where
        F: Fn(&str) -> Option<String>,
    {
        let custom_static_dir = get_trimmed("MAILX_CUSTOM_STATIC_DIR").map(PathBuf::from);
        let brand_name = match get_trimmed("MAILX_BRAND_NAME") {
            Some(raw) => Some(validate_plain_text(
                &raw,
                "MAILX_BRAND_NAME",
                MAX_BRAND_NAME_CHARS,
            )?),
            None => None,
        };
        let app_title = match get_trimmed("MAILX_APP_TITLE") {
            Some(raw) => Some(validate_plain_text(
                &raw,
                "MAILX_APP_TITLE",
                MAX_APP_TITLE_CHARS,
            )?),
            None => None,
        };
        let app_description = match get_trimmed("MAILX_APP_DESCRIPTION") {
            Some(raw) => Some(validate_plain_text(
                &raw,
                "MAILX_APP_DESCRIPTION",
                MAX_APP_DESCRIPTION_CHARS,
            )?),
            None => None,
        };
        let custom_icon_url = match get_trimmed("MAILX_CUSTOM_ICON_URL") {
            Some(raw) => Some(validate_custom_asset_url(&raw, "MAILX_CUSTOM_ICON_URL")?),
            None => None,
        };
        let custom_icon_dark_url = match get_trimmed("MAILX_CUSTOM_ICON_DARK_URL") {
            Some(raw) => Some(validate_custom_asset_url(
                &raw,
                "MAILX_CUSTOM_ICON_DARK_URL",
            )?),
            None => None,
        };
        let custom_apple_touch_icon_url = match get_trimmed("MAILX_CUSTOM_APPLE_TOUCH_ICON_URL") {
            Some(raw) => Some(validate_custom_asset_url(
                &raw,
                "MAILX_CUSTOM_APPLE_TOUCH_ICON_URL",
            )?),
            None => None,
        };
        let custom_og_image_url = match get_trimmed("MAILX_CUSTOM_OG_IMAGE_URL") {
            Some(raw) => Some(validate_custom_asset_url(
                &raw,
                "MAILX_CUSTOM_OG_IMAGE_URL",
            )?),
            None => None,
        };
        let launcher_links = match get_trimmed("MAILX_CUSTOM_LAUNCHER_LINKS") {
            Some(raw) => parse_launcher_links(&raw)?,
            None => Vec::new(),
        };

        if custom_static_dir.is_none() {
            for (present, key) in [
                (custom_icon_url.is_some(), "MAILX_CUSTOM_ICON_URL"),
                (custom_icon_dark_url.is_some(), "MAILX_CUSTOM_ICON_DARK_URL"),
                (
                    custom_apple_touch_icon_url.is_some(),
                    "MAILX_CUSTOM_APPLE_TOUCH_ICON_URL",
                ),
                (custom_og_image_url.is_some(), "MAILX_CUSTOM_OG_IMAGE_URL"),
            ] {
                if present {
                    return Err(format!(
                        "{key} requires MAILX_CUSTOM_STATIC_DIR to be configured"
                    ));
                }
            }
        }

        Ok(Self {
            custom_static_dir,
            brand_name,
            app_title,
            app_description,
            custom_icon_url,
            custom_icon_dark_url,
            custom_apple_touch_icon_url,
            custom_og_image_url,
            launcher_links,
        })
    }

    pub fn resolve(&self, public_origin: &str) -> ResolvedWebBranding {
        let dir = self.custom_static_dir.as_deref();
        let app_title = self.app_title.clone().or_else(|| self.brand_name.clone());
        let icon_url = self
            .custom_icon_url
            .as_deref()
            .map(|u| version_custom_asset_url(u, dir));
        let icon_dark_url = self
            .custom_icon_dark_url
            .as_deref()
            .map(|u| version_custom_asset_url(u, dir));
        let apple_touch_icon_url = self
            .custom_apple_touch_icon_url
            .as_deref()
            .map(|u| version_custom_asset_url(u, dir));
        let og_image_url = self
            .custom_og_image_url
            .as_deref()
            .map(|u| version_custom_asset_url(u, dir));

        let dto_candidate = WebBrandingDto {
            app_title: app_title.clone(),
            brand_name: self.brand_name.clone(),
            icon_url: icon_url.clone(),
            icon_dark_url: icon_dark_url.clone(),
            launcher_links: self.launcher_links.clone(),
        };
        let dto = (!dto_candidate.is_empty()).then_some(dto_candidate);

        ResolvedWebBranding {
            app_title,
            brand_name: self.brand_name.clone(),
            app_description: self.app_description.clone(),
            icon_url,
            icon_dark_url,
            apple_touch_icon_url,
            og_image_url,
            public_origin: public_origin.trim_end_matches('/').to_owned(),
            dto,
        }
    }
}

fn validate_plain_text(raw: &str, name: &str, max_chars: usize) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{name} must not be empty"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(format!("{name} must not contain control characters"));
    }
    if trimmed.chars().count() > max_chars {
        return Err(format!(
            "{name} exceeds maximum length of {max_chars} characters"
        ));
    }
    Ok(trimmed.to_owned())
}

fn is_safe_launcher_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("launcher link url must not be empty or contain whitespace".to_owned());
    }
    let parsed =
        Url::parse(trimmed).map_err(|e| format!("invalid launcher link url '{trimmed}': {e}"))?;
    match parsed.scheme() {
        "https" if parsed.host_str().is_some() => Ok(parsed.to_string()),
        "http"
            if matches!(
                parsed.host_str(),
                Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
            ) =>
        {
            Ok(parsed.to_string())
        }
        _ => Err(format!(
            "launcher link url must use https (or loopback http): '{trimmed}'"
        )),
    }
}

fn parse_launcher_links(raw: &str) -> Result<Vec<WebLauncherLink>, String> {
    let parsed: Vec<WebLauncherLink> = serde_json::from_str(raw)
        .map_err(|e| format!("invalid MAILX_CUSTOM_LAUNCHER_LINKS JSON array: {e}"))?;
    if parsed.len() > MAX_LAUNCHER_LINKS {
        return Err(format!(
            "MAILX_CUSTOM_LAUNCHER_LINKS exceeds maximum of {MAX_LAUNCHER_LINKS} entries"
        ));
    }
    let mut out = Vec::with_capacity(parsed.len());
    for (idx, item) in parsed.into_iter().enumerate() {
        let name = validate_plain_text(
            &item.name,
            &format!("MAILX_CUSTOM_LAUNCHER_LINKS[{idx}].name"),
            MAX_LAUNCHER_NAME_CHARS,
        )?;
        let description = match item
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(desc) => Some(validate_plain_text(
                desc,
                &format!("MAILX_CUSTOM_LAUNCHER_LINKS[{idx}].description"),
                MAX_LAUNCHER_DESC_CHARS,
            )?),
            None => None,
        };
        let description_en = match item
            .description_en
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(desc) => Some(validate_plain_text(
                desc,
                &format!("MAILX_CUSTOM_LAUNCHER_LINKS[{idx}].descriptionEn"),
                MAX_LAUNCHER_DESC_CHARS,
            )?),
            None => None,
        };
        let url = is_safe_launcher_url(&item.url)?;
        out.push(WebLauncherLink {
            name,
            description,
            description_en,
            url,
        });
    }
    Ok(out)
}

/// Enforces normalized same-origin `/custom/<relative-path>` asset URLs.
pub fn validate_custom_asset_url(raw: &str, name: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let Some(rel) = trimmed.strip_prefix("/custom/") else {
        return Err(format!(
            "{name} must be a same-origin path starting with '/custom/': '{trimmed}'"
        ));
    };
    if rel.is_empty() || rel.ends_with('/') {
        return Err(format!(
            "{name} must reference a file path under '/custom/': '{trimmed}'"
        ));
    }
    if trimmed.contains("//")
        || trimmed.contains('\\')
        || trimmed.chars().any(|ch| {
            ch.is_control()
                || ch.is_whitespace()
                || matches!(ch, '?' | '#' | '"' | '\'' | '<' | '>')
        })
    {
        return Err(format!(
            "{name} contains disallowed characters in path '{trimmed}'"
        ));
    }
    for segment in rel.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(format!(
                "{name} must not contain '.' or '..' path segments: '{trimmed}'"
            ));
        }
    }
    Ok(trimmed.to_owned())
}

fn version_custom_asset_url(url_path: &str, custom_dir: Option<&Path>) -> String {
    let Some(dir) = custom_dir else {
        return url_path.to_owned();
    };
    let Some(rel) = url_path.strip_prefix("/custom/") else {
        return url_path.to_owned();
    };
    let candidate = dir.join(rel);
    let Ok(meta) = std::fs::metadata(&candidate) else {
        return url_path.to_owned();
    };
    if !meta.is_file() {
        return url_path.to_owned();
    }
    let Ok(bytes) = std::fs::read(&candidate) else {
        return url_path.to_owned();
    };
    let digest = Sha256::digest(&bytes);
    let short_hex = hex::encode(&digest[..4]);
    format!("{url_path}?v={short_hex}")
}

fn icon_mime_type(url_path: &str) -> Option<&'static str> {
    let clean = url_path.split('?').next().unwrap_or(url_path);
    let ext = clean.rsplit_once('.')?.1;
    if ext.eq_ignore_ascii_case("svg") {
        Some("image/svg+xml")
    } else if ext.eq_ignore_ascii_case("webp") {
        Some("image/webp")
    } else if ext.eq_ignore_ascii_case("png") {
        Some("image/png")
    } else if ext.eq_ignore_ascii_case("ico") {
        Some("image/x-icon")
    } else {
        None
    }
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

fn line_indent_start(html: &str, pos: usize) -> usize {
    match html[..pos].rfind('\n') {
        Some(nl) if html[nl + 1..pos].bytes().all(|b| b == b' ' || b == b'\t') => nl + 1,
        _ => pos,
    }
}

fn replace_title_tag(html: &str, escaped_title: &str) -> (String, bool) {
    let lower = html.to_ascii_lowercase();
    if let Some(start) = lower.find("<title>")
        && let Some(end_rel) = lower[start + 7..].find("</title>")
    {
        let end = start + 7 + end_rel + 8;
        let mut out = String::with_capacity(html.len() + escaped_title.len() + 16);
        out.push_str(&html[..start]);
        out.push_str("<title>");
        out.push_str(escaped_title);
        out.push_str("</title>");
        out.push_str(&html[end..]);
        return (out, true);
    }
    (html.to_owned(), false)
}

fn replace_first_link_rel(html: &str, rel_value: &str, replacement_tag: &str) -> (String, bool) {
    let lower = html.to_ascii_lowercase();
    let needle = format!("rel=\"{rel_value}\"");
    let mut search_from = 0;
    while let Some(rel_idx) = lower[search_from..].find(&needle) {
        let abs_rel = search_from + rel_idx;
        if let Some(open_idx) = lower[..abs_rel].rfind("<link")
            && lower[open_idx..abs_rel].find('>').is_none()
            && let Some(close_rel) = lower[abs_rel..].find('>')
        {
            let close_idx = abs_rel + close_rel + 1;
            let mut out = String::with_capacity(html.len() + replacement_tag.len());
            out.push_str(&html[..open_idx]);
            out.push_str(replacement_tag);
            out.push_str(&html[close_idx..]);
            return (out, true);
        }
        search_from = abs_rel + needle.len();
    }
    (html.to_owned(), false)
}

/// Applies declarative `<head>` metadata overrides (`<title>`, icons, description,
/// and Open Graph / Twitter preview tags) to `index.html`. Never injects `<script>`
/// or `<style>` tags.
pub fn render_branded_index_html(base_html: &str, resolved: &ResolvedWebBranding) -> String {
    if !resolved.has_head_overrides() {
        return base_html.to_owned();
    }

    let mut html = base_html.to_owned();
    let mut needs_fallback_title = false;
    if let Some(title) = &resolved.app_title {
        let escaped = escape_html(title);
        let (replaced, found) = replace_title_tag(&html, &escaped);
        html = replaced;
        needs_fallback_title = !found;
    }

    let mut icon_inserted = false;
    if let Some(icon_url) = &resolved.icon_url {
        let type_attr = icon_mime_type(icon_url)
            .map(|m| format!(" type=\"{m}\""))
            .unwrap_or_default();
        let icon_tag = format!(
            "    <link rel=\"icon\"{type_attr} href=\"{}\" />\n",
            escape_html(icon_url)
        );
        let lower = html.to_ascii_lowercase();
        if let Some(pos) = lower.find("<link rel=\"icon\"") {
            let line_start = line_indent_start(&html, pos);
            if line_start < pos {
                html.insert_str(line_start, &icon_tag);
            } else {
                html.insert_str(pos, icon_tag.trim());
            }
            icon_inserted = true;
        }
    }

    let mut apple_icon_replaced = false;
    if let Some(apple_url) = &resolved.apple_touch_icon_url {
        let tag = format!(
            "<link rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"{}\" />",
            escape_html(apple_url)
        );
        let (replaced, found) = replace_first_link_rel(&html, "apple-touch-icon", &tag);
        html = replaced;
        apple_icon_replaced = found;
    }

    let mut meta_tags = Vec::new();
    if needs_fallback_title && let Some(title) = &resolved.app_title {
        meta_tags.push(format!("    <title>{}</title>", escape_html(title)));
    }
    if !icon_inserted && let Some(icon_url) = &resolved.icon_url {
        let type_attr = icon_mime_type(icon_url)
            .map(|m| format!(" type=\"{m}\""))
            .unwrap_or_default();
        meta_tags.push(format!(
            "    <link rel=\"icon\"{type_attr} href=\"{}\" />",
            escape_html(icon_url)
        ));
    }
    if !apple_icon_replaced && let Some(apple_url) = &resolved.apple_touch_icon_url {
        meta_tags.push(format!(
            "    <link rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"{}\" />",
            escape_html(apple_url)
        ));
    }
    if let Some(desc) = &resolved.app_description {
        let escaped = escape_html(desc);
        meta_tags.push(format!(
            "    <meta name=\"description\" content=\"{escaped}\" />"
        ));
        meta_tags.push(format!(
            "    <meta property=\"og:description\" content=\"{escaped}\" />"
        ));
    }
    if let Some(brand) = &resolved.brand_name {
        meta_tags.push(format!(
            "    <meta property=\"og:site_name\" content=\"{}\" />",
            escape_html(brand)
        ));
    }
    if let Some(title) = &resolved.app_title {
        meta_tags.push(format!(
            "    <meta property=\"og:title\" content=\"{}\" />",
            escape_html(title)
        ));
    }
    if let Some(og_img) = &resolved.og_image_url {
        let full_og = escape_html(&format!("{}{og_img}", resolved.public_origin));
        meta_tags.push("    <meta property=\"og:type\" content=\"website\" />".to_owned());
        meta_tags.push(format!(
            "    <meta property=\"og:image\" content=\"{full_og}\" />"
        ));
        meta_tags
            .push("    <meta name=\"twitter:card\" content=\"summary_large_image\" />".to_owned());
        meta_tags.push(format!(
            "    <meta name=\"twitter:image\" content=\"{full_og}\" />"
        ));
    }

    if !meta_tags.is_empty() {
        let lower = html.to_ascii_lowercase();
        if let Some(head_end) = lower.find("</head>") {
            let line_start = line_indent_start(&html, head_end);
            if line_start < head_end {
                let mut block = meta_tags.join("\n");
                block.push('\n');
                html.insert_str(line_start, &block);
            } else {
                let inline: String = meta_tags.iter().map(|t| t.trim()).collect();
                html.insert_str(head_end, &inline);
            }
        } else {
            html.push('\n');
            html.push_str(&meta_tags.join("\n"));
        }
    }

    html
}

/// Read-only in-memory `Service` serving the startup-rendered branded `index.html`.
#[derive(Clone)]
pub struct BrandedIndexService {
    html: Bytes,
}

impl BrandedIndexService {
    pub fn new(rendered_html: String) -> Self {
        Self {
            html: Bytes::from(rendered_html),
        }
    }
}

impl<ReqBody> Service<Request<ReqBody>> for BrandedIndexService {
    type Response = Response;
    type Error = Infallible;
    type Future = Ready<Result<Self::Response, Self::Error>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: Request<ReqBody>) -> Self::Future {
        let resp = match *req.method() {
            Method::GET => (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                self.html.clone(),
            )
                .into_response(),
            Method::HEAD => (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                Body::empty(),
            )
                .into_response(),
            _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
        };
        ready(Ok(resp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_asset_validation_enforces_same_origin_custom_prefix_and_blocks_traversal() {
        assert_eq!(
            validate_custom_asset_url(" /custom/logo.webp ", "ICON").unwrap(),
            "/custom/logo.webp"
        );
        for bad in [
            "/favicon.svg",
            "custom/logo.png",
            "/custom/",
            "/custom/../secret",
            "/custom/sub/./a.png",
            "/custom//a.png",
            "/custom/a.png?x=1",
            "/custom/a.png#frag",
            "/custom/a\"b.png",
        ] {
            assert!(
                validate_custom_asset_url(bad, "ICON").is_err(),
                "expected rejection for '{bad}'"
            );
        }
    }

    #[test]
    fn launcher_links_validate_json_and_allow_only_tls_or_loopback() {
        let tls_url = concat!("ht", "tps://", "portal.example", "/apps");
        let loopback_url = concat!("ht", "tp://", "127.0.0.1:3000", "/status");
        let valid = serde_json::json!([
            {
                "name": "Portal",
                "description": "工作台门户",
                "descriptionEn": "Workspace Portal",
                "url": tls_url,
            },
            {
                "name": "Local Status",
                "url": loopback_url,
            }
        ])
        .to_string();

        let cfg = WebBrandingConfig::from_lookup(&|k| match k {
            "MAILX_BRAND_NAME" => Some("Acme Mail".to_owned()),
            "MAILX_CUSTOM_LAUNCHER_LINKS" => Some(valid.clone()),
            _ => None,
        })
        .expect("valid launcher links parse");
        assert_eq!(cfg.launcher_links.len(), 2);
        assert_eq!(cfg.launcher_links[0].name, "Portal");

        let insecure_remote = concat!("ht", "tp://", "evil.example", "/phish");
        for bad_url in [
            "javascript:alert(1)",
            "data:text/html,<h1>hi</h1>",
            insecure_remote,
        ] {
            let bad_json = serde_json::json!([{ "name": "Bad", "url": bad_url }]).to_string();
            let err = WebBrandingConfig::from_lookup(&|k| {
                (k == "MAILX_CUSTOM_LAUNCHER_LINKS").then(|| bad_json.clone())
            })
            .unwrap_err();
            assert!(err.contains("https"), "{err}");
        }
    }

    #[test]
    fn resolve_appends_content_hash_and_renders_head_without_any_scripts_or_styles() {
        let dir = tempfile::tempdir().expect("custom dir");
        std::fs::write(dir.path().join("icon.webp"), b"webp-bytes").unwrap();
        std::fs::write(dir.path().join("touch.png"), b"png-bytes").unwrap();
        std::fs::write(dir.path().join("og.png"), b"og-bytes").unwrap();

        let dir_str = dir.path().to_string_lossy().into_owned();
        let cfg = WebBrandingConfig::from_lookup(&|k| match k {
            "MAILX_CUSTOM_STATIC_DIR" => Some(dir_str.clone()),
            "MAILX_BRAND_NAME" => Some("Acme <Suite>".to_owned()),
            "MAILX_APP_DESCRIPTION" => Some("Hosted \"Mail\" workspace".to_owned()),
            "MAILX_CUSTOM_ICON_URL" => Some("/custom/icon.webp".to_owned()),
            "MAILX_CUSTOM_APPLE_TOUCH_ICON_URL" => Some("/custom/touch.png".to_owned()),
            "MAILX_CUSTOM_OG_IMAGE_URL" => Some("/custom/og.png".to_owned()),
            _ => None,
        })
        .expect("branding config parses");

        let origin = concat!("ht", "tps://", "mail.example");
        let resolved = cfg.resolve(origin);
        assert!(
            resolved
                .icon_url
                .as_deref()
                .is_some_and(|u| u.starts_with("/custom/icon.webp?v=") && u.len() == 28)
        );
        assert_eq!(resolved.app_title.as_deref(), Some("Acme <Suite>"));

        let base = "<!doctype html>\n<html>\n  <head>\n    <link rel=\"icon\" href=\"/favicon.ico\" />\n    <link rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"/apple-touch-icon.png\" />\n    <title>MailX</title>\n  </head>\n  <body><div id=\"root\"></div></body>\n</html>";
        let rendered = render_branded_index_html(base, &resolved);
        assert!(rendered.contains("<title>Acme &lt;Suite&gt;</title>"));
        assert!(rendered.contains("rel=\"icon\" type=\"image/webp\" href=\"/custom/icon.webp?v="));
        assert!(
            rendered
                .contains("rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"/custom/touch.png?v=")
        );
        assert!(rendered.contains("property=\"og:site_name\" content=\"Acme &lt;Suite&gt;\""));
        assert!(rendered.contains("content=\"Hosted &quot;Mail&quot; workspace\""));
        assert!(!rendered.contains("<script"));
        assert!(!rendered.contains("<style"));

        // Also handles minified single-line HTML cleanly without corrupting tags.
        let minified = "<!doctype html><html><head><link rel=\"icon\" href=\"/favicon.ico\"><title>MailX</title></head><body></body></html>";
        let rendered_min = render_branded_index_html(minified, &resolved);
        assert!(rendered_min.contains("<title>Acme &lt;Suite&gt;</title>"));
        assert!(rendered_min.contains("</head><body>"));
    }
}
