//! Runtime configuration and fail-closed validation for `mailx-server`.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;

use base64::Engine as _;
use url::Url;
use zeroize::Zeroizing;

use crate::env_loader::collect_process_env;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpNet {
    pub addr: IpAddr,
    pub prefix_len: u8,
}

impl IpNet {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if let Some((ip_part, prefix_part)) = trimmed.split_once('/') {
            let addr: IpAddr = ip_part
                .trim()
                .parse()
                .map_err(|e| format!("invalid trusted proxy IP '{trimmed}': {e}"))?;
            let prefix_len: u8 = prefix_part
                .trim()
                .parse()
                .map_err(|e| format!("invalid trusted proxy prefix '{trimmed}': {e}"))?;
            let max_prefix = match addr {
                IpAddr::V4(_) => 32,
                IpAddr::V6(_) => 128,
            };
            if prefix_len > max_prefix {
                return Err(format!(
                    "trusted proxy prefix /{prefix_len} exceeds /{max_prefix} in '{trimmed}'"
                ));
            }
            Ok(Self { addr, prefix_len })
        } else {
            let addr: IpAddr = trimmed
                .parse()
                .map_err(|e| format!("invalid trusted proxy IP '{trimmed}': {e}"))?;
            let prefix_len = match addr {
                IpAddr::V4(_) => 32,
                IpAddr::V6(_) => 128,
            };
            Ok(Self { addr, prefix_len })
        }
    }

    pub fn contains(&self, candidate: IpAddr) -> bool {
        let candidate = match candidate {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
            other => other,
        };
        match (self.addr, candidate) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                if self.prefix_len == 0 {
                    return true;
                }
                let mask = u32::MAX << (32 - u32::from(self.prefix_len));
                (u32::from(net) & mask) == (u32::from(ip) & mask)
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                if self.prefix_len == 0 {
                    return true;
                }
                let mask = u128::MAX << (128 - u32::from(self.prefix_len));
                (u128::from(net) & mask) == (u128::from(ip) & mask)
            }
            _ => false,
        }
    }
}

fn default_trusted_proxies() -> Vec<IpNet> {
    vec![
        IpNet {
            addr: IpAddr::V4(Ipv4Addr::new(127, 0, 0, 0)),
            prefix_len: 8,
        },
        IpNet {
            addr: IpAddr::V6(Ipv6Addr::LOCALHOST),
            prefix_len: 128,
        },
    ]
}

fn parse_trusted_proxies(raw: Option<&str>) -> Result<Vec<IpNet>, String> {
    let Some(raw) = raw else {
        return Ok(default_trusted_proxies());
    };
    let mut nets = Vec::new();
    for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        nets.push(IpNet::parse(item)?);
    }
    Ok(nets)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthMode {
    Oidc,
    Local,
    Both,
}

impl AuthMode {
    pub fn allows_local(self) -> bool {
        matches!(self, Self::Local | Self::Both)
    }

    pub fn allows_oidc(self) -> bool {
        matches!(self, Self::Oidc | Self::Both)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Oidc => "oidc",
            Self::Local => "local",
            Self::Both => "both",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpOAuthMode {
    Disabled,
    Builtin,
    ExternalOidc,
}

impl McpOAuthMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Builtin => "builtin",
            Self::ExternalOidc => "external_oidc",
        }
    }
}

#[derive(Clone, Debug)]
pub struct OidcConfig {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<Zeroizing<String>>,
    pub redirect_uri: String,
    pub scopes: String,
    pub mcp_oauth_scopes: String,
    pub provider_name: String,
    pub role_claim: Option<String>,
    pub allowed_subs: BTreeSet<String>,
    pub allow_insecure_http: bool,
}

