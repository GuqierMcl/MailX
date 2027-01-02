//! Dedicated HTTP/1.1 client for E2EE sync backends.
//!
//! Runs strictly over the sync `NetRoute` (`core::net::connect`), never falls back
//! to direct when a proxy fails, supports explicit `CertificatePin` and
//! `allow_insecure_http` only for user-specified self-hosted endpoints (WebDAV/S3),
//! reuses HTTP/1.1 keep-alive connections within a single transport instance,
//! and never follows cross-host redirects.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use bytes::Bytes;
use chrono::Utc;
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1::SendRequest;
use hyper::header::{self, HeaderName, HeaderValue};
use hyper::{HeaderMap, Method, Request};
use hyper_util::rt::TokioIo;
use url::{Host, Url};

use crate::net::{self, CertificatePin, NetError, NetRoute, TlsStack};

use super::SyncTransportError;

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_SYNC_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_GIT_PACK_RESPONSE_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_REDIRECT_HOPS: usize = 5;

const MAX_IDLE_CONNS_PER_ORIGIN: usize = 2;
const MAX_IDLE_CONN_AGE: Duration = Duration::from_secs(45);
const MIN_RATE_LIMIT_RETRY_SECS: u64 = 5;
const MAX_RATE_LIMIT_RETRY_SECS: u64 = 3600;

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

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PoolKey {
    scheme: String,
    host_lower: String,
    port: u16,
    pin_hex: Option<String>,
}

struct PooledConn {
    sender: SendRequest<Full<Bytes>>,
    driver: tokio::task::JoinHandle<()>,
    idle_since: Instant,
    route: NetRoute,
}

impl Drop for PooledConn {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

/// Per-transport-instance HTTP/1.1 keep-alive connection pool.
///
/// Connections are scoped strictly to a single transport instance (and thus a single
/// `NetRoute`), keyed by `(scheme, host, port, certificate_pin)`, and aborted cleanly
/// when the transport is dropped.
#[derive(Default)]
pub struct SyncHttpPool {
    idle: Mutex<HashMap<PoolKey, Vec<PooledConn>>>,
}

impl SyncHttpPool {
    pub fn new() -> Self {
        Self::default()
    }

    fn checkout(&self, key: &PoolKey, req_route: &NetRoute) -> Option<PooledConn> {
        let mut map = self.idle.lock().ok()?;
        let list = map.get_mut(key)?;
        let now = Instant::now();
        while let Some(conn) = list.pop() {
            if now.duration_since(conn.idle_since) <= MAX_IDLE_CONN_AGE
                && !conn.sender.is_closed()
                && conn.route.system_proxy == req_route.system_proxy
                && conn.route.image_proxy_dns == req_route.image_proxy_dns
                && net::same_proxy(conn.route.proxy.as_ref(), req_route.proxy.as_ref())
            {
                return Some(conn);
            }
            // Dropped here -> aborts driver task.
        }
        None
    }

    fn checkin(&self, key: PoolKey, mut conn: PooledConn) {
        if conn.sender.is_closed() {
            return;
        }
        conn.idle_since = Instant::now();
        if let Ok(mut map) = self.idle.lock() {
            let list = map.entry(key).or_default();
            if list.len() < MAX_IDLE_CONNS_PER_ORIGIN {
                list.push(conn);
            }
        }
    }

    pub async fn send(
        &self,
        req: SyncHttpRequest<'_>,
    ) -> Result<SyncHttpReply, SyncTransportError> {
        let timeout = req.timeout;
        tokio::time::timeout(timeout, send_inner(req, Some(self)))
            .await
            .map_err(|_| SyncTransportError::Timeout)?
    }

