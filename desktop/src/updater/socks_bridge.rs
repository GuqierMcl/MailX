//! Authenticated loopback HTTP CONNECT -> SOCKS5 bridge for the desktop updater.
//!
//! `hyper-util 0.1.21`'s built-in SOCKS5 client has two protocol defects:
//! 1. It sends only `[0x05, 0x01, 0x02]` when credentials are set, rejecting
//!    local no-auth SOCKS5 proxies that `core`'s connectivity test accepts.
//! 2. It allocates a fixed 262-byte `send_buf` without clearing between frames,
//!    overflowing on legal RFC 1929 credentials combined with CDN redirect hosts.
//!
//! This bridge accepts `CONNECT` solely from localhost with a per-bridge random
//! `Proxy-Authorization` token and dials the real SOCKS5 proxy using the same
//! `[0x05, 0x02, 0x00, 0x02]` negotiation, full 255+255 byte RFC 1929 sizing,
//! and remote DNS (`ATYP = 0x03`) semantics as `core/src/net/probe.rs`.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mailx_core::ProxyKind;
use mailx_core::secrets::SecretValue;
use mailx_core::updater::{MAX_SOCKS5_CREDENTIAL_BYTES, UpdaterProxy};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::task::JoinSet;

struct WipeBytes(Vec<u8>);

impl Drop for WipeBytes {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

pub(crate) const MAX_ACTIVE_CLIENTS: usize = 16;
const MAX_CONNECT_HEAD_BYTES: usize = 8 * 1024;
const LOCAL_HEADER_TIMEOUT: Duration = Duration::from_secs(2);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);

struct AliveGuard(Arc<AtomicBool>);

impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct AuthenticatedRequest {
    reader: BufReader<TcpStream>,
    target_host: String,
    target_port: u16,
    permit: OwnedSemaphorePermit,
}

pub(crate) struct SocksBridge {
    proxy_url: reqwest::Url,
    alive: Arc<AtomicBool>,
    #[cfg(test)]
    local_port: u16,
    task: tauri::async_runtime::JoinHandle<()>,
}

impl Drop for SocksBridge {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        self.task.abort();
    }
}

impl SocksBridge {
    pub(crate) fn proxy_url(&self) -> &reqwest::Url {
        &self.proxy_url
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn local_port(&self) -> u16 {
        self.local_port
    }

    #[cfg(test)]
    pub(crate) fn stop_for_test(&self) {
        self.alive.store(false, Ordering::Release);
        self.task.abort();
    }

    pub(crate) fn spawn(proxy: &UpdaterProxy) -> Option<Arc<Self>> {
        if proxy.kind != ProxyKind::Socks5 {
            return None;
        }
        let connect_host = proxy.normalized_connect_host()?;
        proxy.to_proxy_uri_string()?;

        let std_listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
        std_listener.set_nonblocking(true).ok()?;
        let local_port = std_listener.local_addr().ok()?.port();

        let token = SecretValue::new(uuid::Uuid::new_v4().simple().to_string());
        let expected_auth = Arc::new(SecretValue::new(format!(
            "Basic {}",
            STANDARD.encode(format!("mailx:{}", token.expose_secret()).as_bytes())
        )));
        let proxy_url = reqwest::Url::parse(&format!(
            "http://mailx:{}@127.0.0.1:{local_port}",
            token.expose_secret()
        ))
        .ok()?;

        let alive = Arc::new(AtomicBool::new(true));
        let alive_task = alive.clone();
        let upstream = proxy.clone();
        let task = tauri::async_runtime::spawn(async move {
            let _alive_guard = AliveGuard(alive_task);
            let Ok(listener) = TcpListener::from_std(std_listener) else {
                return;
            };
            let auth_permits = Arc::new(Semaphore::new(MAX_ACTIVE_CLIENTS));
            let (auth_tx, mut auth_rx) = mpsc::unbounded_channel::<AuthenticatedRequest>();
            let mut pre_auth = JoinSet::new();
            let mut pre_auth_fifo = VecDeque::new();
            let mut authenticated = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((client, _)) => {
                                // Evict the oldest unauthenticated connection before it can
                                // occupy upstream capacity or exhaust process descriptors.
                                pre_auth_fifo.retain(|handle: &tokio::task::AbortHandle| !handle.is_finished());
                                while pre_auth_fifo.len() >= MAX_ACTIVE_CLIENTS {
                                    if let Some(oldest) = pre_auth_fifo.pop_front() {
                                        oldest.abort();
                                    }
                                }
                                let expected_auth = expected_auth.clone();
                                let auth_permits = auth_permits.clone();
                                let auth_tx = auth_tx.clone();
                                let handle = pre_auth.spawn(async move {
                                    let _ = handle_pre_auth(client, expected_auth, auth_permits, auth_tx).await;
                                });
                                pre_auth_fifo.push_back(handle);
                            }
                            Err(err) if matches!(
                                err.kind(),
                                ErrorKind::ConnectionReset
                                    | ErrorKind::ConnectionAborted
                                    | ErrorKind::Interrupted
                                    | ErrorKind::WouldBlock
                            ) => continue,
                            Err(_) => {
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                continue;
                            }
                        }
                    }
                    Some(req) = auth_rx.recv() => {
                        let upstream = upstream.clone();
                        let connect_host = connect_host.clone();
                        authenticated.spawn(async move {
                            let _ = handle_authenticated(req, upstream, connect_host).await;
                        });
                    }
                    Some(_) = pre_auth.join_next(), if !pre_auth.is_empty() => {}
                    Some(_) = authenticated.join_next(), if !authenticated.is_empty() => {}
                }
            }
        });

        Some(Arc::new(Self {
            proxy_url,
            alive,
            #[cfg(test)]
            local_port,
            task,
        }))
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

