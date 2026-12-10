//! WebDAV sync transport.
//!
//! Incorporates battle-tested compatibility patterns from `dbx` and `motty`:
//! - Collection directories always end with a single `/` for `MKCOL` (avoids Nginx/OpenList 409).
//! - Strong ETag uses `If-Match`; weak ETag (`W/"..."`, e.g. Apache/InfiniCLOUD) falls back
//!   to WebDAV `If: (<etag>)`; endpoints omitting ETags fall back cleanly to unconditional PUT.
//! - Cross-host 302 redirects are never followed with credentials.
//! - Remote paths ending in `.zip` wrap `sync.json` inside a ZIP container (`application/zip`),
//!   and fetches auto-detect ZIP vs plain JSON.

use std::io::{Cursor, Read, Write};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use hyper::Method;
use hyper::header::{self, HeaderName, HeaderValue};
use url::Url;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::net::{CertificatePin, NetRoute};
use crate::secrets::SecretValue;

use super::http::{self, DEFAULT_TIMEOUT, MAX_SYNC_RESPONSE_BYTES, SyncHttpRequest};
use super::{
    BoxFuture, PutOutcome, RemoteDocument, RemoteProbe, SyncTransport, SyncTransportError,
};
use crate::e2ee_sync::model::SYNC_DOCUMENT_FILENAME;

