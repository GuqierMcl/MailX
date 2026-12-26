//! A small HTTP/1.1 client for user-configured services (AI providers, the
//! models.dev catalog). It speaks `http` or `https` on any port over a
//! [`NetRoute`]: a failed proxy is an error, never a direct connection. A
//! redirect is not followed; the 3xx answer is returned like any other status.
//! Everything is bounded: one total timeout and a cap on the answer's size.

use std::time::Duration;

use tokio::time::Instant;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{
    HeaderMap, Method, Request,
    header::{self, HeaderName, HeaderValue},
};
use hyper_util::rt::TokioIo;
use url::{Host, Url};

use super::{NetError, NetRoute, ProxyRoute};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HttpError {
    /// Could not connect, TLS failed, or the connection broke.
    Network,
    Proxy,
    Timeout,
    /// The answer is larger than the cap.
    TooLarge,
    /// The URL or a header is not something that can be sent.
    Invalid,
}

pub(crate) struct HttpRequest<'a> {
    pub method: Method,
    /// `http` or `https`; the path and query are sent as given.
    pub url: &'a Url,
    pub route: &'a NetRoute,
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
    pub max_response_bytes: usize,
}

#[derive(Debug)]
pub(crate) struct HttpReply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

/// A header value that must not show up in debug output.
pub(crate) fn sensitive_header(value: &str) -> Option<HeaderValue> {
    let mut value = HeaderValue::from_str(value).ok()?;
    value.set_sensitive(true);
    Some(value)
}

/// Aborts the connection task when the request future is dropped.
struct Connection(tokio::task::JoinHandle<()>);
impl Drop for Connection {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn net_error(error: NetError) -> HttpError {
    match error {
        NetError::Proxy(_) => HttpError::Proxy,
        NetError::Timeout => HttpError::Timeout,
        _ => HttpError::Network,
    }
}

pub(crate) async fn send(request: HttpRequest<'_>) -> Result<HttpReply, HttpError> {
    let timeout = request.timeout;
    tokio::time::timeout(timeout, send_inner(request))
        .await
        .map_err(|_| HttpError::Timeout)?
}

/// Where a connection leads: the server and the proxy it goes through.
struct Target {
    tls: bool,
    host: String,
    port: u16,
    proxy: Option<ProxyRoute>,
}

impl Target {
    fn new(url: &Url, route: &NetRoute) -> Result<Self, HttpError> {
        let tls = match url.scheme() {
            "https" => true,
            "http" => false,
            _ => return Err(HttpError::Invalid),
        };
        let port = url.port_or_known_default().ok_or(HttpError::Invalid)?;
        // `Url` keeps IPv6 literals in brackets; sockets and TLS names want them bare.
        let host = match url.host().ok_or(HttpError::Invalid)? {
            Host::Ipv6(address) => address.to_string(),
            other => other.to_string(),
        };
        let proxy = route.resolve_proxy_for(&host, port, &super::outbound_policy());
        Ok(Self {
            tls,
            host,
            port,
            proxy,
        })
    }

    fn same(&self, other: &Self) -> bool {
        self.tls == other.tls
            && self.host == other.host
            && self.port == other.port
            && match (&self.proxy, &other.proxy) {
                (None, None) => true,
                (Some(proxy), Some(other)) => proxy.same(other),
                _ => false,
            }
    }
}

/// One open HTTP/1.1 connection, ready for a request. Dropping it closes the
/// socket.
pub(crate) struct HttpConnection {
    target: Target,
    sender: hyper::client::conn::http1::SendRequest<Full<Bytes>>,
    _task: Connection,
}

impl HttpConnection {
    /// Connects over the route (a failed proxy is an error, never a direct
    /// connection) and upgrades to TLS for `https`. Sends no request.
    pub(crate) async fn open(url: &Url, route: &NetRoute) -> Result<Self, HttpError> {
        let target = Target::new(url, route)?;
        // The proxy choice is settled once, so `target` says how this
        // connection really runs even if the system proxy changes meanwhile.
        let route = NetRoute {
            proxy: target.proxy.clone(),
            ..NetRoute::default()
        };
        let mut stream = super::connect(&route, &target.host, target.port)
            .await
            .map_err(net_error)?;
        if target.tls {
            stream = super::upgrade_tls(stream, &target.host)
                .await
                .map_err(net_error)?;
        }
        let (sender, connection) = hyper::client::conn::http1::Builder::new()
            .max_buf_size(64 * 1024)
            .handshake(TokioIo::new(stream))
            .await
            .map_err(|_| HttpError::Network)?;
        let task = Connection(tokio::spawn(async move {
            let _ = connection.await;
        }));
        Ok(Self {
            target,
            sender,
            _task: task,
        })
    }

