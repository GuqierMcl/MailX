//! Proxy tunnels. Desktop routes pass the target hostname through for proxy
//! DNS. Hosted routes pass the checked destination address.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_socks::tcp::Socks5Stream;
use zeroize::Zeroizing;

use super::{BoxedStream, NetError, ProxyRoute};
use crate::accounts::types::ProxyKind;

/// Upper bound for the proxy's CONNECT response headers.
pub(super) const MAX_HTTP_RESPONSE: usize = 8 * 1024;

pub(super) async fn connect(
    proxy: &ProxyRoute,
    host: &str,
    port: u16,
) -> Result<BoxedStream, NetError> {
    let stream = TcpStream::connect((proxy.host.trim_matches(['[', ']']), proxy.port))
        .await
        .map_err(|error| NetError::Proxy(error.to_string()))?;
    super::configure_keepalive(&stream);
    tunnel(stream, proxy, host, port).await
}

pub(super) async fn tunnel(
    stream: TcpStream,
    proxy: &ProxyRoute,
    host: &str,
    port: u16,
) -> Result<BoxedStream, NetError> {
    match proxy.kind {
        ProxyKind::Socks5 => socks5(stream, proxy, host, port).await,
        ProxyKind::HttpConnect => http_connect(stream, proxy, host, port).await,
    }
}

async fn socks5(
    stream: TcpStream,
    proxy: &ProxyRoute,
    host: &str,
    port: u16,
) -> Result<BoxedStream, NetError> {
    let target = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => tokio_socks::TargetAddr::Ip(std::net::SocketAddr::new(ip, port)),
        Err(_) => tokio_socks::TargetAddr::Domain(host.into(), port),
    };
    let stream = match &proxy.auth {
        Some((username, password)) => {
            Socks5Stream::connect_with_password_and_socket(
                stream,
                target,
                username,
                password.expose_secret(),
            )
            .await
        }
        None => Socks5Stream::connect_with_socket(stream, target).await,
    }
    .map_err(|error| NetError::Proxy(error.to_string()))?;
    Ok(Box::new(stream))
}

async fn http_connect(
    mut stream: TcpStream,
    proxy: &ProxyRoute,
    host: &str,
    port: u16,
) -> Result<BoxedStream, NetError> {
    stream
        .write_all(connect_request(proxy, host, port).as_bytes())
        .await
        .map_err(|error| NetError::Proxy(error.to_string()))?;

    // Read byte by byte so nothing after the header terminator is consumed;
    // those bytes already belong to the tunnelled protocol.
    let mut response = Vec::new();
    while !response.ends_with(b"\r\n\r\n") {
        if response.len() >= MAX_HTTP_RESPONSE {
            return Err(NetError::Proxy("proxy response headers too large".into()));
        }
        let byte = stream
            .read_u8()
            .await
            .map_err(|error| NetError::Proxy(error.to_string()))?;
        response.push(byte);
    }
    check_connect_response(&response)?;
    Ok(Box::new(stream))
}

pub(super) fn connect_request(proxy: &ProxyRoute, host: &str, port: u16) -> Zeroizing<String> {
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut request = Zeroizing::new(format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n"
    ));
    if let Some((username, password)) = &proxy.auth {
        let pair = Zeroizing::new(format!("{username}:{}", password.expose_secret()));
        let credentials = Zeroizing::new(STANDARD.encode(pair.as_bytes()));
        request.push_str("Proxy-Authorization: Basic ");
        request.push_str(&credentials);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    request
}

pub(super) fn parse_connect_status(response: &[u8]) -> Option<u16> {
    // The proxy controls the entire response and may echo credentials in it.
    // Only retain a validated numeric status; never display its text or headers.
    let status_line = response
        .split(|byte| *byte == b'\n')
        .next()
        .and_then(|line| line.strip_suffix(b"\r"));
    status_line.and_then(|line| {
        let rest = line
            .strip_prefix(b"HTTP/1.0 ")
            .or_else(|| line.strip_prefix(b"HTTP/1.1 "))?;
        if rest.len() < 4
            || rest[3] != b' '
            || !(b'1'..=b'5').contains(&rest[0])
            || !rest[1..3].iter().all(u8::is_ascii_digit)
            || !rest[4..]
                .iter()
                .all(|byte| *byte == b'\t' || (*byte >= b' ' && *byte != 0x7f))
        {
            return None;
        }
        Some(
            u16::from(rest[0] - b'0') * 100
                + u16::from(rest[1] - b'0') * 10
                + u16::from(rest[2] - b'0'),
        )
    })
}

