//! Outbound connections for mail protocols.
//!
//! Every connection follows the account's route: direct TCP, or a SOCKS5 /
//! HTTP CONNECT proxy that resolves the target host name itself. A proxy
//! failure is reported as such and never falls back to a direct connection.
//! TLS is verified against the operating system trust store.
//!
//! rustls is the TLS stack. Some mail servers only offer cipher suites rustls
//! deliberately omits (finite-field DHE, static RSA key exchange); IMAP and
//! SMTP connections to them fall back to the operating system library through
//! `with_tls_fallback`, over the same route, only when the server rejects
//! every parameter rustls offered.
//!
//! IMAP, SMTP and a configured self-hosted Exchange endpoint may also accept
//! one certificate the user trusted for that account endpoint, identified by
//! its SHA-256 fingerprint (`certificate`). Other connections (Exchange
//! discovery, OAuth, images, translation, AI) never do.

pub(crate) mod certificate;
mod happy_eyeballs;
pub(crate) mod http;
pub(crate) mod images;
#[cfg(test)]
mod live_tls;
pub mod probe;
mod proxy;
pub(crate) mod system_proxy;
#[cfg(test)]
pub(crate) mod test_support;

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use rustls::client::Resumption;
use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::ServerName;
use rustls::{AlertDescription, ClientConfig};
use rustls_platform_verifier::BuilderVerifierExt;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_native_tls::native_tls;
use tokio_rustls::TlsConnector;

use crate::accounts::types::ProxyKind;
use crate::secrets::SecretValue;
#[cfg(test)]
use certificate::CertificateProblem;
use certificate::MailVerifier;
pub(crate) use certificate::{CertificateDetails, CertificatePin};

/// Initial connection budget from docs/architecture/mail-sync.md §2.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// A byte stream a protocol client can run over: plain TCP, a proxy tunnel, or TLS on either.
pub(crate) trait MailStream: AsyncRead + AsyncWrite + Unpin + Send + fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + fmt::Debug> MailStream for T {}

pub(crate) type BoxedStream = Box<dyn MailStream>;

#[derive(Clone, Debug)]
pub(crate) struct ProxyRoute {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub auth: Option<(String, SecretValue)>,
}

impl ProxyRoute {
    /// The same proxy with the same sign-in.
    fn same(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.host == other.host
            && self.port == other.port
            && match (&self.auth, &other.auth) {
                (None, None) => true,
                (Some((user, password)), Some((other_user, other_password))) => {
                    user == other_user && password.expose_secret() == other_password.expose_secret()
                }
                _ => false,
            }
    }
}

/// Whether a connection opened over one of these could have been opened over
/// the other.
pub(crate) fn same_proxy(one: Option<&ProxyRoute>, other: Option<&ProxyRoute>) -> bool {
    match (one, other) {
        (None, None) => true,
        (Some(one), Some(other)) => one.same(other),
        _ => false,
    }
}

/// How to reach a server. `Default` connects directly.
#[derive(Clone, Debug, Default)]
pub(crate) struct NetRoute {
    pub proxy: Option<ProxyRoute>,
    /// Resolve static OS proxy + bypass rules dynamically per target `(host, port)`.
    pub system_proxy: bool,
    /// Consent for remote image target DNS at the active proxy.
    /// Mail protocol connections do not consume this image-only permission.
    pub image_proxy_dns: bool,
    /// Test-only deterministic OS proxy snapshot override (race-free across parallel tests).
    #[cfg(test)]
    pub system_proxy_override: Option<Arc<system_proxy::SystemProxyConfig>>,
}

impl NetRoute {
    /// Route that follows OS static proxy settings (with automatic loopback bypass
    /// and Hosted-mode direct bypass).
    pub(crate) fn system(for_images: bool) -> Self {
        Self {
            proxy: None,
            system_proxy: true,
            image_proxy_dns: for_images,
            #[cfg(test)]
            system_proxy_override: None,
        }
    }

    /// Resolves the effective proxy for `(host, port)` under `policy`.
    /// Returns `None` when the connection should go direct.
    pub(crate) fn resolve_proxy_for(
        &self,
        host: &str,
        port: u16,
        policy: &OutboundPolicy,
    ) -> Option<ProxyRoute> {
        if let Some(proxy) = &self.proxy {
            return Some(proxy.clone());
        }
        if !self.system_proxy || matches!(policy, OutboundPolicy::Hosted { .. }) {
            return None;
        }
        #[cfg(test)]
        if let Some(override_cfg) = &self.system_proxy_override {
            return override_cfg.resolve_for_target(host, port);
        }
        system_proxy::resolve_for_target(host, port)
    }

    /// The proxy a connection opened right now would use.
    pub(crate) fn proxy_now(&self, host: &str, port: u16) -> Option<ProxyRoute> {
        self.resolve_proxy_for(host, port, &outbound_policy())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NetError {
    /// The direct connection failed or timed out, or the stream was closed or
    /// reset before the TLS handshake finished.
    Connect(String),
    /// The proxy refused, failed authentication, or could not reach the target.
    Proxy(String),
    /// The TLS handshake or certificate verification failed.
    Tls(String),
    /// The system refused the server certificate of an IMAP or SMTP endpoint.
    /// The user may decide to trust exactly this certificate for the account.
    Certificate(Box<CertificateDetails>),
    Timeout,
}

/// Reason recorded when the server and rustls share no compatible TLS version,
/// cipher suite, or handshake signature verification support. Kept inside
/// `Tls` so every existing mapping treats it as a TLS failure.
const TLS_INCOMPATIBLE: &str = "no TLS parameters in common with the server";

/// Generic sanitized reason recorded for TLS handshake or verification errors.
const TLS_HANDSHAKE_FAILED: &str = "handshake or certificate verification failed";

/// Internal marker recorded when an unpinned platform TLS handshake fails.
/// Displays identically to [`TLS_HANDSHAKE_FAILED`], while letting
/// [`with_tls_fallback`] run one isolated certificate-inspection pass.
const PLATFORM_TLS_UNPINNED_FAILED: &str = "platform handshake or certificate verification failed";

/// Reason recorded when the stream was closed or reset before the TLS
/// handshake finished. Reported as a connection failure, not a TLS one.
const TLS_TRANSPORT_CLOSED: &str = "connection closed during TLS handshake";

/// Next recovery step [`with_tls_fallback`] may take after an attempt fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TlsFallbackStep {
    /// Server shared no compatible TLS parameters or handshake signature
    /// support with rustls; retry once on `Platform`.
    RetryOnPlatform,
    /// Unpinned `Platform` handshake failed; probe the presented certificate
    /// once without returning an open stream or sending credentials.
    InspectPlatformCertificate,
    /// Certificate refusal described by `PlatformInspectCertificate`.
    CertificateDescribed,
}

impl NetError {
    /// Classifies how [`with_tls_fallback`] should react to this network error.
    pub(crate) fn tls_fallback_step(&self) -> Option<TlsFallbackStep> {
        match self {
            Self::Tls(reason) if reason == TLS_INCOMPATIBLE => {
                Some(TlsFallbackStep::RetryOnPlatform)
            }
            Self::Tls(reason) if reason == PLATFORM_TLS_UNPINNED_FAILED => {
                Some(TlsFallbackStep::InspectPlatformCertificate)
            }
            Self::Certificate(_) => Some(TlsFallbackStep::CertificateDescribed),
            _ => None,
        }
    }

    /// The server rejected every TLS version and cipher suite rustls offered,
    /// or rustls could not verify the handshake signature of an otherwise
    /// accepted certificate. Certificate refusal, timeout and connection
    /// failures never qualify.
    pub(crate) fn is_tls_incompatible(&self) -> bool {
        self.tls_fallback_step() == Some(TlsFallbackStep::RetryOnPlatform)
    }
}

impl fmt::Display for NetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(reason) => write!(formatter, "connection failed: {reason}"),
            Self::Proxy(reason) => write!(formatter, "proxy failed: {reason}"),
            Self::Tls(reason) if reason == PLATFORM_TLS_UNPINNED_FAILED => {
                write!(formatter, "TLS failed: {TLS_HANDSHAKE_FAILED}")
            }
            Self::Tls(reason) => write!(formatter, "TLS failed: {reason}"),
            Self::Certificate(_) => {
                formatter.write_str("TLS failed: server certificate not trusted")
            }
            Self::Timeout => formatter.write_str("connection timed out"),
        }
    }
}

/// Process-wide outbound address policy. The desktop uses its account routes
/// directly. The server checks both the target and any configured proxy.
#[derive(Debug, Clone)]
pub enum OutboundPolicy {
    AllowAll,
    Hosted {
        allow_private_outbound: bool,
        allowed_private_hosts: Arc<[String]>,
        allow_custom_proxies: bool,
    },
}

static OUTBOUND_POLICY: RwLock<OutboundPolicy> = RwLock::new(OutboundPolicy::AllowAll);

pub fn set_outbound_policy(policy: OutboundPolicy) {
    *OUTBOUND_POLICY.write().expect("outbound policy lock") = policy;
}

fn outbound_policy() -> OutboundPolicy {
    OUTBOUND_POLICY
        .read()
        .expect("outbound policy lock")
        .clone()
}

fn bare_host(host: &str) -> &str {
    host.trim_matches(['[', ']']).trim_end_matches('.')
}

/// Address ranges a local TUN proxy hands out for names it resolves itself
/// (Clash/Mihomo and sing-box defaults). They are only meaningful together with
/// a hostname the proxy maps; TLS then authenticates the name, not the address.
pub(crate) fn fake_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.octets()[0] == 198 && matches!(ip.octets()[1], 18 | 19),
        IpAddr::V6(ip) => ip.segments()[..3] == [0x2001, 2, 0],
    }
}

