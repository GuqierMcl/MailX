//! WebDAV sync transport.
//!
//! Incorporates battle-tested compatibility patterns from `dbx` and `motty`:
//! - Collection directories always end with a single `/` for `MKCOL` (avoids Nginx/OpenList 409).
//! - Jianguoyun (坚果云) compatibility: `MKCOL` `409` does not abort before `PUT` (existing folders
//!   also return `409`, while missing top-level folders surface `DirectoryMissing` on `PUT` or
//!   `test_access` `PROPFIND`); `GET`/`HEAD` `409` on an uncreated parent is treated as absent.
//! - Strong ETag uses `If-Match`; weak ETag (`W/"..."`, e.g. Apache/InfiniCLOUD) uses WebDAV
//!   `If: ([W/"..."])` preserving `W/`; `CreateNew` uses `If-None-Match: *` with probe fallback.
//! - Same-origin redirects are followed safely; cross-origin `GET` redirects (e.g. AList/OpenList)
//!   strip `Authorization`/`Cookie` and validate `<getetag>` via `PROPFIND`; non-`GET` cross-origin
//!   redirects are blocked.
//! - Remote paths ending in `.zip` wrap `sync.json` inside a ZIP container (`application/zip`),
//!   and fetches auto-detect ZIP vs plain JSON.

