//! GitHub Gist and Gitee Snippet sync transport.
//!
//! Strictly HTTPS (never exposes dangerous HTTP or certificate-pin options).
//! Supports auto-creating a private gist/snippet on first push when `gist_id`
//! is left blank, and lightweight `updated_at` / `ETag` probing.

use hyper::Method;
use hyper::header::{self, HeaderName, HeaderValue};
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use crate::net::{CertificatePin, NetRoute};
use crate::secrets::SecretValue;

use super::http::{self, DEFAULT_TIMEOUT, MAX_SYNC_RESPONSE_BYTES, SyncHttpRequest};
use super::{
    BoxFuture, PutCondition, PutOutcome, RemoteDocument, RemoteProbe, SyncTransport,
    SyncTransportError,
};
use crate::e2ee_sync::model::SYNC_DOCUMENT_FILENAME;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GistProvider {
    GitHub,
    Gitee,
}

pub struct GistTransport {
    provider: GistProvider,
    api_base: Url,
    gist_id: String,
    filename: String,
    token: SecretValue,
    route: NetRoute,
    allow_insecure_http: bool,
    certificate_pin: Option<CertificatePin>,
}

#[cfg(test)]
static TEST_GITHUB_API_BASE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[cfg(test)]
pub(crate) struct TestGithubApiBaseGuard;

#[cfg(test)]
impl Drop for TestGithubApiBaseGuard {
    fn drop(&mut self) {
        if let Ok(mut slot) = TEST_GITHUB_API_BASE.lock() {
            *slot = None;
        }
    }
}

#[cfg(test)]
pub(crate) fn override_github_api_base_for_test(base: String) -> TestGithubApiBaseGuard {
    if let Ok(mut slot) = TEST_GITHUB_API_BASE.lock() {
        *slot = Some(base);
    }
    TestGithubApiBaseGuard
}

/// Normalizes a user-entered Gist/Gitee snippet ID, extracting the trailing ID
/// segment if the user pasted a full web URL (e.g. `https://gist.github.com/u/abc`).
pub fn normalize_gist_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let without_frag = trimmed.split('#').next().unwrap_or(trimmed);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    let cleaned = without_query.trim_end_matches('/');
    cleaned
        .rsplit('/')
        .next()
        .unwrap_or(cleaned)
        .trim()
        .to_owned()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Parses a GitHub Gist or Gitee Snippet JSON response, handling Gitee quirks:
/// - Response may be wrapped in a 1-element JSON array `[{...}]`.
/// - `files` may be encoded as a JSON string `"{\"name\":{...}}"` instead of an object.
fn parse_gist_response(body: &[u8]) -> Result<Value, SyncTransportError> {
    let parsed: Value =
        serde_json::from_slice(body).map_err(|_| SyncTransportError::Unavailable)?;
    let mut obj = match parsed {
        Value::Object(map) => Value::Object(map),
        Value::Array(mut arr) => {
            if let Some(first) = arr.drain(..).next()
                && first.is_object()
            {
                first
            } else {
                return Err(SyncTransportError::Unavailable);
            }
        }
        _ => return Err(SyncTransportError::Unavailable),
    };
    if let Some(Value::String(files_str)) = obj.get("files")
        && let Ok(files_val) = serde_json::from_str::<Value>(files_str)
        && files_val.is_object()
        && let Some(map) = obj.as_object_mut()
    {
        map.insert("files".to_owned(), files_val);
    }
    Ok(obj)
}

fn is_allowed_gitee_raw_host(api_base: &Url, raw_url: &Url) -> bool {
    let Some(raw_host) = raw_url.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    if let Some(api_host) = api_base.host_str().map(str::to_ascii_lowercase)
        && raw_host == api_host
    {
        return true;
    }
    raw_host == "gitee.com" || raw_host.ends_with(".gitee.com")
}

