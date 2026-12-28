//! Standard OpenID Connect 1.0 Relying Party (`OidcAuthProvider`).
//!
//! Supports Discovery (`/.well-known/openid-configuration`), dynamic JWKS caching & refresh
//! on key rotation, Authorization Code + mandatory PKCE `S256`, `RS256` & `EdDSA` ID token
//! verification via `ring`, and strict `iss`/`aud`/`exp`/`iat`/`nonce` checks.

mod access_token;
use access_token::TokenUse;
pub(crate) use access_token::{TokenError, is_jwt};

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use bytes::Bytes;
use chrono::Utc;
use http::{Method, Request, StatusCode, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::{TokioExecutor, TokioIo};
use ring::signature::{ED25519, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use rustls::ClientConfig;
use rustls_platform_verifier::BuilderVerifierExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;
use url::Url;

use super::binding::OidcClient;
use super::settings::Secret;
use super::{OidcTxState, random_url_token};

const DISCOVERY_TTL: Duration = Duration::from_secs(600);
const JWKS_TTL: Duration = Duration::from_secs(300);
const CLOCK_SKEW_SECS: i64 = 60;
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
// A hint for the failure screen after expiry. The stored transaction alone determines authorization.
pub(crate) const BINDING_PREFIX: &str = "bind.";

type HttpClient = Client<HttpsConnector<OidcConnector>, Full<Bytes>>;

#[derive(Clone)]
struct OidcConnector;

impl tower::Service<http::Uri> for OidcConnector {
    type Response = TokioIo<tokio::net::TcpStream>;
    type Error = std::io::Error;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = std::io::Result<Self::Response>> + Send>,
    >;

    fn poll_ready(
        &mut self,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, uri: http::Uri) -> Self::Future {
        Box::pin(async move {
            let host = uri.host().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "OIDC URL is missing a host",
                )
            })?;
            let port = uri
                .port_u16()
                .unwrap_or(if uri.scheme_str() == Some("https") {
                    443
                } else {
                    80
                });
            mailx_core::connect_outbound_tcp(host.trim_matches(['[', ']']), port)
                .await
                .map(TokioIo::new)
        })
    }
}

#[derive(Clone, Debug, Deserialize)]
struct DiscoveryDoc {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
    introspection_endpoint: Option<String>,
    introspection_endpoint_auth_methods_supported: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize)]
struct JwksDoc {
    keys: Vec<JwkKey>,
}

