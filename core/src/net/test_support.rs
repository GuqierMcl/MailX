//! In-process fakes for network tests: SOCKS5 and HTTP CONNECT proxies that
//! forward to a local upstream, and a throwaway TLS identity. Everything
//! listens on loopback; nothing here talks to a real server.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use super::{NetRoute, ProxyRoute};
use crate::accounts::types::ProxyKind;

/// A test server's listening socket for clients that dial the name
/// `localhost` (the name the test certificates are issued for). It accepts on
/// 127.0.0.1 and, where the host has IPv6 loopback, on [::1] with the same
/// port.
///
/// Windows resolves `localhost` to ::1 first, and a refused connection there
/// costs about two seconds before the client moves on to 127.0.0.1; a server
/// on both addresses answers the first attempt. Without IPv6 loopback the
/// listener is IPv4-only, which is what a client there reaches anyway.
pub(crate) struct LoopbackListener {
    v4: TcpListener,
    v6: Option<TcpListener>,
}

impl LoopbackListener {
    /// Listens on `port` of both loopback addresses; 0 picks a port free on
    /// both. A given port must not be taken on [::1] by someone else, or a
    /// client would reach the wrong server.
    pub(crate) async fn bind(port: u16) -> io::Result<Self> {
        for _ in 0..16 {
            let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
            let chosen = v4.local_addr()?.port();
            match TcpListener::bind((Ipv6Addr::LOCALHOST, chosen)).await {
                Ok(v6) => return Ok(Self { v4, v6: Some(v6) }),
                // Taken on [::1] only: draw another port.
                Err(error) if error.kind() == io::ErrorKind::AddrInUse && port == 0 => {}
                Err(error) if error.kind() == io::ErrorKind::AddrInUse => return Err(error),
                // No IPv6 loopback on this host.
                Err(_) => return Ok(Self { v4, v6: None }),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "no port free on both loopback addresses",
        ))
    }

    pub(crate) fn local_addr(&self) -> io::Result<SocketAddr> {
        self.v4.local_addr()
    }

    /// The next connection on either address.
    pub(crate) async fn accept(&self) -> io::Result<(TcpStream, SocketAddr)> {
        match &self.v6 {
            Some(v6) => tokio::select! {
                accepted = self.v4.accept() => accepted,
                accepted = v6.accept() => accepted,
            },
            None => self.v4.accept().await,
        }
    }
}

/// A listener on a fresh port of both loopback addresses.
pub(crate) async fn loopback_listener() -> LoopbackListener {
    LoopbackListener::bind(0).await.unwrap()
}

/// A SOCKS5 proxy (no auth) that records each requested target host and forwards to `upstream`.
pub(crate) async fn fake_socks5(upstream: u16) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let targets = Arc::new(Mutex::new(Vec::new()));
    let record = targets.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = listener.accept().await else {
                return;
            };
            let record = record.clone();
            tokio::spawn(async move {
                let mut head = [0u8; 2];
                client.read_exact(&mut head).await.unwrap();
                let mut methods = vec![0u8; head[1] as usize];
                client.read_exact(&mut methods).await.unwrap();
                client.write_all(&[5, 0]).await.unwrap();
                let mut request = [0u8; 4];
                client.read_exact(&mut request).await.unwrap();
                assert_eq!(
                    request[3], 3,
                    "target must be sent as an unresolved domain name"
                );
                let mut len = [0u8; 1];
                client.read_exact(&mut len).await.unwrap();
                let mut host = vec![0u8; len[0] as usize];
                client.read_exact(&mut host).await.unwrap();
                let mut target_port = [0u8; 2];
                client.read_exact(&mut target_port).await.unwrap();
                record.lock().unwrap().push(format!(
                    "{}:{}",
                    String::from_utf8(host).unwrap(),
                    u16::from_be_bytes(target_port)
                ));
                let mut server = TcpStream::connect(("127.0.0.1", upstream)).await.unwrap();
                client
                    .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            });
        }
    });
    (port, targets)
}