impl OutboundPolicy {
    fn allows_address(&self, host: &str, ip: IpAddr) -> bool {
        let Self::Hosted {
            allow_private_outbound,
            allowed_private_hosts,
            ..
        } = self
        else {
            return true;
        };
        let ip = ip.to_canonical();
        if images::public_ip(ip) {
            return true;
        }

        // A TUN proxy maps every name it resolves to its fake-IP range. The
        // connection is still authenticated by the hostname, so a named target is
        // accepted here; a literal fake-IP address is not, because nothing would
        // authenticate what it stands for. Unrelated to link-local/metadata
        // addresses, which are never accepted as resolved targets.
        if fake_ip(ip) && host.parse::<IpAddr>().is_err() {
            return true;
        }

        // The allowlist and broad LAN opt-in never include link-local or known
        // cloud metadata addresses, including EC2's IPv6 ULA endpoint.
        let private = match ip {
            IpAddr::V4(ip) => ip.is_private() || ip.is_loopback(),
            IpAddr::V6(ip) => {
                (ip.is_unique_local() || ip.is_loopback())
                    && ip.segments() != [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254]
            }
        };
        private
            && (*allow_private_outbound
                || allowed_private_hosts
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

    async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        let resolved = lookup_addresses(host, port).await?;
        checked_addresses(resolved, |ip| self.allows_address(host, ip))
    }

    async fn connect_tcp(&self, host: &str, port: u16) -> std::io::Result<TcpStream> {
        let addresses = self.resolve(host, port).await?;
        connect_checked(&addresses).await
    }
}

async fn lookup_addresses(host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
    Ok(
        tokio::net::lookup_host((host.trim_matches(['[', ']']), port))
            .await?
            .collect(),
    )
}

fn checked_addresses(
    resolved: Vec<SocketAddr>,
    allows: impl Fn(IpAddr) -> bool,
) -> std::io::Result<Vec<SocketAddr>> {
    if resolved.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "no socket addresses resolved",
        ));
    }
    let allowed: Vec<_> = resolved
        .into_iter()
        .filter(|addr| allows(addr.ip()))
        .collect();
    if allowed.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "target address is blocked by outbound network policy",
        ));
    }
    Ok(happy_eyeballs::interleave_addrs(&allowed))
}

async fn connect_checked(addresses: &[SocketAddr]) -> std::io::Result<TcpStream> {
    let stream = happy_eyeballs::connect_addrs(addresses).await?;
    configure_keepalive(&stream);
    Ok(stream)
}

/// Enables OS-level TCP keepalive probes (best-effort) so long-lived IMAP IDLE
/// and EWS streaming connections refresh NAT/proxy state and detect silent
/// disconnects quickly rather than hanging until application deadlines expire.
pub(super) fn configure_keepalive(stream: &TcpStream) {
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(60))
        .with_interval(Duration::from_secs(15));
    let _ = socket2::SockRef::from(stream).set_tcp_keepalive(&keepalive);
}

/// Connect to a checked address snapshot while the caller retains the original
/// hostname for HTTP and TLS verification.
pub async fn connect_outbound_tcp(host: &str, port: u16) -> std::io::Result<TcpStream> {
    outbound_policy().connect_tcp(host, port).await
}

/// Server notification transport only. The HTTPS caller must authenticate
/// the original hostname over this stream. Resolve once per attempt and
/// apply the current hosted policy after DNS completes.
pub async fn connect_notification_tcp(target: &url::Url) -> std::io::Result<TcpStream> {
    let (Some(host), Some(port), "http" | "https") = (
        target.host_str(),
        target.port_or_known_default(),
        target.scheme(),
    ) else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    let resolved = lookup_addresses(host, port).await?;
    let policy = outbound_policy();
    let addresses = checked_addresses(resolved, |ip| {
        policy.allows_notification_address(target, ip)
    })?;
    connect_checked(&addresses).await
}

/// Opens a plain stream to `host:port` along `route`.
pub(crate) async fn connect(
    route: &NetRoute,
    host: &str,
    port: u16,
) -> Result<BoxedStream, NetError> {
    connect_with_policy(route, host, port, &outbound_policy()).await
}

async fn connect_with_policy(
    route: &NetRoute,
    host: &str,
    port: u16,
    policy: &OutboundPolicy,
) -> Result<BoxedStream, NetError> {
    let attempt = async {
        let resolved_proxy = route.resolve_proxy_for(host, port, policy);
        let Some(proxy) = resolved_proxy.as_ref() else {
            return policy
                .connect_tcp(host, port)
                .await
                .map(|stream| Box::new(stream) as BoxedStream)
                .map_err(|error| NetError::Connect(error.to_string()));
        };
        if let OutboundPolicy::Hosted {
            allow_custom_proxies,
            ..
        } = policy
        {
            if !allow_custom_proxies {
                return Err(NetError::Proxy(
                    "custom outbound proxies are disabled by server policy".into(),
                ));
            }
            let targets = policy
                .resolve(host, port)
                .await
                .map_err(|error| NetError::Connect(error.to_string()))?;
            let mut result = Err(NetError::Proxy("no reachable tunnel target".into()));
            for target in targets {
                let stream = policy
                    .connect_tcp(&proxy.host, proxy.port)
                    .await
                    .map_err(|error| NetError::Proxy(error.to_string()))?;
                result = proxy::tunnel(stream, proxy, &target.ip().to_string(), port).await;
                if result.is_ok() {
                    break;
                }
            }
            result
        } else {
            proxy::connect(proxy, host, port).await
        }
    };
    timeout(CONNECT_TIMEOUT, attempt)
        .await
        .map_err(|_| NetError::Timeout)?
}

/// Which library performs a mail protocol TLS handshake. Chosen per endpoint by
/// `with_tls_fallback`, never by the account's brand or address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TlsStack {
    Rustls,
    /// Secure Transport on macOS, SChannel on Windows, OpenSSL elsewhere.
    /// Certificates are verified by the platform; TLS 1.2 is the floor.
    Platform,
    /// Diagnostic-only pass after an unpinned `Platform` handshake fails:
    /// reads the peer certificate to classify the rejection, drops the stream
    /// immediately without sending credentials, and always returns `Err`.
    PlatformInspectCertificate,
}

/// Runs a mail protocol TLS handshake for `host` with the requested stack.
/// `pin` is the certificate the user trusted for this account endpoint; it is
/// accepted even though the system refuses it. Any other refused certificate
/// fails as [`NetError::Certificate`] on the rustls stack, or after one
/// isolated inspection pass on the platform fallback stack.
pub(crate) async fn upgrade_tls_on(
    stream: BoxedStream,
    host: &str,
    stack: TlsStack,
    pin: Option<CertificatePin>,
) -> Result<BoxedStream, NetError> {
    match stack {
        TlsStack::Rustls => mail_handshake(stream, host, platform_verifier()?, pin).await,
        TlsStack::Platform => platform_handshake(stream, host, pin).await,
        TlsStack::PlatformInspectCertificate => {
            Err(platform_inspect_certificate(stream, host).await)
        }
    }
}

/// Test-only: the mail handshake with a test trust decision in place of the
/// operating system. There is deliberately no production counterpart.
#[cfg(test)]
pub(crate) async fn upgrade_mail_tls_with(
    stream: BoxedStream,
    host: &str,
    inner: Arc<dyn ServerCertVerifier>,
    pin: Option<CertificatePin>,
) -> Result<BoxedStream, NetError> {
    mail_handshake(stream, host, inner, pin).await
}

async fn mail_handshake(
    stream: BoxedStream,
    host: &str,
    inner: Arc<dyn ServerCertVerifier>,
    pin: Option<CertificatePin>,
) -> Result<BoxedStream, NetError> {
    Ok(Box::new(mail_tls_stream(stream, host, inner, pin).await?))
}

async fn mail_tls_stream(
    stream: BoxedStream,
    host: &str,
    inner: Arc<dyn ServerCertVerifier>,
    pin: Option<CertificatePin>,
) -> Result<tokio_rustls::client::TlsStream<BoxedStream>, NetError> {
    let share_resumption = pin.is_none();
    let verifier = Arc::new(MailVerifier::new(inner, pin));
    let config = mail_tls_config(verifier.clone(), share_resumption)?;
    match tls_handshake(stream, host, config).await {
        Ok(stream) => Ok(stream),
        Err(error) => {
            if let Some(details) = verifier.take_rejected() {
                return Err(NetError::Certificate(Box::new(details)));
            }
            if verifier.signature_incompatible() {
                return Err(NetError::Tls(TLS_INCOMPATIBLE.into()));
            }
            Err(error)
        }
    }
}

/// The self-hosted Exchange handshake: like a mail protocol handshake (a
/// refused certificate is described, a trusted one accepted by fingerprint),
/// and it returns the server certificate NTLM binds to.
pub(crate) async fn upgrade_mail_tls_with_peer_certificate(
    stream: BoxedStream,
    host: &str,
    pin: Option<CertificatePin>,
) -> Result<(BoxedStream, Vec<u8>), NetError> {
    let stream = mail_tls_stream(stream, host, platform_verifier()?, pin).await?;
    let certificate = peer_certificate(&stream)?;
    Ok((Box::new(stream), certificate))
}

fn peer_certificate(
    stream: &tokio_rustls::client::TlsStream<BoxedStream>,
) -> Result<Vec<u8>, NetError> {
    Ok(stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certificates| certificates.first())
        .ok_or_else(|| NetError::Tls("server certificate unavailable".into()))?
        .as_ref()
        .to_vec())
}