pub struct WebDavTransport {
    document_url: Url,
    parent_dirs: Vec<Url>,
    blobs_dir_url: Url,
    zip_mode: bool,
    username: String,
    password: Option<SecretValue>,
    route: NetRoute,
    allow_insecure_http: bool,
    certificate_pin: Option<CertificatePin>,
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
            document_url,
            parent_dirs,
            blobs_dir_url,
            zip_mode,
            username,
            password,
            route,
            allow_insecure_http,
            certificate_pin,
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
        let reply = http::send(SyncHttpRequest {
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
        if matches!(reply.status, 301 | 302 | 303 | 307 | 308)
            && let Some(location) = reply
                .headers
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
            && let Ok(dest) = url.join(location)
            && (dest.host_str() != url.host_str()
                || dest.scheme() != url.scheme()
                || dest.port_or_known_default() != url.port_or_known_default())
        {
            return Err(SyncTransportError::RedirectBlocked);
        }
        Ok(reply)
    }

    async fn ensure_dir(&self, dir_url: &Url) -> Result<(), SyncTransportError> {
        let mkcol = Method::from_bytes(b"MKCOL").expect("valid method");
        let reply = self.send_req(mkcol, dir_url, Vec::new(), None).await?;
        match reply.status {
            200..=299 | 301 | 405 => Ok(()),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            409 => Err(SyncTransportError::Unavailable),
            500..=599 => Err(SyncTransportError::Unavailable),
            _ => Err(SyncTransportError::Unavailable),
        }
    }

    async fn ensure_parents(&self, include_blobs: bool) -> Result<(), SyncTransportError> {
        for dir in &self.parent_dirs {
            self.ensure_dir(dir).await?;
        }
        if include_blobs {
            self.ensure_dir(&self.blobs_dir_url).await?;
        }
        Ok(())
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

    fn conditional_headers(expected_etag: Option<&str>) -> Vec<(HeaderName, HeaderValue)> {
        let mut headers = Vec::new();
        if let Some(etag) = expected_etag {
            let trimmed = etag.trim();
            if trimmed.starts_with("W/") || trimmed.starts_with("w/") {
                // Weak ETags are rejected by RFC 7232 `If-Match`; fall back to WebDAV `If`.
                let normalized = trimmed.trim_start_matches(['W', 'w', '/']);
                let value = format!("([{normalized}])");
                if let (Ok(name), Ok(val)) =
                    (HeaderName::from_bytes(b"if"), HeaderValue::from_str(&value))
                {
                    headers.push((name, val));
                }
            } else if !trimmed.is_empty()
                && let Ok(val) = HeaderValue::from_str(trimmed)
            {
                headers.push((header::IF_MATCH, val));
            }
        }
        headers
    }
}

impl SyncTransport for WebDavTransport {
    fn supports_external_blobs(&self) -> bool {
        true
    }

    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>> {
        Box::pin(async move {
            let reply = self
                .send_req(Method::HEAD, &self.document_url, Vec::new(), None)
                .await?;
            match reply.status {
                200..=299 => Ok(RemoteProbe {
                    exists: true,
                    etag: Self::extract_etag(&reply.headers),
                    updated_at: Self::extract_last_modified(&reply.headers),
                }),
                404 => Ok(RemoteProbe {
                    exists: false,
                    etag: None,
                    updated_at: None,
                }),
                401 | 403 => Err(SyncTransportError::AuthFailed),
                405 => {
                    // Fallback to PROPFIND Depth: 0.
                    let propfind = Method::from_bytes(b"PROPFIND").expect("valid method");
                    let headers = vec![(
                        HeaderName::from_bytes(b"depth").expect("valid header"),
                        HeaderValue::from_static("0"),
                    )];
                    let pf = self
                        .send_req(propfind, &self.document_url, headers, None)
                        .await?;
                    match pf.status {
                        200..=299 => Ok(RemoteProbe {
                            exists: true,
                            etag: Self::extract_etag(&pf.headers),
                            updated_at: Self::extract_last_modified(&pf.headers),
                        }),
                        404 => Ok(RemoteProbe {
                            exists: false,
                            etag: None,
                            updated_at: None,
                        }),
                        401 | 403 => Err(SyncTransportError::AuthFailed),
                        _ => Err(SyncTransportError::Unavailable),
                    }
                }
                _ => Err(SyncTransportError::Unavailable),
            }
        })
    }

    fn fetch_document(&self) -> BoxFuture<'_, Result<Option<RemoteDocument>, SyncTransportError>> {
        Box::pin(async move {
            let reply = self
                .send_req(Method::GET, &self.document_url, Vec::new(), None)
                .await?;
            match reply.status {
                200..=299 => {
                    let etag = Self::extract_etag(&reply.headers);
                    let updated_at = Self::extract_last_modified(&reply.headers);
                    let bytes = Self::decode_payload(reply.body)?;
                    Ok(Some(RemoteDocument {
                        bytes,
                        etag,
                        updated_at,
                    }))
                }
                404 => Ok(None),
                401 | 403 => Err(SyncTransportError::AuthFailed),
                _ => Err(SyncTransportError::Unavailable),
            }
        })
    }

    fn put_document<'a>(
        &'a self,
        bytes: Vec<u8>,
        expected_etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<PutOutcome, SyncTransportError>> {
        Box::pin(async move {
            self.ensure_parents(false).await?;
            let (payload, content_type) = self.encode_payload(bytes)?;
            let mut headers = Self::conditional_headers(expected_etag);
            headers.push((header::CONTENT_TYPE, HeaderValue::from_static(content_type)));

            let reply = self
                .send_req(Method::PUT, &self.document_url, headers, Some(payload))
                .await?;
            match reply.status {
                200..=299 => {
                    let mut etag = Self::extract_etag(&reply.headers);
                    let mut updated_at = Self::extract_last_modified(&reply.headers);
                    if etag.is_none()
                        && let Ok(probe) = self.probe().await
                    {
                        etag = probe.etag;
                        if updated_at.is_none() {
                            updated_at = probe.updated_at;
                        }
                    }
                    Ok(PutOutcome {
                        etag,
                        updated_at,
                        created_gist_id: None,
                    })
                }
                412 => Err(SyncTransportError::Conflict),
                401 | 403 => Err(SyncTransportError::AuthFailed),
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
            let reply = self.send_req(Method::GET, &url, Vec::new(), None).await?;
            match reply.status {
                200..=299 => Ok(Some(reply.body)),
                404 => Ok(None),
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
            self.ensure_parents(true).await?;
            let url = self
                .blobs_dir_url
                .join(&format!("{blob_id}.enc"))
                .map_err(|_| SyncTransportError::InvalidConfig)?;
            let headers = vec![(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            )];
            let reply = self
                .send_req(Method::PUT, &url, headers, Some(bytes))
                .await?;
            match reply.status {
                200..=299 => Ok(()),
                401 | 403 => Err(SyncTransportError::AuthFailed),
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
        put_if_header: Vec<Option<String>>,
        files: HashMap<String, (Vec<u8>, String)>,
        use_weak_etag: bool,
        force_302_cross_host: bool,
        force_412_once: bool,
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
                        if st.force_302_cross_host && method == "GET" {
                            b"HTTP/1.1 302 Found\r\nLocation: https://evil.example/leak\r\nContent-Length: 0\r\n\r\n"
                                .to_vec()
                        } else if method == "MKCOL" {
                            st.mkcol_paths.push(path);
                            b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n".to_vec()
                        } else if method == "PUT" {
                            st.put_if_match.push(headers_map.get("if-match").cloned());
                            st.put_if_header.push(headers_map.get("if").cloned());
                            if st.force_412_once {
                                st.force_412_once = false;
                                b"HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\n\r\n"
                                    .to_vec()
                            } else {
                                let etag = if st.use_weak_etag {
                                    format!("W/\"v{}\"", st.files.len() + 1)
                                } else {
                                    format!("\"v{}\"", st.files.len() + 1)
                                };
                                st.files.insert(path, (body, etag.clone()));
                                format!(
                                    "HTTP/1.1 201 Created\r\nETag: {etag}\r\nContent-Length: 0\r\n\r\n"
                                )
                                .into_bytes()
                            }
                        } else if method == "HEAD" {
                            if let Some((_, etag)) = st.files.get(&path) {
                                format!(
                                    "HTTP/1.1 200 OK\r\nETag: {etag}\r\nContent-Length: 0\r\n\r\n"
                                )
                                .into_bytes()
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec()
                            }
                        } else if method == "GET" {
                            if let Some((data, etag)) = st.files.get(&path) {
                                let mut resp = format!(
                                    "HTTP/1.1 200 OK\r\nETag: {etag}\r\nContent-Length: {}\r\n\r\n",
                                    data.len()
                                )
                                .into_bytes();
                                resp.extend_from_slice(data);
                                resp
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec()
                            }
                        } else {
                            b"HTTP/1.1 207 Multi-Status\r\nContent-Length: 0\r\n\r\n".to_vec()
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
            .put_document(br#"{"hello":"zip"}"#.to_vec(), None)
            .await
            .unwrap();
        assert_eq!(put1.etag.as_deref(), Some("W/\"v1\""));

        // Verify MKCOL paths ended with trailing slash.
        {
            let st = state.lock().unwrap();
            assert!(st.mkcol_paths.iter().all(|p| p.ends_with('/')));
            assert!(st.mkcol_paths.iter().any(|p| p == "/dav/MailX/"));
            assert!(st.mkcol_paths.iter().any(|p| p == "/dav/MailX/sync/"));
        }

        // Fetch decodes the ZIP transparently.
        let fetched = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(fetched.bytes, br#"{"hello":"zip"}"#);

        // Next PUT with weak ETag must send WebDAV `If` header instead of `If-Match`.
        let _ = transport
            .put_document(br#"{"hello":"v2"}"#.to_vec(), put1.etag.as_deref())
            .await
            .unwrap();
        {
            let st = state.lock().unwrap();
            assert_eq!(st.put_if_match.last().unwrap(), &None);
            assert_eq!(
                st.put_if_header.last().unwrap().as_deref(),
                Some("([\"v1\"])")
            );
        }

        // 412 returns Conflict
        state.lock().unwrap().force_412_once = true;
        assert_eq!(
            transport
                .put_document(br#"{"hello":"v3"}"#.to_vec(), Some("\"v2\""))
                .await
                .unwrap_err(),
            SyncTransportError::Conflict
        );

        // Cross-host 302 is blocked
        state.lock().unwrap().force_302_cross_host = true;
        assert_eq!(
            transport.fetch_document().await.unwrap_err(),
            SyncTransportError::RedirectBlocked
        );
    }
}