/// An HTTP CONNECT proxy that records the request line and forwards to `upstream`.
pub(crate) async fn fake_http_connect(upstream: u16) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let record = requests.clone();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let record = record.clone();
            tokio::spawn(async move {
                let mut client = BufReader::new(client);
                let mut line = String::new();
                if client.read_line(&mut line).await.is_err() || line.is_empty() {
                    return;
                }
                record.lock().unwrap().push(line.trim_end().to_owned());
                while line != "\r\n" {
                    line.clear();
                    if client.read_line(&mut line).await.is_err() || line.is_empty() {
                        return;
                    }
                }
                let Ok(mut server) = TcpStream::connect(("127.0.0.1", upstream)).await else {
                    return;
                };
                if client
                    .get_mut()
                    .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                let _ = tokio::io::copy_bidirectional(client.get_mut(), &mut server).await;
            });
        }
    });
    (port, requests)
}

/// A route through a local proxy on `port`.
pub(crate) fn proxy_route(kind: ProxyKind, port: u16) -> NetRoute {
    NetRoute {
        image_proxy_dns: false,
        proxy: Some(ProxyRoute {
            kind,
            host: "127.0.0.1".into(),
            port,
            auth: None,
        }),
        ..NetRoute::default()
    }
}

/// A local port nothing listens on, on either loopback address, so a test
/// can later bring a `LoopbackListener` up on it.
pub(crate) async fn dead_port() -> u16 {
    loopback_listener().await.local_addr().unwrap().port()
}

/// A self-signed identity for `names`. The client config trusts exactly that
/// certificate, so a handshake succeeds only for the listed names.
pub(crate) struct TestTls {
    pub server: Arc<rustls::ServerConfig>,
    pub client: Arc<rustls::ClientConfig>,
    pub certificate: rustls::pki_types::CertificateDer<'static>,
}

impl TestTls {
    pub(crate) fn for_names(names: &[&str]) -> Self {
        let key = rcgen::generate_simple_self_signed(
            names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>(),
        )
        .unwrap();
        let cert = key.cert.der().clone();
        let server = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.clone()],
                rustls::pki_types::PrivateKeyDer::try_from(key.signing_key.serialize_der())
                    .unwrap(),
            )
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.clone()).unwrap();
        let client = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        Self {
            server: Arc::new(server),
            client: Arc::new(client),
            certificate: cert,
        }
    }
}