fn normalize_gists_api_base(
    provider: GistProvider,
    raw_api_url: &str,
) -> Result<Url, SyncTransportError> {
    let trimmed = raw_api_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        let default = match provider {
            GistProvider::GitHub => "https://api.github.com/gists",
            GistProvider::Gitee => "https://gitee.com/api/v5/gists",
        };
        return Url::parse(default).map_err(|_| SyncTransportError::InvalidConfig);
    }
    let parsed = Url::parse(trimmed).map_err(|_| SyncTransportError::InvalidConfig)?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err(SyncTransportError::InvalidConfig);
    }
    let path = parsed.path().trim_end_matches('/');
    let host = parsed
        .host_str()
        .map(|h| h.to_ascii_lowercase())
        .unwrap_or_default();
    let final_str = match provider {
        GistProvider::GitHub => {
            if path.ends_with("/gists") {
                trimmed.to_owned()
            } else if host == "github.com" && path.is_empty() {
                "https://api.github.com/gists".to_owned()
            } else if host == "api.github.com" || path.ends_with("/api/v3") || !path.is_empty() {
                format!("{trimmed}/gists")
            } else {
                format!("{trimmed}/api/v3/gists")
            }
        }
        GistProvider::Gitee => {
            if path.ends_with("/gists") {
                trimmed.to_owned()
            } else if path.is_empty() {
                format!("{trimmed}/api/v5/gists")
            } else {
                format!("{trimmed}/gists")
            }
        }
    };
    Url::parse(&final_str).map_err(|_| SyncTransportError::InvalidConfig)
}