fn crypto_provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER
        .get_or_init(|| Arc::new(rustls::crypto::ring::default_provider()))
        .clone()
}

fn platform_verifier() -> Result<Arc<dyn ServerCertVerifier>, NetError> {
    static VERIFIER: OnceLock<Result<Arc<dyn ServerCertVerifier>, &'static str>> = OnceLock::new();
    VERIFIER
        .get_or_init(|| {
            rustls_platform_verifier::Verifier::new(crypto_provider())
                .map(|verifier| Arc::new(verifier) as Arc<dyn ServerCertVerifier>)
                .map_err(|_| "platform certificate verifier unavailable")
        })
        .clone()
        .map_err(|reason| NetError::Tls(reason.into()))
}

/// One configuration per mail handshake, so a refused certificate belongs to
/// exactly this connection. Unpinned handshakes share one resumption cache;
/// a pinned handshake never shares sessions, so a session that was accepted
/// only because of a pin cannot be resumed after the pin is removed.
fn mail_tls_config(
    verifier: Arc<MailVerifier>,
    share_resumption: bool,
) -> Result<Arc<ClientConfig>, NetError> {
    static SHARED: OnceLock<Resumption> = OnceLock::new();
    let mut config = ClientConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()
        .map_err(|_| NetError::Tls("TLS protocol configuration unavailable".into()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    if share_resumption {
        config.resumption = SHARED.get_or_init(Resumption::default).clone();
    }
    Ok(Arc::new(config))
}

/// TLS stack learned per mail endpoint (lower-case host, port) in this process.
fn learned_stacks() -> &'static Mutex<HashMap<(String, u16), TlsStack>> {
    static LEARNED: OnceLock<Mutex<HashMap<(String, u16), TlsStack>>> = OnceLock::new();
    LEARNED.get_or_init(Default::default)
}

fn learned_stack(key: &(String, u16)) -> Option<TlsStack> {
    learned_stacks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(key)
        .copied()
}

fn learn_stack(key: (String, u16), stack: TlsStack) {
    let mut stacks = learned_stacks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match stack {
        // A rustls success pins the endpoint against later downgrades.
        TlsStack::Rustls => {
            stacks.insert(key, TlsStack::Rustls);
        }
        // Platform fallback must never overwrite an already-recorded rustls success.
        TlsStack::Platform => {
            stacks.entry(key).or_insert(TlsStack::Platform);
        }
        // Diagnostic-only certificate inspection is never remembered as a stack.
        TlsStack::PlatformInspectCertificate => {}
    }
}

/// Runs one mail connection attempt (`attempt` connects along the account
/// route and performs the TLS handshake with the stack it is given).
///
/// An endpoint starts with rustls. Only if `step` reports `RetryOnPlatform` is
/// the whole attempt repeated once on the platform stack, which then serves
/// that endpoint for the rest of the process. If an unpinned platform
/// handshake itself fails (`InspectPlatformCertificate`), one isolated
/// `PlatformInspectCertificate` pass runs solely to surface
/// `NetError::Certificate` without returning a usable stream or sending
/// credentials; any non-certificate result falls back to the original platform
/// error. An endpoint that has completed a rustls attempt never falls back, so
/// a forged alert cannot downgrade a server known to work with rustls.
pub(crate) async fn with_tls_fallback<T, E, Fut>(
    host: &str,
    port: u16,
    mut attempt: impl FnMut(TlsStack) -> Fut,
    step: impl Fn(&E) -> Option<TlsFallbackStep>,
) -> Result<T, E>
where
    Fut: Future<Output = Result<T, E>>,
{
    let key = (host.to_ascii_lowercase(), port);
    let known = learned_stack(&key);
    let platform_error = match known {
        Some(TlsStack::Platform) => match attempt(TlsStack::Platform).await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        },
        _ => match attempt(TlsStack::Rustls).await {
            Ok(value) => {
                if known.is_none() {
                    learn_stack(key, TlsStack::Rustls);
                }
                return Ok(value);
            }
            Err(error)
                if known.is_none()
                    && step(&error) == Some(TlsFallbackStep::RetryOnPlatform)
                    && learned_stack(&key) != Some(TlsStack::Rustls) =>
            {
                match attempt(TlsStack::Platform).await {
                    Ok(value) => {
                        learn_stack(key, TlsStack::Platform);
                        return Ok(value);
                    }
                    Err(error) => error,
                }
            }
            Err(error) => return Err(error),
        },
    };
    if step(&platform_error) == Some(TlsFallbackStep::InspectPlatformCertificate)
        && learned_stack(&key) != Some(TlsStack::Rustls)
        && let Err(inspect_error) = attempt(TlsStack::PlatformInspectCertificate).await
        && step(&inspect_error) == Some(TlsFallbackStep::CertificateDescribed)
    {
        return Err(inspect_error);
    }
    Err(platform_error)
}

struct PlatformTlsRoots {
    /// Validated, deduplicated DER-encoded root CA certificates supplied by a
    /// mobile host (e.g. Android `X509TrustManager` user/enterprise CAs).
    extra_roots: Vec<Vec<u8>>,
    verified_connector: Option<Result<native_tls::TlsConnector, &'static str>>,
}

fn platform_tls_roots() -> &'static Mutex<PlatformTlsRoots> {
    static ROOTS: OnceLock<Mutex<PlatformTlsRoots>> = OnceLock::new();
    ROOTS.get_or_init(|| {
        Mutex::new(PlatformTlsRoots {
            extra_roots: Vec::new(),
            verified_connector: None,
        })
    })
}

fn build_native_tls_connector(
    pinned: bool,
    extra_roots: &[Vec<u8>],
) -> Result<native_tls::TlsConnector, &'static str> {
    let mut builder = native_tls::TlsConnector::builder();
    builder
        .min_protocol_version(Some(native_tls::Protocol::Tlsv12))
        .danger_accept_invalid_certs(pinned)
        .danger_accept_invalid_hostnames(pinned);
    if !pinned {
        for der in extra_roots {
            if let Ok(certificate) = native_tls::Certificate::from_der(der) {
                builder.add_root_certificate(certificate);
            }
        }
    }
    builder.build().map_err(|_| "platform TLS unavailable")
}

/// Installs DER-encoded root CA certificates into the platform TLS fallback
/// connector (used on Android to mirror `X509TrustManager` trust anchors into
/// vendored OpenSSL). Malformed DER blobs are ignored; duplicates are collapsed.
/// Returns the number of valid certificates retained.
pub fn install_platform_tls_root_certs(der_certificates: Vec<Vec<u8>>) -> usize {
    let mut accepted = Vec::new();
    for der in der_certificates {
        if !der.is_empty()
            && native_tls::Certificate::from_der(&der).is_ok()
            && !accepted.contains(&der)
        {
            accepted.push(der);
        }
    }
    let count = accepted.len();
    let mut state = platform_tls_roots()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.extra_roots = accepted;
    state.verified_connector = None;
    count
}

/// The platform connector. `pinned` skips the library's own verification;
/// the caller must then compare the peer certificate with the pin itself.
fn platform_tls_connector(pinned: bool) -> Result<tokio_native_tls::TlsConnector, NetError> {
    if pinned {
        type Slot = OnceLock<Result<native_tls::TlsConnector, &'static str>>;
        static PINNED: Slot = OnceLock::new();
        return PINNED
            .get_or_init(|| build_native_tls_connector(true, &[]))
            .clone()
            .map(tokio_native_tls::TlsConnector::from)
            .map_err(|reason| NetError::Tls(reason.into()));
    }
    let mut state = platform_tls_roots()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.verified_connector.is_none() {
        let built = build_native_tls_connector(false, &state.extra_roots);
        state.verified_connector = Some(built);
    }
    state
        .verified_connector
        .as_ref()
        .expect("connector initialized above")
        .clone()
        .map(tokio_native_tls::TlsConnector::from)
        .map_err(|reason| NetError::Tls(reason.into()))
}

/// Runs the platform TLS handshake. When `pin` is `None`, the operating system
/// verifies the certificate chain and hostname; a handshake failure returns
/// [`PLATFORM_TLS_UNPINNED_FAILED`] so [`with_tls_fallback`] can inspect the
/// refused certificate once. With a pin, only the exact trusted certificate is
/// accepted.
async fn platform_handshake(
    stream: BoxedStream,
    host: &str,
    pin: Option<CertificatePin>,
) -> Result<BoxedStream, NetError> {
    let connector = platform_tls_connector(pin.is_some())?;
    let handshake = connector.connect(host, stream);
    let stream = timeout(CONNECT_TIMEOUT, handshake)
        .await
        .map_err(|_| NetError::Timeout)?
        // Platform diagnostics can name peer certificates, like rustls ones.
        .map_err(|_| {
            if pin.is_none() {
                NetError::Tls(PLATFORM_TLS_UNPINNED_FAILED.into())
            } else {
                tls_handshake_error_message()
            }
        })?;
    if let Some(pin) = pin {
        let presented = stream
            .get_ref()
            .peer_certificate()
            .ok()
            .flatten()
            .and_then(|certificate| certificate.to_der().ok());
        match presented {
            Some(der) if CertificatePin::of(&der) == pin => {}
            Some(der) => {
                let verifier = platform_verifier().ok();
                return match certificate::describe_platform_rejected(
                    &der,
                    host,
                    verifier.as_deref(),
                    false,
                ) {
                    Some(details) => Err(NetError::Certificate(Box::new(details))),
                    None => Err(tls_handshake_error_message()),
                };
            }
            None => return Err(tls_handshake_error_message()),
        }
    }
    Ok(Box::new(stream))
}

