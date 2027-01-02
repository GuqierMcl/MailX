//! Resolve once, then give the connector only the checked address snapshot.
use super::{ImageFetchError, public_ip};
use crate::net::{BoxedStream, NetError, NetRoute};
use hyper_util::client::legacy::connect::{HttpConnector, dns::Name};
use std::{
    future::{Ready, ready},
    io,
    net::{IpAddr, SocketAddr},
    task::{Context, Poll},
    time::Duration,
};
use tower_service::Service;
use url::Url;

const MAX_RESOLVED_ADDRESSES: usize = 64;
const MAX_CANDIDATES: usize = 16;
const HAPPY_EYEBALLS_DELAY: Duration = Duration::from_millis(300);

#[derive(Debug, PartialEq, Eq)]
pub(in crate::net) enum Target {
    PinnedDirect(Vec<IpAddr>),
    PinnedViaProxy(Vec<IpAddr>),
    ProxyDomain,
}

pub(crate) fn local_hostname(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    !host.contains('.')
        || ["localhost", "local", "lan", "internal", "home.arpa"]
            .iter()
            .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}

pub(super) async fn target(route: &NetRoute, url: &Url) -> Result<Target, ImageFetchError> {
    target_with_options(route, url, true).await
}

/// Resolves and validates a target URL for unconditional public-network egress
/// (never consulting `OutboundPolicy::allows_address`).
///
/// When `require_image_proxy_consent` is `false` (used only for active
/// user-confirmed actions such as RFC 8058 One-Click unsubscribe), a custom
/// proxy may tunnel the target domain without requiring the passive remote-image
/// `image_proxy_dns` toggle.
pub(in crate::net) async fn target_with_options(
    route: &NetRoute,
    url: &Url,
    require_image_proxy_consent: bool,
) -> Result<Target, ImageFetchError> {
    let policy = crate::net::outbound_policy();
    target_with_policy(route, url, require_image_proxy_consent, &policy).await
}

/// Policy-injected counterpart of [`target_with_options`] so tests can verify
/// unconditional SSRF blocking without mutating process-global state.
pub(in crate::net) async fn target_with_policy(
    route: &NetRoute,
    url: &Url,
    require_image_proxy_consent: bool,
    policy: &crate::net::OutboundPolicy,
) -> Result<Target, ImageFetchError> {
    let host = url
        .host_str()
        .ok_or(ImageFetchError::TargetBlocked)?
        .trim_matches(['[', ']']);
    let port = url
        .port_or_known_default()
        .ok_or(ImageFetchError::TargetBlocked)?;
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !public_ip(ip) {
            return Err(ImageFetchError::TargetBlocked);
        }
        return if route.resolve_proxy_for(host, port, policy).is_some() {
            if require_image_proxy_consent && !(route.system_proxy || route.image_proxy_dns) {
                return Err(ImageFetchError::ProxyPolicyRequired);
            }
            Ok(Target::PinnedViaProxy(vec![ip]))
        } else {
            Ok(Target::PinnedDirect(vec![ip]))
        };
    }
    if local_hostname(host) {
        return Err(ImageFetchError::TargetBlocked);
    }
    let uses_proxy = route.resolve_proxy_for(host, port, policy).is_some();
    if uses_proxy {
        if require_image_proxy_consent && !(route.system_proxy || route.image_proxy_dns) {
            return Err(ImageFetchError::ProxyPolicyRequired);
        }
        // The user selected this proxy (or OS system proxy) as the resolver.
        // A local lookup would both leak the target and say nothing about the
        // proxy's final address. Both HTTPS and HTTP (after HTTPS upgrade fails)
        // are allowed for non-local domains; private IP literals and local
        // hostnames are already rejected above.
        if matches!(policy, crate::net::OutboundPolicy::AllowAll) {
            return Ok(Target::ProxyDomain);
        }
    }
    let addresses: Vec<_> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| ImageFetchError::Dns)?
        .take(MAX_RESOLVED_ADDRESSES)
        .map(|address| address.ip())
        .collect();
    let checked = resolved_targets(url, &addresses)?;
    if uses_proxy {
        Ok(Target::PinnedViaProxy(checked))
    } else {
        Ok(Target::PinnedDirect(checked))
    }
}

use crate::net::fake_ip;

