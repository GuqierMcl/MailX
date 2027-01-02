//! Gitea / Forgejo / Gogs private repository contents sync transport.
//!
//! Stores the encrypted `SyncDocument` JSON as a single file inside an existing
//! private repository via `/api/v1/repos/{owner}/{repo}/contents/{filepath}`,
//! using the file's Git blob `sha` for optimistic CAS conflict detection.

use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use hyper::Method;
use hyper::header::{self, HeaderName, HeaderValue};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde_json::Value;
use url::Url;

use crate::e2ee_sync::model::{DEFAULT_GITEA_SERVER_URL, DEFAULT_REPO_SYNC_FILE_PATH};
use crate::net::{CertificatePin, NetRoute};
use crate::secrets::SecretValue;

use super::http::{self, DEFAULT_TIMEOUT, MAX_SYNC_RESPONSE_BYTES, SyncHttpPool, SyncHttpRequest};
use super::{
    BoxFuture, PutCondition, PutOutcome, RemoteDocument, RemoteProbe, SyncTransport,
    SyncTransportError,
};

const PATH_SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

pub struct GiteaTransport {
    api_v1_base: Url,
    repo_segments: Vec<String>,
    file_segments: Vec<String>,
    token: SecretValue,
    route: NetRoute,
    allow_insecure_http: bool,
    certificate_pin: Option<CertificatePin>,
    pool: SyncHttpPool,
    cached_repo_info: Mutex<Option<GiteaRepoInfo>>,
}

fn parse_path_segments(raw: &str, min_segments: usize) -> Result<Vec<String>, SyncTransportError> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() || trimmed.contains('\\') {
        return Err(SyncTransportError::InvalidConfig);
    }
    let segments: Vec<String> = trimmed.split('/').map(|s| s.trim().to_owned()).collect();
    if segments.len() < min_segments
        || segments
            .iter()
            .any(|s| s.is_empty() || s == "." || s == ".." || s.chars().any(char::is_whitespace))
    {
        return Err(SyncTransportError::InvalidConfig);
    }
    Ok(segments)
}

