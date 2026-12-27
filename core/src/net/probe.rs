//! Step-by-step network route and proxy connectivity diagnostics.
//!
//! Probes a route (OS static proxy / direct fallback, or an explicit SOCKS5 /
//! HTTP CONNECT proxy) against `github.com:443`, returning structured per-step
//! status, latency in milliseconds, and classified failure reasons without ever
//! logging or echoing credentials or raw proxy response headers.

use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::ClientConfig;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use ts_rs::TS;
use zeroize::Zeroizing;

use super::proxy::{MAX_HTTP_RESPONSE, connect_request, parse_connect_status};
use super::{NetError, OutboundPolicy, ProxyRoute, outbound_policy, tls_config, tls_handshake};
use crate::accounts::types::ProxyKind;
use crate::secrets::SecretValue;

/// Probe destination host (already within MailX's documented update-check origin).
pub const PROBE_TARGET_HOST: &str = "github.com";
/// Probe destination TLS port.
pub const PROBE_TARGET_PORT: u16 = 443;
/// Per-step network budget so an unreachable host never hangs the settings UI.
const PROBE_STEP_TIMEOUT: Duration = Duration::from_secs(10);

/// Which stored proxy password slot a route test should read from `SecretStore`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum NetworkProxySecretScope {
    Network,
    Translation,
    Ai,
    E2eeSync,
}

/// How to supply the proxy password when testing a custom proxy configuration.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NetworkProxyTestPassword {
    None,
    Stored {
        scope: NetworkProxySecretScope,
    },
    Inline {
        #[ts(type = "string")]
        value: SecretValue,
    },
}

/// Request payload for `network_test_route`.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NetworkRouteTestInput {
    /// Detect the OS static proxy for the probe target and test connectivity along that route.
    System,
    /// Test an explicit SOCKS5 or HTTP CONNECT proxy configuration.
    Proxy {
        proxy_kind: ProxyKind,
        host: String,
        port: u16,
        #[serde(default)]
        username: String,
        password: NetworkProxyTestPassword,
    },
}

/// Non-sensitive summary of the OS static proxy detected in `System` mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DetectedSystemProxy {
    pub proxy_kind: ProxyKind,
    pub host: String,
    pub port: u16,
}

/// Ordered stages of a network route diagnostic test.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum NetworkTestStepId {
    ProxyConnect,
    TargetConnect,
}

/// Outcome of one diagnostic stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum NetworkTestStepStatus {
    Passed,
    Failed,
    Skipped,
}

/// Classified failure cause for a failed diagnostic stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum NetworkTestFailureKind {
    DnsFailed,
    ConnectionRefused,
    Timeout,
    AuthFailed,
    ProtocolError,
    ProxyRejected,
    TargetUnreachable,
    TlsFailed,
    ConnectFailed,
    BlockedByPolicy,
}

/// Result of one diagnostic stage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NetworkTestStepResult {
    pub step: NetworkTestStepId,
    pub status: NetworkTestStepStatus,
    pub duration_ms: Option<u32>,
    pub failure: Option<NetworkTestFailureKind>,
    /// Numeric HTTP status when an HTTP CONNECT proxy rejected the tunnel (e.g. 407, 502).
    /// Never contains untrusted text or headers from the proxy.
    pub http_status: Option<u16>,
}

/// Full result returned by `network_test_route`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NetworkRouteTestResult {
    pub ok: bool,
    pub target_host: String,
    pub target_port: u16,
    pub checked_system_proxy: bool,
    pub detected_system_proxy: Option<DetectedSystemProxy>,
    pub steps: Vec<NetworkTestStepResult>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StepFailure {
    kind: NetworkTestFailureKind,
    http_status: Option<u16>,
}

impl StepFailure {
    fn new(kind: NetworkTestFailureKind) -> Self {
        Self {
            kind,
            http_status: None,
        }
    }

    fn with_http(kind: NetworkTestFailureKind, status: u16) -> Self {
        Self {
            kind,
            http_status: Some(status),
        }
    }
}

fn elapsed_ms(elapsed: Duration) -> u32 {
    u32::try_from(elapsed.as_millis()).unwrap_or(u32::MAX)
}

fn classify_lookup_error(error: &std::io::Error) -> StepFailure {
    match error.kind() {
        ErrorKind::PermissionDenied => StepFailure::new(NetworkTestFailureKind::BlockedByPolicy),
        ErrorKind::TimedOut => StepFailure::new(NetworkTestFailureKind::Timeout),
        _ => StepFailure::new(NetworkTestFailureKind::DnsFailed),
    }
}

fn classify_tcp_error(error: &std::io::Error) -> StepFailure {
    match error.kind() {
        ErrorKind::ConnectionRefused => StepFailure::new(NetworkTestFailureKind::ConnectionRefused),
        ErrorKind::TimedOut => StepFailure::new(NetworkTestFailureKind::Timeout),
        ErrorKind::PermissionDenied => StepFailure::new(NetworkTestFailureKind::BlockedByPolicy),
        _ => StepFailure::new(NetworkTestFailureKind::ConnectFailed),
    }
}

