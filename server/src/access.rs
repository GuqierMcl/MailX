//! Browser origins and proxy trust belong to the active instance, not the listener.

use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::Duration;

use chrono::Utc;
use http::HeaderMap;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use url::Url;
use uuid::Uuid;

use crate::auth::{AuthError, ValidatedSession};
use crate::config::normalize_origin;

const CONFIRMATION_WINDOW: Duration = Duration::from_secs(300);
const MAX_ENTRIES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct IpNet {
    pub addr: IpAddr,
    pub prefix_len: u8,
}

impl IpNet {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        let (ip, prefix) = trimmed
            .split_once('/')
            .map_or((trimmed, None), |(ip, prefix)| (ip, Some(prefix)));
        let addr: IpAddr = ip
            .trim()
            .parse()
            .map_err(|e| format!("invalid trusted proxy IP '{trimmed}': {e}"))?;
        let max_prefix = if addr.is_ipv4() { 32 } else { 128 };
        let prefix_len = match prefix {
            Some(value) => value
                .trim()
                .parse::<u8>()
                .map_err(|e| format!("invalid trusted proxy prefix '{trimmed}': {e}"))?,
            None => max_prefix,
        };
        if prefix_len > max_prefix {
            return Err(format!(
                "trusted proxy prefix /{prefix_len} exceeds /{max_prefix} in '{trimmed}'"
            ));
        }
        // Dual-stack listeners can report IPv4 peers as ::ffff:a.b.c.d.
        // Keep the network inside the mapped range before dropping the prefix.
        if let IpAddr::V6(v6) = addr
            && let Some(v4) = v6.to_ipv4_mapped()
        {
            let prefix_len = prefix_len
                .checked_sub(96)
                .ok_or_else(|| format!("mapped IPv4 prefix must be at least /96 in '{trimmed}'"))?;
            return Ok(Self {
                addr: IpAddr::V4(v4),
                prefix_len,
            });
        }
        Ok(Self { addr, prefix_len })
    }

    pub fn contains(&self, candidate: IpAddr) -> bool {
        match (self.addr, candidate.to_canonical()) {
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

impl TryFrom<String> for IpNet {
    type Error = String;

    fn try_from(value: String) -> Result<Self, String> {
        Self::parse(&value)
    }
}

impl From<IpNet> for String {
    fn from(value: IpNet) -> Self {
        let bits = if value.addr.is_ipv4() { 32 } else { 128 };
        if value.prefix_len == bits {
            value.addr.to_string()
        } else {
            format!("{}/{}", value.addr, value.prefix_len)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Access {
    pub public_origin: String,
    pub additional_origins: Vec<String>,
    pub trusted_proxies: Vec<IpNet>,
}

impl Access {
    pub(crate) fn normalize(&mut self, body_origin: &str) -> Result<(), AuthError> {
        use AuthError::InvalidSetting;
        if self.trusted_proxies.len() > MAX_ENTRIES {
            return Err(InvalidSetting("trustedProxies"));
        }
        let mut trusted = BTreeSet::new();
        self.trusted_proxies
            .retain(|net| trusted.insert((net.addr, net.prefix_len)));
        if self.public_origin.is_empty() {
            if !self.additional_origins.is_empty() {
                return Err(InvalidSetting("additionalOrigins"));
            }
            return Ok(());
        }
        let normalize = |raw: &str, field: &'static str| {
            normalize_origin(raw, field)
                .ok()
                .filter(|o| o != body_origin)
                .ok_or(InvalidSetting(field))
        };
        self.public_origin = normalize(&self.public_origin, "publicOrigin")?;
        if self.additional_origins.len() > MAX_ENTRIES {
            return Err(InvalidSetting("additionalOrigins"));
        }
        let mut seen = BTreeSet::from([self.public_origin.clone()]);
        for origin in &mut self.additional_origins {
            *origin = normalize(origin, "additionalOrigins")?;
        }
        self.additional_origins.retain(|o| seen.insert(o.clone()));
        Ok(())
    }

    pub(crate) fn origins(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.public_origin.as_str())
            .chain(self.additional_origins.iter().map(String::as_str))
            .filter(|origin| !origin.is_empty())
    }

    pub(crate) fn allows(&self, origin: &str) -> bool {
        self.public_origin.is_empty() || self.origins().any(|allowed| origin == allowed)
    }

    pub(crate) fn is_trusted_proxy(&self, ip: IpAddr) -> bool {
        self.trusted_proxies.iter().any(|net| net.contains(ip))
    }

    pub(crate) fn forwarded_https(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> bool {
        peer.is_some_and(|peer| self.is_trusted_proxy(peer.ip()))
            && single_header(headers, "x-forwarded-proto")
                .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"))
    }

    pub(crate) fn accepts(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> bool {
        self.public_origin.is_empty()
            || self
                .origins()
                .any(|origin| self.matches_site(headers, peer, origin))
    }

    /// Derive the embedding page only from the authenticated workbench request.
    /// A same-origin fetch may omit Origin and Referer. Cookie selection has
    /// already accounted for HTTPS in automatic proxy configurations.
    pub(crate) fn embedding_origin(
        &self,
        headers: &HeaderMap,
        peer: Option<SocketAddr>,
    ) -> Option<String> {
        if headers.contains_key(http::header::ORIGIN) {
            return browser_origin(headers).filter(|origin| self.allows(origin));
        }
        if let Some(referer) = single_header(headers, "referer") {
            let origin = Url::parse(referer).ok()?.origin().ascii_serialization();
            if self.allows(&origin) && host_matches(headers, &origin) {
                return Some(origin);
            }
        }
        let secure = self.forwarded_https(headers, peer)
            || crate::auth::extract_cookie(headers, crate::auth::SECURE_SESSION_COOKIE_NAME)
                .is_some();
        let scheme = if secure { "https" } else { "http" };
        let host = single_header(headers, "host")?;
        let origin = normalize_origin(&format!("{scheme}://{host}"), "host").ok()?;
        (self.allows(&origin) && host_matches(headers, &origin)).then_some(origin)
    }

    /// The server's listener is HTTP. Only the directly connected, trusted
    /// reverse proxy can establish that the external request used HTTPS.
    pub(crate) fn matches_site(
        &self,
        headers: &HeaderMap,
        peer: Option<SocketAddr>,
        origin: &str,
    ) -> bool {
        host_matches(headers, origin)
            && origin.starts_with("https://") == self.forwarded_https(headers, peer)
    }
}

/// Canonicalize exact hostnames and IP literals for network and callback policies.
pub(crate) fn normalize_hosts(
    entries: &mut Vec<String>,
    field: &'static str,
) -> Result<(), AuthError> {
    let invalid = AuthError::InvalidSetting(field);
    if entries.len() > MAX_ENTRIES {
        return Err(invalid);
    }
    let mut hosts = BTreeSet::new();
    for entry in entries.iter() {
        let item = entry.trim();
        if item.is_empty() || item.len() > 254 || item.contains(',') {
            return Err(invalid);
        }
        let host = if let Ok(ip) = item.parse::<IpAddr>() {
            ip.to_string()
        } else {
            match url::Host::parse(item) {
                Ok(url::Host::Domain(domain))
                    if domain.trim_end_matches('.').split('.').all(|label| {
                        !label.is_empty()
                            && label.len() <= 63
                            && !label.starts_with('-')
                            && !label.ends_with('-')
                            && label
                                .bytes()
                                .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
                    }) =>
                {
                    domain.trim_end_matches('.').to_ascii_lowercase()
                }
                Ok(url::Host::Ipv4(ip)) => ip.to_string(),
                Ok(url::Host::Ipv6(ip)) => ip.to_string(),
                _ => return Err(invalid),
            }
        };
        hosts.insert(host);
    }
    *entries = hosts.into_iter().collect();
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Network {
    pub allow_private_outbound: bool,
    pub allowed_private_hosts: Vec<String>,
    pub allow_custom_proxies: bool,
}

impl Network {
    pub(crate) fn normalize(&mut self) -> Result<(), AuthError> {
        normalize_hosts(&mut self.allowed_private_hosts, "allowedPrivateHosts")
    }

    pub(crate) fn apply(&self) {
        mailx_core::set_outbound_policy(mailx_core::OutboundPolicy::Hosted {
            allow_private_outbound: self.allow_private_outbound,
            allowed_private_hosts: self.allowed_private_hosts.clone().into(),
            allow_custom_proxies: self.allow_custom_proxies,
        });
    }
}

pub(crate) fn origin_matches_request_host(parsed_origin: &Url, raw_host: &str) -> bool {
    if !matches!(parsed_origin.scheme(), "http" | "https") {
        return false;
    }
    let host_trimmed = raw_host.trim();
    if host_trimmed.is_empty()
        || host_trimmed.ends_with(':')
        || host_trimmed.contains(['/', '\\'])
        || host_trimmed.contains('@')
        || host_trimmed.contains('?')
        || host_trimmed.contains('#')
        || host_trimmed.chars().any(char::is_whitespace)
    {
        return false;
    }
    let Ok(parsed_host) = Url::parse(&format!("{}://{host_trimmed}", parsed_origin.scheme()))
    else {
        return false;
    };
    if parsed_host.path() != "/"
        || parsed_host.query().is_some()
        || parsed_host.fragment().is_some()
    {
        return false;
    }
    parsed_origin.host_str() == parsed_host.host_str()
        && parsed_origin.port_or_known_default() == parsed_host.port_or_known_default()
}

pub(crate) fn single_header<'a>(headers: &'a HeaderMap, name: &'static str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

/// Require the browser's exact origin as well as the HTTP authority for a
/// change of address. A forwarded host is never an authority on its own.
pub(crate) fn browser_origin(headers: &HeaderMap) -> Option<String> {
    let origin = single_header(headers, "origin")?;
    let normalized = normalize_origin(origin, "origin").ok()?;
    host_matches(headers, &normalized).then_some(normalized)
}

pub(crate) fn host_matches(headers: &HeaderMap, origin: &str) -> bool {
    let Some(host) = single_header(headers, "host") else {
        return false;
    };
    Url::parse(origin).is_ok_and(|parsed| origin_matches_request_host(&parsed, host))
}

/// The candidate and proof are process-local. Expiration uses a monotonic
/// deadline. The wall-clock value is only for displaying the deadline.
pub(crate) struct PendingAccess {
    pub id: Uuid,
    pub access: Access,
    pub confirmation_origin: String,
    pub expires_at: i64,
    expires: Instant,
    verified: Mutex<Option<String>>,
}

impl PendingAccess {
    pub(crate) fn new(access: Access, current_origin: String) -> Self {
        let confirmation_origin = if access.public_origin.is_empty() {
            current_origin
        } else {
            access.public_origin.clone()
        };
        Self {
            id: Uuid::new_v4(),
            access,
            confirmation_origin,
            expires_at: Utc::now().timestamp() + CONFIRMATION_WINDOW.as_secs() as i64,
            expires: Instant::now() + CONFIRMATION_WINDOW,
            verified: Mutex::new(None),
        }
    }

    pub(crate) fn remaining_ms(&self) -> u64 {
        self.expires
            .saturating_duration_since(Instant::now())
            .as_millis() as u64
    }

    pub(crate) fn active(&self) -> bool {
        self.remaining_ms() > 0
    }

    pub(crate) fn matches_target(&self, headers: &HeaderMap) -> bool {
        browser_origin(headers).as_deref() == Some(&self.confirmation_origin)
    }

    pub(crate) fn note_login(&self, session: &ValidatedSession) {
        if let Ok(mut verified) = self.verified.lock() {
            *verified = Some(session.session_hash.clone());
        }
    }

    pub(crate) fn can_confirm(
        &self,
        headers: &HeaderMap,
        peer: Option<SocketAddr>,
        session: &ValidatedSession,
    ) -> bool {
        self.matches_target(headers)
            && self
                .access
                .matches_site(headers, peer, &self.confirmation_origin)
            && session.login_method == crate::auth::LOCAL_PROVIDER
            && self
                .verified
                .lock()
                .is_ok_and(|v| v.as_ref() == Some(&session.session_hash))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access() -> Access {
        Access {
            public_origin: "https://Web.Example.test:443/".into(),
            additional_origins: vec!["http://192.168.0.2:8080".into()],
            trusted_proxies: vec![
                IpNet::parse("10.0.0.0/16").unwrap(),
                IpNet::parse("2001:db8::/48").unwrap(),
            ],
        }
    }

    #[test]
    fn trusted_peers_and_unambiguous_forwarding_determine_https_and_rate_limit_keys() {
        let policy = access();
        for invalid in ["*", "10.2.3.4/33", "::1/129", "127.0.0.1:80", "localhost"] {
            assert!(IpNet::parse(invalid).is_err(), "{invalid}");
        }
        assert!(policy.is_trusted_proxy("::ffff:10.0.1.5".parse().unwrap()));
        for source in [
            "::ffff:10.0.1.3",
            "::ffff:a00:103/128",
            "::ffff:10.0.1.0/120",
        ] {
            let net = IpNet::parse(source).unwrap();
            assert!(net.contains("10.0.1.3".parse().unwrap()), "{source}");
            assert!(net.contains("::ffff:10.0.1.3".parse().unwrap()), "{source}");
            assert!(!net.contains("10.0.2.3".parse().unwrap()), "{source}");
        }
        assert_eq!(
            IpNet::parse("::ffff:10.0.1.0/120"),
            IpNet::parse("10.0.1.0/24")
        );
        assert!(IpNet::parse("::ffff:10.0.1.0/95").is_err());
        assert!(policy.is_trusted_proxy("2001:db8::abcd".parse().unwrap()));
        assert!(!policy.is_trusted_proxy("2001:db8:1::1".parse().unwrap()));
        let trusted = Some("10.0.1.3:8030".parse().unwrap());
        let outside = Some("10.1.1.3:8030".parse().unwrap());
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", "https".parse().unwrap());
        headers.insert(
            "x-forwarded-for",
            "198.51.100.42, 203.0.113.11, 10.0.5.2".parse().unwrap(),
        );
        let ip = |headers: &HeaderMap, peer| crate::api::extract_client_ip(headers, peer, &policy);
        assert_eq!(ip(&headers, trusted), "203.0.113.11");
        assert_eq!(ip(&headers, outside), "10.1.1.3");
        assert!(policy.forwarded_https(&headers, trusted));
        assert!(!policy.forwarded_https(&headers, outside));
        headers.append("x-forwarded-proto", "http".parse().unwrap());
        headers.append("x-forwarded-for", "203.0.113.5".parse().unwrap());
        assert!(!policy.forwarded_https(&headers, trusted));
        assert_eq!(ip(&headers, trusted), "10.0.1.3");
    }

    #[test]
    fn embedded_document_uses_authenticated_authority_when_origin_is_absent() {
        let mut policy = access();
        policy.public_origin.clear();
        policy.additional_origins.clear();
        let mut headers = HeaderMap::new();
        headers.insert("host", "web.example.test:8080".parse().unwrap());
        headers.insert("referer", "https://other.test/".parse().unwrap());
        assert_eq!(
            policy.embedding_origin(&headers, None).as_deref(),
            Some("http://web.example.test:8080")
        );
        headers.insert("x-forwarded-proto", "https".parse().unwrap());
        let proxy = Some("10.0.2.1:8080".parse().unwrap());
        assert_eq!(
            policy.embedding_origin(&headers, proxy).as_deref(),
            Some("https://web.example.test:8080")
        );
        headers.insert("origin", "https://other.test".parse().unwrap());
        assert!(policy.embedding_origin(&headers, proxy).is_none());
    }

    #[test]
    fn access_requires_unique_bare_origins_and_separates_the_body_listener() {
        let body = "https://body.example.test";
        let mut policy = access();
        policy
            .additional_origins
            .push("https://web.example.test".into());
        policy.normalize(body).unwrap();
        assert_eq!(policy.public_origin, "https://web.example.test");
        assert_eq!(policy.additional_origins, ["http://192.168.0.2:8080"]);
        for bad in [
            body,
            "",
            "ftp://mail.test",
            "https://a@b.test",
            "https://mail.test/p",
            "https://mail.test#x",
            "https://mail.test?a",
            "http://x.test:",
        ] {
            policy.public_origin = bad.into();
            assert!(policy.normalize(body).is_err(), "{bad}");
        }
        let mut pending = PendingAccess::new(access(), "http://local.test".into());
        assert!(pending.active());
        pending.expires = Instant::now();
        assert!(!pending.active());
    }
}