    /// Follows up to `MAX_REDIRECT_HOPS` same-origin redirects (301/302/307/308),
    /// reusing keep-alive connections within this pool. Cross-origin redirects are
    /// returned to the caller as-is.
    pub async fn send_following_same_origin(
        &self,
        req: SyncHttpRequest<'_>,
    ) -> Result<(SyncHttpReply, Url), SyncTransportError> {
        send_following_same_origin_inner(req, Some(self)).await
    }
}

pub fn sensitive_header(value: &str) -> Option<HeaderValue> {
    let mut header_value = HeaderValue::from_str(value).ok()?;
    header_value.set_sensitive(true);
    Some(header_value)
}

pub fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

pub fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && a.host_str().map(str::to_ascii_lowercase) == b.host_str().map(str::to_ascii_lowercase)
        && a.port_or_known_default() == b.port_or_known_default()
}

pub fn resolve_redirect_url(current: &Url, headers: &HeaderMap) -> Option<Url> {
    let loc = headers.get(header::LOCATION)?.to_str().ok()?.trim();
    if loc.is_empty() {
        return None;
    }
    current.join(loc).ok()
}

pub fn strip_auth_headers(headers: &[(HeaderName, HeaderValue)]) -> Vec<(HeaderName, HeaderValue)> {
    headers
        .iter()
        .filter(|(name, _)| *name != header::AUTHORIZATION && *name != header::COOKIE)
        .cloned()
        .collect()
}

fn parse_retry_after_secs(headers: &HeaderMap) -> Option<u64> {
    let now_epoch = Utc::now().timestamp();
    if let Some(raw) = headers
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(secs) = raw.parse::<u64>() {
            return Some(secs.clamp(MIN_RATE_LIMIT_RETRY_SECS, MAX_RATE_LIMIT_RETRY_SECS));
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(raw) {
            let delta = dt.timestamp().saturating_sub(now_epoch).max(0) as u64;
            return Some(delta.clamp(MIN_RATE_LIMIT_RETRY_SECS, MAX_RATE_LIMIT_RETRY_SECS));
        }
    }
    for name in ["x-ratelimit-reset", "ratelimit-reset"] {
        if let Some(raw) = headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            && let Ok(reset_epoch) = raw.parse::<i64>()
        {
            // Distinguish Unix epoch timestamps from relative delta seconds.
            let delta = if reset_epoch > 1_000_000_000 {
                reset_epoch.saturating_sub(now_epoch).max(0) as u64
            } else {
                reset_epoch.max(0) as u64
            };
            return Some(delta.clamp(MIN_RATE_LIMIT_RETRY_SECS, MAX_RATE_LIMIT_RETRY_SECS));
        }
    }
    None
}

/// Detects rate-limit responses across WebDAV, S3, GitHub, Gitee, Gitea, GitLab, and CNB.
///
/// Returns `Some(retry_after_secs)` when the response is a rate limit, or `None` otherwise.
/// Never classifies `401 Unauthorized` or generic `403 Forbidden` (without rate-limit signals)
/// as rate-limited so credential failures and GitLab `403 insufficient_scope` fallback stay intact.
pub fn detect_rate_limit(status: u16, headers: &HeaderMap, body: &[u8]) -> Option<Option<u64>> {
    if status == 401 || !(400..=599).contains(&status) {
        return None;
    }
    let body_prefix = &body[..body.len().min(4096)];
    let lower_body = String::from_utf8_lossy(body_prefix).to_ascii_lowercase();
    let has_retry_after = headers.contains_key(header::RETRY_AFTER);
    let remaining_zero = ["x-ratelimit-remaining", "ratelimit-remaining"]
        .iter()
        .any(|name| {
            headers
                .get(*name)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                == Some("0")
        });

    let is_rate_limited = match status {
        429 => true,
        503 => {
            has_retry_after
                || (lower_body.contains("<code")
                    && (lower_body.contains("slowdown")
                        || lower_body.contains("requestlimitexceeded")))
        }
        403 => {
            remaining_zero
                || has_retry_after
                || lower_body.contains("rate limit")
                || lower_body.contains("too many requests")
        }
        _ => false,
    };

    if is_rate_limited {
        Some(parse_retry_after_secs(headers))
    } else {
        None
    }
}