pub(in crate::net) fn resolved_targets(
    url: &Url,
    addresses: &[IpAddr],
) -> Result<Vec<IpAddr>, ImageFetchError> {
    let tls_domain = url.scheme() == "https" && matches!(url.host(), Some(url::Host::Domain(_)));
    let mut candidates = Vec::new();
    for &ip in addresses.iter().take(MAX_RESOLVED_ADDRESSES) {
        // The known TUN mapping exception requires a named HTTPS origin. TLS
        // authenticates that origin, not the mapping's ultimate public address —
        // which is equally true on a self-hosted server behind the same proxy.
        if (public_ip(ip) || (tls_domain && fake_ip(ip))) && !candidates.contains(&ip) {
            candidates.push(ip);
            if candidates.len() == MAX_CANDIDATES {
                break;
            }
        }
    }
    if candidates.is_empty() {
        Err(ImageFetchError::TargetBlocked)
    } else {
        Ok(candidates)
    }
}

#[derive(Clone)]
struct PinnedResolver {
    host: String,
    addresses: Vec<SocketAddr>,
}

impl Service<Name> for PinnedResolver {
    type Response = std::vec::IntoIter<SocketAddr>;
    type Error = io::Error;
    type Future = Ready<Result<Self::Response, Self::Error>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, name: Name) -> Self::Future {
        // This resolver has no OS/network resolver and cannot follow another
        // hostname. Hyper handles address-family racing within this snapshot.
        ready(if name.as_str() == self.host {
            Ok(self.addresses.clone().into_iter())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unbound image host",
            ))
        })
    }
}

pub(in crate::net) async fn connect_target(
    route: &NetRoute,
    url: &Url,
    target: Target,
) -> Result<BoxedStream, ImageFetchError> {
    let host = url
        .host_str()
        .ok_or(ImageFetchError::TargetBlocked)?
        .trim_matches(['[', ']']);
    let port = url
        .port_or_known_default()
        .ok_or(ImageFetchError::TargetBlocked)?;
    match target {
        Target::ProxyDomain => crate::net::connect(route, host, port)
            .await
            .map_err(network_error),
        Target::PinnedViaProxy(addresses) => {
            let ip = addresses.first().ok_or(ImageFetchError::TargetBlocked)?;
            // Only an already checked public literal (or Hosted-policy resolved public IP) enters this branch.
            crate::net::connect(route, &ip.to_string(), port)
                .await
                .map_err(network_error)
        }
        Target::PinnedDirect(addresses) => connect_pinned(url, addresses).await,
    }
}

async fn connect_pinned(url: &Url, addresses: Vec<IpAddr>) -> Result<BoxedStream, ImageFetchError> {
    let resolver = PinnedResolver {
        host: url
            .host_str()
            .ok_or(ImageFetchError::TargetBlocked)?
            .to_owned(),
        addresses: addresses
            .into_iter()
            .map(|ip| SocketAddr::new(ip, 0))
            .collect(),
    };
    let mut connector = HttpConnector::new_with_resolver(resolver);
    connector.enforce_http(false);
    connector.set_connect_timeout(Some(crate::net::CONNECT_TIMEOUT));
    connector.set_happy_eyeballs_timeout(Some(HAPPY_EYEBALLS_DELAY));
    let uri = url
        .as_str()
        .parse()
        .map_err(|_| ImageFetchError::TargetBlocked)?;
    let stream = connector
        .call(uri)
        .await
        .map_err(|_| ImageFetchError::Connect)?;
    Ok(Box::new(stream.into_inner()))
}

