use super::*;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Request, header};
use hyper_util::rt::TokioIo;

struct Connection(tokio::task::JoinHandle<()>);
impl Drop for Connection {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// One token endpoint answer. `id_token` is returned to the caller for
/// identity checks and is never stored.
#[derive(Debug)]
pub(super) struct ExchangeResponse {
    pub tokens: TokenSet,
    pub id_token: Option<SecretValue>,
}

/// Raw answer from a brand-neutral token probe (`refresh_probe`). Does not
/// validate `raw_scopes` or build a `TokenTarget`, so provider adapters can
/// inspect granted scopes and follow up with an exact canonical exchange.
#[derive(Debug)]
pub(crate) struct ProbeExchangeResponse {
    pub refresh_token: Option<SecretValue>,
    pub id_token: Option<SecretValue>,
    pub raw_scopes: Vec<String>,
}

/// Sanitized non-2xx outcome from `refresh_probe`. Retains only structured
/// OAuth error identifiers and numeric error codes; never retains server
/// `error_description` text (which can embed UPNs or trace IDs).
#[derive(Debug)]
pub(crate) enum ProbeEndpointError {
    Transport(OAuthError),
    OAuthRejected {
        error: String,
        error_codes: Vec<u32>,
        suberror: Option<String>,
    },
}

pub(super) struct DeviceCodeGrantResponse {
    pub device_code: SecretValue,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    pub interval: u64,
}

pub(super) enum DeviceTokenPoll {
    Pending,
    SlowDown,
    Granted(ExchangeResponse),
}

async fn post_form_raw(
    route: &NetRoute,
    endpoint: &Url,
    body: String,
) -> Result<(hyper::StatusCode, Vec<u8>), OAuthError> {
    tokio::time::timeout(
        Duration::from_secs(30),
        post_form_raw_inner(route, endpoint, body),
    )
    .await
    .map_err(|_| OAuthError::Timeout)?
}

async fn post_form_raw_inner(
    route: &NetRoute,
    endpoint: &Url,
    body: String,
) -> Result<(hyper::StatusCode, Vec<u8>), OAuthError> {
    let host = endpoint.host_str().ok_or(OAuthError::InvalidRegistration)?;
    let mut stream = crate::net::connect(
        route,
        host,
        endpoint
            .port_or_known_default()
            .ok_or(OAuthError::InvalidRegistration)?,
    )
    .await
    .map_err(network_error)?;
    if endpoint.scheme() == "https" {
        stream = crate::net::upgrade_tls(stream, host)
            .await
            .map_err(network_error)?;
    }
    let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
        .max_buf_size(16384)
        .handshake(TokioIo::new(stream))
        .await
        .map_err(|_| OAuthError::Network)?;
    let _connection = Connection(tokio::spawn(async move {
        let _ = connection.await;
    }));
    let authority = &endpoint[url::Position::BeforeHost..url::Position::AfterPort];
    let request = Request::post(endpoint.path())
        .header(header::HOST, authority)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::ACCEPT, "application/json")
        .body(Full::new(Bytes::from(body)))
        .map_err(|_| OAuthError::InvalidRegistration)?;
    let response = sender
        .send_request(request)
        .await
        .map_err(|_| OAuthError::Network)?;
    let status = response.status();
    if status.as_u16() == 429 {
        return Err(OAuthError::RateLimited);
    }
    if status.is_server_error() {
        return Err(OAuthError::ServerUnavailable);
    }
    let mut response_body = response.into_body();
    let mut bytes = Vec::new();
    while let Some(frame) = response_body.frame().await {
        let frame = frame.map_err(|_| OAuthError::Network)?;
        if let Some(data) = frame.data_ref() {
            if bytes.len() + data.len() > 65536 {
                return Err(OAuthError::InvalidResponse);
            }
            bytes.extend_from_slice(data);
        }
    }
    Ok((status, bytes))
}