    /// The server or the network has closed it.
    pub(crate) fn is_closed(&self) -> bool {
        self.sender.is_closed()
    }

    /// Whether a request for `url` over `route` would open this very
    /// connection today: same server, same proxy, still open.
    fn serves(&self, url: &Url, route: &NetRoute) -> bool {
        !self.is_closed() && Target::new(url, route).is_ok_and(|target| target.same(&self.target))
    }

    async fn send(
        &mut self,
        request: Request<Full<Bytes>>,
    ) -> Result<hyper::Response<Incoming>, HttpError> {
        self.sender.ready().await.map_err(|_| HttpError::Network)?;
        self.sender
            .send_request(request)
            .await
            .map_err(|_| HttpError::Network)
    }
}

fn build_request(
    request: HttpRequest<'_>,
    accept: &'static str,
) -> Result<Request<Full<Bytes>>, HttpError> {
    let HttpRequest {
        method,
        url,
        headers,
        body,
        ..
    } = request;
    let host = url.host_str().ok_or(HttpError::Invalid)?;
    // `Url::port` is `None` for the scheme's default port.
    let authority = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let mut target = url.path().to_owned();
    if let Some(query) = url.query() {
        target.push('?');
        target.push_str(query);
    }
    let mut builder = Request::builder()
        .method(method)
        .uri(target)
        .header(header::HOST, authority)
        .header(header::ACCEPT, accept)
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::USER_AGENT, "MailX");
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let mut request = builder
        .body(Full::new(Bytes::from(body.unwrap_or_default())))
        .map_err(|_| HttpError::Invalid)?;
    for (name, value) in headers {
        request.headers_mut().insert(name, value);
    }
    Ok(request)
}

async fn send_inner(request: HttpRequest<'_>) -> Result<HttpReply, HttpError> {
    let max_response_bytes = request.max_response_bytes;
    let mut connection = HttpConnection::open(request.url, request.route).await?;
    let response = connection
        .send(build_request(request, "application/json")?)
        .await?;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let mut body = response.into_body();
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| HttpError::Network)?;
        if let Some(data) = frame.data_ref() {
            if bytes.len() + data.len() > max_response_bytes {
                return Err(HttpError::TooLarge);
            }
            bytes.extend_from_slice(data);
        }
    }
    Ok(HttpReply {
        status,
        headers,
        body: bytes,
    })
}

/// Bounds for one streamed answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StreamLimits {
    /// Connecting, TLS and the response headers.
    pub first_byte: Duration,
    /// The longest gap between two body chunks.
    pub idle: Duration,
    /// The whole answer, from the start of the request.
    pub total: Duration,
    /// The body's size across all chunks.
    pub max_bytes: usize,
}

/// A response whose body is read chunk by chunk. The connection task lives
/// as long as this value; dropping it (mid-stream or not) aborts the task and
/// closes the socket, which is how a stream is cancelled.
pub(crate) struct StreamingReply {
    pub status: u16,
    pub headers: HeaderMap,
    body: Incoming,
    limits: StreamLimits,
    deadline: Instant,
    received: usize,
    /// The body arrived in full, so the connection is free again.
    finished: bool,
    connection: HttpConnection,
}

impl StreamingReply {
    fn new(
        response: hyper::Response<Incoming>,
        connection: HttpConnection,
        limits: StreamLimits,
        started: Instant,
    ) -> Self {
        Self {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            body: response.into_body(),
            limits,
            deadline: started + limits.total,
            received: 0,
            finished: false,
            connection,
        }
    }

    /// The connection, for another request, once the whole body has been read.
    pub(crate) fn into_connection(self) -> Option<HttpConnection> {
        (self.finished && !self.connection.is_closed()).then_some(self.connection)
    }

    /// The next piece of body, `None` at the end. Waits at most the idle
    /// limit, and never past the total limit (`Timeout`); a body beyond
    /// `max_bytes` is `TooLarge`.
    pub(crate) async fn next_chunk(&mut self) -> Result<Option<Bytes>, HttpError> {
        let wait_until = self.deadline.min(Instant::now() + self.limits.idle);
        loop {
            let frame = tokio::time::timeout_at(wait_until, self.body.frame())
                .await
                .map_err(|_| HttpError::Timeout)?;
            let Some(frame) = frame else {
                self.finished = true;
                return Ok(None);
            };
            let frame = frame.map_err(|_| HttpError::Network)?;
            // Trailers carry nothing we use.
            if let Ok(data) = frame.into_data() {
                if data.is_empty() {
                    continue;
                }
                self.received += data.len();
                if self.received > self.limits.max_bytes {
                    return Err(HttpError::TooLarge);
                }
                return Ok(Some(data));
            }
        }
    }
}

