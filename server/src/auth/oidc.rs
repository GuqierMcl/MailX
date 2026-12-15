//! Standard OpenID Connect 1.0 Relying Party (`OidcAuthProvider`).
//!
//! Supports Discovery (`/.well-known/openid-configuration`), dynamic JWKS caching & refresh
//! on key rotation, Authorization Code + mandatory PKCE `S256`, `RS256` & `EdDSA` ID token
//! verification via `ring`, strict `iss`/`aud`/`exp`/`iat`/`nonce` checks, optional
//! `userinfo_endpoint` claim enrichment, OAuth Bearer Access Token verification via
//! UserInfo or JWKS, and `MAILX_OIDC_ALLOWED_SUBS`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use bytes::Bytes;
use chrono::Utc;
use http::{Method, Request, StatusCode, header};
use http_body_util::{BodyExt, Full};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::{TokioExecutor, TokioIo};
use ring::signature::{ED25519, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use rustls::ClientConfig;
use rustls_platform_verifier::BuilderVerifierExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::RwLock;
use url::Url;

use crate::auth::random_url_token;
use crate::config::OidcConfig;
use crate::state::AppState;

const DISCOVERY_TTL: Duration = Duration::from_secs(600);
const JWKS_TTL: Duration = Duration::from_secs(300);
const CLOCK_SKEW_SECS: i64 = 60;
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const BEARER_CACHE_TTL: Duration = Duration::from_secs(60);
const BEARER_CACHE_MAX_ENTRIES: usize = 1024;
const MAX_BEARER_TOKEN_BYTES: usize = 8192;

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
            mailx_core::connect_outbound_tcp(host, port)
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
    #[serde(default)]
    userinfo_endpoint: Option<String>,
    jwks_uri: String,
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
    access_token: String,
    #[serde(default)]
    token_type: String,
    id_token: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct JwtHeader {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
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
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    preferred_username: Option<String>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Debug, Deserialize)]
struct UserInfoClaims {
    sub: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    preferred_username: Option<String>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Debug, Deserialize)]
struct BearerJwtClaims {
    iss: String,
    sub: String,
    aud: JwtAudience,
    exp: i64,
    iat: i64,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    preferred_username: Option<String>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Debug)]
pub struct VerifiedOidcIdentity {
    pub subject: String,
    pub email: String,
    pub display_name: String,
    pub role: String,
    pub return_to: String,
}

#[derive(Debug)]
pub struct OidcCallbackError {
    pub message: String,
    /// Whether the pending `oidc_tx_states` row bound to the caller's browser
    /// cookie was matched and marked consumed before failing.
    pub tx_consumed: bool,
}

