//! Server notifications follow the application default route.
//!
//! With a custom proxy, a target found only on a private network is still
//! reached directly. That is decided before connecting and is never a fallback
//! after a proxy failure. An HTTPS name is resolved by the proxy, because a
//! polluted local answer would otherwise defeat it and TLS authenticates the
//! name either way. Cleartext targets only ever use a locally checked address.

use super::*;
use std::io::{Error, ErrorKind, Result};
use url::Url;

/// Leave most of the connection budget to the proxy when local DNS is silent.
const LOOKUP_BUDGET: Duration = Duration::from_secs(2);

/// The route of one delivery attempt. Opaque, so hosts never see its credentials.
#[derive(Clone)]
pub struct NotificationRoute(NetRoute);

impl NotificationRoute {
    pub(crate) fn new(route: NetRoute) -> Self {
        Self(route)
    }

    pub fn is_proxied(&self) -> bool {
        self.0.proxy.is_some()
    }
}

#[derive(Debug, PartialEq)]
enum Path {
    Direct(Vec<SocketAddr>),
    /// The proxy resolves the name. The caller authenticates it with TLS.
    ProxyByName(String),
    ProxyByAddress(Vec<SocketAddr>),
}

/// A direct or tunnelled byte stream for one notification request.
pub trait NotificationStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> NotificationStream for T {}

/// Opens one connection for a notification. An HTTPS caller must authenticate
/// the original hostname over this stream. `PermissionDenied` means that the
/// hosted policy forbids the target, the proxy or custom proxies altogether.
pub async fn connect_notification(
    route: &NotificationRoute,
    target: &Url,
) -> Result<Box<dyn NotificationStream>> {
    let (Some(host), Some(port), "http" | "https") = (
        target.host_str(),
        target.port_or_known_default(),
        target.scheme(),
    ) else {
        return Err(ErrorKind::InvalidInput.into());
    };
    let proxy = route.0.proxy.as_ref();
    let lookup = lookup_addresses(host, port);
    let resolved = if proxy.is_some() && authenticated_name(target).is_some() {
        timeout(LOOKUP_BUDGET, lookup)
            .await
            .unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()))
    } else {
        lookup.await
    };
    // Apply the policy in force after DNS completes.
    let policy = outbound_policy();
    let path = policy.notification_path(proxy.is_some(), target, resolved)?;
    policy.open_notification(proxy, path, port).await
}

fn authenticated_name(target: &Url) -> Option<&str> {
    target.domain().filter(|_| target.scheme() == "https")
}

