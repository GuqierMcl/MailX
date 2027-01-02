//! Pure update policy shared by the desktop and server hosts: release manifest
//! parsing, SemVer ordering, and the snapshot wire shape the frontend reads.
//! Nothing here touches the network, storage, or a UI toolkit.

use std::cmp::Ordering;
use std::fmt;
use std::net::Ipv6Addr;
use std::time::Duration;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::accounts::types::ProxyKind;
use crate::net::system_proxy::{self, OsProxySlots, ParsedRawProxy, RawEnvProxies};
use crate::secrets::{SecretStore, SecretValue};
use crate::settings::{DefaultNetworkRoute, NETWORK_PROXY_PASSWORD_SECRET, UpdateSource};

/// The release notes come from a remote manifest: cap what reaches the UI.
pub const NOTES_LIMIT: usize = 20_000;
/// The release manifest is a few kilobytes: a slow answer means a broken
/// network, not a slow link.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// Each source gets half of the check budget so primary + fallback still
/// completes within `CHECK_TIMEOUT`.
pub const CHECK_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(CHECK_TIMEOUT.as_secs() / 2);

pub const GITHUB_MANIFEST_URL: &str =
    "https://github.com/GuqierMcl/MailX/releases/latest/download/latest.json";
pub const CNB_MANIFEST_URL: &str =
    "https://cnb.cool/NIEEX/MailX/-/releases/latest/download/latest.json";

pub fn check_endpoints(source: UpdateSource) -> [&'static str; 2] {
    match source {
        UpdateSource::Github => [GITHUB_MANIFEST_URL, CNB_MANIFEST_URL],
        UpdateSource::Cnb => [CNB_MANIFEST_URL, GITHUB_MANIFEST_URL],
    }
}

/// Maximum username or password byte length permitted by RFC 1929 (SOCKS5).
pub const MAX_SOCKS5_CREDENTIAL_BYTES: usize = 255;

fn valid_proxy_password_bytes(password: &str, kind: ProxyKind, require_non_empty: bool) -> bool {
    if require_non_empty && password.is_empty() {
        return false;
    }
    if password.len() > crate::accounts::MAX_SECRET_BYTES
        || password.bytes().any(|b| matches!(b, b'\0' | b'\r' | b'\n'))
    {
        return false;
    }
    if kind == ProxyKind::Socks5 && password.len() > MAX_SOCKS5_CREDENTIAL_BYTES {
        return false;
    }
    true
}

fn valid_proxy_auth(auth: &Option<(String, SecretValue)>, kind: ProxyKind) -> bool {
    match auth {
        None => true,
        Some((username, password)) => {
            crate::accounts::valid_text(username, crate::accounts::MAX_PROXY_USERNAME_BYTES)
                && valid_proxy_password_bytes(password.expose_secret(), kind, false)
        }
    }
}

/// Sanitized proxy endpoint resolved for desktop updater HTTP requests.
#[derive(Clone)]
pub struct UpdaterProxy {
    pub kind: ProxyKind,
    /// When `true` on an `HttpConnect` proxy, the connection to the proxy
    /// itself uses outer TLS (`https://...`). Bare `host:port` values (such as
    /// Windows `https=127.0.0.1:7890`) keep `proxy_tls = false`.
    pub proxy_tls: bool,
    pub host: String,
    pub port: u16,
    pub auth: Option<(String, SecretValue)>,
}

impl UpdaterProxy {
    fn from_parsed_raw(entry: ParsedRawProxy) -> Self {
        Self {
            kind: entry.kind,
            proxy_tls: entry.proxy_tls,
            host: entry.host,
            port: entry.port,
            auth: entry.auth,
        }
    }

    /// Returns an ASCII/Punycode host string validated for TCP dialing and
    /// `hyper::Uri` authority formatting (bare IPv6 without brackets, IDNs
    /// normalized via UTS #46).
    pub fn normalized_connect_host(&self) -> Option<String> {
        if self.port == 0
            || (self.kind == ProxyKind::Socks5 && self.proxy_tls)
            || !valid_proxy_auth(&self.auth, self.kind)
        {
            return None;
        }
        let raw = self.host.trim();
        if raw.is_empty()
            || raw.chars().count() > 255
            || raw.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return None;
        }
        let bare_host = if raw.contains('[') || raw.contains(']') {
            let inner = raw.strip_prefix('[')?.strip_suffix(']')?;
            if inner.contains('[') || inner.contains(']') {
                return None;
            }
            inner
        } else {
            raw
        };
        if bare_host.is_empty()
            || bare_host
                .chars()
                .any(|c| matches!(c, '/' | '\\' | '?' | '#' | '@'))
        {
            return None;
        }
        if bare_host.contains(':') {
            bare_host.parse::<Ipv6Addr>().ok()?;
            Some(bare_host.to_owned())
        } else {
            let parsed = url::Host::parse(bare_host).ok()?;
            let ascii = parsed.to_string();
            if ascii.is_empty() || ascii.contains('%') {
                return None;
            }
            Some(ascii)
        }
    }

    /// Formats a `reqwest`- and `hyper`-validated proxy URI string.
    ///
    /// SOCKS5 proxies always use `socks5h://` so target hostnames are resolved
    /// by the proxy rather than local DNS. Credentials are percent-encoded with
    /// `NON_ALPHANUMERIC` so special characters round-trip safely without
    /// breaking authority parsing, and the returned string is zeroized on drop.
    pub fn to_proxy_uri_string(&self) -> Option<Zeroizing<String>> {
        let connect_host = self.normalized_connect_host()?;
        let host_port = if connect_host.contains(':') {
            format!("[{connect_host}]:{}", self.port)
        } else {
            format!("{connect_host}:{}", self.port)
        };
        let scheme = match (self.kind, self.proxy_tls) {
            (ProxyKind::HttpConnect, true) => "https",
            (ProxyKind::HttpConnect, false) => "http",
            (ProxyKind::Socks5, false) => "socks5h",
            (ProxyKind::Socks5, true) => return None,
        };
        let uri = match &self.auth {
            Some((username, password)) => {
                let user = utf8_percent_encode(username, NON_ALPHANUMERIC);
                let pass = utf8_percent_encode(password.expose_secret(), NON_ALPHANUMERIC);
                Zeroizing::new(format!("{scheme}://{user}:{pass}@{host_port}"))
            }
            None => Zeroizing::new(format!("{scheme}://{host_port}")),
        };
        // Validate with both `url::Url` (using its IDNA Punycode result) and
        // `hyper::Uri` so `hyper-util`'s proxy matcher can never reject the
        // entry and silently fall back to direct.
        let parsed = url::Url::parse(uri.as_str()).ok()?;
        parsed.as_str().parse::<hyper::Uri>().ok()?;
        uri.as_str().parse::<hyper::Uri>().ok()?;
        Some(uri)
    }
}