fn check_connect_response(response: &[u8]) -> Result<(), NetError> {
    match parse_connect_status(response) {
        Some(200) => Ok(()),
        Some(407) => Err(NetError::Proxy(
            "proxy authentication required or rejected".into(),
        )),
        Some(code) => Err(NetError::Proxy(format!(
            "proxy refused the tunnel (HTTP {code})"
        ))),
        None => Err(NetError::Proxy("invalid HTTP proxy response".into())),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    use super::*;
    use crate::secrets::SecretValue;

    fn route(port: u16, auth: bool) -> ProxyRoute {
        ProxyRoute {
            kind: ProxyKind::HttpConnect,
            host: "127.0.0.1".into(),
            port,
            auth: auth.then(|| ("alice".into(), SecretValue::new("s3cret".into()))),
        }
    }

    #[test]
    fn connect_request_asks_the_proxy_to_resolve_the_target() {
        let request = connect_request(&route(8080, true), "imap.example.com", 993);
        assert!(request.starts_with(
            "CONNECT imap.example.com:993 HTTP/1.1\r\nHost: imap.example.com:993\r\n"
        ));
        assert!(request.contains("Proxy-Authorization: Basic YWxpY2U6czNjcmV0\r\n"));
        assert!(request.ends_with("\r\n\r\n"));
        assert!(connect_request(&route(8080, false), "::1", 993).starts_with("CONNECT [::1]:993 "));
    }

    #[test]
    fn only_a_200_response_opens_the_tunnel() {
        assert!(check_connect_response(b"HTTP/1.1 200 Connection established\r\n\r\n").is_ok());
        assert!(check_connect_response(b"HTTP/1.0 200 OK\r\n\r\n").is_ok());
        assert!(matches!(
            check_connect_response(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n"),
            Err(NetError::Proxy(reason)) if reason.contains("authentication")
        ));
        assert!(check_connect_response(b"HTTP/1.1 403 Forbidden\r\n\r\n").is_err());
        assert!(check_connect_response(b"SSH-2.0-OpenSSH\r\n\r\n").is_err());
    }

    #[test]
    fn connect_rejections_discard_reason_phrases_and_headers() {
        for code in [100, 199, 201, 301, 403, 407, 502, 599] {
            let response = format!(
                "HTTP/1.1 {code} private-password-marker\r\nProxy-Authorization: private-password-marker\r\n\r\n"
            );
            let expected = if code == 407 {
                "proxy authentication required or rejected".to_owned()
            } else {
                format!("proxy refused the tunnel (HTTP {code})")
            };
            assert_eq!(
                check_connect_response(response.as_bytes()),
                Err(NetError::Proxy(expected))
            );
        }
        // HTTP reason phrases can contain non-UTF-8 bytes; none are retained.
        assert_eq!(
            check_connect_response(b"HTTP/1.1 502 private-password-marker\xff\r\n\r\n"),
            Err(NetError::Proxy(
                "proxy refused the tunnel (HTTP 502)".into()
            ))
        );
    }

    #[test]
    fn malformed_connect_status_never_becomes_a_tunnel_or_display_text() {
        for response in [
            b"private-password-marker\r\n\r\n".as_slice(),
            b"HTTP/1.private-password-marker 200 OK\r\n\r\n",
            b"HTTP/2.0 200 private-password-marker\r\n\r\n",
            b"HTTP/1.1 200private-password-marker\r\n\r\n",
            b"HTTP/1.1 2000 private-password-marker\r\n\r\n",
            b"HTTP/1.1 20x private-password-marker\r\n\r\n",
            b"HTTP/1.1 099 private-password-marker\r\n\r\n",
            b"HTTP/1.1 600 private-password-marker\r\n\r\n",
            b"HTTP/1.1  200 private-password-marker\r\n\r\n",
            b"HTTP/1.1 200\tprivate-password-marker\r\n\r\n",
            b"HTTP/1.1 200 private-password-marker\x00\r\n\r\n",
            b"HTTP/1.1 200 private-password-marker\n\r\n\r\n",
            b"HTTP/1.1 2\xff0 private-password-marker\r\n\r\n",
            b"HTTP/1.1 200",
            b"",
        ] {
            assert_eq!(
                check_connect_response(response),
                Err(NetError::Proxy("invalid HTTP proxy response".into()))
            );
        }
    }

    #[tokio::test]
    async fn tunnel_keeps_bytes_sent_right_after_the_response() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let proxy = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            assert_eq!(line, "CONNECT imap.example.com:143 HTTP/1.1\r\n");
            while line != "\r\n" {
                line.clear();
                socket.read_line(&mut line).await.unwrap();
            }
            // The greeting arrives in the same write as the response headers.
            socket
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\n\r\n* OK IMAP ready\r\n")
                .await
                .unwrap();
        });

        let mut stream = connect(&route(port, false), "imap.example.com", 143)
            .await
            .unwrap();
        let mut greeting = String::new();
        stream.read_to_string(&mut greeting).await.unwrap();
        assert_eq!(greeting, "* OK IMAP ready\r\n");
        proxy.await.unwrap();
    }

    #[tokio::test]
    async fn refused_proxy_is_an_error_not_a_direct_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        assert!(matches!(
            connect(&route(port, false), "imap.example.com", 143).await,
            Err(NetError::Proxy(_))
        ));
    }
}
