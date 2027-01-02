//! Credential-free, anti-SSRF, anti-DNS-rebinding RFC 8058 One-Click POST transport.
//!
//! Deliberately does NOT use `core/src/net/http.rs`. Reuses the unconditional
//! public-network validation and pinned-address connector from `net::images::transport`,
//! enforces `https://` on default port `443` only, disables TLS session resumption,
//! never applies account `trustedCertificate` pins, never follows `301`/`302`/`303`,
//! revalidates every `307`/`308` hop from scratch, and discards response bodies after
//! reading at most 4 KiB.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Request, Version, header};
use hyper_util::rt::{TokioExecutor, TokioIo};
use url::Url;

use super::images::transport::{connect_target, local_hostname, network_error, target_with_policy};
use super::images::{ImageFetchError, public_ip};
use super::{BoxedStream, NetRoute};

/// Exact RFC 8058 §3.1 POST body (26 bytes).
pub(crate) const ONE_CLICK_BODY: &[u8] = b"List-Unsubscribe=One-Click";
/// Maximum total duration across all hops for a single One-Click unsubscribe attempt.
const TOTAL_TIMEOUT: Duration = Duration::from_secs(15);
/// Maximum response bytes drained and discarded per hop.
const MAX_DISCARD_RESPONSE_BYTES: usize = 4096;
/// Maximum `307`/`308` redirect hops followed.
const MAX_REDIRECTS: usize = 2;
/// Maximum characters allowed in a target unsubscribe URL.
const MAX_URL_CHARS: usize = 2048;
/// Maximum bytes allowed in a target unsubscribe URL.
const MAX_URL_BYTES: usize = 8192;

static UNSUBSCRIBE_REQUESTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransportOutcome {
    /// Endpoint returned HTTP `2xx`.
    Completed { status: u16 },
    /// Endpoint answered `301`/`302`/`303` (which would downgrade POST to GET);
    /// do not follow automatically and prompt the user to open in a browser.
    RequiresBrowserFallback { status: u16 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnsubscribeTransportError {
    TargetBlocked,
    Dns,
    Connect,
    Proxy,
    Tls,
    HttpStatus(u16),
    TooManyRedirects,
    Timeout,
}

impl From<ImageFetchError> for UnsubscribeTransportError {
    fn from(error: ImageFetchError) -> Self {
        match error {
            ImageFetchError::TargetBlocked | ImageFetchError::ProxyPolicyRequired => {
                Self::TargetBlocked
            }
            ImageFetchError::Dns => Self::Dns,
            ImageFetchError::Connect | ImageFetchError::Cancelled => Self::Connect,
            ImageFetchError::Proxy => Self::Proxy,
            ImageFetchError::Tls => Self::Tls,
            ImageFetchError::Timeout => Self::Timeout,
            ImageFetchError::HttpStatus
            | ImageFetchError::NotFound
            | ImageFetchError::UnsupportedType
            | ImageFetchError::InvalidImage
            | ImageFetchError::TooLarge => Self::Connect,
        }
    }
}

struct ConnectionTask(tokio::task::JoinHandle<()>);
impl ConnectionTask {
    fn spawn(
        connection: impl std::future::Future<Output = hyper::Result<()>> + Send + 'static,
    ) -> Self {
        Self(tokio::spawn(async move {
            let _ = connection.await;
        }))
    }
}

impl Drop for ConnectionTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Validates that `value` is a strictly `https://` default-port (`443`) URL
/// without credentials, control bytes, local hostnames, or non-public IP literals.
/// Independent of `OutboundPolicy`.
pub(crate) fn checked_unsubscribe_url(value: &str) -> Result<Url, UnsubscribeTransportError> {
    if value.len() > MAX_URL_BYTES
        || value.chars().count() > MAX_URL_CHARS
        || value.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(UnsubscribeTransportError::TargetBlocked);
    }
    let mut url = Url::parse(value).map_err(|_| UnsubscribeTransportError::TargetBlocked)?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        // `Url::parse` normalizes explicit `:443` on `https://` to `None`.
        || url.port().is_some()
    {
        return Err(UnsubscribeTransportError::TargetBlocked);
    }
    url.set_fragment(None);
    let host = url
        .host_str()
        .ok_or(UnsubscribeTransportError::TargetBlocked)?
        .trim_matches(['[', ']']);
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !public_ip(ip) {
            return Err(UnsubscribeTransportError::TargetBlocked);
        }
    } else if local_hostname(host) {
        return Err(UnsubscribeTransportError::TargetBlocked);
    }
    Ok(url)
}

