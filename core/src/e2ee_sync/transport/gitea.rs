//! Gitea / Forgejo / Gogs private repository contents sync transport.
//!
//! Stores the encrypted `SyncDocument` JSON as a single file inside an existing
//! private repository via `/api/v1/repos/{owner}/{repo}/contents/{filepath}`,
//! using the file's Git blob `sha` for optimistic CAS conflict detection.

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

use super::http::{self, DEFAULT_TIMEOUT, MAX_SYNC_RESPONSE_BYTES, SyncHttpRequest};
use super::{
    BoxFuture, PutOutcome, RemoteDocument, RemoteProbe, SyncTransport, SyncTransportError,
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
        })
    }

    fn repo_url(&self) -> Result<Url, SyncTransportError> {
        let base = self.api_v1_base.as_str().trim_end_matches('/');
        let url = format!("{base}/repos/{}", encode_segments(&self.repo_segments));
        Url::parse(&url).map_err(|_| SyncTransportError::InvalidConfig)
    }

    fn contents_url(&self) -> Result<Url, SyncTransportError> {
        let base = self.api_v1_base.as_str().trim_end_matches('/');
        let url = format!(
            "{base}/repos/{}/contents/{}",
            encode_segments(&self.repo_segments),
            encode_segments(&self.file_segments)
        );
        Url::parse(&url).map_err(|_| SyncTransportError::InvalidConfig)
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

    async fn verify_repo_exists(&self) -> Result<(), SyncTransportError> {
        let url = self.repo_url()?;
        let reply = http::send(SyncHttpRequest {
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
        match reply.status {
            200..=299 => Ok(()),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            404 => Err(SyncTransportError::NotFound),
            _ => Err(SyncTransportError::Unavailable),
        }
    }

    async fn fetch_contents_raw(
        &self,
    ) -> Result<Option<(Vec<u8>, Option<String>)>, SyncTransportError> {
        let url = self.contents_url()?;
        let reply = http::send(SyncHttpRequest {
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
        match reply.status {
            200..=299 => {
                let json: Value = serde_json::from_slice(&reply.body)
                    .map_err(|_| SyncTransportError::Unavailable)?;
                if json.is_array() {
                    return Err(SyncTransportError::InvalidConfig);
                }
                let content_b64 = json
                    .get("content")
                    .and_then(|v| v.as_str())
                    .ok_or(SyncTransportError::Unavailable)?;
                let stripped: String = content_b64.chars().filter(|c| !c.is_whitespace()).collect();
                let bytes = B64
                    .decode(&stripped)
                    .map_err(|_| SyncTransportError::Unavailable)?;
                let sha = json
                    .get("sha")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                Ok(Some((bytes, sha)))
            }
            404 => {
                self.verify_repo_exists().await?;
                Ok(None)
            }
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
        http::send(SyncHttpRequest {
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

    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>> {
        Box::pin(async move {
            match self.fetch_contents_raw().await? {
                Some((_, sha)) => Ok(RemoteProbe {
                    exists: true,
                    etag: sha,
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
            let Some((bytes, sha)) = self.fetch_contents_raw().await? else {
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
        expected_etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<PutOutcome, SyncTransportError>> {
        Box::pin(async move {
            let url = self.contents_url()?;
            let content_b64 = B64.encode(&bytes);

            let reply = if let Some(sha) = expected_etag {
                let payload = serde_json::json!({
                    "content": content_b64,
                    "sha": sha,
                    "message": "MailX E2EE sync",
                });
                let body =
                    serde_json::to_vec(&payload).map_err(|_| SyncTransportError::InvalidConfig)?;
                self.send_put_or_post(Method::PUT, &url, body).await?
            } else {
                // Guard against silently overwriting a file created concurrently by another device.
                if self.fetch_contents_raw().await?.is_some() {
                    return Err(SyncTransportError::Conflict);
                }
                let payload = serde_json::json!({
                    "content": content_b64,
                    "message": "MailX E2EE sync",
                });
                let body =
                    serde_json::to_vec(&payload).map_err(|_| SyncTransportError::InvalidConfig)?;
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

            match reply.status {
                200..=299 => {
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
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{resp_body}",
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
            .put_document(br#"{"v":1}"#.to_vec(), None)
            .await
            .unwrap();
        assert_eq!(out1.etag.as_deref(), Some("sha-v1"));

        let doc1 = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc1.bytes, br#"{"v":1}"#);
        assert_eq!(doc1.etag.as_deref(), Some("sha-v1"));

        // Wrong SHA -> Conflict
        assert_eq!(
            transport
                .put_document(br#"{"v":2}"#.to_vec(), Some("stale-sha"))
                .await
                .unwrap_err(),
            SyncTransportError::Conflict
        );

        // Matching SHA -> succeeds
        let out2 = transport
            .put_document(br#"{"v":2}"#.to_vec(), Some("sha-v1"))
            .await
            .unwrap();
        assert_eq!(out2.etag.as_deref(), Some("sha-v2"));
        let doc2 = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc2.bytes, br#"{"v":2}"#);
    }
}