impl PartialEq for UpdaterProxy {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.proxy_tls == other.proxy_tls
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

impl Eq for UpdaterProxy {}

impl fmt::Debug for UpdaterProxy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UpdaterProxy")
            .field("kind", &self.kind)
            .field("proxy_tls", &self.proxy_tls)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("authenticated", &self.auth.is_some())
            .finish()
    }
}

/// Per-target route decision produced by [`UpdaterRoute`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdaterTargetRoute {
    Direct,
    Proxy(UpdaterProxy),
    Blocked,
}

/// Parsed state of a single proxy slot (env var or OS static proxy entry).
/// `Invalid` deliberately stores no raw text so credentials can never leak.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdaterProxySlot {
    #[default]
    Unset,
    Valid(Box<UpdaterProxy>),
    Invalid,
}

impl UpdaterProxySlot {
    fn from_os(slot: Option<Result<ParsedRawProxy, ()>>) -> Self {
        match slot {
            None => Self::Unset,
            Some(Err(())) => Self::Invalid,
            Some(Ok(raw)) => Self::from_parsed(raw),
        }
    }

    fn from_env(raw: Option<&str>, default_kind: ProxyKind) -> Self {
        let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Self::Unset;
        };
        match system_proxy::parse_proxy_spec_detailed(raw, default_kind) {
            Some(parsed) => Self::from_parsed(parsed),
            None => Self::Invalid,
        }
    }

    fn from_parsed(parsed: ParsedRawProxy) -> Self {
        let proxy = UpdaterProxy::from_parsed_raw(parsed);
        if proxy.to_proxy_uri_string().is_some() {
            Self::Valid(Box::new(proxy))
        } else {
            Self::Invalid
        }
    }

    fn resolve(&self) -> Option<UpdaterTargetRoute> {
        match self {
            Self::Unset => None,
            Self::Invalid => Some(UpdaterTargetRoute::Blocked),
            Self::Valid(proxy) => {
                if proxy.to_proxy_uri_string().is_some() {
                    Some(UpdaterTargetRoute::Proxy((**proxy).clone()))
                } else {
                    Some(UpdaterTargetRoute::Blocked)
                }
            }
        }
    }
}

/// Snapshot of proxy environment variables and static OS proxy settings reused
/// by the desktop updater so `system` mode follows standard per-scheme
/// precedence (`HTTPS_PROXY` -> `ALL_PROXY` -> OS `https`/`socks` for HTTPS;
/// `HTTP_PROXY` -> `ALL_PROXY` -> OS `http`/`socks` for HTTP) across Windows,
/// macOS, and Linux, failing closed strictly on the slot matched by a target.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemProxySnapshot {
    env_https: UpdaterProxySlot,
    env_http: UpdaterProxySlot,
    env_all: UpdaterProxySlot,
    env_no_proxy: Option<Vec<String>>,
    os_https: UpdaterProxySlot,
    os_http: UpdaterProxySlot,
    os_socks: UpdaterProxySlot,
    os_bypass: Vec<String>,
    os_bypass_simple_hostnames: bool,
}

impl SystemProxySnapshot {
    /// Refreshes and captures proxy environment variables and OS static proxy settings.
    pub fn detect() -> Self {
        let env = system_proxy::read_raw_env_proxies();
        let os = system_proxy::detect_updater_os_slots();
        Self::from_parts(env, os)
    }

    fn from_parts(env: RawEnvProxies, os: OsProxySlots) -> Self {
        Self {
            env_https: UpdaterProxySlot::from_env(env.https.as_deref(), ProxyKind::HttpConnect),
            env_http: UpdaterProxySlot::from_env(env.http.as_deref(), ProxyKind::HttpConnect),
            env_all: UpdaterProxySlot::from_env(env.all.as_deref(), ProxyKind::Socks5),
            env_no_proxy: env
                .no_proxy
                .as_deref()
                .map(system_proxy::parse_no_proxy_list),
            os_https: UpdaterProxySlot::from_os(os.https),
            os_http: UpdaterProxySlot::from_os(os.http),
            os_socks: UpdaterProxySlot::from_os(os.socks),
            os_bypass: os.bypass,
            os_bypass_simple_hostnames: os.bypass_simple_hostnames,
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self.env_https, UpdaterProxySlot::Unset)
            && matches!(self.env_http, UpdaterProxySlot::Unset)
            && matches!(self.env_all, UpdaterProxySlot::Unset)
            && matches!(self.os_https, UpdaterProxySlot::Unset)
            && matches!(self.os_http, UpdaterProxySlot::Unset)
            && matches!(self.os_socks, UpdaterProxySlot::Unset)
    }

    /// Returns all unique valid SOCKS5 proxy endpoints referenced by any slot
    /// in this snapshot (environment variables or OS `https`/`http`/`socks`).
    pub fn socks_proxies(&self) -> Vec<UpdaterProxy> {
        let mut result = Vec::new();
        for slot in [
            &self.env_https,
            &self.env_http,
            &self.env_all,
            &self.os_https,
            &self.os_http,
            &self.os_socks,
        ] {
            if let UpdaterProxySlot::Valid(proxy) = slot
                && proxy.kind == ProxyKind::Socks5
                && proxy.to_proxy_uri_string().is_some()
                && !result.contains(proxy.as_ref())
            {
                result.push((**proxy).clone());
            }
        }
        result
    }