pub(in crate::net) fn network_error(error: NetError) -> ImageFetchError {
    match error {
        NetError::Connect(_) => ImageFetchError::Connect,
        NetError::Proxy(_) => ImageFetchError::Proxy,
        NetError::Tls(_) | NetError::Certificate(_) => ImageFetchError::Tls,
        NetError::Timeout => ImageFetchError::Timeout,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::types::ProxyKind;
    use crate::net::test_support;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    // macOS only configures 127.0.0.1 on lo0, so connecting to 127.0.0.2 hangs
    // instead of being refused and the fallback never gets a chance to run.
    #[cfg_attr(target_os = "macos", ignore = "lo0 has no 127.0.0.2 alias")]
    #[tokio::test]
    async fn pinned_connector_uses_the_snapshot_and_falls_back_within_address_family() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!(
            "https://not-in-dns.invalid:{}/image",
            listener.local_addr().unwrap().port()
        ))
        .unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.write_all(b"pinned").await.unwrap();
        });
        // Bypass only target policy in this connector test: both test addresses
        // are local, while production passes exclusively validated candidates.
        let mut stream = tokio::time::timeout(
            Duration::from_secs(5),
            connect_pinned(
                &url,
                vec!["127.0.0.2".parse().unwrap(), "127.0.0.1".parse().unwrap()],
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(bytes, b"pinned");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn pinned_connector_falls_back_between_address_families() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!(
            "https://dual-stack.invalid:{}/image",
            listener.local_addr().unwrap().port()
        ))
        .unwrap();
        let connected = tokio::time::timeout(
            Duration::from_secs(5),
            connect_pinned(
                &url,
                vec!["::1".parse().unwrap(), "127.0.0.1".parse().unwrap()],
            ),
        )
        .await
        .unwrap();
        assert!(connected.is_ok());
        assert!(listener.accept().await.is_ok());
    }

    #[tokio::test]
    async fn trusted_proxies_receive_the_unresolved_domain_and_tls_checks_original_name() {
        for (kind, valid_name) in [
            (ProxyKind::Socks5, true),
            (ProxyKind::HttpConnect, true),
            (ProxyKind::Socks5, false),
            (ProxyKind::HttpConnect, false),
        ] {
            let certificate_name = if valid_name {
                "images.example.invalid"
            } else {
                "wrong.example.invalid"
            };
            let tls = test_support::TestTls::for_names(&[certificate_name]);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let upstream = listener.local_addr().unwrap().port();
            let acceptor = tokio_rustls::TlsAcceptor::from(tls.server);
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                if let Ok(mut stream) = acceptor.accept(stream).await {
                    let _ = stream.write_all(b"tls").await;
                }
            });
            let (port, record) = match kind {
                ProxyKind::Socks5 => test_support::fake_socks5(upstream).await,
                ProxyKind::HttpConnect => test_support::fake_http_connect(upstream).await,
            };
            let mut route = test_support::proxy_route(kind, port);
            route.image_proxy_dns = true;
            let url = Url::parse("https://images.example.invalid/image").unwrap();
            let checked = target(&route, &url).await.unwrap();
            assert_eq!(checked, Target::ProxyDomain);
            let stream = connect_target(&route, &url, checked).await.unwrap();
            let upgraded =
                crate::net::upgrade_tls_with(stream, "images.example.invalid", tls.client)
                    .await
                    .map_err(network_error);
            if valid_name {
                let mut stream = upgraded.unwrap();
                let mut bytes = [0; 3];
                stream.read_exact(&mut bytes).await.unwrap();
                assert_eq!(&bytes, b"tls");
            } else {
                assert!(matches!(upgraded, Err(ImageFetchError::Tls)));
            }
            assert!(record.lock().unwrap()[0].contains("images.example.invalid:443"));
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn proxy_policy_allows_http_blocks_local_names_and_never_falls_back() {
        let mut route =
            test_support::proxy_route(ProxyKind::HttpConnect, test_support::dead_port().await);
        let https = Url::parse("https://unresolvable.example.invalid/image").unwrap();
        let http = Url::parse("http://images.example.invalid/a").unwrap();
        assert_eq!(
            target(&route, &https).await.unwrap_err(),
            ImageFetchError::ProxyPolicyRequired
        );
        assert_eq!(
            target(&route, &http).await.unwrap_err(),
            ImageFetchError::ProxyPolicyRequired
        );
        route.image_proxy_dns = true;
        // Both HTTPS and HTTP remote images are allowed over a permitted proxy.
        assert_eq!(target(&route, &http).await.unwrap(), Target::ProxyDomain);
        for value in [
            "https://localhost/a",
            "http://localhost/a",
            "https://thing.local/a",
            "https://local./a",
            "https://metadata.google.internal/a",
            "https://127.0.0.1/a",
            "http://127.0.0.1/a",
            "https://[::1]/a",
            "http://10.0.0.1/a",
        ] {
            assert_eq!(
                target(&route, &Url::parse(value).unwrap())
                    .await
                    .unwrap_err(),
                ImageFetchError::TargetBlocked,
                "{value}"
            );
        }
        let checked = target(&route, &https).await.unwrap();
        assert!(matches!(
            connect_target(&route, &https, checked).await,
            Err(ImageFetchError::Proxy)
        ));

        // System proxy mode allows both HTTPS and HTTP remote images automatically.
        let mut sys_route = NetRoute::system(true);
        sys_route.system_proxy_override = Some(std::sync::Arc::new(
            crate::net::system_proxy::SystemProxyConfig {
                https: Some(crate::net::system_proxy::SystemProxyEntry {
                    kind: ProxyKind::HttpConnect,
                    host: "127.0.0.1".into(),
                    port: test_support::dead_port().await,
                    auth: None,
                }),
                ..crate::net::system_proxy::SystemProxyConfig::default()
            },
        ));
        assert_eq!(
            target(&sys_route, &https).await.unwrap(),
            Target::ProxyDomain
        );
        assert_eq!(
            target(&sys_route, &http).await.unwrap(),
            Target::ProxyDomain
        );
        assert_eq!(
            target(&sys_route, &Url::parse("http://127.0.0.1/a").unwrap())
                .await
                .unwrap_err(),
            ImageFetchError::TargetBlocked
        );
    }

    #[tokio::test]
    async fn http_image_over_proxy_falls_back_from_https_upgrade_to_http() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 128, 255, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let png_bytes = png.into_inner();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = listener.local_addr().unwrap().port();
        let reply_bytes = png_bytes.clone();
        // First connection (HTTPS upgrade attempt on port 443) gets closed immediately;
        // second connection (plain HTTP on port 80) receives the PNG.
        let server = tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.unwrap();
            let _ = first.shutdown().await;
            drop(first);

            let (mut second, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            let mut byte = [0u8; 1];
            while !req.ends_with(b"\r\n\r\n") {
                if second.read_exact(&mut byte).await.is_err() {
                    break;
                }
                req.push(byte[0]);
            }
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reply_bytes.len()
            );
            second.write_all(header.as_bytes()).await.unwrap();
            second.write_all(&reply_bytes).await.unwrap();
            let _ = second.shutdown().await;
        });

        let (proxy_port, record) = test_support::fake_http_connect(upstream).await;
        let mut route = test_support::proxy_route(ProxyKind::HttpConnect, proxy_port);
        route.image_proxy_dns = true;

        let fetched = super::super::fetch(&route, "http://cdn.example.invalid/logo.png".into())
            .await
            .unwrap();
        assert_eq!(fetched.mime_type, "image/png");
        assert_eq!(fetched.bytes, png_bytes);

        let tunnels = record.lock().unwrap().clone();
        assert_eq!(tunnels.len(), 2);
        assert!(tunnels[0].contains("cdn.example.invalid:443"));
        assert!(tunnels[1].contains("cdn.example.invalid:80"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn system_proxy_domain_bypass_stays_direct_even_when_connecting_by_ip() {
        let proxy_cfg = crate::net::system_proxy::SystemProxyConfig {
            http: Some(crate::net::system_proxy::SystemProxyEntry {
                kind: ProxyKind::HttpConnect,
                host: "127.0.0.1".into(),
                port: 1, // unreachable proxy port
                auth: None,
            }),
            bypass: vec!["*.bypassed.invalid".into()],
            ..crate::net::system_proxy::SystemProxyConfig::default()
        };
        let mut route = NetRoute::system(true);
        route.system_proxy_override = Some(std::sync::Arc::new(proxy_cfg));

        let proxied = Url::parse("https://cdn.example.invalid/a.png").unwrap();
        assert_eq!(target(&route, &proxied).await.unwrap(), Target::ProxyDomain);

        // Domain matching OS bypass rule must NOT return ProxyDomain (returns PinnedDirect
        // when local DNS resolves, e.g. under Fake-IP TUN, or Dns when NXDOMAIN).
        let bypassed = Url::parse("https://img.bypassed.invalid/a.png").unwrap();
        match target(&route, &bypassed).await {
            Ok(Target::PinnedDirect(_)) | Err(ImageFetchError::Dns) => {}
            other => panic!(
                "expected bypassed domain to stay direct (PinnedDirect or Dns), got {other:?}"
            ),
        }

        // A direct pinned target (from a domain bypass rule) connects directly via `connect_pinned`
        // rather than re-checking `resolve_proxy_for` against the resolved IP and hitting the proxy.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let direct_url = Url::parse(&format!(
            "http://img.bypassed.invalid:{}/a.png",
            addr.port()
        ))
        .unwrap();
        let accept = tokio::spawn(async move { listener.accept().await.is_ok() });
        let stream = connect_target(&route, &direct_url, Target::PinnedDirect(vec![addr.ip()]))
            .await
            .unwrap();
        drop(stream);
        assert!(accept.await.unwrap());
    }
}
