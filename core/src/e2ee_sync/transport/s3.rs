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
use url::Url;

use crate::net::{CertificatePin, NetRoute};
use crate::secrets::SecretValue;

use super::http::{self, DEFAULT_TIMEOUT, MAX_SYNC_RESPONSE_BYTES, SyncHttpRequest};
use super::{
    BoxFuture, PutOutcome, RemoteDocument, RemoteProbe, SyncTransport, SyncTransportError,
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
            "auto".to_owned()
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
        if self.path_style {
            let base_path = url.path().trim_end_matches('/');
            let canonical_uri = format!("{base_path}/{}/{encoded_key}", self.bucket);
            url.set_path(&canonical_uri);
        } else {
            let host = url
                .host_str()
                .ok_or(SyncTransportError::InvalidConfig)?
                .to_owned();
            let vhost = format!("{}.{host}", self.bucket);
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
        http::send(SyncHttpRequest {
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

impl SyncTransport for S3Transport {
    fn supports_external_blobs(&self) -> bool {
        true
    }

    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>> {
        Box::pin(async move {
            let reply = self
                .send_object(Method::HEAD, &self.document_key(), Vec::new(), None)
                .await?;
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
            let mut extra = vec![(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            )];
            let had_if_match = if let Some(etag) = expected_etag
                && !etag.trim().is_empty()
                && let Ok(val) = HeaderValue::from_str(etag.trim())
            {
                extra.push((header::IF_MATCH, val));
                true
            } else {
                false
            };

            let reply = self
                .send_object(
                    Method::PUT,
                    &self.document_key(),
                    extra,
                    Some(bytes.clone()),
                )
                .await?;
            let reply = if had_if_match && matches!(reply.status, 400 | 501) {
                // Graceful fallback for older S3-compatible services lacking If-Match.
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

            match reply.status {
                200..=299 => Ok(PutOutcome {
                    etag: reply
                        .headers
                        .get(header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.trim().to_owned()),
                    updated_at: None,
                    created_gist_id: None,
                }),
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
            let reply = self
                .send_object(Method::GET, &self.blob_key(blob_id), Vec::new(), None)
                .await?;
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
                            b"HTTP/1.1 200 OK\r\nETag: \"s3-etag-1\"\r\nContent-Length: 0\r\n\r\n"
                                .to_vec()
                        }
                        "HEAD" => {
                            if store.lock().unwrap().contains_key(&path) {
                                b"HTTP/1.1 200 OK\r\nETag: \"s3-etag-1\"\r\nContent-Length: 0\r\n\r\n"
                                    .to_vec()
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec()
                            }
                        }
                        "GET" => {
                            if let Some(data) = store.lock().unwrap().get(&path).cloned() {
                                let mut r = format!(
                                    "HTTP/1.1 200 OK\r\nETag: \"s3-etag-1\"\r\nContent-Length: {}\r\n\r\n",
                                    data.len()
                                )
                                .into_bytes();
                                r.extend_from_slice(&data);
                                r
                            } else {
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec()
                            }
                        }
                        _ => {
                            b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n".to_vec()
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
            .put_document(b"{\"ok\":true}".to_vec(), None)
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
}