    pub fn resolve_for_url(&self, url: &url::Url) -> UpdaterTargetRoute {
        let scheme = url.scheme();
        if !matches!(scheme, "https" | "http") {
            return UpdaterTargetRoute::Blocked;
        }
        let Some(host) = url.host_str() else {
            return UpdaterTargetRoute::Blocked;
        };
        let Some(port) = url.port_or_known_default() else {
            return UpdaterTargetRoute::Blocked;
        };
        if system_proxy::is_loopback_host(host) {
            return UpdaterTargetRoute::Direct;
        }
        if let Some(no_proxy) = &self.env_no_proxy
            && system_proxy::is_target_bypassed(no_proxy, false, host, port)
        {
            return UpdaterTargetRoute::Direct;
        }
        let env_primary = if scheme == "https" {
            &self.env_https
        } else {
            &self.env_http
        };
        if let Some(route) = env_primary.resolve().or_else(|| self.env_all.resolve()) {
            return route;
        }
        if system_proxy::is_target_bypassed(
            &self.os_bypass,
            self.os_bypass_simple_hostnames,
            host,
            port,
        ) {
            return UpdaterTargetRoute::Direct;
        }
        let os_primary = if scheme == "https" {
            &self.os_https
        } else {
            &self.os_http
        };
        os_primary
            .resolve()
            .or_else(|| self.os_socks.resolve())
            .unwrap_or(UpdaterTargetRoute::Direct)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test_snapshot(
        socks: Option<UpdaterProxy>,
        https: Option<UpdaterProxy>,
        http: Option<UpdaterProxy>,
        bypass: Vec<String>,
    ) -> Self {
        let to_slot = |proxy: Option<UpdaterProxy>| match proxy {
            None => UpdaterProxySlot::Unset,
            Some(proxy) if proxy.to_proxy_uri_string().is_some() => {
                UpdaterProxySlot::Valid(Box::new(proxy))
            }
            Some(_) => UpdaterProxySlot::Invalid,
        };
        Self {
            os_socks: to_slot(socks),
            os_https: to_slot(https),
            os_http: to_slot(http),
            os_bypass: bypass,
            ..Self::default()
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test_windows_snapshot(server: &str, override_list: Option<&str>) -> Self {
        Self::from_parts(
            RawEnvProxies::default(),
            system_proxy::parse_windows_updater_os(server, override_list),
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test_env_and_windows_snapshot(
        env_https: Option<&str>,
        env_http: Option<&str>,
        env_all: Option<&str>,
        env_no_proxy: Option<&str>,
        os_server: Option<&str>,
        os_override: Option<&str>,
    ) -> Self {
        let os = os_server
            .map(|server| system_proxy::parse_windows_updater_os(server, os_override))
            .unwrap_or_default();
        Self::from_parts(
            RawEnvProxies {
                https: env_https.map(str::to_owned),
                http: env_http.map(str::to_owned),
                all: env_all.map(str::to_owned),
                no_proxy: env_no_proxy.map(str::to_owned),
            },
            os,
        )
    }
}

/// Effective outbound route for desktop updater check and download requests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdaterRoute {
    System(SystemProxySnapshot),
    Direct,
    Custom(UpdaterProxy),
    Blocked,
}

impl Default for UpdaterRoute {
    fn default() -> Self {
        Self::System(SystemProxySnapshot::default())
    }
}

impl UpdaterRoute {
    pub fn is_blocked(&self) -> bool {
        matches!(self, Self::Blocked)
    }

    pub fn resolve_for_url(&self, url: &url::Url) -> UpdaterTargetRoute {
        match self {
            Self::Blocked => UpdaterTargetRoute::Blocked,
            Self::Direct => UpdaterTargetRoute::Direct,
            Self::Custom(proxy) => {
                if proxy.to_proxy_uri_string().is_some() {
                    UpdaterTargetRoute::Proxy(proxy.clone())
                } else {
                    UpdaterTargetRoute::Blocked
                }
            }
            Self::System(snapshot) => snapshot.resolve_for_url(url),
        }
    }
}

/// Resolves `AppSettings.network.route` and `mailx/network/proxy-password`
/// into an [`UpdaterRoute`]. Fails closed (`UpdaterRoute::Blocked`) whenever a
/// custom proxy requires authentication and the username is invalid/whitespace-only,
/// the password is missing/empty/over RFC 1929 limits (for SOCKS5)/contains
/// NUL or CR/LF, or `SecretStore` cannot be read.
pub fn resolve_updater_route(
    route: &DefaultNetworkRoute,
    secrets: &dyn SecretStore,
) -> UpdaterRoute {
    match route {
        DefaultNetworkRoute::System => UpdaterRoute::System(SystemProxySnapshot::detect()),
        DefaultNetworkRoute::Direct => UpdaterRoute::Direct,
        DefaultNetworkRoute::Custom {
            proxy_kind,
            host,
            port,
            username,
            ..
        } => {
            let host = host.trim();
            let auth = if username.is_empty() {
                None
            } else {
                if !crate::accounts::valid_text(username, crate::accounts::MAX_PROXY_USERNAME_BYTES)
                {
                    return UpdaterRoute::Blocked;
                }
                let password = match secrets.get(NETWORK_PROXY_PASSWORD_SECRET) {
                    Ok(Some(value))
                        if valid_proxy_password_bytes(value.expose_secret(), *proxy_kind, true) =>
                    {
                        value
                    }
                    _ => return UpdaterRoute::Blocked,
                };
                Some((username.to_owned(), password))
            };
            let proxy = UpdaterProxy {
                kind: *proxy_kind,
                proxy_tls: false,
                host: host.to_owned(),
                port: *port,
                auth,
            };
            if proxy.to_proxy_uri_string().is_some() {
                UpdaterRoute::Custom(proxy)
            } else {
                UpdaterRoute::Blocked
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FailureStage {
    Check,
    Download,
    Install,
}

/// Release information stays available while its package is downloading or ready.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseDetails {
    pub current: String,
    pub notes: Option<String>,
    /// Publication time, seconds since the Unix epoch.
    pub date: Option<i64>,
}

/// What the frontend may know. Download failures retain the release details,
/// while remote and system error text never reaches the UI or the logs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum UpdateState {
    Idle,
    Checking,
    #[serde(rename_all = "camelCase")]
    Available {
        version: String,
        #[serde(flatten)]
        details: ReleaseDetails,
    },
    #[serde(rename_all = "camelCase")]
    Downloading {
        version: String,
        #[serde(flatten)]
        details: ReleaseDetails,
        downloaded: u64,
        total: Option<u64>,
    },
    Ready {
        version: String,
        #[serde(flatten)]
        details: ReleaseDetails,
    },
    Failed {
        stage: FailureStage,
        /// The version whose download failed, so the modal can still name it.
        version: Option<String>,
        #[serde(flatten)]
        details: Option<ReleaseDetails>,
    },
}

impl UpdateState {
    /// Recheck known releases too: a release can be withdrawn or superseded.
    pub fn may_check(&self) -> bool {
        !matches!(self, Self::Checking | Self::Downloading { .. })
    }

    pub fn may_download(&self) -> bool {
        matches!(
            self,
            Self::Available { .. }
                | Self::Failed {
                    stage: FailureStage::Download | FailureStage::Install,
                    ..
                }
        )
    }

    pub fn may_cancel(&self) -> bool {
        matches!(self, Self::Downloading { .. })
    }

    pub fn may_restart(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }
}

/// Details of the version that was just installed so the app can render
/// localized release notes offline even after the one-time toast is dismissed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledUpdate {
    pub version: String,
    #[serde(flatten)]
    pub details: ReleaseDetails,
}

/// What the frontend receives: the state plus what this edition can do with
/// it. A server edition reports `can_install: false` and only notifies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub can_install: bool,
    pub install_on_quit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_update_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_update: Option<InstalledUpdate>,
    #[serde(flatten)]
    pub state: UpdateState,
}

pub fn cap_notes(notes: Option<String>) -> Option<String> {
    let notes = notes?;
    let notes = notes.trim();
    if notes.is_empty() {
        return None;
    }
    Some(notes.chars().take(NOTES_LIMIT).collect())
}

/// The part of `latest.json` every edition reads. `platforms` is not here:
/// a notify-only edition has no use for it and must not require it.
#[derive(Debug, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub pub_date: Option<String>,
}

pub fn parse_manifest(text: &str) -> Option<Manifest> {
    let mut manifest: Manifest = serde_json::from_str(text).ok()?;
    Version::parse(&manifest.version)?;
    manifest.version = normalize_version(&manifest.version);
    Some(manifest)
}

/// The manifest's version is shown and turned into a release tag URL, so a
/// tolerated leading `v`, surrounding whitespace or build metadata is removed
/// before it reaches the UI.
fn normalize_version(text: &str) -> String {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    text.split('+').next().unwrap_or(text).to_owned()
}

/// `MAJOR.MINOR.PATCH[-prerelease]`, ordered like semver (build metadata is
/// ignored). A leading `v` is tolerated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<PreIdent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PreIdent {
    Number(u64),
    Text(String),
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut numbers = core.split('.');
        let mut parts = [0_u64; 3];
        for part in &mut parts {
            *part = numbers.next()?.parse().ok()?;
        }
        if numbers.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(pre) => pre
                .split('.')
                .map(|ident| match ident.parse::<u64>() {
                    Ok(number) => Some(PreIdent::Number(number)),
                    Err(_) if !ident.is_empty() => Some(PreIdent::Text(ident.to_string())),
                    Err(_) => None,
                })
                .collect::<Option<Vec<_>>>()?,
        };
        Some(Self { core: parts, pre })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core.cmp(&other.core).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A release outranks its own pre-releases.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            }
        })
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Number(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Number(_)) => Ordering::Greater,
        }
    }
}

