//! Lightweight pure-Rust S3-compatible storage transport (AWS SigV4).
//!
//! Supports Cloudflare R2, Backblaze B2, MinIO, Aliyun OSS, AWS S3, etc.,
//! using both path-style and virtual-hosted-style endpoints over `core::net`.

use chrono::Utc;
use hmac::{Hmac, Mac};
use hyper::Method;
use hyper::header::{self, HeaderName, HeaderValue};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use sha2::{Digest, Sha256};
use url::{Host, Url};

use crate::net::{CertificatePin, NetRoute};
use crate::secrets::SecretValue;

use super::http::{self, DEFAULT_TIMEOUT, MAX_SYNC_RESPONSE_BYTES, SyncHttpPool, SyncHttpRequest};
use super::{
    BoxFuture, PutCondition, PutOutcome, RemoteDocument, RemoteProbe, SyncTransport,
    SyncTransportError,
};
use crate::e2ee_sync::model::SYNC_DOCUMENT_FILENAME;

type HmacSha256 = Hmac<Sha256>;

/// AWS SigV4 URI path encoding set (everything except unreserved chars and `/`).
const SIGV4_PATH_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~')
    .remove(b'/');

pub struct S3Transport {
    endpoint: Url,
    region: String,
    bucket: String,
    prefix: String,
    access_key_id: String,
    secret_access_key: SecretValue,
    path_style: bool,
    route: NetRoute,
    allow_insecure_http: bool,
    certificate_pin: Option<CertificatePin>,
    pool: SyncHttpPool,
}