impl OidcConfig {
    pub fn mcp_oauth_scopes_list(&self) -> Vec<String> {
        self.mcp_oauth_scopes
            .split_whitespace()
            .filter(|scope| !scope.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub body_bind_addr: SocketAddr,
    pub public_origin: String,
    pub body_origin: String,
    pub cookie_secure: bool,
    pub data_dir: PathBuf,
    pub static_dir: Option<PathBuf>,
    pub web_branding: crate::web_branding::WebBrandingConfig,
    pub master_key: Zeroizing<[u8; 32]>,
    pub auth_mode: AuthMode,
    pub oidc: Option<OidcConfig>,
    pub max_active_users: usize,
    pub idle_evict_secs: u64,
    pub remote_mcp_enabled: bool,
    pub mcp_oauth_mode: McpOAuthMode,
    pub mcp_oauth_dcr_enabled: bool,
    pub mcp_oauth_dcr_allowed_hosts: Vec<String>,
    pub allow_private_outbound: bool,
    pub allowed_private_hosts: Vec<String>,
    pub allow_custom_proxies: bool,
    pub trusted_proxies: Vec<IpNet>,
}

fn parse_key_32(raw: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let trimmed = raw.trim();
    if trimmed.len() == 64
        && let Ok(decoded) = hex::decode(trimmed)
        && decoded.len() == 32
    {
        let mut arr = Zeroizing::new([0_u8; 32]);
        arr.copy_from_slice(&decoded);
        return Ok(arr);
    }
    let b64_clean = trimmed.trim_end_matches('=');
    if let Ok(decoded) = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(b64_clean)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(b64_clean))
        && decoded.len() == 32
    {
        let mut arr = Zeroizing::new([0_u8; 32]);
        arr.copy_from_slice(&decoded);
        return Ok(arr);
    }
    Err("expected 32 bytes encoded as 64-char hex or base64/base64url".to_owned())
}

fn normalize_origin(raw: &str, name: &str) -> Result<String, String> {
    let parsed = Url::parse(raw.trim()).map_err(|e| format!("invalid {name} '{raw}': {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(format!("{name} must be an http:// or https:// origin"));
    }
    if parsed.path() != "/" || parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(format!(
            "{name} must be a bare origin without path or query"
        ));
    }
    Ok(parsed.origin().ascii_serialization())
}

fn normalize_origin_or_issuer(raw: &str, name: &str) -> Result<String, String> {
    let parsed = Url::parse(raw.trim()).map_err(|e| format!("invalid {name} '{raw}': {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(format!("{name} must use http:// or https://"));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(format!("{name} must not include query or fragment"));
    }
    Ok(raw.trim().trim_end_matches('/').to_owned())
}

fn is_loopback_http(url_str: &str) -> bool {
    let Ok(parsed) = Url::parse(url_str) else {
        return false;
    };
    parsed.scheme() == "http"
        && matches!(
            parsed.host_str(),
            Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
        )
}

fn parse_bool(raw: &str, name: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => Err(format!("invalid boolean for {name}: '{other}'")),
    }
}

impl ServerConfig {
    pub fn from_env() -> Result<Self, String> {
        let map = collect_process_env()?;
        Self::from_lookup(|key| map.get(key).cloned())
    }

    pub fn optional_master_key_from_env() -> Option<Zeroizing<[u8; 32]>> {
        let map = collect_process_env().ok()?;
        let raw = map.get("MAILX_MASTER_KEY")?;
        parse_key_32(raw).ok()
    }