fn parse_token_response(
    bytes: &[u8],
    resource: Option<String>,
    previous: Option<SecretValue>,
    required_scopes: &[String],
) -> Result<ExchangeResponse, OAuthError> {
    use oauth2::TokenResponse;
    let parsed: oauth2::basic::BasicTokenResponse =
        serde_json::from_slice(bytes).map_err(|_| OAuthError::InvalidResponse)?;
    let id_token = serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|v| v.get("id_token")?.as_str().map(str::to_owned))
        .filter(|t| !t.is_empty() && t.len() <= 16384 && !t.chars().any(char::is_control))
        .map(SecretValue::new);
    if parsed.token_type() != &oauth2::basic::BasicTokenType::Bearer {
        return Err(OAuthError::InvalidResponse);
    }
    let scopes = granted_scopes(
        parsed
            .scopes()
            .map(|s| s.iter().map(|s| s.as_str().to_owned()).collect()),
        required_scopes,
    )?;
    let access = parsed.access_token().secret();
    if access.is_empty() || access.len() > 16384 || access.chars().any(char::is_control) {
        return Err(OAuthError::InvalidResponse);
    }
    let refresh = match parsed.refresh_token() {
        Some(s)
            if s.secret().is_empty()
                || s.secret().len() > 16384
                || s.secret().chars().any(char::is_control) =>
        {
            return Err(OAuthError::InvalidResponse);
        }
        Some(s) => Some(SecretValue::new(s.secret().clone())),
        None => previous,
    };
    // RFC 6749 §5.1 only recommends `expires_in`. Without it, assume a short
    // lifetime; a mail server rejecting the bearer earlier forces a refresh.
    let lifetime = match parsed.expires_in().map(|d| d.as_secs()) {
        None => DEFAULT_TOKEN_LIFETIME_SECS,
        Some(n) if n > 0 && n <= 31_536_000 => n,
        Some(_) => return Err(OAuthError::InvalidResponse),
    };
    Ok(ExchangeResponse {
        tokens: TokenSet {
            access_token: SecretValue::new(access.clone()),
            refresh_token: refresh,
            expires_at: now().saturating_add(lifetime),
            scopes,
            target: Some(TokenTarget::new(resource, required_scopes.to_vec())),
            client_secret: None,
        },
        id_token,
    })
}

pub(super) async fn exchange(
    route: &NetRoute,
    endpoint: &Url,
    body: String,
    previous: Option<SecretValue>,
    required_scopes: &[String],
) -> Result<ExchangeResponse, OAuthError> {
    let resource = url::form_urlencoded::parse(body.as_bytes())
        .find(|(key, _)| key == "resource")
        .map(|(_, v)| v.into_owned());
    let (status, bytes) = post_form_raw(route, endpoint, body).await?;
    if !status.is_success() {
        let error: oauth2::StandardErrorResponse<oauth2::basic::BasicErrorResponseType> =
            serde_json::from_slice(&bytes).map_err(|_| OAuthError::InvalidResponse)?;
        return Err(error_kind(error.error()));
    }
    parse_token_response(&bytes, resource, previous, required_scopes)
}

/// Sends a form-encoded token request for provider-level capability probing,
/// returning raw echoed scopes on 2xx and structured error identifiers / numeric
/// codes on non-2xx without ever retaining `error_description` text.
pub(crate) async fn refresh_probe(
    route: &NetRoute,
    endpoint: &Url,
    body: String,
) -> Result<ProbeExchangeResponse, ProbeEndpointError> {
    let (status, bytes) = post_form_raw(route, endpoint, body)
        .await
        .map_err(ProbeEndpointError::Transport)?;
    if !status.is_success() {
        let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return Err(ProbeEndpointError::Transport(OAuthError::InvalidResponse));
        };
        let sanitized_ident = |key: &str| -> Option<String> {
            let value = json.get(key)?.as_str()?.trim();
            (!value.is_empty()
                && value.len() <= 128
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
            .then(|| value.to_ascii_lowercase())
        };
        let Some(error) = sanitized_ident("error") else {
            return Err(ProbeEndpointError::Transport(OAuthError::InvalidResponse));
        };
        let error_codes = json
            .get("error_codes")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .take(16)
                    .filter_map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let suberror = sanitized_ident("suberror");
        return Err(ProbeEndpointError::OAuthRejected {
            error,
            error_codes,
            suberror,
        });
    }
    use oauth2::TokenResponse;
    let parsed: oauth2::basic::BasicTokenResponse = serde_json::from_slice(&bytes)
        .map_err(|_| ProbeEndpointError::Transport(OAuthError::InvalidResponse))?;
    if parsed.token_type() != &oauth2::basic::BasicTokenType::Bearer {
        return Err(ProbeEndpointError::Transport(OAuthError::InvalidResponse));
    }
    let access = parsed.access_token().secret();
    if access.is_empty() || access.len() > 16384 || access.chars().any(char::is_control) {
        return Err(ProbeEndpointError::Transport(OAuthError::InvalidResponse));
    }
    let refresh_token = match parsed.refresh_token() {
        Some(s)
            if s.secret().is_empty()
                || s.secret().len() > 16384
                || s.secret().chars().any(char::is_control) =>
        {
            return Err(ProbeEndpointError::Transport(OAuthError::InvalidResponse));
        }
        Some(s) => Some(SecretValue::new(s.secret().clone())),
        None => None,
    };
    let id_token = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| v.get("id_token")?.as_str().map(str::to_owned))
        .filter(|t| !t.is_empty() && t.len() <= 16384 && !t.chars().any(char::is_control))
        .map(SecretValue::new);
    match parsed.expires_in().map(|d| d.as_secs()) {
        None => {}
        Some(n) if n > 0 && n <= 31_536_000 => {}
        Some(_) => return Err(ProbeEndpointError::Transport(OAuthError::InvalidResponse)),
    };
    let raw_scopes = parsed
        .scopes()
        .map(|scopes| scopes.iter().map(|s| s.as_str().to_owned()).collect())
        .unwrap_or_default();
    Ok(ProbeExchangeResponse {
        refresh_token,
        id_token,
        raw_scopes,
    })
}