impl S3Transport {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        endpoint: &str,
        region: String,
        bucket: String,
        prefix: String,
        access_key_id: String,
        secret_access_key: SecretValue,
        path_style: bool,
        route: NetRoute,
        allow_insecure_http: bool,
        certificate_pin: Option<CertificatePin>,
    ) -> Result<Self, SyncTransportError> {
        let ep = endpoint.trim();
        let bucket = bucket.trim().to_owned();
        let region = if region.trim().is_empty() {
            "us-east-1".to_owned()
        } else {
            region.trim().to_owned()
        };
        if ep.is_empty() || bucket.is_empty() || access_key_id.trim().is_empty() {
            return Err(SyncTransportError::InvalidConfig);
        }
        let endpoint_url = Url::parse(ep).map_err(|_| SyncTransportError::InvalidConfig)?;
        match endpoint_url.scheme() {
            "https" => {}
            "http" if allow_insecure_http => {}
            _ => return Err(SyncTransportError::InvalidConfig),
        }
        let prefix = prefix.trim().trim_matches('/').to_owned();
        Ok(Self {
            endpoint: endpoint_url,
            region,
            bucket,
            prefix,
            access_key_id: access_key_id.trim().to_owned(),
            secret_access_key,
            path_style,
            route,
            allow_insecure_http,
            certificate_pin,
            pool: SyncHttpPool::new(),
        })
    }

    fn document_key(&self) -> String {
        if self.prefix.is_empty() {
            format!("mailx/{SYNC_DOCUMENT_FILENAME}")
        } else {
            format!("{}/{SYNC_DOCUMENT_FILENAME}", self.prefix)
        }
    }

    fn blob_key(&self, blob_id: &str) -> String {
        if self.prefix.is_empty() {
            format!("mailx/blobs/{blob_id}.enc")
        } else {
            format!("{}/blobs/{blob_id}.enc", self.prefix)
        }
    }

    fn object_url(&self, key: &str) -> Result<(Url, String, String), SyncTransportError> {
        let mut url = self.endpoint.clone();
        let encoded_key = utf8_percent_encode(key, SIGV4_PATH_SET).to_string();
        let effective_path_style =
            should_force_path_style(&self.endpoint, &self.bucket, self.path_style);
        if effective_path_style {
            let base_path = url.path().trim_end_matches('/');
            let encoded_bucket = utf8_percent_encode(&self.bucket, SIGV4_PATH_SET).to_string();
            let canonical_uri = format!("{base_path}/{encoded_bucket}/{encoded_key}");
            url.set_path(&canonical_uri);
        } else {
            let host = url
                .host_str()
                .ok_or(SyncTransportError::InvalidConfig)?
                .to_owned();
            let bucket_prefix = format!("{}.", self.bucket);
            let vhost = if host
                .to_ascii_lowercase()
                .starts_with(&bucket_prefix.to_ascii_lowercase())
            {
                host
            } else {
                format!("{}.{host}", self.bucket)
            };
            url.set_host(Some(&vhost))
                .map_err(|_| SyncTransportError::InvalidConfig)?;
            let canonical_uri = format!("/{encoded_key}");
            url.set_path(&canonical_uri);
        }
        let host_header = match (url.host_str(), url.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_owned(),
            _ => return Err(SyncTransportError::InvalidConfig),
        };
        let canonical_uri = url.path().to_owned();
        Ok((url, host_header, canonical_uri))
    }

    fn sign_and_headers(
        &self,
        method: &Method,
        host_header: &str,
        canonical_uri: &str,
        payload: &[u8],
        extra_headers: Vec<(HeaderName, HeaderValue)>,
    ) -> Result<Vec<(HeaderName, HeaderValue)>, SyncTransportError> {
        let now = Utc::now();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let date_stamp = now.format("%Y%m%d").to_string();
        let payload_hash = hex::encode(Sha256::digest(payload));

        let mut canonical_headers_list: Vec<(String, String)> = vec![
            ("host".to_owned(), host_header.to_owned()),
            ("x-amz-content-sha256".to_owned(), payload_hash.clone()),
            ("x-amz-date".to_owned(), amz_date.clone()),
        ];
        for (name, val) in &extra_headers {
            if let Ok(v) = val.to_str() {
                canonical_headers_list.push((name.as_str().to_ascii_lowercase(), v.trim().into()));
            }
        }
        canonical_headers_list.sort_by(|a, b| a.0.cmp(&b.0));

        let mut canonical_headers = String::new();
        let mut signed_headers_vec = Vec::new();
        for (k, v) in &canonical_headers_list {
            canonical_headers.push_str(k);
            canonical_headers.push(':');
            canonical_headers.push_str(v);
            canonical_headers.push('\n');
            signed_headers_vec.push(k.as_str());
        }
        let signed_headers = signed_headers_vec.join(";");

        let canonical_request = format!(
            "{}\n{}\n\n{}\n{}\n{}",
            method.as_str(),
            canonical_uri,
            canonical_headers,
            signed_headers,
            payload_hash
        );
        let scope = format!("{date_stamp}/{}/s3/aws4_request", self.region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            hex::encode(Sha256::digest(canonical_request.as_bytes()))
        );

        let k_date = hmac_sha256(
            format!("AWS4{}", self.secret_access_key.expose_secret()).as_bytes(),
            date_stamp.as_bytes(),
        );
        let k_region = hmac_sha256(&k_date, self.region.as_bytes());
        let k_service = hmac_sha256(&k_region, b"s3");
        let k_signing = hmac_sha256(&k_service, b"aws4_request");
        let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes()));

        let auth_header = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            self.access_key_id
        );

        let mut headers = extra_headers;
        headers.push((
            HeaderName::from_static("x-amz-date"),
            HeaderValue::from_str(&amz_date).map_err(|_| SyncTransportError::InvalidConfig)?,
        ));
        headers.push((
            HeaderName::from_static("x-amz-content-sha256"),
            HeaderValue::from_str(&payload_hash).map_err(|_| SyncTransportError::InvalidConfig)?,
        ));
        if let Some(auth_val) = http::sensitive_header(&auth_header) {
            headers.push((header::AUTHORIZATION, auth_val));
        }
        Ok(headers)
    }

    async fn send_object(
        &self,
        method: Method,
        key: &str,
        extra_headers: Vec<(HeaderName, HeaderValue)>,
        body: Option<Vec<u8>>,
    ) -> Result<http::SyncHttpReply, SyncTransportError> {
        let (url, host_header, canonical_uri) = self.object_url(key)?;
        let payload_ref = body.as_deref().unwrap_or(&[]);
        let headers = self.sign_and_headers(
            &method,
            &host_header,
            &canonical_uri,
            payload_ref,
            extra_headers,
        )?;
        self.pool
            .send(SyncHttpRequest {
                method,
                url: &url,
                route: &self.route,
                allow_insecure_http: self.allow_insecure_http,
                certificate_pin: self.certificate_pin.clone(),
                headers,
                body,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await
    }
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC key");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn is_virtual_host_compatible_bucket(bucket: &str) -> bool {
    let bytes = bucket.as_bytes();
    if bytes.len() < 3 || bytes.len() > 63 {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return false;
    }
    if !bytes[bytes.len() - 1].is_ascii_lowercase() && !bytes[bytes.len() - 1].is_ascii_digit() {
        return false;
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
    {
        return false;
    }
    bucket.parse::<std::net::Ipv4Addr>().is_err()
}

fn should_force_path_style(endpoint: &Url, bucket: &str, configured_path_style: bool) -> bool {
    if configured_path_style || !is_virtual_host_compatible_bucket(bucket) {
        return true;
    }
    match endpoint.host() {
        Some(Host::Ipv4(_) | Host::Ipv6(_)) => true,
        Some(Host::Domain(domain)) => {
            let lower = domain.to_ascii_lowercase();
            lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".r2.cloudflarestorage.com")
        }
        None => true,
    }
}

fn parse_s3_error_code(xml_bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(xml_bytes).ok()?;
    let start = text.find("<Code>")? + 6;
    let end = text[start..].find("</Code>")?;
    let code = text[start..start + end].trim();
    if code.is_empty() {
        None
    } else {
        Some(code.to_owned())
    }
}

fn normalize_etag_header(raw: &str) -> Option<HeaderValue> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let quoted = if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        trimmed.to_owned()
    } else {
        format!("\"{}\"", trimmed.trim_matches('"'))
    };
    HeaderValue::from_str(&quoted).ok()
}