/// Sends an RFC 8058 One-Click `POST` following `route` with strict OS-root TLS,
/// disabled session resumption, zero cookies/credentials, and unconditional SSRF guards.
pub(crate) async fn post_one_click(
    route: &NetRoute,
    raw_url: &str,
) -> Result<TransportOutcome, UnsubscribeTransportError> {
    let policy = super::outbound_policy();
    post_one_click_with_policy(route, raw_url, &policy).await
}

async fn post_one_click_with_policy(
    route: &NetRoute,
    raw_url: &str,
    policy: &super::OutboundPolicy,
) -> Result<TransportOutcome, UnsubscribeTransportError> {
    let base_tls =
        super::tls_config().map_err(|e| UnsubscribeTransportError::from(network_error(e)))?;
    tokio::time::timeout(TOTAL_TIMEOUT, async {
        let _permit = UNSUBSCRIBE_REQUESTS
            .acquire()
            .await
            .map_err(|_| UnsubscribeTransportError::Connect)?;
        let mut url = checked_unsubscribe_url(raw_url)?;
        for redirects in 0..=MAX_REDIRECTS {
            let checked = target_with_policy(route, &url, false, policy).await?;
            let stream = connect_target(route, &url, checked).await?;
            let (stream, version) = unsubscribe_tls(stream, &url, base_tls.clone()).await?;
            match exchange(stream, &url, version).await? {
                ExchangeReply::Outcome(outcome) => return Ok(outcome),
                ExchangeReply::Redirect(next) if redirects < MAX_REDIRECTS => url = next,
                ExchangeReply::Redirect(_) => {
                    return Err(UnsubscribeTransportError::TooManyRedirects);
                }
            }
        }
        Err(UnsubscribeTransportError::TooManyRedirects)
    })
    .await
    .map_err(|_| UnsubscribeTransportError::Timeout)?
}

async fn unsubscribe_tls(
    stream: BoxedStream,
    url: &Url,
    mut config: Arc<rustls::ClientConfig>,
) -> Result<(BoxedStream, Version), UnsubscribeTransportError> {
    let tls_config = Arc::make_mut(&mut config);
    tls_config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    tls_config.resumption = rustls::client::Resumption::disabled();
    let host = url
        .host_str()
        .ok_or(UnsubscribeTransportError::TargetBlocked)?
        .trim_matches(['[', ']']);
    let tls = super::tls_handshake(stream, host, config)
        .await
        .map_err(network_error)?;
    let version = match tls.get_ref().1.alpn_protocol() {
        Some(b"h2") => Version::HTTP_2,
        _ => Version::HTTP_11,
    };
    Ok((Box::new(tls), version))
}

enum ExchangeReply {
    Outcome(TransportOutcome),
    Redirect(Url),
}

async fn exchange(
    stream: BoxedStream,
    url: &Url,
    version: Version,
) -> Result<ExchangeReply, UnsubscribeTransportError> {
    let request = Request::builder()
        .method("POST")
        .version(version)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    let io = TokioIo::new(stream);
    let driver;
    let response = if version == Version::HTTP_2 {
        let request = request
            .uri(url.as_str())
            .body(Full::new(Bytes::from_static(ONE_CLICK_BODY)))
            .map_err(|_| UnsubscribeTransportError::TargetBlocked)?;
        let (mut sender, connection) =
            hyper::client::conn::http2::Builder::new(TokioExecutor::new())
                .max_header_list_size(32 * 1024)
                .handshake(io)
                .await
                .map_err(|_| UnsubscribeTransportError::Connect)?;
        driver = ConnectionTask::spawn(connection);
        sender.send_request(request).await
    } else {
        let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
        let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
        let request = request
            .uri(path)
            .header(header::HOST, authority)
            .header(header::CONTENT_LENGTH, ONE_CLICK_BODY.len())
            .header(header::CONNECTION, "close")
            .body(Full::new(Bytes::from_static(ONE_CLICK_BODY)))
            .map_err(|_| UnsubscribeTransportError::TargetBlocked)?;
        let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
            .max_headers(64)
            .max_buf_size(32 * 1024)
            .handshake(io)
            .await
            .map_err(|_| UnsubscribeTransportError::Connect)?;
        driver = ConnectionTask::spawn(connection);
        sender.send_request(request).await
    }
    .map_err(|_| UnsubscribeTransportError::Connect)?;

    let status = response.status().as_u16();
    // Drain at most 4 KiB and discard immediately — never retain or log remote body.
    let location = if matches!(status, 307 | 308) {
        response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    } else {
        None
    };

    let mut body = response.into_body();
    let mut drained = 0usize;
    while drained < MAX_DISCARD_RESPONSE_BYTES {
        match body.frame().await {
            Some(Ok(frame)) => {
                if let Ok(data) = frame.into_data() {
                    drained = drained.saturating_add(data.len());
                }
            }
            Some(Err(_)) | None => break,
        }
    }
    drop(body);
    drop(driver);

    match status {
        200..=299 => Ok(ExchangeReply::Outcome(TransportOutcome::Completed {
            status,
        })),
        301..=303 => Ok(ExchangeReply::Outcome(
            TransportOutcome::RequiresBrowserFallback { status },
        )),
        307 | 308 => {
            let loc = location.ok_or(UnsubscribeTransportError::TargetBlocked)?;
            let joined = url
                .join(&loc)
                .map_err(|_| UnsubscribeTransportError::TargetBlocked)?;
            let next = checked_unsubscribe_url(joined.as_str())?;
            Ok(ExchangeReply::Redirect(next))
        }
        other => Err(UnsubscribeTransportError::HttpStatus(other)),
    }
}