pub(super) async fn request_device_code(
    route: &NetRoute,
    endpoint: &Url,
    client_id: &str,
    scopes: &[String],
) -> Result<DeviceCodeGrantResponse, OAuthError> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([("client_id", client_id), ("scope", &scopes.join(" "))])
        .finish();
    let (status, bytes) = post_form_raw(route, endpoint, body).await?;
    if !status.is_success() {
        let error: oauth2::StandardErrorResponse<oauth2::basic::BasicErrorResponseType> =
            serde_json::from_slice(&bytes).map_err(|_| OAuthError::InvalidResponse)?;
        return Err(error_kind(error.error()));
    }
    let json: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| OAuthError::InvalidResponse)?;
    let get_str = |key: &str, max_len: usize| -> Option<String> {
        let value = json.get(key)?.as_str()?.trim();
        (!value.is_empty() && value.len() <= max_len && !value.chars().any(char::is_control))
            .then(|| value.to_owned())
    };
    let device_code = get_str("device_code", 16384).ok_or(OAuthError::InvalidResponse)?;
    let user_code = get_str("user_code", 128).ok_or(OAuthError::InvalidResponse)?;
    let verification_uri = get_str("verification_uri", 2048)
        .or_else(|| get_str("verification_url", 2048))
        .ok_or(OAuthError::InvalidResponse)?;
    let verification_uri_complete = get_str("verification_uri_complete", 4096);
    let expires_in = match json.get("expires_in").and_then(|v| v.as_u64()) {
        Some(0) => return Err(OAuthError::InvalidResponse),
        Some(n) => n,
        None => 300,
    };
    let interval = match json.get("interval").and_then(|v| v.as_u64()) {
        Some(0) => return Err(OAuthError::InvalidResponse),
        Some(n) => n,
        None => 5,
    };
    Ok(DeviceCodeGrantResponse {
        device_code: SecretValue::new(device_code),
        user_code,
        verification_uri,
        verification_uri_complete,
        expires_in,
        interval,
    })
}

pub(super) async fn poll_device_token(
    route: &NetRoute,
    endpoint: &Url,
    client_id: &str,
    client_secret: Option<&SecretValue>,
    device_code: &SecretValue,
    required_scopes: &[String],
) -> Result<DeviceTokenPoll, OAuthError> {
    let body = {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        if let Some(secret) = client_secret {
            form.append_pair("client_secret", secret.expose_secret());
        }
        form.extend_pairs([
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("client_id", client_id),
            ("device_code", device_code.expose_secret()),
        ])
        .finish()
    };
    let (status, bytes) = post_form_raw(route, endpoint, body).await?;
    if !status.is_success() {
        let json: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| OAuthError::InvalidResponse)?;
        match json.get("error").and_then(|v| v.as_str()) {
            Some("authorization_pending") => return Ok(DeviceTokenPoll::Pending),
            Some("slow_down") => return Ok(DeviceTokenPoll::SlowDown),
            Some("access_denied") => return Err(OAuthError::AuthorizationDenied),
            Some("expired_token") => return Err(OAuthError::ExpiredSession),
            _ => {
                let error: oauth2::StandardErrorResponse<oauth2::basic::BasicErrorResponseType> =
                    serde_json::from_slice(&bytes).map_err(|_| OAuthError::InvalidResponse)?;
                return Err(error_kind(error.error()));
            }
        }
    }
    parse_token_response(&bytes, None, None, required_scopes).map(DeviceTokenPoll::Granted)
}

/// Lifetime assumed when a token response omits `expires_in`.
const DEFAULT_TOKEN_LIFETIME_SECS: u64 = 30 * 60;