async fn read_connect_head(reader: &mut BufReader<TcpStream>) -> Option<String> {
    let mut buf = Vec::new();
    loop {
        let chunk = reader.fill_buf().await.ok()?;
        if chunk.is_empty() {
            return None;
        }
        let remaining = MAX_CONNECT_HEAD_BYTES.checked_sub(buf.len())?;
        if remaining == 0 {
            return None;
        }
        let scan_len = chunk.len().min(remaining);
        let start_search = buf.len().saturating_sub(3);
        buf.extend_from_slice(&chunk[..scan_len]);
        if let Some(rel_pos) = buf[start_search..]
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
        {
            let head_end = start_search + rel_pos + 4;
            let consumed_from_chunk = scan_len - (buf.len() - head_end);
            reader.consume(consumed_from_chunk);
            buf.truncate(head_end);
            return String::from_utf8(buf).ok();
        }
        reader.consume(scan_len);
        if buf.len() >= MAX_CONNECT_HEAD_BYTES {
            return None;
        }
    }
}

fn parse_authority(authority: &str) -> Option<(String, u16)> {
    let trimmed = authority.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (addr, after) = rest.split_once(']')?;
        let port = after.strip_prefix(':')?.parse::<u16>().ok()?;
        if port == 0 || addr.parse::<Ipv6Addr>().is_err() {
            return None;
        }
        return Some((addr.to_owned(), port));
    }
    let (host, port_str) = trimmed.rsplit_once(':')?;
    let port = port_str.parse::<u16>().ok()?;
    if host.is_empty() || port == 0 || host.contains(':') {
        return None;
    }
    Some((host.to_owned(), port))
}

async fn handle_pre_auth(
    client: TcpStream,
    expected_auth: Arc<SecretValue>,
    auth_permits: Arc<Semaphore>,
    auth_tx: mpsc::UnboundedSender<AuthenticatedRequest>,
) -> Result<(), ()> {
    let mut reader = BufReader::new(client);
    let head = tokio::time::timeout(LOCAL_HEADER_TIMEOUT, read_connect_head(&mut reader))
        .await
        .ok()
        .flatten()
        .ok_or(())?;

    let mut lines = head.lines();
    let request_line = lines.next().ok_or(())?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let authority = parts.next().unwrap_or_default();

    let proxy_auth = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("proxy-authorization")
            .then(|| value.trim())
    });

    if !proxy_auth.is_some_and(|value| {
        constant_time_eq(value.as_bytes(), expected_auth.expose_secret().as_bytes())
    }) {
        let _ = reader
            .get_mut()
            .write_all(
                b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        return Err(());
    }

    if method != "CONNECT" {
        let _ = reader
            .get_mut()
            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return Err(());
    }

    let Some((target_host, target_port)) = parse_authority(authority) else {
        let _ = reader
            .get_mut()
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        return Err(());
    };

    let Ok(permit) = auth_permits.try_acquire_owned() else {
        let _ = reader
            .get_mut()
            .write_all(
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        return Err(());
    };

    auth_tx
        .send(AuthenticatedRequest {
            reader,
            target_host,
            target_port,
            permit,
        })
        .map_err(|_| ())
}

async fn handle_authenticated(
    mut req: AuthenticatedRequest,
    proxy: UpdaterProxy,
    connect_host: String,
) -> Result<(), ()> {
    let _permit = req.permit;
    let mut upstream = match tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        dial_socks5(&connect_host, &proxy, &req.target_host, req.target_port),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        _ => {
            let _ = req
                .reader
                .get_mut()
                .write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
            return Err(());
        }
    };

    req.reader
        .get_mut()
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await
        .map_err(|_| ())?;
    let _ = tokio::io::copy_bidirectional(&mut req.reader, &mut upstream).await;
    Ok(())
}