impl OutboundPolicy {
    fn allows_private_name(&self, host: &str) -> bool {
        matches!(self, Self::Hosted { allowed_private_hosts, .. } if allowed_private_hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(bare_host(host))))
    }

    fn allows_notification_address(&self, target: &url::Url, ip: IpAddr) -> bool {
        let Self::Hosted {
            allowed_private_hosts,
            ..
        } = self
        else {
            return false;
        };
        let Some(host) = target.host_str() else {
            return false;
        };
        let ip = ip.to_canonical();
        if fake_ip(ip) {
            return target.scheme() == "https" && target.domain().is_some();
        }
        // Shared carrier space requires an explicit notification host grant.
        if let IpAddr::V4(ip) = ip
            && matches!(ip.octets(), [100, 64..=127, _, _])
        {
            return allowed_private_hosts
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(bare_host(host)));
        }
        self.allows_address(host, ip)
    }

    fn notification_path(
        &self,
        proxied: bool,
        target: &Url,
        resolved: Result<Vec<SocketAddr>>,
    ) -> Result<Path> {
        let name = authenticated_name(target).filter(|_| proxied);
        let resolved = match (resolved, name) {
            (Ok(found), _) if !found.is_empty() => found,
            // A name the owner listed as private must not leak to the proxy.
            (_, Some(name)) if !self.allows_private_name(name) => {
                return Ok(Path::ProxyByName(name.to_owned()));
            }
            (found, _) => found?,
        };
        let mut allowed =
            checked_addresses(resolved, |ip| self.allows_notification_address(target, ip))?;
        let external = |addr: &SocketAddr| {
            let ip = addr.ip().to_canonical();
            images::public_ip(ip) || fake_ip(ip)
        };
        if !proxied || !allowed.iter().any(external) {
            return Ok(Path::Direct(allowed));
        }
        if let Some(name) = name {
            return Ok(Path::ProxyByName(name.to_owned()));
        }
        allowed.retain(external);
        Ok(Path::ProxyByAddress(allowed))
    }

    async fn open_notification(
        &self,
        proxy: Option<&ProxyRoute>,
        path: Path,
        port: u16,
    ) -> Result<Box<dyn NotificationStream>> {
        let hosts = match path {
            Path::Direct(addresses) => return Ok(Box::new(connect_checked(&addresses).await?)),
            Path::ProxyByName(name) => vec![name],
            Path::ProxyByAddress(addresses) => {
                addresses.iter().map(|addr| addr.ip().to_string()).collect()
            }
        };
        let (
            Some(proxy),
            Self::Hosted {
                allow_custom_proxies: true,
                ..
            },
        ) = (proxy, self)
        else {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "custom outbound proxies are disabled by server policy",
            ));
        };
        let mut result = Err(Error::other("no reachable tunnel target"));
        for host in hosts {
            let stream = self.connect_tcp(&proxy.host, proxy.port).await?;
            result = proxy::tunnel(stream, proxy, &host, port)
                .await
                .map(|stream| Box::new(stream) as Box<dyn NotificationStream>)
                .map_err(|error| Error::other(error.to_string()));
            if result.is_ok() {
                break;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::test_support::{dead_port, fake_http_connect, fake_socks5, proxy_route};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn notification_address_checks_use_the_scheme_and_the_exact_host() {
        let explicit = OutboundPolicy::Hosted {
            allow_private_outbound: false,
            allowed_private_hosts: Arc::from(["notify".into(), "100.64.0.5".into()]),
            allow_custom_proxies: false,
        };
        let broad = OutboundPolicy::Hosted {
            allow_private_outbound: true,
            allowed_private_hosts: Arc::from([]),
            allow_custom_proxies: false,
        };
        let http = url::Url::parse("http://notify:8443/path").unwrap();
        let https = url::Url::parse("https://notify:8443/path").unwrap();
        let other = url::Url::parse("https://other:8443/path").unwrap();
        for addr in [
            "198.18.0.1",
            "198.19.255.255",
            "2001:2::1",
            "::ffff:198.18.0.1",
        ] {
            let ip = addr.parse::<IpAddr>().unwrap();
            let literal =
                url::Url::parse(&format!("https://{}", SocketAddr::new(ip, 8443))).unwrap();
            assert!(explicit.allows_notification_address(&https, ip));
            assert!(!explicit.allows_notification_address(&http, ip));
            assert!(!broad.allows_notification_address(&literal, ip));
        }
        for addr in ["100.64.0.0", "100.127.255.255", "::ffff:100.64.0.5"] {
            let ip = addr.parse().unwrap();
            assert!(explicit.allows_notification_address(&http, ip));
            assert!(!explicit.allows_notification_address(&other, ip));
            assert!(!broad.allows_notification_address(&https, ip));
            assert!(!explicit.allows_address("notify", ip));
            assert!(!images::public_ip(ip));
        }
        let literal = url::Url::parse("http://100.64.0.5:8080").unwrap();
        assert!(explicit.allows_notification_address(&literal, "100.64.0.5".parse().unwrap()));
        for addr in [
            "169.254.169.254",
            "fe80::1",
            "fd00:ec2::254",
            "::ffff:169.254.169.254",
        ] {
            assert!(!broad.allows_notification_address(&https, addr.parse().unwrap()));
        }

        let select = |target: &url::Url, ips: &[&str]| {
            let addresses = ips
                .iter()
                .map(|ip| SocketAddr::new(ip.parse().unwrap(), 8443))
                .collect();
            checked_addresses(addresses, |ip| {
                explicit.allows_notification_address(target, ip)
            })
        };
        let mapped = ["198.18.0.1", "2001:2::1"];
        assert_eq!(
            select(&http, &mapped).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(select(&https, &mapped).unwrap().len(), 2);
        assert_eq!(
            select(&http, &[]).unwrap_err().kind(),
            std::io::ErrorKind::AddrNotAvailable
        );
        let mixed = [
            "198.18.0.1",
            "fd12::1",
            "169.254.169.254",
            "192.168.1.2",
            "2001:2::1",
        ];
        let accepted = select(&http, &mixed).unwrap();
        assert_eq!(accepted.len(), 2);
        assert!(accepted.contains(&"[fd12::1]:8443".parse().unwrap()));
        assert!(accepted.contains(&"192.168.1.2:8443".parse().unwrap()));
    }

    fn hosted(private: &[&str], custom: bool) -> OutboundPolicy {
        OutboundPolicy::Hosted {
            allow_private_outbound: false,
            allowed_private_hosts: private.iter().map(|host| (*host).to_owned()).collect(),
            allow_custom_proxies: custom,
        }
    }

    #[test]
    fn proxied_targets_choose_their_path_before_connecting() {
        let policy = hosted(&["ntfy.home", "100.64.0.5"], true);
        let path = |target: &str, ips: &[&str]| {
            let target = Url::parse(target).unwrap();
            let resolved = ips
                .iter()
                .map(|ip| SocketAddr::new(ip.parse().unwrap(), 443))
                .collect();
            policy.notification_path(true, &target, Ok(resolved))
        };
        let addresses = |ips: &[&str]| -> Vec<SocketAddr> {
            ips.iter()
                .map(|ip| SocketAddr::new(ip.parse().unwrap(), 443))
                .collect()
        };
        let name = || Path::ProxyByName("push.example".into());
        // Public, mapped by a local TUN proxy, mixed or missing: the proxy resolves it.
        for ips in [
            &["8.8.8.8"][..],
            &["198.18.0.9"],
            &["8.8.8.8", "10.0.0.1"],
            &[],
        ] {
            assert_eq!(path("https://push.example/x", ips).unwrap(), name());
        }
        // Cleartext never leaves without a checked public address.
        assert_eq!(
            path("http://push.example/x", &["10.0.0.1", "8.8.8.8"]).unwrap(),
            Path::ProxyByAddress(addresses(&["8.8.8.8"]))
        );
        assert_eq!(
            path("https://8.8.8.8/x", &["8.8.8.8"]).unwrap(),
            Path::ProxyByAddress(addresses(&["8.8.8.8"]))
        );
        for (target, ip) in [
            ("https://ntfy.home/", "192.168.1.9"),
            ("http://ntfy.home/", "192.168.1.9"),
            ("http://100.64.0.5/", "100.64.0.5"),
        ] {
            assert_eq!(path(target, &[ip]).unwrap(), Path::Direct(addresses(&[ip])));
        }
        for (target, ip) in [
            ("https://push.example/", "10.0.0.1"),
            ("https://push.example/", "169.254.169.254"),
            ("https://ntfy.home/", "169.254.169.254"),
            ("https://ntfy.home/", "fd00:ec2::254"),
            ("http://push.example/", "198.18.0.9"),
            ("https://198.18.0.9/", "198.18.0.9"),
        ] {
            let error = path(target, &[ip]).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::PermissionDenied, "{target} {ip}");
        }
        // Only an authenticated, unlisted name may be left to the proxy.
        for (target, by_name) in [
            ("https://push.example/", true),
            ("http://push.example/", false),
            ("https://ntfy.home/", false),
        ] {
            let target = Url::parse(target).unwrap();
            let failed = || Err(ErrorKind::TimedOut.into());
            let proxied = policy.notification_path(true, &target, failed());
            assert_eq!(proxied.is_ok(), by_name, "{target}");
            assert!(policy.notification_path(false, &target, failed()).is_err());
        }
    }

    #[tokio::test]
    async fn both_proxy_kinds_tunnel_by_name_and_never_fall_back() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = listener.local_addr().unwrap().port();
        let (socks, socks_log) = fake_socks5(upstream).await;
        let (http, http_log) = fake_http_connect(upstream).await;
        let by_name = || Path::ProxyByName("push.example".into());
        let policy = hosted(&["127.0.0.1"], true);
        for (kind, port) in [(ProxyKind::Socks5, socks), (ProxyKind::HttpConnect, http)] {
            let route = proxy_route(kind, port);
            let (client, server) = tokio::join!(
                policy.open_notification(route.proxy.as_ref(), by_name(), 443),
                listener.accept()
            );
            let (mut client, mut server) = (client.unwrap(), server.unwrap().0);
            client.write_u8(17).await.unwrap();
            assert_eq!(server.read_u8().await.unwrap(), 17);
        }
        assert_eq!(*socks_log.lock().unwrap(), ["push.example:443"]);
        assert_eq!(
            *http_log.lock().unwrap(),
            ["CONNECT push.example:443 HTTP/1.1"]
        );

        let dead = proxy_route(ProxyKind::HttpConnect, dead_port().await);
        let checked = || Path::ProxyByAddress(vec![listener.local_addr().unwrap()]);
        for path in [by_name(), checked()] {
            let result = policy
                .open_notification(dead.proxy.as_ref(), path, upstream)
                .await;
            assert_ne!(result.err().unwrap().kind(), ErrorKind::PermissionDenied);
        }
        // Neither a disabled feature nor an unlisted private proxy is contacted.
        let live = proxy_route(ProxyKind::HttpConnect, http);
        for policy in [hosted(&["127.0.0.1"], false), hosted(&[], true)] {
            let result = policy
                .open_notification(live.proxy.as_ref(), by_name(), 443)
                .await;
            assert_eq!(result.err().unwrap().kind(), ErrorKind::PermissionDenied);
        }
        assert_eq!(http_log.lock().unwrap().len(), 1);
        let direct = timeout(Duration::from_millis(100), listener.accept()).await;
        assert!(direct.is_err(), "a failed proxy must not connect directly");
    }

    #[tokio::test]
    async fn checked_addresses_reach_the_proxy_without_a_name() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (port, log) = fake_http_connect(listener.local_addr().unwrap().port()).await;
        let route = proxy_route(ProxyKind::HttpConnect, port);
        let path = Path::ProxyByAddress(vec!["8.8.8.8:80".parse().unwrap()]);
        hosted(&["127.0.0.1"], true)
            .open_notification(route.proxy.as_ref(), path, 80)
            .await
            .unwrap();
        assert_eq!(*log.lock().unwrap(), ["CONNECT 8.8.8.8:80 HTTP/1.1"]);
    }
}