/// Request-level scopes that authorization servers commonly honour without
/// echoing them in the granted `scope` list (for example Microsoft identity
/// omits `offline_access`). They never grant mailbox access by themselves.
const UNECHOED_META_SCOPES: &[&str] = &["offline_access", "openid", "profile", "email"];

/// Extracts the single shared `https://<host>/` (or test loopback `http://127.0.0.1:<port>/`)
/// resource prefix when every non-meta required scope belongs to one URI namespace.
fn single_resource_scope_prefix(required_scopes: &[String]) -> Option<String> {
    let mut shared: Option<String> = None;
    for scope in required_scopes {
        if UNECHOED_META_SCOPES.contains(&scope.as_str()) {
            continue;
        }
        let parsed = Url::parse(scope).ok()?;
        let scheme_ok = parsed.scheme() == "https"
            || (cfg!(test) && parsed.scheme() == "http" && parsed.host_str() == Some("127.0.0.1"));
        if !scheme_ok || parsed.host_str().is_none() || parsed.path() == "/" {
            return None;
        }
        let prefix = format!("{}/", &parsed[..url::Position::AfterPort]);
        match &shared {
            None => shared = Some(prefix),
            Some(existing) if existing.eq_ignore_ascii_case(&prefix) => {}
            Some(_) => return None,
        }
    }
    shared
}

fn strip_ascii_prefix_ignore_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    if value.len() < prefix.len() || !value.is_char_boundary(prefix.len()) {
        return None;
    }
    let (head, tail) = value.split_at(prefix.len());
    head.eq_ignore_ascii_case(prefix).then_some(tail)
}

/// Validates the granted scope list (RFC 6749 §5.1: omitted means "as
/// requested"). Every requested resource scope must be granted; requested meta
/// scopes missing from the echo are kept so stored grants stay self-consistent.
/// When all non-meta required scopes belong to a single URI resource origin,
/// bare relative scope echoes (without `://`) are matched against that origin
/// and canonicalized back to the requested URI form; cross-origin URIs never match.
pub(super) fn granted_scopes(
    granted: Option<Vec<String>>,
    required_scopes: &[String],
) -> Result<Vec<String>, OAuthError> {
    let Some(mut scopes) = granted else {
        return Ok(required_scopes.to_vec());
    };
    let single_prefix = single_resource_scope_prefix(required_scopes);
    for scope in required_scopes {
        if scopes.contains(scope) {
            continue;
        }
        let matched_via_normalization = scopes.iter().any(|echoed| {
            if echoed.eq_ignore_ascii_case(scope) {
                return true;
            }
            if let Some(prefix) = &single_prefix {
                if !echoed.contains("://")
                    && !UNECHOED_META_SCOPES
                        .iter()
                        .any(|meta| meta.eq_ignore_ascii_case(echoed))
                {
                    return format!("{prefix}{echoed}").eq_ignore_ascii_case(scope);
                }
                // Exchange Online treats `outlook.office.com` and `outlook.office365.com`
                // as equivalent resource URI aliases and may echo either host regardless of
                // which alias was requested. Keep all other origins strictly fail-closed.
                if prefix.eq_ignore_ascii_case("https://outlook.office.com/")
                    && let Some(suffix) =
                        strip_ascii_prefix_ignore_case(echoed, "https://outlook.office365.com/")
                {
                    return format!("{prefix}{suffix}").eq_ignore_ascii_case(scope);
                }
            }
            false
        });
        if matched_via_normalization {
            scopes.push(scope.clone());
            continue;
        }
        if !UNECHOED_META_SCOPES.contains(&scope.as_str()) {
            return Err(OAuthError::InvalidResponse);
        }
        scopes.push(scope.clone());
    }
    Ok(scopes)
}

fn network_error(error: crate::net::NetError) -> OAuthError {
    match error {
        crate::net::NetError::Proxy(_) => OAuthError::Proxy,
        crate::net::NetError::Tls(_) => OAuthError::Tls,
        crate::net::NetError::Timeout => OAuthError::Timeout,
        _ => OAuthError::Network,
    }
}

/// Maps a token endpoint error to the one case callers act on: the grant can
/// no longer be used silently and the user has to sign in again. Everything
/// else stays an invalid response without echoing server text.
fn error_kind(error: &oauth2::basic::BasicErrorResponseType) -> OAuthError {
    use oauth2::basic::BasicErrorResponseType as Kind;
    match error {
        Kind::InvalidGrant => OAuthError::ReauthenticationRequired,
        Kind::Extension(name)
            if matches!(
                name.as_str(),
                "interaction_required" | "consent_required" | "login_required"
            ) =>
        {
            OAuthError::ReauthenticationRequired
        }
        _ => OAuthError::InvalidResponse,
    }
}