use std::io::{Cursor, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use hyper::Method;
use hyper::header::{self, HeaderName, HeaderValue};
use url::Url;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::net::{CertificatePin, NetRoute};
use crate::secrets::SecretValue;

use super::http::{self, DEFAULT_TIMEOUT, MAX_SYNC_RESPONSE_BYTES, SyncHttpPool, SyncHttpRequest};
use super::{
    BoxFuture, PutCondition, PutOutcome, RemoteDocument, RemoteProbe, SyncTransport,
    SyncTransportError,
};
use crate::e2ee_sync::model::SYNC_DOCUMENT_FILENAME;

pub struct WebDavTransport {
    base_url: Url,
    document_url: Url,
    parent_dirs: Vec<Url>,
    blobs_dir_url: Url,
    zip_mode: bool,
    username: String,
    password: Option<SecretValue>,
    route: NetRoute,
    allow_insecure_http: bool,
    certificate_pin: Option<CertificatePin>,
    pool: SyncHttpPool,
    dirs_ensured: AtomicBool,
    blobs_dir_ensured: AtomicBool,
}

impl WebDavTransport {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        base_url: &str,
        remote_path: &str,
        username: String,
        password: Option<SecretValue>,
        route: NetRoute,
        allow_insecure_http: bool,
        certificate_pin: Option<CertificatePin>,
    ) -> Result<Self, SyncTransportError> {
        let trimmed_base = base_url.trim();
        if trimmed_base.is_empty() {
            return Err(SyncTransportError::InvalidConfig);
        }
        let normalized_base = if trimmed_base.ends_with('/') {
            trimmed_base.to_owned()
        } else {
            format!("{trimmed_base}/")
        };
        let base_url =
            Url::parse(&normalized_base).map_err(|_| SyncTransportError::InvalidConfig)?;
        match base_url.scheme() {
            "https" => {}
            "http" if allow_insecure_http => {}
            _ => return Err(SyncTransportError::InvalidConfig),
        }

        let cleaned = remote_path.trim().trim_start_matches('/');
        let rel_path = if cleaned.is_empty() {
            format!("mailx/{SYNC_DOCUMENT_FILENAME}")
        } else if cleaned.ends_with('/') {
            format!("{cleaned}{SYNC_DOCUMENT_FILENAME}")
        } else {
            cleaned.to_owned()
        };
        let zip_mode = rel_path.to_ascii_lowercase().ends_with(".zip");

        let segments: Vec<&str> = rel_path.split('/').filter(|s| !s.is_empty()).collect();
        if segments.is_empty() || segments.iter().any(|s| *s == "." || *s == "..") {
            return Err(SyncTransportError::InvalidConfig);
        }

        let mut parent_dirs = Vec::new();
        let mut cursor = base_url.clone();
        for dir in &segments[..segments.len() - 1] {
            let dir_seg = format!("{dir}/");
            cursor = cursor
                .join(&dir_seg)
                .map_err(|_| SyncTransportError::InvalidConfig)?;
            parent_dirs.push(cursor.clone());
        }
        let document_url = cursor
            .join(segments[segments.len() - 1])
            .map_err(|_| SyncTransportError::InvalidConfig)?;
        let blobs_dir_url = cursor
            .join("blobs/")
            .map_err(|_| SyncTransportError::InvalidConfig)?;

        Ok(Self {
            base_url,
            document_url,
            parent_dirs,
            blobs_dir_url,
            zip_mode,
            username,
            password,
            route,
            allow_insecure_http,
            certificate_pin,
            pool: SyncHttpPool::new(),
            dirs_ensured: AtomicBool::new(false),
            blobs_dir_ensured: AtomicBool::new(false),
        })
    }

    fn auth_headers(&self) -> Vec<(HeaderName, HeaderValue)> {
        let mut headers = Vec::new();
        if (!self.username.is_empty() || self.password.is_some())
            && let Some(pw) = self.password.as_ref()
        {
            let creds = format!("{}:{}", self.username, pw.expose_secret());
            let token = format!("Basic {}", B64.encode(creds.as_bytes()));
            if let Some(val) = http::sensitive_header(&token) {
                headers.push((header::AUTHORIZATION, val));
            }
        }
        headers
    }

    async fn send_req(
        &self,
        method: Method,
        url: &Url,
        extra_headers: Vec<(HeaderName, HeaderValue)>,
        body: Option<Vec<u8>>,
    ) -> Result<http::SyncHttpReply, SyncTransportError> {
        let mut headers = self.auth_headers();
        headers.extend(extra_headers);
        let (reply, final_url) = self
            .pool
            .send_following_same_origin(SyncHttpRequest {
                method,
                url,
                route: &self.route,
                allow_insecure_http: self.allow_insecure_http,
                certificate_pin: self.certificate_pin.clone(),
                headers,
                body,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await?;
        if http::is_redirect_status(reply.status)
            && let Some(dest) = http::resolve_redirect_url(&final_url, &reply.headers)
            && !http::same_origin(&final_url, &dest)
        {
            return Err(SyncTransportError::RedirectBlocked);
        }
        Ok(reply)
    }

    async fn send_get_allowing_cdn_redirect(
        &self,
        url: &Url,
        probe_url: Option<&Url>,
    ) -> Result<(http::SyncHttpReply, Option<String>), SyncTransportError> {
        let headers = self.auth_headers();
        let (reply, final_url) = self
            .pool
            .send_following_same_origin(SyncHttpRequest {
                method: Method::GET,
                url,
                route: &self.route,
                allow_insecure_http: self.allow_insecure_http,
                certificate_pin: self.certificate_pin.clone(),
                headers: headers.clone(),
                body: None,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await?;

        if !http::is_redirect_status(reply.status) {
            let etag = Self::extract_etag(&reply.headers);
            return Ok((reply, etag));
        }

        let Some(mut dest) = http::resolve_redirect_url(&final_url, &reply.headers) else {
            return Err(SyncTransportError::RedirectBlocked);
        };
        if http::same_origin(&final_url, &dest) {
            return Err(SyncTransportError::RedirectBlocked);
        }

        // Cross-origin GET redirect (e.g. AList / OpenList 302 CDN download).
        // Never downgrade to plaintext HTTP unless explicitly allowed, and NEVER send
        // credentials (`Authorization` / `Cookie`) to the cross-origin target.
        let pre_etag = if let Some(pu) = probe_url {
            self.propfind_item(pu).await.ok().and_then(|p| p.etag)
        } else {
            None
        };

        let stripped = http::strip_auth_headers(&headers);
        for _ in 0..http::MAX_REDIRECT_HOPS {
            match dest.scheme() {
                "https" => {}
                "http" if self.allow_insecure_http => {}
                _ => return Err(SyncTransportError::RedirectBlocked),
            }
            let cdn_reply = http::send(SyncHttpRequest {
                method: Method::GET,
                url: &dest,
                route: &self.route,
                allow_insecure_http: self.allow_insecure_http,
                certificate_pin: None,
                headers: stripped.clone(),
                body: None,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await?;
            if http::is_redirect_status(cdn_reply.status) {
                let Some(next) = http::resolve_redirect_url(&dest, &cdn_reply.headers) else {
                    return Err(SyncTransportError::RedirectBlocked);
                };
                dest = next;
                continue;
            }
            if (200..=299).contains(&cdn_reply.status)
                && let (Some(pu), Some(before)) = (probe_url, pre_etag.as_deref())
                && let Ok(post) = self.propfind_item(pu).await
                && let Some(after) = post.etag.as_deref()
                && after != before
            {
                return Err(SyncTransportError::Conflict);
            }
            let etag = pre_etag.or_else(|| Self::extract_etag(&cdn_reply.headers));
            return Ok((cdn_reply, etag));
        }
        Err(SyncTransportError::RedirectBlocked)
    }

    fn is_jianguoyun_root_dir(dir_url: &Url) -> bool {
        let is_jianguoyun = dir_url.host_str().is_some_and(|host| {
            let lower = host.to_ascii_lowercase();
            lower == "dav.jianguoyun.com" || lower.ends_with(".jianguoyun.com")
        });
        is_jianguoyun && dir_url.path().trim_matches('/').eq_ignore_ascii_case("dav")
    }

    async fn try_mkcol(&self, dir_url: &Url) -> Result<bool, SyncTransportError> {
        let mkcol = Method::from_bytes(b"MKCOL").expect("valid method");
        let reply = self.send_req(mkcol, dir_url, Vec::new(), None).await?;
        if let Some(err) = http::rate_limit_error(&reply) {
            return Err(err);
        }
        match reply.status {
            200..=299 | 301 | 405 => Ok(true),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            // Jianguoyun returns 409 both when a folder ALREADY exists and when
            // MKCOL is forbidden for a top-level sync folder under `/dav/`.
            // Record refusal and let `PUT` or `PROPFIND` disambiguate.
            _ => Ok(false),
        }
    }

    async fn make_folders(&self, include_blobs: bool) -> Result<Option<Url>, SyncTransportError> {
        let mut first_refused = None;
        for dir in &self.parent_dirs {
            if !self.try_mkcol(dir).await? && first_refused.is_none() {
                first_refused = Some(dir.clone());
            }
        }
        if include_blobs && !self.try_mkcol(&self.blobs_dir_url).await? && first_refused.is_none() {
            first_refused = Some(self.blobs_dir_url.clone());
        }
        Ok(first_refused)
    }

    async fn propfind_item(&self, url: &Url) -> Result<RemoteProbe, SyncTransportError> {
        let propfind = Method::from_bytes(b"PROPFIND").expect("valid method");
        let headers = vec![(
            HeaderName::from_bytes(b"depth").expect("valid header"),
            HeaderValue::from_static("0"),
        )];
        let pf = self.send_req(propfind, url, headers, None).await?;
        if let Some(err) = http::rate_limit_error(&pf) {
            return Err(err);
        }
        match pf.status {
            200..=299 => Ok(RemoteProbe {
                exists: true,
                etag: Self::extract_etag(&pf.headers).or_else(|| parse_multistatus_etag(&pf.body)),
                updated_at: Self::extract_last_modified(&pf.headers),
            }),
            404 | 409 => Ok(RemoteProbe {
                exists: false,
                etag: None,
                updated_at: None,
            }),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            _ => Err(SyncTransportError::Unavailable),
        }
    }

    fn extract_etag(headers: &hyper::HeaderMap) -> Option<String> {
        headers
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }

    fn extract_last_modified(headers: &hyper::HeaderMap) -> Option<String> {
        headers
            .get(header::LAST_MODIFIED)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }

    fn encode_payload(
        &self,
        bytes: Vec<u8>,
    ) -> Result<(Vec<u8>, &'static str), SyncTransportError> {
        if !self.zip_mode {
            return Ok((bytes, "application/json; charset=utf-8"));
        }
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            writer
                .start_file("sync.json", options)
                .map_err(|_| SyncTransportError::Unavailable)?;
            writer
                .write_all(&bytes)
                .map_err(|_| SyncTransportError::Unavailable)?;
            writer
                .finish()
                .map_err(|_| SyncTransportError::Unavailable)?;
        }
        Ok((cursor.into_inner(), "application/zip"))
    }

    fn decode_payload(bytes: Vec<u8>) -> Result<Vec<u8>, SyncTransportError> {
        if bytes.len() >= 4 && &bytes[..4] == b"PK\x03\x04" {
            let mut archive =
                ZipArchive::new(Cursor::new(bytes)).map_err(|_| SyncTransportError::Unavailable)?;
            let has_sync_json = archive.index_for_name("sync.json").is_some();
            let mut entry = if has_sync_json {
                archive.by_name("sync.json")
            } else {
                archive.by_index(0)
            }
            .map_err(|_| SyncTransportError::Unavailable)?;
            let mut out = Vec::new();
            entry
                .read_to_end(&mut out)
                .map_err(|_| SyncTransportError::Unavailable)?;
            return Ok(out);
        }
        Ok(bytes)
    }

    fn conditional_headers(condition: PutCondition<'_>) -> Vec<(HeaderName, HeaderValue)> {
        let mut headers = Vec::new();
        match condition {
            PutCondition::CreateNew => {
                headers.push((header::IF_NONE_MATCH, HeaderValue::from_static("*")));
            }
            PutCondition::Unconditional => {}
            PutCondition::IfMatch(etag) => {
                let trimmed = etag.trim();
                if trimmed.is_empty() {
                    return headers;
                }
                if let Some(rest) = trimmed
                    .strip_prefix("W/")
                    .or_else(|| trimmed.strip_prefix("w/"))
                {
                    // Weak ETags are rejected by RFC 7232 `If-Match`; preserve `W/` inside
                    // RFC 4918 WebDAV `If: ([W/"..."])` (Apache mod_dav / InfiniCLOUD).
                    let rest = rest.trim();
                    let quoted = if rest.starts_with('"') && rest.ends_with('"') && rest.len() >= 2
                    {
                        rest.to_owned()
                    } else {
                        format!("\"{}\"", rest.trim_matches('"'))
                    };
                    let value = format!("([W/{quoted}])");
                    if let (Ok(name), Ok(val)) =
                        (HeaderName::from_bytes(b"if"), HeaderValue::from_str(&value))
                    {
                        headers.push((name, val));
                    }
                } else {
                    let quoted =
                        if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2
                        {
                            trimmed.to_owned()
                        } else {
                            format!("\"{}\"", trimmed.trim_matches('"'))
                        };
                    if let Ok(val) = HeaderValue::from_str(&quoted) {
                        headers.push((header::IF_MATCH, val));
                    }
                }
            }
        }
        headers
    }
}

/// Extracts `<getetag>` / `<D:getetag>` from a WebDAV `207 Multi-Status` XML body.
fn parse_multistatus_etag(xml_bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(xml_bytes).ok()?;
    let lower = text.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find("getetag") {
        let idx = search_from + rel;
        // Ensure this is an opening tag like `<getetag>` or `<d:getetag ...>`, not a closing tag.
        let before = &lower[..idx];
        let Some(lt_pos) = before.rfind('<') else {
            search_from = idx + 7;
            continue;
        };
        let tag_prefix = &lower[lt_pos + 1..idx];
        let valid_prefix = tag_prefix.is_empty()
            || (tag_prefix.ends_with(':')
                && !tag_prefix.starts_with('/')
                && tag_prefix[..tag_prefix.len() - 1]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')));
        if !valid_prefix {
            search_from = idx + 7;
            continue;
        }
        let after_name = &lower[idx + 7..];
        let next_ch = after_name.chars().next()?;
        if !matches!(next_ch, '>' | ' ' | '\t' | '\r' | '\n' | '/') {
            search_from = idx + 7;
            continue;
        }
        let gt_rel = after_name.find('>')?;
        if after_name[..gt_rel].trim_end().ends_with('/') {
            search_from = idx + 7 + gt_rel + 1;
            continue;
        }
        let content_start = idx + 7 + gt_rel + 1;
        let close_rel = lower[content_start..].find("</")?;
        let raw = text[content_start..content_start + close_rel].trim();
        if raw.is_empty() {
            return None;
        }
        let unescaped = raw.replace("&quot;", "\"").replace("&amp;", "&");
        return Some(unescaped);
    }
    None
}

impl SyncTransport for WebDavTransport {
    fn supports_external_blobs(&self) -> bool {
        true
    }

    fn test_access(&self) -> BoxFuture<'_, Result<(), SyncTransportError>> {
        Box::pin(async move {
            let target_dir = self.parent_dirs.last().unwrap_or(&self.base_url);
            if Self::is_jianguoyun_root_dir(target_dir) {
                return Err(SyncTransportError::DirectoryMissing);
            }

            let propfind = Method::from_bytes(b"PROPFIND").expect("valid method");
            let headers = vec![(
                HeaderName::from_bytes(b"depth").expect("valid header"),
                HeaderValue::from_static("0"),
            )];
            let base_reply = self
                .send_req(propfind, &self.base_url, headers, None)
                .await?;
            if let Some(err) = http::rate_limit_error(&base_reply) {
                return Err(err);
            }
            match base_reply.status {
                200..=299 => {}
                404 | 409 => {
                    let _ = self.try_mkcol(&self.base_url).await?;
                    let probe = self.propfind_item(&self.base_url).await?;
                    if !probe.exists {
                        return Err(SyncTransportError::DirectoryMissing);
                    }
                }
                401 | 403 => return Err(SyncTransportError::AuthFailed),
                _ => return Err(SyncTransportError::Unavailable),
            }

            let _ = self.make_folders(false).await?;
            if let Some(last_parent) = self.parent_dirs.last() {
                let probe = self.propfind_item(last_parent).await?;
                if !probe.exists {
                    return Err(SyncTransportError::DirectoryMissing);
                }
            }
            self.dirs_ensured.store(true, Ordering::Relaxed);
            Ok(())
        })
    }

    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>> {
        Box::pin(async move {
            let reply = self
                .send_req(Method::HEAD, &self.document_url, Vec::new(), None)
                .await?;
            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }
            match reply.status {
                200..=299 => {
                    let etag = Self::extract_etag(&reply.headers);
                    let updated_at = Self::extract_last_modified(&reply.headers);
                    if etag.is_some() {
                        Ok(RemoteProbe {
                            exists: true,
                            etag,
                            updated_at,
                        })
                    } else if let Ok(pf) = self.propfind_item(&self.document_url).await {
                        Ok(RemoteProbe {
                            exists: true,
                            etag: pf.etag,
                            updated_at: updated_at.or(pf.updated_at),
                        })
                    } else {
                        Ok(RemoteProbe {
                            exists: true,
                            etag: None,
                            updated_at,
                        })
                    }
                }
                404 | 409 => Ok(RemoteProbe {
                    exists: false,
                    etag: None,
                    updated_at: None,
                }),
                401 | 403 => Err(SyncTransportError::AuthFailed),
                405 | 501 => self.propfind_item(&self.document_url).await,
                _ => Err(SyncTransportError::Unavailable),
            }
        })
    }

    fn fetch_document(&self) -> BoxFuture<'_, Result<Option<RemoteDocument>, SyncTransportError>> {
        Box::pin(async move {
            let (reply, etag_from_redirect) = self
                .send_get_allowing_cdn_redirect(&self.document_url, Some(&self.document_url))
                .await?;
            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }
            match reply.status {
                200..=299 => {
                    self.dirs_ensured.store(true, Ordering::Relaxed);
                    let mut etag =
                        etag_from_redirect.or_else(|| Self::extract_etag(&reply.headers));
                    let updated_at = Self::extract_last_modified(&reply.headers);
                    if etag.is_none()
                        && let Ok(pf) = self.propfind_item(&self.document_url).await
                    {
                        etag = pf.etag;
                    }
                    let bytes = Self::decode_payload(reply.body)?;
                    Ok(Some(RemoteDocument {
                        bytes,
                        etag,
                        updated_at,
                    }))
                }
                404 | 409 => Ok(None),
                401 | 403 => Err(SyncTransportError::AuthFailed),
                _ => Err(SyncTransportError::Unavailable),
            }
        })
    }

    fn put_document<'a>(
        &'a self,
        bytes: Vec<u8>,
        condition: PutCondition<'a>,
    ) -> BoxFuture<'a, Result<PutOutcome, SyncTransportError>> {
        Box::pin(async move {
            let target_dir = self.parent_dirs.last().unwrap_or(&self.base_url);
            if Self::is_jianguoyun_root_dir(target_dir) {
                return Err(SyncTransportError::DirectoryMissing);
            }
            // Skip redundant parent `MKCOL` bursts when updating an existing file (`IfMatch`)
            // or when this transport instance has already verified the parent collection.
            let mut ensured_upfront = false;
            if !matches!(condition, PutCondition::IfMatch(_))
                && !self.dirs_ensured.load(Ordering::Relaxed)
            {
                let _ = self.make_folders(false).await?;
                ensured_upfront = true;
            }
            let (payload, content_type) = self.encode_payload(bytes)?;
            let build_headers = |cond: PutCondition<'a>| {
                let mut h = Self::conditional_headers(cond);
                h.push((header::CONTENT_TYPE, HeaderValue::from_static(content_type)));
                h
            };

            let mut reply = self
                .send_req(
                    Method::PUT,
                    &self.document_url,
                    build_headers(condition),
                    Some(payload.clone()),
                )
                .await?;

            // If we skipped upfront `MKCOL` and the parent folder was removed externally,
            // create folders lazily and retry `PUT` once (preserving `condition`).
            if matches!(reply.status, 404 | 409) && !ensured_upfront {
                let dir_probe = self.propfind_item(target_dir).await?;
                if !dir_probe.exists {
                    let _ = self.make_folders(false).await?;
                    let after_probe = self.propfind_item(target_dir).await?;
                    if !after_probe.exists {
                        return Err(SyncTransportError::DirectoryMissing);
                    }
                    reply = self
                        .send_req(
                            Method::PUT,
                            &self.document_url,
                            build_headers(condition),
                            Some(payload.clone()),
                        )
                        .await?;
                }
            }

            // Some WebDAV servers reject `If-None-Match: *` with 412 even when the file
            // does not exist yet. Disambiguate via PROPFIND/HEAD before treating as Conflict.
            if reply.status == 412 && matches!(condition, PutCondition::CreateNew) {
                let probe = self.probe().await?;
                if probe.exists {
                    return Err(SyncTransportError::Conflict);
                }
                let retry_headers =
                    vec![(header::CONTENT_TYPE, HeaderValue::from_static(content_type))];
                reply = self
                    .send_req(
                        Method::PUT,
                        &self.document_url,
                        retry_headers,
                        Some(payload),
                    )
                    .await?;
            }

            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }

            match reply.status {
                200..=299 => {
                    self.dirs_ensured.store(true, Ordering::Relaxed);
                    let etag = Self::extract_etag(&reply.headers);
                    let updated_at = Self::extract_last_modified(&reply.headers);
                    Ok(PutOutcome {
                        etag,
                        updated_at,
                        created_gist_id: None,
                    })
                }
                412 => Err(SyncTransportError::Conflict),
                401 | 403 => Err(SyncTransportError::AuthFailed),
                404 | 409 => {
                    // Always verify parent directory existence via `PROPFIND` instead of
                    // assuming a prior `MKCOL 409` (e.g. Jianguoyun on existing folders)
                    // meant the folder was missing.
                    let dir_probe = self.propfind_item(target_dir).await?;
                    if !dir_probe.exists {
                        return Err(SyncTransportError::DirectoryMissing);
                    }
                    if reply.status == 404 && matches!(condition, PutCondition::IfMatch(_)) {
                        return Err(SyncTransportError::Conflict);
                    }
                    Err(SyncTransportError::Unavailable)
                }
                _ => Err(SyncTransportError::Unavailable),
            }
        })
    }

    fn get_blob<'a>(
        &'a self,
        blob_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, SyncTransportError>> {
        Box::pin(async move {
            let url = self
                .blobs_dir_url
                .join(&format!("{blob_id}.enc"))
                .map_err(|_| SyncTransportError::InvalidConfig)?;
            let (reply, _) = self.send_get_allowing_cdn_redirect(&url, None).await?;
            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }
            match reply.status {
                200..=299 => Ok(Some(reply.body)),
                404 | 409 => Ok(None),
                401 | 403 => Err(SyncTransportError::AuthFailed),
                _ => Err(SyncTransportError::Unavailable),
            }
        })
    }

    fn put_blob<'a>(
        &'a self,
        blob_id: &'a str,
        bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<(), SyncTransportError>> {
        Box::pin(async move {
            let mut ensured_upfront = false;
            if !self.blobs_dir_ensured.load(Ordering::Relaxed) {
                let _ = self.make_folders(true).await?;
                ensured_upfront = true;
            }
            let url = self
                .blobs_dir_url
                .join(&format!("{blob_id}.enc"))
                .map_err(|_| SyncTransportError::InvalidConfig)?;
            let make_headers = || {
                vec![(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                )]
            };
            let mut reply = self
                .send_req(Method::PUT, &url, make_headers(), Some(bytes.clone()))
                .await?;
            if matches!(reply.status, 404 | 409) && !ensured_upfront {
                let dir_probe = self.propfind_item(&self.blobs_dir_url).await?;
                if !dir_probe.exists {
                    let _ = self.make_folders(true).await?;
                    let after_probe = self.propfind_item(&self.blobs_dir_url).await?;
                    if !after_probe.exists {
                        return Err(SyncTransportError::DirectoryMissing);
                    }
                    reply = self
                        .send_req(Method::PUT, &url, make_headers(), Some(bytes))
                        .await?;
                }
            }
            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }
            match reply.status {
                200..=299 => {
                    self.blobs_dir_ensured.store(true, Ordering::Relaxed);
                    Ok(())
                }
                401 | 403 => Err(SyncTransportError::AuthFailed),
                404 | 409 => {
                    let dir_probe = self.propfind_item(&self.blobs_dir_url).await?;
                    if !dir_probe.exists {
                        return Err(SyncTransportError::DirectoryMissing);
                    }
                    Err(SyncTransportError::Unavailable)
                }
                _ => Err(SyncTransportError::Unavailable),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[derive(Default)]
    struct MockDavState {
        mkcol_paths: Vec<String>,
        put_if_match: Vec<Option<String>>,
        put_if_none_match: Vec<Option<String>>,
        put_if_header: Vec<Option<String>>,
        files: HashMap<String, (Vec<u8>, String)>,
        existing_dirs: std::collections::HashSet<String>,
        use_weak_etag: bool,
        force_302_cross_host_put: bool,
        force_412_once: bool,
        jianguoyun_mode: bool,
        head_returns_405: bool,
    }

    async fn spawn_mock_dav(state: Arc<Mutex<MockDavState>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let state = state.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let mut lines = req.split("\r\n");
                    let first = lines.next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("/").to_owned();
                    let mut headers_map = HashMap::new();
                    let mut content_len = 0usize;
                    for line in lines {
                        if line.is_empty() {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            let kl = k.trim().to_ascii_lowercase();
                            let vl = v.trim().to_owned();
                            if kl == "content-length" {
                                content_len = vl.parse().unwrap_or(0);
                            }
                            headers_map.insert(kl, vl);
                        }
                    }
                    let body_start = req.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                    let mut body = buf[body_start..n].to_vec();
                    while body.len() < content_len {
                        let mut more = vec![0u8; content_len - body.len()];
                        let m = socket.read(&mut more).await.unwrap_or(0);
                        if m == 0 {
                            break;
                        }
                        body.extend_from_slice(&more[..m]);
                    }

                    let response = {
                        let mut st = state.lock().unwrap();
                        if st.force_302_cross_host_put && method == "PUT" {
                            b"HTTP/1.1 302 Found\r\nLocation: https://evil.example/leak\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                .to_vec()
                        } else if method == "MKCOL" {
                            st.mkcol_paths.push(path.clone());
                            if st.jianguoyun_mode {
                                b"HTTP/1.1 409 Conflict\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                            } else {
                                st.existing_dirs.insert(path);
                                b"HTTP/1.1 201 Created\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                            }
                        } else if method == "PUT" {
                            st.put_if_match.push(headers_map.get("if-match").cloned());
                            st.put_if_none_match
                                .push(headers_map.get("if-none-match").cloned());
                            st.put_if_header.push(headers_map.get("if").cloned());
                            if st.jianguoyun_mode {
                                let parent = path
                                    .rfind('/')
                                    .map(|i| path[..=i].to_owned())
                                    .unwrap_or_else(|| "/".to_owned());
                                if !st.existing_dirs.contains(&parent) {
                                    b"HTTP/1.1 409 Conflict\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                                } else {
                                    let etag = format!("\"jgy-v{}\"", st.files.len() + 1);
                                    st.files.insert(path, (body, etag.clone()));
                                    format!(
                                        "HTTP/1.1 201 Created\r\nETag: {etag}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                    )
                                    .into_bytes()
                                }
                            } else if st.force_412_once {
                                st.force_412_once = false;
                                b"HTTP/1.1 412 Precondition Failed\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                    .to_vec()
                            } else {
                                let etag = if st.use_weak_etag {
                                    format!("W/\"v{}\"", st.files.len() + 1)
                                } else {
                                    format!("\"v{}\"", st.files.len() + 1)
                                };
                                st.files.insert(path, (body, etag.clone()));
                                format!(
                                    "HTTP/1.1 201 Created\r\nETag: {etag}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                )
                                .into_bytes()
                            }
                        } else if method == "HEAD" {
                            if st.head_returns_405 {
                                b"HTTP/1.1 405 Method Not Allowed\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                    .to_vec()
                            } else if let Some((_, etag)) = st.files.get(&path) {
                                format!(
                                    "HTTP/1.1 200 OK\r\nETag: {etag}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                )
                                .into_bytes()
                            } else if st.jianguoyun_mode {
                                b"HTTP/1.1 409 Conflict\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                            }
                        } else if method == "GET" {
                            if let Some((data, etag)) = st.files.get(&path) {
                                let mut resp = format!(
                                    "HTTP/1.1 200 OK\r\nETag: {etag}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                                    data.len()
                                )
                                .into_bytes();
                                resp.extend_from_slice(data);
                                resp
                            } else if st.jianguoyun_mode {
                                b"HTTP/1.1 409 Conflict\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                            }
                        } else if method == "PROPFIND" {
                            if path == "/dav/" || st.existing_dirs.contains(&path) {
                                b"HTTP/1.1 207 Multi-Status\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                            } else if let Some((_, etag)) = st.files.get(&path) {
                                let xml = format!(
                                    "<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\"><D:response><D:propstat><D:prop><D:getetag>{}</D:getetag></D:prop></D:propstat></D:response></D:multistatus>",
                                    etag.replace('"', "&quot;")
                                );
                                format!(
                                    "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{xml}",
                                    xml.len()
                                )
                                .into_bytes()
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                            }
                        } else {
                            b"HTTP/1.1 207 Multi-Status\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                        }
                    };
                    let _ = socket.write_all(&response).await;
                });
            }
        });
        format!("http://{addr}/dav/")
    }

    #[tokio::test]
    async fn webdav_mkcol_trailing_slash_weak_etag_zip_and_cross_host_302() {
        let state = Arc::new(Mutex::new(MockDavState {
            use_weak_etag: true,
            ..Default::default()
        }));
        let base = spawn_mock_dav(state.clone()).await;

        let transport = WebDavTransport::new(
            &base,
            "MailX/sync/snapshot.zip",
            "user".into(),
            Some(SecretValue::new("pass".into())),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        let put1 = transport
            .put_document(br#"{"hello":"zip"}"#.to_vec(), PutCondition::CreateNew)
            .await
            .unwrap();
        assert_eq!(put1.etag.as_deref(), Some("W/\"v1\""));

        // Verify MKCOL paths ended with trailing slash and CreateNew sent If-None-Match: *.
        {
            let st = state.lock().unwrap();
            assert!(st.mkcol_paths.iter().all(|p| p.ends_with('/')));
            assert!(st.mkcol_paths.iter().any(|p| p == "/dav/MailX/"));
            assert!(st.mkcol_paths.iter().any(|p| p == "/dav/MailX/sync/"));
            assert_eq!(st.put_if_none_match.first().unwrap().as_deref(), Some("*"));
        }

        // Fetch decodes the ZIP transparently.
        let fetched = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(fetched.bytes, br#"{"hello":"zip"}"#);

        // Next PUT with weak ETag must preserve `W/` inside WebDAV `If` header.
        let _ = transport
            .put_document(
                br#"{"hello":"v2"}"#.to_vec(),
                PutCondition::IfMatch(put1.etag.as_deref().unwrap()),
            )
            .await
            .unwrap();
        {
            let st = state.lock().unwrap();
            assert_eq!(st.put_if_match.last().unwrap(), &None);
            assert_eq!(
                st.put_if_header.last().unwrap().as_deref(),
                Some("([W/\"v1\"])")
            );
        }

        // 412 returns Conflict
        state.lock().unwrap().force_412_once = true;
        assert_eq!(
            transport
                .put_document(
                    br#"{"hello":"v3"}"#.to_vec(),
                    PutCondition::IfMatch("\"v2\"")
                )
                .await
                .unwrap_err(),
            SyncTransportError::Conflict
        );

        // Cross-host 302 on PUT is blocked
        state.lock().unwrap().force_302_cross_host_put = true;
        assert_eq!(
            transport
                .put_document(br#"{"hello":"v4"}"#.to_vec(), PutCondition::Unconditional)
                .await
                .unwrap_err(),
            SyncTransportError::RedirectBlocked
        );
    }

    #[tokio::test]
    async fn webdav_jianguoyun_409_directory_and_propfind_xml_etag() {
        let state = Arc::new(Mutex::new(MockDavState {
            jianguoyun_mode: true,
            ..Default::default()
        }));
        let base = spawn_mock_dav(state.clone()).await;

        let transport = WebDavTransport::new(
            &base,
            "mailx/mailx-sync.v1.json",
            "user@example.com".into(),
            Some(SecretValue::new("app-password".into())),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        // Missing parent directory: GET returns 409 -> Ok(None), but test_access & PUT report DirectoryMissing.
        assert!(transport.fetch_document().await.unwrap().is_none());
        assert_eq!(
            transport.test_access().await.unwrap_err(),
            SyncTransportError::DirectoryMissing
        );
        assert_eq!(
            transport
                .put_document(br#"{"v":1}"#.to_vec(), PutCondition::CreateNew)
                .await
                .unwrap_err(),
            SyncTransportError::DirectoryMissing
        );

        // User creates the folder on Jianguoyun: MKCOL still returns 409, yet test_access and PUT succeed!
        state
            .lock()
            .unwrap()
            .existing_dirs
            .insert("/dav/mailx/".to_owned());
        transport.test_access().await.unwrap();
        let put = transport
            .put_document(br#"{"v":1}"#.to_vec(), PutCondition::CreateNew)
            .await
            .unwrap();
        assert_eq!(put.etag.as_deref(), Some("\"jgy-v1\""));

        // HEAD 405 falls back to PROPFIND and extracts <D:getetag> from XML body.
        state.lock().unwrap().head_returns_405 = true;
        let probe = transport.probe().await.unwrap();
        assert!(probe.exists);
        assert_eq!(probe.etag.as_deref(), Some("\"jgy-v1\""));
    }

    #[tokio::test]
    async fn webdav_test_access_rejects_missing_base_dir_and_jianguoyun_root() {
        let state = Arc::new(Mutex::new(MockDavState {
            jianguoyun_mode: true,
            ..Default::default()
        }));
        let base = spawn_mock_dav(state.clone()).await;

        // Flat remote_path under a non-existent base folder whose MKCOL is refused must fail test_access.
        let missing_base = format!("{base}MissingFolder/");
        let transport = WebDavTransport::new(
            &missing_base,
            "mailx-sync.v1.json",
            "user@example.com".into(),
            Some(SecretValue::new("app-password".into())),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        assert_eq!(
            transport.test_access().await.unwrap_err(),
            SyncTransportError::DirectoryMissing
        );
        assert_eq!(
            transport
                .put_document(br#"{"v":1}"#.to_vec(), PutCondition::CreateNew)
                .await
                .unwrap_err(),
            SyncTransportError::DirectoryMissing
        );

        // Once the folder exists, test_access succeeds.
        state
            .lock()
            .unwrap()
            .existing_dirs
            .insert("/dav/MissingFolder/".to_owned());
        transport.test_access().await.unwrap();

        // Jianguoyun `/dav/` root with flat filename (no sync folder segment) fails immediately.
        let jgy_root = WebDavTransport::new(
            "https://dav.jianguoyun.com/dav/",
            "mailx-sync.v1.json",
            "user@example.com".into(),
            Some(SecretValue::new("app-password".into())),
            NetRoute::default(),
            false,
            None,
        )
        .unwrap();
        assert_eq!(
            jgy_root.test_access().await.unwrap_err(),
            SyncTransportError::DirectoryMissing
        );
    }

    #[tokio::test]
    async fn webdav_skips_mkcol_on_if_match_and_classifies_409_404_and_429() {
        #[derive(Default)]
        struct ServerState {
            mkcol_count: usize,
            put_status: u16,
            put_retry_after: Option<&'static str>,
            parent_exists: bool,
        }
        let state = Arc::new(Mutex::new(ServerState {
            mkcol_count: 0,
            put_status: 204,
            put_retry_after: None,
            parent_exists: true,
        }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state_bg = state.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let state = state_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 32 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let method = first.split_whitespace().next().unwrap_or("");
                    let resp = {
                        let mut st = state.lock().unwrap();
                        match method {
                            "MKCOL" => {
                                st.mkcol_count += 1;
                                "HTTP/1.1 409 Conflict\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                    .to_owned()
                            }
                            "PROPFIND" => {
                                if st.parent_exists {
                                    let xml = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:"><D:response><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>"#;
                                    format!(
                                        "HTTP/1.1 207 Multi-Status\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{xml}",
                                        xml.len()
                                    )
                                } else {
                                    "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                        .to_owned()
                                }
                            }
                            "PUT" => {
                                let extra = st
                                    .put_retry_after
                                    .map(|ra| format!("Retry-After: {ra}\r\n"))
                                    .unwrap_or_default();
                                match st.put_status {
                                    204 => "HTTP/1.1 204 No Content\r\nETag: \"v2\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned(),
                                    404 => "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned(),
                                    409 => "HTTP/1.1 409 Conflict\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned(),
                                    429 => format!("HTTP/1.1 429 Too Many Requests\r\n{extra}Connection: close\r\nContent-Length: 0\r\n\r\n"),
                                    _ => "HTTP/1.1 500 Internal Server Error\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned(),
                                }
                            }
                            _ => {
                                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                    .to_owned()
                            }
                        }
                    };
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let transport = WebDavTransport::new(
            &format!("http://{addr}/dav/"),
            "mailx/mailx-sync.v1.json",
            "alice".into(),
            Some(SecretValue::new("pw".into())),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        // 1. IfMatch update skips upfront MKCOL completely.
        let out = transport
            .put_document(br#"{"v":2}"#.to_vec(), PutCondition::IfMatch("\"v1\""))
            .await
            .unwrap();
        assert_eq!(out.etag.as_deref(), Some("\"v2\""));
        assert_eq!(state.lock().unwrap().mkcol_count, 0);

        // 2. Transient PUT 409 while parent directory exists -> Unavailable (NOT DirectoryMissing).
        state.lock().unwrap().put_status = 409;
        assert_eq!(
            transport
                .put_document(br#"{"v":3}"#.to_vec(), PutCondition::IfMatch("\"v2\""))
                .await
                .unwrap_err(),
            SyncTransportError::Unavailable
        );

        // 3. PUT 404 on IfMatch while parent directory exists -> Conflict.
        state.lock().unwrap().put_status = 404;
        assert_eq!(
            transport
                .put_document(br#"{"v":3}"#.to_vec(), PutCondition::IfMatch("\"v2\""))
                .await
                .unwrap_err(),
            SyncTransportError::Conflict
        );

        // 4. PUT 429 with Retry-After -> RateLimited with parsed retry_after_secs.
        {
            let mut st = state.lock().unwrap();
            st.put_status = 429;
            st.put_retry_after = Some("45");
        }
        assert_eq!(
            transport
                .put_document(br#"{"v":3}"#.to_vec(), PutCondition::IfMatch("\"v2\""))
                .await
                .unwrap_err(),
            SyncTransportError::RateLimited {
                retry_after_secs: Some(45)
            }
        );
    }
}