/// Performs an unverified TLS 1.2+ platform handshake solely to read the leaf
/// certificate the server presented when [`platform_handshake`] rejected an
/// unpinned connection, then drops the stream immediately without returning it.
async fn platform_inspect_certificate(stream: BoxedStream, host: &str) -> NetError {
    let connector = match platform_tls_connector(true) {
        Ok(connector) => connector,
        Err(error) => return error,
    };
    let Ok(Ok(tls_stream)) = timeout(CONNECT_TIMEOUT, connector.connect(host, stream)).await else {
        return tls_handshake_error_message();
    };
    let presented = tls_stream
        .get_ref()
        .peer_certificate()
        .ok()
        .flatten()
        .and_then(|certificate| certificate.to_der().ok());
    drop(tls_stream);
    let Some(der) = presented else {
        return tls_handshake_error_message();
    };
    let verifier = platform_verifier().ok();
    match certificate::describe_platform_rejected(&der, host, verifier.as_deref(), true) {
        Some(details) => NetError::Certificate(Box::new(details)),
        None => tls_handshake_error_message(),
    }
}

/// Runs a TLS handshake for `host` over an established stream.
pub(crate) async fn upgrade_tls(stream: BoxedStream, host: &str) -> Result<BoxedStream, NetError> {
    handshake(stream, host, tls_config()?).await
}

/// EWS binds NTLM to the verified TLS server certificate. Capture it before
/// erasing the TLS stream type; the certificate belongs to this exact tunnel.
pub(crate) async fn upgrade_tls_with_peer_certificate(
    stream: BoxedStream,
    host: &str,
) -> Result<(BoxedStream, Vec<u8>), NetError> {
    let stream = tls_handshake(stream, host, tls_config()?).await?;
    let certificate = peer_certificate(&stream)?;
    Ok((Box::new(stream), certificate))
}

/// Test-only injection point: the same handshake with a test trust store.
/// There is deliberately no production counterpart.
#[cfg(test)]
pub(crate) async fn upgrade_tls_with(
    stream: BoxedStream,
    host: &str,
    config: Arc<ClientConfig>,
) -> Result<BoxedStream, NetError> {
    handshake(stream, host, config).await
}

async fn handshake(
    stream: BoxedStream,
    host: &str,
    config: Arc<ClientConfig>,
) -> Result<BoxedStream, NetError> {
    Ok(Box::new(tls_handshake(stream, host, config).await?))
}

async fn tls_handshake(
    stream: BoxedStream,
    host: &str,
    config: Arc<ClientConfig>,
) -> Result<tokio_rustls::client::TlsStream<BoxedStream>, NetError> {
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| NetError::Tls("invalid TLS server name".into()))?;
    let handshake = TlsConnector::from(config).connect(name, stream);
    let stream = timeout(CONNECT_TIMEOUT, handshake)
        .await
        .map_err(|_| NetError::Timeout)?
        .map_err(tls_handshake_error)?;
    Ok(stream)
}

fn tls_handshake_error(error: std::io::Error) -> NetError {
    let rustls_error = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>());
    // The transport closed before TLS completed: a proxy that cannot reach the
    // target after accepting the tunnel, a firewall or a network reset. It is
    // a connection failure, not a TLS configuration problem, and never a
    // reason to try the platform TLS stack.
    if rustls_error.is_none() && transport_dropped(error.kind()) {
        return NetError::Connect(TLS_TRANSPORT_CLOSED.into());
    }
    // rustls and platform diagnostics can contain names from peer certificates;
    // only the fact that negotiation found nothing in common is kept.
    let incompatible = rustls_error.is_some_and(|error| {
        matches!(
            error,
            rustls::Error::PeerIncompatible(_)
                | rustls::Error::AlertReceived(
                    AlertDescription::HandshakeFailure
                        | AlertDescription::InsufficientSecurity
                        | AlertDescription::ProtocolVersion
                )
        )
    });
    if incompatible {
        NetError::Tls(TLS_INCOMPATIBLE.into())
    } else {
        tls_handshake_error_message()
    }
}

/// I/O errors meaning the peer or something on the path closed or reset the
/// stream, as opposed to TLS rejecting what the server sent.
fn transport_dropped(kind: std::io::ErrorKind) -> bool {
    use std::io::ErrorKind;
    matches!(
        kind,
        ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::NotConnected
            | ErrorKind::WriteZero
    )
}

fn tls_handshake_error_message() -> NetError {
    NetError::Tls(TLS_HANDSHAKE_FAILED.into())
}