async fn dial_socks5(
    connect_host: &str,
    proxy: &UpdaterProxy,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, ()> {
    let mut stream = match connect_host.parse::<IpAddr>() {
        Ok(ip) => TcpStream::connect((ip, proxy.port)).await.map_err(|_| ())?,
        Err(_) => TcpStream::connect((connect_host, proxy.port))
            .await
            .map_err(|_| ())?,
    };
    socks5_handshake(&mut stream, proxy).await?;
    socks5_connect(&mut stream, target_host, target_port).await?;
    Ok(stream)
}

async fn socks5_handshake(stream: &mut TcpStream, proxy: &UpdaterProxy) -> Result<(), ()> {
    let auth = proxy.auth.as_ref().filter(|(user, _)| !user.is_empty());
    let greeting: &[u8] = if auth.is_some() {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    stream.write_all(greeting).await.map_err(|_| ())?;

    let mut reply = [0_u8; 2];
    stream.read_exact(&mut reply).await.map_err(|_| ())?;
    if reply[0] != 0x05 {
        return Err(());
    }

    match reply[1] {
        0x00 => Ok(()),
        0x02 => {
            let (username, password) = auth.ok_or(())?;
            let user_bytes = username.as_bytes();
            let pass_bytes = password.expose_secret().as_bytes();
            if user_bytes.len() > MAX_SOCKS5_CREDENTIAL_BYTES
                || pass_bytes.len() > MAX_SOCKS5_CREDENTIAL_BYTES
            {
                return Err(());
            }
            let mut packet = WipeBytes(Vec::with_capacity(3 + user_bytes.len() + pass_bytes.len()));
            packet.0.push(0x01);
            packet.0.push(user_bytes.len() as u8);
            packet.0.extend_from_slice(user_bytes);
            packet.0.push(pass_bytes.len() as u8);
            packet.0.extend_from_slice(pass_bytes);
            stream.write_all(&packet.0).await.map_err(|_| ())?;

            let mut auth_reply = [0_u8; 2];
            stream.read_exact(&mut auth_reply).await.map_err(|_| ())?;
            if auth_reply != [0x01, 0x00] {
                return Err(());
            }
            Ok(())
        }
        _ => Err(()),
    }
}

async fn socks5_connect(
    stream: &mut TcpStream,
    target_host: &str,
    target_port: u16,
) -> Result<(), ()> {
    let mut request = Vec::with_capacity(7 + target_host.len());
    request.extend_from_slice(&[0x05, 0x01, 0x00]);
    match target_host.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => {
            request.push(0x01);
            request.extend_from_slice(&v4.octets());
        }
        Ok(IpAddr::V6(v6)) => {
            request.push(0x04);
            request.extend_from_slice(&v6.octets());
        }
        Err(_) => {
            let domain = target_host.as_bytes();
            if domain.is_empty() || domain.len() > 255 {
                return Err(());
            }
            request.push(0x03);
            request.push(domain.len() as u8);
            request.extend_from_slice(domain);
        }
    }
    request.extend_from_slice(&target_port.to_be_bytes());
    stream.write_all(&request).await.map_err(|_| ())?;

    let mut head = [0_u8; 4];
    stream.read_exact(&mut head).await.map_err(|_| ())?;
    if head[0] != 0x05 || head[1] != 0x00 {
        return Err(());
    }
    match head[3] {
        0x01 => {
            let mut tail = [0_u8; 6];
            stream.read_exact(&mut tail).await.map_err(|_| ())?;
        }
        0x04 => {
            let mut tail = [0_u8; 18];
            stream.read_exact(&mut tail).await.map_err(|_| ())?;
        }
        0x03 => {
            let len = stream.read_u8().await.map_err(|_| ())?;
            let mut tail = vec![0_u8; usize::from(len) + 2];
            stream.read_exact(&mut tail).await.map_err(|_| ())?;
        }
        _ => return Err(()),
    }
    Ok(())
}