/// Like [`send`], but the body is delivered as it arrives (`Accept:
/// text/event-stream`). `request.timeout` and `request.max_response_bytes` are
/// not used: `limits` bounds the answer. The body of a non-2xx answer is not
/// read; the caller only needs the status.
pub(crate) async fn send_streaming(
    request: HttpRequest<'_>,
    limits: StreamLimits,
) -> Result<StreamingReply, HttpError> {
    send_streaming_with_accept(request, limits, "text/event-stream").await
}

pub(crate) async fn send_streaming_with_accept(
    request: HttpRequest<'_>,
    limits: StreamLimits,
    accept: &'static str,
) -> Result<StreamingReply, HttpError> {
    let started = Instant::now();
    let first_byte = limits.first_byte.min(limits.total);
    let (response, connection) = tokio::time::timeout(first_byte, async {
        let mut connection = HttpConnection::open(request.url, request.route).await?;
        let response = connection.send(build_request(request, accept)?).await?;
        Ok::<_, HttpError>((response, connection))
    })
    .await
    .map_err(|_| HttpError::Timeout)??;
    Ok(StreamingReply::new(response, connection, limits, started))
}

/// How long a kept connection may stay silent before a new one is tried next to
/// it. One that died unnoticed (sleep, network change) never answers, while a
/// slow server still may, so neither has to wait for the other.
#[cfg(not(test))]
const KEPT_HEAD_START: Duration = Duration::from_secs(3);
#[cfg(test)]
const KEPT_HEAD_START: Duration = Duration::from_secs(1);

/// A connection kept between requests, and what the latest request did with it.
#[derive(Default)]
pub(crate) struct KeptConnection {
    pub connection: Option<HttpConnection>,
    /// Time spent opening connections since this value was made.
    pub connect: Duration,
    /// The latest answer came over a connection that was already open.
    pub reused: bool,
}