/// Convenience helper for transport status switches.
pub fn rate_limit_error(reply: &SyncHttpReply) -> Option<SyncTransportError> {
    detect_rate_limit(reply.status, &reply.headers, &reply.body)
        .map(|retry_after_secs| SyncTransportError::RateLimited { retry_after_secs })
}

async fn send_following_same_origin_inner(
    req: SyncHttpRequest<'_>,
    pool: Option<&SyncHttpPool>,
) -> Result<(SyncHttpReply, Url), SyncTransportError> {
    let mut current_url = req.url.clone();
    for _ in 0..=MAX_REDIRECT_HOPS {
        let single = SyncHttpRequest {
            method: req.method.clone(),
            url: &current_url,
            route: req.route,
            allow_insecure_http: req.allow_insecure_http,
            certificate_pin: req.certificate_pin.clone(),
            headers: req.headers.clone(),
            body: req.body.clone(),
            timeout: req.timeout,
            max_response_bytes: req.max_response_bytes,
        };
        let reply = match pool {
            Some(p) => p.send(single).await?,
            None => send(single).await?,
        };
        if matches!(reply.status, 301 | 302 | 307 | 308)
            && let Some(next_url) = resolve_redirect_url(&current_url, &reply.headers)
        {
            if same_origin(&current_url, &next_url) {
                current_url = next_url;
                continue;
            }
            return Ok((reply, current_url));
        }
        return Ok((reply, current_url));
    }
    Err(SyncTransportError::RedirectBlocked)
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

fn method_needs_explicit_content_length(method: &Method) -> bool {
    matches!(method.as_str(), "PUT" | "POST" | "PATCH" | "MKCOL")
}

fn is_idempotent_stale_conn_retryable(method: &Method) -> bool {
    matches!(
        method.as_str(),
        "GET" | "HEAD" | "PROPFIND" | "MKCOL" | "PUT"
    )
}

fn response_allows_keep_alive(headers: &HeaderMap) -> bool {
    !headers.get_all(header::CONNECTION).iter().any(|val| {
        val.to_str().is_ok_and(|s| {
            s.split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("close"))
        })
    })
}

fn build_hyper_request(
    method: &Method,
    target: &str,
    authority: &str,
    caller_headers: &[(HeaderName, HeaderValue)],
    body_bytes: &[u8],
) -> Result<Request<Full<Bytes>>, SyncTransportError> {
    let mut hyper_req = Request::builder()
        .method(method.clone())
        .uri(target)
        .header(header::HOST, authority)
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::USER_AGENT, "MailX")
        .body(Full::new(Bytes::copy_from_slice(body_bytes)))
        .map_err(|_| SyncTransportError::InvalidConfig)?;

    for (name, val) in caller_headers {
        hyper_req.headers_mut().insert(name.clone(), val.clone());
    }
    if !hyper_req.headers().contains_key(header::CONTENT_LENGTH)
        && (!body_bytes.is_empty() || method_needs_explicit_content_length(method))
    {
        let len_val = HeaderValue::from_str(&body_bytes.len().to_string())
            .map_err(|_| SyncTransportError::InvalidConfig)?;
        hyper_req
            .headers_mut()
            .insert(header::CONTENT_LENGTH, len_val);
    }
    Ok(hyper_req)
}

async fn dial_http1(
    route: &NetRoute,
    host: &str,
    port: u16,
    tls: bool,
    certificate_pin: Option<CertificatePin>,
) -> Result<PooledConn, SyncTransportError> {
    let mut stream = net::connect(route, host, port)
        .await
        .map_err(map_net_error)?;
    if tls {
        stream = net::upgrade_tls_on(stream, host, TlsStack::Rustls, certificate_pin)
            .await
            .map_err(map_net_error)?;
    }

    let (sender, conn) = hyper::client::conn::http1::Builder::new()
        .max_buf_size(64 * 1024)
        .handshake(TokioIo::new(stream))
        .await
        .map_err(|_| SyncTransportError::Network)?;
    let driver = tokio::spawn(async move {
        let _ = conn.await;
    });
    Ok(PooledConn {
        sender,
        driver,
        idle_since: Instant::now(),
        route: route.clone(),
    })
}