/// Whether `candidate` is a newer version than `current`. Unparseable input
/// is never newer.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    match (Version::parse(current), Version::parse(candidate)) {
        (Some(current), Some(candidate)) => candidate > current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_order_like_semver() {
        let ordered = [
            "0.1.0-alpha.2",
            "0.1.0-alpha.10",
            "0.1.0-beta",
            "0.1.0",
            "0.1.1",
            "0.2.0",
            "1.0.0",
        ];
        for pair in ordered.windows(2) {
            assert!(is_newer(pair[0], pair[1]), "{pair:?}");
            assert!(!is_newer(pair[1], pair[0]), "{pair:?}");
        }
        assert!(!is_newer("0.1.0", "v0.1.0+build5"));
        assert!(is_newer("v0.1.0", "0.1.1"));
    }

    #[test]
    fn unparseable_versions_are_never_newer() {
        for bad in ["", "1", "1.2", "1.2.3.4", "a.b.c", "1.2.3-", "1.2.3-a..b"] {
            assert!(Version::parse(bad).is_none(), "{bad}");
            assert!(!is_newer("0.1.0", bad), "{bad}");
            assert!(!is_newer(bad, "0.1.0"), "{bad}");
        }
    }

    #[test]
    fn manifests_parse_without_platforms() {
        let text = r#"{"version":"0.2.0","notes":"- fixed","pub_date":"2026-01-02T03:04:05Z"}"#;
        let manifest = parse_manifest(text).unwrap();
        assert_eq!(manifest.version, "0.2.0");
        assert_eq!(manifest.notes.as_deref(), Some("- fixed"));
        assert_eq!(manifest.pub_date.as_deref(), Some("2026-01-02T03:04:05Z"));
        let bare = parse_manifest(r#"{"version":"0.2.0"}"#).unwrap();
        assert_eq!((bare.notes, bare.pub_date), (None, None));
        let full =
            r#"{"version":"0.2.0","platforms":{"darwin-aarch64":{"url":"u","signature":"s"}}}"#;
        assert!(parse_manifest(full).is_some());
        let normalized = parse_manifest(r#"{"version":" v0.2.0+build.5 "}"#).unwrap();
        assert_eq!(normalized.version, "0.2.0");
    }

    #[test]
    fn invalid_manifests_are_rejected() {
        for bad in ["", "{}", "[]", r#"{"version":"soon"}"#, r#"{"version":3}"#] {
            assert!(parse_manifest(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn notes_are_trimmed_and_capped() {
        assert_eq!(cap_notes(None), None);
        assert_eq!(cap_notes(Some("  \n ".into())), None);
        assert_eq!(cap_notes(Some(" hi ".into())).as_deref(), Some("hi"));
        let long = "字".repeat(NOTES_LIMIT + 10);
        assert_eq!(cap_notes(Some(long)).unwrap().chars().count(), NOTES_LIMIT);
    }

    #[test]
    fn snapshots_carry_the_capability_flat() {
        let json = serde_json::to_value(Snapshot {
            can_install: false,
            install_on_quit: false,
            installed_update_version: Some("0.1.0".into()),
            installed_update: Some(InstalledUpdate {
                version: "0.1.0".into(),
                details: ReleaseDetails {
                    current: "0.0.9".into(),
                    notes: Some("- Installed note".into()),
                    date: Some(1767254400),
                },
            }),
            state: UpdateState::Available {
                version: "0.2.0".into(),
                details: ReleaseDetails {
                    current: "0.1.0".into(),
                    notes: None,
                    date: None,
                },
            },
        })
        .unwrap();
        assert_eq!(json["canInstall"], false);
        assert_eq!(json["installedUpdateVersion"], "0.1.0");
        assert_eq!(json["installedUpdate"]["version"], "0.1.0");
        assert_eq!(json["installedUpdate"]["current"], "0.0.9");
        assert_eq!(json["installedUpdate"]["notes"], "- Installed note");
        assert_eq!(json["installedUpdate"]["date"], 1767254400);
        assert_eq!(json["phase"], "available");
        assert_eq!(json["version"], "0.2.0");
        assert_eq!(json["current"], "0.1.0");
    }

    struct FailingSecrets(crate::secrets::SecretStoreError);

    impl SecretStore for FailingSecrets {
        fn get(&self, _key: &str) -> Result<Option<SecretValue>, crate::secrets::SecretStoreError> {
            Err(self.0)
        }
        fn set(
            &self,
            _key: &str,
            _value: &SecretValue,
        ) -> Result<(), crate::secrets::SecretStoreError> {
            Err(self.0)
        }
        fn delete(&self, _key: &str) -> Result<(), crate::secrets::SecretStoreError> {
            Err(self.0)
        }
    }

    #[test]
    fn custom_proxy_uris_use_socks5h_bracket_ipv6_and_encode_credentials() {
        let secrets = crate::secrets::test_support::MemorySecrets::default();
        let special_user = "alice@corp:dev%1 [ops]|^\"中";
        let special_pass = "p@ss:word%20 [1]|^\"秘";
        secrets
            .set(
                NETWORK_PROXY_PASSWORD_SECRET,
                &SecretValue::new(special_pass.into()),
            )
            .unwrap();

        let socks = resolve_updater_route(
            &DefaultNetworkRoute::Custom {
                proxy_kind: ProxyKind::Socks5,
                host: "::1".into(),
                port: 10808,
                username: special_user.into(),
                image_proxy_dns: false,
            },
            &secrets,
        );
        let UpdaterRoute::Custom(proxy) = &socks else {
            panic!("expected custom socks proxy, got {socks:?}");
        };
        let uri = proxy.to_proxy_uri_string().unwrap();
        assert!(
            uri.starts_with("socks5h://"),
            "expected socks5h://, got {}",
            uri.as_str()
        );
        assert!(
            uri.ends_with("@[::1]:10808"),
            "unexpected host:port in {}",
            uri.as_str()
        );

        let parsed = url::Url::parse(uri.as_str()).unwrap();
        assert_eq!(parsed.scheme(), "socks5h");
        assert_eq!(parsed.host_str(), Some("[::1]"));
        assert_eq!(parsed.port(), Some(10808));
        let decoded_user = percent_encoding::percent_decode_str(parsed.username())
            .decode_utf8_lossy()
            .into_owned();
        let decoded_pass = percent_encoding::percent_decode_str(parsed.password().unwrap())
            .decode_utf8_lossy()
            .into_owned();
        assert_eq!(decoded_user, special_user);
        assert_eq!(decoded_pass, special_pass);

        let bracketed_http = resolve_updater_route(
            &DefaultNetworkRoute::Custom {
                proxy_kind: ProxyKind::HttpConnect,
                host: "[2001:db8::1]".into(),
                port: 8080,
                username: String::new(),
                image_proxy_dns: false,
            },
            &secrets,
        );
        let UpdaterRoute::Custom(http_proxy) = bracketed_http else {
            panic!("expected custom http proxy");
        };
        assert_eq!(
            http_proxy.to_proxy_uri_string().unwrap().as_str(),
            "http://[2001:db8::1]:8080"
        );

        let debug = format!("{socks:?}");
        assert!(!debug.contains(special_user), "username leaked: {debug}");
        assert!(!debug.contains(special_pass), "password leaked: {debug}");
        assert!(debug.contains("authenticated: true"));

        for bad_host in [
            "",
            "127.0.0.1/evil",
            "host@evil",
            "bad host",
            "not:ipv6:addr",
        ] {
            let blocked = resolve_updater_route(
                &DefaultNetworkRoute::Custom {
                    proxy_kind: ProxyKind::HttpConnect,
                    host: bad_host.into(),
                    port: 8080,
                    username: String::new(),
                    image_proxy_dns: false,
                },
                &secrets,
            );
            assert!(blocked.is_blocked(), "expected blocked for {bad_host:?}");
        }
        assert!(
            resolve_updater_route(
                &DefaultNetworkRoute::Custom {
                    proxy_kind: ProxyKind::HttpConnect,
                    host: "127.0.0.1".into(),
                    port: 0,
                    username: String::new(),
                    image_proxy_dns: false,
                },
                &secrets,
            )
            .is_blocked()
        );
    }

    #[test]
    fn custom_proxy_with_username_fails_closed_when_secret_is_missing_empty_or_unreadable() {
        let custom = DefaultNetworkRoute::Custom {
            proxy_kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: 7890,
            username: "alice".into(),
            image_proxy_dns: false,
        };

        let missing = crate::secrets::test_support::MemorySecrets::default();
        assert_eq!(
            resolve_updater_route(&custom, &missing),
            UpdaterRoute::Blocked
        );

        let empty = crate::secrets::test_support::MemorySecrets::default();
        empty
            .set(
                NETWORK_PROXY_PASSWORD_SECRET,
                &SecretValue::new(String::new()),
            )
            .unwrap();
        assert_eq!(
            resolve_updater_route(&custom, &empty),
            UpdaterRoute::Blocked
        );

        let control = crate::secrets::test_support::MemorySecrets::default();
        control
            .set(
                NETWORK_PROXY_PASSWORD_SECRET,
                &SecretValue::new("bad\npass".into()),
            )
            .unwrap();
        assert_eq!(
            resolve_updater_route(&custom, &control),
            UpdaterRoute::Blocked
        );

        for err in [
            crate::secrets::SecretStoreError::Locked,
            crate::secrets::SecretStoreError::Unavailable,
            crate::secrets::SecretStoreError::Failed,
        ] {
            assert_eq!(
                resolve_updater_route(&custom, &FailingSecrets(err)),
                UpdaterRoute::Blocked
            );
        }

        // No username means unauthenticated proxy does not touch SecretStore.
        let unauth = DefaultNetworkRoute::Custom {
            proxy_kind: ProxyKind::HttpConnect,
            host: "127.0.0.1".into(),
            port: 7890,
            username: String::new(),
            image_proxy_dns: false,
        };
        assert!(matches!(
            resolve_updater_route(
                &unauth,
                &FailingSecrets(crate::secrets::SecretStoreError::Locked),
            ),
            UpdaterRoute::Custom(_)
        ));
    }

    #[test]
    fn direct_and_cross_platform_system_snapshots_resolve_primary_and_redirect_urls() {
        let manifest_url = url::Url::parse(GITHUB_MANIFEST_URL).unwrap();
        let redirect_url =
            url::Url::parse("https://objects.githubusercontent.com/assets/MailX.exe").unwrap();
        let cnb_url = url::Url::parse(CNB_MANIFEST_URL).unwrap();
        let loopback_url = url::Url::parse("https://127.0.0.1:8443/latest.json").unwrap();

        assert_eq!(
            UpdaterRoute::Direct.resolve_for_url(&manifest_url),
            UpdaterTargetRoute::Direct
        );

        // Windows per-scheme registry format + bypass list.
        let win = UpdaterRoute::System(SystemProxySnapshot::from_parts(
            RawEnvProxies::default(),
            system_proxy::parse_windows_updater_os(
                "http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:7892",
                Some("localhost;127.*;cnb.cool"),
            ),
        ));
        assert!(matches!(
            win.resolve_for_url(&manifest_url),
            UpdaterTargetRoute::Proxy(ref p) if p.kind == ProxyKind::HttpConnect && !p.proxy_tls && p.port == 7891
        ));
        assert!(matches!(
            win.resolve_for_url(&redirect_url),
            UpdaterTargetRoute::Proxy(ref p) if p.kind == ProxyKind::HttpConnect && !p.proxy_tls && p.port == 7891
        ));
        assert_eq!(win.resolve_for_url(&cnb_url), UpdaterTargetRoute::Direct);
        assert_eq!(
            win.resolve_for_url(&loopback_url),
            UpdaterTargetRoute::Direct
        );

        // Windows SOCKS-only fallback still routes HTTPS through SOCKS5.
        let win_socks = UpdaterRoute::System(SystemProxySnapshot::test_windows_snapshot(
            "socks=127.0.0.1:7892",
            Some("cnb.cool"),
        ));
        assert!(matches!(
            win_socks.resolve_for_url(&manifest_url),
            UpdaterTargetRoute::Proxy(ref p) if p.kind == ProxyKind::Socks5 && p.port == 7892
        ));
        assert_eq!(
            win_socks.resolve_for_url(&cnb_url),
            UpdaterTargetRoute::Direct
        );

        // macOS scutil deterministic precedence: explicit HTTPSProxy beats SOCKSProxy for HTTPS;
        // SOCKS-only config routes HTTPS via SOCKS5.
        let mac_both = UpdaterRoute::System(SystemProxySnapshot::from_parts(
            RawEnvProxies::default(),
            system_proxy::parse_macos_updater_os(
                "
<dictionary> {
  ExceptionsList : <array> {
    0 : cnb.cool
  }
  HTTPSEnable : 1
  HTTPSProxy : 127.0.0.1
  HTTPSPort : 7890
  SOCKSEnable : 1
  SOCKSProxy : 127.0.0.1
  SOCKSPort : 1080
}
",
            ),
        ));
        assert!(matches!(
            mac_both.resolve_for_url(&manifest_url),
            UpdaterTargetRoute::Proxy(ref p) if p.kind == ProxyKind::HttpConnect && !p.proxy_tls && p.port == 7890
        ));
        let mac = UpdaterRoute::System(SystemProxySnapshot::from_parts(
            RawEnvProxies::default(),
            system_proxy::parse_macos_updater_os(
                "
<dictionary> {
  ExceptionsList : <array> {
    0 : cnb.cool
  }
  SOCKSEnable : 1
  SOCKSProxy : 127.0.0.1
  SOCKSPort : 1080
}
",
            ),
        ));
        assert!(matches!(
            mac.resolve_for_url(&manifest_url),
            UpdaterTargetRoute::Proxy(ref p) if p.kind == ProxyKind::Socks5 && p.port == 1080
        ));
        assert_eq!(mac.resolve_for_url(&cnb_url), UpdaterTargetRoute::Direct);

        // Linux env with credentials (and redacted Debug).
        let linux_env = UpdaterRoute::System(SystemProxySnapshot::from_parts(
            RawEnvProxies {
                all: Some("socks5h://sysuser:sys%40secret@127.0.0.1:1081".into()),
                no_proxy: Some("cnb.cool".into()),
                ..RawEnvProxies::default()
            },
            OsProxySlots::default(),
        ));
        assert!(matches!(
            linux_env.resolve_for_url(&manifest_url),
            UpdaterTargetRoute::Proxy(ref p)
                if p.kind == ProxyKind::Socks5
                    && !p.proxy_tls
                    && p.port == 1081
                    && p.auth.as_ref().is_some_and(|(u, pw)| u == "sysuser" && pw.expose_secret() == "sys@secret")
        ));
        assert_eq!(
            linux_env.resolve_for_url(&cnb_url),
            UpdaterTargetRoute::Direct
        );
        let debug = format!("{linux_env:?}");
        assert!(
            !debug.contains("sysuser"),
            "system username leaked: {debug}"
        );
        assert!(
            !debug.contains("sys@secret"),
            "system password leaked: {debug}"
        );

        // Linux GNOME gsettings fallback: HTTPS slot beats SOCKS slot for HTTPS.
        let gnome = UpdaterRoute::System(SystemProxySnapshot::from_parts(
            RawEnvProxies::default(),
            system_proxy::parse_gnome_updater_os(
                Some("127.0.0.1"),
                Some(7891),
                Some("127.0.0.1"),
                Some(7890),
                true,
                Some("127.0.0.1"),
                Some(7890),
                Some("['localhost', 'cnb.cool']"),
            ),
        ));
        assert!(matches!(
            gnome.resolve_for_url(&redirect_url),
            UpdaterTargetRoute::Proxy(ref p) if p.kind == ProxyKind::HttpConnect && p.port == 7890
        ));
        assert_eq!(gnome.resolve_for_url(&cnb_url), UpdaterTargetRoute::Direct);
    }

    #[test]
    fn credential_parity_rfc1929_bounds_and_idn_hosts_match_core_semantics() {
        let secrets = crate::secrets::test_support::MemorySecrets::default();
        secrets
            .set(
                NETWORK_PROXY_PASSWORD_SECRET,
                &SecretValue::new("tab\tpass".into()),
            )
            .unwrap();

        // Whitespace-only usernames must fail closed instead of downgrading to unauthenticated.
        for blank_user in ["   ", "\t"] {
            assert_eq!(
                resolve_updater_route(
                    &DefaultNetworkRoute::Custom {
                        proxy_kind: ProxyKind::HttpConnect,
                        host: "127.0.0.1".into(),
                        port: 8080,
                        username: blank_user.into(),
                        image_proxy_dns: false,
                    },
                    &secrets,
                ),
                UpdaterRoute::Blocked,
                "blank username {blank_user:?} must fail closed"
            );
        }

        // Valid username with leading/trailing spaces is preserved verbatim, and TAB in password works.
        let padded = resolve_updater_route(
            &DefaultNetworkRoute::Custom {
                proxy_kind: ProxyKind::Socks5,
                host: "127.0.0.1".into(),
                port: 1080,
                username: " alice ".into(),
                image_proxy_dns: false,
            },
            &secrets,
        );
        match padded {
            UpdaterRoute::Custom(proxy) => {
                let (user, pass) = proxy.auth.unwrap();
                assert_eq!(user, " alice ");
                assert_eq!(pass.expose_secret(), "tab\tpass");
            }
            other => panic!("expected Custom route, got {other:?}"),
        }

        // NUL, CR, and LF remain rejected in passwords.
        for bad_pw in ["bad\0pass", "bad\rpass", "bad\npass"] {
            let s = crate::secrets::test_support::MemorySecrets::default();
            s.set(
                NETWORK_PROXY_PASSWORD_SECRET,
                &SecretValue::new(bad_pw.into()),
            )
            .unwrap();
            assert_eq!(
                resolve_updater_route(
                    &DefaultNetworkRoute::Custom {
                        proxy_kind: ProxyKind::HttpConnect,
                        host: "127.0.0.1".into(),
                        port: 8080,
                        username: "alice".into(),
                        image_proxy_dns: false,
                    },
                    &s,
                ),
                UpdaterRoute::Blocked
            );
        }

        // SOCKS5 enforces RFC 1929 255-byte password limit; HTTP CONNECT permits longer passwords.
        let exact_255 = crate::secrets::test_support::MemorySecrets::default();
        exact_255
            .set(
                NETWORK_PROXY_PASSWORD_SECRET,
                &SecretValue::new("p".repeat(255)),
            )
            .unwrap();
        assert!(matches!(
            resolve_updater_route(
                &DefaultNetworkRoute::Custom {
                    proxy_kind: ProxyKind::Socks5,
                    host: "127.0.0.1".into(),
                    port: 1080,
                    username: "alice".into(),
                    image_proxy_dns: false,
                },
                &exact_255,
            ),
            UpdaterRoute::Custom(_)
        ));
        let over_255 = crate::secrets::test_support::MemorySecrets::default();
        over_255
            .set(
                NETWORK_PROXY_PASSWORD_SECRET,
                &SecretValue::new("p".repeat(256)),
            )
            .unwrap();
        assert_eq!(
            resolve_updater_route(
                &DefaultNetworkRoute::Custom {
                    proxy_kind: ProxyKind::Socks5,
                    host: "127.0.0.1".into(),
                    port: 1080,
                    username: "alice".into(),
                    image_proxy_dns: false,
                },
                &over_255,
            ),
            UpdaterRoute::Blocked
        );
        assert!(matches!(
            resolve_updater_route(
                &DefaultNetworkRoute::Custom {
                    proxy_kind: ProxyKind::HttpConnect,
                    host: "127.0.0.1".into(),
                    port: 8080,
                    username: "alice".into(),
                    image_proxy_dns: false,
                },
                &over_255,
            ),
            UpdaterRoute::Custom(_)
        ));

        // Non-ASCII IDN hostnames normalize to Punycode ASCII for both HTTP and SOCKS5.
        let idn = resolve_updater_route(
            &DefaultNetworkRoute::Custom {
                proxy_kind: ProxyKind::HttpConnect,
                host: "代理.corp.internal".into(),
                port: 8080,
                username: String::new(),
                image_proxy_dns: false,
            },
            &secrets,
        );
        let UpdaterRoute::Custom(idn_proxy) = idn else {
            panic!("expected IDN proxy to resolve, got {idn:?}");
        };
        let connect_host = idn_proxy.normalized_connect_host().unwrap();
        assert!(
            connect_host.is_ascii(),
            "expected Punycode ASCII: {connect_host}"
        );
        assert!(connect_host.starts_with("xn--"), "{connect_host}");
        assert!(
            idn_proxy
                .to_proxy_uri_string()
                .unwrap()
                .starts_with(&format!("http://{connect_host}:8080"))
        );

        // System snapshot with empty-password HTTP env proxy remains usable.
        let env_token_only = SystemProxySnapshot::test_env_and_windows_snapshot(
            Some("http://token-only@127.0.0.1:8080"),
            None,
            None,
            None,
            None,
            None,
        );
        let manifest_url = url::Url::parse(GITHUB_MANIFEST_URL).unwrap();
        assert!(matches!(
            env_token_only.resolve_for_url(&manifest_url),
            UpdaterTargetRoute::Proxy(ref p) if p.port == 8080 && !p.proxy_tls
        ));
    }

    #[test]
    fn env_proxy_overrides_os_static_proxy_and_no_proxy_merges_into_os_snapshot() {
        let manifest_url = url::Url::parse(GITHUB_MANIFEST_URL).unwrap();
        let cnb_url = url::Url::parse(CNB_MANIFEST_URL).unwrap();

        // Env proxy wins over OS static proxy on all platforms.
        let env_wins = UpdaterRoute::System(SystemProxySnapshot::test_env_and_windows_snapshot(
            Some("http://127.0.0.1:9999"),
            None,
            None,
            Some("cnb.cool"),
            Some("https=127.0.0.1:7891"),
            Some("localhost"),
        ));
        assert!(matches!(
            env_wins.resolve_for_url(&manifest_url),
            UpdaterTargetRoute::Proxy(ref p) if p.port == 9999
        ));
        assert_eq!(
            env_wins.resolve_for_url(&cnb_url),
            UpdaterTargetRoute::Direct
        );

        // When only NO_PROXY is set, it applies alongside the OS static proxy bypass list.
        let merged_bypass =
            UpdaterRoute::System(SystemProxySnapshot::test_env_and_windows_snapshot(
                None,
                None,
                None,
                Some("cnb.cool"),
                Some("https=127.0.0.1:7891"),
                Some("localhost"),
            ));
        assert!(matches!(
            merged_bypass.resolve_for_url(&manifest_url),
            UpdaterTargetRoute::Proxy(ref p) if p.port == 7891
        ));
        assert_eq!(
            merged_bypass.resolve_for_url(&cnb_url),
            UpdaterTargetRoute::Direct
        );
    }

    #[test]
    fn https_proxy_scheme_preserves_outer_tls_without_downgrading_windows_bare_host() {
        let https_url = url::Url::parse(GITHUB_MANIFEST_URL).unwrap();

        let env_tls = SystemProxySnapshot::test_env_and_windows_snapshot(
            Some("https://tlsuser:tlspass@proxy.example:8443"),
            None,
            None,
            None,
            None,
            None,
        );
        let UpdaterTargetRoute::Proxy(tls_proxy) = env_tls.resolve_for_url(&https_url) else {
            panic!("expected TLS HTTP proxy");
        };
        assert_eq!(tls_proxy.kind, ProxyKind::HttpConnect);
        assert!(tls_proxy.proxy_tls);
        assert_eq!(tls_proxy.port, 8443);
        let uri = tls_proxy.to_proxy_uri_string().unwrap();
        assert_eq!(uri.as_str(), "https://tlsuser:tlspass@proxy.example:8443");
        let debug = format!("{tls_proxy:?}");
        assert!(!debug.contains("tlsuser"), "username leaked: {debug}");
        assert!(!debug.contains("tlspass"), "password leaked: {debug}");
        assert!(debug.contains("proxy_tls: true"), "{debug}");

        let env_tls_default_port = SystemProxySnapshot::test_env_and_windows_snapshot(
            Some("https://proxy.example"),
            None,
            None,
            None,
            None,
            None,
        );
        let UpdaterTargetRoute::Proxy(default_tls) =
            env_tls_default_port.resolve_for_url(&https_url)
        else {
            panic!("expected default-port TLS proxy");
        };
        assert!(default_tls.proxy_tls);
        assert_eq!(default_tls.port, 443);
        assert_eq!(
            default_tls.to_proxy_uri_string().unwrap().as_str(),
            "https://proxy.example:443"
        );

        let win_plain = SystemProxySnapshot::test_windows_snapshot("https=127.0.0.1:7890", None);
        let UpdaterTargetRoute::Proxy(plain_proxy) = win_plain.resolve_for_url(&https_url) else {
            panic!("expected Windows plain CONNECT proxy");
        };
        assert!(!plain_proxy.proxy_tls);
        assert_eq!(
            plain_proxy.to_proxy_uri_string().unwrap().as_str(),
            "http://127.0.0.1:7890"
        );

        let win_tls =
            SystemProxySnapshot::test_windows_snapshot("https=https://proxy.example:8443", None);
        let UpdaterTargetRoute::Proxy(win_tls_proxy) = win_tls.resolve_for_url(&https_url) else {
            panic!("expected Windows explicit TLS proxy");
        };
        assert!(win_tls_proxy.proxy_tls);
        assert_eq!(
            win_tls_proxy.to_proxy_uri_string().unwrap().as_str(),
            "https://proxy.example:8443"
        );

        // Windows single URL and per-scheme URL containing `=` in credentials must keep outer TLS.
        for spec in [
            "https://u:p=@proxy.example:8443",
            "https://u:p%3D@proxy.example:8443",
            "https=https://u:p=@proxy.example:8443",
            "http=127.0.0.1:7890;https=https://u:p=@proxy.example:8443",
        ] {
            let snap = SystemProxySnapshot::test_windows_snapshot(spec, None);
            let UpdaterTargetRoute::Proxy(proxy) = snap.resolve_for_url(&https_url) else {
                panic!("expected TLS proxy for {spec:?}");
            };
            assert!(proxy.proxy_tls, "expected proxy_tls for {spec:?}");
            assert_eq!(proxy.port, 8443);
            assert_eq!(
                proxy
                    .auth
                    .as_ref()
                    .map(|(u, pw)| (u.as_str(), pw.expose_secret())),
                Some(("u", "p=")),
                "unexpected credentials parsed for {spec:?}"
            );
            assert!(
                proxy.to_proxy_uri_string().unwrap().starts_with("https://"),
                "expected https:// scheme for {spec:?}"
            );
        }

        // Socks5 with `proxy_tls = true` is invalid and rejected.
        let bad_socks_tls = UpdaterProxy {
            kind: ProxyKind::Socks5,
            proxy_tls: true,
            host: "127.0.0.1".into(),
            port: 1080,
            auth: None,
        };
        assert!(bad_socks_tls.to_proxy_uri_string().is_none());
    }

    #[test]
    fn system_mode_per_scheme_precedence_multi_slot_socks_and_scoped_fail_closed() {
        let https_url = url::Url::parse(GITHUB_MANIFEST_URL).unwrap();
        let cnb_url = url::Url::parse(CNB_MANIFEST_URL).unwrap();
        let http_url = url::Url::parse("http://example.com/update").unwrap();

        // Windows `https=socks5://...` is surfaced via `socks_proxies()` and selected for HTTPS.
        let win_https_socks =
            SystemProxySnapshot::test_windows_snapshot("https=socks5://127.0.0.1:1080", None);
        let socks_list = win_https_socks.socks_proxies();
        assert_eq!(socks_list.len(), 1);
        assert_eq!(socks_list[0].kind, ProxyKind::Socks5);
        assert_eq!(socks_list[0].port, 1080);
        assert_eq!(
            win_https_socks.resolve_for_url(&https_url),
            UpdaterTargetRoute::Proxy(socks_list[0].clone())
        );

        // `HTTP_PROXY` alone must never hijack HTTPS targets; it falls back to OS HTTPS proxy (or Direct).
        let http_only_with_os = SystemProxySnapshot::test_env_and_windows_snapshot(
            None,
            Some("http://127.0.0.1:8080"),
            None,
            None,
            Some("https=127.0.0.1:7891"),
            None,
        );
        assert!(matches!(
            http_only_with_os.resolve_for_url(&https_url),
            UpdaterTargetRoute::Proxy(ref p) if p.port == 7891
        ));
        assert!(matches!(
            http_only_with_os.resolve_for_url(&http_url),
            UpdaterTargetRoute::Proxy(ref p) if p.port == 8080
        ));

        let http_only_no_os = SystemProxySnapshot::test_env_and_windows_snapshot(
            None,
            Some("http://127.0.0.1:8080"),
            None,
            None,
            None,
            None,
        );
        assert_eq!(
            http_only_no_os.resolve_for_url(&https_url),
            UpdaterTargetRoute::Direct
        );
        assert!(matches!(
            http_only_no_os.resolve_for_url(&http_url),
            UpdaterTargetRoute::Proxy(ref p) if p.port == 8080
        ));

        // `HTTPS_PROXY` always beats `ALL_PROXY=socks5://...` for both HTTP and SOCKS5 `HTTPS_PROXY`.
        let https_http_vs_all = SystemProxySnapshot::test_env_and_windows_snapshot(
            Some("http://127.0.0.1:7890"),
            None,
            Some("socks5://127.0.0.1:7891"),
            None,
            None,
            None,
        );
        assert!(matches!(
            https_http_vs_all.resolve_for_url(&https_url),
            UpdaterTargetRoute::Proxy(ref p) if p.kind == ProxyKind::HttpConnect && p.port == 7890
        ));
        let https_socks_vs_all = SystemProxySnapshot::test_env_and_windows_snapshot(
            Some("socks5://127.0.0.1:7892"),
            None,
            Some("socks5://127.0.0.1:7891"),
            None,
            None,
            None,
        );
        assert!(matches!(
            https_socks_vs_all.resolve_for_url(&https_url),
            UpdaterTargetRoute::Proxy(ref p) if p.kind == ProxyKind::Socks5 && p.port == 7892
        ));
        assert_eq!(https_socks_vs_all.socks_proxies().len(), 2);

        // Broken `HTTPS_PROXY` fails closed for non-bypassed HTTPS without falling through to `ALL_PROXY`,
        // while `NO_PROXY` matches still bypass directly.
        let bad_https = SystemProxySnapshot::test_env_and_windows_snapshot(
            Some("invalid://broken"),
            None,
            Some("http://127.0.0.1:8080"),
            Some("cnb.cool"),
            Some("https=127.0.0.1:7891"),
            None,
        );
        assert_eq!(
            bad_https.resolve_for_url(&https_url),
            UpdaterTargetRoute::Blocked
        );
        assert_eq!(
            bad_https.resolve_for_url(&cnb_url),
            UpdaterTargetRoute::Direct
        );

        // Broken `HTTP_PROXY` does not collaterally block HTTPS targets.
        let bad_http = SystemProxySnapshot::test_env_and_windows_snapshot(
            None,
            Some("invalid://broken"),
            None,
            None,
            Some("https=127.0.0.1:7891"),
            None,
        );
        assert!(matches!(
            bad_http.resolve_for_url(&https_url),
            UpdaterTargetRoute::Proxy(ref p) if p.port == 7891
        ));
        assert_eq!(
            bad_http.resolve_for_url(&http_url),
            UpdaterTargetRoute::Blocked
        );

        // Broken Windows `https=` fails closed for HTTPS (no fallback to `socks=`), and broken `http=`
        // does not collaterally block HTTPS.
        let win_bad_https = SystemProxySnapshot::test_windows_snapshot(
            "https=bad://foo;socks=127.0.0.1:1080",
            None,
        );
        assert_eq!(
            win_bad_https.resolve_for_url(&https_url),
            UpdaterTargetRoute::Blocked
        );
        assert!(matches!(
            win_bad_https.resolve_for_url(&http_url),
            UpdaterTargetRoute::Proxy(ref p) if p.kind == ProxyKind::Socks5 && p.port == 1080
        ));
        let win_bad_http =
            SystemProxySnapshot::test_windows_snapshot("http=bad://foo;https=127.0.0.1:7891", None);
        assert!(matches!(
            win_bad_http.resolve_for_url(&https_url),
            UpdaterTargetRoute::Proxy(ref p) if p.port == 7891
        ));

        // Query, fragment, non-root paths, and password-without-username are rejected.
        for bad_spec in [
            "http://127.0.0.1:8080/path",
            "http://127.0.0.1:8080?x=1",
            "http://127.0.0.1:8080#frag",
            "http://:secret@127.0.0.1:8080",
        ] {
            assert!(
                system_proxy::parse_proxy_spec_detailed(bad_spec, ProxyKind::HttpConnect).is_none(),
                "expected rejection for {bad_spec}"
            );
        }
    }
}