fn tls_config() -> Result<Arc<ClientConfig>, NetError> {
    static CONFIG: OnceLock<Result<Arc<ClientConfig>, &'static str>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            ClientConfig::builder_with_provider(crypto_provider())
                .with_safe_default_protocol_versions()
                .map_err(|_| "TLS protocol configuration unavailable")?
                .with_platform_verifier()
                .map(|builder| Arc::new(builder.with_no_client_auth()))
                .map_err(|_| "platform certificate verifier unavailable")
        })
        .clone()
        .map_err(|reason| NetError::Tls(reason.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_diagnostics_do_not_expose_peer_names_or_platform_details() {
        let certificate_error =
            rustls::Error::InvalidCertificate(rustls::CertificateError::NotValidForNameContext {
                expected: ServerName::try_from("expected.example".to_owned()).unwrap(),
                presented: vec!["private-password-marker.example".into()],
            });
        let general_error = rustls::Error::General("private-password-marker".into());
        for error in [
            std::io::Error::new(std::io::ErrorKind::InvalidData, certificate_error),
            std::io::Error::new(std::io::ErrorKind::InvalidData, general_error),
            std::io::Error::other("platform private-password-marker"),
        ] {
            // Prove the source actually contains the sensitive diagnostic.
            assert!(error.to_string().contains("private-password-marker"));
            let sanitized = tls_handshake_error(error);
            assert_eq!(
                sanitized.to_string(),
                "TLS failed: handshake or certificate verification failed"
            );
            assert!(!format!("{sanitized:?}").contains("private-password-marker"));
        }
    }

    #[test]
    fn only_negotiation_failures_count_as_tls_incompatible() {
        let wrap = |error: rustls::Error| {
            tls_handshake_error(std::io::Error::new(std::io::ErrorKind::InvalidData, error))
        };
        for error in [
            rustls::Error::AlertReceived(AlertDescription::HandshakeFailure),
            rustls::Error::AlertReceived(AlertDescription::InsufficientSecurity),
            rustls::Error::AlertReceived(AlertDescription::ProtocolVersion),
            rustls::Error::PeerIncompatible(rustls::PeerIncompatible::NoCipherSuitesInCommon),
        ] {
            let mapped = wrap(error.clone());
            assert!(mapped.is_tls_incompatible(), "{error:?}");
            assert!(matches!(mapped, NetError::Tls(_)), "{error:?}");
        }
        for error in [
            rustls::Error::AlertReceived(AlertDescription::BadCertificate),
            rustls::Error::AlertReceived(AlertDescription::UnknownCA),
            rustls::Error::InvalidCertificate(rustls::CertificateError::Expired),
            rustls::Error::General("handshake_failure".into()),
        ] {
            assert!(!wrap(error.clone()).is_tls_incompatible(), "{error:?}");
        }
        for error in [
            NetError::Timeout,
            NetError::Connect("refused".into()),
            NetError::Proxy("handshake failure".into()),
            tls_handshake_error(std::io::Error::other("platform")),
        ] {
            assert!(!error.is_tls_incompatible(), "{error:?}");
        }
    }

    #[test]
    fn transport_closed_during_handshake_is_a_connection_failure() {
        use std::io::{Error, ErrorKind};
        for kind in [
            ErrorKind::UnexpectedEof,
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::BrokenPipe,
            ErrorKind::NotConnected,
            ErrorKind::WriteZero,
        ] {
            let mapped = tls_handshake_error(Error::new(kind, "tls handshake eof"));
            assert_eq!(
                mapped,
                NetError::Connect(TLS_TRANSPORT_CLOSED.into()),
                "{kind:?}"
            );
            assert!(!mapped.is_tls_incompatible(), "{kind:?}");
        }
        // A rustls error stays a TLS failure whatever kind carries it.
        let alert = rustls::Error::AlertReceived(AlertDescription::HandshakeFailure);
        assert!(
            tls_handshake_error(Error::new(ErrorKind::UnexpectedEof, alert)).is_tls_incompatible()
        );
        let garbage = rustls::Error::InvalidMessage(rustls::InvalidMessage::InvalidContentType);
        assert!(matches!(
            tls_handshake_error(Error::new(ErrorKind::ConnectionReset, garbage)),
            NetError::Tls(_)
        ));
    }

    /// A server that accepts the TCP connection (or a proxy that accepts the
    /// tunnel) and closes it before answering the ClientHello must not read as
    /// a TLS configuration problem.
    #[tokio::test]
    async fn peer_closing_before_server_hello_is_a_connection_failure() {
        let tls = test_support::TestTls::for_names(&["mail.example.test"]);
        let (client, mut server) = tokio::io::duplex(4096);
        let closer = tokio::spawn(async move {
            let mut hello = [0_u8; 512];
            let _ = tokio::io::AsyncReadExt::read(&mut server, &mut hello).await;
            drop(server);
        });
        let result = upgrade_tls_with(Box::new(client), "mail.example.test", tls.client).await;
        closer.await.unwrap();
        assert!(
            matches!(&result, Err(NetError::Connect(reason)) if reason == TLS_TRANSPORT_CLOSED),
            "{:?}",
            result.err()
        );
    }

    /// Runs `with_tls_fallback` with scripted per-stack results and returns
    /// the stacks attempted, in order.
    async fn fallback(
        host: &str,
        rustls: Result<(), NetError>,
        platform: Result<(), NetError>,
    ) -> (Result<(), NetError>, Vec<TlsStack>) {
        fallback_with_inspect(host, rustls, platform, Err(tls_handshake_error_message())).await
    }

    async fn fallback_with_inspect(
        host: &str,
        rustls: Result<(), NetError>,
        platform: Result<(), NetError>,
        inspect: Result<(), NetError>,
    ) -> (Result<(), NetError>, Vec<TlsStack>) {
        let tried = Mutex::new(Vec::new());
        let result = with_tls_fallback(
            host,
            993,
            |stack| {
                tried.lock().unwrap().push(stack);
                let result = match stack {
                    TlsStack::Rustls => rustls.clone(),
                    TlsStack::Platform => platform.clone(),
                    TlsStack::PlatformInspectCertificate => inspect.clone(),
                };
                async move { result }
            },
            NetError::tls_fallback_step,
        )
        .await;
        (result, tried.into_inner().unwrap())
    }

    fn incompatible() -> Result<(), NetError> {
        Err(NetError::Tls(TLS_INCOMPATIBLE.into()))
    }

    fn unpinned_platform_failed() -> Result<(), NetError> {
        Err(NetError::Tls(PLATFORM_TLS_UNPINNED_FAILED.into()))
    }

    #[tokio::test]
    async fn public_internet_only_policy_blocks_private_targets_and_proxies() {
        let policy = OutboundPolicy::Hosted {
            allow_private_outbound: false,
            allowed_private_hosts: Arc::from([]),
            allow_custom_proxies: false,
        };
        for blocked in ["127.0.0.1", "10.0.0.1", "169.254.169.254", "::1"] {
            let err = connect_with_policy(&NetRoute::default(), blocked, 993, &policy)
                .await
                .unwrap_err();
            assert!(matches!(err, NetError::Connect(_)), "{blocked}: {err:?}");
        }
        let proxied = NetRoute {
            proxy: Some(ProxyRoute {
                kind: ProxyKind::Socks5,
                host: "8.8.8.8".into(),
                port: 1080,
                auth: None,
            }),
            ..NetRoute::default()
        };
        let err = connect_with_policy(&proxied, "imap.example.com", 993, &policy)
            .await
            .unwrap_err();
        assert!(matches!(err, NetError::Proxy(_)), "{err:?}");

        // Hosted policy always ignores OS system proxy settings.
        let mut system_route = NetRoute::system(false);
        system_route.system_proxy_override = Some(Arc::new(system_proxy::SystemProxyConfig {
            socks: Some(system_proxy::SystemProxyEntry {
                kind: ProxyKind::Socks5,
                host: "127.0.0.1".into(),
                port: 1080,
                auth: None,
            }),
            ..system_proxy::SystemProxyConfig::default()
        }));
        assert!(
            system_route
                .resolve_proxy_for("imap.example.com", 993, &policy)
                .is_none()
        );
    }

    #[tokio::test]
    async fn system_proxy_tunnels_external_hosts_and_never_falls_back_on_proxy_failure() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_port = upstream.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = upstream.accept().await.unwrap();
            stream.write_all(b"ok").await.unwrap();
        });

        let (socks_port, record) = test_support::fake_socks5(upstream_port).await;
        let mut route = NetRoute::system(false);
        route.system_proxy_override = Some(Arc::new(system_proxy::SystemProxyConfig {
            socks: Some(system_proxy::SystemProxyEntry {
                kind: ProxyKind::Socks5,
                host: "127.0.0.1".into(),
                port: socks_port,
                auth: None,
            }),
            bypass: vec!["*.corp.local".into()],
            ..system_proxy::SystemProxyConfig::default()
        }));

        let mut stream = connect_with_policy(
            &route,
            "imap.example.invalid",
            993,
            &OutboundPolicy::AllowAll,
        )
        .await
        .unwrap();
        let mut buf = [0u8; 2];
        stream.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ok");
        assert!(record.lock().unwrap()[0].contains("imap.example.invalid:993"));
        server.await.unwrap();

        // Bypassed host resolves directly (None).
        assert!(
            route
                .resolve_proxy_for("mail.corp.local", 993, &OutboundPolicy::AllowAll)
                .is_none()
        );

        // Dead OS proxy returns NetError::Proxy and NEVER falls back to direct TCP.
        let dead = test_support::dead_port().await;
        route.system_proxy_override = Some(Arc::new(system_proxy::SystemProxyConfig {
            https: Some(system_proxy::SystemProxyEntry {
                kind: ProxyKind::HttpConnect,
                host: "127.0.0.1".into(),
                port: dead,
                auth: None,
            }),
            ..system_proxy::SystemProxyConfig::default()
        }));
        let err = connect_with_policy(
            &route,
            "imap.example.invalid",
            993,
            &OutboundPolicy::AllowAll,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, NetError::Proxy(_)), "{err:?}");
    }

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

    #[test]
    fn hosted_policy_accepts_fake_ip_only_for_named_targets() {
        // A local TUN proxy resolves names into its fake-IP range. A named target
        // is authenticated by TLS, so it is allowed; a literal address is not.
        let policy = OutboundPolicy::Hosted {
            allow_private_outbound: false,
            allowed_private_hosts: Arc::from([]),
            allow_custom_proxies: false,
        };
        for name in ["imap.sina.com", "smtp.example.org", "IMAP.Example.COM."] {
            for addr in ["198.18.0.61", "198.19.255.254", "2001:2::1"] {
                assert!(
                    policy.allows_address(name, addr.parse().unwrap()),
                    "{name} -> {addr}"
                );
            }
        }
        for literal in ["198.18.0.61", "198.19.255.254", "2001:2::1"] {
            assert!(
                !policy.allows_address(literal, literal.parse().unwrap()),
                "{literal}"
            );
        }
        // Link-local and metadata ranges stay blocked even for named targets.
        for blocked in ["169.254.169.254", "fe80::1", "fd00:ec2::254"] {
            assert!(
                !policy.allows_address("imap.example.com", blocked.parse().unwrap()),
                "{blocked}"
            );
        }
    }

    #[tokio::test]
    async fn hosted_allowlist_permits_only_the_named_private_host_and_blocks_metadata() {
        let policy = OutboundPolicy::Hosted {
            allow_private_outbound: false,
            allowed_private_hosts: Arc::from(["127.0.0.1".into(), "imap.example".into()]),
            allow_custom_proxies: false,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let route = NetRoute::default();
        let _stream = connect_with_policy(&route, "127.0.0.1", port, &policy)
            .await
            .unwrap();
        listener.accept().await.unwrap();
        assert!(
            connect_with_policy(&route, "::1", port, &policy)
                .await
                .is_err()
        );
        let private = "10.0.0.1".parse().unwrap();
        assert!(policy.allows_address("IMAP.example.", private));
        assert!(!policy.allows_address("sub.imap.example", private));
        for addr in [
            "169.254.169.254",
            "::ffff:169.254.169.254",
            "fe80::1",
            "fd00:ec2::254",
        ] {
            let policy = OutboundPolicy::Hosted {
                allow_private_outbound: true,
                allowed_private_hosts: Arc::from([addr.into()]),
                allow_custom_proxies: true,
            };
            assert!(
                !policy.allows_address(addr, addr.parse().unwrap()),
                "{addr}"
            );
        }
    }

    #[tokio::test]
    async fn fallback_retries_once_and_remembers_the_platform_stack() {
        use TlsStack::{Platform, Rustls};
        let host = "Fallback-Learns.example";
        let (result, tried) = fallback(host, incompatible(), Ok(())).await;
        assert!(result.is_ok());
        assert_eq!(tried, [Rustls, Platform]);
        // Learned per endpoint, case-insensitively: no second rustls attempt.
        let (result, tried) = fallback("fallback-learns.example", incompatible(), Ok(())).await;
        assert!(result.is_ok());
        assert_eq!(tried, [Platform]);
    }

    #[tokio::test]
    async fn fallback_keeps_rustls_when_it_ever_worked_or_the_failure_is_not_negotiation() {
        use TlsStack::{Platform, Rustls};
        let (_, tried) = fallback("fallback-sticky.example", Ok(()), Ok(())).await;
        assert_eq!(tried, [Rustls]);
        let (result, tried) = fallback("fallback-sticky.example", incompatible(), Ok(())).await;
        assert!(result.unwrap_err().is_tls_incompatible());
        assert_eq!(tried, [Rustls]);

        for error in [
            NetError::Tls("handshake or certificate verification failed".into()),
            NetError::Timeout,
            NetError::Proxy("refused".into()),
        ] {
            let (result, tried) =
                fallback("fallback-other.example", Err(error.clone()), Ok(())).await;
            assert_eq!(result, Err(error));
            assert_eq!(tried, [Rustls]);
        }

        // A failed retry teaches nothing: the next connection starts on rustls.
        let (result, tried) = fallback(
            "fallback-fails.example",
            incompatible(),
            Err(NetError::Timeout),
        )
        .await;
        assert_eq!(result, Err(NetError::Timeout));
        assert_eq!(tried, [Rustls, Platform]);
        let (_, tried) = fallback(
            "fallback-fails.example",
            incompatible(),
            Err(NetError::Timeout),
        )
        .await;
        assert_eq!(tried, [Rustls, Platform]);
    }

    #[tokio::test]
    async fn concurrent_rustls_success_blocks_and_never_loses_to_platform_fallback() {
        use TlsStack::{Platform, Rustls};
        use tokio::sync::oneshot;

        // Case 1: both start with no learned stack; A succeeds on rustls before B
        // finishes its failing rustls attempt -> B must not retry on Platform.
        let host1 = "fallback-race-block.example";
        let (b_started_tx, b_started_rx) = oneshot::channel();
        let (a_done_tx, a_done_rx) = oneshot::channel();
        let b_tried = Arc::new(Mutex::new(Vec::new()));
        let b_tried_task = b_tried.clone();
        let b_started = Mutex::new(Some(b_started_tx));
        let a_done = Mutex::new(Some(a_done_rx));
        let task_b = tokio::spawn(async move {
            with_tls_fallback(
                host1,
                993,
                move |stack| {
                    b_tried_task.lock().unwrap().push(stack);
                    let started = b_started.lock().unwrap().take();
                    let wait = a_done.lock().unwrap().take();
                    async move {
                        if let Some(tx) = started {
                            let _ = tx.send(());
                        }
                        if let Some(rx) = wait {
                            let _ = rx.await;
                        }
                        match stack {
                            Rustls => incompatible(),
                            Platform => Ok(()),
                            TlsStack::PlatformInspectCertificate => unreachable!(),
                        }
                    }
                },
                NetError::tls_fallback_step,
            )
            .await
        });
        b_started_rx.await.unwrap();
        let (a_res, a_tried) = fallback(host1, Ok(()), Ok(())).await;
        assert!(a_res.is_ok());
        assert_eq!(a_tried, [Rustls]);
        let _ = a_done_tx.send(());
        let b_res = task_b.await.unwrap();
        assert!(b_res.unwrap_err().is_tls_incompatible());
        assert_eq!(*b_tried.lock().unwrap(), [Rustls]);

        // Case 2: B already entered its Platform retry when A succeeds on rustls ->
        // B's Platform success must never overwrite the recorded Rustls stack.
        let host2 = "fallback-race-no-overwrite.example";
        let (b_in_platform_tx, b_in_platform_rx) = oneshot::channel();
        let (allow_b_tx, allow_b_rx) = oneshot::channel();
        let b_in_platform = Mutex::new(Some(b_in_platform_tx));
        let allow_b = Mutex::new(Some(allow_b_rx));
        let task_b = tokio::spawn(async move {
            with_tls_fallback(
                host2,
                993,
                move |stack| {
                    let signal = (stack == Platform)
                        .then(|| b_in_platform.lock().unwrap().take())
                        .flatten();
                    let wait = (stack == Platform)
                        .then(|| allow_b.lock().unwrap().take())
                        .flatten();
                    async move {
                        match stack {
                            Rustls => incompatible(),
                            Platform => {
                                if let Some(tx) = signal {
                                    let _ = tx.send(());
                                }
                                if let Some(rx) = wait {
                                    let _ = rx.await;
                                }
                                Ok(())
                            }
                            TlsStack::PlatformInspectCertificate => unreachable!(),
                        }
                    }
                },
                NetError::tls_fallback_step,
            )
            .await
        });
        b_in_platform_rx.await.unwrap();
        let (a_res, a_tried) = fallback(host2, Ok(()), Ok(())).await;
        assert!(a_res.is_ok());
        assert_eq!(a_tried, [Rustls]);
        let _ = allow_b_tx.send(());
        assert!(task_b.await.unwrap().is_ok());

        // Subsequent connections must stay pinned to Rustls.
        let (after, tried) = fallback(host2, incompatible(), Ok(())).await;
        assert!(after.unwrap_err().is_tls_incompatible());
        assert_eq!(tried, [Rustls]);
    }

    #[tokio::test]
    async fn unpinned_platform_tls_failure_inspects_certificate_without_learning_platform() {
        use TlsStack::{Platform, PlatformInspectCertificate, Rustls};

        let described = CertificateDetails::describe(b"x", CertificateProblem::NameMismatch);
        let cert_err = Err(NetError::Certificate(Box::new(described.clone())));

        // Rustls incompatible -> unpinned Platform failure -> PlatformInspectCertificate
        // surfaces the refused certificate without caching Platform.
        let host = "fallback-inspect-cert.example";
        let (result, tried) = fallback_with_inspect(
            host,
            incompatible(),
            unpinned_platform_failed(),
            cert_err.clone(),
        )
        .await;
        assert_eq!(result, cert_err);
        assert_eq!(tried, [Rustls, Platform, PlatformInspectCertificate]);
        assert_eq!(learned_stack(&(host.to_owned(), 993)), None);

        // If inspection cannot describe a certificate (e.g. TLS 1.0 or timeout), the
        // original Platform error is returned with the standard sanitized Display text.
        let host_plain = "fallback-inspect-plain.example";
        for inspect_outcome in [
            Err(tls_handshake_error_message()),
            Err(NetError::Timeout),
            Ok(()), // Defensive: Ok from an inspect pass is never accepted.
        ] {
            let (result, tried) = fallback_with_inspect(
                host_plain,
                incompatible(),
                unpinned_platform_failed(),
                inspect_outcome,
            )
            .await;
            let err = result.unwrap_err();
            assert_eq!(
                err.to_string(),
                "TLS failed: handshake or certificate verification failed"
            );
            assert_eq!(tried, [Rustls, Platform, PlatformInspectCertificate]);
        }

        // Once Platform was learned for an endpoint, a subsequent unpinned Platform
        // failure (e.g. after removing a pin or rotating to a mismatched cert) still
        // inspects and reports the certificate.
        let host_learned = "fallback-learned-inspect.example";
        let (ok, tried) = fallback(host_learned, incompatible(), Ok(())).await;
        assert!(ok.is_ok());
        assert_eq!(tried, [Rustls, Platform]);
        let (result, tried) = fallback_with_inspect(
            host_learned,
            incompatible(),
            unpinned_platform_failed(),
            cert_err.clone(),
        )
        .await;
        assert_eq!(result, cert_err);
        assert_eq!(tried, [Platform, PlatformInspectCertificate]);
    }
}