    pub fn from_lookup<F>(get: F) -> Result<Self, String>
    where
        F: Fn(&str) -> Option<String>,
    {
        let get_trimmed = |key: &str| -> Option<String> {
            get(key)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };

        let bind_addr = parse_bind_addr(&get_trimmed, "MAILX_BIND", 8080)?;
        let body_bind_addr = parse_bind_addr(&get_trimmed, "MAILX_BODY_BIND", 8081)?;

        let lo = std::net::Ipv4Addr::LOCALHOST;
        let public_origin = normalize_origin(
            &get_trimmed("MAILX_PUBLIC_ORIGIN")
                .unwrap_or_else(|| format!("http://{lo}:{}", bind_addr.port())),
            "MAILX_PUBLIC_ORIGIN",
        )?;

        let body_origin = normalize_origin(
            &get_trimmed("MAILX_BODY_ORIGIN")
                .unwrap_or_else(|| format!("http://{lo}:{}", body_bind_addr.port())),
            "MAILX_BODY_ORIGIN",
        )?;

        if public_origin == body_origin {
            return Err("MAILX_BODY_ORIGIN must differ from MAILX_PUBLIC_ORIGIN".to_owned());
        }

        let cookie_secure = public_origin.starts_with("https://");
        let data_dir: PathBuf = get_trimmed("MAILX_DATA_DIR")
            .unwrap_or_else(|| "data".to_owned())
            .into();
        let static_dir: Option<PathBuf> = get_trimmed("MAILX_STATIC_DIR").map(Into::into);
        let web_branding = crate::web_branding::WebBrandingConfig::from_lookup(&get_trimmed)?;

        let raw_master = get_trimmed("MAILX_MASTER_KEY")
            .ok_or_else(|| "missing 32-byte vault key".to_owned())?;
        let master_key = parse_key_32(&raw_master)?;

        let max_active_users = match get_trimmed("MAILX_MAX_ACTIVE_USERS") {
            Some(raw) => {
                let parsed: usize = raw
                    .parse()
                    .map_err(|e| format!("invalid MAILX_MAX_ACTIVE_USERS: {e}"))?;
                if parsed == 0 {
                    return Err("MAILX_MAX_ACTIVE_USERS must be >= 1".to_owned());
                }
                parsed
            }
            None => 64,
        };

        let idle_evict_secs = match get_trimmed("MAILX_IDLE_EVICT_SECS") {
            Some(raw) => raw
                .parse()
                .map_err(|e| format!("invalid MAILX_IDLE_EVICT_SECS: {e}"))?,
            None => 1800,
        };

        let enabled = |key| match get_trimmed(key) {
            Some(raw) => parse_bool(&raw, key),
            None => Ok(false),
        };
        let remote_mcp_enabled = enabled("MAILX_REMOTE_MCP_ENABLED")?;
        let mcp_oauth_mode = match get_trimmed("MAILX_MCP_OAUTH_MODE")
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            None | Some("disabled" | "none") => McpOAuthMode::Disabled,
            Some("builtin") => McpOAuthMode::Builtin,
            Some("external_oidc") => McpOAuthMode::ExternalOidc,
            Some(other) => {
                return Err(format!(
                    "invalid MAILX_MCP_OAUTH_MODE '{other}' (expected disabled|builtin|external_oidc)"
                ));
            }
        };
        if remote_mcp_enabled && mcp_oauth_mode == McpOAuthMode::Disabled {
            return Err(
                "MAILX_REMOTE_MCP_ENABLED requires MAILX_MCP_OAUTH_MODE=builtin or external_oidc"
                    .to_owned(),
            );
        }

        let mcp_oauth_dcr_enabled = enabled("MAILX_MCP_OAUTH_DCR_ENABLED")?;
        let dcr_hosts_key = "MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS";
        let mcp_oauth_dcr_allowed_hosts =
            parse_host_list(get_trimmed(dcr_hosts_key).as_deref(), dcr_hosts_key)?;
        if mcp_oauth_dcr_enabled {
            if !remote_mcp_enabled || mcp_oauth_mode != McpOAuthMode::Builtin {
                return Err(
                    "MAILX_MCP_OAUTH_DCR_ENABLED requires remote MCP and builtin OAuth".to_owned(),
                );
            }
            if mcp_oauth_dcr_allowed_hosts.is_empty() {
                return Err(format!(
                    "MAILX_MCP_OAUTH_DCR_ENABLED requires a nonempty {dcr_hosts_key}"
                ));
            }
        }

        let allow_private_outbound = enabled("MAILX_ALLOW_PRIVATE_OUTBOUND")?;
        let allowed_hosts_key = "MAILX_ALLOWED_PRIVATE_HOSTS";
        let allowed_private_hosts =
            parse_host_list(get_trimmed(allowed_hosts_key).as_deref(), allowed_hosts_key)?;
        let allow_custom_proxies = enabled("MAILX_ALLOW_CUSTOM_PROXIES")?;

        let trusted_proxies =
            parse_trusted_proxies(get_trimmed("MAILX_TRUSTED_PROXIES").as_deref())?;

