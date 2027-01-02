//! GitLab private project Repository Files API v4 sync transport.
//!
//! Stores the encrypted `SyncDocument` JSON as a single file inside an existing
//! private GitLab project via `/api/v4/projects/{id}/repository/files/{path}`,
//! using `last_commit_id` for optimistic CAS conflict detection.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use hyper::Method;
use hyper::header::{self, HeaderName, HeaderValue};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;
use url::Url;

use crate::e2ee_sync::model::{DEFAULT_GITLAB_SERVER_URL, DEFAULT_REPO_SYNC_FILE_PATH};
use crate::net::{CertificatePin, NetRoute};
use crate::secrets::SecretValue;

use super::git_http::GitSmartHttpTransport;
use super::http::{self, DEFAULT_TIMEOUT, MAX_SYNC_RESPONSE_BYTES, SyncHttpPool, SyncHttpRequest};
use super::{
    BoxFuture, PutCondition, PutOutcome, RemoteDocument, RemoteProbe, SyncTransport,
    SyncTransportError,
};

fn encode_gitlab_param(raw: &str) -> String {
    // GitLab v4 requires `/` and special chars inside `:id` and `:file_path` to be percent-encoded.
    const GITLAB_ENCODE_SET: &percent_encoding::AsciiSet =
        &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.');
    utf8_percent_encode(raw, GITLAB_ENCODE_SET).to_string()
}

fn validate_path(raw: &str, min_segments: usize) -> Result<String, SyncTransportError> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() || trimmed.contains('\\') {
        return Err(SyncTransportError::InvalidConfig);
    }
    let parts: Vec<&str> = trimmed.split('/').map(str::trim).collect();
    if parts.len() < min_segments
        || parts
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == ".." || p.chars().any(char::is_whitespace))
    {
        return Err(SyncTransportError::InvalidConfig);
    }
    Ok(parts.join("/"))
}

pub struct GitLabTransport {
    api_v4_base: Url,
    repo: String,
    file_path: String,
    token: SecretValue,
    route: NetRoute,
    allow_insecure_http: bool,
    certificate_pin: Option<CertificatePin>,
    pool: SyncHttpPool,
    cached_branch: Mutex<Option<String>>,
    git_fallback: GitSmartHttpTransport,
    use_git_fallback: AtomicBool,
}

fn clone_route(route: &NetRoute) -> NetRoute {
    route.clone()
}

fn is_gitlab_conflict_400(body: &[u8]) -> bool {
    let lower = String::from_utf8_lossy(body).to_ascii_lowercase();
    lower.contains("sha")
        || lower.contains("commit")
        || lower.contains("changed")
        || lower.contains("already exist")
}

impl GitLabTransport {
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
            DEFAULT_GITLAB_SERVER_URL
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
        let web_base = if parsed.path().trim_end_matches('/').ends_with("/api/v4") {
            base_raw
                .strip_suffix("/api/v4")
                .unwrap_or(base_raw)
                .trim_end_matches('/')
                .to_owned()
        } else {
            base_raw.to_owned()
        };
        let api_str = format!("{web_base}/api/v4");
        let api_v4_base = Url::parse(&api_str).map_err(|_| SyncTransportError::InvalidConfig)?;

        let repo_clean = repo.trim().trim_end_matches(".git");
        let repo = validate_path(repo_clean, 2)?;
        let file_raw = if file_path.trim().is_empty() {
            DEFAULT_REPO_SYNC_FILE_PATH
        } else {
            file_path.trim()
        };
        let file_path = validate_path(file_raw, 1)?;

        let git_fallback = GitSmartHttpTransport::new_with_basic_user(
            &web_base,
            DEFAULT_GITLAB_SERVER_URL,
            &repo,
            &file_path,
            "oauth2",
            token.clone(),
            clone_route(&route),
            allow_insecure_http,
            certificate_pin.clone(),
        )?;