#[derive(Clone, Debug, Deserialize)]
struct JwkKey {
    kty: String,
    #[serde(default)]
    kid: Option<String>,
    #[serde(default)]
    alg: Option<String>,
    key_ops: Option<Vec<String>>,
    #[serde(rename = "use", default)]
    key_use: Option<String>,
    // RSA parameters
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
    // OKP Ed25519 parameters
    #[serde(default)]
    crv: Option<String>,
    #[serde(default)]
    x: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct TokenEndpointResponse {
    id_token: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct JwtHeader {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
    crit: Option<Vec<String>>,
    typ: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum JwtAudience {
    Single(String),
    Multiple(Vec<String>),
}

impl JwtAudience {
    fn contains(&self, expected: &str) -> bool {
        match self {
            Self::Single(s) => s == expected,
            Self::Multiple(list) => list.iter().any(|s| s == expected),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
struct IdTokenClaims {
    iss: String,
    sub: String,
    aud: JwtAudience,
    exp: i64,
    iat: i64,
    azp: Option<String>,
    nbf: Option<i64>,
    #[serde(default)]
    nonce: Option<String>,
}

pub(crate) struct Authorization {
    pub url: String,
    pub state: String,
    pub nonce: String,
    pub code_verifier: String,
    pub browser_token: String,
}

struct CachedDiscovery {
    doc: DiscoveryDoc,
    fetched_at: Instant,
}

struct CachedJwks {
    uri: String,
    keys: Arc<[JwkKey]>,
    fetched_at: Instant,
    refreshed: bool,
}

pub(crate) struct OidcAuthProvider {
    pub(crate) client: OidcClient,
    pub(super) client_secret: Option<Secret>,
    redirect_uri: String,
    allow_insecure_http: bool,
    http: HttpClient,
    discovery: Mutex<Option<CachedDiscovery>>,
    jwks: Mutex<Option<CachedJwks>>,
}

/// RFC 6749 section 2.3.1 uses form encoding for each credential before Base64.
fn basic_credentials(client_id: &str, secret: &Secret) -> Result<header::HeaderValue, String> {
    let encode = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let pair =
        zeroize::Zeroizing::new(format!("{}:{}", encode(client_id), encode(secret.as_str())));
    let value = base64::engine::general_purpose::STANDARD.encode(pair.as_bytes());
    let mut header = header::HeaderValue::from_str(&format!("Basic {value}"))
        .map_err(|_| "Invalid credentials")?;
    header.set_sensitive(true);
    Ok(header)
}

impl OidcAuthProvider {
    pub(crate) fn new(
        client: OidcClient,
        client_secret: Option<Secret>,
        redirect_uri: String,
    ) -> Result<Self, String> {
        let allow_insecure_http = client.issuer.starts_with("http://");
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls_config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("rustls protocol versions: {e}"))?
            .with_platform_verifier()
            .map_err(|e| format!("rustls platform verifier: {e}"))?
            .with_no_client_auth();

        let builder = hyper_rustls::HttpsConnectorBuilder::new().with_tls_config(tls_config);
        let connector = if allow_insecure_http {
            builder
                .https_or_http()
                .enable_http1()
                .wrap_connector(OidcConnector)
        } else {
            builder
                .https_only()
                .enable_http1()
                .wrap_connector(OidcConnector)
        };

        Ok(Self {
            client,
            client_secret,
            redirect_uri,
            allow_insecure_http,
            // Open every backchannel request under the current instance network policy.
            http: Client::builder(TokioExecutor::new())
                .pool_max_idle_per_host(0)
                .build(connector),
            discovery: Mutex::new(None),
            jwks: Mutex::new(None),
        })
    }

    pub(crate) fn has_client_secret(&self) -> bool {
        self.client_secret.is_some()
    }

    pub fn issuer(&self) -> &str {
        &self.client.issuer
    }

    pub(crate) async fn authorize(&self, binding: bool) -> Result<Authorization, String> {
        let discovery = self.get_discovery().await?;
        let mut state = random_url_token(32)?;
        if binding {
            state.insert_str(0, BINDING_PREFIX);
        }
        let nonce = random_url_token(32)?;
        let browser_token = random_url_token(32)?;
        let code_verifier = random_url_token(48)?;
        let code_challenge = pkce_s256_challenge(&code_verifier);
        let mut auth_url = Url::parse(&discovery.authorization_endpoint)
            .map_err(|e| format!("invalid authorization_endpoint URL: {e}"))?;
        if auth_url.query_pairs().any(|(key, _)| {
            matches!(
                key.as_ref(),
                "response_type"
                    | "client_id"
                    | "redirect_uri"
                    | "scope"
                    | "state"
                    | "nonce"
                    | "code_challenge"
                    | "code_challenge_method"
            )
        }) {
            return Err("Conflicting authorization endpoint parameters".into());
        }
        auth_url
            .query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.client.client_id)
            .append_pair("redirect_uri", &self.redirect_uri)
            .append_pair("scope", &self.client.scopes)
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256");

        Ok(Authorization {
            url: auth_url.to_string(),
            state,
            nonce,
            code_verifier,
            browser_token,
        })
    }

    pub(crate) async fn authenticate(
        &self,
        code: &str,
        tx: &OidcTxState,
    ) -> Result<String, String> {
        let discovery = self.get_discovery().await?;
        let response = self
            .exchange_code(&discovery, code, &tx.code_verifier)
            .await?;
        let token = response
            .id_token
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or("Missing ID token")?;
        let claims = self.verify_id_token(token, &tx.nonce).await?;
        Ok(claims.sub)
    }

    async fn get_discovery(&self) -> Result<DiscoveryDoc, String> {
        let mut cache = self.discovery.lock().await;
        if let Some(cached) = cache.as_ref()
            && cached.fetched_at.elapsed() < DISCOVERY_TTL
        {
            return Ok(cached.doc.clone());
        }

        let url = format!(
            "{}/.well-known/openid-configuration",
            self.client.issuer.trim_end_matches('/')
        );
        self.ensure_url_scheme_allowed(&url)?;
        let bytes = self.http_get(&url).await?;
        let doc: DiscoveryDoc = serde_json::from_slice(&bytes)
            .map_err(|e| format!("parse OIDC discovery document: {e}"))?;
        if doc.issuer != self.issuer() {
            return Err(format!(
                "OIDC discovery issuer mismatch: expected '{}', got '{}'",
                self.client.issuer, doc.issuer
            ));
        }
        self.ensure_url_scheme_allowed(&doc.authorization_endpoint)?;
        self.ensure_url_scheme_allowed(&doc.token_endpoint)?;
        self.ensure_url_scheme_allowed(&doc.jwks_uri)?;

        *cache = Some(CachedDiscovery {
            doc: doc.clone(),
            fetched_at: Instant::now(),
        });
        Ok(doc)
    }

    async fn get_jwks(&self, jwks_uri: &str, force_refresh: bool) -> Result<Arc<[JwkKey]>, String> {
        // Coalesce key lookups, including concurrent retries after a key rotation.
        let mut cache = self.jwks.lock().await;
        if let Some(cached) = cache.as_ref()
            && cached.uri == jwks_uri
            && cached.fetched_at.elapsed() < JWKS_TTL
            && (!force_refresh
                || (cached.refreshed && cached.fetched_at.elapsed() < Duration::from_secs(5)))
        {
            return Ok(cached.keys.clone());
        }
        self.ensure_url_scheme_allowed(jwks_uri)?;
        let bytes = self.http_get(jwks_uri).await?;
        let doc: JwksDoc =
            serde_json::from_slice(&bytes).map_err(|e| format!("parse OIDC JWKS: {e}"))?;
        if doc.keys.is_empty() {
            return Err("OIDC JWKS contains no keys".to_owned());
        }
        let keys: Arc<[JwkKey]> = doc.keys.into();
        *cache = Some(CachedJwks {
            uri: jwks_uri.to_owned(),
            keys: Arc::clone(&keys),
            fetched_at: Instant::now(),
            refreshed: force_refresh,
        });
        Ok(keys)
    }

    async fn exchange_code(
        &self,
        discovery: &DiscoveryDoc,
        code: &str,
        code_verifier: &str,
    ) -> Result<TokenEndpointResponse, String> {
        let bytes = self
            .post_form(
                &discovery.token_endpoint,
                &self.client.client_id,
                self.client_secret.as_ref(),
                discovery.token_endpoint_auth_methods_supported.as_deref(),
                &[
                    ("grant_type", "authorization_code"),
                    ("code", code),
                    ("redirect_uri", &self.redirect_uri),
                    ("code_verifier", code_verifier),
                ],
            )
            .await?;
        serde_json::from_slice(&bytes).map_err(|e| format!("parse OIDC token response: {e}"))
    }

    async fn post_form(
        &self,
        endpoint: &str,
        client_id: &str,
        client_secret: Option<&Secret>,
        methods: Option<&[String]>,
        fields: &[(&str, &str)],
    ) -> Result<Bytes, String> {
        self.ensure_url_scheme_allowed(endpoint)?;
        let mut req = Request::builder().method(Method::POST).uri(endpoint);
        let mut post_secret = None;
        if let Some(secret) = client_secret {
            if methods.is_none_or(|list| list.iter().any(|m| m == "client_secret_basic")) {
                req = req.header(header::AUTHORIZATION, basic_credentials(client_id, secret)?);
            } else if methods.is_some_and(|list| list.iter().any(|m| m == "client_secret_post")) {
                post_secret = Some(secret);
            } else {
                return Err("Unsupported OIDC client authentication method".into());
            }
        }
        let body = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.extend_pairs(fields.iter().copied());
            form.append_pair("client_id", client_id);
            if let Some(secret) = post_secret {
                form.append_pair("client_secret", secret.as_str());
            }
            form.finish()
        };

        let req = req
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::ACCEPT, "application/json")
            .body(Full::new(Bytes::from(body)))
            .map_err(|e| format!("build token request: {e}"))?;

        let (status, bytes) = self.send_request(req).await?;
        if status != StatusCode::OK {
            return Err(format!(
                "OIDC token endpoint returned HTTP {}",
                status.as_u16()
            ));
        }
        Ok(bytes)
    }

    async fn verify_id_token(
        &self,
        raw_jwt: &str,
        expected_nonce: &str,
    ) -> Result<IdTokenClaims, String> {
        let payload_bytes = self
            .signed_payload(raw_jwt, TokenUse::Identity)
            .await
            .map_err(|_| "OIDC ID token signature verification failed")?;
        let claims: IdTokenClaims =
            serde_json::from_slice(&payload_bytes).map_err(|e| format!("parse JWT claims: {e}"))?;
        if claims.iss != self.issuer() {
            return Err("id_token issuer mismatch".to_owned());
        }
        if !claims.aud.contains(&self.client.client_id)
            || claims
                .azp
                .as_ref()
                .is_some_and(|azp| azp != &self.client.client_id)
            || (matches!(&claims.aud, JwtAudience::Multiple(aud) if aud.len() > 1)
                && claims.azp.is_none())
        {
            return Err("id_token audience mismatch".to_owned());
        }
        let now = Utc::now().timestamp();
        if claims.exp <= now.saturating_sub(CLOCK_SKEW_SECS) || claims.exp <= claims.iat {
            return Err("id_token has expired".to_owned());
        }
        let latest = now.saturating_add(CLOCK_SKEW_SECS);
        if claims.iat > latest || claims.nbf.is_some_and(|nbf| nbf > latest) {
            return Err("id_token is not yet valid".into());
        }
        let token_nonce = claims.nonce.as_deref().unwrap_or("");
        if token_nonce.is_empty()
            || !bool::from(token_nonce.as_bytes().ct_eq(expected_nonce.as_bytes()))
        {
            return Err("id_token nonce mismatch".to_owned());
        }
        if claims.sub.trim().is_empty()
            || claims.sub.len() > 255
            || claims.sub.chars().any(char::is_control)
        {
            return Err("invalid id_token subject".into());
        }
        Ok(claims)
    }

    fn ensure_url_scheme_allowed(&self, raw_url: &str) -> Result<(), String> {
        let parsed = validated_url(raw_url)?;
        if parsed.scheme() == "https" || self.allow_insecure_http {
            Ok(())
        } else {
            Err("HTTPS issuer requires HTTPS endpoints".into())
        }
    }

    async fn http_get(&self, url: &str) -> Result<Bytes, String> {
        let req = Request::builder()
            .method(Method::GET)
            .uri(url)
            .header(header::ACCEPT, "application/json")
            .body(Full::new(Bytes::new()))
            .map_err(|e| format!("build GET request: {e}"))?;
        let (status, bytes) = self.send_request(req).await?;
        if status != StatusCode::OK {
            return Err(format!("GET {url} returned HTTP {}", status.as_u16()));
        }
        Ok(bytes)
    }

    async fn send_request(&self, req: Request<Full<Bytes>>) -> Result<(StatusCode, Bytes), String> {
        let resp = tokio::time::timeout(HTTP_TIMEOUT, self.http.request(req))
            .await
            .map_err(|_| "OIDC HTTP request timed out".to_owned())?
            .map_err(|e| format!("OIDC HTTP request failed: {e}"))?;
        let status = resp.status();
        let body = Limited::new(resp.into_body(), 1024 * 1024);
        let collected = tokio::time::timeout(HTTP_TIMEOUT, body.collect())
            .await
            .map_err(|_| "OIDC HTTP response body timed out".to_owned())?
            .map_err(|e| format!("read OIDC HTTP body: {e}"))?;
        Ok((status, collected.to_bytes()))
    }
}

fn verify_jwt_with_keys(
    header: &JwtHeader,
    signing_input: &[u8],
    sig: &[u8],
    keys: &[JwkKey],
) -> Result<(), String> {
    let mut matched_any = false;
    for key in keys {
        if key
            .key_use
            .as_deref()
            .is_some_and(|purpose| purpose != "sig")
            || key
                .key_ops
                .as_ref()
                .is_some_and(|ops| !ops.iter().any(|op| op == "verify"))
            || key.alg.as_ref().is_some_and(|alg| alg != &header.alg)
        {
            continue;
        }
        if header.kid.is_some() && header.kid != key.kid {
            continue;
        }
        matched_any = true;
        let verified = match (header.alg.as_str(), key.kty.as_str()) {
            ("RS256", "RSA") => verify_rs256_jwk(key, signing_input, sig).is_ok(),
            ("EdDSA", "OKP") => verify_ed25519_jwk(key, signing_input, sig).is_ok(),
            _ => false,
        };
        if verified {
            return Ok(());
        }
    }
    if matched_any {
        Err("JWT signature verification failed".to_owned())
    } else {
        Err("no matching JWK found".to_owned())
    }
}

fn verify_rs256_jwk(key: &JwkKey, signing_input: &[u8], sig: &[u8]) -> Result<(), String> {
    let n = decode_b64url(key.n.as_deref().ok_or("missing RSA n")?)?;
    let e = decode_b64url(key.e.as_deref().ok_or("missing RSA e")?)?;
    let rsa_der = encode_rsa_pkcs1_public_key_der(&n, &e)?;
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, rsa_der)
        .verify(signing_input, sig)
        .map_err(|_| "RS256 signature invalid".to_owned())
}

fn verify_ed25519_jwk(key: &JwkKey, signing_input: &[u8], sig: &[u8]) -> Result<(), String> {
    if key.crv.as_deref() != Some("Ed25519") {
        return Err("unsupported OKP curve".to_owned());
    }
    let x = decode_b64url(key.x.as_deref().ok_or("missing OKP x")?)?;
    UnparsedPublicKey::new(&ED25519, x)
        .verify(signing_input, sig)
        .map_err(|_| "Ed25519 signature invalid".to_owned())
}

pub(super) fn validated_url(value: &str) -> Result<Url, String> {
    let url = Url::parse(value).map_err(|_| "Invalid OIDC URL")?;
    if value.len() > 2048
        || value
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
        || !value.starts_with(&format!("{}://", url.scheme()))
        || value.split_once("://").is_none_or(|(_, rest)| {
            rest.starts_with('/')
                || rest
                    .split(['/', '?'])
                    .next()
                    .is_none_or(|authority| authority.contains('@'))
        })
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !url.host_str().is_some_and(|host| {
            url.scheme() == "https" || (url.scheme() == "http" && is_loopback_host(host))
        })
    {
        return Err("Invalid OIDC URL".into());
    }
    Ok(url)
}

/// Loopback literals an operator may run locally for testing (`localhost` is
/// resolved by the OS, so it is accepted as its own name).
fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim_matches(['[', ']']).to_ascii_lowercase();
    matches!(bare.as_str(), "localhost" | "::1" | "127.0.0.1")
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Encodes unsigned big-endian RSA `(n, e)` into ASN.1 DER `RSAPublicKey` (`SEQUENCE { INTEGER n, INTEGER e }`)
/// as expected by `ring::signature::RSA_PKCS1_2048_8192_SHA256`.
fn encode_rsa_pkcs1_public_key_der(n: &[u8], e: &[u8]) -> Result<Vec<u8>, String> {
    let n_int = encode_asn1_uint(n)?;
    let e_int = encode_asn1_uint(e)?;
    let mut seq_body = Vec::with_capacity(n_int.len() + e_int.len());
    seq_body.extend_from_slice(&n_int);
    seq_body.extend_from_slice(&e_int);
    Ok(encode_asn1_tlv(0x30, &seq_body))
}

fn encode_asn1_uint(raw: &[u8]) -> Result<Vec<u8>, String> {
    let stripped = match raw.iter().position(|&b| b != 0) {
        Some(idx) => &raw[idx..],
        None => return Err("zero RSA integer".to_owned()),
    };
    let mut body = Vec::with_capacity(stripped.len() + 1);
    if stripped[0] & 0x80 != 0 {
        body.push(0x00);
    }
    body.extend_from_slice(stripped);
    Ok(encode_asn1_tlv(0x02, &body))
}

fn encode_asn1_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let len = body.len();
    let mut out = Vec::with_capacity(4 + len);
    out.push(tag);
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push(((len >> 8) & 0xff) as u8);
        out.push((len & 0xff) as u8);
    }
    out.extend_from_slice(body);
    out
}

fn decode_b64url(input: &str) -> Result<Vec<u8>, String> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(input.trim_end_matches('='))
        .map_err(|e| format!("base64url decode error: {e}"))
}

pub fn pkce_s256_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

pub fn sanitize_return_to(raw: Option<&str>) -> String {
    let Some(candidate) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return "/".to_owned();
    };
    if !candidate.starts_with('/')
        || candidate.starts_with("//")
        || candidate.starts_with("/\\")
        || candidate.chars().any(char::is_control)
    {
        return "/".to_owned();
    }
    candidate.to_owned()
}

#[cfg(test)]
mod tests {
    use super::{pkce_s256_challenge, sanitize_return_to};

    #[test]
    fn pkce_s256_matches_rfc7636_test_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce_s256_challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn sanitize_return_to_blocks_open_redirects() {
        assert_eq!(sanitize_return_to(None), "/");
        assert_eq!(sanitize_return_to(Some("/?view=inbox")), "/?view=inbox");
        assert_eq!(sanitize_return_to(Some("//evil.example")), "/");
        assert_eq!(sanitize_return_to(Some("https://evil.example")), "/");
        assert_eq!(sanitize_return_to(Some("/\\evil.example")), "/");
    }
}
