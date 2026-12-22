//! Built-in OAuth 2.1 authorization server persistence and token engine for Remote MCP (`/mcp`).
//!
//! Supports:
//! - RFC 7591 Dynamic Client Registration (DCR) for zero-config MCP clients.
//! - User self-service confidential OAuth client creation, listing, and revocation.
//! - Single-use authorization codes with PKCE S256 (mandatory for public and
//!   dynamic clients; enforced when supplied for confidential clients).
//! - Rotating refresh tokens with replay detection (revoking the entire token family).
//! - Isolated per-user tenant execution backed by `users` status enforcement.

use std::collections::HashSet;

use base64::Engine as _;
use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::json;
use subtle::ConstantTimeEq;
use url::Url;
use uuid::Uuid;

use super::oidc::pkce_s256_challenge;
use super::{
    AuthError, AuthStore, auth_activity_write_due, random_url_token, record_audit_tx, sha256_hex,
};

pub const MCP_OAUTH_ACCESS_TOKEN_PREFIX: &str = "mxoat_";
const MCP_OAUTH_CLIENT_ID_PREFIX: &str = "mxoc_";
const MCP_OAUTH_CLIENT_SECRET_PREFIX: &str = "mxos_";
const MCP_OAUTH_REFRESH_TOKEN_PREFIX: &str = "mxort_";

const MCP_OAUTH_CODE_TTL_SECS: i64 = 300;
const MCP_OAUTH_ACCESS_TOKEN_TTL_SECS: i64 = 3600;
const MCP_OAUTH_REFRESH_TOKEN_TTL_SECS: i64 = 30 * 86_400;
/// Expired/revoked token rows are pruned once they are older than this.
const MCP_OAUTH_TOKEN_RETENTION_SECS: i64 = 14 * 86_400;
const DCR_STALE_CLIENT_TTL_SECS: i64 = 7 * 86_400;
const MAX_ACTIVE_DCR_CLIENTS: i64 = 500;
const MAX_USER_MANUAL_CLIENTS: i64 = 50;
const MAX_REDIRECT_URIS_PER_CLIENT: usize = 8;

pub const DEFAULT_MCP_OAUTH_SCOPES: &str = "mcp:tools offline_access";
pub const ADVERTISED_MCP_OAUTH_SCOPES: &[&str] = &["mcp:tools", "offline_access"];
pub const MCP_TOOLS_SCOPE: &str = "mcp:tools";
pub const OFFLINE_ACCESS_SCOPE: &str = "offline_access";
const ACCEPTED_MCP_OAUTH_SCOPES: &[&str] = &[
    "mcp:tools",
    "offline_access",
    "mcp",
    "openid",
    "profile",
    "email",
];

#[derive(Clone, Debug)]
pub struct McpOAuthClientRecord {
    pub client_id: String,
    pub client_secret_hash: Option<String>,
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub token_endpoint_auth_method: String,
    pub registration_source: String,
    pub owner_user_id: Option<String>,
}

impl McpOAuthClientRecord {
    pub fn is_public(&self) -> bool {
        self.token_endpoint_auth_method == "none" || self.client_secret_hash.is_none()
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthClientSummary {
    pub client_id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub token_endpoint_auth_method: String,
    pub registration_source: String,
    pub client_secret_prefix: Option<String>,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub active_token_count: u32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedMcpOAuthClient {
    pub client_id: String,
    pub client_secret: String,
    pub item: McpOAuthClientSummary,
}

#[derive(Clone, Debug, Serialize)]
pub struct DcrClientRegistration {
    pub client_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    pub client_id_issued_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret_expires_at: Option<i64>,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    pub grant_types: Vec<String>,
    pub response_types: Vec<String>,
    pub token_endpoint_auth_method: String,
}

#[derive(Clone, Debug)]
pub struct IssuedOAuthTokenResponse {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: i64,
    pub scope: String,
    pub user_id: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum OAuthTokenError {
    InvalidClient,
    InvalidGrant,
    InvalidRequest(String),
    InvalidScope,
    AccountDisabled,
    Internal(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum VerifyMcpOAuthTokenOutcome {
    Valid {
        token_id: String,
        user_id: String,
        scope: String,
    },
    Invalid,
    AccountDisabled,
}

pub fn validate_pkce_verifier(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (43..=128).contains(&bytes.len())
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

pub fn normalize_mcp_oauth_scopes(raw: Option<&str>) -> Result<String, String> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(DEFAULT_MCP_OAUTH_SCOPES.to_owned());
    };
    if trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
        return Err("scope exceeds limit or contains invalid characters".to_owned());
    }
    let mut seen = HashSet::new();
    let mut normalized = Vec::new();
    for token in trimmed.split_whitespace() {
        if !ACCEPTED_MCP_OAUTH_SCOPES.contains(&token) {
            return Err(format!("unsupported scope '{token}'"));
        }
        if seen.insert(token) {
            normalized.push(token);
        }
    }
    if normalized.is_empty() {
        return Ok(DEFAULT_MCP_OAUTH_SCOPES.to_owned());
    }
    Ok(normalized.join(" "))
}

pub fn validate_oauth_redirect_uri(
    raw: &str,
    allowed_hosts: Option<&[String]>,
) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
        return Err("redirect_uri must be 1..=512 valid characters".to_owned());
    }
    if trimmed.contains('*') {
        return Err("redirect_uri must not contain wildcards".to_owned());
    }
    let parsed = Url::parse(trimmed).map_err(|_| "redirect_uri is not a valid URL".to_owned())?;
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
        return Err("redirect_uri must not contain userinfo or URL fragments".to_owned());
    }
    let Some(host) = parsed.host_str() else {
        return Err("redirect_uri must include a host".to_owned());
    };
    let lower_host = host.to_ascii_lowercase();
    match parsed.scheme() {
        "https" => {}
        "http" => {
            if !matches!(
                lower_host.as_str(),
                "127.0.0.1" | "localhost" | "[::1]" | "::1"
            ) {
                return Err("http redirect_uri is restricted to loopback hosts".to_owned());
            }
        }
        _ => return Err("redirect_uri must use https:// or loopback http://".to_owned()),
    }
    if let Some(hosts) = allowed_hosts
        && !hosts
            .iter()
            .any(|allowed| allowed == lower_host.trim_matches(['[', ']']).trim_end_matches('.'))
    {
        return Err(format!(
            "redirect_uri host '{lower_host}' is not allowed for dynamic registration"
        ));
    }
    Ok(trimmed.to_owned())
}

pub fn decode_form_component(raw: &str) -> String {
    let spaces = raw.replace('+', " ");
    percent_encoding::percent_decode_str(&spaces)
        .decode_utf8()
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_else(|_| raw.to_owned())
}

pub fn parse_basic_client_credentials(auth_header: &str) -> Option<(String, String)> {
    let (scheme, encoded) = auth_header.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let decoded = String::from_utf8(raw).ok()?;
    let (id_part, secret_part) = decoded.split_once(':')?;
    let client_id = decode_form_component(id_part);
    let client_secret = decode_form_component(secret_part);
    if client_id.trim().is_empty() {
        return None;
    }
    Some((client_id, client_secret))
}

fn validate_redirect_uri_list(
    raw_uris: &[String],
    allowed_hosts: Option<&[String]>,
) -> Result<Vec<String>, String> {
    if raw_uris.is_empty() || raw_uris.len() > MAX_REDIRECT_URIS_PER_CLIENT {
        return Err(format!(
            "redirect_uris must include between 1 and {MAX_REDIRECT_URIS_PER_CLIENT} URIs"
        ));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(raw_uris.len());
    for raw in raw_uris {
        let valid = validate_oauth_redirect_uri(raw, allowed_hosts)?;
        if seen.insert(valid.clone()) {
            out.push(valid);
        }
    }
    Ok(out)
}

fn normalize_client_name(raw: Option<&str>, fallback: &str) -> Result<String, String> {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return Ok(fallback.to_owned());
    }
    if trimmed.len() > 80 || trimmed.chars().any(char::is_control) {
        return Err("client name must be 1..=80 characters without control chars".to_owned());
    }
    Ok(trimmed.to_owned())
}

fn constant_time_str_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

impl AuthStore {
    pub fn register_dcr_oauth_client(
        &self,
        client_name: Option<&str>,
        redirect_uris: &[String],
        requested_auth_method: Option<&str>,
        allowed_hosts: &[String],
    ) -> Result<DcrClientRegistration, AuthError> {
        let valid_uris = validate_redirect_uri_list(redirect_uris, Some(allowed_hosts))
            .map_err(AuthError::Validation)?;
        let clean_name =
            normalize_client_name(client_name, "MCP Client").map_err(AuthError::Validation)?;

        let auth_method = match requested_auth_method
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None | Some("none") => "none".to_owned(),
            Some("client_secret_basic") => "client_secret_basic".to_owned(),
            Some("client_secret_post") => "client_secret_post".to_owned(),
            Some(other) => {
                return Err(AuthError::Validation(format!(
                    "unsupported token_endpoint_auth_method '{other}'"
                )));
            }
        };