fn is_conditional_unsupported(status: u16, body: &[u8]) -> bool {
    if status == 501 {
        return true;
    }
    if status != 400 {
        return false;
    }
    if let Some(code) = parse_s3_error_code(body)
        && matches!(
            code.as_str(),
            "NotImplemented" | "UnsupportedHeader" | "InvalidArgument"
        )
    {
        return true;
    }
    let lower = String::from_utf8_lossy(body).to_ascii_lowercase();
    lower.contains("if-match") || lower.contains("if-none-match")
}

impl SyncTransport for S3Transport {
    fn supports_external_blobs(&self) -> bool {
        true
    }

    fn test_access(&self) -> BoxFuture<'_, Result<(), SyncTransportError>> {
        Box::pin(async move {
            let reply = self
                .send_object(
                    Method::GET,
                    &self.document_key(),
                    vec![(header::RANGE, HeaderValue::from_static("bytes=0-0"))],
                    None,
                )
                .await?;
            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }
            match reply.status {
                // 416 indicates an existing 0-byte object when probing with `Range: bytes=0-0`.
                200 | 206 | 416 => Ok(()),
                404 => {
                    if parse_s3_error_code(&reply.body).as_deref() == Some("NoSuchBucket") {
                        Err(SyncTransportError::NotFound)
                    } else {
                        Ok(())
                    }
                }
                401 | 403 => Err(SyncTransportError::AuthFailed),
                _ => Err(SyncTransportError::Unavailable),
            }
        })
    }

    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>> {
        Box::pin(async move {
            let reply = self
                .send_object(Method::HEAD, &self.document_key(), Vec::new(), None)
                .await?;
            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }
            match reply.status {
                200..=299 => Ok(RemoteProbe {
                    exists: true,
                    etag: reply
                        .headers
                        .get(header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim().to_owned()),
                    updated_at: reply
                        .headers
                        .get(header::LAST_MODIFIED)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim().to_owned()),
                }),
                404 => Ok(RemoteProbe {
                    exists: false,
                    etag: None,
                    updated_at: None,
                }),
                401 | 403 => Err(SyncTransportError::AuthFailed),
                _ => Err(SyncTransportError::Unavailable),
            }
        })
    }

    fn fetch_document(&self) -> BoxFuture<'_, Result<Option<RemoteDocument>, SyncTransportError>> {
        Box::pin(async move {
            let reply = self
                .send_object(Method::GET, &self.document_key(), Vec::new(), None)
                .await?;
            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }
            match reply.status {
                200..=299 => Ok(Some(RemoteDocument {
                    etag: reply
                        .headers
                        .get(header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim().to_owned()),
                    updated_at: reply
                        .headers
                        .get(header::LAST_MODIFIED)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim().to_owned()),
                    bytes: reply.body,
                })),
                404 => {
                    if parse_s3_error_code(&reply.body).as_deref() == Some("NoSuchBucket") {
                        Err(SyncTransportError::NotFound)
                    } else {
                        Ok(None)
                    }
                }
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
            let mut extra = vec![(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            )];
            let had_conditional = match condition {
                PutCondition::CreateNew => {
                    extra.push((header::IF_NONE_MATCH, HeaderValue::from_static("*")));
                    true
                }
                PutCondition::IfMatch(etag) => {
                    if let Some(val) = normalize_etag_header(etag) {
                        extra.push((header::IF_MATCH, val));
                        true
                    } else {
                        false
                    }
                }
                PutCondition::Unconditional => false,
            };

            let reply = self
                .send_object(
                    Method::PUT,
                    &self.document_key(),
                    extra,
                    Some(bytes.clone()),
                )
                .await?;
            let reply = if had_conditional && is_conditional_unsupported(reply.status, &reply.body)
            {
                // Graceful fallback for older S3-compatible services (e.g. Aliyun OSS) lacking
                // conditional PUT headers: verify current state via HEAD before writing.
                let probe = self.probe().await?;
                match condition {
                    PutCondition::CreateNew if probe.exists => {
                        return Err(SyncTransportError::Conflict);
                    }
                    PutCondition::IfMatch(expected) => {
                        let exp = expected.trim().trim_matches('"');
                        let cur = probe
                            .etag
                            .as_deref()
                            .map(|e| e.trim().trim_matches('"'))
                            .unwrap_or("");
                        if !probe.exists || cur != exp {
                            return Err(SyncTransportError::Conflict);
                        }
                    }
                    _ => {}
                }
                self.send_object(
                    Method::PUT,
                    &self.document_key(),
                    vec![(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/json; charset=utf-8"),
                    )],
                    Some(bytes),
                )
                .await?
            } else {
                reply
            };

            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }

            match reply.status {
                200..=299 => {
                    let etag = reply
                        .headers
                        .get(header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty());
                    let updated_at = reply
                        .headers
                        .get(header::LAST_MODIFIED)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty());
                    Ok(PutOutcome {
                        etag,
                        updated_at,
                        created_gist_id: None,
                    })
                }
                412 => Err(SyncTransportError::Conflict),
                409 if parse_s3_error_code(&reply.body).as_deref()
                    == Some("ConditionalRequestConflict") =>
                {
                    Err(SyncTransportError::Conflict)
                }
                404 if parse_s3_error_code(&reply.body).as_deref() == Some("NoSuchBucket") => {
                    Err(SyncTransportError::NotFound)
                }
                404 if matches!(condition, PutCondition::IfMatch(_)) => {
                    Err(SyncTransportError::Conflict)
                }
                401 | 403 => Err(SyncTransportError::AuthFailed),
                400 if matches!(
                    parse_s3_error_code(&reply.body).as_deref(),
                    Some("InvalidAccessKeyId" | "SignatureDoesNotMatch")
                ) =>
                {
                    Err(SyncTransportError::AuthFailed)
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
            let reply = self
                .send_object(Method::GET, &self.blob_key(blob_id), Vec::new(), None)
                .await?;
            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }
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
            let reply = self
                .send_object(
                    Method::PUT,
                    &self.blob_key(blob_id),
                    vec![(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/octet-stream"),
                    )],
                    Some(bytes),
                )
                .await?;
            if let Some(err) = http::rate_limit_error(&reply) {
                return Err(err);
            }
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

    #[tokio::test]
    async fn s3_sigv4_put_probe_fetch_and_blobs() {
        let store: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
        let saw_sigv4 = Arc::new(Mutex::new(false));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let store_bg = store.clone();
        let sig_bg = saw_sigv4.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let store = store_bg.clone();
                let sig = sig_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let text = String::from_utf8_lossy(&buf[..n]);
                    if text.contains("AWS4-HMAC-SHA256 Credential=ak/") {
                        *sig.lock().unwrap() = true;
                    }
                    let first = text.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("/").to_owned();
                    let body_start = text.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                    let body = buf[body_start..n].to_vec();
                    let resp = match method {
                        "PUT" => {
                            store.lock().unwrap().insert(path, body);
                            b"HTTP/1.1 200 OK\r\nETag: \"s3-etag-1\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                .to_vec()
                        }
                        "HEAD" => {
                            if store.lock().unwrap().contains_key(&path) {
                                b"HTTP/1.1 200 OK\r\nETag: \"s3-etag-1\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                                    .to_vec()
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                            }
                        }
                        "GET" => {
                            if let Some(data) = store.lock().unwrap().get(&path).cloned() {
                                let mut r = format!(
                                    "HTTP/1.1 200 OK\r\nETag: \"s3-etag-1\"\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                                    data.len()
                                )
                                .into_bytes();
                                r.extend_from_slice(&data);
                                r
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                            }
                        }
                        _ => {
                            b"HTTP/1.1 405 Method Not Allowed\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_vec()
                        }
                    };
                    let _ = sock.write_all(&resp).await;
                });
            }
        });

        let transport = S3Transport::new(
            &format!("http://{addr}"),
            "us-east-1".into(),
            "my-bucket".into(),
            "mailx-sync".into(),
            "ak".into(),
            SecretValue::new("sk".into()),
            true,
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        assert!(!transport.probe().await.unwrap().exists);
        let put = transport
            .put_document(b"{\"ok\":true}".to_vec(), PutCondition::CreateNew)
            .await
            .unwrap();
        assert_eq!(put.etag.as_deref(), Some("\"s3-etag-1\""));
        assert!(*saw_sigv4.lock().unwrap());

        let doc = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc.bytes, b"{\"ok\":true}");

        transport
            .put_blob("blob1", b"encrypted-img".to_vec())
            .await
            .unwrap();
        assert_eq!(
            transport.get_blob("blob1").await.unwrap().as_deref(),
            Some(b"encrypted-img".as_slice())
        );
    }

    #[test]
    fn s3_defaults_region_and_auto_path_style_rules() {
        // Empty region defaults to us-east-1.
        let r2 = S3Transport::new(
            "https://acct123.r2.cloudflarestorage.com",
            String::new(),
            "mailx-vault".into(),
            String::new(),
            "ak".into(),
            SecretValue::new("sk".into()),
            false,
            NetRoute::default(),
            false,
            None,
        )
        .unwrap();
        assert_eq!(r2.region, "us-east-1");
        let (r2_url, _, _) = r2.object_url("mailx/mailx-sync.v1.json").unwrap();
        // R2 must force path-style even when path_style=false to avoid TLS wildcard mismatch.
        assert_eq!(
            r2_url.as_str(),
            "https://acct123.r2.cloudflarestorage.com/mailx-vault/mailx/mailx-sync.v1.json"
        );

        // Dotted bucket forces path-style.
        let dotted = S3Transport::new(
            "https://s3.us-east-1.amazonaws.com",
            "us-east-1".into(),
            "my.dotted.bucket".into(),
            String::new(),
            "ak".into(),
            SecretValue::new("sk".into()),
            false,
            NetRoute::default(),
            false,
            None,
        )
        .unwrap();
        let (dot_url, _, _) = dotted.object_url("mailx/mailx-sync.v1.json").unwrap();
        assert_eq!(
            dot_url.as_str(),
            "https://s3.us-east-1.amazonaws.com/my.dotted.bucket/mailx/mailx-sync.v1.json"
        );

        // Bucket-prefixed endpoint must not double-prepend bucket.
        let pre = S3Transport::new(
            "https://my-bucket.oss-cn-hangzhou.aliyuncs.com",
            "cn-hangzhou".into(),
            "my-bucket".into(),
            String::new(),
            "ak".into(),
            SecretValue::new("sk".into()),
            false,
            NetRoute::default(),
            false,
            None,
        )
        .unwrap();
        let (pre_url, _, _) = pre.object_url("mailx/mailx-sync.v1.json").unwrap();
        assert_eq!(
            pre_url.as_str(),
            "https://my-bucket.oss-cn-hangzhou.aliyuncs.com/mailx/mailx-sync.v1.json"
        );
    }

    #[tokio::test]
    async fn s3_distinguishes_no_such_bucket_from_no_such_key() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let xml = if req.contains("/missing-bucket/") {
                        "<Error><Code>NoSuchBucket</Code></Error>"
                    } else {
                        "<Error><Code>NoSuchKey</Code></Error>"
                    };
                    let resp = format!(
                        "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{xml}",
                        xml.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let missing_bucket = S3Transport::new(
            &format!("http://{addr}"),
            String::new(),
            "missing-bucket".into(),
            String::new(),
            "ak".into(),
            SecretValue::new("sk".into()),
            true,
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        assert_eq!(
            missing_bucket.test_access().await.unwrap_err(),
            SyncTransportError::NotFound
        );
        assert_eq!(
            missing_bucket.fetch_document().await.unwrap_err(),
            SyncTransportError::NotFound
        );

        let existing_bucket = S3Transport::new(
            &format!("http://{addr}"),
            String::new(),
            "existing-bucket".into(),
            String::new(),
            "ak".into(),
            SecretValue::new("sk".into()),
            true,
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();
        existing_bucket.test_access().await.unwrap();
        assert!(existing_bucket.fetch_document().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn s3_handles_416_probe_409_404_conflicts_missing_put_etag_and_503_slowdown() {
        #[derive(Default)]
        struct MockS3 {
            put_mode: &'static str,
        }
        let state = Arc::new(Mutex::new(MockS3 {
            put_mode: "no-etag",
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
                    let mode = state.lock().unwrap().put_mode;
                    let resp = match method {
                        "GET" => "HTTP/1.1 416 Range Not Satisfiable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned(),
                        "HEAD" => "HTTP/1.1 200 OK\r\nETag: \"backfilled-etag\"\r\nLast-Modified: Wed, 01 Jan 2027 00:00:00 GMT\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned(),
                        "PUT" => match mode {
                            "no-etag" => "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned(),
                            "409" => {
                                let xml = "<Error><Code>ConditionalRequestConflict</Code></Error>";
                                format!("HTTP/1.1 409 Conflict\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{xml}", xml.len())
                            }
                            "404-nosuchkey" => {
                                let xml = "<Error><Code>NoSuchKey</Code></Error>";
                                format!("HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{xml}", xml.len())
                            }
                            "503-slowdown" => {
                                let xml = "<Error><Code>SlowDown</Code></Error>";
                                format!("HTTP/1.1 503 Service Unavailable\r\nRetry-After: 35\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{xml}", xml.len())
                            }
                            _ => "HTTP/1.1 200 OK\r\nETag: \"ok\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned(),
                        },
                        _ => "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned(),
                    };
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let transport = S3Transport::new(
            &format!("http://{addr}"),
            "us-east-1".into(),
            "vault-bucket".into(),
            "mailx".into(),
            "ak".into(),
            SecretValue::new("sk".into()),
            true,
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        // 1. 416 Range Not Satisfiable on 0-byte object counts as reachable.
        transport.test_access().await.unwrap();

        // 2. PUT 200 without ETag leaves etag=None (avoiding post-PUT probe race against foreign writes).
        let put = transport
            .put_document(br#"{"v":1}"#.to_vec(), PutCondition::Unconditional)
            .await
            .unwrap();
        assert!(put.etag.is_none());

        // 3. PUT 409 ConditionalRequestConflict -> Conflict.
        state.lock().unwrap().put_mode = "409";
        assert_eq!(
            transport
                .put_document(br#"{"v":2}"#.to_vec(), PutCondition::IfMatch("\"v1\""))
                .await
                .unwrap_err(),
            SyncTransportError::Conflict
        );

        // 4. PUT 404 NoSuchKey on IfMatch -> Conflict.
        state.lock().unwrap().put_mode = "404-nosuchkey";
        assert_eq!(
            transport
                .put_document(br#"{"v":2}"#.to_vec(), PutCondition::IfMatch("\"v1\""))
                .await
                .unwrap_err(),
            SyncTransportError::Conflict
        );

        // 5. PUT 503 SlowDown -> RateLimited.
        state.lock().unwrap().put_mode = "503-slowdown";
        assert_eq!(
            transport
                .put_document(br#"{"v":2}"#.to_vec(), PutCondition::Unconditional)
                .await
                .unwrap_err(),
            SyncTransportError::RateLimited {
                retry_after_secs: Some(35)
            }
        );
    }
}