fn encode_segments(segments: &[String]) -> String {
    segments
        .iter()
        .map(|s| utf8_percent_encode(s, PATH_SEGMENT).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

#[derive(Clone, Debug, Default)]
struct GiteaRepoInfo {
    default_branch: Option<String>,
    empty: bool,
}

impl GiteaTransport {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        server_url: &str,
        repo: &str,
        file_path: &str,
        token: SecretValue,
        route: NetRoute,
        allow_insecure_http: bool,
        certificate_pin: Option<CertificatePin>,
    ) -> Result<Self, SyncTransportError> {
        let base_raw = server_url.trim().trim_end_matches('/');
        let base_raw = if base_raw.is_empty() {
            DEFAULT_GITEA_SERVER_URL
        } else {
            base_raw
        };
        let parsed = Url::parse(base_raw).map_err(|_| SyncTransportError::InvalidConfig)?;
        match parsed.scheme() {
            "https" => {}
            "http" if allow_insecure_http => {}
            "http" => return Err(SyncTransportError::Tls),
            _ => return Err(SyncTransportError::InvalidConfig),
        }
        let api_str = if parsed.path().trim_end_matches('/').ends_with("/api/v1") {
            base_raw.to_owned()
        } else {
            format!("{base_raw}/api/v1")
        };
        let api_v1_base = Url::parse(&api_str).map_err(|_| SyncTransportError::InvalidConfig)?;

        let repo_clean = repo.trim().trim_end_matches(".git");
        let repo_segments = parse_path_segments(repo_clean, 2)?;
        let file_raw = if file_path.trim().is_empty() {
            DEFAULT_REPO_SYNC_FILE_PATH
        } else {
            file_path.trim()
        };
        let file_segments = parse_path_segments(file_raw, 1)?;

        Ok(Self {
            api_v1_base,
            repo_segments,
            file_segments,
            token,
            route,
            allow_insecure_http,
            certificate_pin,
            pool: SyncHttpPool::new(),
            cached_repo_info: Mutex::new(None),
        })
    }

    fn repo_url(&self) -> Result<Url, SyncTransportError> {
        let base = self.api_v1_base.as_str().trim_end_matches('/');
        let url = format!("{base}/repos/{}", encode_segments(&self.repo_segments));
        Url::parse(&url).map_err(|_| SyncTransportError::InvalidConfig)
    }

    fn contents_url(&self, branch: Option<&str>) -> Result<Url, SyncTransportError> {
        let base = self.api_v1_base.as_str().trim_end_matches('/');
        let raw = format!(
            "{base}/repos/{}/contents/{}",
            encode_segments(&self.repo_segments),
            encode_segments(&self.file_segments)
        );
        let mut url = Url::parse(&raw).map_err(|_| SyncTransportError::InvalidConfig)?;
        if let Some(b) = branch.filter(|s| !s.is_empty()) {
            url.query_pairs_mut().append_pair("ref", b);
        }
        Ok(url)
    }

    fn dir_contents_url(
        &self,
        dir_segments: &[String],
        branch: Option<&str>,
    ) -> Result<Url, SyncTransportError> {
        let base = self.api_v1_base.as_str().trim_end_matches('/');
        let raw = if dir_segments.is_empty() {
            format!(
                "{base}/repos/{}/contents",
                encode_segments(&self.repo_segments)
            )
        } else {
            format!(
                "{base}/repos/{}/contents/{}",
                encode_segments(&self.repo_segments),
                encode_segments(dir_segments)
            )
        };
        let mut url = Url::parse(&raw).map_err(|_| SyncTransportError::InvalidConfig)?;
        if let Some(b) = branch.filter(|s| !s.is_empty()) {
            url.query_pairs_mut().append_pair("ref", b);
        }
        Ok(url)
    }

    fn raw_file_url(&self, branch: Option<&str>) -> Result<Url, SyncTransportError> {
        let base = self.api_v1_base.as_str().trim_end_matches('/');
        let raw = format!(
            "{base}/repos/{}/raw/{}",
            encode_segments(&self.repo_segments),
            encode_segments(&self.file_segments)
        );
        let mut url = Url::parse(&raw).map_err(|_| SyncTransportError::InvalidConfig)?;
        if let Some(b) = branch.filter(|s| !s.is_empty()) {
            url.query_pairs_mut().append_pair("ref", b);
        }
        Ok(url)
    }

    fn auth_headers(&self) -> Vec<(HeaderName, HeaderValue)> {
        let mut headers = vec![(header::ACCEPT, HeaderValue::from_static("application/json"))];
        // `Authorization: token <PAT>` is universally accepted by Gitea, Forgejo, and Gogs.
        let auth = format!("token {}", self.token.expose_secret());
        if let Some(val) = http::sensitive_header(&auth) {
            headers.push((header::AUTHORIZATION, val));
        }
        headers
    }

    async fn fetch_repo_info(&self) -> Result<GiteaRepoInfo, SyncTransportError> {
        if let Ok(guard) = self.cached_repo_info.lock()
            && let Some(cached) = guard.as_ref()
        {
            return Ok(cached.clone());
        }
        let url = self.repo_url()?;
        let reply = self
            .pool
            .send(SyncHttpRequest {
                method: Method::GET,
                url: &url,
                route: &self.route,
                allow_insecure_http: self.allow_insecure_http,
                certificate_pin: self.certificate_pin.clone(),
                headers: self.auth_headers(),
                body: None,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await?;
        if let Some(err) = http::rate_limit_error(&reply) {
            return Err(err);
        }
        match reply.status {
            200..=299 => {
                let json: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
                let default_branch = json
                    .get("default_branch")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let empty = json.get("empty").and_then(|v| v.as_bool()).unwrap_or(false);
                let info = GiteaRepoInfo {
                    default_branch,
                    empty,
                };
                if !info.empty
                    && info.default_branch.is_some()
                    && let Ok(mut guard) = self.cached_repo_info.lock()
                {
                    *guard = Some(info.clone());
                }
                Ok(info)
            }
            401 | 403 => Err(SyncTransportError::AuthFailed),
            404 => Err(SyncTransportError::NotFound),
            _ => Err(SyncTransportError::Unavailable),
        }
    }

    async fn fetch_raw_bytes(&self, branch: Option<&str>) -> Result<Vec<u8>, SyncTransportError> {
        let url = self.raw_file_url(branch)?;
        let reply = self
            .pool
            .send(SyncHttpRequest {
                method: Method::GET,
                url: &url,
                route: &self.route,
                allow_insecure_http: self.allow_insecure_http,
                certificate_pin: self.certificate_pin.clone(),
                headers: self.auth_headers(),
                body: None,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await?;
        if let Some(err) = http::rate_limit_error(&reply) {
            return Err(err);
        }
        match reply.status {
            200..=299 => Ok(reply.body),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            404 => Err(SyncTransportError::NotFound),
            _ => Err(SyncTransportError::Unavailable),
        }
    }

    /// Lightweight metadata probe: lists the parent folder (returns entry `sha` without
    /// base64 file content), falling back to file metadata without `/raw/` download.
    async fn probe_contents_metadata(
        &self,
        repo_info: &GiteaRepoInfo,
    ) -> Result<RemoteProbe, SyncTransportError> {
        if repo_info.empty {
            return Ok(RemoteProbe {
                exists: false,
                etag: None,
                updated_at: None,
            });
        }
        let branch = repo_info.default_branch.as_deref();
        if let Some((filename, parent_dirs)) = self.file_segments.split_last() {
            let dir_url = self.dir_contents_url(parent_dirs, branch)?;
            let dir_reply = self
                .pool
                .send(SyncHttpRequest {
                    method: Method::GET,
                    url: &dir_url,
                    route: &self.route,
                    allow_insecure_http: self.allow_insecure_http,
                    certificate_pin: self.certificate_pin.clone(),
                    headers: self.auth_headers(),
                    body: None,
                    timeout: DEFAULT_TIMEOUT,
                    max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
                })
                .await?;
            if let Some(err) = http::rate_limit_error(&dir_reply) {
                return Err(err);
            }
            match dir_reply.status {
                200..=299 => {
                    if let Ok(Value::Array(entries)) =
                        serde_json::from_slice::<Value>(&dir_reply.body)
                    {
                        if let Some(entry) = entries.iter().find(|item| {
                            item.get("name").and_then(|v| v.as_str()) == Some(filename.as_str())
                        }) {
                            if entry.get("type").and_then(|v| v.as_str()) == Some("dir") {
                                return Err(SyncTransportError::InvalidConfig);
                            }
                            let sha = entry
                                .get("sha")
                                .and_then(|v| v.as_str())
                                .map(|s| s.trim().to_owned())
                                .filter(|s| !s.is_empty());
                            return Ok(RemoteProbe {
                                exists: true,
                                etag: sha,
                                updated_at: None,
                            });
                        }
                        return Ok(RemoteProbe {
                            exists: false,
                            etag: None,
                            updated_at: None,
                        });
                    }
                }
                401 | 403 => return Err(SyncTransportError::AuthFailed),
                _ => {}
            }
        }

        // Fallback: query the file metadata endpoint without decoding or fetching `/raw/`.
        let url = self.contents_url(branch)?;
        let reply = self
            .pool
            .send(SyncHttpRequest {
                method: Method::GET,
                url: &url,
                route: &self.route,
                allow_insecure_http: self.allow_insecure_http,
                certificate_pin: self.certificate_pin.clone(),
                headers: self.auth_headers(),
                body: None,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await?;
        if let Some(err) = http::rate_limit_error(&reply) {
            return Err(err);
        }
        match reply.status {
            200..=299 => {
                let json: Value = serde_json::from_slice(&reply.body)
                    .map_err(|_| SyncTransportError::Unavailable)?;
                if json.is_array() {
                    return Err(SyncTransportError::InvalidConfig);
                }
                let sha = json
                    .get("sha")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                Ok(RemoteProbe {
                    exists: true,
                    etag: sha,
                    updated_at: None,
                })
            }
            404 => Ok(RemoteProbe {
                exists: false,
                etag: None,
                updated_at: None,
            }),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            _ => Err(SyncTransportError::Unavailable),
        }
    }

    async fn fetch_contents_raw(
        &self,
        repo_info: &GiteaRepoInfo,
    ) -> Result<Option<(Vec<u8>, Option<String>)>, SyncTransportError> {
        if repo_info.empty {
            return Ok(None);
        }
        let branch = repo_info.default_branch.as_deref();
        let url = self.contents_url(branch)?;
        let reply = self
            .pool
            .send(SyncHttpRequest {
                method: Method::GET,
                url: &url,
                route: &self.route,
                allow_insecure_http: self.allow_insecure_http,
                certificate_pin: self.certificate_pin.clone(),
                headers: self.auth_headers(),
                body: None,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await?;
        if let Some(err) = http::rate_limit_error(&reply) {
            return Err(err);
        }
        match reply.status {
            200..=299 => {
                let json: Value = serde_json::from_slice(&reply.body)
                    .map_err(|_| SyncTransportError::Unavailable)?;
                if json.is_array() {
                    return Err(SyncTransportError::InvalidConfig);
                }
                let sha = json
                    .get("sha")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let size = json.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                let encoding = json.get("encoding").and_then(|v| v.as_str());
                let content_b64 = json.get("content").and_then(|v| v.as_str()).unwrap_or("");
                let stripped: String = content_b64.chars().filter(|c| !c.is_whitespace()).collect();
                let bytes = if stripped.is_empty() && (size > 0 || encoding.is_none()) {
                    // Gitea/Forgejo omits inline base64 `content` for large files; fall back to `/raw/`.
                    self.fetch_raw_bytes(branch).await?
                } else {
                    B64.decode(&stripped)
                        .map_err(|_| SyncTransportError::Unavailable)?
                };
                Ok(Some((bytes, sha)))
            }
            404 => Ok(None),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            _ => Err(SyncTransportError::Unavailable),
        }
    }

    async fn send_put_or_post(
        &self,
        method: Method,
        url: &Url,
        body_bytes: Vec<u8>,
    ) -> Result<http::SyncHttpReply, SyncTransportError> {
        let mut headers = self.auth_headers();
        headers.push((
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        ));
        self.pool
            .send(SyncHttpRequest {
                method,
                url,
                route: &self.route,
                allow_insecure_http: self.allow_insecure_http,
                certificate_pin: self.certificate_pin.clone(),
                headers,
                body: Some(body_bytes),
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await
    }
}

impl SyncTransport for GiteaTransport {
    fn supports_external_blobs(&self) -> bool {
        false
    }

    fn test_access(&self) -> BoxFuture<'_, Result<(), SyncTransportError>> {
        Box::pin(async move {
            let _ = self.fetch_repo_info().await?;
            Ok(())
        })
    }

    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>> {
        Box::pin(async move {
            let repo_info = self.fetch_repo_info().await?;
            self.probe_contents_metadata(&repo_info).await
        })
    }

    fn fetch_document(&self) -> BoxFuture<'_, Result<Option<RemoteDocument>, SyncTransportError>> {
        Box::pin(async move {
            let repo_info = self.fetch_repo_info().await?;
            let Some((bytes, sha)) = self.fetch_contents_raw(&repo_info).await? else {
                return Ok(None);
            };
            Ok(Some(RemoteDocument {
                bytes,
                etag: sha,
                updated_at: None,
            }))
        })
    }

    fn put_document<'a>(
        &'a self,
        bytes: Vec<u8>,
        condition: PutCondition<'a>,
    ) -> BoxFuture<'a, Result<PutOutcome, SyncTransportError>> {
        Box::pin(async move {
            let repo_info = self.fetch_repo_info().await?;
            let url = self.contents_url(None)?;
            let content_b64 = B64.encode(&bytes);
            let branch = if repo_info.empty {
                None
            } else {
                repo_info.default_branch.as_deref()
            };

            let current_sha = match condition {
                PutCondition::IfMatch(expected) => Some(expected.to_owned()),
                PutCondition::CreateNew => {
                    if self.probe_contents_metadata(&repo_info).await?.exists {
                        return Err(SyncTransportError::Conflict);
                    }
                    None
                }
                PutCondition::Unconditional => self.probe_contents_metadata(&repo_info).await?.etag,
            };

            let reply = if let Some(sha) = current_sha {
                let mut payload = serde_json::Map::new();
                payload.insert("content".to_owned(), Value::String(content_b64));
                payload.insert("sha".to_owned(), Value::String(sha));
                payload.insert(
                    "message".to_owned(),
                    Value::String("MailX E2EE sync".to_owned()),
                );
                if let Some(b) = branch {
                    payload.insert("branch".to_owned(), Value::String(b.to_owned()));
                }
                let body = serde_json::to_vec(&Value::Object(payload))
                    .map_err(|_| SyncTransportError::InvalidConfig)?;
                self.send_put_or_post(Method::PUT, &url, body).await?
            } else {
                let mut payload = serde_json::Map::new();
                payload.insert("content".to_owned(), Value::String(content_b64));
                payload.insert(
                    "message".to_owned(),
                    Value::String("MailX E2EE sync".to_owned()),
                );
                if let Some(b) = branch {
                    payload.insert("branch".to_owned(), Value::String(b.to_owned()));
                }
                let body = serde_json::to_vec(&Value::Object(payload))
                    .map_err(|_| SyncTransportError::InvalidConfig)?;
                let first = self
                    .send_put_or_post(Method::POST, &url, body.clone())
                    .await?;
                // Gogs accepts PUT (without sha) to create files when POST returns 404/405.
                if first.status == 404 || first.status == 405 {
                    self.send_put_or_post(Method::PUT, &url, body).await?
                } else {
                    first
                }
            };

            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }
            match reply.status {
                200..=299 => {
                    if repo_info.empty
                        && let Ok(mut guard) = self.cached_repo_info.lock()
                    {
                        *guard = None;
                    }
                    let parsed: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
                    let new_sha = parsed
                        .get("content")
                        .and_then(|c| c.get("sha"))
                        .and_then(|v| v.as_str())
                        .or_else(|| parsed.get("sha").and_then(|v| v.as_str()))
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty());
                    Ok(PutOutcome {
                        etag: new_sha,
                        updated_at: None,
                        created_gist_id: None,
                    })
                }
                409 | 422 => Err(SyncTransportError::Conflict),
                401 | 403 => Err(SyncTransportError::AuthFailed),
                404 if matches!(condition, PutCondition::IfMatch(_)) => {
                    // Distinguish an externally deleted sync file (Conflict) from a deleted repo (NotFound).
                    if let Ok(mut guard) = self.cached_repo_info.lock() {
                        *guard = None;
                    }
                    self.fetch_repo_info().await?;
                    Err(SyncTransportError::Conflict)
                }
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
    async fn gitea_probe_missing_repo_vs_empty_repo_and_sha_cas_roundtrip() {
        let state: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state_bg = state.clone();

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let state = state_bg.clone();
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
                    let body_start = text.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                    let body = &buf[body_start..n];

                    let (status, resp_body) = match (method, path) {
                        ("GET", "/api/v1/repos/alice/missing")
                        | (
                            "GET",
                            "/api/v1/repos/alice/missing/contents/mailx/mailx-sync.v1.json",
                        ) => ("404 Not Found", "{}".to_owned()),
                        ("GET", "/api/v1/repos/alice/mailx-backup") => {
                            ("200 OK", r#"{"full_name":"alice/mailx-backup"}"#.to_owned())
                        }
                        (
                            "GET",
                            "/api/v1/repos/alice/mailx-backup/contents/mailx/mailx-sync.v1.json",
                        ) => {
                            let guard = state.lock().unwrap();
                            match guard.as_ref() {
                                Some((b64, sha)) => (
                                    "200 OK",
                                    serde_json::json!({
                                        "content": format!("{b64}\n"),
                                        "sha": sha,
                                    })
                                    .to_string(),
                                ),
                                None => ("404 Not Found", "{}".to_owned()),
                            }
                        }
                        (
                            "POST",
                            "/api/v1/repos/alice/mailx-backup/contents/mailx/mailx-sync.v1.json",
                        ) => {
                            let val: Value = serde_json::from_slice(body).unwrap();
                            let b64 = val["content"].as_str().unwrap().to_owned();
                            let sha = "sha-v1".to_owned();
                            *state.lock().unwrap() = Some((b64, sha.clone()));
                            (
                                "201 Created",
                                serde_json::json!({ "content": { "sha": sha } }).to_string(),
                            )
                        }
                        (
                            "PUT",
                            "/api/v1/repos/alice/mailx-backup/contents/mailx/mailx-sync.v1.json",
                        ) => {
                            let val: Value = serde_json::from_slice(body).unwrap();
                            let expected_sha = val["sha"].as_str().unwrap_or("");
                            let mut guard = state.lock().unwrap();
                            let current_sha = guard.as_ref().map(|(_, s)| s.as_str()).unwrap_or("");
                            if expected_sha != current_sha {
                                ("409 Conflict", "{}".to_owned())
                            } else {
                                let b64 = val["content"].as_str().unwrap().to_owned();
                                let next_sha = "sha-v2".to_owned();
                                *guard = Some((b64, next_sha.clone()));
                                (
                                    "200 OK",
                                    serde_json::json!({ "content": { "sha": next_sha } })
                                        .to_string(),
                                )
                            }
                        }
                        _ => ("404 Not Found", "{}".to_owned()),
                    };

                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let missing = GiteaTransport::new(
            &format!("http://{addr}"),
            "alice/missing",
            "",
            SecretValue::new("tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        assert_eq!(
            missing.probe().await.unwrap_err(),
            SyncTransportError::NotFound
        );

        let transport = GiteaTransport::new(
            &format!("http://{addr}"),
            "alice/mailx-backup",
            "",
            SecretValue::new("tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        let p0 = transport.probe().await.unwrap();
        assert!(!p0.exists);

        let out1 = transport
            .put_document(br#"{"v":1}"#.to_vec(), PutCondition::CreateNew)
            .await
            .unwrap();
        assert_eq!(out1.etag.as_deref(), Some("sha-v1"));

        let doc1 = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc1.bytes, br#"{"v":1}"#);
        assert_eq!(doc1.etag.as_deref(), Some("sha-v1"));

        // Wrong SHA -> Conflict
        assert_eq!(
            transport
                .put_document(br#"{"v":2}"#.to_vec(), PutCondition::IfMatch("stale-sha"))
                .await
                .unwrap_err(),
            SyncTransportError::Conflict
        );

        // Matching SHA -> succeeds
        let out2 = transport
            .put_document(br#"{"v":2}"#.to_vec(), PutCondition::IfMatch("sha-v1"))
            .await
            .unwrap();
        assert_eq!(out2.etag.as_deref(), Some("sha-v2"));
        let doc2 = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc2.bytes, br#"{"v":2}"#);
    }

    #[tokio::test]
    async fn gitea_handles_empty_repo_and_large_file_raw_fallback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let text = String::from_utf8_lossy(&buf[..n]);
                    let first = text.lines().next().unwrap_or("");
                    let path = first.split_whitespace().nth(1).unwrap_or("");
                    let (status, resp_body) = match path {
                        "/api/v1/repos/alice/empty-repo" => (
                            "200 OK",
                            r#"{"full_name":"alice/empty-repo","empty":true,"default_branch":"main"}"#
                                .to_owned(),
                        ),
                        "/api/v1/repos/alice/big-repo" => (
                            "200 OK",
                            r#"{"full_name":"alice/big-repo","empty":false,"default_branch":"main"}"#
                                .to_owned(),
                        ),
                        "/api/v1/repos/alice/big-repo/contents/mailx/mailx-sync.v1.json?ref=main" => (
                            "200 OK",
                            r#"{"sha":"big-sha-1","size":2048,"content":""}"#.to_owned(),
                        ),
                        "/api/v1/repos/alice/big-repo/raw/mailx/mailx-sync.v1.json?ref=main" => (
                            "200 OK",
                            r#"{"vault":"from-raw-endpoint"}"#.to_owned(),
                        ),
                        _ => ("500 Internal Server Error", "{}".to_owned()),
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let empty_t = GiteaTransport::new(
            &format!("http://{addr}"),
            "alice/empty-repo",
            "",
            SecretValue::new("tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        empty_t.test_access().await.unwrap();
        assert!(empty_t.fetch_document().await.unwrap().is_none());

        let big_t = GiteaTransport::new(
            &format!("http://{addr}"),
            "alice/big-repo",
            "",
            SecretValue::new("tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        let doc = big_t.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc.bytes, br#"{"vault":"from-raw-endpoint"}"#);
        assert_eq!(doc.etag.as_deref(), Some("big-sha-1"));
    }

    #[tokio::test]
    async fn gitea_caches_repo_info_invalidates_empty_repo_and_uses_dir_listing_probe() {
        let repo_gets = Arc::new(Mutex::new(0usize));
        let dir_gets = Arc::new(Mutex::new(0usize));
        let raw_gets = Arc::new(Mutex::new(0usize));
        let is_empty = Arc::new(Mutex::new(true));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let repo_bg = repo_gets.clone();
        let dir_bg = dir_gets.clone();
        let raw_bg = raw_gets.clone();
        let empty_bg = is_empty.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let repo_bg = repo_bg.clone();
                let dir_bg = dir_bg.clone();
                let raw_bg = raw_bg.clone();
                let empty_bg = empty_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 32 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");
                    let (status, body) = match (method, path) {
                        ("GET", "/api/v1/repos/alice/cache-repo") => {
                            *repo_bg.lock().unwrap() += 1;
                            let empty_flag = *empty_bg.lock().unwrap();
                            (
                                "200 OK",
                                serde_json::json!({
                                    "full_name": "alice/cache-repo",
                                    "empty": empty_flag,
                                    "default_branch": "main"
                                })
                                .to_string(),
                            )
                        }
                        (
                            "POST",
                            "/api/v1/repos/alice/cache-repo/contents/mailx/mailx-sync.v1.json",
                        ) => {
                            *empty_bg.lock().unwrap() = false;
                            (
                                "201 Created",
                                r#"{"content":{"sha":"sha-created"}}"#.to_owned(),
                            )
                        }
                        ("GET", "/api/v1/repos/alice/cache-repo/contents/mailx?ref=main") => {
                            *dir_bg.lock().unwrap() += 1;
                            (
                                "200 OK",
                                r#"[{"name":"mailx-sync.v1.json","type":"file","sha":"sha-created"}]"#.to_owned(),
                            )
                        }
                        ("GET", p) if p.contains("/raw/") => {
                            *raw_bg.lock().unwrap() += 1;
                            ("200 OK", "{}".to_owned())
                        }
                        _ => ("404 Not Found", "{}".to_owned()),
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let transport = GiteaTransport::new(
            &format!("http://{addr}"),
            "alice/cache-repo",
            "",
            SecretValue::new("tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        // Empty repo is intentionally not stale-cached so another device's first push is noticed.
        assert!(!transport.probe().await.unwrap().exists);
        assert!(!transport.probe().await.unwrap().exists);
        assert_eq!(*repo_gets.lock().unwrap(), 2);

        // First write populates the repo; subsequent probes cache non-empty repo_info and use
        // lightweight parent directory listing without touching `/raw/`.
        let out = transport
            .put_document(br#"{"v":1}"#.to_vec(), PutCondition::CreateNew)
            .await
            .unwrap();
        assert_eq!(out.etag.as_deref(), Some("sha-created"));
        let repo_gets_after_put = *repo_gets.lock().unwrap();

        let p1 = transport.probe().await.unwrap();
        assert!(p1.exists);
        assert_eq!(p1.etag.as_deref(), Some("sha-created"));
        let repo_gets_after_first_probe = *repo_gets.lock().unwrap();
        let p2 = transport.probe().await.unwrap();
        assert_eq!(p2.etag.as_deref(), Some("sha-created"));
        assert_eq!(
            *repo_gets.lock().unwrap(),
            repo_gets_after_first_probe,
            "non-empty repo_info must be cached across repeated probes"
        );
        assert!(repo_gets_after_first_probe <= repo_gets_after_put + 1);
        assert_eq!(*dir_gets.lock().unwrap(), 2);
        assert_eq!(*raw_gets.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn gitea_if_match_put_on_externally_deleted_file_returns_conflict() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 32 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");
                    let (status, body) = match (method, path) {
                        ("GET", "/api/v1/repos/alice/deleted-file-repo") => (
                            "200 OK",
                            r#"{"full_name":"alice/deleted-file-repo","empty":false,"default_branch":"main"}"#,
                        ),
                        ("PUT", p) if p.contains("/contents/") => {
                            ("404 Not Found", r#"{"message":"file not found"}"#)
                        }
                        _ => ("404 Not Found", "{}"),
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let transport = GiteaTransport::new(
            &format!("http://{addr}"),
            "alice/deleted-file-repo",
            "",
            SecretValue::new("tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        let err = transport
            .put_document(
                br#"{"v":2}"#.to_vec(),
                PutCondition::IfMatch("old-blob-sha"),
            )
            .await
            .unwrap_err();
        assert_eq!(
            err,
            SyncTransportError::Conflict,
            "PUT 404 on an existing repo under IfMatch must return Conflict, not fatal NotFound"
        );
    }
}