impl GistTransport {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        provider: GistProvider,
        api_url: &str,
        gist_id: String,
        filename: String,
        token: SecretValue,
        route: NetRoute,
        allow_insecure_http: bool,
        certificate_pin: Option<CertificatePin>,
    ) -> Result<Self, SyncTransportError> {
        #[cfg(test)]
        if provider == GistProvider::GitHub
            && api_url.trim().is_empty()
            && let Ok(slot) = TEST_GITHUB_API_BASE.lock()
            && let Some(override_base) = slot.as_deref()
        {
            return Self::with_api_base(
                provider,
                override_base,
                gist_id,
                filename,
                token,
                route,
                true,
                None,
            );
        }
        let base = normalize_gists_api_base(provider, api_url)?;
        Self::from_parsed_base(
            provider,
            base,
            gist_id,
            filename,
            token,
            route,
            allow_insecure_http,
            certificate_pin,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn with_api_base(
        provider: GistProvider,
        api_base: &str,
        gist_id: String,
        filename: String,
        token: SecretValue,
        route: NetRoute,
        allow_insecure_http: bool,
        certificate_pin: Option<CertificatePin>,
    ) -> Result<Self, SyncTransportError> {
        let base = normalize_gists_api_base(provider, api_base)?;
        Self::from_parsed_base(
            provider,
            base,
            gist_id,
            filename,
            token,
            route,
            allow_insecure_http,
            certificate_pin,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn from_parsed_base(
        provider: GistProvider,
        api_base: Url,
        gist_id: String,
        filename: String,
        token: SecretValue,
        route: NetRoute,
        allow_insecure_http: bool,
        certificate_pin: Option<CertificatePin>,
    ) -> Result<Self, SyncTransportError> {
        if api_base.scheme() == "http" && !allow_insecure_http {
            return Err(SyncTransportError::Tls);
        }
        let filename = if filename.trim().is_empty() {
            SYNC_DOCUMENT_FILENAME.to_owned()
        } else {
            filename.trim().to_owned()
        };
        if filename.contains('/') || filename.contains('\\') || filename == "." || filename == ".."
        {
            return Err(SyncTransportError::InvalidConfig);
        }
        Ok(Self {
            provider,
            api_base,
            gist_id: normalize_gist_id(&gist_id),
            filename,
            token,
            route,
            allow_insecure_http,
            certificate_pin,
        })
    }

    fn allow_http(&self) -> bool {
        self.allow_insecure_http
    }

    fn gist_url(&self, id: &str, extra_query: &[(&str, &str)]) -> Result<Url, SyncTransportError> {
        let mut s = self.api_base.as_str().trim_end_matches('/').to_owned();
        if !id.is_empty() {
            s.push('/');
            s.push_str(id);
        }
        let mut url = Url::parse(&s).map_err(|_| SyncTransportError::InvalidConfig)?;
        {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in extra_query {
                pairs.append_pair(k, v);
            }
            if self.provider == GistProvider::Gitee {
                // Gitee API v5 requires/prefers `access_token` as a query parameter.
                pairs.append_pair("access_token", self.token.expose_secret());
            }
        }
        Ok(url)
    }

    fn auth_headers(&self) -> Vec<(HeaderName, HeaderValue)> {
        let mut headers = vec![(
            header::ACCEPT,
            HeaderValue::from_static(match self.provider {
                GistProvider::GitHub => "application/vnd.github+json",
                GistProvider::Gitee => "application/json",
            }),
        )];
        if self.provider == GistProvider::GitHub {
            headers.push((
                HeaderName::from_static("x-github-api-version"),
                HeaderValue::from_static("2022-11-28"),
            ));
            let auth = format!("Bearer {}", self.token.expose_secret());
            if let Some(val) = http::sensitive_header(&auth) {
                headers.push((header::AUTHORIZATION, val));
            }
        }
        headers
    }

    fn revision_tag(&self, json: &Value, content_bytes: Option<&[u8]>) -> Option<String> {
        match self.provider {
            GistProvider::GitHub => json
                .get("history")
                .and_then(|h| h.as_array())
                .and_then(|arr| arr.first())
                .and_then(|entry| entry.get("version"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    json.get("updated_at")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                })
                .or_else(|| content_bytes.map(sha256_hex)),
            GistProvider::Gitee => content_bytes.map(sha256_hex).or_else(|| {
                json.get("updated_at")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            }),
        }
    }

    async fn fetch_gist_json(&self) -> Result<Option<(Value, Option<String>)>, SyncTransportError> {
        if self.gist_id.is_empty() {
            return Ok(None);
        }
        let url = self.gist_url(&self.gist_id, &[])?;
        let reply = http::send(SyncHttpRequest {
            method: Method::GET,
            url: &url,
            route: &self.route,
            allow_insecure_http: self.allow_http(),
            certificate_pin: self.certificate_pin.clone(),
            headers: self.auth_headers(),
            body: None,
            timeout: DEFAULT_TIMEOUT,
            max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
        })
        .await?;
        match reply.status {
            200..=299 => {
                let etag = reply
                    .headers
                    .get(header::ETAG)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.trim().to_owned());
                let json = parse_gist_response(&reply.body)?;
                Ok(Some((json, etag)))
            }
            // A specifically configured gist/snippet ID returning 404 means the resource
            // does not exist or the token cannot access it — never treat as an empty vault!
            404 => Err(SyncTransportError::NotFound),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            _ => Err(SyncTransportError::Unavailable),
        }
    }

    async fn extract_file_bytes(&self, file_obj: &Value) -> Result<Vec<u8>, SyncTransportError> {
        let truncated = file_obj
            .get("truncated")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if truncated && let Some(raw_url_str) = file_obj.get("raw_url").and_then(|v| v.as_str()) {
            let mut raw_url =
                Url::parse(raw_url_str).map_err(|_| SyncTransportError::Unavailable)?;
            let same_host = raw_url.host() == self.api_base.host();
            let allow_http_raw = same_host && self.allow_http();
            if self.provider == GistProvider::Gitee
                && is_allowed_gitee_raw_host(&self.api_base, &raw_url)
                && (raw_url.scheme() == "https" || allow_http_raw)
            {
                let has_token = raw_url.query_pairs().any(|(k, _)| k == "access_token");
                if !has_token {
                    raw_url
                        .query_pairs_mut()
                        .append_pair("access_token", self.token.expose_secret());
                }
            }
            // Never forward PAT Authorization header to raw_url host.
            let raw_reply = http::send(SyncHttpRequest {
                method: Method::GET,
                url: &raw_url,
                route: &self.route,
                allow_insecure_http: allow_http_raw,
                certificate_pin: if same_host {
                    self.certificate_pin.clone()
                } else {
                    None
                },
                headers: Vec::new(),
                body: None,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await?;
            if (200..=299).contains(&raw_reply.status) {
                return Ok(raw_reply.body);
            }
            if matches!(raw_reply.status, 401 | 403) {
                return Err(SyncTransportError::AuthFailed);
            }
            return Err(SyncTransportError::Unavailable);
        }
        let content = file_obj
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or(SyncTransportError::Unavailable)?;
        Ok(content.as_bytes().to_vec())
    }
}

impl SyncTransport for GistTransport {
    fn supports_external_blobs(&self) -> bool {
        false
    }

    fn test_access(&self) -> BoxFuture<'_, Result<(), SyncTransportError>> {
        Box::pin(async move {
            if self.gist_id.is_empty() {
                let url = self.gist_url("", &[("per_page", "1")])?;
                let reply = http::send(SyncHttpRequest {
                    method: Method::GET,
                    url: &url,
                    route: &self.route,
                    allow_insecure_http: self.allow_http(),
                    certificate_pin: self.certificate_pin.clone(),
                    headers: self.auth_headers(),
                    body: None,
                    timeout: DEFAULT_TIMEOUT,
                    max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
                })
                .await?;
                return match reply.status {
                    200..=299 => Ok(()),
                    401 | 403 => Err(SyncTransportError::AuthFailed),
                    404 => Err(SyncTransportError::NotFound),
                    _ => Err(SyncTransportError::Unavailable),
                };
            }
            let _ = self.fetch_gist_json().await?;
            Ok(())
        })
    }

    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>> {
        Box::pin(async move {
            let Some((json, http_etag)) = self.fetch_gist_json().await? else {
                return Ok(RemoteProbe {
                    exists: false,
                    etag: None,
                    updated_at: None,
                });
            };
            let file_obj = json.get("files").and_then(|f| f.get(&self.filename));
            let has_file = file_obj.is_some();
            let updated_at = json
                .get("updated_at")
                .and_then(|v| v.as_str())
                .map(|s| s.to_owned());
            let content_bytes = file_obj.and_then(|f| {
                if f.get("truncated")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    None
                } else {
                    f.get("content").and_then(|v| v.as_str()).map(str::as_bytes)
                }
            });
            let etag = self.revision_tag(&json, content_bytes).or(http_etag);
            Ok(RemoteProbe {
                exists: has_file,
                etag,
                updated_at,
            })
        })
    }

    fn fetch_document(&self) -> BoxFuture<'_, Result<Option<RemoteDocument>, SyncTransportError>> {
        Box::pin(async move {
            let Some((json, http_etag)) = self.fetch_gist_json().await? else {
                return Ok(None);
            };
            let updated_at = json
                .get("updated_at")
                .and_then(|v| v.as_str())
                .map(|s| s.to_owned());
            let Some(file_obj) = json.get("files").and_then(|f| f.get(&self.filename)) else {
                return Ok(None);
            };
            let bytes = self.extract_file_bytes(file_obj).await?;
            let etag = self.revision_tag(&json, Some(&bytes)).or(http_etag);
            Ok(Some(RemoteDocument {
                bytes,
                etag,
                updated_at,
            }))
        })
    }

    fn put_document<'a>(
        &'a self,
        bytes: Vec<u8>,
        condition: PutCondition<'a>,
    ) -> BoxFuture<'a, Result<PutOutcome, SyncTransportError>> {
        Box::pin(async move {
            let content_sha = sha256_hex(&bytes);
            let content_str =
                String::from_utf8(bytes).map_err(|_| SyncTransportError::InvalidConfig)?;

            // Enforce optimistic CAS when updating an existing Gist/Snippet.
            if !self.gist_id.is_empty()
                && !matches!(condition, PutCondition::Unconditional)
                && let Some((current_json, current_http_etag)) = self.fetch_gist_json().await?
                && let Some(file_obj) = current_json
                    .get("files")
                    .and_then(|f| f.get(&self.filename))
            {
                let existing_bytes = self.extract_file_bytes(file_obj).await?;
                match condition {
                    PutCondition::CreateNew => {
                        if !existing_bytes.is_empty() {
                            return Err(SyncTransportError::Conflict);
                        }
                    }
                    PutCondition::IfMatch(expected) => {
                        let current_tag = self
                            .revision_tag(&current_json, Some(&existing_bytes))
                            .or(current_http_etag);
                        if current_tag.as_deref() != Some(expected) {
                            return Err(SyncTransportError::Conflict);
                        }
                    }
                    PutCondition::Unconditional => {}
                }
            }

            let mut files = serde_json::Map::new();
            let mut file_entry = serde_json::Map::new();
            file_entry.insert("content".to_owned(), Value::String(content_str));
            files.insert(self.filename.clone(), Value::Object(file_entry));

            let (method, url, payload) = if self.gist_id.is_empty() {
                let mut body = serde_json::Map::new();
                body.insert(
                    "description".to_owned(),
                    Value::String("MailX E2EE Sync Vault".to_owned()),
                );
                body.insert("public".to_owned(), Value::Bool(false));
                body.insert("files".to_owned(), Value::Object(files));
                (Method::POST, self.gist_url("", &[])?, Value::Object(body))
            } else {
                let mut body = serde_json::Map::new();
                if self.provider == GistProvider::Gitee {
                    // Gitee PATCH /api/v5/gists/{id} requires `description`.
                    body.insert(
                        "description".to_owned(),
                        Value::String("MailX E2EE Sync Vault".to_owned()),
                    );
                }
                body.insert("files".to_owned(), Value::Object(files));
                (
                    Method::PATCH,
                    self.gist_url(&self.gist_id, &[])?,
                    Value::Object(body),
                )
            };

            let body_bytes =
                serde_json::to_vec(&payload).map_err(|_| SyncTransportError::InvalidConfig)?;
            let mut headers = self.auth_headers();
            headers.push((
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            ));

            let reply = http::send(SyncHttpRequest {
                method,
                url: &url,
                route: &self.route,
                allow_insecure_http: self.allow_http(),
                certificate_pin: self.certificate_pin.clone(),
                headers,
                body: Some(body_bytes),
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await?;

            match reply.status {
                200..=299 => {
                    let http_etag = reply
                        .headers
                        .get(header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim().to_owned());
                    let parsed = parse_gist_response(&reply.body).unwrap_or(Value::Null);
                    let updated_at = parsed
                        .get("updated_at")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_owned());
                    let created_gist_id = if self.gist_id.is_empty() {
                        parsed
                            .get("id")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_owned())
                    } else {
                        None
                    };
                    let etag = match self.provider {
                        GistProvider::Gitee => Some(content_sha),
                        GistProvider::GitHub => self
                            .revision_tag(&parsed, None)
                            .or(Some(content_sha))
                            .or(http_etag),
                    };
                    Ok(PutOutcome {
                        etag,
                        updated_at,
                        created_gist_id,
                    })
                }
                401 | 403 => Err(SyncTransportError::AuthFailed),
                404 => Err(SyncTransportError::NotFound),
                _ => Err(SyncTransportError::Unavailable),
            }
        })
    }

    fn get_blob<'a>(
        &'a self,
        _blob_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, SyncTransportError>> {
        Box::pin(async move { Ok(None) })
    }

    fn put_blob<'a>(
        &'a self,
        _blob_id: &'a str,
        _bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<(), SyncTransportError>> {
        Box::pin(async move { Ok(()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn gist_creates_private_gist_and_fetches_content() {
        let stored: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stored_bg = stored.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let stored = stored_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let text = String::from_utf8_lossy(&buf[..n]);
                    let first = text.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let body_start = text.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                    let body = &buf[body_start..n];
                    let resp_body = match method {
                        "POST" | "PATCH" => {
                            let val: Value = serde_json::from_slice(body).unwrap();
                            let content = val["files"]["mailx-sync.v1.json"]["content"]
                                .as_str()
                                .unwrap()
                                .to_owned();
                            *stored.lock().unwrap() = Some(content.clone());
                            serde_json::json!({
                                "id": "gist-999",
                                "updated_at": "2026-12-09T12:00:00Z",
                                "files": {
                                    "mailx-sync.v1.json": {
                                        "content": content,
                                        "truncated": false
                                    }
                                }
                            })
                            .to_string()
                        }
                        "GET" => {
                            let content = stored.lock().unwrap().clone().unwrap_or_default();
                            serde_json::json!({
                                "id": "gist-999",
                                "updated_at": "2026-12-09T12:00:00Z",
                                "files": {
                                    "mailx-sync.v1.json": {
                                        "content": content,
                                        "truncated": false
                                    }
                                }
                            })
                            .to_string()
                        }
                        _ => "{}".to_owned(),
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"g1\"\r\nContent-Length: {}\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let api_base = format!("http://{addr}/gists");
        let creator = GistTransport::with_api_base(
            GistProvider::GitHub,
            &api_base,
            String::new(),
            String::new(),
            SecretValue::new("ghp_test".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        let created = creator
            .put_document(br#"{"vault":"ok"}"#.to_vec(), PutCondition::CreateNew)
            .await
            .unwrap();
        assert_eq!(created.created_gist_id.as_deref(), Some("gist-999"));

        let reader = GistTransport::with_api_base(
            GistProvider::GitHub,
            &api_base,
            "https://gist.github.com/alice/gist-999".into(),
            String::new(),
            SecretValue::new("ghp_test".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        reader.test_access().await.unwrap();
        let probe = reader.probe().await.unwrap();
        assert!(probe.exists);
        assert_eq!(probe.updated_at.as_deref(), Some("2026-12-09T12:00:00Z"));
        let doc = reader.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc.bytes, br#"{"vault":"ok"}"#);
    }

    #[tokio::test]
    async fn gitee_uses_access_token_query_patch_description_array_and_string_files() {
        let saw_query_token = Arc::new(Mutex::new(false));
        let saw_patch_description = Arc::new(Mutex::new(false));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let q_bg = saw_query_token.clone();
        let d_bg = saw_patch_description.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let q = q_bg.clone();
                let d = d_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let text = String::from_utf8_lossy(&buf[..n]);
                    let first = text.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");
                    if path.contains("access_token=gitee_tok") {
                        *q.lock().unwrap() = true;
                    }
                    let body_start = text.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                    let body = &buf[body_start..n];
                    let (status, resp_body) = if path.starts_with("/api/v5/gists?per_page=1") {
                        if path.contains("access_token=bad_tok") {
                            ("401 Unauthorized", "{}".to_owned())
                        } else {
                            ("200 OK", "[]".to_owned())
                        }
                    } else if path.starts_with("/api/v5/gists/missing-id") {
                        ("404 Not Found", "{}".to_owned())
                    } else if method == "GET" && path.starts_with("/api/v5/gists/code-1") {
                        let files_str = serde_json::json!({
                            "mailx-sync.v1.json": {
                                "content": "{\"v\":1}",
                                "truncated": false
                            }
                        })
                        .to_string();
                        // Gitee quirk: 1-element array + stringified `files`.
                        (
                            "200 OK",
                            serde_json::json!([{
                                "id": "code-1",
                                "updated_at": "2026-12-09T12:00:00Z",
                                "files": files_str
                            }])
                            .to_string(),
                        )
                    } else if method == "PATCH" && path.starts_with("/api/v5/gists/code-1") {
                        let val: Value = serde_json::from_slice(body).unwrap();
                        if val
                            .get("description")
                            .and_then(|v| v.as_str())
                            .is_some_and(|s| !s.is_empty())
                        {
                            *d.lock().unwrap() = true;
                        }
                        (
                            "200 OK",
                            serde_json::json!({
                                "id": "code-1",
                                "updated_at": "2026-12-09T12:05:00Z"
                            })
                            .to_string(),
                        )
                    } else {
                        ("404 Not Found", "{}".to_owned())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let api_base = format!("http://{addr}/api/v5");

        // Blank gist_id test_access must actually verify token via GET /gists?per_page=1.
        let bad_blank = GistTransport::with_api_base(
            GistProvider::Gitee,
            &api_base,
            String::new(),
            String::new(),
            SecretValue::new("bad_tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        assert_eq!(
            bad_blank.test_access().await.unwrap_err(),
            SyncTransportError::AuthFailed
        );

        let good_blank = GistTransport::with_api_base(
            GistProvider::Gitee,
            &api_base,
            String::new(),
            String::new(),
            SecretValue::new("gitee_tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        good_blank.test_access().await.unwrap();

        // Missing configured gist_id must return NotFound (never reachable: true).
        let missing = GistTransport::with_api_base(
            GistProvider::Gitee,
            &api_base,
            "missing-id".into(),
            String::new(),
            SecretValue::new("gitee_tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        assert_eq!(
            missing.test_access().await.unwrap_err(),
            SyncTransportError::NotFound
        );

        // Existing Gitee snippet with 1-element array + stringified files + CAS PATCH with description.
        let existing = GistTransport::with_api_base(
            GistProvider::Gitee,
            &api_base,
            "https://gitee.com/alice/codes/code-1".into(),
            String::new(),
            SecretValue::new("gitee_tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        let doc = existing.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc.bytes, br#"{"v":1}"#);
        let etag = doc.etag.clone().unwrap();

        // Stale ETag -> Conflict
        assert_eq!(
            existing
                .put_document(br#"{"v":2}"#.to_vec(), PutCondition::IfMatch("stale"))
                .await
                .unwrap_err(),
            SyncTransportError::Conflict
        );

        // Matching ETag -> PATCH succeeds and includes description + access_token query param
        existing
            .put_document(br#"{"v":2}"#.to_vec(), PutCondition::IfMatch(&etag))
            .await
            .unwrap();
        assert!(*saw_query_token.lock().unwrap());
        assert!(*saw_patch_description.lock().unwrap());
    }
}