        let oidc = parse_oidc_section(&get_trimmed, &public_origin)?;
        let auth_mode = parse_auth_mode(&get_trimmed, oidc.is_some())?;

        Ok(Self {
            bind_addr,
            body_bind_addr,
            public_origin,
            body_origin,
            cookie_secure,
            data_dir,
            static_dir,
            web_branding,
            master_key,
            auth_mode,
            oidc: auth_mode.allows_oidc().then_some(oidc).flatten(),
            max_active_users,
            idle_evict_secs,
            remote_mcp_enabled,
            mcp_oauth_mode,
            mcp_oauth_dcr_enabled,
            mcp_oauth_dcr_allowed_hosts,
            allow_private_outbound,
            allowed_private_hosts,
            allow_custom_proxies,
            trusted_proxies,
        })
    }

    pub fn users_dir(&self) -> PathBuf {
        self.data_dir.join("users")
    }

    pub fn is_trusted_proxy(&self, ip: IpAddr) -> bool {
        self.trusted_proxies.iter().any(|net| net.contains(ip))
    }
}

/// Canonicalize exact hostnames and IP literals the same way URLs do.
fn parse_host_list(raw: Option<&str>, key: &str) -> Result<Vec<String>, String> {
    let mut hosts = BTreeSet::new();
    for item in raw
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let host = if let Ok(ip) = item.parse::<IpAddr>() {
            ip.to_string()
        } else {
            match url::Host::parse(item) {
                Ok(url::Host::Domain(domain))
                    if domain.trim_end_matches('.').split('.').all(|label| {
                        !label.is_empty()
                            && label
                                .bytes()
                                .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
                    }) =>
                {
                    domain.trim_end_matches('.').to_ascii_lowercase()
                }
                Ok(url::Host::Ipv4(ip)) => ip.to_string(),
                Ok(url::Host::Ipv6(ip)) => ip.to_string(),
                _ => {
                    return Err(format!(
                        "{key} must contain exact hostnames or IP addresses: '{item}'"
                    ));
                }
            }
        };
        hosts.insert(host);
    }
    Ok(hosts.into_iter().collect())
}

fn parse_bind_addr<F>(get_trimmed: &F, name: &str, default_port: u16) -> Result<SocketAddr, String>
where
    F: Fn(&str) -> Option<String>,
{
    match get_trimmed(name) {
        Some(raw) => raw.parse().map_err(|e| format!("invalid {name}: {e}")),
        None => Ok(SocketAddr::from((
            std::net::Ipv4Addr::UNSPECIFIED,
            default_port,
        ))),
    }
}

fn parse_auth_mode<F>(get_trimmed: &F, has_oidc: bool) -> Result<AuthMode, String>
where
    F: Fn(&str) -> Option<String>,
{
    let mode = match get_trimmed("MAILX_AUTH_MODE") {
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            "oidc" => AuthMode::Oidc,
            "local" => AuthMode::Local,
            "both" => AuthMode::Both,
            other => {
                return Err(format!(
                    "invalid MAILX_AUTH_MODE '{other}' (expected oidc|local|both)"
                ));
            }
        },
        None => {
            if has_oidc {
                AuthMode::Both
            } else {
                AuthMode::Local
            }
        }
    };
    if mode == AuthMode::Oidc && !has_oidc {
        return Err(
            "MAILX_AUTH_MODE=oidc requires MAILX_OIDC_ISSUER and MAILX_OIDC_CLIENT_ID".to_owned(),
        );
    }
    Ok(mode)
}