#[cfg(test)]
mod certificate_tests {
    use super::test_support::TestTls;
    use super::*;
    use rustls::RootCertStore;
    use rustls::client::WebPkiServerVerifier;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Serves one TLS handshake for `names` and answers a single byte, then
    /// returns the client side result and the served certificate pin.
    async fn handshake(
        names: &[&str],
        dialled: &str,
        trusted_roots: bool,
        pin: impl FnOnce(CertificatePin) -> Option<CertificatePin>,
    ) -> (Result<(), NetError>, CertificatePin) {
        let tls = TestTls::for_names(names);
        let (client, server) = tokio::io::duplex(16 * 1024);
        let acceptor = tokio_rustls::TlsAcceptor::from(tls.server.clone());
        let server = tokio::spawn(async move {
            if let Ok(mut stream) = acceptor.accept(server).await {
                let mut byte = [0];
                if stream.read_exact(&mut byte).await.is_ok() {
                    let _ = stream.write_all(&byte).await;
                }
            }
        });
        let certificate = tls.certificate.clone();
        let mut roots = RootCertStore::empty();
        if trusted_roots {
            roots.add(certificate.clone()).unwrap();
        }
        let inner: Arc<dyn ServerCertVerifier> = if trusted_roots {
            WebPkiServerVerifier::builder_with_provider(Arc::new(roots), crypto_provider())
                .build()
                .unwrap()
        } else {
            // An empty trust store refuses every certificate as unknown.
            Arc::new(RefuseAll(
                WebPkiServerVerifier::builder_with_provider(
                    Arc::new({
                        let mut store = RootCertStore::empty();
                        store.add(certificate.clone()).unwrap();
                        store
                    }),
                    crypto_provider(),
                )
                .build()
                .unwrap(),
            ))
        };
        let served_pin = CertificatePin::of(certificate.as_ref());
        let result = async {
            let mut stream =
                upgrade_mail_tls_with(Box::new(client), dialled, inner, pin(served_pin.clone()))
                    .await?;
            stream.write_all(b"x").await.unwrap();
            let mut byte = [0];
            stream.read_exact(&mut byte).await.unwrap();
            Ok(())
        }
        .await;
        server.abort();
        (result, served_pin)
    }

    /// Refuses every chain as signed by an unknown authority, like a system
    /// trust store meeting a self-signed certificate, while still checking
    /// handshake signatures for real.
    #[derive(Debug)]
    struct RefuseAll(Arc<WebPkiServerVerifier>);

