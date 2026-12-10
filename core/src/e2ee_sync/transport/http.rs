//! Dedicated HTTP/1.1 client for E2EE sync backends.
//!
//! Runs strictly over the sync `NetRoute` (`core::net::connect`), never falls back
//! to direct when a proxy fails, supports explicit `CertificatePin` and
//! `allow_insecure_http` only for user-specified self-hosted endpoints (WebDAV/S3),
//! and never follows cross-host redirects.

use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::header::{self, HeaderName, HeaderValue};
use hyper::{HeaderMap, Method, Request};
use hyper_util::rt::TokioIo;
use url::{Host, Url};

use crate::net::{self, CertificatePin, NetError, NetRoute, TlsStack};

use super::SyncTransportError;

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_SYNC_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

pub struct SyncHttpRequest<'a> {
    pub method: Method,
    pub url: &'a Url,
    pub route: &'a NetRoute,
    pub allow_insecure_http: bool,
    pub certificate_pin: Option<CertificatePin>,
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
    pub max_response_bytes: usize,
}

#[derive(Debug)]
pub struct SyncHttpReply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub fn sensitive_header(value: &str) -> Option<HeaderValue> {
    let mut header_value = HeaderValue::from_str(value).ok()?;
    header_value.set_sensitive(true);
    Some(header_value)
}

fn map_net_error(err: NetError) -> SyncTransportError {
    match err {
        NetError::Proxy(_) => SyncTransportError::Proxy,
        NetError::Timeout => SyncTransportError::Timeout,
        NetError::Certificate(details) => SyncTransportError::Certificate(details),
        NetError::Tls(_) => SyncTransportError::Tls,
        NetError::Connect(_) => SyncTransportError::Network,
    }
}

struct ConnectionGuard(tokio::task::JoinHandle<()>);
impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub async fn send(req: SyncHttpRequest<'_>) -> Result<SyncHttpReply, SyncTransportError> {
    let timeout = req.timeout;
    tokio::time::timeout(timeout, send_inner(req))
        .await
        .map_err(|_| SyncTransportError::Timeout)?
}

async fn send_inner(req: SyncHttpRequest<'_>) -> Result<SyncHttpReply, SyncTransportError> {
    let tls = match req.url.scheme() {
        "https" => true,
        "http" if req.allow_insecure_http => false,
        "http" => return Err(SyncTransportError::Tls),
        _ => return Err(SyncTransportError::InvalidConfig),
    };
    let port = req
        .url
        .port_or_known_default()
        .ok_or(SyncTransportError::InvalidConfig)?;
    let (host, authority_host) = match req.url.host().ok_or(SyncTransportError::InvalidConfig)? {
        Host::Ipv6(addr) => (addr.to_string(), format!("[{addr}]")),
        other => (other.to_string(), other.to_string()),
    };
    let default_port = if tls { 443 } else { 80 };
    let authority = if port == default_port {
        authority_host
    } else {
        format!("{authority_host}:{port}")
    };
    let mut target = req.url.path().to_owned();
    if target.is_empty() {
        target.push('/');
    }
    if let Some(query) = req.url.query() {
        target.push('?');
        target.push_str(query);
    }

    let mut stream = net::connect(req.route, &host, port)
        .await
        .map_err(map_net_error)?;
    if tls {
        stream = net::upgrade_tls_on(stream, &host, TlsStack::Rustls, req.certificate_pin)
            .await
            .map_err(map_net_error)?;
    }

    let (mut sender, conn) = hyper::client::conn::http1::Builder::new()
        .max_buf_size(64 * 1024)
        .handshake(TokioIo::new(stream))
        .await
        .map_err(|_| SyncTransportError::Network)?;
    let _guard = ConnectionGuard(tokio::spawn(async move {
        let _ = conn.await;
    }));

    let mut builder = Request::builder()
        .method(req.method)
        .uri(target)
        .header(header::HOST, authority)
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::USER_AGENT, "MailX");
    let body_bytes = req.body.unwrap_or_default();
    if !body_bytes.is_empty() {
        builder = builder.header(header::CONTENT_LENGTH, body_bytes.len().to_string());
    }
    let mut hyper_req = builder
        .body(Full::new(Bytes::from(body_bytes)))
        .map_err(|_| SyncTransportError::InvalidConfig)?;
    for (name, val) in req.headers {
        hyper_req.headers_mut().insert(name, val);
    }

    let response = sender
        .send_request(hyper_req)
        .await
        .map_err(|_| SyncTransportError::Network)?;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let mut incoming = response.into_body();
    let mut body = Vec::new();
    while let Some(frame) = incoming.frame().await {
        let frame = frame.map_err(|_| SyncTransportError::Network)?;
        if let Some(chunk) = frame.data_ref() {
            if body.len().saturating_add(chunk.len()) > req.max_response_bytes {
                return Err(SyncTransportError::Unavailable);
            }
            body.extend_from_slice(chunk);
        }
    }
    Ok(SyncHttpReply {
        status,
        headers,
        body,
    })
}