        Ok(Self {
            api_v4_base,
            repo,
            file_path,
            token,
            route,
            allow_insecure_http,
            certificate_pin,
            pool: SyncHttpPool::new(),
            cached_branch: Mutex::new(None),
            git_fallback,
            use_git_fallback: AtomicBool::new(false),
        })
    }

    fn auth_headers(&self) -> Vec<(HeaderName, HeaderValue)> {
        let mut headers = vec![(header::ACCEPT, HeaderValue::from_static("application/json"))];
        let auth = format!("Bearer {}", self.token.expose_secret());
        if let Some(val) = http::sensitive_header(&auth) {
            headers.push((header::AUTHORIZATION, val));
        }
        headers
    }

    fn project_url(&self) -> Result<Url, SyncTransportError> {
        let base = self.api_v4_base.as_str().trim_end_matches('/');
        let url = format!("{base}/projects/{}", encode_gitlab_param(&self.repo));
        Url::parse(&url).map_err(|_| SyncTransportError::InvalidConfig)
    }

    fn file_url(&self, branch: Option<&str>) -> Result<Url, SyncTransportError> {
        let base = self.api_v4_base.as_str().trim_end_matches('/');
        let mut url = format!(
            "{base}/projects/{}/repository/files/{}",
            encode_gitlab_param(&self.repo),
            encode_gitlab_param(&self.file_path)
        );
        if let Some(b) = branch {
            url.push_str("?ref=");
            url.push_str(&encode_gitlab_param(b));
        }
        Url::parse(&url).map_err(|_| SyncTransportError::InvalidConfig)
    }

    async fn resolve_project_branch(&self) -> Result<Result<String, u16>, SyncTransportError> {
        if let Ok(guard) = self.cached_branch.lock()
            && let Some(branch) = guard.as_ref()
        {
            return Ok(Ok(branch.clone()));
        }
        let url = self.project_url()?;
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
                let branch = json
                    .get("default_branch")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("main")
                    .to_owned();
                if let Ok(mut guard) = self.cached_branch.lock() {
                    *guard = Some(branch.clone());
                }
                Ok(Ok(branch))
            }
            403 => Ok(Err(403)),
            401 => Err(SyncTransportError::AuthFailed),
            404 => Err(SyncTransportError::NotFound),
            _ => Err(SyncTransportError::Unavailable),
        }
    }

    async fn head_file_commit(
        &self,
        branch: &str,
    ) -> Result<Option<Option<String>>, SyncTransportError> {
        let url = self.file_url(Some(branch))?;
        let reply = self
            .pool
            .send(SyncHttpRequest {
                method: Method::HEAD,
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
                let commit = reply
                    .headers
                    .get("x-gitlab-last-commit-id")
                    .or_else(|| reply.headers.get("x-gitlab-commit-id"))
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                Ok(Some(commit))
            }
            404 => Ok(None),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            405 => {
                // Fallback to GET if proxy/server blocks HEAD.
                let doc = self.fetch_file_on_branch(branch).await?;
                Ok(doc.map(|d| d.etag))
            }
            _ => Err(SyncTransportError::Unavailable),
        }
    }

    async fn fetch_file_on_branch(
        &self,
        branch: &str,
    ) -> Result<Option<RemoteDocument>, SyncTransportError> {
        let url = self.file_url(Some(branch))?;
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
                let content_b64 = json
                    .get("content")
                    .and_then(|v| v.as_str())
                    .ok_or(SyncTransportError::Unavailable)?;
                let stripped: String = content_b64.chars().filter(|c| !c.is_whitespace()).collect();
                let bytes = B64
                    .decode(&stripped)
                    .map_err(|_| SyncTransportError::Unavailable)?;
                let commit = json
                    .get("last_commit_id")
                    .and_then(|v| v.as_str())
                    .or_else(|| json.get("commit_id").and_then(|v| v.as_str()))
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                Ok(Some(RemoteDocument {
                    bytes,
                    etag: commit,
                    updated_at: None,
                }))
            }
            404 => Ok(None),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            _ => Err(SyncTransportError::Unavailable),
        }
    }
}

impl SyncTransport for GitLabTransport {
    fn supports_external_blobs(&self) -> bool {
        false
    }

    fn probe_updated_at_is_strong_version(&self) -> bool {
        self.use_git_fallback.load(Ordering::Relaxed)
    }

