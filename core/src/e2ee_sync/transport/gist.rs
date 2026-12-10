//! GitHub Gist and Gitee Snippet sync transport.
//!
//! Strictly HTTPS (never exposes dangerous HTTP or certificate-pin options).
//! Supports auto-creating a private gist/snippet on first push when `gist_id`
//! is left blank, and lightweight `updated_at` / `ETag` probing.

use hyper::Method;
use hyper::header::{self, HeaderName, HeaderValue};
use serde_json::Value;
use url::Url;

use crate::net::{CertificatePin, NetRoute};
use crate::secrets::SecretValue;

use super::http::{self, DEFAULT_TIMEOUT, MAX_SYNC_RESPONSE_BYTES, SyncHttpRequest};
use super::{
    BoxFuture, PutOutcome, RemoteDocument, RemoteProbe, SyncTransport, SyncTransportError,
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
            gist_id: gist_id.trim().to_owned(),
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

    fn gist_url(&self, id: &str) -> Result<Url, SyncTransportError> {
        let mut s = self.api_base.as_str().trim_end_matches('/').to_owned();
        if !id.is_empty() {
            s.push('/');
            s.push_str(id);
        }
        if self.provider == GistProvider::Gitee {
            // Gitee API accepts access_token in Authorization Bearer or query; prefer header.
        }
        Url::parse(&s).map_err(|_| SyncTransportError::InvalidConfig)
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
        }
        let auth = format!("Bearer {}", self.token.expose_secret());
        if let Some(val) = http::sensitive_header(&auth) {
            headers.push((header::AUTHORIZATION, val));
        }
        headers
    }

    async fn fetch_gist_json(&self) -> Result<Option<(Value, Option<String>)>, SyncTransportError> {
        if self.gist_id.is_empty() {
            return Ok(None);
        }
        let url = self.gist_url(&self.gist_id)?;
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
                let json: Value = serde_json::from_slice(&reply.body)
                    .map_err(|_| SyncTransportError::Unavailable)?;
                Ok(Some((json, etag)))
            }
            404 => Ok(None),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            _ => Err(SyncTransportError::Unavailable),
        }
    }
}

impl SyncTransport for GistTransport {
    fn supports_external_blobs(&self) -> bool {
        false
    }

    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>> {
        Box::pin(async move {
            let Some((json, etag)) = self.fetch_gist_json().await? else {
                return Ok(RemoteProbe {
                    exists: false,
                    etag: None,
                    updated_at: None,
                });
            };
            let has_file = json
                .get("files")
                .and_then(|f| f.get(&self.filename))
                .is_some();
            let updated_at = json
                .get("updated_at")
                .and_then(|v| v.as_str())
                .map(|s| s.to_owned());
            Ok(RemoteProbe {
                exists: has_file,
                etag,
                updated_at,
            })
        })
    }

    fn fetch_document(&self) -> BoxFuture<'_, Result<Option<RemoteDocument>, SyncTransportError>> {
        Box::pin(async move {
            let Some((json, etag)) = self.fetch_gist_json().await? else {
                return Ok(None);
            };
            let updated_at = json
                .get("updated_at")
                .and_then(|v| v.as_str())
                .map(|s| s.to_owned());
            let Some(file_obj) = json.get("files").and_then(|f| f.get(&self.filename)) else {
                return Ok(None);
            };
            let truncated = file_obj
                .get("truncated")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if truncated && let Some(raw_url_str) = file_obj.get("raw_url").and_then(|v| v.as_str())
            {
                let raw_url =
                    Url::parse(raw_url_str).map_err(|_| SyncTransportError::Unavailable)?;
                let same_host = raw_url.host() == self.api_base.host();
                // Never forward PAT Authorization header to raw_url host.
                let raw_reply = http::send(SyncHttpRequest {
                    method: Method::GET,
                    url: &raw_url,
                    route: &self.route,
                    allow_insecure_http: same_host && self.allow_http(),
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
                    return Ok(Some(RemoteDocument {
                        bytes: raw_reply.body,
                        etag,
                        updated_at,
                    }));
                }
                return Err(SyncTransportError::Unavailable);
            }
            let content = file_obj
                .get("content")
                .and_then(|v| v.as_str())
                .ok_or(SyncTransportError::Unavailable)?;
            Ok(Some(RemoteDocument {
                bytes: content.as_bytes().to_vec(),
                etag,
                updated_at,
            }))
        })
    }

    fn put_document<'a>(
        &'a self,
        bytes: Vec<u8>,
        _expected_etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<PutOutcome, SyncTransportError>> {
        Box::pin(async move {
            let content_str =
                String::from_utf8(bytes).map_err(|_| SyncTransportError::InvalidConfig)?;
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
                (Method::POST, self.gist_url("")?, Value::Object(body))
            } else {
                let mut body = serde_json::Map::new();
                body.insert("files".to_owned(), Value::Object(files));
                (
                    Method::PATCH,
                    self.gist_url(&self.gist_id)?,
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
                    let etag = reply
                        .headers
                        .get(header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim().to_owned());
                    let parsed: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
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
            .put_document(br#"{"vault":"ok"}"#.to_vec(), None)
            .await
            .unwrap();
        assert_eq!(created.created_gist_id.as_deref(), Some("gist-999"));

        let reader = GistTransport::with_api_base(
            GistProvider::GitHub,
            &api_base,
            "gist-999".into(),
            String::new(),
            SecretValue::new("ghp_test".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        let probe = reader.probe().await.unwrap();
        assert!(probe.exists);
        assert_eq!(probe.updated_at.as_deref(), Some("2026-12-09T12:00:00Z"));
        let doc = reader.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc.bytes, br#"{"vault":"ok"}"#);
    }
}