    impl ServerCertVerifier for RefuseAll {
        fn verify_server_cert(
            &self,
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &[rustls::pki_types::CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: rustls::pki_types::UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ))
        }
        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &rustls::pki_types::CertificateDer<'_>,
            dss: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            self.0.verify_tls12_signature(message, cert, dss)
        }
        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &rustls::pki_types::CertificateDer<'_>,
            dss: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            self.0.verify_tls13_signature(message, cert, dss)
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            self.0.supported_verify_schemes()
        }
    }

    #[tokio::test]
    async fn a_refused_certificate_is_described_for_the_user() {
        let (result, served) =
            handshake(&["*.example.test"], "imap.corp.example.test", true, |_| {
                None
            })
            .await;
        let Err(NetError::Certificate(details)) = result else {
            panic!("expected a certificate failure, got {result:?}");
        };
        assert_eq!(details.problem, CertificateProblem::NameMismatch);
        assert_eq!(details.names, ["*.example.test"]);
        assert_eq!(details.sha256, served.to_hex());
        // Diagnostics never carry the certificate names.
        let error = NetError::Certificate(details);
        assert!(!format!("{error} {error:?}").contains("example.test"));

        let (result, _) =
            handshake(&["mail.example.test"], "mail.example.test", false, |_| None).await;
        let Err(NetError::Certificate(details)) = result else {
            panic!("expected a certificate failure, got {result:?}");
        };
        assert_eq!(details.problem, CertificateProblem::UntrustedIssuer);
        assert!(details.self_signed);
    }

    #[tokio::test]
    async fn only_the_exact_trusted_certificate_is_accepted() {
        let (result, _) =
            handshake(&["*.example.test"], "imap.corp.example.test", true, Some).await;
        assert_eq!(result, Ok(()));
        let (result, _) = handshake(&["mail.example.test"], "mail.example.test", false, Some).await;
        assert_eq!(result, Ok(()));

        let other = CertificatePin::of(b"another certificate");
        let (result, _) = handshake(&["*.example.test"], "imap.corp.example.test", true, |_| {
            Some(other.clone())
        })
        .await;
        assert!(
            matches!(result, Err(NetError::Certificate(_))),
            "{result:?}"
        );

        // A certificate the system accepts needs no pin and ignores one.
        let (result, _) = handshake(&["mail.example.test"], "mail.example.test", true, |_| {
            Some(other.clone())
        })
        .await;
        assert_eq!(result, Ok(()));
    }

    #[tokio::test]
    async fn platform_tls_root_cert_injection_anchors_trust_and_preserves_name_and_pin_checks() {
        use chrono::{Datelike, Duration as ChronoDuration, Utc};

        let not_before_date = (Utc::now() - ChronoDuration::days(7)).date_naive();
        let leaf_not_after_date = (Utc::now() + ChronoDuration::days(30)).date_naive();
        let ca_not_after_date = (Utc::now() + ChronoDuration::days(365)).date_naive();
        let not_before = rcgen::date_time_ymd(
            not_before_date.year(),
            not_before_date.month() as u8,
            not_before_date.day() as u8,
        );
        let leaf_not_after = rcgen::date_time_ymd(
            leaf_not_after_date.year(),
            leaf_not_after_date.month() as u8,
            leaf_not_after_date.day() as u8,
        );
        let ca_not_after = rcgen::date_time_ymd(
            ca_not_after_date.year(),
            ca_not_after_date.month() as u8,
            ca_not_after_date.day() as u8,
        );

        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.distinguished_name = {
            let mut dn = rcgen::DistinguishedName::new();
            dn.push(rcgen::DnType::CommonName, "MailX Test Root CA");
            dn
        };
        ca_params.serial_number = Some(1u64.into());
        ca_params.not_before = not_before;
        ca_params.not_after = ca_not_after;
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
        ];
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();
        let ca_der = ca_cert.der().to_vec();
        let ca_issuer = rcgen::Issuer::new(ca_params, ca_key);

        let mut leaf_params =
            rcgen::CertificateParams::new(vec!["legacy.example.test".to_owned()]).unwrap();
        leaf_params.distinguished_name = {
            let mut dn = rcgen::DistinguishedName::new();
            dn.push(rcgen::DnType::CommonName, "legacy.example.test");
            dn
        };
        leaf_params.serial_number = Some(2u64.into());
        leaf_params.not_before = not_before;
        leaf_params.not_after = leaf_not_after;
        leaf_params.is_ca = rcgen::IsCa::NoCa;
        leaf_params.key_usages = vec![
            rcgen::KeyUsagePurpose::DigitalSignature,
            rcgen::KeyUsagePurpose::KeyEncipherment,
        ];
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf_cert = leaf_params.signed_by(&leaf_key, &ca_issuer).unwrap();
        let leaf_der = leaf_cert.der().clone();

        let server_cfg = Arc::new(
            rustls::ServerConfig::builder_with_provider(crypto_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![leaf_der.clone()],
                    rustls::pki_types::PrivateKeyDer::try_from(leaf_key.serialize_der()).unwrap(),
                )
                .unwrap(),
        );

        let try_platform = |dialled: &'static str, pin: Option<CertificatePin>| {
            let server_cfg = server_cfg.clone();
            async move {
                let (client, server) = tokio::io::duplex(16 * 1024);
                let acceptor = tokio_rustls::TlsAcceptor::from(server_cfg);
                let task = tokio::spawn(async move {
                    if let Ok(mut stream) = acceptor.accept(server).await {
                        let mut byte = [0];
                        if stream.read_exact(&mut byte).await.is_ok() {
                            let _ = stream.write_all(&byte).await;
                        }
                    }
                });
                let outcome = async {
                    let mut stream = platform_handshake(Box::new(client), dialled, pin).await?;
                    stream.write_all(b"p").await.unwrap();
                    let mut byte = [0];
                    stream.read_exact(&mut byte).await.unwrap();
                    Ok::<(), NetError>(())
                }
                .await;
                task.abort();
                outcome
            }
        };

        // Ensure clean starting state: without the CA installed, platform TLS refuses it.
        assert_eq!(install_platform_tls_root_certs(Vec::new()), 0);
        assert!(
            matches!(
                try_platform("legacy.example.test", None).await,
                Err(NetError::Tls(_))
            ),
            "untrusted CA should fail platform handshake"
        );

        // Malformed and duplicate DER inputs are filtered out; valid CA anchors trust.
        let installed = install_platform_tls_root_certs(vec![
            Vec::new(),
            b"not-valid-der".to_vec(),
            ca_der.clone(),
            ca_der.clone(),
        ]);
        assert_eq!(installed, 1);
        assert_eq!(try_platform("legacy.example.test", None).await, Ok(()));

        // Hostname verification remains strictly enforced even when the CA is trusted.
        assert!(matches!(
            try_platform("wrong.example.test", None).await,
            Err(NetError::Tls(_))
        ));

        // Through `with_tls_fallback`, an unpinned Platform hostname mismatch runs
        // `PlatformInspectCertificate` and reports NameMismatch with the served SANs,
        // without sending application bytes; trusting that fingerprint then succeeds.
        let fallback_host = "wrong.example.test";
        let fallback_port = 1993;
        let run_fallback = |pin: Option<CertificatePin>| {
            let server_cfg = server_cfg.clone();
            async move {
                with_tls_fallback(
                    fallback_host,
                    fallback_port,
                    |stack| {
                        let server_cfg = server_cfg.clone();
                        let pin = pin.clone();
                        async move {
                            if stack == TlsStack::Rustls {
                                return Err(NetError::Tls(TLS_INCOMPATIBLE.into()));
                            }
                            let (client, server) = tokio::io::duplex(16 * 1024);
                            let acceptor = tokio_rustls::TlsAcceptor::from(server_cfg);
                            let task = tokio::spawn(async move {
                                if let Ok(mut stream) = acceptor.accept(server).await {
                                    let mut byte = [0];
                                    if stream.read_exact(&mut byte).await.is_ok() {
                                        let _ = stream.write_all(&byte).await;
                                    }
                                }
                            });
                            let outcome = async {
                                let mut stream =
                                    upgrade_tls_on(Box::new(client), fallback_host, stack, pin)
                                        .await?;
                                stream.write_all(b"p").await.unwrap();
                                let mut byte = [0];
                                stream.read_exact(&mut byte).await.unwrap();
                                Ok::<(), NetError>(())
                            }
                            .await;
                            task.abort();
                            outcome
                        }
                    },
                    NetError::tls_fallback_step,
                )
                .await
            }
        };
        let Err(NetError::Certificate(details)) = run_fallback(None).await else {
            panic!("expected platform fallback to report refused certificate");
        };
        assert_eq!(details.problem, CertificateProblem::NameMismatch);
        assert_eq!(details.names, ["legacy.example.test"]);
        assert_eq!(
            details.sha256,
            CertificatePin::of(leaf_der.as_ref()).to_hex()
        );
        let trusted_pin = CertificatePin::parse(&details.sha256).unwrap();
        assert_eq!(run_fallback(Some(trusted_pin)).await, Ok(()));

        // Explicit certificate pin checking remains exact and unaffected by injected CAs.
        let wrong_pin = CertificatePin::of(b"different-pin");
        assert!(matches!(
            try_platform("legacy.example.test", Some(wrong_pin)).await,
            Err(NetError::Certificate(_))
        ));
        let exact_pin = CertificatePin::of(leaf_der.as_ref());
        assert_eq!(
            try_platform("legacy.example.test", Some(exact_pin)).await,
            Ok(())
        );

        // Clearing injected roots restores rejection.
        assert_eq!(install_platform_tls_root_certs(Vec::new()), 0);
        assert!(matches!(
            try_platform("legacy.example.test", None).await,
            Err(NetError::Tls(_))
        ));
    }

    /// Simulates a certificate that `rustls` (`webpki` / `ring`) rejects at
    /// handshake signature verification (e.g. X.509 v1 or RSA-1024) even after
    /// `verify_server_cert` accepts it via a user pin or system trust anchor.
    #[derive(Debug)]
    struct RefuseHandshakeSignature {
        inner: Arc<dyn ServerCertVerifier>,
        error: rustls::Error,
    }

    impl ServerCertVerifier for RefuseHandshakeSignature {
        fn verify_server_cert(
            &self,
            end_entity: &rustls::pki_types::CertificateDer<'_>,
            intermediates: &[rustls::pki_types::CertificateDer<'_>],
            server_name: &ServerName<'_>,
            ocsp_response: &[u8],
            now: rustls::pki_types::UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            self.inner.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            )
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Err(self.error.clone())
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Err(self.error.clone())
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            self.inner.supported_verify_schemes()
        }
    }

    #[tokio::test]
    async fn pinned_certificate_signature_incompatibility_falls_back_to_platform_tls() {
        let tls = TestTls::for_names(&["campus-legacy.example.test"]);
        let served_pin = CertificatePin::of(tls.certificate.as_ref());
        let mut store = RootCertStore::empty();
        store.add(tls.certificate.clone()).unwrap();
        let trusted_roots: Arc<dyn ServerCertVerifier> =
            WebPkiServerVerifier::builder_with_provider(Arc::new(store), crypto_provider())
                .build()
                .unwrap();
        let refuse_untrusted: Arc<dyn ServerCertVerifier> = Arc::new(RefuseAll(
            WebPkiServerVerifier::builder_with_provider(
                Arc::new({
                    let mut roots = RootCertStore::empty();
                    roots.add(tls.certificate.clone()).unwrap();
                    roots
                }),
                crypto_provider(),
            )
            .build()
            .unwrap(),
        ));
        let legacy_verifier: Arc<dyn ServerCertVerifier> = Arc::new(RefuseHandshakeSignature {
            inner: refuse_untrusted.clone(),
            error: rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature),
        });
        let trusted_legacy_verifier: Arc<dyn ServerCertVerifier> =
            Arc::new(RefuseHandshakeSignature {
                inner: trusted_roots,
                error: rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature),
            });
        let general_failure_verifier: Arc<dyn ServerCertVerifier> =
            Arc::new(RefuseHandshakeSignature {
                inner: refuse_untrusted,
                error: rustls::Error::General("transient".into()),
            });

        let run_rustls = |verifier: Arc<dyn ServerCertVerifier>, pin: Option<CertificatePin>| {
            let server_cfg = tls.server.clone();
            async move {
                let (client, server) = tokio::io::duplex(16 * 1024);
                let acceptor = tokio_rustls::TlsAcceptor::from(server_cfg);
                let task = tokio::spawn(async move {
                    if let Ok(mut stream) = acceptor.accept(server).await {
                        let mut byte = [0];
                        if stream.read_exact(&mut byte).await.is_ok() {
                            let _ = stream.write_all(&byte).await;
                        }
                    }
                });
                let outcome = async {
                    let mut stream = upgrade_mail_tls_with(
                        Box::new(client),
                        "campus-legacy.example.test",
                        verifier,
                        pin,
                    )
                    .await?;
                    stream.write_all(b"x").await.unwrap();
                    let mut byte = [0];
                    stream.read_exact(&mut byte).await.unwrap();
                    Ok::<(), NetError>(())
                }
                .await;
                task.abort();
                outcome
            }
        };

        // 1. Before trusting: verify_server_cert fails first and surfaces NetError::Certificate
        //    (never classified as TLS_INCOMPATIBLE).
        let unpinned = run_rustls(legacy_verifier.clone(), None).await;
        assert!(
            matches!(unpinned, Err(NetError::Certificate(_))),
            "{unpinned:?}"
        );
        assert_eq!(
            unpinned.as_ref().unwrap_err().tls_fallback_step(),
            Some(TlsFallbackStep::CertificateDescribed)
        );

        // 2. With a mismatched pin: still surfaces NetError::Certificate, never falls back.
        let wrong_pin = CertificatePin::of(b"another certificate");
        let mismatched = run_rustls(legacy_verifier.clone(), Some(wrong_pin.clone())).await;
        assert!(
            matches!(mismatched, Err(NetError::Certificate(_))),
            "{mismatched:?}"
        );

        // 2b. Non-incompatibility errors from signature verification stay generic TLS errors.
        let general = run_rustls(general_failure_verifier, Some(served_pin.clone())).await;
        assert!(
            matches!(general, Err(NetError::Tls(_)))
                && !general.as_ref().unwrap_err().is_tls_incompatible(),
            "{general:?}"
        );

        // 2c. Unpinned OS-trusted certificate whose handshake signature rustls rejects
        //     also signals TLS_INCOMPATIBLE for Platform fallback.
        let unpinned_trusted = run_rustls(trusted_legacy_verifier, None).await;
        assert!(
            unpinned_trusted
                .as_ref()
                .is_err_and(NetError::is_tls_incompatible),
            "{unpinned_trusted:?}"
        );

        // 3. With the exact trusted pin: verify_server_cert passes, signature verification is
        //    rejected by rustls, and mail_tls_stream signals TLS_INCOMPATIBLE so
        //    with_tls_fallback retries once on Platform TLS (still enforcing the pin).
        let pinned_rustls = run_rustls(legacy_verifier.clone(), Some(served_pin.clone())).await;
        assert!(
            pinned_rustls
                .as_ref()
                .is_err_and(NetError::is_tls_incompatible),
            "{pinned_rustls:?}"
        );

        let tried = Mutex::new(Vec::new());
        let host = "campus-legacy-pin-fallback.example.test";
        let port = 2993;
        let fallback_result = with_tls_fallback(
            host,
            port,
            |stack| {
                tried.lock().unwrap().push(stack);
                let server_cfg = tls.server.clone();
                let verifier = legacy_verifier.clone();
                let pin = Some(served_pin.clone());
                async move {
                    let (client, server) = tokio::io::duplex(16 * 1024);
                    let acceptor = tokio_rustls::TlsAcceptor::from(server_cfg);
                    let task = tokio::spawn(async move {
                        if let Ok(mut stream) = acceptor.accept(server).await {
                            let mut byte = [0];
                            if stream.read_exact(&mut byte).await.is_ok() {
                                let _ = stream.write_all(&byte).await;
                            }
                        }
                    });
                    let outcome = async {
                        let mut stream = match stack {
                            TlsStack::Rustls => {
                                upgrade_mail_tls_with(Box::new(client), host, verifier, pin).await?
                            }
                            TlsStack::Platform => {
                                platform_handshake(Box::new(client), host, pin).await?
                            }
                            TlsStack::PlatformInspectCertificate => {
                                return Err(
                                    platform_inspect_certificate(Box::new(client), host).await
                                );
                            }
                        };
                        stream.write_all(b"p").await.unwrap();
                        let mut byte = [0];
                        stream.read_exact(&mut byte).await.unwrap();
                        Ok::<(), NetError>(())
                    }
                    .await;
                    task.abort();
                    outcome
                }
            },
            NetError::tls_fallback_step,
        )
        .await;
        assert_eq!(fallback_result, Ok(()));
        assert_eq!(
            tried.into_inner().unwrap(),
            [TlsStack::Rustls, TlsStack::Platform]
        );

        // 3b. If the server swaps certificates on the Platform retry, pin verification
        //     still fails with NetError::Certificate and does not learn Platform.
        let swapped_tls = TestTls::for_names(&["campus-legacy-swapped.example.test"]);
        let swapped_host = "campus-legacy-swapped.example.test";
        let swapped_port = 2994;
        let swapped_result = with_tls_fallback(
            swapped_host,
            swapped_port,
            |stack| {
                let server_cfg = match stack {
                    TlsStack::Rustls => tls.server.clone(),
                    _ => swapped_tls.server.clone(),
                };
                let verifier = legacy_verifier.clone();
                let pin = Some(served_pin.clone());
                async move {
                    let (client, server) = tokio::io::duplex(16 * 1024);
                    let acceptor = tokio_rustls::TlsAcceptor::from(server_cfg);
                    let task = tokio::spawn(async move {
                        if let Ok(mut stream) = acceptor.accept(server).await {
                            let mut byte = [0];
                            if stream.read_exact(&mut byte).await.is_ok() {
                                let _ = stream.write_all(&byte).await;
                            }
                        }
                    });
                    let outcome = async {
                        match stack {
                            TlsStack::Rustls => {
                                upgrade_mail_tls_with(
                                    Box::new(client),
                                    swapped_host,
                                    verifier,
                                    pin,
                                )
                                .await?;
                            }
                            TlsStack::Platform => {
                                platform_handshake(Box::new(client), swapped_host, pin).await?;
                            }
                            TlsStack::PlatformInspectCertificate => {
                                return Err(platform_inspect_certificate(
                                    Box::new(client),
                                    swapped_host,
                                )
                                .await);
                            }
                        }
                        Ok::<(), NetError>(())
                    }
                    .await;
                    task.abort();
                    outcome
                }
            },
            NetError::tls_fallback_step,
        )
        .await;
        assert!(
            matches!(swapped_result, Err(NetError::Certificate(_))),
            "{swapped_result:?}"
        );
        assert_eq!(
            learned_stack(&(swapped_host.to_owned(), swapped_port)),
            None
        );

        // 4. An endpoint already proven on Rustls still never downgrades to Platform.
        let locked_host = "rustls-locked-signature-check.example.test";
        let locked_port = 3993;
        let _ = with_tls_fallback(
            locked_host,
            locked_port,
            |_| async { Ok::<(), NetError>(()) },
            NetError::tls_fallback_step,
        )
        .await;
        let locked_tried = Mutex::new(Vec::new());
        let locked_result = with_tls_fallback(
            locked_host,
            locked_port,
            |stack| {
                locked_tried.lock().unwrap().push(stack);
                async { Err::<(), NetError>(NetError::Tls(TLS_INCOMPATIBLE.into())) }
            },
            NetError::tls_fallback_step,
        )
        .await;
        assert!(locked_result.is_err());
        assert_eq!(locked_tried.into_inner().unwrap(), [TlsStack::Rustls]);
    }
}
