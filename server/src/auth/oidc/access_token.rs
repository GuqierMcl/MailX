//! OAuth access tokens use the bound issuer's keys, never its Web login grant.
use chrono::Utc;
use serde::Deserialize;

use super::{
    CLOCK_SKEW_SECS, JwtAudience, JwtHeader, OidcAuthProvider, Secret, decode_b64url,
    verify_jwt_with_keys,
};
use crate::auth::mcp_oauth::scope_allows_tools;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TokenError {
    Invalid,
    InsufficientScope,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum TokenUse {
    Identity,
    Access,
}

#[derive(Deserialize)]
struct AccessClaims {
    iss: String,
    sub: String,
    aud: JwtAudience,
    exp: i64,
    nbf: Option<i64>,
    iat: Option<i64>,
    scope: Option<String>,
    token_use: Option<String>,
    token_type: Option<String>,
    active: Option<bool>,
}

impl AccessClaims {
    fn validate(
        self,
        issuer: &str,
        subject: &str,
        resource: &str,
        opaque: bool,
        now: i64,
    ) -> Result<i64, TokenError> {
        let latest = now.saturating_add(CLOCK_SKEW_SECS);
        if self.iss != issuer
            || self.sub != subject
            || !self.aud.contains(resource)
            || self.exp <= now
            || self.nbf.is_some_and(|t| t > latest || t >= self.exp)
            || self.iat.is_some_and(|t| t > latest || t >= self.exp)
            || self
                .token_use
                .as_deref()
                .is_some_and(|s| !matches!(s, "access" | "access_token"))
            || self
                .token_type
                .as_deref()
                .is_some_and(|s| !s.eq_ignore_ascii_case("bearer"))
            || self.active == Some(false)
        {
            return Err(TokenError::Invalid);
        }
        if opaque {
            if self.active != Some(true) || self.token_type.is_none() {
                return Err(TokenError::Invalid);
            }
        } else if self.iat.is_none() {
            return Err(TokenError::Invalid);
        }
        if !self.scope.as_deref().is_some_and(scope_allows_tools) {
            return Err(TokenError::InsufficientScope);
        }
        Ok(self.exp)
    }
}

impl OidcAuthProvider {
    pub(super) async fn signed_payload(
        &self,
        jwt: &str,
        purpose: TokenUse,
    ) -> Result<Vec<u8>, TokenError> {
        let (input, signature) = jwt.rsplit_once('.').ok_or(TokenError::Invalid)?;
        let (header, claims) = input.split_once('.').ok_or(TokenError::Invalid)?;
        let decode = |s| decode_b64url(s).map_err(|_| TokenError::Invalid);
        let header: JwtHeader =
            serde_json::from_slice(&decode(header)?).map_err(|_| TokenError::Invalid)?;
        // RFC 9068 section 4 prevents accepting an ID token at a resource server.
        let access = header.typ.as_deref().is_some_and(|kind| {
            kind.eq_ignore_ascii_case("at+jwt") || kind.eq_ignore_ascii_case("application/at+jwt")
        });
        if access != (purpose == TokenUse::Access)
            || header.crit.is_some()
            || !matches!(header.alg.as_str(), "RS256" | "EdDSA")
        {
            return Err(TokenError::Invalid);
        }
        let signature = decode(signature)?;
        let payload = decode(claims)?;
        let discovery = self
            .get_discovery()
            .await
            .map_err(|_| TokenError::Unavailable)?;
        let keys = self
            .get_jwks(&discovery.jwks_uri, false)
            .await
            .map_err(|_| TokenError::Unavailable)?;
        if verify_jwt_with_keys(&header, input.as_bytes(), &signature, &keys).is_err() {
            let refreshed = self
                .get_jwks(&discovery.jwks_uri, true)
                .await
                .map_err(|_| TokenError::Unavailable)?;
            verify_jwt_with_keys(&header, input.as_bytes(), &signature, &refreshed)
                .map_err(|_| TokenError::Invalid)?;
        }
        Ok(payload)
    }

    pub(crate) async fn verify_access(
        &self,
        bearer: &str,
        subject: &str,
        resource: &str,
        introspection: Option<(&str, &Secret)>,
    ) -> Result<i64, TokenError> {
        let opaque = !is_jwt(bearer);
        let claims: AccessClaims = if opaque {
            let (client_id, secret) = introspection.ok_or(TokenError::Invalid)?;
            let doc = self
                .get_discovery()
                .await
                .map_err(|_| TokenError::Unavailable)?;
            let endpoint = doc
                .introspection_endpoint
                .as_deref()
                .ok_or(TokenError::Unavailable)?;
            let bytes = self
                .post_form(
                    endpoint,
                    client_id,
                    Some(secret),
                    doc.introspection_endpoint_auth_methods_supported.as_deref(),
                    &[("token", bearer), ("token_type_hint", "access_token")],
                )
                .await
                .map_err(|_| TokenError::Unavailable)?;
            let reply: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| TokenError::Unavailable)?;
            if reply["active"] != true {
                return Err(TokenError::Invalid);
            }
            serde_json::from_value(reply).map_err(|_| TokenError::Invalid)?
        } else {
            let payload = self.signed_payload(bearer, TokenUse::Access).await?;
            serde_json::from_slice(&payload).map_err(|_| TokenError::Invalid)?
        };
        claims.validate(
            self.issuer(),
            subject,
            resource,
            opaque,
            Utc::now().timestamp(),
        )
    }
}

/// Recognizable JOSE headers always take the signature path. Opaque
/// credentials can also have multiple parts or arbitrary binary prefixes.
pub(crate) fn is_jwt(bearer: &str) -> bool {
    let Some((header, rest)) = bearer.split_once('.') else {
        return false;
    };
    rest.contains('.')
        && decode_b64url(header).is_ok_and(|bytes| {
            serde_json::from_slice::<serde_json::Value>(&bytes)
                .is_ok_and(|object| object.get("alg").is_some())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_and_introspected_access_tolerate_clock_skew_only_before_expiry() {
        let now = 1_800_000_000;
        for opaque in [false, true] {
            let validate = |iat, nbf, exp| {
                AccessClaims {
                    iss: "issuer".into(),
                    sub: "owner".into(),
                    aud: JwtAudience::Single("resource".into()),
                    exp,
                    iat,
                    nbf,
                    scope: Some("mcp:tools".into()),
                    token_use: None,
                    token_type: Some("Bearer".into()),
                    active: Some(true),
                }
                .validate("issuer", "owner", "resource", opaque, now)
            };
            let exp = now + 300;
            for offset in [1, 59, 60] {
                assert_eq!(
                    validate(Some(now + offset), Some(now + offset), exp),
                    Ok(exp)
                );
            }
            for (issued, starts, ends) in [
                (61, 0, 300),
                (0, 61, 300),
                (-1, -1, 0),
                (1, 0, 1),
                (0, 1, 1),
            ] {
                assert_eq!(
                    validate(Some(now + issued), Some(now + starts), now + ends),
                    Err(TokenError::Invalid)
                );
            }
            assert_eq!(validate(None, None, exp).is_ok(), opaque);
        }
    }
}