fn classify_io_protocol_error(error: &std::io::Error) -> StepFailure {
    match error.kind() {
        ErrorKind::TimedOut => StepFailure::new(NetworkTestFailureKind::Timeout),
        ErrorKind::UnexpectedEof
        | ErrorKind::ConnectionReset
        | ErrorKind::ConnectionAborted
        | ErrorKind::BrokenPipe => StepFailure::new(NetworkTestFailureKind::ProtocolError),
        _ => StepFailure::new(NetworkTestFailureKind::ConnectFailed),
    }
}

fn classify_tls_handshake_error(error: NetError) -> StepFailure {
    match error {
        NetError::Timeout => StepFailure::new(NetworkTestFailureKind::Timeout),
        NetError::Connect(_) => StepFailure::new(NetworkTestFailureKind::ConnectFailed),
        _ => StepFailure::new(NetworkTestFailureKind::TlsFailed),
    }
}

/// Detects the current operating-system static proxy (on desktop) for
/// `github.com:443` without blocking async worker threads, then runs the probe.
pub(crate) async fn probe_system_route() -> NetworkRouteTestResult {
    let policy = outbound_policy();
    let resolved = if matches!(policy, OutboundPolicy::Hosted { .. }) {
        None
    } else {
        tokio::task::spawn_blocking(|| {
            super::system_proxy::invalidate_cache();
            super::system_proxy::resolve_for_target(PROBE_TARGET_HOST, PROBE_TARGET_PORT)
        })
        .await
        .ok()
        .flatten()
    };
    let detected = resolved.as_ref().map(|proxy| DetectedSystemProxy {
        proxy_kind: proxy.kind,
        host: proxy.host.clone(),
        port: proxy.port,
    });
    probe_route_with(
        resolved,
        true,
        detected,
        PROBE_TARGET_HOST,
        PROBE_TARGET_PORT,
        &policy,
        tls_config(),
        PROBE_STEP_TIMEOUT,
    )
    .await
}