        let random_id = random_url_token(18).map_err(AuthError::Internal)?;
        let client_id = format!("{MCP_OAUTH_CLIENT_ID_PREFIX}{random_id}");
        let (raw_secret, secret_hash, secret_prefix) = if auth_method == "none" {
            (None, None, None)
        } else {
            let secret = format!(
                "{MCP_OAUTH_CLIENT_SECRET_PREFIX}{}",
                random_url_token(32).map_err(AuthError::Internal)?
            );
            let hash = sha256_hex(&secret);
            let prefix = secret.chars().take(12).collect::<String>();
            (Some(secret), Some(hash), Some(prefix))
        };

        let grant_types = vec!["authorization_code".to_owned(), "refresh_token".to_owned()];
        let response_types = vec!["code".to_owned()];
        let redirects_json =
            serde_json::to_string(&valid_uris).map_err(|e| AuthError::Internal(e.to_string()))?;
        let grants_json =
            serde_json::to_string(&grant_types).map_err(|e| AuthError::Internal(e.to_string()))?;

        let now = Utc::now().timestamp();
        let stale_before = now - DCR_STALE_CLIENT_TTL_SECS;

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| AuthError::Internal(e.to_string()))?;

        // Sweep stale idle DCR clients that hold no unexpired access/refresh tokens.
        tx.execute(
            "DELETE FROM mcp_oauth_clients
             WHERE registration_source = 'dcr'
               AND revoked_at IS NULL
               AND COALESCE(last_used_at, created_at) < ?1
               AND NOT EXISTS (
                 SELECT 1 FROM mcp_oauth_access_tokens a
                 WHERE a.client_id = mcp_oauth_clients.client_id
                   AND a.revoked_at IS NULL AND a.expires_at > ?2
               )
               AND NOT EXISTS (
                 SELECT 1 FROM mcp_oauth_refresh_tokens r
                 WHERE r.client_id = mcp_oauth_clients.client_id
                   AND r.revoked_at IS NULL AND r.consumed_at IS NULL AND r.expires_at > ?2
               )",
            params![stale_before, now],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;

        let dcr_count: i64 = tx
            .query_row(
                "SELECT COUNT(1) FROM mcp_oauth_clients
                 WHERE registration_source = 'dcr' AND revoked_at IS NULL",
                [],
                |r| r.get(0),
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        if dcr_count >= MAX_ACTIVE_DCR_CLIENTS {
            return Err(AuthError::RateLimited {
                retry_after_secs: 600,
            });
        }

        tx.execute(
            "INSERT INTO mcp_oauth_clients (
                client_id, client_secret_hash, client_secret_prefix, name,
                redirect_uris_json, grant_types_json, token_endpoint_auth_method,
                registration_source, owner_user_id, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'dcr', NULL, ?8)",
            params![
                client_id,
                secret_hash,
                secret_prefix,
                clean_name,
                redirects_json,
                grants_json,
                auth_method,
                now
            ],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;

        record_audit_tx(
            &tx,
            None,
            "mcp_oauth_dcr_register",
            &json!({ "clientId": client_id, "authMethod": auth_method }).to_string(),
        )?;
        tx.commit()
            .map_err(|e| AuthError::Internal(e.to_string()))?;

        Ok(DcrClientRegistration {
            client_id,
            client_secret_expires_at: raw_secret.as_ref().map(|_| 0),
            client_secret: raw_secret,
            client_id_issued_at: now,
            client_name: clean_name,
            redirect_uris: valid_uris,
            grant_types,
            response_types,
            token_endpoint_auth_method: auth_method,
        })
    }

    pub fn create_user_mcp_oauth_client(
        &self,
        user_id: &str,
        name: &str,
        redirect_uris: &[String],
    ) -> Result<CreatedMcpOAuthClient, AuthError> {
        let clean_name = name.trim();
        if clean_name.is_empty()
            || clean_name.len() > 80
            || clean_name.chars().any(char::is_control)
        {
            return Err(AuthError::Validation(
                "client name must be 1..=80 characters".to_owned(),
            ));
        }
        let valid_uris =
            validate_redirect_uri_list(redirect_uris, None).map_err(AuthError::Validation)?;

        let client_id = format!(
            "{MCP_OAUTH_CLIENT_ID_PREFIX}{}",
            random_url_token(18).map_err(AuthError::Internal)?
        );
        let client_secret = format!(
            "{MCP_OAUTH_CLIENT_SECRET_PREFIX}{}",
            random_url_token(32).map_err(AuthError::Internal)?
        );
        let secret_hash = sha256_hex(&client_secret);
        let secret_prefix = client_secret.chars().take(12).collect::<String>();
        let grant_types = ["authorization_code", "refresh_token"];
        let redirects_json =
            serde_json::to_string(&valid_uris).map_err(|e| AuthError::Internal(e.to_string()))?;
        let grants_json =
            serde_json::to_string(&grant_types).map_err(|e| AuthError::Internal(e.to_string()))?;
        let now = Utc::now().timestamp();

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| AuthError::Internal(e.to_string()))?;

        let existing_count: i64 = tx
            .query_row(
                "SELECT COUNT(1) FROM mcp_oauth_clients
                 WHERE owner_user_id = ?1 AND registration_source = 'manual' AND revoked_at IS NULL",
                params![user_id],
                |r| r.get(0),
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        if existing_count >= MAX_USER_MANUAL_CLIENTS {
            return Err(AuthError::Validation(format!(
                "you can have at most {MAX_USER_MANUAL_CLIENTS} active OAuth clients; revoke unused ones first"
            )));
        }

        tx.execute(
            "INSERT INTO mcp_oauth_clients (
                client_id, client_secret_hash, client_secret_prefix, name,
                redirect_uris_json, grant_types_json, token_endpoint_auth_method,
                registration_source, owner_user_id, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'client_secret_post', 'manual', ?7, ?8)",
            params![
                client_id,
                secret_hash,
                secret_prefix,
                clean_name,
                redirects_json,
                grants_json,
                user_id,
                now
            ],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;

        record_audit_tx(
            &tx,
            Some(user_id),
            "mcp_oauth_client_create",
            &json!({ "clientId": client_id, "name": clean_name }).to_string(),
        )?;
        tx.commit()
            .map_err(|e| AuthError::Internal(e.to_string()))?;

        Ok(CreatedMcpOAuthClient {
            client_id: client_id.clone(),
            client_secret,
            item: McpOAuthClientSummary {
                client_id,
                name: clean_name.to_owned(),
                redirect_uris: valid_uris,
                token_endpoint_auth_method: "client_secret_post".to_owned(),
                registration_source: "manual".to_owned(),
                client_secret_prefix: Some(secret_prefix),
                created_at: now,
                last_used_at: None,
                active_token_count: 0,
            },
        })
    }

    pub fn list_user_mcp_oauth_clients(
        &self,
        user_id: &str,
    ) -> Result<Vec<McpOAuthClientSummary>, AuthError> {
        let now = Utc::now().timestamp();
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT
                    c.client_id,
                    c.name,
                    c.redirect_uris_json,
                    c.token_endpoint_auth_method,
                    c.registration_source,
                    c.client_secret_prefix,
                    c.created_at,
                    c.last_used_at,
                    (
                        (SELECT COUNT(1) FROM mcp_oauth_access_tokens a
                         WHERE a.client_id = c.client_id AND a.user_id = ?1
                           AND a.revoked_at IS NULL AND a.expires_at > ?2)
                        +
                        (SELECT COUNT(1) FROM mcp_oauth_refresh_tokens r
                         WHERE r.client_id = c.client_id AND r.user_id = ?1
                           AND r.revoked_at IS NULL AND r.consumed_at IS NULL AND r.expires_at > ?2)
                    ) AS active_count
                 FROM mcp_oauth_clients c
                 WHERE c.revoked_at IS NULL
                   AND (
                     c.owner_user_id = ?1
                     OR EXISTS (
                       SELECT 1 FROM mcp_oauth_access_tokens a
                       WHERE a.client_id = c.client_id AND a.user_id = ?1
                         AND a.revoked_at IS NULL AND a.expires_at > ?2
                     )
                     OR EXISTS (
                       SELECT 1 FROM mcp_oauth_refresh_tokens r
                       WHERE r.client_id = c.client_id AND r.user_id = ?1
                         AND r.revoked_at IS NULL AND r.consumed_at IS NULL AND r.expires_at > ?2
                     )
                   )
                 ORDER BY c.created_at DESC",
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        let rows = stmt
            .query_map(params![user_id, now], |r| {
                let redirects_raw: String = r.get(2)?;
                let redirect_uris: Vec<String> =
                    serde_json::from_str(&redirects_raw).unwrap_or_default();
                let active_count: i64 = r.get(8)?;
                Ok(McpOAuthClientSummary {
                    client_id: r.get(0)?,
                    name: r.get(1)?,
                    redirect_uris,
                    token_endpoint_auth_method: r.get(3)?,
                    registration_source: r.get(4)?,
                    client_secret_prefix: r.get(5)?,
                    created_at: r.get(6)?,
                    last_used_at: r.get(7)?,
                    active_token_count: u32::try_from(active_count.max(0)).unwrap_or(0),
                })
            })
            .map_err(|e| AuthError::Internal(e.to_string()))?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| AuthError::Internal(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn revoke_user_mcp_oauth_client(
        &self,
        user_id: &str,
        client_id: &str,
    ) -> Result<bool, AuthError> {
        let now = Utc::now().timestamp();
        let clean_cid = client_id.trim();
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| AuthError::Internal(e.to_string()))?;

        let owner: Option<(Option<String>, String)> = tx
            .query_row(
                "SELECT owner_user_id, registration_source FROM mcp_oauth_clients
                 WHERE client_id = ?1 AND revoked_at IS NULL",
                params![clean_cid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        let Some((owner_user_id, source)) = owner else {
            return Ok(false);
        };

        let mut changed = false;
        if owner_user_id.as_deref() == Some(user_id) {
            let n = tx
                .execute(
                    "UPDATE mcp_oauth_clients SET revoked_at = ?1
                     WHERE client_id = ?2 AND owner_user_id = ?3 AND revoked_at IS NULL",
                    params![now, clean_cid, user_id],
                )
                .map_err(|e| AuthError::Internal(e.to_string()))?;
            changed |= n > 0;
        } else if source != "dcr" {
            return Ok(false);
        }

        let access_revoked = tx
            .execute(
                "UPDATE mcp_oauth_access_tokens SET revoked_at = ?1
                 WHERE client_id = ?2 AND user_id = ?3 AND revoked_at IS NULL",
                params![now, clean_cid, user_id],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        let refresh_revoked = tx
            .execute(
                "UPDATE mcp_oauth_refresh_tokens SET revoked_at = ?1
                 WHERE client_id = ?2 AND user_id = ?3 AND revoked_at IS NULL",
                params![now, clean_cid, user_id],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        let code_consumed = tx
            .execute(
                "UPDATE mcp_oauth_codes SET consumed_at = ?1
                 WHERE client_id = ?2 AND user_id = ?3 AND consumed_at IS NULL",
                params![now, clean_cid, user_id],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;

        changed |= access_revoked > 0 || refresh_revoked > 0 || code_consumed > 0;
        if changed {
            record_audit_tx(
                &tx,
                Some(user_id),
                "mcp_oauth_client_revoke",
                &json!({ "clientId": clean_cid, "source": source }).to_string(),
            )?;
        }
        tx.commit()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        Ok(changed)
    }

    pub fn get_active_mcp_oauth_client(
        &self,
        client_id: &str,
    ) -> Result<Option<McpOAuthClientRecord>, AuthError> {
        let conn = self.lock_conn()?;
        load_active_client_conn(&conn, client_id.trim())
            .map_err(|e| AuthError::Internal(e.to_string()))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_mcp_oauth_code(
        &self,
        client_id: &str,
        user_id: &str,
        redirect_uri: &str,
        scope: &str,
        code_challenge: Option<&str>,
        code_challenge_method: Option<&str>,
        resource: Option<&str>,
    ) -> Result<String, AuthError> {
        let raw_code = random_url_token(32).map_err(AuthError::Internal)?;
        let code_hash = sha256_hex(&raw_code);
        let now = Utc::now().timestamp();
        let expires_at = now + MCP_OAUTH_CODE_TTL_SECS;

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        tx.execute(
            "DELETE FROM mcp_oauth_codes WHERE expires_at < ?1",
            params![now - 3600],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;
        tx.execute(
            "INSERT INTO mcp_oauth_codes (
                code_hash, client_id, user_id, redirect_uri, scope,
                code_challenge, code_challenge_method, resource, expires_at, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                code_hash,
                client_id,
                user_id,
                redirect_uri,
                scope,
                code_challenge,
                code_challenge_method,
                resource,
                expires_at,
                now
            ],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;
        record_audit_tx(
            &tx,
            Some(user_id),
            "mcp_oauth_code_issued",
            &json!({ "clientId": client_id, "scope": scope }).to_string(),
        )?;
        tx.commit()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        Ok(raw_code)
    }

    pub fn authenticate_mcp_oauth_client(
        &self,
        client_id: &str,
        client_secret: Option<&str>,
    ) -> Result<McpOAuthClientRecord, OAuthTokenError> {
        let trimmed_id = client_id.trim();
        if trimmed_id.is_empty() {
            return Err(OAuthTokenError::InvalidClient);
        }
        let client = self
            .get_active_mcp_oauth_client(trimmed_id)
            .map_err(|e| OAuthTokenError::Internal(e.message()))?
            .ok_or(OAuthTokenError::InvalidClient)?;

        let supplied_secret = client_secret.filter(|s| !s.is_empty());
        match &client.client_secret_hash {
            Some(expected_hash) => {
                let Some(secret) = supplied_secret else {
                    return Err(OAuthTokenError::InvalidClient);
                };
                let supplied_hash = sha256_hex(secret);
                if !constant_time_str_eq(expected_hash, &supplied_hash) {
                    return Err(OAuthTokenError::InvalidClient);
                }
            }
            None => {
                if supplied_secret.is_some() {
                    return Err(OAuthTokenError::InvalidClient);
                }
            }
        }
        Ok(client)
    }

    pub fn consume_mcp_oauth_code_with_resource(
        &self,
        raw_code: &str,
        client_id: &str,
        redirect_uri: &str,
        code_verifier: Option<&str>,
        requested_resource: Option<&str>,
    ) -> Result<IssuedOAuthTokenResponse, OAuthTokenError> {
        let code_hash = sha256_hex(raw_code.trim());
        let now = Utc::now().timestamp();

        let mut conn = self
            .lock_conn()
            .map_err(|e| OAuthTokenError::Internal(e.message()))?;
        let tx = conn
            .transaction()
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;

        #[allow(clippy::type_complexity)]
        let code_row: Option<(
            String,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            i64,
            Option<i64>,
        )> = tx
            .query_row(
                "SELECT client_id, user_id, redirect_uri, scope, code_challenge, code_challenge_method, resource, expires_at, consumed_at
                 FROM mcp_oauth_codes
                 WHERE code_hash = ?1",
                params![code_hash],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;

        let Some((
            stored_cid,
            user_id,
            stored_redirect,
            scope,
            code_challenge,
            _challenge_method,
            stored_resource,
            expires_at,
            consumed_at,
        )) = code_row
        else {
            return Err(OAuthTokenError::InvalidGrant);
        };

        if consumed_at.is_some()
            || expires_at <= now
            || stored_cid != client_id
            || stored_redirect != redirect_uri
        {
            return Err(OAuthTokenError::InvalidGrant);
        }
        if let (Some(bound_res), Some(req_res)) = (stored_resource.as_deref(), requested_resource)
            && bound_res.trim_end_matches('/') != req_res.trim().trim_end_matches('/')
        {
            return Err(OAuthTokenError::InvalidGrant);
        }

        if let Some(expected_challenge) = code_challenge {
            let Some(verifier) = code_verifier.map(str::trim).filter(|v| !v.is_empty()) else {
                return Err(OAuthTokenError::InvalidGrant);
            };
            if !validate_pkce_verifier(verifier)
                || !constant_time_str_eq(&pkce_s256_challenge(verifier), &expected_challenge)
            {
                return Err(OAuthTokenError::InvalidGrant);
            }
        }

        let updated = tx
            .execute(
                "UPDATE mcp_oauth_codes SET consumed_at = ?1
                 WHERE code_hash = ?2 AND consumed_at IS NULL AND expires_at > ?1",
                params![now, code_hash],
            )
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
        if updated != 1 {
            return Err(OAuthTokenError::InvalidGrant);
        }

        ensure_client_and_user_active_tx(&tx, client_id, &user_id)?;

        let family_id = Uuid::new_v4().hyphenated().to_string();
        let issued = issue_oauth_tokens_tx(&tx, &family_id, client_id, &user_id, &scope, now)?;
        record_audit_tx(
            &tx,
            Some(&user_id),
            "mcp_oauth_token_issued",
            &json!({ "clientId": client_id, "grant": "authorization_code" }).to_string(),
        )
        .map_err(|e| OAuthTokenError::Internal(e.message()))?;
        tx.commit()
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;

        Ok(issued)
    }

    pub fn exchange_mcp_oauth_refresh_token(
        &self,
        raw_refresh_token: &str,
        client_id: &str,
        requested_scope: Option<&str>,
    ) -> Result<IssuedOAuthTokenResponse, OAuthTokenError> {
        let token_hash = sha256_hex(raw_refresh_token.trim());
        let now = Utc::now().timestamp();

        let mut conn = self
            .lock_conn()
            .map_err(|e| OAuthTokenError::Internal(e.message()))?;
        let tx = conn
            .transaction()
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;

        #[allow(clippy::type_complexity)]
        let row: Option<(String, String, String, String, String, i64, Option<i64>, Option<i64>)> =
            tx.query_row(
                "SELECT id, family_id, client_id, user_id, scope, expires_at, consumed_at, revoked_at
                 FROM mcp_oauth_refresh_tokens
                 WHERE token_hash = ?1",
                params![token_hash],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;

        let Some((
            refresh_id,
            family_id,
            stored_cid,
            user_id,
            granted_scope,
            expires_at,
            consumed_at,
            revoked_at,
        )) = row
        else {
            return Err(OAuthTokenError::InvalidGrant);
        };

        if revoked_at.is_some() {
            // Already revoked (either by an earlier replay cascade or explicit revocation):
            // reject without write churn or duplicate/spurious replay audit events.
            return Err(OAuthTokenError::InvalidGrant);
        }

        if consumed_at.is_some() {
            // Refresh token replay / reuse detected: revoke entire family and commit immediately.
            let revoked_refresh = tx
                .execute(
                    "UPDATE mcp_oauth_refresh_tokens SET revoked_at = ?1
                     WHERE family_id = ?2 AND revoked_at IS NULL",
                    params![now, family_id],
                )
                .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
            let revoked_access = tx
                .execute(
                    "UPDATE mcp_oauth_access_tokens SET revoked_at = ?1
                     WHERE family_id = ?2 AND revoked_at IS NULL",
                    params![now, family_id],
                )
                .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
            if revoked_refresh > 0 || revoked_access > 0 {
                let _ = record_audit_tx(
                    &tx,
                    Some(&user_id),
                    "mcp_oauth_refresh_replay_revoked",
                    &json!({ "clientId": stored_cid, "familyId": family_id }).to_string(),
                );
            }
            tx.commit()
                .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
            return Err(OAuthTokenError::InvalidGrant);
        }

        if expires_at <= now || stored_cid != client_id {
            return Err(OAuthTokenError::InvalidGrant);
        }

        let effective_scope = narrow_refresh_scope(&granted_scope, requested_scope)?;
        ensure_client_and_user_active_tx(&tx, client_id, &user_id)?;

        let rotated = tx
            .execute(
                "UPDATE mcp_oauth_refresh_tokens SET consumed_at = ?1
                 WHERE id = ?2 AND consumed_at IS NULL AND revoked_at IS NULL AND expires_at > ?1",
                params![now, refresh_id],
            )
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
        if rotated != 1 {
            return Err(OAuthTokenError::InvalidGrant);
        }

        let issued =
            issue_oauth_tokens_tx(&tx, &family_id, client_id, &user_id, &effective_scope, now)?;
        record_audit_tx(
            &tx,
            Some(&user_id),
            "mcp_oauth_token_refreshed",
            &json!({ "clientId": client_id, "familyId": family_id }).to_string(),
        )
        .map_err(|e| OAuthTokenError::Internal(e.message()))?;
        tx.commit()
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;

        Ok(issued)
    }

    pub fn verify_mcp_oauth_access_token(
        &self,
        raw_bearer: &str,
    ) -> Result<VerifyMcpOAuthTokenOutcome, AuthError> {
        struct VerifiedTokenRow {
            token_id: String,
            user_id: String,
            client_id: String,
            scope: String,
            token_revoked: Option<i64>,
            client_revoked: Option<i64>,
            user_status: String,
            token_last_used_at: Option<i64>,
            client_last_used_at: Option<i64>,
        }

        let trimmed = raw_bearer.trim();
        if !trimmed.starts_with(MCP_OAUTH_ACCESS_TOKEN_PREFIX) {
            return Ok(VerifyMcpOAuthTokenOutcome::Invalid);
        }
        let token_hash = sha256_hex(trimmed);
        let now = Utc::now().timestamp();
        let conn = self.lock_conn()?;
        let row: Option<VerifiedTokenRow> = conn
            .query_row(
                "SELECT a.id, a.user_id, a.client_id, a.scope, a.revoked_at, c.revoked_at, u.status,
                        a.last_used_at, c.last_used_at
                 FROM mcp_oauth_access_tokens a
                 JOIN mcp_oauth_clients c ON c.client_id = a.client_id
                 JOIN users u ON u.id = a.user_id
                 WHERE a.token_hash = ?1 AND a.expires_at > ?2",
                params![token_hash, now],
                |r| {
                    Ok(VerifiedTokenRow {
                        token_id: r.get(0)?,
                        user_id: r.get(1)?,
                        client_id: r.get(2)?,
                        scope: r.get(3)?,
                        token_revoked: r.get(4)?,
                        client_revoked: r.get(5)?,
                        user_status: r.get(6)?,
                        token_last_used_at: r.get(7)?,
                        client_last_used_at: r.get(8)?,
                    })
                },
            )
            .optional()
            .map_err(|e| AuthError::Internal(e.to_string()))?;

        let Some(row) = row else {
            return Ok(VerifyMcpOAuthTokenOutcome::Invalid);
        };
        if row.token_revoked.is_some() || row.client_revoked.is_some() {
            return Ok(VerifyMcpOAuthTokenOutcome::Invalid);
        }
        if row.user_status != "active" {
            return Ok(VerifyMcpOAuthTokenOutcome::AccountDisabled);
        }

        if auth_activity_write_due(now, row.token_last_used_at) {
            let _ = conn.execute(
                "UPDATE mcp_oauth_access_tokens SET last_used_at = ?1 WHERE id = ?2",
                params![now, row.token_id],
            );
        }
        if auth_activity_write_due(now, row.client_last_used_at) {
            let _ = conn.execute(
                "UPDATE mcp_oauth_clients SET last_used_at = ?1 WHERE client_id = ?2",
                params![now, row.client_id],
            );
        }
        Ok(VerifyMcpOAuthTokenOutcome::Valid {
            token_id: row.token_id,
            user_id: row.user_id,
            scope: row.scope,
        })
    }

    pub fn revoke_mcp_oauth_token(
        &self,
        raw_token: &str,
        client_id: &str,
    ) -> Result<(), AuthError> {
        let trimmed = raw_token.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let token_hash = sha256_hex(trimmed);
        let now = Utc::now().timestamp();
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| AuthError::Internal(e.to_string()))?;

        tx.execute(
            "UPDATE mcp_oauth_access_tokens SET revoked_at = ?1
             WHERE token_hash = ?2 AND client_id = ?3 AND revoked_at IS NULL",
            params![now, token_hash, client_id],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;

        // RFC 7009: revoking one token of a grant revokes the grant. Access tokens
        // and refresh tokens have distinct prefixes and hashes, so the family must
        // be looked up in both tables; looking only at refresh tokens made the
        // cascade dead for every access-token revocation.
        let refresh_family: Option<String> = tx
            .query_row(
                "SELECT family_id FROM mcp_oauth_refresh_tokens
                 WHERE token_hash = ?1 AND client_id = ?2
                 UNION ALL
                 SELECT family_id FROM mcp_oauth_access_tokens
                 WHERE token_hash = ?1 AND client_id = ?2
                 LIMIT 1",
                params![token_hash, client_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        if let Some(family_id) = refresh_family {
            tx.execute(
                "UPDATE mcp_oauth_refresh_tokens SET revoked_at = ?1
                 WHERE family_id = ?2 AND client_id = ?3 AND revoked_at IS NULL",
                params![now, family_id, client_id],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
            tx.execute(
                "UPDATE mcp_oauth_access_tokens SET revoked_at = ?1
                 WHERE family_id = ?2 AND client_id = ?3 AND revoked_at IS NULL",
                params![now, family_id, client_id],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        }

        tx.commit()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        Ok(())
    }
}

fn load_active_client_conn(
    conn: &rusqlite::Connection,
    client_id: &str,
) -> Result<Option<McpOAuthClientRecord>, rusqlite::Error> {
    conn.query_row(
        "SELECT client_id, client_secret_hash, name, redirect_uris_json,
                token_endpoint_auth_method, registration_source, owner_user_id
         FROM mcp_oauth_clients
         WHERE client_id = ?1 AND revoked_at IS NULL",
        params![client_id],
        |r| {
            let redirects_raw: String = r.get(3)?;
            let redirect_uris: Vec<String> =
                serde_json::from_str(&redirects_raw).unwrap_or_default();
            Ok(McpOAuthClientRecord {
                client_id: r.get(0)?,
                client_secret_hash: r.get(1)?,
                name: r.get(2)?,
                redirect_uris,
                token_endpoint_auth_method: r.get(4)?,
                registration_source: r.get(5)?,
                owner_user_id: r.get(6)?,
            })
        },
    )
    .optional()
}

fn ensure_client_and_user_active_tx(
    tx: &rusqlite::Transaction<'_>,
    client_id: &str,
    user_id: &str,
) -> Result<(), OAuthTokenError> {
    let client_revoked: Option<Option<i64>> = tx
        .query_row(
            "SELECT revoked_at FROM mcp_oauth_clients WHERE client_id = ?1",
            params![client_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
    if !matches!(client_revoked, Some(None)) {
        return Err(OAuthTokenError::InvalidGrant);
    }

    let status: Option<String> = tx
        .query_row(
            "SELECT status FROM users WHERE id = ?1",
            params![user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
    match status.as_deref() {
        Some("active") => Ok(()),
        Some(_) => Err(OAuthTokenError::AccountDisabled),
        None => Err(OAuthTokenError::InvalidGrant),
    }
}

fn narrow_refresh_scope(granted: &str, requested: Option<&str>) -> Result<String, OAuthTokenError> {
    let Some(req) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(granted.to_owned());
    };
    let granted_set: HashSet<&str> = granted.split_whitespace().collect();
    let mut seen = HashSet::new();
    let mut narrowed = Vec::new();
    for token in req.split_whitespace() {
        if !granted_set.contains(token) {
            return Err(OAuthTokenError::InvalidScope);
        }
        if seen.insert(token) {
            narrowed.push(token);
        }
    }
    if narrowed.is_empty() {
        return Err(OAuthTokenError::InvalidRequest("empty scope".to_owned()));
    }
    Ok(narrowed.join(" "))
}

fn issue_oauth_tokens_tx(
    tx: &rusqlite::Transaction<'_>,
    family_id: &str,
    client_id: &str,
    user_id: &str,
    scope: &str,
    now: i64,
) -> Result<IssuedOAuthTokenResponse, OAuthTokenError> {
    let access_token = format!(
        "{MCP_OAUTH_ACCESS_TOKEN_PREFIX}{}",
        random_url_token(32).map_err(OAuthTokenError::Internal)?
    );
    let refresh_token = format!(
        "{MCP_OAUTH_REFRESH_TOKEN_PREFIX}{}",
        random_url_token(32).map_err(OAuthTokenError::Internal)?
    );
    // Bound the token tables: expired and long-revoked rows are only kept long
    // enough for an operator to look them up. Without this, every refresh cycle
    // leaves two more rows behind forever.
    tx.execute(
        "DELETE FROM mcp_oauth_access_tokens WHERE expires_at < ?1",
        params![now - MCP_OAUTH_TOKEN_RETENTION_SECS],
    )
    .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
    tx.execute(
        "DELETE FROM mcp_oauth_access_tokens WHERE revoked_at IS NOT NULL AND revoked_at < ?1",
        params![now - MCP_OAUTH_TOKEN_RETENTION_SECS],
    )
    .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
    tx.execute(
        "DELETE FROM mcp_oauth_refresh_tokens WHERE expires_at < ?1",
        params![now - MCP_OAUTH_TOKEN_RETENTION_SECS],
    )
    .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
    tx.execute(
        "DELETE FROM mcp_oauth_refresh_tokens WHERE revoked_at IS NOT NULL AND revoked_at < ?1",
        params![now - MCP_OAUTH_TOKEN_RETENTION_SECS],
    )
    .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;

    let access_id = Uuid::new_v4().hyphenated().to_string();
    let access_hash = sha256_hex(&access_token);
    // RFC 6749 §3.3 / OIDC: a refresh token is only meaningful when the client was
    // granted offline access. Without it the grant ends when the access token expires.
    let issue_refresh = scope
        .split_whitespace()
        .any(|token| token == OFFLINE_ACCESS_SCOPE);
    let refresh_id = Uuid::new_v4().hyphenated().to_string();
    let refresh_hash = sha256_hex(&refresh_token);

    tx.execute(
        "INSERT INTO mcp_oauth_access_tokens (
            id, token_hash, family_id, client_id, user_id, scope, expires_at, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            access_id,
            access_hash,
            family_id,
            client_id,
            user_id,
            scope,
            now + MCP_OAUTH_ACCESS_TOKEN_TTL_SECS,
            now
        ],
    )
    .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;

    if issue_refresh {
        tx.execute(
            "INSERT INTO mcp_oauth_refresh_tokens (
                id, token_hash, family_id, client_id, user_id, scope, expires_at, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                refresh_id,
                refresh_hash,
                family_id,
                client_id,
                user_id,
                scope,
                now + MCP_OAUTH_REFRESH_TOKEN_TTL_SECS,
                now
            ],
        )
        .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
    }

    tx.execute(
        "UPDATE mcp_oauth_clients SET last_used_at = ?1 WHERE client_id = ?2",
        params![now, client_id],
    )
    .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;

    Ok(IssuedOAuthTokenResponse {
        access_token,
        refresh_token: issue_refresh.then_some(refresh_token),
        expires_in: MCP_OAUTH_ACCESS_TOKEN_TTL_SECS,
        scope: scope.to_owned(),
        user_id: user_id.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AuthMode;

    fn test_store_with_user() -> (tempfile::TempDir, AuthStore, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::open(dir.path(), AuthMode::Local, false).unwrap();
        let uid = store
            .resolve_or_provision_oidc_user("sub-1", "alice@example.test", "Alice", "user", false)
            .unwrap();
        (dir, store, uid)
    }

    #[test]
    fn redirect_uri_validation_and_dcr_allowlist_enforce_boundaries() {
        assert_eq!(
            validate_oauth_redirect_uri("https://claude.ai/api/mcp/auth_callback", None).unwrap(),
            "https://claude.ai/api/mcp/auth_callback"
        );
        assert!(validate_oauth_redirect_uri("http://127.0.0.1:4321/callback", None).is_ok());
        assert!(validate_oauth_redirect_uri("http://localhost:8080/cb", None).is_ok());
        assert!(validate_oauth_redirect_uri("http://evil.example/cb", None).is_err());
        assert!(validate_oauth_redirect_uri("https://evil.example/#frag", None).is_err());
        assert!(validate_oauth_redirect_uri("https://*.evil.example/cb", None).is_err());
        assert!(validate_oauth_redirect_uri("https://user:pass@evil.example/cb", None).is_err());

        let allowlist = vec!["oauth-redirect.googleusercontent.com".to_owned()];
        assert!(
            validate_oauth_redirect_uri(
                "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-1",
                Some(&allowlist)
            )
            .is_ok()
        );
        assert!(validate_oauth_redirect_uri("https://other.example/cb", Some(&allowlist)).is_err());
        assert!(validate_oauth_redirect_uri("https://other.example/cb", Some(&[])).is_err());
    }

    #[test]
    fn dcr_pkce_code_exchange_refresh_rotation_replay_and_revoke_work_end_to_end() {
        let (_dir, store, uid) = test_store_with_user();
        let reg = store
            .register_dcr_oauth_client(
                Some("Gemini Custom MCP"),
                &["https://oauth-redirect.googleusercontent.com/r/test".to_owned()],
                None,
                &["oauth-redirect.googleusercontent.com".to_owned()],
            )
            .unwrap();
        assert_eq!(reg.token_endpoint_auth_method, "none");
        assert!(reg.client_secret.is_none());

        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let code = store
            .create_mcp_oauth_code(
                &reg.client_id,
                &uid,
                &reg.redirect_uris[0],
                "mcp:tools offline_access",
                Some(&challenge),
                Some("S256"),
                Some("https://mail.example.test/mcp"),
            )
            .unwrap();

        // Wrong verifier rejected without consuming? Or code fails on wrong verifier.
        let wrong_verifier = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        assert_eq!(
            store
                .consume_mcp_oauth_code_with_resource(
                    &code,
                    &reg.client_id,
                    &reg.redirect_uris[0],
                    Some(wrong_verifier),
                    Some("https://mail.example.test/mcp"),
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );

        let issued = store
            .consume_mcp_oauth_code_with_resource(
                &code,
                &reg.client_id,
                &reg.redirect_uris[0],
                Some(verifier),
                Some("https://mail.example.test/mcp"),
            )
            .unwrap();
        assert!(
            issued
                .access_token
                .starts_with(MCP_OAUTH_ACCESS_TOKEN_PREFIX)
        );
        assert!(
            issued
                .refresh_token
                .as_deref()
                .is_some_and(|token| token.starts_with(MCP_OAUTH_REFRESH_TOKEN_PREFIX))
        );

        // Second exchange of same authorization code must fail.
        assert_eq!(
            store
                .consume_mcp_oauth_code_with_resource(
                    &code,
                    &reg.client_id,
                    &reg.redirect_uris[0],
                    Some(verifier),
                    Some("https://mail.example.test/mcp"),
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );

        let changes = || store.lock_conn().unwrap().total_changes();
        let before = changes();
        assert!(matches!(
            store.verify_mcp_oauth_access_token(&issued.access_token).unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { user_id, .. } if user_id == uid
        ));
        // A newly issued access token is untouched, while its client was just updated.
        assert_eq!(changes(), before + 1);
        assert!(matches!(
            store
                .verify_mcp_oauth_access_token(&issued.access_token)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { .. }
        ));
        assert_eq!(changes(), before + 1);
        {
            let conn = store.lock_conn().unwrap();
            conn.execute(
                "UPDATE mcp_oauth_clients SET last_used_at = ?1 WHERE client_id = ?2",
                params![Utc::now().timestamp() - 60, reg.client_id],
            )
            .unwrap();
        }
        let before = changes();
        assert!(matches!(
            store
                .verify_mcp_oauth_access_token(&issued.access_token)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { .. }
        ));
        assert_eq!(changes(), before + 1);

        // Scope-narrowed refresh rotation succeeds. The narrowed grant keeps
        // offline_access, so a rotated refresh token is still issued.
        let rotated = store
            .exchange_mcp_oauth_refresh_token(
                issued.refresh_token.as_deref().unwrap(),
                &reg.client_id,
                Some("offline_access"),
            )
            .unwrap();
        assert_eq!(rotated.scope, "offline_access");
        assert!(matches!(
            store.verify_mcp_oauth_access_token(&rotated.access_token).unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { user_id, .. } if user_id == uid
        ));

        // Replaying old refresh token fails and revokes the entire token family (including rotated tokens).
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(
                    issued.refresh_token.as_deref().unwrap(),
                    &reg.client_id,
                    None
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(
                    rotated.refresh_token.as_deref().unwrap(),
                    &reg.client_id,
                    None
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
        assert_eq!(
            store
                .verify_mcp_oauth_access_token(&rotated.access_token)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Invalid
        );
    }

    #[test]
    fn manual_confidential_client_lifecycle_and_cross_user_isolation() {
        let (_dir, store, uid_a) = test_store_with_user();
        let uid_b = store
            .resolve_or_provision_oidc_user("sub-2", "bob@example.test", "Bob", "user", false)
            .unwrap();

        let created = store
            .create_user_mcp_oauth_client(
                &uid_a,
                "My Gemini Connector",
                &["https://oauth-redirect.googleusercontent.com/r/u1".to_owned()],
            )
            .unwrap();
        assert!(created.client_id.starts_with(MCP_OAUTH_CLIENT_ID_PREFIX));
        assert!(
            created
                .client_secret
                .starts_with(MCP_OAUTH_CLIENT_SECRET_PREFIX)
        );

        assert_eq!(
            store
                .authenticate_mcp_oauth_client(&created.client_id, Some("wrong-secret"))
                .unwrap_err(),
            OAuthTokenError::InvalidClient
        );
        assert!(
            store
                .authenticate_mcp_oauth_client(&created.client_id, Some(&created.client_secret))
                .is_ok()
        );

        // Exchange without PKCE works for confidential manual client.
        let code = store
            .create_mcp_oauth_code(
                &created.client_id,
                &uid_a,
                "https://oauth-redirect.googleusercontent.com/r/u1",
                "mcp:tools offline_access",
                None,
                None,
                None,
            )
            .unwrap();
        let issued = store
            .consume_mcp_oauth_code_with_resource(
                &code,
                &created.client_id,
                "https://oauth-redirect.googleusercontent.com/r/u1",
                None,
                None,
            )
            .unwrap();

        assert_eq!(store.list_user_mcp_oauth_clients(&uid_a).unwrap().len(), 1);
        assert!(
            store
                .list_user_mcp_oauth_clients(&uid_b)
                .unwrap()
                .is_empty()
        );

        // Bob cannot revoke Alice's manual client.
        assert!(
            !store
                .revoke_user_mcp_oauth_client(&uid_b, &created.client_id)
                .unwrap()
        );

        // Alice revoking her manual client invalidates access + refresh tokens immediately.
        assert!(
            store
                .revoke_user_mcp_oauth_client(&uid_a, &created.client_id)
                .unwrap()
        );
        assert_eq!(
            store
                .verify_mcp_oauth_access_token(&issued.access_token)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Invalid
        );
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(
                    issued.refresh_token.as_deref().unwrap(),
                    &created.client_id,
                    None
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
        assert!(
            store
                .list_user_mcp_oauth_clients(&uid_a)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn scope_without_offline_access_issues_no_refresh_token_and_is_reported_back() {
        let (_dir, store, uid) = test_store_with_user();
        let reg = store
            .register_dcr_oauth_client(
                Some("Scope Test"),
                &["https://oauth-redirect.googleusercontent.com/r/scope".to_owned()],
                None,
                &["oauth-redirect.googleusercontent.com".to_owned()],
            )
            .unwrap();
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let code = store
            .create_mcp_oauth_code(
                &reg.client_id,
                &uid,
                &reg.redirect_uris[0],
                "openid",
                Some(&challenge),
                Some("S256"),
                None,
            )
            .unwrap();
        let issued = store
            .consume_mcp_oauth_code_with_resource(
                &code,
                &reg.client_id,
                &reg.redirect_uris[0],
                Some(verifier),
                None,
            )
            .unwrap();
        // RFC 6749 §3.3: offline access was never granted, so no refresh token.
        assert!(issued.refresh_token.is_none());
        assert_eq!(issued.scope, "openid");
        // The granted scope is reported so the /mcp layer can enforce it.
        assert!(matches!(
            store.verify_mcp_oauth_access_token(&issued.access_token).unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { ref scope, .. } if scope == "openid"
        ));
    }

    #[test]
    fn revoking_an_access_token_also_revokes_its_refresh_token() {
        let (_dir, store, uid) = test_store_with_user();
        let reg = store
            .register_dcr_oauth_client(
                Some("Revoke Cascade"),
                &["https://oauth-redirect.googleusercontent.com/r/revoke".to_owned()],
                None,
                &["oauth-redirect.googleusercontent.com".to_owned()],
            )
            .unwrap();
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let code = store
            .create_mcp_oauth_code(
                &reg.client_id,
                &uid,
                &reg.redirect_uris[0],
                "mcp:tools offline_access",
                Some(&challenge),
                Some("S256"),
                None,
            )
            .unwrap();
        let issued = store
            .consume_mcp_oauth_code_with_resource(
                &code,
                &reg.client_id,
                &reg.redirect_uris[0],
                Some(verifier),
                None,
            )
            .unwrap();
        let refresh_token = issued.refresh_token.clone().unwrap();

        // RFC 7009: revoking the access token revokes the whole grant.
        store
            .revoke_mcp_oauth_token(&issued.access_token, &reg.client_id)
            .unwrap();
        assert_eq!(
            store
                .verify_mcp_oauth_access_token(&issued.access_token)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Invalid
        );
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(&refresh_token, &reg.client_id, None)
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
    }

    #[test]
    fn oauth_code_bound_to_resource_accepts_omitted_token_resource_and_rejects_mismatch() {
        let (_dir, store, uid) = test_store_with_user();
        let reg = store
            .register_dcr_oauth_client(
                Some("Resource Test"),
                &["https://oauth-redirect.googleusercontent.com/r/res-test".to_owned()],
                None,
                &["oauth-redirect.googleusercontent.com".to_owned()],
            )
            .unwrap();
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let code = store
            .create_mcp_oauth_code(
                &reg.client_id,
                &uid,
                &reg.redirect_uris[0],
                "mcp:tools",
                Some(&challenge),
                Some("S256"),
                Some("https://mail.example.test/mcp"),
            )
            .unwrap();

        assert_eq!(
            store
                .consume_mcp_oauth_code_with_resource(
                    &code,
                    &reg.client_id,
                    &reg.redirect_uris[0],
                    Some(verifier),
                    Some("https://other.example/mcp"),
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );

        let issued = store
            .consume_mcp_oauth_code_with_resource(
                &code,
                &reg.client_id,
                &reg.redirect_uris[0],
                Some(verifier),
                None,
            )
            .unwrap();
        assert!(matches!(
            store.verify_mcp_oauth_access_token(&issued.access_token).unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { user_id, .. } if user_id == uid
        ));
    }

    fn count_replay_audit_events(store: &AuthStore) -> i64 {
        let conn = store.lock_conn().unwrap();
        conn.query_row(
            "SELECT COUNT(1) FROM audit_log WHERE action = 'mcp_oauth_refresh_replay_revoked'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn repeated_refresh_replay_emits_single_audit_event() {
        let (_dir, store, uid) = test_store_with_user();
        let reg = store
            .register_dcr_oauth_client(
                Some("Replay Dedup Test"),
                &["http://127.0.0.1:49100/callback".to_owned()],
                None,
                &["127.0.0.1".to_owned()],
            )
            .unwrap();
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let code = store
            .create_mcp_oauth_code(
                &reg.client_id,
                &uid,
                &reg.redirect_uris[0],
                "mcp:tools offline_access",
                Some(&challenge),
                Some("S256"),
                None,
            )
            .unwrap();
        let issued = store
            .consume_mcp_oauth_code_with_resource(
                &code,
                &reg.client_id,
                &reg.redirect_uris[0],
                Some(verifier),
                None,
            )
            .unwrap();
        let first_refresh = issued.refresh_token.as_deref().unwrap();
        let rotated = store
            .exchange_mcp_oauth_refresh_token(first_refresh, &reg.client_id, None)
            .unwrap();
        let second_refresh = rotated.refresh_token.as_deref().unwrap();

        // Replay the consumed token 3 times, then try the cascaded revoked token once.
        for _ in 0..3 {
            assert_eq!(
                store
                    .exchange_mcp_oauth_refresh_token(first_refresh, &reg.client_id, None)
                    .unwrap_err(),
                OAuthTokenError::InvalidGrant
            );
        }
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(second_refresh, &reg.client_id, None)
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
        assert_eq!(
            store
                .verify_mcp_oauth_access_token(&rotated.access_token)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Invalid
        );
        assert_eq!(count_replay_audit_events(&store), 1);
    }

    #[test]
    fn explicitly_revoked_refresh_token_does_not_emit_replay_audit() {
        let (_dir, store, uid) = test_store_with_user();
        let reg = store
            .register_dcr_oauth_client(
                Some("Explicit Revoke Test"),
                &["http://127.0.0.1:49101/callback".to_owned()],
                None,
                &["127.0.0.1".to_owned()],
            )
            .unwrap();
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let code = store
            .create_mcp_oauth_code(
                &reg.client_id,
                &uid,
                &reg.redirect_uris[0],
                "mcp:tools offline_access",
                Some(&challenge),
                Some("S256"),
                None,
            )
            .unwrap();
        let issued = store
            .consume_mcp_oauth_code_with_resource(
                &code,
                &reg.client_id,
                &reg.redirect_uris[0],
                Some(verifier),
                None,
            )
            .unwrap();
        let refresh = issued.refresh_token.as_deref().unwrap();

        store
            .revoke_mcp_oauth_token(refresh, &reg.client_id)
            .unwrap();
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(refresh, &reg.client_id, None)
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
        assert_eq!(count_replay_audit_events(&store), 0);
    }
}