#[cfg(test)]
pub(crate) async fn post_one_click_with_tls(
    route: &NetRoute,
    raw_url: &str,
    base_tls: Arc<rustls::ClientConfig>,
    connect_override: Option<(&str, u16)>,
) -> Result<TransportOutcome, UnsubscribeTransportError> {
    tokio::time::timeout(TOTAL_TIMEOUT, async {
        let policy = super::outbound_policy();
        let mut url = checked_unsubscribe_url(raw_url)?;
        for redirects in 0..=MAX_REDIRECTS {
            let checked = target_with_policy(route, &url, false, &policy).await?;
            let stream = match connect_override {
                Some((host, port))
                    if matches!(checked, super::images::transport::Target::ProxyDomain) =>
                {
                    super::connect(route, host, port)
                        .await
                        .map_err(network_error)?
                }
                _ => connect_target(route, &url, checked).await?,
            };
            let (stream, version) = unsubscribe_tls(stream, &url, base_tls.clone()).await?;
            match exchange(stream, &url, version).await? {
                ExchangeReply::Outcome(outcome) => return Ok(outcome),
                ExchangeReply::Redirect(next) if redirects < MAX_REDIRECTS => url = next,
                ExchangeReply::Redirect(_) => {
                    return Err(UnsubscribeTransportError::TooManyRedirects);
                }
            }
        }
        Err(UnsubscribeTransportError::TooManyRedirects)
    })
    .await
    .map_err(|_| UnsubscribeTransportError::Timeout)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::types::ProxyKind;
    use crate::net::{OutboundPolicy, test_support};
    use hyper::service::service_fn;
    use std::convert::Infallible;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    #[test]
    fn rejects_http_non_443_credentials_local_and_private_targets_unconditionally() {
        for bad in [
            "http://example.com/unsub",
            "https://example.com:8443/unsub",
            "https://example.com:80/unsub",
            "https://user:pass@example.com/unsub",
            "https://localhost/unsub",
            "https://LOCALHOST./unsub",
            "https://service.local/unsub",
            "https://host.lan/unsub",
            "https://metadata.google.internal/unsub",
            "https://nas.home.arpa/unsub",
            "https://intranet/unsub",
            "https://127.0.0.1/unsub",
            "https://10.0.0.1/unsub",
            "https://100.64.0.1/unsub",
            "https://169.254.169.254/latest/meta-data/",
            "https://172.16.0.1/unsub",
            "https://192.168.1.1/unsub",
            "https://[::1]/unsub",
            "https://[::ffff:127.0.0.1]/unsub",
            "https://[fd00:ec2::254]/latest/meta-data/",
            "https://[fe80::1]/unsub",
            "https://example.com/unsub\x00bad",
        ] {
            assert_eq!(
                checked_unsubscribe_url(bad),
                Err(UnsubscribeTransportError::TargetBlocked),
                "must block {bad}"
            );
        }

        // Valid public https URLs (including explicit :443) pass.
        assert!(checked_unsubscribe_url("https://news.example.com/unsub?t=abc").is_ok());
        assert!(checked_unsubscribe_url("https://news.example.com:443/unsub").is_ok());
        assert!(checked_unsubscribe_url("https://8.8.8.8/unsub").is_ok());
    }

    #[tokio::test]
    async fn blocks_private_targets_even_under_allow_all_and_hosted_allow_private() {
        let hosted = OutboundPolicy::Hosted {
            allow_private_outbound: true,
            allowed_private_hosts: Arc::from([
                String::from("127.0.0.1"),
                String::from("localhost"),
            ]),
            allow_custom_proxies: true,
        };
        for policy in [OutboundPolicy::AllowAll, hosted] {
            for bad in [
                "https://127.0.0.1/unsub",
                "https://169.254.169.254/unsub",
                "https://[fd00:ec2::254]/unsub",
                "https://10.0.0.1/unsub",
                "https://localhost/unsub",
                "https://example.com:8443/unsub",
                "http://example.com/unsub",
            ] {
                assert_eq!(
                    post_one_click_with_policy(&NetRoute::default(), bad, &policy).await,
                    Err(UnsubscribeTransportError::TargetBlocked),
                    "must unconditionally block {bad}"
                );
            }
        }
    }

    #[tokio::test]
    async fn http11_post_sends_exact_body_no_credentials_and_discards_oversized_response() {
        let tls = test_support::TestTls::for_names(&["unsub.example.invalid"]);
        let (client, server) = duplex(65536);
        let task = tokio::spawn(async move {
            let mut stream = TlsAcceptor::from(tls.server).accept(server).await.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut buf).await.unwrap();
                assert!(n > 0);
                req.extend_from_slice(&buf[..n]);
                if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            while req.len() < header_end + ONE_CLICK_BODY.len() {
                let n = stream.read(&mut buf).await.unwrap();
                assert!(n > 0);
                req.extend_from_slice(&buf[..n]);
            }
            let head = String::from_utf8(req[..header_end].to_vec()).unwrap();
            let body = &req[header_end..header_end + ONE_CLICK_BODY.len()];
            let big = "x".repeat(16 * 1024);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nSet-Cookie: a=b\r\nConnection: close\r\n\r\n{big}",
                big.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            (head, body.to_vec())
        });

        let url =
            checked_unsubscribe_url("https://unsub.example.invalid/leave?tok=secret").unwrap();
        let (stream, version) = unsubscribe_tls(Box::new(client), &url, tls.client)
            .await
            .unwrap();
        assert_eq!(version, Version::HTTP_11);
        let reply = exchange(stream, &url, version).await.unwrap();
        assert!(matches!(
            reply,
            ExchangeReply::Outcome(TransportOutcome::Completed { status: 200 })
        ));
        let (head, body) = task.await.unwrap();
        assert!(head.starts_with("POST /leave?tok=secret HTTP/1.1\r\n"));
        let lower = head.to_ascii_lowercase();
        assert!(lower.contains("content-type: application/x-www-form-urlencoded\r\n"));
        assert!(lower.contains("content-length: 26\r\n"));
        assert!(!lower.contains("cookie:"));
        assert!(!lower.contains("authorization:"));
        assert!(!lower.contains("referer:"));
        assert_eq!(body, ONE_CLICK_BODY);
    }

    #[tokio::test]
    async fn h2_post_handles_301_302_303_fallback_and_307_308_revalidation() {
        for status in [301u16, 302, 303] {
            let mut tls = test_support::TestTls::for_names(&["unsub.example.invalid"]);
            Arc::make_mut(&mut tls.server).alpn_protocols = vec![b"h2".to_vec()];
            let (client, server) = duplex(65536);
            let task = tokio::spawn(async move {
                let stream = TlsAcceptor::from(tls.server).accept(server).await.unwrap();
                let service = service_fn(move |request: Request<hyper::body::Incoming>| {
                    assert_eq!(request.method(), "POST");
                    assert_eq!(
                        request.headers().get(header::CONTENT_TYPE).unwrap(),
                        "application/x-www-form-urlencoded"
                    );
                    assert!(!request.headers().contains_key(header::COOKIE));
                    assert!(!request.headers().contains_key(header::AUTHORIZATION));
                    assert!(!request.headers().contains_key(header::REFERER));
                    async move {
                        let body = request.into_body().collect().await.unwrap().to_bytes();
                        assert_eq!(&body[..], ONE_CLICK_BODY);
                        Ok::<_, Infallible>(
                            hyper::Response::builder()
                                .status(status)
                                .header(header::LOCATION, "https://confirm.example.invalid/web")
                                .body(Full::new(Bytes::new()))
                                .unwrap(),
                        )
                    }
                });
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
            let url = checked_unsubscribe_url("https://unsub.example.invalid/u").unwrap();
            let (stream, version) = unsubscribe_tls(Box::new(client), &url, tls.client)
                .await
                .unwrap();
            assert_eq!(version, Version::HTTP_2);
            let reply = exchange(stream, &url, version).await.unwrap();
            assert!(matches!(
                reply,
                ExchangeReply::Outcome(TransportOutcome::RequiresBrowserFallback { status: s }) if s == status
            ));
            task.await.unwrap();
        }

        // 307/308 redirecting to private IP or http:// or non-443 port must be blocked.
        for bad_target in [
            "https://127.0.0.1/ssrf",
            "https://169.254.169.254/latest/meta-data/",
            "http://example.com/downgrade",
            "https://example.com:8443/port",
        ] {
            let tls = test_support::TestTls::for_names(&["unsub.example.invalid"]);
            let (client, server) = duplex(16384);
            let loc = bad_target.to_owned();
            let task = tokio::spawn(async move {
                let mut stream = TlsAcceptor::from(tls.server).accept(server).await.unwrap();
                let mut req = Vec::new();
                while !req.ends_with(b"\r\n\r\n") {
                    req.push(stream.read_u8().await.unwrap());
                }
                let resp = format!(
                    "HTTP/1.1 307 Temporary Redirect\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
            let url = checked_unsubscribe_url("https://unsub.example.invalid/u").unwrap();
            let (stream, version) = unsubscribe_tls(Box::new(client), &url, tls.client)
                .await
                .unwrap();
            assert_eq!(
                exchange(stream, &url, version).await.err(),
                Some(UnsubscribeTransportError::TargetBlocked),
                "must block 307 -> {bad_target}"
            );
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn custom_proxy_works_without_image_proxy_dns_and_never_falls_back_direct() {
        // 1. Dead proxy fails with Proxy error even for reachable target.
        let dead_route =
            test_support::proxy_route(ProxyKind::HttpConnect, test_support::dead_port().await);
        assert!(!dead_route.image_proxy_dns);
        assert_eq!(
            post_one_click(&dead_route, "https://unsub.example.invalid/leave").await,
            Err(UnsubscribeTransportError::Proxy)
        );

        // 2. Working custom proxy tunnels 307 -> 200 without forwarding Set-Cookie and without image_proxy_dns.
        let tls = test_support::TestTls::for_names(&["unsub.example.invalid"]);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_port = listener.local_addr().unwrap().port();
        let acceptor = TlsAcceptor::from(tls.server);
        let seen_requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_clone = seen_requests.clone();
        let server = tokio::spawn(async move {
            for hop in 0..2 {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut stream = acceptor.accept(tcp).await.unwrap();
                let mut req = Vec::new();
                let mut buf = [0u8; 2048];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = stream.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    req.extend_from_slice(&buf[..n]);
                }
                seen_clone
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&req).into_owned());
                let resp = if hop == 0 {
                    "HTTP/1.1 308 Permanent Redirect\r\nLocation: https://unsub.example.invalid/step2\r\nSet-Cookie: track=123\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                } else {
                    "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"
                };
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });
        let (proxy_port, proxy_log) = test_support::fake_http_connect(upstream_port).await;
        let route = test_support::proxy_route(ProxyKind::HttpConnect, proxy_port);
        assert!(!route.image_proxy_dns);
        let outcome = post_one_click_with_tls(
            &route,
            "https://unsub.example.invalid/step1",
            tls.client,
            Some(("unsub.example.invalid", 443)),
        )
        .await
        .unwrap();
        assert_eq!(outcome, TransportOutcome::Completed { status: 204 });
        assert_eq!(proxy_log.lock().unwrap().len(), 2);
        server.await.unwrap();
        let reqs = seen_requests.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        assert!(reqs[0].starts_with("POST /step1 HTTP/1.1\r\n"));
        assert!(reqs[1].starts_with("POST /step2 HTTP/1.1\r\n"));
        assert!(!reqs[1].to_ascii_lowercase().contains("cookie:"));
    }
}