fn parse_oidc_section<F>(get_trimmed: &F, public_origin: &str) -> Result<Option<OidcConfig>, String>
where
    F: Fn(&str) -> Option<String>,
{
    let Some(issuer_raw) = get_trimmed("MAILX_OIDC_ISSUER") else {
        return Ok(None);
    };
    let issuer = normalize_origin_or_issuer(&issuer_raw, "MAILX_OIDC_ISSUER")?;
    let client_id = get_trimmed("MAILX_OIDC_CLIENT_ID")
        .ok_or_else(|| "MAILX_OIDC_CLIENT_ID is required when OIDC is enabled".to_owned())?;
    let secret_key = format!("MAILX_OIDC_CLIENT_{}", "SECRET");
    let client_secret = get_trimmed(&secret_key).map(Zeroizing::new);
    let redirect_uri = get_trimmed("MAILX_OIDC_REDIRECT_URI")
        .unwrap_or_else(|| format!("{public_origin}/api/v1/auth/oidc/callback"));
    let scopes =
        get_trimmed("MAILX_OIDC_SCOPES").unwrap_or_else(|| "openid profile email".to_owned());
    let mcp_oauth_scopes = get_trimmed("MAILX_MCP_OAUTH_SCOPES").unwrap_or_else(|| scopes.clone());
    let provider_name =
        get_trimmed("MAILX_OIDC_PROVIDER_NAME").unwrap_or_else(|| "OIDC".to_owned());
    let role_claim = get_trimmed("MAILX_OIDC_ROLE_CLAIM");
    let allowed_subs = get_trimmed("MAILX_OIDC_ALLOWED_SUBS")
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    let allow_loopback = is_loopback_http(&issuer);
    if !issuer.starts_with("https://") && !allow_loopback {
        return Err("MAILX_OIDC_ISSUER must use https:// in production".to_owned());
    }
    Ok(Some(OidcConfig {
        issuer,
        client_id,
        client_secret,
        redirect_uri,
        scopes,
        mcp_oauth_scopes,
        provider_name,
        role_claim,
        allowed_subs,
        allow_insecure_http: allow_loopback,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_supports_hex_and_base64url_and_fails_closed_otherwise() {
        let hex_val = "ab".repeat(32);
        let cfg = ServerConfig::from_lookup(|k| (k == "MAILX_MASTER_KEY").then(|| hex_val.clone()))
            .unwrap();
        assert_eq!(cfg.master_key[0], 0xab);
        assert_eq!(cfg.auth_mode, AuthMode::Local);
        assert!(!cfg.allow_private_outbound);
        assert!(cfg.is_trusted_proxy("127.0.0.1".parse().unwrap()));
        assert!(!cfg.is_trusted_proxy("203.0.113.5".parse().unwrap()));

        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([9_u8; 32]);
        let cfg2 =
            ServerConfig::from_lookup(|k| (k == "MAILX_MASTER_KEY").then(|| b64.clone())).unwrap();
        assert_eq!(*cfg2.master_key, [9_u8; 32]);

        assert!(ServerConfig::from_lookup(|_| None).is_err());
        assert!(
            ServerConfig::from_lookup(|k| (k == "MAILX_MASTER_KEY").then(|| "short".to_owned()))
                .is_err()
        );
    }

    #[test]
    fn trusted_proxies_parse_cidrs_and_ipv4_mapped_ipv6() {
        let cfg = ServerConfig::from_lookup(|k| match k {
            "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
            "MAILX_TRUSTED_PROXIES" => Some("172.18.0.0/16, 10.1.2.3, ::1/128".to_owned()),
            _ => None,
        })
        .unwrap();
        assert!(cfg.is_trusted_proxy("172.18.4.9".parse().unwrap()));
        assert!(cfg.is_trusted_proxy("::ffff:172.18.0.2".parse().unwrap()));
        assert!(cfg.is_trusted_proxy("10.1.2.3".parse().unwrap()));
        assert!(!cfg.is_trusted_proxy("172.19.0.2".parse().unwrap()));
    }

    #[test]
    fn mcp_oauth_scopes_default_to_oidc_scopes_and_allow_override() {
        let issuer = "http://127.0.0.1:9090";
        let base_cfg = |extra: &'static str| {
            ServerConfig::from_lookup(move |key| match key {
                "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
                "MAILX_OIDC_ISSUER" => Some(issuer.to_owned()),
                "MAILX_OIDC_CLIENT_ID" => Some("mailx-web".to_owned()),
                "MAILX_MCP_OAUTH_SCOPES" => (!extra.is_empty()).then(|| extra.to_owned()),
                _ => None,
            })
            .unwrap()
        };

        let defaults = base_cfg("");
        let oidc = defaults.oidc.as_ref().unwrap();
        assert_eq!(oidc.mcp_oauth_scopes, oidc.scopes);
        assert_eq!(
            oidc.mcp_oauth_scopes_list(),
            vec!["openid", "profile", "email"]
        );

        let overridden = base_cfg("mailx.read  mailx.write");
        let oidc = overridden.oidc.as_ref().unwrap();
        assert_eq!(oidc.mcp_oauth_scopes, "mailx.read  mailx.write");
        assert_eq!(
            oidc.mcp_oauth_scopes_list(),
            vec!["mailx.read", "mailx.write"]
        );
    }

    #[test]
    fn hosted_capabilities_default_to_disabled() {
        let defaults =
            ServerConfig::from_lookup(|k| (k == "MAILX_MASTER_KEY").then(|| "ab".repeat(32)))
                .unwrap();
        assert!(!defaults.remote_mcp_enabled);
        assert_eq!(defaults.mcp_oauth_mode, McpOAuthMode::Disabled);
        assert!(!defaults.mcp_oauth_dcr_enabled);
        assert!(!defaults.allow_private_outbound);
        assert!(defaults.allowed_private_hosts.is_empty());
        assert!(!defaults.allow_custom_proxies);
        assert!(defaults.mcp_oauth_dcr_allowed_hosts.is_empty());

        let custom = ServerConfig::from_lookup(|k| match k {
            "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
            "MAILX_MCP_OAUTH_MODE" => Some("external_oidc".to_owned()),
            "MAILX_MCP_OAUTH_DCR_ENABLED" => Some("false".to_owned()),
            "MAILX_ALLOWED_PRIVATE_HOSTS" => Some(" IMAP.local. , [::1] ".to_owned()),
            "MAILX_ALLOW_CUSTOM_PROXIES" => Some("true".to_owned()),
            "MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS" => Some(
                " Example.COM , oauth-redirect.googleusercontent.com , example.com ".to_owned(),
            ),
            _ => None,
        })
        .unwrap();
        assert_eq!(custom.mcp_oauth_mode, McpOAuthMode::ExternalOidc);
        assert!(!custom.mcp_oauth_dcr_enabled);
        assert_eq!(custom.allowed_private_hosts, ["::1", "imap.local"]);
        assert!(custom.allow_custom_proxies);
        assert_eq!(
            custom.mcp_oauth_dcr_allowed_hosts,
            vec![
                "example.com".to_owned(),
                "oauth-redirect.googleusercontent.com".to_owned(),
            ]
        );

        assert!(
            ServerConfig::from_lookup(|k| match k {
                "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
                "MAILX_MCP_OAUTH_MODE" => Some("unknown".to_owned()),
                _ => None,
            })
            .is_err()
        );
    }

    #[test]
    fn remote_mcp_and_dcr_require_explicit_safe_configuration() {
        for (mode, remote, dcr, hosts, expected) in [
            (None, true, false, None, "MAILX_MCP_OAUTH_MODE"),
            (Some("disabled"), true, false, None, "MAILX_MCP_OAUTH_MODE"),
            (Some("none"), true, false, None, "MAILX_MCP_OAUTH_MODE"),
            (
                Some("builtin"),
                false,
                true,
                Some("client.example"),
                "requires remote MCP",
            ),
            (
                Some("external_oidc"),
                true,
                true,
                Some("client.example"),
                "requires remote MCP",
            ),
            (
                Some("builtin"),
                true,
                true,
                None,
                "MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS",
            ),
            (
                Some("builtin"),
                true,
                true,
                Some(" , , "),
                "MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS",
            ),
            (
                Some("builtin"),
                true,
                true,
                Some("*.example.com"),
                "exact hostnames",
            ),
        ] {
            let error = ServerConfig::from_lookup(|key| match key {
                "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
                "MAILX_REMOTE_MCP_ENABLED" => Some(remote.to_string()),
                "MAILX_MCP_OAUTH_MODE" => mode.map(str::to_owned),
                "MAILX_MCP_OAUTH_DCR_ENABLED" => Some(dcr.to_string()),
                "MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS" => hosts.map(str::to_owned),
                _ => None,
            })
            .unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }
}