/// One request as the mock HTTP server saw it.
#[derive(Clone, Debug)]
pub(crate) struct Recorded {
    pub method: String,
    /// Path and query.
    pub target: String,
    /// Lowercase names.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Recorded {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

pub(crate) struct MockReply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl MockReply {
    pub(crate) fn json(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    pub(crate) fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub(crate) fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

type Responder = Arc<dyn Fn(&Recorded) -> MockReply + Send + Sync>;

/// A plain-HTTP server on 127.0.0.1 that answers every request through
/// `responder` and records what it received. One request per connection.
pub(crate) struct MockHttp {
    pub port: u16,
    pub requests: Arc<Mutex<Vec<Recorded>>>,
}

impl MockHttp {
    pub(crate) fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub(crate) fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    pub(crate) fn last(&self) -> Recorded {
        self.requests.lock().unwrap().last().cloned().unwrap()
    }
}

/// Reads one request (head and `Content-Length` body) from `stream`.
async fn read_request(stream: &mut BufReader<TcpStream>) -> Recorded {
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or_default().to_owned();
    let mut headers = Vec::new();
    loop {
        line.clear();
        stream.read_line(&mut line).await.unwrap();
        if line == "\r\n" || line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.trim_end().split_once(':') {
            headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).await.unwrap();
    Recorded {
        method,
        target,
        headers,
        body,
    }
}

pub(crate) async fn mock_http(
    responder: impl Fn(&Recorded) -> MockReply + Send + Sync + 'static,
) -> MockHttp {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let responder: Responder = Arc::new(responder);
    let record = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (record, responder) = (record.clone(), responder.clone());
            tokio::spawn(async move {
                // Chunked replies may write a byte at a time; without this, a
                // small write plus the peer's delayed ACK costs ~200 ms per
                // piece on Windows, far past the test limits.
                let _ = stream.set_nodelay(true);
                let mut stream = BufReader::new(stream);
                let request = read_request(&mut stream).await;
                let reply = responder(&request);
                record.lock().unwrap().push(request);
                let mut head = format!(
                    "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                    reply.status,
                    reply.body.len()
                );
                for (name, value) in &reply.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                head.push_str("\r\n");
                let stream = stream.get_mut();
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&reply.body).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    MockHttp { port, requests }
}

/// A chunked answer: each chunk is written after its delay.
pub(crate) struct StreamReply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub chunks: Vec<(Duration, Vec<u8>)>,
    /// Keep the connection open after the last chunk (no terminating chunk).
    pub hold_open: bool,
}

impl StreamReply {
    pub(crate) fn sse(chunks: Vec<(Duration, Vec<u8>)>) -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type".into(), "text/event-stream".into())],
            chunks,
            hold_open: false,
        }
    }

    /// Chunks with no delay in between.
    pub(crate) fn sse_chunks(chunks: impl IntoIterator<Item = Vec<u8>>) -> Self {
        Self::sse(chunks.into_iter().map(|c| (Duration::ZERO, c)).collect())
    }

    pub(crate) fn hold_open(mut self) -> Self {
        self.hold_open = true;
        self
    }

    pub(crate) fn status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }
}

/// A server that answers each request with a chunked body and notes when the
/// client closes the connection.
pub(crate) struct MockStream {
    pub http: MockHttp,
    /// Set once the client side of a connection was seen closing.
    pub closed: Arc<AtomicBool>,
}

pub(crate) async fn mock_stream(
    responder: impl Fn(&Recorded) -> StreamReply + Send + Sync + 'static,
) -> MockStream {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let closed = Arc::new(AtomicBool::new(false));
    let responder = Arc::new(responder);
    let (record, flag) = (requests.clone(), closed.clone());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (record, flag, responder) = (record.clone(), flag.clone(), responder.clone());
            tokio::spawn(async move {
                // Chunked replies may write a byte at a time; without this, a
                // small write plus the peer's delayed ACK costs ~200 ms per
                // piece on Windows, far past the test limits.
                let _ = stream.set_nodelay(true);
                let mut stream = BufReader::new(stream);
                let request = read_request(&mut stream).await;
                let reply = responder(&request);
                record.lock().unwrap().push(request);
                let (mut read, mut write) = stream.into_inner().into_split();
                let mut head = format!(
                    "HTTP/1.1 {} X\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n",
                    reply.status
                );
                for (name, value) in &reply.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                head.push_str("\r\n");
                let writer = async {
                    if write.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    for (delay, bytes) in &reply.chunks {
                        tokio::time::sleep(*delay).await;
                        let mut frame = format!("{:x}\r\n", bytes.len()).into_bytes();
                        frame.extend_from_slice(bytes);
                        frame.extend_from_slice(b"\r\n");
                        if write.write_all(&frame).await.is_err() || write.flush().await.is_err() {
                            return;
                        }
                    }
                    if reply.hold_open {
                        std::future::pending::<()>().await;
                    }
                    let _ = write.write_all(b"0\r\n\r\n").await;
                    let _ = write.shutdown().await;
                };
                // The client sends nothing after its request, so a read that
                // ends means it closed the connection.
                let watcher = async {
                    let mut buffer = [0u8; 64];
                    while matches!(read.read(&mut buffer).await, Ok(n) if n > 0) {}
                };
                tokio::select! {
                    () = writer => {}
                    () = watcher => flag.store(true, Ordering::SeqCst),
                }
            });
        }
    });
    MockStream {
        http: MockHttp { port, requests },
        closed,
    }
}