    fn test_access(&self) -> BoxFuture<'_, Result<(), SyncTransportError>> {
        Box::pin(async move {
            if self.use_git_fallback.load(Ordering::Relaxed) {
                return self.git_fallback.test_access().await;
            }
            match self.resolve_project_branch().await? {
                Ok(_) => Ok(()),
                Err(403) => {
                    // `write_repository`-scoped tokens may be denied REST `/api/v4/projects/:id`
                    // with 403 insufficient_scope; seamlessly fall back to Git Smart HTTP (`oauth2`).
                    self.use_git_fallback.store(true, Ordering::Relaxed);
                    self.git_fallback.test_access().await
                }
                Err(_) => Err(SyncTransportError::AuthFailed),
            }
        })
    }

    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>> {
        Box::pin(async move {
            if self.use_git_fallback.load(Ordering::Relaxed) {
                return self.git_fallback.probe().await;
            }
            let branch = match self.resolve_project_branch().await? {
                Ok(b) => b,
                Err(403) => {
                    self.use_git_fallback.store(true, Ordering::Relaxed);
                    return self.git_fallback.probe().await;
                }
                Err(_) => return Err(SyncTransportError::AuthFailed),
            };
            match self.head_file_commit(&branch).await? {
                Some(commit) => Ok(RemoteProbe {
                    exists: true,
                    etag: commit,
                    updated_at: None,
                }),
                None => Ok(RemoteProbe {
                    exists: false,
                    etag: None,
                    updated_at: None,
                }),
            }
        })
    }

    fn fetch_document(&self) -> BoxFuture<'_, Result<Option<RemoteDocument>, SyncTransportError>> {
        Box::pin(async move {
            if self.use_git_fallback.load(Ordering::Relaxed) {
                return self.git_fallback.fetch_document().await;
            }
            let branch = match self.resolve_project_branch().await? {
                Ok(b) => b,
                Err(403) => {
                    self.use_git_fallback.store(true, Ordering::Relaxed);
                    return self.git_fallback.fetch_document().await;
                }
                Err(_) => return Err(SyncTransportError::AuthFailed),
            };
            self.fetch_file_on_branch(&branch).await
        })
    }

    fn put_document<'a>(
        &'a self,
        bytes: Vec<u8>,
        condition: PutCondition<'a>,
    ) -> BoxFuture<'a, Result<PutOutcome, SyncTransportError>> {
        Box::pin(async move {
            if self.use_git_fallback.load(Ordering::Relaxed) {
                return self.git_fallback.put_document(bytes, condition).await;
            }
            let branch = match self.resolve_project_branch().await? {
                Ok(b) => b,
                Err(403) => {
                    self.use_git_fallback.store(true, Ordering::Relaxed);
                    if matches!(condition, PutCondition::IfMatch(_)) {
                        // A REST-provided commit SHA cannot be matched against Git Smart HTTP's
                        // file blob OID; signal Conflict so the outer CAS loop re-fetches via Git.
                        return Err(SyncTransportError::Conflict);
                    }
                    return self.git_fallback.put_document(bytes, condition).await;
                }
                Err(_) => return Err(SyncTransportError::AuthFailed),
            };

            // Check actual remote file state on `branch` before choosing POST vs PUT
            // so we never issue POST against an already-existing file.
            let current_file = self.head_file_commit(&branch).await?;
            let (method, last_commit_id) = match (condition, current_file) {
                (PutCondition::CreateNew, Some(_)) => {
                    return Err(SyncTransportError::Conflict);
                }
                (PutCondition::CreateNew, None) => (Method::POST, None),
                (PutCondition::IfMatch(expected), Some(cur_commit)) => {
                    if cur_commit.as_deref() != Some(expected) {
                        return Err(SyncTransportError::Conflict);
                    }
                    (Method::PUT, Some(expected.to_owned()))
                }
                (PutCondition::IfMatch(_), None) => {
                    return Err(SyncTransportError::Conflict);
                }
                (PutCondition::Unconditional, Some(cur_commit)) => (Method::PUT, cur_commit),
                (PutCondition::Unconditional, None) => (Method::POST, None),
            };

            let url = self.file_url(None)?;
            let content_b64 = B64.encode(&bytes);
            let mut payload = serde_json::Map::new();
            payload.insert("branch".to_owned(), Value::String(branch.clone()));
            payload.insert("encoding".to_owned(), Value::String("base64".to_owned()));
            payload.insert("content".to_owned(), Value::String(content_b64));
            payload.insert(
                "commit_message".to_owned(),
                Value::String("MailX E2EE sync".to_owned()),
            );
            if let Some(cid) = last_commit_id {
                payload.insert("last_commit_id".to_owned(), Value::String(cid));
            }

            let body = serde_json::to_vec(&Value::Object(payload))
                .map_err(|_| SyncTransportError::InvalidConfig)?;
            let mut headers = self.auth_headers();
            headers.push((
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            ));

            let reply = self
                .pool
                .send(SyncHttpRequest {
                    method,
                    url: &url,
                    route: &self.route,
                    allow_insecure_http: self.allow_insecure_http,
                    certificate_pin: self.certificate_pin.clone(),
                    headers,
                    body: Some(body),
                    timeout: DEFAULT_TIMEOUT,
                    max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
                })
                .await?;
            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }

            match reply.status {
                200..=299 => {
                    let etag = self
                        .head_file_commit(&branch)
                        .await
                        .ok()
                        .flatten()
                        .flatten();
                    Ok(PutOutcome {
                        etag,
                        updated_at: None,
                        created_gist_id: None,
                    })
                }
                409 => Err(SyncTransportError::Conflict),
                400 if is_gitlab_conflict_400(&reply.body) => Err(SyncTransportError::Conflict),
                403 => {
                    self.use_git_fallback.store(true, Ordering::Relaxed);
                    if matches!(condition, PutCondition::IfMatch(_)) {
                        // REST fetch yielded a commit SHA, whereas Git Smart HTTP compares file
                        // blob OIDs; latch fallback and return Conflict so the outer CAS loop
                        // re-fetches via Git Smart HTTP and retries with the blob OID.
                        return Err(SyncTransportError::Conflict);
                    }
                    self.git_fallback.put_document(bytes, condition).await
                }
                401 => Err(SyncTransportError::AuthFailed),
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
    async fn gitlab_repository_files_roundtrip_head_probe_and_last_commit_cas() {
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

                    let (status, extra_hdr, resp_body) = match (method, path) {
                        ("GET", "/api/v4/projects/alice%2Fmailx-backup") => (
                            "200 OK",
                            String::new(),
                            r#"{"id":1,"default_branch":"main"}"#.to_owned(),
                        ),
                        (
                            "HEAD",
                            "/api/v4/projects/alice%2Fmailx-backup/repository/files/mailx%2Fmailx-sync.v1.json?ref=main",
                        ) => {
                            let guard = state.lock().unwrap();
                            match guard.as_ref() {
                                Some((_, commit)) => (
                                    "200 OK",
                                    format!("X-Gitlab-Last-Commit-Id: {commit}\r\n"),
                                    String::new(),
                                ),
                                None => ("404 Not Found", String::new(), String::new()),
                            }
                        }
                        (
                            "GET",
                            "/api/v4/projects/alice%2Fmailx-backup/repository/files/mailx%2Fmailx-sync.v1.json?ref=main",
                        ) => {
                            let guard = state.lock().unwrap();
                            match guard.as_ref() {
                                Some((b64, commit)) => (
                                    "200 OK",
                                    String::new(),
                                    serde_json::json!({
                                        "content": b64,
                                        "last_commit_id": commit,
                                    })
                                    .to_string(),
                                ),
                                None => ("404 Not Found", String::new(), "{}".to_owned()),
                            }
                        }
                        (
                            "POST",
                            "/api/v4/projects/alice%2Fmailx-backup/repository/files/mailx%2Fmailx-sync.v1.json",
                        ) => {
                            let val: Value = serde_json::from_slice(body).unwrap();
                            let b64 = val["content"].as_str().unwrap().to_owned();
                            let mut guard = state.lock().unwrap();
                            if guard.is_some() {
                                (
                                    "400 Bad Request",
                                    String::new(),
                                    r#"{"message":"A file with this name already exists"}"#
                                        .to_owned(),
                                )
                            } else {
                                *guard = Some((b64, "commit-1".to_owned()));
                                (
                                    "201 Created",
                                    String::new(),
                                    r#"{"file_path":"mailx/mailx-sync.v1.json","branch":"main"}"#
                                        .to_owned(),
                                )
                            }
                        }
                        (
                            "PUT",
                            "/api/v4/projects/alice%2Fmailx-backup/repository/files/mailx%2Fmailx-sync.v1.json",
                        ) => {
                            let val: Value = serde_json::from_slice(body).unwrap();
                            let last = val["last_commit_id"].as_str().unwrap_or("");
                            let mut guard = state.lock().unwrap();
                            let cur = guard.as_ref().map(|(_, c)| c.as_str()).unwrap_or("");
                            if last != cur {
                                (
                                    "400 Bad Request",
                                    String::new(),
                                    r#"{"message":"You are attempting to update a file that has changed"}"#
                                        .to_owned(),
                                )
                            } else {
                                let b64 = val["content"].as_str().unwrap().to_owned();
                                *guard = Some((b64, "commit-2".to_owned()));
                                (
                                    "200 OK",
                                    String::new(),
                                    r#"{"file_path":"mailx/mailx-sync.v1.json","branch":"main"}"#
                                        .to_owned(),
                                )
                            }
                        }
                        _ => ("404 Not Found", String::new(), "{}".to_owned()),
                    };

                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra_hdr}Connection: close\r\nContent-Length: {}\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let transport = GitLabTransport::new(
            &format!("http://{addr}"),
            "alice/mailx-backup",
            "",
            SecretValue::new("glpat_test".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        assert!(!transport.probe().await.unwrap().exists);

        let out1 = transport
            .put_document(br#"{"v":1}"#.to_vec(), PutCondition::CreateNew)
            .await
            .unwrap();
        assert_eq!(out1.etag.as_deref(), Some("commit-1"));

        let probe1 = transport.probe().await.unwrap();
        assert!(probe1.exists);
        assert_eq!(probe1.etag.as_deref(), Some("commit-1"));

        let doc1 = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc1.bytes, br#"{"v":1}"#);
        assert_eq!(doc1.etag.as_deref(), Some("commit-1"));

        // Stale last_commit_id -> Conflict
        assert_eq!(
            transport
                .put_document(
                    br#"{"v":2}"#.to_vec(),
                    PutCondition::IfMatch("stale-commit")
                )
                .await
                .unwrap_err(),
            SyncTransportError::Conflict
        );

        // Fresh last_commit_id -> succeeds and HEAD probe returns commit-2
        let out2 = transport
            .put_document(br#"{"v":2}"#.to_vec(), PutCondition::IfMatch("commit-1"))
            .await
            .unwrap();
        assert_eq!(out2.etag.as_deref(), Some("commit-2"));
        let doc2 = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc2.bytes, br#"{"v":2}"#);
    }

    #[tokio::test]
    async fn gitlab_uses_bearer_auth_and_falls_back_to_git_http_on_403_write_repository_scope() {
        let saw_bearer = Arc::new(Mutex::new(false));
        let saw_oauth2_git = Arc::new(Mutex::new(false));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let b_bg = saw_bearer.clone();
        let g_bg = saw_oauth2_git.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let b = b_bg.clone();
                let g = g_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let text = String::from_utf8_lossy(&buf[..n]);
                    let lower = text.to_ascii_lowercase();
                    if lower.contains("authorization: bearer glpat_write_only") {
                        *b.lock().unwrap() = true;
                    }
                    let expected_basic = format!(
                        "authorization: basic {}",
                        B64.encode(b"oauth2:glpat_write_only")
                    )
                    .to_ascii_lowercase();
                    if lower.contains(&expected_basic) {
                        *g.lock().unwrap() = true;
                    }
                    let first = text.lines().next().unwrap_or("");
                    let path = first.split_whitespace().nth(1).unwrap_or("");
                    let (status, resp_body) = if path.starts_with("/api/v4/projects/") {
                        (
                            "403 Forbidden",
                            br#"{"error":"insufficient_scope"}"#.to_vec(),
                        )
                    } else if path == "/alice/mailx-backup.git/info/refs?service=git-receive-pack" {
                        let mut out = b"001f# service=git-receive-pack\n00000000".to_vec();
                        out.truncate(out.len());
                        ("200 OK", out)
                    } else {
                        ("404 Not Found", Vec::new())
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                        resp_body.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&resp_body).await;
                });
            }
        });

        let transport = GitLabTransport::new(
            &format!("http://{addr}/api/v4"),
            "alice/mailx-backup",
            "",
            SecretValue::new("glpat_write_only".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        transport.test_access().await.unwrap();
        assert!(*saw_bearer.lock().unwrap());
        assert!(*saw_oauth2_git.lock().unwrap());
    }

    #[tokio::test]
    async fn gitlab_caches_branch_and_returns_rate_limited_instead_of_git_fallback_on_403_limit() {
        let project_gets = Arc::new(Mutex::new(0usize));
        let git_hits = Arc::new(Mutex::new(0usize));
        let rate_limit_head = Arc::new(Mutex::new(false));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proj_bg = project_gets.clone();
        let git_bg = git_hits.clone();
        let rl_bg = rate_limit_head.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let proj_bg = proj_bg.clone();
                let git_bg = git_bg.clone();
                let rl_bg = rl_bg.clone();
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
                    let resp = if path.contains(".git/") {
                        *git_bg.lock().unwrap() += 1;
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                            .to_owned()
                    } else if method == "GET" && path == "/api/v4/projects/alice%2Fmailx-backup" {
                        *proj_bg.lock().unwrap() += 1;
                        let body = r#"{"default_branch":"main"}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        )
                    } else if method == "HEAD" && path.contains("/repository/files/") {
                        if *rl_bg.lock().unwrap() {
                            "HTTP/1.1 403 Forbidden\r\nRateLimit-Remaining: 0\r\nRetry-After: 40\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned()
                        } else {
                            "HTTP/1.1 200 OK\r\nX-Gitlab-Last-Commit-Id: c1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned()
                        }
                    } else {
                        "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                            .to_owned()
                    };
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let transport = GitLabTransport::new(
            &format!("http://{addr}/api/v4"),
            "alice/mailx-backup",
            "",
            SecretValue::new("glpat_tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        assert_eq!(transport.probe().await.unwrap().etag.as_deref(), Some("c1"));
        assert_eq!(transport.probe().await.unwrap().etag.as_deref(), Some("c1"));
        assert_eq!(*project_gets.lock().unwrap(), 1);

        *rate_limit_head.lock().unwrap() = true;
        assert_eq!(
            transport.probe().await.unwrap_err(),
            SyncTransportError::RateLimited {
                retry_after_secs: Some(40)
            }
        );
        assert_eq!(
            *git_hits.lock().unwrap(),
            0,
            "rate-limited 403 must not fall back to Git Smart HTTP"
        );
    }

    #[tokio::test]
    async fn gitlab_rest_403_on_if_match_put_latches_git_fallback_and_returns_conflict() {
        let put_hits = Arc::new(Mutex::new(0u32));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let put_bg = put_hits.clone();

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let put_bg = put_bg.clone();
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
                    let resp = match (method, path) {
                        ("GET", "/api/v4/projects/alice%2Fmailx-backup") => {
                            let body = r#"{"default_branch":"main"}"#;
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                                body.len()
                            )
                        }
                        ("HEAD", p) if p.contains("/repository/files/") => {
                            "HTTP/1.1 200 OK\r\nX-Gitlab-Last-Commit-Id: commit-sha-1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                .to_owned()
                        }
                        ("PUT", p) if p.contains("/repository/files/") => {
                            *put_bg.lock().unwrap() += 1;
                            "HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                .to_owned()
                        }
                        _ => "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                            .to_owned(),
                    };
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let transport = GitLabTransport::new(
            &format!("http://{addr}/api/v4"),
            "alice/mailx-backup",
            "",
            SecretValue::new("glpat_read_only_api".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        assert!(!transport.probe_updated_at_is_strong_version());
        let err = transport
            .put_document(
                br#"{"v":2}"#.to_vec(),
                PutCondition::IfMatch("commit-sha-1"),
            )
            .await
            .unwrap_err();
        assert_eq!(*put_hits.lock().unwrap(), 1);
        assert_eq!(
            err,
            SyncTransportError::Conflict,
            "REST 403 under IfMatch must return Conflict so caller re-fetches blob OID via Git Smart HTTP"
        );
        assert!(
            transport.probe_updated_at_is_strong_version(),
            "use_git_fallback must be latched before returning Conflict"
        );
    }
}