/// Like [`send_streaming_with_accept`], but uses the kept connection when it
/// leads to the same server over the same proxy. When that connection turns out
/// to be closed or stays silent, the request is sent once more over a new one,
/// so this is only for requests that change nothing on the server. The caller
/// puts the connection back with [`StreamingReply::into_connection`].
pub(crate) async fn send_streaming_kept(
    kept: &mut KeptConnection,
    request: HttpRequest<'_>,
    limits: StreamLimits,
    accept: &'static str,
) -> Result<StreamingReply, HttpError> {
    let started = Instant::now();
    let first_byte = limits.first_byte.min(limits.total);
    let (url, route) = (request.url, request.route);
    let connection = kept
        .connection
        .take()
        .filter(|connection| connection.serves(url, route));
    let request = build_request(request, accept)?;
    kept.reused = false;
    let KeptConnection {
        connect, reused, ..
    } = kept;
    let (response, connection) = tokio::time::timeout(first_byte, async {
        let again = request.clone();
        let over_kept = async {
            let mut connection = connection?;
            let response = connection.send(again).await.ok()?;
            Some((response, connection))
        };
        let over_new = async {
            let opening = Instant::now();
            let connection = HttpConnection::open(url, route).await;
            *connect += opening.elapsed();
            let mut connection = connection?;
            let response = connection.send(request).await?;
            Ok::<_, HttpError>((response, connection))
        };
        tokio::pin!(over_kept);
        match tokio::time::timeout(KEPT_HEAD_START, &mut over_kept).await {
            Ok(Some(answer)) => {
                *reused = true;
                Ok(answer)
            }
            Ok(None) => over_new.await,
            Err(_) => tokio::select! {
                Some(answer) = &mut over_kept => {
                    *reused = true;
                    Ok(answer)
                }
                answer = over_new => answer,
            },
        }
    })
    .await
    .map_err(|_| HttpError::Timeout)??;
    Ok(StreamingReply::new(response, connection, limits, started))
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;
    use crate::accounts::types::ProxyKind;

    /// What the server does with the second request on its first connection.
    #[derive(Clone, Copy, PartialEq)]
    enum Second {
        Answer,
        Close,
        Ignore,
    }

    async fn serve(mut stream: TcpStream, second: Second) {
        for request in 0.. {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                match stream.read_u8().await {
                    Ok(byte) => head.push(byte),
                    Err(_) => return,
                }
            }
            match second {
                Second::Close if request == 1 => return,
                Second::Ignore if request == 1 => std::future::pending().await,
                _ => {}
            }
            let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
            if stream.write_all(reply).await.is_err() {
                return;
            }
        }
    }

    /// Serves on loopback and counts the connections it accepted.
    async fn server(second: Second) -> (Url, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/a?b=c", listener.local_addr().unwrap())).unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let count = accepted.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let first = count.fetch_add(1, Ordering::SeqCst) == 0;
                tokio::spawn(serve(stream, if first { second } else { Second::Answer }));
            }
        });
        (url, accepted)
    }

    async fn ask(
        kept: &mut KeptConnection,
        url: &Url,
        route: &NetRoute,
    ) -> Result<StreamingReply, HttpError> {
        let request = HttpRequest {
            method: Method::GET,
            url,
            route,
            headers: Vec::new(),
            body: None,
            timeout: Duration::from_secs(20),
            max_response_bytes: 64,
        };
        let limits = StreamLimits {
            first_byte: Duration::from_secs(20),
            idle: Duration::from_secs(20),
            total: Duration::from_secs(20),
            max_bytes: 64,
        };
        send_streaming_kept(kept, request, limits, "*/*").await
    }

    /// One whole request; the connection is kept for the next one.
    async fn get(kept: &mut KeptConnection, url: &Url) {
        let mut reply = ask(kept, url, &NetRoute::default()).await.unwrap();
        assert_eq!(reply.status, 200);
        let mut body = Vec::new();
        while let Some(chunk) = reply.next_chunk().await.unwrap() {
            body.extend_from_slice(&chunk);
        }
        assert_eq!(body, b"hello");
        kept.connection = reply.into_connection();
    }

    #[tokio::test]
    async fn a_kept_connection_serves_the_next_request() {
        let (url, accepted) = server(Second::Answer).await;
        let mut kept = KeptConnection::default();
        get(&mut kept, &url).await;
        assert!(!kept.reused);
        let connect = kept.connect;
        assert!(!connect.is_zero());
        for _ in 0..2 {
            get(&mut kept, &url).await;
            assert!(kept.reused);
        }
        assert_eq!(kept.connect, connect);
        assert_eq!(accepted.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_request_lost_on_a_kept_connection_goes_out_again_on_a_new_one() {
        // Closed right away, or gone silent as after sleep or a network change.
        for second in [Second::Close, Second::Ignore] {
            let (url, accepted) = server(second).await;
            let mut kept = KeptConnection::default();
            get(&mut kept, &url).await;
            get(&mut kept, &url).await;
            assert!(!kept.reused);
            assert_eq!(accepted.load(Ordering::SeqCst), 2);
            // The new connection is the one that is kept.
            get(&mut kept, &url).await;
            assert!(kept.reused);
            assert_eq!(accepted.load(Ordering::SeqCst), 2);
        }
    }

    #[tokio::test]
    async fn a_kept_connection_never_stands_in_for_another_route_or_server() {
        let (url, accepted) = server(Second::Answer).await;
        let mut kept = KeptConnection::default();
        get(&mut kept, &url).await;

        // The proxy is unreachable: that is an error, although a direct
        // connection to the server is still open.
        let unused = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = unused.local_addr().unwrap().port();
        drop(unused);
        let proxied = NetRoute {
            proxy: Some(ProxyRoute {
                kind: ProxyKind::HttpConnect,
                host: "127.0.0.1".into(),
                port,
                auth: None,
            }),
            ..NetRoute::default()
        };
        let refused = ask(&mut kept, &url, &proxied).await;
        assert_eq!(refused.err(), Some(HttpError::Proxy));
        assert!(kept.connection.is_none());
        assert_eq!(accepted.load(Ordering::SeqCst), 1);

        let (other, other_accepted) = server(Second::Answer).await;
        get(&mut kept, &url).await;
        get(&mut kept, &other).await;
        assert!(!kept.reused);
        assert_eq!(other_accepted.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_answer_that_was_not_read_to_its_end_frees_no_connection() {
        let (url, _) = server(Second::Answer).await;
        let mut kept = KeptConnection::default();
        let reply = ask(&mut kept, &url, &NetRoute::default()).await.unwrap();
        assert!(reply.into_connection().is_none());
    }
}
