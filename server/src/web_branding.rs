//! Declarative self-hosted Web instance brand identity and `/custom/*` assets.
//!
//! Lets self-hosted or derivative deployments (see `TRADEMARKS.md`) configure
//! brand name, document title, description, icons, and social preview image
//! without forking the frontend or injecting `<script>` / `<style>` tags.

use std::convert::Infallible;
use std::fs;
use std::future::{Ready, ready};
use std::path::{Path, PathBuf};
use std::task::{Context, Poll};

use axum::body::Body;
use axum::response::Response;
use bytes::Bytes;
use http::{Method, Request, StatusCode, header};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::Service;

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
    pub explicit_public_origin: Option<String>,
}

impl ResolvedWebBranding {
    pub fn has_head_overrides(&self) -> bool {
        self.app_description.is_some()
            || self.og_image_url.is_some()
            || self.dto.as_ref().is_some_and(|d| {
                d.app_title.is_some() || d.icon_url.is_some() || d.apple_touch_icon_url.is_some()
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

    pub fn resolve(&self, explicit_origin: Option<&str>) -> ResolvedWebBranding {
        let fp = |u: &Option<String>| {
            u.as_deref()
                .map(|p| fingerprint_url(p, self.custom_static_dir.as_deref()))
        };
        let dto = WebBrandingDto {
            app_title: self.app_title.clone().or_else(|| self.brand_name.clone()),
            brand_name: self.brand_name.clone(),
            icon_url: fp(&self.icon_url),
            icon_dark_url: fp(&self.icon_dark_url),
            apple_touch_icon_url: fp(&self.apple_touch_icon_url),
        };
        ResolvedWebBranding {
            brand_name: self.brand_name.clone(),
            app_description: self.app_description.clone(),
            og_image_url: fp(&self.og_image_url),
            explicit_public_origin: explicit_origin
                .map(|s| s.trim_end_matches('/').to_owned())
                .filter(|s| !s.is_empty()),
            dto: (!dto.is_empty()).then_some(dto),
        }
    }
}

fn fingerprint_url(url_path: &str, dir: Option<&Path>) -> String {
    let Some(rel) = url_path.strip_prefix("/custom/") else {
        return url_path.to_owned();
    };
    let Some(file) = dir.map(|d| d.join(rel)) else {
        return url_path.to_owned();
    };
    if let Ok(meta) = fs::metadata(&file)
        && meta.is_file()
        && meta.len() <= 16 * 1024 * 1024
        && let Ok(bytes) = fs::read(&file)
    {
        return format!("{url_path}?v={}", hex::encode(&Sha256::digest(&bytes)[..4]));
    }
    url_path.to_owned()
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn image_mime(url: &str) -> &'static str {
    match url
        .split('?')
        .next()
        .and_then(|p| p.rsplit_once('.'))
        .map(|(_, e)| e)
    {
        Some(e) if e.eq_ignore_ascii_case("svg") => "image/svg+xml",
        Some(e) if e.eq_ignore_ascii_case("webp") => "image/webp",
        Some(e) if e.eq_ignore_ascii_case("ico") => "image/x-icon",
        Some(e) if e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg") => "image/jpeg",
        _ => "image/png",
    }
}

pub fn render_branded_index_html(base_html: &str, b: &ResolvedWebBranding) -> String {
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
    if let Some(icon) = dto.and_then(|d| d.icon_url.as_deref()) {
        let esc = escape_html(icon);
        let tag = format!(
            "<link rel=\"icon\" type=\"{}\" href=\"{esc}\" />",
            image_mime(icon)
        );
        if let Some(idx) = html.find("<link rel=\"icon\"") {
            html.insert_str(idx, &format!("{tag}\n    "));
        } else {
            meta.push(format!("    {tag}"));
        }
        if let Some(sp) = html.find("class=\"boot-splash-logo\"")
            && let Some(lp) = html[..sp].rfind("logo.svg\"")
            && let Some(qs) = html[..lp].rfind('"')
        {
            html.replace_range(qs + 1..lp + 8, &esc);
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
        let esc = escape_html(&match &b.explicit_public_origin {
            Some(o) => format!("{o}{og}"),
            None => og.clone(),
        });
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
    {
        obj.insert(
            "icons".to_owned(),
            json!([{ "src": icon, "sizes": "any", "type": image_mime(icon), "purpose": "any" }]),
        );
    }
    serde_json::to_string(&manifest).ok()
}

#[derive(Clone)]
pub struct StaticDocService(Bytes, &'static str);

impl StaticDocService {
    pub fn html(s: String) -> Self {
        Self(Bytes::from(s), "text/html; charset=utf-8")
    }
    pub fn manifest(s: String) -> Self {
        Self(Bytes::from(s), "application/manifest+json; charset=utf-8")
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
                .header(header::CONTENT_TYPE, self.1)
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(Body::from(self.0.clone()))
                .unwrap(),
            Method::HEAD => Response::builder()
                .header(header::CONTENT_TYPE, self.1)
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