/// Runs the diagnostic probe against `github.com:443` using the active process
/// `OutboundPolicy` and platform TLS verifier.
pub(crate) async fn probe_route(
    proxy: Option<ProxyRoute>,
    checked_system_proxy: bool,
    detected_system_proxy: Option<DetectedSystemProxy>,
) -> NetworkRouteTestResult {
    let policy = outbound_policy();
    probe_route_with(
        proxy,
        checked_system_proxy,
        detected_system_proxy,
        PROBE_TARGET_HOST,
        PROBE_TARGET_PORT,
        &policy,
        tls_config(),
        PROBE_STEP_TIMEOUT,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn probe_route_with(
    proxy: Option<ProxyRoute>,
    checked_system_proxy: bool,
    detected_system_proxy: Option<DetectedSystemProxy>,
    target_host: &str,
    target_port: u16,
    policy: &OutboundPolicy,
    tls_cfg: Result<Arc<ClientConfig>, NetError>,
    step_timeout: Duration,
) -> NetworkRouteTestResult {
    match proxy {
        Some(proxy) => {
            probe_via_proxy(
                &proxy,
                checked_system_proxy,
                detected_system_proxy,
                target_host,
                target_port,
                policy,
                tls_cfg,
                step_timeout,
            )
            .await
        }
        None => {
            probe_direct(
                checked_system_proxy,
                detected_system_proxy,
                target_host,
                target_port,
                policy,
                tls_cfg,
                step_timeout,
            )
            .await
        }
    }
}

async fn probe_direct(
    checked_system_proxy: bool,
    detected_system_proxy: Option<DetectedSystemProxy>,
    target_host: &str,
    target_port: u16,
    policy: &OutboundPolicy,
    tls_cfg: Result<Arc<ClientConfig>, NetError>,
    step_timeout: Duration,
) -> NetworkRouteTestResult {
    let started = Instant::now();
    let outcome = timeout(step_timeout, async {
        let addresses = policy
            .resolve(target_host, target_port)
            .await
            .map_err(|error| classify_lookup_error(&error))?;
        let stream = super::happy_eyeballs::connect_addrs(&addresses)
            .await
            .map_err(|error| classify_tcp_error(&error))?;
        let config = tls_cfg.map_err(|_| StepFailure::new(NetworkTestFailureKind::TlsFailed))?;
        tls_handshake(Box::new(stream), target_host, config)
            .await
            .map_err(classify_tls_handshake_error)?;
        Ok::<(), StepFailure>(())
    })
    .await;

    let duration = Some(elapsed_ms(started.elapsed()));
    let (ok, step) = match outcome {
        Ok(Ok(())) => (
            true,
            NetworkTestStepResult {
                step: NetworkTestStepId::TargetConnect,
                status: NetworkTestStepStatus::Passed,
                duration_ms: duration,
                failure: None,
                http_status: None,
            },
        ),
        Ok(Err(failure)) => (
            false,
            NetworkTestStepResult {
                step: NetworkTestStepId::TargetConnect,
                status: NetworkTestStepStatus::Failed,
                duration_ms: duration,
                failure: Some(failure.kind),
                http_status: failure.http_status,
            },
        ),
        Err(_) => (
            false,
            NetworkTestStepResult {
                step: NetworkTestStepId::TargetConnect,
                status: NetworkTestStepStatus::Failed,
                duration_ms: duration,
                failure: Some(NetworkTestFailureKind::Timeout),
                http_status: None,
            },
        ),
    };

    NetworkRouteTestResult {
        ok,
        target_host: target_host.to_owned(),
        target_port,
        checked_system_proxy,
        detected_system_proxy,
        steps: vec![step],
    }
}

#[allow(clippy::too_many_arguments)]
async fn probe_via_proxy(
    proxy: &ProxyRoute,
    checked_system_proxy: bool,
    detected_system_proxy: Option<DetectedSystemProxy>,
    target_host: &str,
    target_port: u16,
    policy: &OutboundPolicy,
    tls_cfg: Result<Arc<ClientConfig>, NetError>,
    step_timeout: Duration,
) -> NetworkRouteTestResult {
    // Step 1: Connect to the proxy server (plus SOCKS5 greeting & optional auth).
    let step1_start = Instant::now();
    if matches!(
        policy,
        OutboundPolicy::Hosted {
            allow_custom_proxies: false,
            ..
        }
    ) {
        return NetworkRouteTestResult {
            ok: false,
            target_host: target_host.to_owned(),
            target_port,
            checked_system_proxy,
            detected_system_proxy,
            steps: vec![
                NetworkTestStepResult {
                    step: NetworkTestStepId::ProxyConnect,
                    status: NetworkTestStepStatus::Failed,
                    duration_ms: Some(elapsed_ms(step1_start.elapsed())),
                    failure: Some(NetworkTestFailureKind::BlockedByPolicy),
                    http_status: None,
                },
                NetworkTestStepResult {
                    step: NetworkTestStepId::TargetConnect,
                    status: NetworkTestStepStatus::Skipped,
                    duration_ms: None,
                    failure: None,
                    http_status: None,
                },
            ],
        };
    }

    let step1_outcome = timeout(step_timeout, async {
        let proxy_addrs = policy
            .resolve(&proxy.host, proxy.port)
            .await
            .map_err(|error| classify_lookup_error(&error))?;
        let mut stream = super::happy_eyeballs::connect_addrs(&proxy_addrs)
            .await
            .map_err(|error| classify_tcp_error(&error))?;
        if proxy.kind == ProxyKind::Socks5 {
            socks5_handshake(&mut stream, proxy).await?;
        }
        Ok::<(TcpStream, Vec<SocketAddr>), StepFailure>((stream, proxy_addrs))
    })
    .await;

    let step1_duration = Some(elapsed_ms(step1_start.elapsed()));
    let (stream, proxy_addrs) = match step1_outcome {
        Ok(Ok(pair)) => pair,
        Ok(Err(failure)) => {
            return NetworkRouteTestResult {
                ok: false,
                target_host: target_host.to_owned(),
                target_port,
                checked_system_proxy,
                detected_system_proxy,
                steps: vec![
                    NetworkTestStepResult {
                        step: NetworkTestStepId::ProxyConnect,
                        status: NetworkTestStepStatus::Failed,
                        duration_ms: step1_duration,
                        failure: Some(failure.kind),
                        http_status: failure.http_status,
                    },
                    NetworkTestStepResult {
                        step: NetworkTestStepId::TargetConnect,
                        status: NetworkTestStepStatus::Skipped,
                        duration_ms: None,
                        failure: None,
                        http_status: None,
                    },
                ],
            };
        }
        Err(_) => {
            return NetworkRouteTestResult {
                ok: false,
                target_host: target_host.to_owned(),
                target_port,
                checked_system_proxy,
                detected_system_proxy,
                steps: vec![
                    NetworkTestStepResult {
                        step: NetworkTestStepId::ProxyConnect,
                        status: NetworkTestStepStatus::Failed,
                        duration_ms: step1_duration,
                        failure: Some(NetworkTestFailureKind::Timeout),
                        http_status: None,
                    },
                    NetworkTestStepResult {
                        step: NetworkTestStepId::TargetConnect,
                        status: NetworkTestStepStatus::Skipped,
                        duration_ms: None,
                        failure: None,
                        http_status: None,
                    },
                ],
            };
        }
    };

    let step1_result = NetworkTestStepResult {
        step: NetworkTestStepId::ProxyConnect,
        status: NetworkTestStepStatus::Passed,
        duration_ms: step1_duration,
        failure: None,
        http_status: None,
    };

    // Step 2: Open tunnel through proxy to target_host:target_port + TLS handshake.
    let step2_start = Instant::now();
    let step2_outcome = timeout(step_timeout, async {
        let tunnel_stream = if matches!(policy, OutboundPolicy::Hosted { .. }) {
            let targets = policy
                .resolve(target_host, target_port)
                .await
                .map_err(|error| classify_lookup_error(&error))?;
            let mut initial_stream = Some(stream);
            let mut last_error = StepFailure::new(NetworkTestFailureKind::TargetUnreachable);
            let mut opened = None;
            for target in targets {
                let mut candidate = match initial_stream.take() {
                    Some(existing) => existing,
                    None => {
                        let mut reconnected = super::happy_eyeballs::connect_addrs(&proxy_addrs)
                            .await
                            .map_err(|error| classify_tcp_error(&error))?;
                        if proxy.kind == ProxyKind::Socks5 {
                            socks5_handshake(&mut reconnected, proxy).await?;
                        }
                        reconnected
                    }
                };
                match open_tunnel(&mut candidate, proxy, &target.ip().to_string(), target_port)
                    .await
                {
                    Ok(()) => {
                        opened = Some(candidate);
                        break;
                    }
                    Err(failure) => {
                        last_error = failure;
                        // Auth / protocol rejections apply to the proxy itself; stop immediately.
                        if matches!(
                            failure.kind,
                            NetworkTestFailureKind::AuthFailed
                                | NetworkTestFailureKind::ProtocolError
                                | NetworkTestFailureKind::ProxyRejected
                        ) {
                            break;
                        }
                    }
                }
            }
            opened.ok_or(last_error)?
        } else {
            let mut stream = stream;
            open_tunnel(&mut stream, proxy, target_host, target_port).await?;
            stream
        };

        let config = tls_cfg.map_err(|_| StepFailure::new(NetworkTestFailureKind::TlsFailed))?;
        tls_handshake(Box::new(tunnel_stream), target_host, config)
            .await
            .map_err(classify_tls_handshake_error)?;
        Ok::<(), StepFailure>(())
    })
    .await;

    let step2_duration = Some(elapsed_ms(step2_start.elapsed()));
    let (ok, step2_result) = match step2_outcome {
        Ok(Ok(())) => (
            true,
            NetworkTestStepResult {
                step: NetworkTestStepId::TargetConnect,
                status: NetworkTestStepStatus::Passed,
                duration_ms: step2_duration,
                failure: None,
                http_status: None,
            },
        ),
        Ok(Err(failure)) => (
            false,
            NetworkTestStepResult {
                step: NetworkTestStepId::TargetConnect,
                status: NetworkTestStepStatus::Failed,
                duration_ms: step2_duration,
                failure: Some(failure.kind),
                http_status: failure.http_status,
            },
        ),
        Err(_) => (
            false,
            NetworkTestStepResult {
                step: NetworkTestStepId::TargetConnect,
                status: NetworkTestStepStatus::Failed,
                duration_ms: step2_duration,
                failure: Some(NetworkTestFailureKind::Timeout),
                http_status: None,
            },
        ),
    };

    NetworkRouteTestResult {
        ok,
        target_host: target_host.to_owned(),
        target_port,
        checked_system_proxy,
        detected_system_proxy,
        steps: vec![step1_result, step2_result],
    }
}

/// Performs RFC 1928 method negotiation and optional RFC 1929 username/password
/// authentication on an established TCP connection to a SOCKS5 proxy.
async fn socks5_handshake(stream: &mut TcpStream, proxy: &ProxyRoute) -> Result<(), StepFailure> {
    let auth = proxy.auth.as_ref().filter(|(user, _)| !user.is_empty());
    let greeting: &[u8] = if auth.is_some() {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    stream
        .write_all(greeting)
        .await
        .map_err(|error| classify_io_protocol_error(&error))?;

    let mut reply = [0u8; 2];
    stream
        .read_exact(&mut reply)
        .await
        .map_err(|error| classify_io_protocol_error(&error))?;

    if reply[0] != 0x05 {
        return Err(StepFailure::new(NetworkTestFailureKind::ProtocolError));
    }

    match reply[1] {
        0x00 => Ok(()),
        0xFF => Err(StepFailure::new(NetworkTestFailureKind::AuthFailed)),
        0x02 => {
            let Some((username, password)) = auth else {
                return Err(StepFailure::new(NetworkTestFailureKind::AuthFailed));
            };
            let user_bytes = username.as_bytes();
            let pass_bytes = password.expose_secret().as_bytes();
            if user_bytes.len() > 255 || pass_bytes.len() > 255 {
                return Err(StepFailure::new(NetworkTestFailureKind::AuthFailed));
            }
            let mut packet =
                Zeroizing::new(Vec::with_capacity(3 + user_bytes.len() + pass_bytes.len()));
            packet.push(0x01);
            packet.push(user_bytes.len() as u8);
            packet.extend_from_slice(user_bytes);
            packet.push(pass_bytes.len() as u8);
            packet.extend_from_slice(pass_bytes);

            stream
                .write_all(&packet)
                .await
                .map_err(|error| classify_io_protocol_error(&error))?;

            let mut auth_reply = [0u8; 2];
            stream
                .read_exact(&mut auth_reply)
                .await
                .map_err(|error| classify_io_protocol_error(&error))?;

            if auth_reply[0] != 0x01 {
                return Err(StepFailure::new(NetworkTestFailureKind::ProtocolError));
            }
            if auth_reply[1] != 0x00 {
                return Err(StepFailure::new(NetworkTestFailureKind::AuthFailed));
            }
            Ok(())
        }
        _ => Err(StepFailure::new(NetworkTestFailureKind::ProtocolError)),
    }
}

async fn open_tunnel(
    stream: &mut TcpStream,
    proxy: &ProxyRoute,
    host: &str,
    port: u16,
) -> Result<(), StepFailure> {
    match proxy.kind {
        ProxyKind::Socks5 => socks5_connect(stream, host, port).await,
        ProxyKind::HttpConnect => http_connect_probe(stream, proxy, host, port).await,
    }
}

async fn socks5_connect(stream: &mut TcpStream, host: &str, port: u16) -> Result<(), StepFailure> {
    let mut request = Vec::with_capacity(7 + host.len());
    request.extend_from_slice(&[0x05, 0x01, 0x00]);
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => {
            request.push(0x01);
            request.extend_from_slice(&v4.octets());
        }
        Ok(IpAddr::V6(v6)) => {
            request.push(0x04);
            request.extend_from_slice(&v6.octets());
        }
        Err(_) => {
            let domain = host.as_bytes();
            if domain.is_empty() || domain.len() > 255 {
                return Err(StepFailure::new(NetworkTestFailureKind::ProtocolError));
            }
            request.push(0x03);
            request.push(domain.len() as u8);
            request.extend_from_slice(domain);
        }
    }
    request.extend_from_slice(&port.to_be_bytes());

    stream
        .write_all(&request)
        .await
        .map_err(|error| classify_io_protocol_error(&error))?;

    let mut head = [0u8; 4];
    stream
        .read_exact(&mut head)
        .await
        .map_err(|error| classify_io_protocol_error(&error))?;

    if head[0] != 0x05 {
        return Err(StepFailure::new(NetworkTestFailureKind::ProtocolError));
    }

    if head[1] != 0x00 {
        let failure = match head[1] {
            0x02 | 0x07 | 0x08 => NetworkTestFailureKind::ProxyRejected,
            0x05 => NetworkTestFailureKind::ConnectionRefused,
            0x06 => NetworkTestFailureKind::Timeout,
            _ => NetworkTestFailureKind::TargetUnreachable,
        };
        return Err(StepFailure::new(failure));
    }

    // Consume BND.ADDR + BND.PORT so subsequent TLS bytes align cleanly.
    match head[3] {
        0x01 => {
            let mut tail = [0u8; 6];
            stream
                .read_exact(&mut tail)
                .await
                .map_err(|error| classify_io_protocol_error(&error))?;
        }
        0x04 => {
            let mut tail = [0u8; 18];
            stream
                .read_exact(&mut tail)
                .await
                .map_err(|error| classify_io_protocol_error(&error))?;
        }
        0x03 => {
            let len = stream
                .read_u8()
                .await
                .map_err(|error| classify_io_protocol_error(&error))?;
            let mut tail = vec![0u8; usize::from(len) + 2];
            stream
                .read_exact(&mut tail)
                .await
                .map_err(|error| classify_io_protocol_error(&error))?;
        }
        _ => return Err(StepFailure::new(NetworkTestFailureKind::ProtocolError)),
    }

    Ok(())
}

async fn http_connect_probe(
    stream: &mut TcpStream,
    proxy: &ProxyRoute,
    host: &str,
    port: u16,
) -> Result<(), StepFailure> {
    let request = connect_request(proxy, host, port);
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|error| classify_io_protocol_error(&error))?;

    let mut response = Vec::new();
    while !response.ends_with(b"\r\n\r\n") {
        if response.len() >= MAX_HTTP_RESPONSE {
            return Err(StepFailure::new(NetworkTestFailureKind::ProtocolError));
        }
        let byte = stream
            .read_u8()
            .await
            .map_err(|error| classify_io_protocol_error(&error))?;
        response.push(byte);
    }

    match parse_connect_status(&response) {
        Some(200) => Ok(()),
        Some(407) => Err(StepFailure::with_http(
            NetworkTestFailureKind::AuthFailed,
            407,
        )),
        Some(504) => Err(StepFailure::with_http(NetworkTestFailureKind::Timeout, 504)),
        Some(code @ (502 | 503)) => Err(StepFailure::with_http(
            NetworkTestFailureKind::TargetUnreachable,
            code,
        )),
        Some(code) => Err(StepFailure::with_http(
            NetworkTestFailureKind::ProxyRejected,
            code,
        )),
        None => Err(StepFailure::new(NetworkTestFailureKind::ProtocolError)),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_rustls::TlsAcceptor;

    use super::*;
    use crate::net::test_support::{TestTls, dead_port, fake_http_connect, fake_socks5};

    async fn tls_server(config: Arc<rustls::ServerConfig>) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let acceptor = TlsAcceptor::from(config);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let _ = acceptor.accept(socket).await;
                });
            }
        });
        port
    }

    fn proxy_route(kind: ProxyKind, port: u16, auth: Option<(&str, &str)>) -> ProxyRoute {
        ProxyRoute {
            kind,
            host: "127.0.0.1".into(),
            port,
            auth: auth.map(|(u, p)| (u.into(), SecretValue::new(p.into()))),
        }
    }

    #[tokio::test]
    async fn direct_route_passes_tls_and_reports_refused_or_tls_mismatch() {
        let tls = TestTls::for_names(&["127.0.0.1"]);
        let port = tls_server(tls.server.clone()).await;

        let ok = probe_route_with(
            None,
            true,
            None,
            "127.0.0.1",
            port,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(ok.ok);
        assert!(ok.checked_system_proxy);
        assert!(ok.detected_system_proxy.is_none());
        assert_eq!(ok.steps.len(), 1);
        assert_eq!(ok.steps[0].step, NetworkTestStepId::TargetConnect);
        assert_eq!(ok.steps[0].status, NetworkTestStepStatus::Passed);
        assert!(ok.steps[0].duration_ms.is_some());

        let wrong_tls = TestTls::for_names(&["other.example"]);
        let bad_tls = probe_route_with(
            None,
            true,
            None,
            "127.0.0.1",
            port,
            &OutboundPolicy::AllowAll,
            Ok(wrong_tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!bad_tls.ok);
        assert_eq!(bad_tls.steps[0].status, NetworkTestStepStatus::Failed);
        assert_eq!(
            bad_tls.steps[0].failure,
            Some(NetworkTestFailureKind::TlsFailed)
        );

        let closed = dead_port().await;
        let refused = probe_route_with(
            None,
            true,
            None,
            "127.0.0.1",
            closed,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!refused.ok);
        assert_eq!(
            refused.steps[0].failure,
            Some(NetworkTestFailureKind::ConnectionRefused)
        );
    }

    #[tokio::test]
    async fn socks5_no_auth_and_tls_target_succeed_with_domain_passed_to_proxy() {
        let tls = TestTls::for_names(&["probe.example"]);
        let upstream = tls_server(tls.server.clone()).await;
        let (proxy_port, targets) = fake_socks5(upstream).await;

        let result = probe_route_with(
            Some(proxy_route(ProxyKind::Socks5, proxy_port, None)),
            false,
            None,
            "probe.example",
            443,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;

        assert!(result.ok);
        assert_eq!(result.steps.len(), 2);
        assert_eq!(result.steps[0].step, NetworkTestStepId::ProxyConnect);
        assert_eq!(result.steps[0].status, NetworkTestStepStatus::Passed);
        assert_eq!(result.steps[1].step, NetworkTestStepId::TargetConnect);
        assert_eq!(result.steps[1].status, NetworkTestStepStatus::Passed);
        assert_eq!(targets.lock().unwrap().as_slice(), ["probe.example:443"]);
    }

    #[tokio::test]
    async fn socks5_username_password_auth_distinguishes_good_and_bad_credentials() {
        let tls = TestTls::for_names(&["probe.example"]);
        let upstream = tls_server(tls.server.clone()).await;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut head = [0u8; 2];
                    if client.read_exact(&mut head).await.is_err() {
                        return;
                    }
                    let mut methods = vec![0u8; head[1] as usize];
                    if client.read_exact(&mut methods).await.is_err() {
                        return;
                    }
                    if !methods.contains(&0x02) {
                        let _ = client.write_all(&[0x05, 0xFF]).await;
                        return;
                    }
                    let _ = client.write_all(&[0x05, 0x02]).await;
                    let mut ver_ulen = [0u8; 2];
                    if client.read_exact(&mut ver_ulen).await.is_err() {
                        return;
                    }
                    let mut user = vec![0u8; ver_ulen[1] as usize];
                    if client.read_exact(&mut user).await.is_err() {
                        return;
                    }
                    let Ok(plen) = client.read_u8().await else {
                        return;
                    };
                    let mut pass = vec![0u8; plen as usize];
                    if client.read_exact(&mut pass).await.is_err() {
                        return;
                    }
                    if user != b"alice" || pass != b"s3cret" {
                        let _ = client.write_all(&[0x01, 0x01]).await;
                        return;
                    }
                    let _ = client.write_all(&[0x01, 0x00]).await;
                    let mut req = [0u8; 4];
                    if client.read_exact(&mut req).await.is_err() {
                        return;
                    }
                    let Ok(dlen) = client.read_u8().await else {
                        return;
                    };
                    let mut domain = vec![0u8; dlen as usize + 2];
                    if client.read_exact(&mut domain).await.is_err() {
                        return;
                    }
                    let Ok(mut server) = TcpStream::connect(("127.0.0.1", upstream)).await else {
                        return;
                    };
                    let _ = client
                        .write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                        .await;
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                });
            }
        });

        let ok = probe_route_with(
            Some(proxy_route(
                ProxyKind::Socks5,
                proxy_port,
                Some(("alice", "s3cret")),
            )),
            false,
            None,
            "probe.example",
            443,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(ok.ok);

        let wrong = probe_route_with(
            Some(proxy_route(
                ProxyKind::Socks5,
                proxy_port,
                Some(("alice", "wrong")),
            )),
            false,
            None,
            "probe.example",
            443,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!wrong.ok);
        assert_eq!(wrong.steps[0].status, NetworkTestStepStatus::Failed);
        assert_eq!(
            wrong.steps[0].failure,
            Some(NetworkTestFailureKind::AuthFailed)
        );
        assert_eq!(wrong.steps[1].status, NetworkTestStepStatus::Skipped);
    }

    #[tokio::test]
    async fn socks5_reports_protocol_mismatch_dead_port_and_target_refused() {
        let tls = TestTls::for_names(&["probe.example"]);

        // Dead proxy port -> Step 1 ConnectionRefused, Step 2 Skipped.
        let closed = dead_port().await;
        let dead = probe_route_with(
            Some(proxy_route(ProxyKind::Socks5, closed, None)),
            false,
            None,
            "probe.example",
            443,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!dead.ok);
        assert_eq!(
            dead.steps[0].failure,
            Some(NetworkTestFailureKind::ConnectionRefused)
        );
        assert_eq!(dead.steps[1].status, NetworkTestStepStatus::Skipped);

        // SOCKS5 pointed at an HTTP server -> Step 1 ProtocolError, Step 2 Skipped.
        let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_port = http_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut s, _)) = http_listener.accept().await {
                let mut buf = [0u8; 3];
                let _ = s.read_exact(&mut buf).await;
                let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            }
        });
        let mismatch = probe_route_with(
            Some(proxy_route(ProxyKind::Socks5, http_port, None)),
            false,
            None,
            "probe.example",
            443,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!mismatch.ok);
        assert_eq!(
            mismatch.steps[0].failure,
            Some(NetworkTestFailureKind::ProtocolError)
        );
        assert_eq!(mismatch.steps[1].status, NetworkTestStepStatus::Skipped);

        // SOCKS5 proxy up, upstream target refused (rep = 0x05) -> Step 1 Passed, Step 2 ConnectionRefused.
        let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_port = socks_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut s, _)) = socks_listener.accept().await {
                let mut head = [0u8; 3];
                let _ = s.read_exact(&mut head).await;
                let _ = s.write_all(&[0x05, 0x00]).await;
                let mut req = [0u8; 4];
                let _ = s.read_exact(&mut req).await;
                let dlen = s.read_u8().await.unwrap();
                let mut rest = vec![0u8; dlen as usize + 2];
                let _ = s.read_exact(&mut rest).await;
                let _ = s
                    .write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                    .await;
            }
        });
        let target_refused = probe_route_with(
            Some(proxy_route(ProxyKind::Socks5, socks_port, None)),
            false,
            None,
            "probe.example",
            443,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!target_refused.ok);
        assert_eq!(
            target_refused.steps[0].status,
            NetworkTestStepStatus::Passed
        );
        assert_eq!(
            target_refused.steps[1].status,
            NetworkTestStepStatus::Failed
        );
        assert_eq!(
            target_refused.steps[1].failure,
            Some(NetworkTestFailureKind::ConnectionRefused)
        );
    }

    #[tokio::test]
    async fn http_connect_succeeds_and_classifies_407_502_protocol_and_tls_failures() {
        let tls = TestTls::for_names(&["probe.example"]);
        let upstream = tls_server(tls.server.clone()).await;
        let (proxy_port, requests) = fake_http_connect(upstream).await;

        let ok = probe_route_with(
            Some(proxy_route(ProxyKind::HttpConnect, proxy_port, None)),
            false,
            None,
            "probe.example",
            443,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(ok.ok);
        assert_eq!(ok.steps[0].status, NetworkTestStepStatus::Passed);
        assert_eq!(ok.steps[1].status, NetworkTestStepStatus::Passed);
        assert_eq!(
            requests.lock().unwrap().as_slice(),
            ["CONNECT probe.example:443 HTTP/1.1"]
        );

        // Untrusted TLS certificate through HTTP CONNECT tunnel -> Step 1 Passed, Step 2 TlsFailed.
        let wrong_tls = TestTls::for_names(&["other.example"]);
        let bad_tls = probe_route_with(
            Some(proxy_route(ProxyKind::HttpConnect, proxy_port, None)),
            false,
            None,
            "probe.example",
            443,
            &OutboundPolicy::AllowAll,
            Ok(wrong_tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!bad_tls.ok);
        assert_eq!(bad_tls.steps[0].status, NetworkTestStepStatus::Passed);
        assert_eq!(
            bad_tls.steps[1].failure,
            Some(NetworkTestFailureKind::TlsFailed)
        );

        // 407 Proxy Auth Required (with sensitive marker in headers that must never leak).
        let auth_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let auth_port = auth_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((socket, _)) = auth_listener.accept().await {
                let mut reader = BufReader::new(socket);
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    if line == "\r\n" {
                        break;
                    }
                    line.clear();
                }
                let _ = reader
                    .get_mut()
                    .write_all(
                        b"HTTP/1.1 407 private-secret-marker\r\nProxy-Authenticate: Basic realm=\"private-secret-marker\"\r\n\r\n",
                    )
                    .await;
            }
        });
        let auth_fail = probe_route_with(
            Some(proxy_route(ProxyKind::HttpConnect, auth_port, None)),
            false,
            None,
            "probe.example",
            443,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!auth_fail.ok);
        assert_eq!(auth_fail.steps[0].status, NetworkTestStepStatus::Passed);
        assert_eq!(
            auth_fail.steps[1].failure,
            Some(NetworkTestFailureKind::AuthFailed)
        );
        assert_eq!(auth_fail.steps[1].http_status, Some(407));
        assert!(!format!("{auth_fail:?}").contains("private-secret-marker"));

        // 502 Bad Gateway -> TargetUnreachable + http_status 502.
        let gw_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gw_port = gw_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((socket, _)) = gw_listener.accept().await {
                let mut reader = BufReader::new(socket);
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    if line == "\r\n" {
                        break;
                    }
                    line.clear();
                }
                let _ = reader
                    .get_mut()
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n")
                    .await;
            }
        });
        let gw_fail = probe_route_with(
            Some(proxy_route(ProxyKind::HttpConnect, gw_port, None)),
            false,
            None,
            "probe.example",
            443,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!gw_fail.ok);
        assert_eq!(gw_fail.steps[0].status, NetworkTestStepStatus::Passed);
        assert_eq!(
            gw_fail.steps[1].failure,
            Some(NetworkTestFailureKind::TargetUnreachable)
        );
        assert_eq!(gw_fail.steps[1].http_status, Some(502));

        // HTTP CONNECT sent to a SOCKS5 server (closes / responds non-HTTP) -> ProtocolError.
        let non_http = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let non_http_port = non_http.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = non_http.accept().await {
                let mut buf = [0u8; 4];
                let _ = socket.read(&mut buf).await;
                let _ = socket.write_all(&[0x05, 0xFF]).await;
            }
        });
        let proto_fail = probe_route_with(
            Some(proxy_route(ProxyKind::HttpConnect, non_http_port, None)),
            false,
            None,
            "probe.example",
            443,
            &OutboundPolicy::AllowAll,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!proto_fail.ok);
        assert_eq!(proto_fail.steps[0].status, NetworkTestStepStatus::Passed);
        assert_eq!(
            proto_fail.steps[1].failure,
            Some(NetworkTestFailureKind::ProtocolError)
        );
    }

    #[tokio::test]
    async fn hosted_policy_blocks_custom_proxies_at_step_one() {
        let tls = TestTls::for_names(&["probe.example"]);
        let hosted = OutboundPolicy::Hosted {
            allow_private_outbound: false,
            allowed_private_hosts: Arc::from([]),
            allow_custom_proxies: false,
        };
        let blocked = probe_route_with(
            Some(proxy_route(ProxyKind::Socks5, 1080, None)),
            false,
            None,
            "probe.example",
            443,
            &hosted,
            Ok(tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!blocked.ok);
        assert_eq!(blocked.steps[0].status, NetworkTestStepStatus::Failed);
        assert_eq!(
            blocked.steps[0].failure,
            Some(NetworkTestFailureKind::BlockedByPolicy)
        );
        assert_eq!(blocked.steps[1].status, NetworkTestStepStatus::Skipped);
    }

    #[tokio::test]
    async fn connection_closed_during_tls_handshake_reports_connect_failed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut hello = [0_u8; 512];
                    let _ = socket.read(&mut hello).await;
                });
            }
        });

        let direct_tls = TestTls::for_names(&["127.0.0.1"]);
        let direct = probe_route_with(
            None,
            true,
            None,
            "127.0.0.1",
            upstream,
            &OutboundPolicy::AllowAll,
            Ok(direct_tls.client.clone()),
            Duration::from_secs(5),
        )
        .await;
        assert!(!direct.ok);
        assert_eq!(direct.steps.len(), 1);
        assert_eq!(direct.steps[0].step, NetworkTestStepId::TargetConnect);
        assert_eq!(direct.steps[0].status, NetworkTestStepStatus::Failed);
        assert_eq!(
            direct.steps[0].failure,
            Some(NetworkTestFailureKind::ConnectFailed)
        );

        let proxied_tls = TestTls::for_names(&["probe.example"]);
        let (socks5_port, _) = fake_socks5(upstream).await;
        let (http_port, _) = fake_http_connect(upstream).await;
        for (kind, port) in [
            (ProxyKind::Socks5, socks5_port),
            (ProxyKind::HttpConnect, http_port),
        ] {
            let result = probe_route_with(
                Some(proxy_route(kind, port, None)),
                false,
                None,
                "probe.example",
                443,
                &OutboundPolicy::AllowAll,
                Ok(proxied_tls.client.clone()),
                Duration::from_secs(5),
            )
            .await;
            assert!(!result.ok, "{kind:?}");
            assert_eq!(result.steps.len(), 2, "{kind:?}");
            assert_eq!(result.steps[0].step, NetworkTestStepId::ProxyConnect);
            assert_eq!(result.steps[0].status, NetworkTestStepStatus::Passed);
            assert_eq!(result.steps[1].step, NetworkTestStepId::TargetConnect);
            assert_eq!(result.steps[1].status, NetworkTestStepStatus::Failed);
            assert_eq!(
                result.steps[1].failure,
                Some(NetworkTestFailureKind::ConnectFailed),
                "{kind:?}"
            );
        }
    }
}