pub async fn send(req: SyncHttpRequest<'_>) -> Result<SyncHttpReply, SyncTransportError> {
    let timeout = req.timeout;
    tokio::time::timeout(timeout, send_inner(req, None))
        .await
        .map_err(|_| SyncTransportError::Timeout)?
}

async fn send_inner(
    req: SyncHttpRequest<'_>,
    pool: Option<&SyncHttpPool>,
) -> Result<SyncHttpReply, SyncTransportError> {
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

    let pool_key = PoolKey {
        scheme: req.url.scheme().to_ascii_lowercase(),
        host_lower: host.to_ascii_lowercase(),
        port,
        pin_hex: req.certificate_pin.as_ref().map(CertificatePin::to_hex),
    };

    let body_bytes = req.body.unwrap_or_default();
    let hyper_req =
        build_hyper_request(&req.method, &target, &authority, &req.headers, &body_bytes)?;

    let (mut conn, reused) = match pool.and_then(|p| p.checkout(&pool_key, req.route)) {
        Some(c) => (c, true),
        None => (
            dial_http1(req.route, &host, port, tls, req.certificate_pin.clone()).await?,
            false,
        ),
    };

    let response = if reused {
        // Yield once so Hyper's background HTTP/1.1 connection driver task can poll
        // any already-queued server FIN/EOF before we attempt to write request bytes.
        tokio::task::yield_now().await;
        if conn.sender.ready().await.is_err() {
            // Idle socket closed before any request bytes were written: safe to redial for any method.
            drop(conn);
            conn = dial_http1(req.route, &host, port, tls, req.certificate_pin.clone()).await?;
            conn.sender
                .send_request(hyper_req)
                .await
                .map_err(|_| SyncTransportError::Network)?
        } else {
            match conn.sender.try_send_request(hyper_req).await {
                Ok(resp) => resp,
                Err(try_err) => {
                    if let Some(unsent_req) = try_err.message() {
                        // Hyper guarantees zero bytes left the client: safe to redial for any method.
                        let retry_req = unsent_req.clone();
                        drop(conn);
                        conn = dial_http1(req.route, &host, port, tls, req.certificate_pin.clone())
                            .await?;
                        conn.sender
                            .send_request(retry_req)
                            .await
                            .map_err(|_| SyncTransportError::Network)?
                    } else if is_idempotent_stale_conn_retryable(&req.method) {
                        // Stale keep-alive dropped mid-request: retry only RFC-idempotent verbs
                        // (GET/HEAD/PROPFIND/MKCOL/PUT); never retry mid-flight POST/PATCH.
                        drop(conn);
                        conn = dial_http1(req.route, &host, port, tls, req.certificate_pin.clone())
                            .await?;
                        let retry_req = build_hyper_request(
                            &req.method,
                            &target,
                            &authority,
                            &req.headers,
                            &body_bytes,
                        )?;
                        conn.sender
                            .send_request(retry_req)
                            .await
                            .map_err(|_| SyncTransportError::Network)?
                    } else {
                        return Err(SyncTransportError::Network);
                    }
                }
            }
        }
    } else {
        conn.sender
            .send_request(hyper_req)
            .await
            .map_err(|_| SyncTransportError::Network)?
    };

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

    if let Some(p) = pool
        && response_allows_keep_alive(&headers)
    {
        p.checkin(pool_key, conn);
    }

    Ok(SyncHttpReply {
        status,
        headers,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn detect_rate_limit_distinguishes_limits_from_auth_failures() {
        let mut h = HeaderMap::new();
        // Plain 401/403 must never be treated as rate-limited.
        assert_eq!(detect_rate_limit(401, &h, b"Unauthorized"), None);
        assert_eq!(
            detect_rate_limit(403, &h, br#"{"error":"insufficient_scope"}"#),
            None
        );

        // 401 even with Retry-After stays AuthFailed.
        h.insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        assert_eq!(detect_rate_limit(401, &h, b"Unauthorized"), None);

        // 429 with Retry-After delta seconds.
        assert_eq!(detect_rate_limit(429, &h, b""), Some(Some(60)));

        // 403 with X-RateLimit-Remaining: 0 and future epoch reset.
        let mut gh = HeaderMap::new();
        gh.insert(
            HeaderName::from_static("x-ratelimit-remaining"),
            HeaderValue::from_static("0"),
        );
        let reset = Utc::now().timestamp() + 180;
        gh.insert(
            HeaderName::from_static("x-ratelimit-reset"),
            HeaderValue::from_str(&reset.to_string()).unwrap(),
        );
        let wait = detect_rate_limit(403, &gh, br#"{"message":"API rate limit exceeded"}"#)
            .unwrap()
            .unwrap();
        assert!((170..=185).contains(&wait), "unexpected wait={wait}");

        // 503 S3 SlowDown XML.
        let empty = HeaderMap::new();
        assert_eq!(
            detect_rate_limit(
                503,
                &empty,
                b"<Error><Code>SlowDown</Code><Message>Reduce request rate</Message></Error>"
            ),
            Some(None)
        );
        assert_eq!(detect_rate_limit(503, &empty, b"Service Unavailable"), None);
    }

    #[tokio::test]
    async fn pool_reuses_keep_alive_and_sends_zero_content_length_on_empty_mkcol() {
        let accepts = Arc::new(AtomicUsize::new(0));
        let saw_cl_zero = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts_bg = accepts.clone();
        let cl_bg = saw_cl_zero.clone();

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                accepts_bg.fetch_add(1, Ordering::SeqCst);
                let cl_bg = cl_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16 * 1024];
                    loop {
                        let n = match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        let text = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                        if text.starts_with("mkcol ") && text.contains("content-length: 0") {
                            cl_bg.fetch_add(1, Ordering::SeqCst);
                        }
                        let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
                        if sock.write_all(resp).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });

        let pool = SyncHttpPool::new();
        let url = Url::parse(&format!("http://{addr}/dav/mailx/")).unwrap();
        let route = NetRoute::default();

        for method in [
            Method::from_bytes(b"MKCOL").unwrap(),
            Method::GET,
            Method::HEAD,
        ] {
            let reply = pool
                .send(SyncHttpRequest {
                    method,
                    url: &url,
                    route: &route,
                    allow_insecure_http: true,
                    certificate_pin: None,
                    headers: Vec::new(),
                    body: None,
                    timeout: DEFAULT_TIMEOUT,
                    max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
                })
                .await
                .unwrap();
            assert_eq!(reply.status, 200);
        }

        assert_eq!(
            accepts.load(Ordering::SeqCst),
            1,
            "all 3 sequential requests must reuse 1 keep-alive connection"
        );
        assert_eq!(saw_cl_zero.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn pool_redials_closed_idle_socket_for_get_without_retrying_midflight_post() {
        let accepts = Arc::new(AtomicUsize::new(0));
        let post_count = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts_bg = accepts.clone();
        let post_bg = post_count.clone();

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let conn_idx = accepts_bg.fetch_add(1, Ordering::SeqCst);
                let post_bg = post_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16 * 1024];
                    if conn_idx == 0 {
                        // First request succeeds, then server drops socket while idle.
                        let _ = sock.read(&mut buf).await;
                        let _ = sock
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n1!")
                            .await;
                        // Give client a moment to check socket back in, then close.
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        drop(sock);
                    } else if conn_idx == 1 {
                        // Second conn: handle retry GET, then on a subsequent POST read bytes & drop mid-flight!
                        let n1 = sock.read(&mut buf).await.unwrap_or(0);
                        if n1 > 0 {
                            let _ = sock
                                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n2!")
                                .await;
                        }
                        let n2 = sock.read(&mut buf).await.unwrap_or(0);
                        if n2 > 0 {
                            post_bg.fetch_add(1, Ordering::SeqCst);
                            drop(sock);
                        }
                    } else {
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        if n > 0 && buf[..n].starts_with(b"POST ") {
                            post_bg.fetch_add(1, Ordering::SeqCst);
                        }
                        let _ = sock
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n3!")
                            .await;
                    }
                });
            }
        });

        let pool = SyncHttpPool::new();
        let url = Url::parse(&format!("http://{addr}/item")).unwrap();
        let route = NetRoute::default();

        let r1 = pool
            .send(SyncHttpRequest {
                method: Method::GET,
                url: &url,
                route: &route,
                allow_insecure_http: true,
                certificate_pin: None,
                headers: Vec::new(),
                body: None,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await
            .unwrap();
        assert_eq!(r1.body, b"1!");

        // Wait for server to close idle conn 0.
        tokio::time::sleep(Duration::from_millis(50)).await;

        // GET transparently reconnects onto conn 1.
        let r2 = pool
            .send(SyncHttpRequest {
                method: Method::GET,
                url: &url,
                route: &route,
                allow_insecure_http: true,
                certificate_pin: None,
                headers: Vec::new(),
                body: None,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await
            .unwrap();
        assert_eq!(r2.body, b"2!");

        // POST sent on conn 1 is dropped mid-flight after server received it -> MUST NOT retry!
        let post_err = pool
            .send(SyncHttpRequest {
                method: Method::POST,
                url: &url,
                route: &route,
                allow_insecure_http: true,
                certificate_pin: None,
                headers: Vec::new(),
                body: Some(b"create-once".to_vec()),
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await
            .unwrap_err();
        assert_eq!(post_err, SyncTransportError::Network);
        assert_eq!(
            post_count.load(Ordering::SeqCst),
            1,
            "mid-flight POST must never be retried automatically"
        );
    }

    #[tokio::test]
    async fn pool_redials_immediately_closed_keep_alive_socket_for_put_and_mkcol() {
        let accepts = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts_bg = accepts.clone();

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                accepts_bg.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    // Intentionally respond WITHOUT `Connection: close` and immediately close
                    // the socket (0ms delay), reproducing the server keep-alive FIN race.
                    let mut buf = vec![0u8; 16 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let method = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().next())
                        .unwrap_or("");
                    let resp: &[u8] = match method {
                        "GET" => b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
                        "MKCOL" | "PUT" => b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n",
                        _ => b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n",
                    };
                    let _ = sock.write_all(resp).await;
                });
            }
        });

        let pool = SyncHttpPool::new();
        let url = Url::parse(&format!("http://{addr}/dav/mailx/sync.json")).unwrap();
        let route = NetRoute::default();

        // Repeat multiple rapid GET -> MKCOL -> PUT cycles with zero sleep between calls.
        for _ in 0..5 {
            let g = pool
                .send(SyncHttpRequest {
                    method: Method::GET,
                    url: &url,
                    route: &route,
                    allow_insecure_http: true,
                    certificate_pin: None,
                    headers: Vec::new(),
                    body: None,
                    timeout: DEFAULT_TIMEOUT,
                    max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
                })
                .await
                .unwrap();
            assert_eq!(g.status, 200);

            let m = pool
                .send(SyncHttpRequest {
                    method: Method::from_bytes(b"MKCOL").unwrap(),
                    url: &url,
                    route: &route,
                    allow_insecure_http: true,
                    certificate_pin: None,
                    headers: Vec::new(),
                    body: None,
                    timeout: DEFAULT_TIMEOUT,
                    max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
                })
                .await
                .unwrap();
            assert_eq!(m.status, 201);

            let p = pool
                .send(SyncHttpRequest {
                    method: Method::PUT,
                    url: &url,
                    route: &route,
                    allow_insecure_http: true,
                    certificate_pin: None,
                    headers: Vec::new(),
                    body: Some(b"{\"v\":1}".to_vec()),
                    timeout: DEFAULT_TIMEOUT,
                    max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
                })
                .await
                .unwrap();
            assert_eq!(p.status, 201);
        }
        assert!(accepts.load(Ordering::SeqCst) >= 15);
    }
}