impl OidcCallbackError {
    fn unconsumed(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            tx_consumed: false,
        }
    }

    fn consumed(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            tx_consumed: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct VerifiedBearerIdentity {
    pub subject: String,
    pub email: String,
    pub display_name: String,
    pub role: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BearerVerifyError {
    Unauthorized(String),
    UpstreamUnavailable(String),
}

struct CachedBearerIdentity {
    identity: VerifiedBearerIdentity,
    expires_at: Instant,
}

struct CachedDiscovery {
    doc: DiscoveryDoc,
    fetched_at: Instant,
}

struct CachedJwks {
    keys: Vec<JwkKey>,
    fetched_at: Instant,
}

pub struct OidcAuthProvider {
    config: OidcConfig,
    http: HttpClient,
    discovery: RwLock<Option<CachedDiscovery>>,
    jwks: RwLock<Option<CachedJwks>>,
    bearer_cache: RwLock<HashMap<String, CachedBearerIdentity>>,
}

impl OidcAuthProvider {
    pub fn new(config: OidcConfig) -> Result<Self, String> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls_config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("rustls protocol versions: {e}"))?
            .with_platform_verifier()
            .map_err(|e| format!("rustls platform verifier: {e}"))?
            .with_no_client_auth();

        let builder = hyper_rustls::HttpsConnectorBuilder::new().with_tls_config(tls_config);
        let connector = if config.allow_insecure_http {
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
        let http = Client::builder(TokioExecutor::new()).build(connector);

        Ok(Self {
            config,
            http,
            discovery: RwLock::new(None),
            jwks: RwLock::new(None),
            bearer_cache: RwLock::new(HashMap::new()),
        })
    }

    pub fn scoped_subject(&self, raw_sub: &str) -> String {
        format!("{}|{}", self.config.issuer, raw_sub.trim())
    }

    pub async fn verify_bearer_access_token(
        &self,
        raw_token: &str,
        expected_resource: &str,
    ) -> Result<VerifiedBearerIdentity, BearerVerifyError> {
        let token = raw_token.trim();
        if token.is_empty()
            || token.len() > MAX_BEARER_TOKEN_BYTES
            || token.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(BearerVerifyError::Unauthorized(
                "Invalid OAuth access token".to_owned(),
            ));
        }

        let cache_key = crate::auth::sha256_hex(token);
        let now = Instant::now();
        if let Some(identity) = self
            .bearer_cache
            .read()
            .await
            .get(&cache_key)
            .filter(|entry| entry.expires_at > now)
            .map(|entry| entry.identity.clone())
        {
            return Ok(identity);
        }

        let discovery = self
            .get_discovery(false)
            .await
            .map_err(BearerVerifyError::UpstreamUnavailable)?;

        let (identity, cache_ttl) = if let Some(userinfo_url) = discovery.userinfo_endpoint {
            let (status, bytes) = self
                .fetch_userinfo_status(&userinfo_url, token)
                .await
                .map_err(BearerVerifyError::UpstreamUnavailable)?;
            match status {
                StatusCode::OK => {
                    let uinfo: UserInfoClaims = serde_json::from_slice(&bytes).map_err(|e| {
                        BearerVerifyError::UpstreamUnavailable(format!("parse OIDC userinfo: {e}"))
                    })?;
                    let subject = uinfo.sub.trim();
                    if subject.is_empty() {
                        return Err(BearerVerifyError::Unauthorized(
                            "OIDC userinfo subject is empty".to_owned(),
                        ));
                    }
                    if !self.config.allowed_subs.is_empty()
                        && !self.config.allowed_subs.contains(subject)
                    {
                        return Err(BearerVerifyError::Unauthorized(
                            "subject is not in MAILX_OIDC_ALLOWED_SUBS".to_owned(),
                        ));
                    }
                    let display_name = uinfo.name.or(uinfo.preferred_username).unwrap_or_default();
                    let role = extract_role_claim(&uinfo.extra, self.config.role_claim.as_deref())
                        .unwrap_or_else(|| "user".to_owned());
                    (
                        VerifiedBearerIdentity {
                            subject: subject.to_owned(),
                            email: uinfo.email.unwrap_or_default(),
                            display_name,
                            role,
                        },
                        BEARER_CACHE_TTL,
                    )
                }
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    return Err(BearerVerifyError::Unauthorized(
                        "OIDC userinfo rejected the access token".to_owned(),
                    ));
                }
                other => {
                    return Err(BearerVerifyError::UpstreamUnavailable(format!(
                        "OIDC userinfo returned HTTP {}",
                        other.as_u16()
                    )));
                }
            }
        } else {
            self.verify_bearer_jwt(token, expected_resource, &discovery)
                .await?
        };

        self.cache_bearer_identity(cache_key, identity.clone(), cache_ttl);
        Ok(identity)
    }

    fn cache_bearer_identity(
        &self,
        cache_key: String,
        identity: VerifiedBearerIdentity,
        cache_ttl: Duration,
    ) {
        if cache_ttl.is_zero() {
            return;
        }
        let Ok(mut cache) = self.bearer_cache.try_write() else {
            return;
        };
        let now = Instant::now();
        cache.retain(|_, entry| entry.expires_at > now);
        if cache.len() >= BEARER_CACHE_MAX_ENTRIES
            && let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at)
                .map(|(key, _)| key.clone())
        {
            cache.remove(&oldest);
        }
        cache.insert(
            cache_key,
            CachedBearerIdentity {
                identity,
                expires_at: now + cache_ttl.min(BEARER_CACHE_TTL),
            },
        );
    }

    async fn verify_bearer_jwt(
        &self,
        raw_jwt: &str,
        expected_resource: &str,
        discovery: &DiscoveryDoc,
    ) -> Result<(VerifiedBearerIdentity, Duration), BearerVerifyError> {
        let parts: Vec<&str> = raw_jwt.split('.').collect();
        if parts.len() != 3 {
            return Err(BearerVerifyError::Unauthorized(
                "malformed JWT access token".to_owned(),
            ));
        }
        let header_bytes = decode_b64url(parts[0]).map_err(BearerVerifyError::Unauthorized)?;
        let payload_bytes = decode_b64url(parts[1]).map_err(BearerVerifyError::Unauthorized)?;
        let sig_bytes = decode_b64url(parts[2]).map_err(BearerVerifyError::Unauthorized)?;
        let signing_input = format!("{}.{}", parts[0], parts[1]);
        let header: JwtHeader = serde_json::from_slice(&header_bytes)
            .map_err(|e| BearerVerifyError::Unauthorized(format!("parse JWT header: {e}")))?;
        if !matches!(header.alg.as_str(), "RS256" | "EdDSA") {
            return Err(BearerVerifyError::Unauthorized(format!(
                "unsupported access token alg '{}'",
                header.alg
            )));
        }

        let keys = self
            .get_jwks(&discovery.jwks_uri, false)
            .await
            .map_err(BearerVerifyError::UpstreamUnavailable)?;
        if verify_jwt_with_keys(&header, signing_input.as_bytes(), &sig_bytes, &keys).is_err() {
            let refreshed = self
                .get_jwks(&discovery.jwks_uri, true)
                .await
                .map_err(BearerVerifyError::UpstreamUnavailable)?;
            verify_jwt_with_keys(&header, signing_input.as_bytes(), &sig_bytes, &refreshed)
                .map_err(BearerVerifyError::Unauthorized)?;
        }

        let claims: BearerJwtClaims = serde_json::from_slice(&payload_bytes).map_err(|e| {
            BearerVerifyError::Unauthorized(format!("parse JWT access token claims: {e}"))
        })?;
        if claims.iss.trim().trim_end_matches('/') != self.config.issuer {
            return Err(BearerVerifyError::Unauthorized(
                "access token issuer mismatch".to_owned(),
            ));
        }
        let now = Utc::now().timestamp();
        if claims.exp.saturating_add(CLOCK_SKEW_SECS) <= now {
            return Err(BearerVerifyError::Unauthorized(
                "access token has expired".to_owned(),
            ));
        }
        if claims.iat.saturating_sub(CLOCK_SKEW_SECS) > now {
            return Err(BearerVerifyError::Unauthorized(
                "access token iat is in the future".to_owned(),
            ));
        }
        let subject = claims.sub.trim();
        if subject.is_empty() {
            return Err(BearerVerifyError::Unauthorized(
                "access token sub is empty".to_owned(),
            ));
        }
        if !self.config.allowed_subs.is_empty() && !self.config.allowed_subs.contains(subject) {
            return Err(BearerVerifyError::Unauthorized(
                "subject is not in MAILX_OIDC_ALLOWED_SUBS".to_owned(),
            ));
        }
        let expected_origin = expected_resource.trim_end_matches("/mcp");
        if !claims.aud.contains(expected_resource)
            && !claims.aud.contains(expected_origin)
            && !claims.aud.contains(&self.config.client_id)
        {
            return Err(BearerVerifyError::Unauthorized(
                "access token audience mismatch".to_owned(),
            ));
        }
        let remaining = (claims.exp - now).max(0) as u64;
        let identity = VerifiedBearerIdentity {
            subject: subject.to_owned(),
            email: claims.email.unwrap_or_default(),
            display_name: claims
                .name
                .or(claims.preferred_username)
                .unwrap_or_default(),
            role: extract_role_claim(&claims.extra, self.config.role_claim.as_deref())
                .unwrap_or_else(|| "user".to_owned()),
        };
        Ok((
            identity,
            Duration::from_secs(remaining).min(BEARER_CACHE_TTL),
        ))
    }

    pub async fn begin_login_bound(
        &self,
        app_state: &AppState,
        return_to: Option<&str>,
        browser_token: Option<&str>,
    ) -> Result<String, String> {
        let discovery = self.get_discovery(false).await?;
        let state = random_url_token(32)?;
        let nonce = random_url_token(32)?;
        let code_verifier = random_url_token(48)?;
        let code_challenge = pkce_s256_challenge(&code_verifier);
        let safe_return = sanitize_return_to(return_to);

        let bound_state = state.clone();
        let bound_nonce = nonce.clone();
        let bound_token = browser_token.map(str::to_owned);
        app_state
            .run_auth(move |auth| {
                auth.save_oidc_tx_bound(
                    &bound_state,
                    &bound_nonce,
                    &code_verifier,
                    &safe_return,
                    bound_token.as_deref(),
                )
            })
            .await
            .map_err(|e| e.message())?;

        let mut auth_url = Url::parse(&discovery.authorization_endpoint)
            .map_err(|e| format!("invalid authorization_endpoint URL: {e}"))?;
        auth_url
            .query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.config.client_id)
            .append_pair("redirect_uri", &self.config.redirect_uri)
            .append_pair("scope", &self.config.scopes)
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256");

        Ok(auth_url.to_string())
    }

    pub async fn complete_callback_bound(
        &self,
        app_state: &AppState,
        code: &str,
        state: &str,
        browser_token: Option<&str>,
    ) -> Result<VerifiedOidcIdentity, OidcCallbackError> {
        if code.trim().is_empty() {
            return Err(OidcCallbackError::unconsumed("missing authorization code"));
        }
        if state.trim().is_empty() {
            return Err(OidcCallbackError::unconsumed(
                "invalid or expired OIDC state",
            ));
        }
        let callback_state = state.to_owned();
        let callback_token = browser_token.map(str::to_owned);
        let tx = app_state
            .run_auth(move |auth| {
                auth.consume_oidc_tx_bound(&callback_state, callback_token.as_deref())
            })
            .await
            .map_err(|e| OidcCallbackError::unconsumed(e.message()))?
            .ok_or_else(|| OidcCallbackError::unconsumed("invalid or expired OIDC state"))?;

        let discovery = self
            .get_discovery(false)
            .await
            .map_err(OidcCallbackError::consumed)?;
        let token_resp = self
            .exchange_code(&discovery.token_endpoint, code.trim(), &tx.code_verifier)
            .await
            .map_err(OidcCallbackError::consumed)?;

        let raw_id_token = token_resp
            .id_token
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                OidcCallbackError::consumed("OIDC token response did not include id_token")
            })?;

        let claims = self
            .verify_id_token(raw_id_token, &tx.nonce)
            .await
            .map_err(OidcCallbackError::consumed)?;

        if !self.config.allowed_subs.is_empty()
            && !self.config.allowed_subs.contains(claims.sub.trim())
        {
            return Err(OidcCallbackError::consumed(
                "subject is not in MAILX_OIDC_ALLOWED_SUBS",
            ));
        }

        let mut email = claims.email.unwrap_or_default();
        let mut name = claims
            .name
            .or(claims.preferred_username)
            .unwrap_or_default();
        let mut role = extract_role_claim(&claims.extra, self.config.role_claim.as_deref())
            .unwrap_or_else(|| "user".to_owned());

        // Optional UserInfo enrichment when email or name is absent or UserInfo is advertised.
        if (email.is_empty() || name.is_empty())
            && !token_resp.access_token.is_empty()
            && let Some(userinfo_url) = discovery.userinfo_endpoint.as_deref()
            && let Ok(uinfo) = self
                .fetch_userinfo(userinfo_url, &token_resp.access_token)
                .await
        {
            if uinfo.sub != claims.sub {
                return Err(OidcCallbackError::consumed(
                    "OIDC userinfo subject mismatch",
                ));
            }
            if email.is_empty()
                && let Some(e) = uinfo.email
            {
                email = e;
            }
            if name.is_empty()
                && let Some(n) = uinfo.name.or(uinfo.preferred_username)
            {
                name = n;
            }
            if let Some(r) = extract_role_claim(&uinfo.extra, self.config.role_claim.as_deref()) {
                role = r;
            }
        }
        let _ = &token_resp.token_type;

        Ok(VerifiedOidcIdentity {
            subject: self.scoped_subject(&claims.sub),
            email,
            display_name: name,
            role,
            return_to: tx.return_to,
        })
    }

    async fn get_discovery(&self, force_refresh: bool) -> Result<DiscoveryDoc, String> {
        if !force_refresh
            && let Some(cached) = self.discovery.read().await.as_ref()
            && cached.fetched_at.elapsed() < DISCOVERY_TTL
        {
            return Ok(cached.doc.clone());
        }

        let url = format!("{}/.well-known/openid-configuration", self.config.issuer);
        self.ensure_url_scheme_allowed(&url)?;
        let bytes = self.http_get(&url, None).await?;
        let doc: DiscoveryDoc = serde_json::from_slice(&bytes)
            .map_err(|e| format!("parse OIDC discovery document: {e}"))?;
        let normalized_doc_issuer = doc.issuer.trim().trim_end_matches('/');
        if normalized_doc_issuer != self.config.issuer {
            return Err(format!(
                "OIDC discovery issuer mismatch: expected '{}', got '{}'",
                self.config.issuer, doc.issuer
            ));
        }
        self.ensure_url_scheme_allowed(&doc.authorization_endpoint)?;
        self.ensure_url_scheme_allowed(&doc.token_endpoint)?;
        self.ensure_url_scheme_allowed(&doc.jwks_uri)?;

        *self.discovery.write().await = Some(CachedDiscovery {
            doc: doc.clone(),
            fetched_at: Instant::now(),
        });
        Ok(doc)
    }

    async fn get_jwks(&self, jwks_uri: &str, force_refresh: bool) -> Result<Vec<JwkKey>, String> {
        if !force_refresh
            && let Some(cached) = self.jwks.read().await.as_ref()
            && cached.fetched_at.elapsed() < JWKS_TTL
        {
            return Ok(cached.keys.clone());
        }
        self.ensure_url_scheme_allowed(jwks_uri)?;
        let bytes = self.http_get(jwks_uri, None).await?;
        let doc: JwksDoc =
            serde_json::from_slice(&bytes).map_err(|e| format!("parse OIDC JWKS: {e}"))?;
        if doc.keys.is_empty() {
            return Err("OIDC JWKS contains no keys".to_owned());
        }
        *self.jwks.write().await = Some(CachedJwks {
            keys: doc.keys.clone(),
            fetched_at: Instant::now(),
        });
        Ok(doc.keys)
    }

    async fn exchange_code(
        &self,
        token_endpoint: &str,
        code: &str,
        code_verifier: &str,
    ) -> Result<TokenEndpointResponse, String> {
        self.ensure_url_scheme_allowed(token_endpoint)?;
        let body = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("grant_type", "authorization_code");
            form.append_pair("code", code);
            form.append_pair("redirect_uri", &self.config.redirect_uri);
            form.append_pair("client_id", &self.config.client_id);
            form.append_pair("code_verifier", code_verifier);
            if let Some(secret) = &self.config.client_secret {
                form.append_pair("client_secret", secret.as_str());
            }
            form.finish()
        };

        let req = Request::builder()
            .method(Method::POST)
            .uri(token_endpoint)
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
        serde_json::from_slice(&bytes).map_err(|e| format!("parse OIDC token response: {e}"))
    }

    async fn fetch_userinfo(
        &self,
        userinfo_endpoint: &str,
        access_token: &str,
    ) -> Result<UserInfoClaims, String> {
        self.ensure_url_scheme_allowed(userinfo_endpoint)?;
        let bytes = self.http_get(userinfo_endpoint, Some(access_token)).await?;
        serde_json::from_slice(&bytes).map_err(|e| format!("parse OIDC userinfo: {e}"))
    }

    async fn fetch_userinfo_status(
        &self,
        userinfo_endpoint: &str,
        access_token: &str,
    ) -> Result<(StatusCode, Bytes), String> {
        self.ensure_url_scheme_allowed(userinfo_endpoint)?;
        self.http_get_status(userinfo_endpoint, Some(access_token))
            .await
    }

    async fn verify_id_token(
        &self,
        raw_jwt: &str,
        expected_nonce: &str,
    ) -> Result<IdTokenClaims, String> {
        let parts: Vec<&str> = raw_jwt.split('.').collect();
        if parts.len() != 3 {
            return Err("malformed JWT id_token".to_owned());
        }
        let header_bytes = decode_b64url(parts[0])?;
        let payload_bytes = decode_b64url(parts[1])?;
        let sig_bytes = decode_b64url(parts[2])?;
        let signing_input = format!("{}.{}", parts[0], parts[1]);

        let header: JwtHeader =
            serde_json::from_slice(&header_bytes).map_err(|e| format!("parse JWT header: {e}"))?;
        if !matches!(header.alg.as_str(), "RS256" | "EdDSA") {
            return Err(format!("unsupported id_token alg '{}'", header.alg));
        }

        let discovery = self.get_discovery(false).await?;
        let keys = self.get_jwks(&discovery.jwks_uri, false).await?;
        if verify_jwt_with_keys(&header, signing_input.as_bytes(), &sig_bytes, &keys).is_err() {
            // Refresh JWKS once on key rotation / unknown kid.
            let refreshed = self.get_jwks(&discovery.jwks_uri, true).await?;
            verify_jwt_with_keys(&header, signing_input.as_bytes(), &sig_bytes, &refreshed)?;
        }

        let claims: IdTokenClaims =
            serde_json::from_slice(&payload_bytes).map_err(|e| format!("parse JWT claims: {e}"))?;
        let normalized_iss = claims.iss.trim().trim_end_matches('/');
        if normalized_iss != self.config.issuer {
            return Err("id_token issuer mismatch".to_owned());
        }
        if !claims.aud.contains(&self.config.client_id) {
            return Err("id_token audience mismatch".to_owned());
        }
        let now = Utc::now().timestamp();
        if claims.exp + CLOCK_SKEW_SECS <= now {
            return Err("id_token has expired".to_owned());
        }
        if claims.iat - CLOCK_SKEW_SECS > now {
            return Err("id_token iat is in the future".to_owned());
        }
        let token_nonce = claims.nonce.as_deref().unwrap_or("");
        if token_nonce.is_empty()
            || !bool::from(token_nonce.as_bytes().ct_eq(expected_nonce.as_bytes()))
        {
            return Err("id_token nonce mismatch".to_owned());
        }
        if claims.sub.trim().is_empty() {
            return Err("id_token sub is empty".to_owned());
        }
        Ok(claims)
    }

    fn ensure_url_scheme_allowed(&self, raw_url: &str) -> Result<(), String> {
        let parsed =
            Url::parse(raw_url).map_err(|e| format!("invalid OIDC URL '{raw_url}': {e}"))?;
        match parsed.scheme() {
            "https" => Ok(()),
            // Plain HTTP is only accepted for a loopback endpoint, and only when the
            // issuer itself is loopback. Otherwise a discovery document fetched over
            // loopback could point the token request or JWKS at any plaintext host.
            "http"
                if self.config.allow_insecure_http
                    && parsed.host_str().is_some_and(is_loopback_host) =>
            {
                Ok(())
            }
            _ => Err(format!("disallowed non-HTTPS OIDC endpoint '{raw_url}'")),
        }
    }

    async fn http_get(&self, url: &str, bearer: Option<&str>) -> Result<Bytes, String> {
        let (status, bytes) = self.http_get_status(url, bearer).await?;
        if status != StatusCode::OK {
            return Err(format!("GET {url} returned HTTP {}", status.as_u16()));
        }
        Ok(bytes)
    }

    async fn http_get_status(
        &self,
        url: &str,
        bearer: Option<&str>,
    ) -> Result<(StatusCode, Bytes), String> {
        let mut builder = Request::builder()
            .method(Method::GET)
            .uri(url)
            .header(header::ACCEPT, "application/json");
        if let Some(token) = bearer {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let req = builder
            .body(Full::new(Bytes::new()))
            .map_err(|e| format!("build GET request: {e}"))?;
        self.send_request(req).await
    }

    async fn send_request(&self, req: Request<Full<Bytes>>) -> Result<(StatusCode, Bytes), String> {
        let resp = tokio::time::timeout(HTTP_TIMEOUT, self.http.request(req))
            .await
            .map_err(|_| "OIDC HTTP request timed out".to_owned())?
            .map_err(|e| format!("OIDC HTTP request failed: {e}"))?;
        let status = resp.status();
        let collected = tokio::time::timeout(HTTP_TIMEOUT, resp.into_body().collect())
            .await
            .map_err(|_| "OIDC HTTP response body timed out".to_owned())?
            .map_err(|e| format!("read OIDC HTTP body: {e}"))?;
        let bytes = collected.to_bytes();
        if bytes.len() > 1024 * 1024 {
            return Err("OIDC HTTP response exceeded 1 MiB limit".to_owned());
        }
        Ok((status, bytes))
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
        if let Some(use_val) = key.key_use.as_deref()
            && use_val != "sig"
        {
            continue;
        }
        if let (Some(want_kid), Some(key_kid)) = (header.kid.as_deref(), key.kid.as_deref())
            && want_kid != key_kid
        {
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
        Err("no matching JWK found for id_token".to_owned())
    }
}

fn verify_rs256_jwk(key: &JwkKey, signing_input: &[u8], sig: &[u8]) -> Result<(), String> {
    if let Some(alg) = key.alg.as_deref()
        && alg != "RS256"
    {
        return Err("JWK alg mismatch".to_owned());
    }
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

/// Encodes unsigned big-endian RSA `(n, e)` into ASN.1 DER `RSAPublicKey` (`SEQUENCE { INTEGER n, INTEGER e }`)
/// as expected by `ring::signature::RSA_PKCS1_2048_8192_SHA256`.
/// Loopback literals an operator may run locally for testing (`localhost` is
/// resolved by the OS, so it is accepted as its own name).
fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim_matches(['[', ']']).to_ascii_lowercase();
    matches!(bare.as_str(), "localhost" | "::1" | "127.0.0.1")
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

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

fn sanitize_oidc_role(raw: &str) -> String {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "pro" | "plus" | "free" | "member" | "user" => normalized,
        _ => "user".to_owned(),
    }
}

fn extract_role_claim(
    extra: &serde_json::Map<String, serde_json::Value>,
    configured_claim: Option<&str>,
) -> Option<String> {
    let candidates = configured_claim.into_iter().chain(std::iter::once("role"));
    for key in candidates {
        if let Some(val) = extra
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(sanitize_oidc_role(val));
        }
    }
    None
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
    use super::*;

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
