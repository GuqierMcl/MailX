//! Built-in OAuth 2.1 authorization server persistence and token engine for Remote MCP (`/mcp`).
//!
//! Supports:
//! - RFC 7591 Dynamic Client Registration (DCR) for zero-config MCP clients.
//! - Owner-managed confidential OAuth clients and revocable DCR grants.
//! - Single-use authorization codes with PKCE S256 (mandatory for public and
//!   dynamic clients; enforced when supplied for confidential clients).
//! - Rotating refresh tokens with replay detection (revoking the entire token family).
//! - Exact MCP resource binding across authorization, exchange, refresh, and access.

use std::collections::HashSet;

use base64::Engine as _;
use chrono::Utc;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use serde_json::json;
use subtle::ConstantTimeEq;
use url::Url;
use uuid::Uuid;

use super::oidc::pkce_s256_challenge;
use super::{
    AuthError, AuthStore, ValidatedSession, auth_activity_write_due, database_error,
    random_url_token, record_audit_tx, sha256_hex,
};

pub const MCP_OAUTH_ACCESS_TOKEN_PREFIX: &str = "mxoat_";
const MCP_OAUTH_CLIENT_ID_PREFIX: &str = "mxoc_";
const MCP_OAUTH_CLIENT_SECRET_PREFIX: &str = "mxos_";
const MCP_OAUTH_REFRESH_TOKEN_PREFIX: &str = "mxort_";

pub(crate) fn is_local_credential(raw: &str) -> bool {
    [
        MCP_OAUTH_ACCESS_TOKEN_PREFIX,
        MCP_OAUTH_REFRESH_TOKEN_PREFIX,
        MCP_OAUTH_CLIENT_SECRET_PREFIX,
        MCP_OAUTH_CLIENT_ID_PREFIX,
    ]
    .iter()
    .any(|prefix| raw.starts_with(prefix))
}

#[derive(Clone)]
pub(crate) enum Revocation {
    Personal(String),
    Client(String),
    Family(String),
}

const MCP_OAUTH_CODE_TTL_SECS: i64 = 300;
const MCP_OAUTH_ACCESS_TOKEN_TTL_SECS: i64 = 3600;
const MCP_OAUTH_REFRESH_TOKEN_TTL_SECS: i64 = 30 * 86_400;
/// Expired/revoked token rows are pruned once they are older than this.
const MCP_OAUTH_TOKEN_RETENTION_SECS: i64 = 14 * 86_400;
const DCR_STALE_CLIENT_TTL_SECS: i64 = 7 * 86_400;
const MAX_ACTIVE_DCR_CLIENTS: i64 = 500;
const MAX_MANUAL_CLIENTS: i64 = 50;
const MAX_REDIRECT_URIS_PER_CLIENT: usize = 8;

pub const DEFAULT_MCP_OAUTH_SCOPES: &str = "mcp:tools offline_access";
pub const ADVERTISED_MCP_OAUTH_SCOPES: &[&str] = &["mcp:tools", "offline_access"];
pub const MCP_TOOLS_SCOPE: &str = "mcp:tools";

pub(crate) fn scope_allows_tools(scope: &str) -> bool {
    scope.split(' ').any(|s| s == MCP_TOOLS_SCOPE)
}

/// Carries the policy checked at ingress across body reads and database waits.
#[derive(Clone, Copy)]
pub struct McpResource<'a> {
    pub uri: &'a str,
    pub revision: u32,
}

pub(crate) struct McpConsent<'a> {
    pub resource: McpResource<'a>,
    pub revision: String,
}

impl McpConsent<'_> {
    fn require_current(&self, store: &AuthStore) -> Result<(), AuthError> {
        if !self.resource.is_current(store) || self.revision != *store.consent_revision() {
            return Err(AuthError::RevisionConflict);
        }
        Ok(())
    }
}

impl McpResource<'_> {
    /// Call while holding the same database lock used to publish settings.
    fn is_current(self, store: &AuthStore) -> bool {
        let current = store.settings();
        current.mcp_revision == self.revision
            && current.values.remote_mcp.builtin()
            && current.mcp_resource() == self.uri
    }

    /// Delivery and exchange require the same live code and client binding.
    fn pending_code(
        self,
        conn: &rusqlite::Connection,
        code_hash: &str,
        client_id: &str,
        redirect_uri: &str,
        now: i64,
    ) -> rusqlite::Result<Option<(String, Option<String>)>> {
        conn.query_row(
            "SELECT g.scope, g.code_challenge
             FROM mcp_oauth_codes g JOIN mcp_oauth_clients c USING (client_id)
             WHERE g.code_hash = ?1 AND g.client_id = ?2 AND g.redirect_uri = ?3
               AND g.resource = ?4 AND g.expires_at > ?5 AND g.consumed_at IS NULL
               AND c.revoked_at IS NULL
               AND EXISTS (SELECT 1 FROM registered_owner)
               AND ((g.code_challenge IS NOT NULL AND g.code_challenge_method = 'S256')
                 OR (g.code_challenge IS NULL AND g.code_challenge_method IS NULL
                     AND c.registration_source = 'manual' AND c.client_secret_hash IS NOT NULL))",
            params![code_hash, client_id, redirect_uri, self.uri, now],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
    }
}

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
}

#[derive(Debug, PartialEq, Eq)]
pub enum OAuthTokenError {
    InvalidClient,
    InvalidGrant,
    InvalidRequest(String),
    InvalidScope,
    Internal(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum VerifyMcpOAuthTokenOutcome {
    Valid {
        token_id: String,
        scope: String,
        client_id: String,
        family_id: String,
        expires_at: i64,
    },
    Invalid,
}

pub(crate) fn valid_s256_challenge(raw: &str) -> bool {
    raw.len() == 43
        && base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(raw)
            .is_ok_and(|digest| digest.len() == 32)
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

fn revoke_client_grants(
    tx: &rusqlite::Transaction<'_>,
    client_id: &str,
    now: i64,
) -> Result<bool, AuthError> {
    let access_revoked = tx
        .execute(
            "UPDATE mcp_oauth_access_tokens SET revoked_at = ?1
             WHERE client_id = ?2 AND revoked_at IS NULL",
            params![now, client_id],
        )
        .map_err(database_error)?;
    let refresh_revoked = tx
        .execute(
            "UPDATE mcp_oauth_refresh_tokens SET revoked_at = ?1
             WHERE client_id = ?2 AND revoked_at IS NULL",
            params![now, client_id],
        )
        .map_err(database_error)?;
    let code_consumed = tx
        .execute(
            "UPDATE mcp_oauth_codes SET consumed_at = ?1
             WHERE client_id = ?2 AND consumed_at IS NULL",
            params![now, client_id],
        )
        .map_err(database_error)?;
    Ok(access_revoked > 0 || refresh_revoked > 0 || code_consumed > 0)
}

/// Removing a callback host also retires registrations containing that destination.
pub(super) fn retire_dcr_clients(
    tx: &rusqlite::Transaction<'_>,
    allowed: &[String],
    now: i64,
) -> Result<(), AuthError> {
    let mut stmt = tx.prepare("SELECT client_id, redirect_uris_json FROM mcp_oauth_clients WHERE registration_source='dcr' AND revoked_at IS NULL").map_err(database_error)?;
    let registrations = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(database_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(database_error)?;
    for (id, json) in registrations {
        let uris: Vec<String> = serde_json::from_str(&json)
            .map_err(|_| AuthError::Internal("Invalid registered redirect URIs".into()))?;
        if validate_redirect_uri_list(&uris, Some(allowed)).is_err() {
            tx.execute(
                "UPDATE mcp_oauth_clients SET revoked_at=?1 WHERE client_id=?2",
                params![now, id],
            )
            .map_err(database_error)?;
            revoke_client_grants(tx, &id, now)?;
        }
    }
    Ok(())
}

impl AuthStore {
    pub fn register_dcr_oauth_client(
        &self,
        expected_revision: u32,
        client_name: Option<&str>,
        redirect_uris: &[String],
        requested_auth_method: Option<&str>,
    ) -> Result<DcrClientRegistration, AuthError> {
        let mut conn = self.lock_conn()?;
        let snapshot = self.settings();
        if snapshot.mcp_revision != expected_revision {
            return Err(AuthError::RevisionConflict);
        }
        let allowed_hosts = snapshot
            .values
            .remote_mcp
            .dcr_hosts()
            .ok_or(AuthError::RevisionConflict)?;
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

        let tx = conn.transaction().map_err(database_error)?;

        // A pending authorization also keeps a DCR registration alive.
        tx.execute(
            "DELETE FROM mcp_oauth_clients
             WHERE registration_source = 'dcr'
               AND revoked_at IS NULL
               AND COALESCE(last_used_at, created_at) < ?1
               AND NOT EXISTS (
                 SELECT 1 FROM mcp_oauth_codes g
                 WHERE g.client_id = mcp_oauth_clients.client_id
                   AND g.consumed_at IS NULL AND g.expires_at > ?2
               )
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
        .map_err(database_error)?;

        let dcr_count: i64 = tx
            .query_row(
                "SELECT COUNT(1) FROM mcp_oauth_clients
                 WHERE registration_source = 'dcr' AND revoked_at IS NULL",
                [],
                |r| r.get(0),
            )
            .map_err(database_error)?;
        if dcr_count >= MAX_ACTIVE_DCR_CLIENTS {
            return Err(AuthError::RateLimited {
                retry_after_secs: 600,
            });
        }

        tx.execute(
            "INSERT INTO mcp_oauth_clients (
                client_id, client_secret_hash, client_secret_prefix, name,
                redirect_uris_json, grant_types_json, token_endpoint_auth_method,
                registration_source, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'dcr', ?8)",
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
        .map_err(database_error)?;

        record_audit_tx(
            &tx,
            "mcp_oauth_dcr_register",
            &json!({ "clientId": client_id, "authMethod": auth_method }).to_string(),
        )?;
        tx.commit().map_err(database_error)?;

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

    pub fn create_mcp_oauth_client(
        &self,
        expected_revision: u32,
        session: &ValidatedSession,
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

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        session.require_current(&tx, now)?;
        let snapshot = self.settings();
        if snapshot.mcp_revision != expected_revision || !snapshot.values.remote_mcp.builtin() {
            return Err(AuthError::RevisionConflict);
        }

        let existing_count: i64 = tx
            .query_row(
                "SELECT COUNT(1) FROM mcp_oauth_clients
                 WHERE registration_source = 'manual' AND revoked_at IS NULL",
                [],
                |r| r.get(0),
            )
            .map_err(database_error)?;
        if existing_count >= MAX_MANUAL_CLIENTS {
            return Err(AuthError::Validation(format!(
                "you can have at most {MAX_MANUAL_CLIENTS} active OAuth clients; revoke unused ones first"
            )));
        }

        tx.execute(
            "INSERT INTO mcp_oauth_clients (
                client_id, client_secret_hash, client_secret_prefix, name,
                redirect_uris_json, grant_types_json, token_endpoint_auth_method,
                registration_source, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'client_secret_post', 'manual', ?7)",
            params![
                client_id,
                secret_hash,
                secret_prefix,
                clean_name,
                redirects_json,
                grants_json,
                now
            ],
        )
        .map_err(database_error)?;

        record_audit_tx(
            &tx,
            "mcp_oauth_client_create",
            &json!({ "clientId": client_id, "source": "manual" }).to_string(),
        )?;
        tx.commit().map_err(database_error)?;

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

    pub fn list_mcp_oauth_clients(&self) -> Result<Vec<McpOAuthClientSummary>, AuthError> {
        let conn = self.lock_conn()?;
        let now = Utc::now().timestamp();
        let mut stmt = conn
            .prepare(
                "WITH active_tokens AS (
                    SELECT client_id FROM mcp_oauth_access_tokens
                    WHERE revoked_at IS NULL AND expires_at > ?1
                    UNION ALL
                    SELECT client_id FROM mcp_oauth_refresh_tokens
                    WHERE revoked_at IS NULL AND consumed_at IS NULL AND expires_at > ?1
                 ), counts AS (
                    SELECT client_id, COUNT(*) AS active_count FROM active_tokens GROUP BY client_id
                 )
                 SELECT c.client_id, c.name, c.redirect_uris_json, c.token_endpoint_auth_method,
                        c.registration_source, c.client_secret_prefix, c.created_at, c.last_used_at,
                        COALESCE(counts.active_count, 0) AS active_count
                 FROM mcp_oauth_clients c LEFT JOIN counts USING (client_id)
                 WHERE c.revoked_at IS NULL
                   AND (c.registration_source = 'manual' OR counts.active_count > 0
                        OR c.client_id IN (
                            SELECT client_id FROM mcp_oauth_codes
                            WHERE consumed_at IS NULL AND expires_at > ?1
                        ))
                 ORDER BY c.created_at DESC",
            )
            .map_err(database_error)?;
        let rows = stmt
            .query_map(params![now], |r| {
                let redirects_raw: String = r.get(2)?;
                let redirect_uris: Vec<String> =
                    serde_json::from_str(&redirects_raw).unwrap_or_default();
                Ok(McpOAuthClientSummary {
                    client_id: r.get(0)?,
                    name: r.get(1)?,
                    redirect_uris,
                    token_endpoint_auth_method: r.get(3)?,
                    registration_source: r.get(4)?,
                    client_secret_prefix: r.get(5)?,
                    created_at: r.get(6)?,
                    last_used_at: r.get(7)?,
                    active_token_count: r.get(8)?,
                })
            })
            .map_err(database_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(database_error)
    }

    // Read and rotate only under the auth connection lock. A global revision
    // invalidates open pages while revocation events still target one grant.
    fn consent_revision(&self) -> std::sync::MutexGuard<'_, String> {
        self.mcp_consent_revision
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn invalidate_mcp_consent(&self) {
        *self.consent_revision() = Uuid::new_v4().to_string();
    }

    #[cfg(test)]
    pub(crate) fn mcp_consent_revision_for_test(&self) -> String {
        self.consent_revision().clone()
    }

    pub(super) fn publish_mcp_revocation(&self, event: Revocation) {
        self.invalidate_mcp_consent();
        let _ = self.mcp_revocations.send(event);
    }

    pub(crate) fn mcp_consent_client(
        &self,
        client_id: &str,
        expected_revision: Option<&str>,
    ) -> Result<(McpOAuthClientRecord, String), AuthError> {
        let conn = self.lock_conn()?;
        let revision = self.consent_revision().clone();
        // A revoked manual client disappears from the lookup below. A stale
        // approval must ask for a reload before checking that registration.
        if expected_revision.is_some_and(|expected| expected != revision) {
            return Err(AuthError::RevisionConflict);
        }
        let client = load_active_client_conn(&conn, client_id)
            .map_err(database_error)?
            .ok_or_else(|| AuthError::Validation("Unknown or revoked OAuth client_id".into()))?;
        Ok((client, revision))
    }

    pub fn revoke_mcp_oauth_client(
        &self,
        session: &ValidatedSession,
        client_id: &str,
    ) -> Result<bool, AuthError> {
        let client_id = client_id.trim();
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        session.require_current(&tx, now)?;

        let source: Option<String> = tx
            .query_row(
                "SELECT registration_source FROM mcp_oauth_clients
                 WHERE client_id = ?1 AND revoked_at IS NULL",
                params![client_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(database_error)?;
        let Some(source) = source else {
            return Ok(false);
        };

        // DCR registrations can request fresh consent after their grants are revoked.
        let manual = source == "manual";
        if manual {
            tx.execute(
                "UPDATE mcp_oauth_clients SET revoked_at = ?1 WHERE client_id = ?2",
                params![now, client_id],
            )
            .map_err(database_error)?;
        }
        let revoked = revoke_client_grants(&tx, client_id, now)?;
        let changed = manual || revoked;
        if changed {
            record_audit_tx(
                &tx,
                "mcp_oauth_client_revoke",
                &json!({ "clientId": client_id, "source": source }).to_string(),
            )?;
        }
        tx.commit().map_err(database_error)?;
        if changed {
            self.publish_mcp_revocation(Revocation::Client(client_id.to_owned()));
        }
        Ok(changed)
    }

    pub fn get_active_mcp_oauth_client(
        &self,
        client_id: &str,
    ) -> Result<Option<McpOAuthClientRecord>, AuthError> {
        let conn = self.lock_conn()?;
        load_active_client_conn(&conn, client_id.trim()).map_err(database_error)
    }

    pub(crate) fn create_mcp_oauth_code(
        &self,
        session: &ValidatedSession,
        client_id: &str,
        redirect_uri: &str,
        scope: &str,
        code_challenge: Option<&str>,
        consent: &McpConsent<'_>,
    ) -> Result<String, AuthError> {
        if code_challenge.is_some_and(|challenge| !valid_s256_challenge(challenge)) {
            return Err(AuthError::Validation(
                "Invalid PKCE S256 code_challenge".into(),
            ));
        }
        let raw_code = random_url_token(32).map_err(AuthError::Internal)?;
        let code_hash = sha256_hex(&raw_code);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        session.require_current(&tx, now)?;
        consent.require_current(self)?;
        let expires_at = now + MCP_OAUTH_CODE_TTL_SECS;
        tx.execute(
            "DELETE FROM mcp_oauth_codes WHERE expires_at < ?1",
            params![now - 3600],
        )
        .map_err(database_error)?;
        let inserted = tx
            .execute(
                "INSERT INTO mcp_oauth_codes (
                    code_hash, client_id, redirect_uri, scope, code_challenge,
                    code_challenge_method, resource, expires_at, created_at
                 ) SELECT ?1, client_id, ?3, ?4, ?5, ?6, ?7, ?8, ?9
                   FROM mcp_oauth_clients WHERE client_id = ?2 AND revoked_at IS NULL
                     AND (?5 IS NOT NULL OR (registration_source = 'manual' AND client_secret_hash IS NOT NULL))",
                params![
                    code_hash,
                    client_id,
                    redirect_uri,
                    scope,
                    code_challenge,
                    code_challenge.map(|_| "S256"),
                    consent.resource.uri,
                    expires_at,
                    now
                ],
            )
            .map_err(database_error)?;
        if inserted != 1 {
            return Err(AuthError::Validation(
                "Unknown or revoked OAuth client_id or missing PKCE challenge".to_owned(),
            ));
        }
        record_audit_tx(
            &tx,
            "mcp_oauth_code_issued",
            &json!({ "clientId": client_id, "scope": scope }).to_string(),
        )?;
        tx.commit().map_err(database_error)?;
        Ok(raw_code)
    }

    /// Serialize final delivery with sign-out, revocation, transport changes and
    /// tool settings. DCR revocation consumes the code but keeps the client.
    pub(crate) fn deliver_mcp_oauth_code<T>(
        &self,
        session: &ValidatedSession,
        raw_code: &str,
        client_id: &str,
        redirect_uri: &str,
        consent: &McpConsent<'_>,
        deliver: impl FnOnce() -> Result<T, AuthError>,
    ) -> Result<T, AuthError> {
        let hash = sha256_hex(raw_code);
        let conn = self.lock_conn()?;
        let now = Utc::now().timestamp();
        let result = session.require_current(&conn, now).and_then(|()| {
            consent.require_current(self)?;
            consent
                .resource
                .pending_code(&conn, &hash, client_id, redirect_uri, now)
                .map_err(database_error)?
                .ok_or(AuthError::RevisionConflict)?;
            deliver()
        });
        if result.is_err() {
            conn.execute(
                "DELETE FROM mcp_oauth_codes WHERE code_hash = ?1 AND consumed_at IS NULL",
                [hash],
            )
            .map_err(database_error)?;
        }
        result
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

    pub fn consume_mcp_oauth_code(
        &self,
        raw_code: &str,
        client_id: &str,
        redirect_uri: &str,
        code_verifier: Option<&str>,
        target: McpResource<'_>,
    ) -> Result<IssuedOAuthTokenResponse, OAuthTokenError> {
        let code_hash = sha256_hex(raw_code.trim());
        let mut conn = self
            .lock_conn()
            .map_err(|e| OAuthTokenError::Internal(e.message()))?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
        let now = Utc::now().timestamp();
        if !target.is_current(self) {
            return Err(OAuthTokenError::InvalidGrant);
        }
        let resource = target.uri;
        let (scope, code_challenge) = target
            .pending_code(&tx, &code_hash, client_id, redirect_uri, now)
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?
            .ok_or(OAuthTokenError::InvalidGrant)?;

        if let Some(expected_challenge) = code_challenge {
            let Some(verifier) = code_verifier else {
                return Err(OAuthTokenError::InvalidGrant);
            };
            if !validate_pkce_verifier(verifier)
                || !constant_time_str_eq(&pkce_s256_challenge(verifier), &expected_challenge)
            {
                return Err(OAuthTokenError::InvalidGrant);
            }
        } else if code_verifier.is_some() {
            return Err(OAuthTokenError::InvalidGrant);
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

        let family_id = Uuid::new_v4().hyphenated().to_string();
        let issued = issue_oauth_tokens_tx(&tx, &family_id, client_id, resource, &scope, now)?;
        record_audit_tx(
            &tx,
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
        target: McpResource<'_>,
    ) -> Result<IssuedOAuthTokenResponse, OAuthTokenError> {
        let token_hash = sha256_hex(raw_refresh_token.trim());
        let mut conn = self
            .lock_conn()
            .map_err(|e| OAuthTokenError::Internal(e.message()))?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
        let now = Utc::now().timestamp();
        if !target.is_current(self) {
            return Err(OAuthTokenError::InvalidGrant);
        }
        let resource = target.uri;
        // Match the client and resource before treating reuse as a replay. Revoking the
        // family removes every member from this query, including the replayed token.
        let (family_id, granted_scope, consumed): (String, String, bool) = tx
            .query_row(
                "SELECT r.family_id, r.scope, r.consumed_at IS NOT NULL
                 FROM mcp_oauth_refresh_tokens r JOIN mcp_oauth_clients c USING (client_id)
                 WHERE r.token_hash = ?1 AND r.client_id = ?2 AND r.resource = ?3
                   AND r.revoked_at IS NULL AND c.revoked_at IS NULL
                   AND EXISTS (SELECT 1 FROM registered_owner)
                   AND (r.expires_at > ?4 OR r.consumed_at IS NOT NULL)",
                params![token_hash, client_id, resource, now],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?
            .ok_or(OAuthTokenError::InvalidGrant)?;

        if consumed {
            revoke_family_tx(&tx, &family_id, client_id, now)
                .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
            record_audit_tx(
                &tx,
                "mcp_oauth_refresh_replay_revoked",
                &json!({ "clientId": client_id, "familyId": family_id }).to_string(),
            )
            .map_err(|e| OAuthTokenError::Internal(e.message()))?;
            tx.commit()
                .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
            self.publish_mcp_revocation(Revocation::Family(family_id));
            return Err(OAuthTokenError::InvalidGrant);
        }

        let effective_scope = narrow_refresh_scope(&granted_scope, requested_scope)?;

        let rotated = tx
            .execute(
                "UPDATE mcp_oauth_refresh_tokens SET consumed_at = ?1
                 WHERE token_hash = ?2 AND consumed_at IS NULL AND revoked_at IS NULL AND expires_at > ?1",
                params![now, token_hash],
            )
            .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;
        if rotated != 1 {
            return Err(OAuthTokenError::InvalidGrant);
        }

        let issued =
            issue_oauth_tokens_tx(&tx, &family_id, client_id, resource, &effective_scope, now)?;
        record_audit_tx(
            &tx,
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
        raw_token: &str,
        target: McpResource<'_>,
    ) -> Result<VerifyMcpOAuthTokenOutcome, AuthError> {
        struct VerifiedTokenRow {
            token_id: String,
            client_id: String,
            scope: String,
            token_last_used_at: Option<i64>,
            client_last_used_at: Option<i64>,
            family_id: String,
            expires_at: i64,
        }

        let trimmed = raw_token.trim();
        if !trimmed.starts_with(MCP_OAUTH_ACCESS_TOKEN_PREFIX) {
            return Ok(VerifyMcpOAuthTokenOutcome::Invalid);
        }
        let token_hash = sha256_hex(trimmed);
        let conn = self.lock_conn()?;
        if !target.is_current(self) {
            return Ok(VerifyMcpOAuthTokenOutcome::Invalid);
        }
        let now = Utc::now().timestamp();
        let row: Option<VerifiedTokenRow> = conn
            .query_row(
                "SELECT a.id, a.client_id, a.scope, a.last_used_at, c.last_used_at, a.family_id, a.expires_at
                 FROM mcp_oauth_access_tokens a JOIN mcp_oauth_clients c USING (client_id)
                 WHERE a.token_hash = ?1 AND a.resource = ?2 AND a.expires_at > ?3
                   AND a.revoked_at IS NULL AND c.revoked_at IS NULL
                   AND EXISTS (SELECT 1 FROM registered_owner)",
                params![token_hash, target.uri, now],
                |r| {
                    Ok(VerifiedTokenRow {
                        token_id: r.get(0)?,
                        client_id: r.get(1)?,
                        scope: r.get(2)?,
                        token_last_used_at: r.get(3)?,
                        client_last_used_at: r.get(4)?,
                        family_id: r.get(5)?,
                        expires_at: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(database_error)?;

        let Some(row) = row else {
            return Ok(VerifyMcpOAuthTokenOutcome::Invalid);
        };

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
            scope: row.scope,
            client_id: row.client_id,
            family_id: row.family_id,
            expires_at: row.expires_at,
        })
    }

    pub fn revoke_mcp_oauth_token(
        &self,
        raw_token: &str,
        client_id: &str,
    ) -> Result<(), AuthError> {
        let trimmed = raw_token.trim();
        if trimmed.is_empty() {
            return Err(AuthError::Validation("token is required".into()));
        }
        let token_hash = sha256_hex(trimmed);
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        // RFC 7009: either token identifies the entire grant for this client.
        let family: Option<String> = tx
            .query_row(
                "SELECT family_id FROM mcp_oauth_refresh_tokens
                 WHERE token_hash = ?1 AND client_id = ?2 AND revoked_at IS NULL
                 UNION ALL
                 SELECT family_id FROM mcp_oauth_access_tokens
                 WHERE token_hash = ?1 AND client_id = ?2 AND revoked_at IS NULL
                 LIMIT 1",
                params![token_hash, client_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(database_error)?;
        if let Some(family_id) = family {
            revoke_family_tx(&tx, &family_id, client_id, now).map_err(database_error)?;
            tx.commit().map_err(database_error)?;
            self.publish_mcp_revocation(Revocation::Family(family_id));
        }
        Ok(())
    }
}

fn load_active_client_conn(
    conn: &rusqlite::Connection,
    client_id: &str,
) -> Result<Option<McpOAuthClientRecord>, rusqlite::Error> {
    conn.query_row(
        "SELECT client_id, client_secret_hash, name, redirect_uris_json,
                token_endpoint_auth_method, registration_source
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
            })
        },
    )
    .optional()
}

fn revoke_family_tx(
    tx: &rusqlite::Transaction<'_>,
    family_id: &str,
    client_id: &str,
    now: i64,
) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE mcp_oauth_refresh_tokens SET revoked_at = ?1
         WHERE family_id = ?2 AND client_id = ?3 AND revoked_at IS NULL",
        params![now, family_id, client_id],
    )?;
    tx.execute(
        "UPDATE mcp_oauth_access_tokens SET revoked_at = ?1
         WHERE family_id = ?2 AND client_id = ?3 AND revoked_at IS NULL",
        params![now, family_id, client_id],
    )?;
    Ok(())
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
    resource: &str,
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
    // Keep spent token digests until no descendant can exercise this grant.
    // The current family is between consumption and insertion of its next token.
    tx.execute(
        "DELETE FROM mcp_oauth_refresh_tokens AS old
         WHERE old.expires_at < ?1 AND old.family_id <> ?2
           AND NOT EXISTS (
             SELECT 1 FROM mcp_oauth_refresh_tokens r
             WHERE r.family_id = old.family_id AND r.revoked_at IS NULL
               AND r.consumed_at IS NULL AND r.expires_at > ?3
           )
           AND NOT EXISTS (
             SELECT 1 FROM mcp_oauth_access_tokens a
             WHERE a.family_id = old.family_id AND a.revoked_at IS NULL AND a.expires_at > ?3
           )",
        params![now - MCP_OAUTH_TOKEN_RETENTION_SECS, family_id, now],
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
            id, token_hash, family_id, client_id, resource, scope, expires_at, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            access_id,
            access_hash,
            family_id,
            client_id,
            resource,
            scope,
            now + MCP_OAUTH_ACCESS_TOKEN_TTL_SECS,
            now
        ],
    )
    .map_err(|e| OAuthTokenError::Internal(e.to_string()))?;

    if issue_refresh {
        tx.execute(
            "INSERT INTO mcp_oauth_refresh_tokens (
                id, token_hash, family_id, client_id, resource, scope, expires_at, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                refresh_id,
                refresh_hash,
                family_id,
                client_id,
                resource,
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESOURCE: McpResource<'static> = McpResource {
        uri: "https://mail.example.test/mcp",
        revision: 0,
    };
    const OTHER_RESOURCE: McpResource<'static> = McpResource {
        uri: "https://other.example/mcp",
        revision: 0,
    };

    fn consent(store: &AuthStore) -> McpConsent<'static> {
        McpConsent {
            resource: RESOURCE,
            revision: store.consent_revision().clone(),
        }
    }

    fn test_store_with_owner() -> (tempfile::TempDir, AuthStore, ValidatedSession) {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        store.set_test_mcp(
            "https://mail.example.test",
            Some(&["oauth-redirect.googleusercontent.com", "example.test"]),
        );
        let session = store.test_owner().validated();
        (dir, store, session)
    }

    fn replay_audit_count(store: &AuthStore) -> i64 {
        store
            .lock_conn()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM audit_log WHERE action = 'mcp_oauth_refresh_replay_revoked'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn assert_one_family_revocation(
        mut events: tokio::sync::broadcast::Receiver<Revocation>,
        family_id: &str,
    ) {
        assert!(matches!(events.try_recv(), Ok(Revocation::Family(id)) if id == family_id));
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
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
    fn dcr_pkce_exchange_refresh_rotation_and_replay_are_bound_to_the_same_grant() {
        let (_dir, store, session) = test_store_with_owner();
        let reg = store
            .register_dcr_oauth_client(
                store.settings().mcp_revision,
                Some("Gemini Custom MCP"),
                &["https://oauth-redirect.googleusercontent.com/r/test".to_owned()],
                None,
            )
            .unwrap();
        assert_eq!(reg.token_endpoint_auth_method, "none");
        assert!(reg.client_secret.is_none());
        for challenge in [None, Some("invalid")] {
            assert!(matches!(
                store.create_mcp_oauth_code(
                    &session,
                    &reg.client_id,
                    &reg.redirect_uris[0],
                    "mcp:tools",
                    challenge,
                    &consent(&store),
                ),
                Err(AuthError::Validation(_))
            ));
        }
        assert!(store.list_mcp_oauth_clients().unwrap().is_empty());

        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let code = store
            .create_mcp_oauth_code(
                &session,
                &reg.client_id,
                &reg.redirect_uris[0],
                "mcp:tools offline_access",
                Some(&challenge),
                &consent(&store),
            )
            .unwrap();

        // A failed verifier must leave the code available to the legitimate client.
        for wrong_verifier in [
            "A".repeat(43),
            format!(" {verifier}"),
            format!("{verifier} "),
        ] {
            assert_eq!(
                store
                    .consume_mcp_oauth_code(
                        &code,
                        &reg.client_id,
                        &reg.redirect_uris[0],
                        Some(&wrong_verifier),
                        RESOURCE,
                    )
                    .unwrap_err(),
                OAuthTokenError::InvalidGrant
            );
        }

        let issued = store
            .consume_mcp_oauth_code(
                &code,
                &reg.client_id,
                &reg.redirect_uris[0],
                Some(verifier),
                RESOURCE,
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
                .consume_mcp_oauth_code(
                    &code,
                    &reg.client_id,
                    &reg.redirect_uris[0],
                    Some(verifier),
                    RESOURCE,
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );

        let clients = store.list_mcp_oauth_clients().unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0].registration_source, "dcr");
        assert_eq!(clients[0].active_token_count, 2);
        let changes = || store.lock_conn().unwrap().total_changes();
        let before = changes();
        assert_eq!(
            store
                .verify_mcp_oauth_access_token(&issued.access_token, OTHER_RESOURCE)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Invalid
        );
        assert_eq!(changes(), before);
        assert!(matches!(
            store.verify_mcp_oauth_access_token(&issued.access_token, RESOURCE).unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { scope, .. } if scope == DEFAULT_MCP_OAUTH_SCOPES
        ));
        // A newly issued access token is untouched, while its client was just updated.
        assert_eq!(changes(), before + 1);
        assert!(matches!(
            store
                .verify_mcp_oauth_access_token(&issued.access_token, RESOURCE)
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
                .verify_mcp_oauth_access_token(&issued.access_token, RESOURCE)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { .. }
        ));
        assert_eq!(changes(), before + 1);

        let refresh = issued.refresh_token.as_deref().unwrap();
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(
                    refresh,
                    &reg.client_id,
                    Some("profile"),
                    RESOURCE
                )
                .unwrap_err(),
            OAuthTokenError::InvalidScope
        );
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(refresh, &reg.client_id, None, OTHER_RESOURCE)
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
        let rotated = store
            .exchange_mcp_oauth_refresh_token(
                refresh,
                &reg.client_id,
                Some("offline_access"),
                RESOURCE,
            )
            .unwrap();
        assert_eq!(rotated.scope, "offline_access");

        // Only a replay for this client and resource can invalidate the family.
        for (client_id, resource) in [
            (reg.client_id.as_str(), OTHER_RESOURCE),
            ("other-client", RESOURCE),
        ] {
            assert_eq!(
                store
                    .exchange_mcp_oauth_refresh_token(refresh, client_id, None, resource)
                    .unwrap_err(),
                OAuthTokenError::InvalidGrant
            );
        }
        let VerifyMcpOAuthTokenOutcome::Valid {
            scope, family_id, ..
        } = store
            .verify_mcp_oauth_access_token(&rotated.access_token, RESOURCE)
            .unwrap()
        else {
            panic!("the rotated grant must still be valid");
        };
        assert_eq!(scope, "offline_access");
        let next_refresh = rotated.refresh_token.as_deref().unwrap();
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(
                    next_refresh,
                    &reg.client_id,
                    Some("mcp:tools"),
                    RESOURCE
                )
                .unwrap_err(),
            OAuthTokenError::InvalidScope
        );
        // Age the first rotation beyond the normal cleanup window. Exercise
        // cleanup both for this family and for an unrelated grant.
        store
            .lock_conn()
            .unwrap()
            .execute(
                "UPDATE mcp_oauth_refresh_tokens SET expires_at = 1 WHERE consumed_at IS NOT NULL",
                [],
            )
            .unwrap();
        let descendant = store
            .exchange_mcp_oauth_refresh_token(next_refresh, &reg.client_id, None, RESOURCE)
            .unwrap();
        let separate = {
            let mut conn = store.lock_conn().unwrap();
            let tx = conn.transaction().unwrap();
            let issued = issue_oauth_tokens_tx(
                &tx,
                "another-family",
                &reg.client_id,
                RESOURCE.uri,
                "mcp:tools",
                Utc::now().timestamp(),
            )
            .unwrap();
            tx.commit().unwrap();
            issued.access_token
        };
        let assert_rejected = |token: &str| {
            assert_eq!(
                store
                    .exchange_mcp_oauth_refresh_token(token, &reg.client_id, None, RESOURCE)
                    .unwrap_err(),
                OAuthTokenError::InvalidGrant
            );
        };
        let events = store.subscribe_mcp_revocations();
        let before = consent(&store);
        assert_eq!(replay_audit_count(&store), 0);
        assert_rejected(refresh);
        let revoked = consent(&store);
        assert_ne!(revoked.revision, before.revision);
        assert_eq!(replay_audit_count(&store), 1);
        for token in [
            refresh,
            next_refresh,
            descendant.refresh_token.as_deref().unwrap(),
        ] {
            assert_rejected(token);
        }
        assert_eq!(consent(&store).revision, revoked.revision);
        assert_one_family_revocation(events, &family_id);
        for token in [
            &issued.access_token,
            &rotated.access_token,
            &descendant.access_token,
        ] {
            assert_eq!(
                store
                    .verify_mcp_oauth_access_token(token, RESOURCE)
                    .unwrap(),
                VerifyMcpOAuthTokenOutcome::Invalid
            );
        }
        assert!(matches!(
            store
                .verify_mcp_oauth_access_token(&separate, RESOURCE)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { .. }
        ));
        assert_eq!(
            store.list_mcp_oauth_clients().unwrap()[0].active_token_count,
            1
        );
        store
            .revoke_mcp_oauth_token(&separate, &reg.client_id)
            .unwrap();
        assert!(store.list_mcp_oauth_clients().unwrap().is_empty());
        assert_eq!(replay_audit_count(&store), 1);
    }

    #[test]
    fn owner_reset_preserves_personal_tokens_and_builtin_oauth_grants() {
        let (_dir, store, session) = test_store_with_owner();
        let pat = store.create_mcp_token(0, &session, "local", None).unwrap();
        let uri = "https://app.example.test/callback";
        let client = store
            .create_mcp_oauth_client(0, &session, "application", &[uri.into()])
            .unwrap();
        let id = &client.client_id;
        let code = store
            .create_mcp_oauth_code(
                &session,
                id,
                uri,
                "mcp:tools offline_access",
                None,
                &consent(&store),
            )
            .unwrap();
        let grant = store
            .consume_mcp_oauth_code(&code, id, uri, None, RESOURCE)
            .unwrap();
        store.reset_owner("new@example.test", "MailX").unwrap();
        assert!(store.settings().values.remote_mcp.builtin());
        assert!(store.verify_mcp_token(&pat.token).unwrap().is_some());
        assert!(matches!(
            store
                .verify_mcp_oauth_access_token(&grant.access_token, RESOURCE)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { .. }
        ));
        store
            .exchange_mcp_oauth_refresh_token(
                grant.refresh_token.as_deref().unwrap(),
                id,
                None,
                RESOURCE,
            )
            .unwrap();
    }

    #[test]
    fn missing_owner_closes_every_mcp_credential_path() {
        let (_dir, store, session) = test_store_with_owner();
        let pat = store
            .create_mcp_token(store.settings().mcp_revision, &session, "local", None)
            .unwrap();
        let client = store
            .create_mcp_oauth_client(
                store.settings().mcp_revision,
                &session,
                "application",
                &["https://app.example.test/callback".into()],
            )
            .unwrap();
        let id = &client.client_id;
        let uri = &client.item.redirect_uris[0];
        let grant = || {
            store
                .create_mcp_oauth_code(
                    &session,
                    id,
                    uri,
                    "mcp:tools offline_access",
                    None,
                    &consent(&store),
                )
                .unwrap()
        };
        let redeem = |code: &str| store.consume_mcp_oauth_code(code, id, uri, None, RESOURCE);
        let issued = redeem(&grant()).unwrap();
        let pending = grant();
        store
            .lock_conn()
            .unwrap()
            .execute("DELETE FROM owner", [])
            .unwrap();
        assert!(store.verify_mcp_token(&pat.token).unwrap().is_none());
        assert_eq!(
            store
                .verify_mcp_oauth_access_token(&issued.access_token, RESOURCE)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Invalid
        );
        assert_eq!(redeem(&pending).unwrap_err(), OAuthTokenError::InvalidGrant);
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(
                    issued.refresh_token.as_deref().unwrap(),
                    id,
                    None,
                    RESOURCE
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
    }

    #[test]
    fn manual_confidential_client_lifecycle_and_cross_instance_isolation() {
        let (_dir, store, session) = test_store_with_owner();
        let (_other_dir, other, other_session) = test_store_with_owner();

        let created = store
            .create_mcp_oauth_client(
                store.settings().mcp_revision,
                &session,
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
        let clients = store.list_mcp_oauth_clients().unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0].registration_source, "manual");
        assert_eq!(clients[0].active_token_count, 0);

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
                &session,
                &created.client_id,
                "https://oauth-redirect.googleusercontent.com/r/u1",
                "mcp:tools offline_access",
                None,
                &consent(&store),
            )
            .unwrap();
        assert_eq!(
            store
                .consume_mcp_oauth_code(
                    &code,
                    &created.client_id,
                    &created.item.redirect_uris[0],
                    Some(&"v".repeat(43)),
                    RESOURCE
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
        let issued = store
            .consume_mcp_oauth_code(
                &code,
                &created.client_id,
                "https://oauth-redirect.googleusercontent.com/r/u1",
                None,
                RESOURCE,
            )
            .unwrap();

        assert_eq!(store.list_mcp_oauth_clients().unwrap().len(), 1);
        assert!(other.list_mcp_oauth_clients().unwrap().is_empty());

        // A different instance cannot revoke this client.
        assert!(
            !other
                .revoke_mcp_oauth_client(&other_session, &created.client_id)
                .unwrap()
        );

        // Revoking a manual registration also invalidates every grant.
        assert!(
            store
                .revoke_mcp_oauth_client(&session, &created.client_id)
                .unwrap()
        );
        assert_eq!(
            store
                .verify_mcp_oauth_access_token(&issued.access_token, RESOURCE)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Invalid
        );
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(
                    issued.refresh_token.as_deref().unwrap(),
                    &created.client_id,
                    None,
                    RESOURCE,
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
        assert!(store.list_mcp_oauth_clients().unwrap().is_empty());
        assert!(
            store
                .get_active_mcp_oauth_client(&created.client_id)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            store.create_mcp_oauth_code(
                &session,
                &created.client_id,
                &created.item.redirect_uris[0],
                "mcp:tools",
                None,
                &consent(&store)
            ),
            Err(AuthError::Validation(_))
        ));
    }

    #[test]
    fn scope_without_offline_access_issues_no_refresh_token_and_is_reported_back() {
        let (_dir, store, session) = test_store_with_owner();
        let reg = store
            .register_dcr_oauth_client(
                store.settings().mcp_revision,
                Some("Scope Test"),
                &["https://oauth-redirect.googleusercontent.com/r/scope".to_owned()],
                None,
            )
            .unwrap();
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let code = store
            .create_mcp_oauth_code(
                &session,
                &reg.client_id,
                &reg.redirect_uris[0],
                "openid",
                Some(&challenge),
                &consent(&store),
            )
            .unwrap();
        let issued = store
            .consume_mcp_oauth_code(
                &code,
                &reg.client_id,
                &reg.redirect_uris[0],
                Some(verifier),
                RESOURCE,
            )
            .unwrap();
        // RFC 6749 §3.3: offline access was never granted, so no refresh token.
        assert!(issued.refresh_token.is_none());
        assert_eq!(issued.scope, "openid");
        // The granted scope is reported so the /mcp layer can enforce it.
        assert!(matches!(
            store.verify_mcp_oauth_access_token(&issued.access_token, RESOURCE).unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { ref scope, .. } if scope == "openid"
        ));
    }

    #[test]
    fn revoking_an_unused_refresh_token_rejects_retries_without_recording_replay() {
        assert_explicit_revocation(|grant| grant.refresh_token.as_deref().unwrap());
    }

    #[test]
    fn revoking_an_access_token_also_revokes_its_refresh_token() {
        assert_explicit_revocation(|grant| &grant.access_token);
    }

    fn assert_explicit_revocation(token_to_revoke: fn(&IssuedOAuthTokenResponse) -> &str) {
        let (_dir, store, session) = test_store_with_owner();
        let reg = store
            .register_dcr_oauth_client(
                store.settings().mcp_revision,
                Some("Revoke Cascade"),
                &["https://oauth-redirect.googleusercontent.com/r/revoke".to_owned()],
                None,
            )
            .unwrap();
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let id = &reg.client_id;
        let uri = &reg.redirect_uris[0];
        let issue = || {
            let code = store
                .create_mcp_oauth_code(
                    &session,
                    id,
                    uri,
                    "mcp:tools offline_access",
                    Some(&challenge),
                    &consent(&store),
                )
                .unwrap();
            store
                .consume_mcp_oauth_code(&code, id, uri, Some(verifier), RESOURCE)
                .unwrap()
        };
        let grant = issue();
        let separate = issue();
        let refresh = grant.refresh_token.as_deref().unwrap();
        let VerifyMcpOAuthTokenOutcome::Valid { family_id, .. } = store
            .verify_mcp_oauth_access_token(&grant.access_token, RESOURCE)
            .unwrap()
        else {
            panic!("the new grant must be valid");
        };
        let events = store.subscribe_mcp_revocations();
        let before = consent(&store);
        let token = token_to_revoke(&grant);
        store.revoke_mcp_oauth_token(token, id).unwrap();
        let revoked = consent(&store);
        assert_ne!(revoked.revision, before.revision);
        assert_eq!(
            store
                .verify_mcp_oauth_access_token(&grant.access_token, RESOURCE)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Invalid
        );
        for _ in 0..3 {
            assert_eq!(
                store
                    .exchange_mcp_oauth_refresh_token(refresh, id, None, RESOURCE)
                    .unwrap_err(),
                OAuthTokenError::InvalidGrant
            );
        }
        // Repeating the explicit revocation is also idempotent.
        store.revoke_mcp_oauth_token(token, id).unwrap();
        assert_eq!(replay_audit_count(&store), 0);
        assert_eq!(consent(&store).revision, revoked.revision);
        assert_one_family_revocation(events, &family_id);

        // Another authorization of the same client is a separate grant.
        assert!(matches!(
            store
                .verify_mcp_oauth_access_token(&separate.access_token, RESOURCE)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { .. }
        ));
        let narrowed = store
            .exchange_mcp_oauth_refresh_token(
                separate.refresh_token.as_deref().unwrap(),
                id,
                Some("mcp:tools"),
                RESOURCE,
            )
            .unwrap();
        assert!(narrowed.refresh_token.is_none());
    }

    #[test]
    fn wrong_resource_cannot_consume_an_authorization_code() {
        let (_dir, store, session) = test_store_with_owner();
        let reg = store
            .register_dcr_oauth_client(
                store.settings().mcp_revision,
                Some("Resource Test"),
                &["https://oauth-redirect.googleusercontent.com/r/res-test".to_owned()],
                None,
            )
            .unwrap();
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        let code = store
            .create_mcp_oauth_code(
                &session,
                &reg.client_id,
                &reg.redirect_uris[0],
                "mcp:tools",
                Some(&challenge),
                &consent(&store),
            )
            .unwrap();

        assert_eq!(
            store
                .consume_mcp_oauth_code(
                    &code,
                    &reg.client_id,
                    &reg.redirect_uris[0],
                    Some(verifier),
                    OTHER_RESOURCE,
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );

        let issued = store
            .consume_mcp_oauth_code(
                &code,
                &reg.client_id,
                &reg.redirect_uris[0],
                Some(verifier),
                RESOURCE,
            )
            .unwrap();
        assert!(matches!(
            store.verify_mcp_oauth_access_token(&issued.access_token, RESOURCE).unwrap(),
            VerifyMcpOAuthTokenOutcome::Valid { scope, .. } if scope == "mcp:tools"
        ));
    }

    #[test]
    fn stale_browser_session_cannot_manage_clients_or_authorize() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        store.set_test_mcp("https://mail.example.test", None);
        let created = store.test_owner();
        let session = created.validated();
        let redirects = ["https://example.test/callback".to_owned()];
        let client = store
            .create_mcp_oauth_client(
                store.settings().mcp_revision,
                &session,
                "Manual",
                &redirects,
            )
            .unwrap();
        store.revoke_session_cookie(&created.cookie_value).unwrap();

        let before = store.lock_conn().unwrap().total_changes();
        assert!(matches!(
            store.create_mcp_oauth_client(
                store.settings().mcp_revision,
                &session,
                "Another",
                &redirects
            ),
            Err(AuthError::Unauthenticated)
        ));
        assert!(matches!(
            store.create_mcp_oauth_code(
                &session,
                &client.client_id,
                &redirects[0],
                "mcp:tools",
                None,
                &consent(&store)
            ),
            Err(AuthError::Unauthenticated)
        ));
        assert!(matches!(
            store.revoke_mcp_oauth_client(&session, &client.client_id),
            Err(AuthError::Unauthenticated)
        ));
        assert_eq!(store.lock_conn().unwrap().total_changes(), before);
    }

    #[test]
    fn reopening_the_store_invalidates_consent_for_the_same_session_and_client() {
        let (dir, store, session) = test_store_with_owner();
        let redirect = "https://example.test/callback";
        let client = store
            .create_mcp_oauth_client(
                store.settings().mcp_revision,
                &session,
                "Approval",
                &[redirect.to_owned()],
            )
            .unwrap();
        let id = &client.client_id;
        let stale = consent(&store);
        drop(store);

        let reopened = AuthStore::open(dir.path()).unwrap();
        let approve = |page: &McpConsent<'_>| {
            reopened.create_mcp_oauth_code(&session, id, redirect, MCP_TOOLS_SCOPE, None, page)
        };
        assert!(matches!(approve(&stale), Err(AuthError::RevisionConflict)));
        let fresh = consent(&reopened);
        assert_ne!(fresh.revision, stale.revision);
        approve(&fresh).unwrap();
    }

    #[test]
    fn revoking_dcr_grants_cancels_pending_codes_and_allows_new_consent() {
        let (_dir, store, session) = test_store_with_owner();
        let redirect = "https://example.test/callback";
        let reg = store
            .register_dcr_oauth_client(
                store.settings().mcp_revision,
                None,
                &[redirect.to_owned()],
                None,
            )
            .unwrap();
        let verifier = "v".repeat(43);
        let challenge = pkce_s256_challenge(&verifier);
        let authorize = || {
            store
                .create_mcp_oauth_code(
                    &session,
                    &reg.client_id,
                    redirect,
                    DEFAULT_MCP_OAUTH_SCOPES,
                    Some(&challenge),
                    &consent(&store),
                )
                .unwrap()
        };
        let exchange = |code: &str| {
            store.consume_mcp_oauth_code(code, &reg.client_id, redirect, Some(&verifier), RESOURCE)
        };
        let first = authorize();
        let clients = store.list_mcp_oauth_clients().unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0].client_id, reg.client_id);
        assert_eq!(clients[0].active_token_count, 0);
        store
            .lock_conn()
            .unwrap()
            .execute(
                "UPDATE mcp_oauth_codes SET expires_at = ?1",
                [Utc::now().timestamp()],
            )
            .unwrap();
        assert!(store.list_mcp_oauth_clients().unwrap().is_empty());
        assert_eq!(exchange(&first).unwrap_err(), OAuthTokenError::InvalidGrant);
        let issued = exchange(&authorize()).unwrap();
        let pending = authorize();
        assert!(
            store
                .revoke_mcp_oauth_client(&session, &reg.client_id)
                .unwrap()
        );
        assert!(
            !store
                .revoke_mcp_oauth_client(&session, &reg.client_id)
                .unwrap()
        );
        assert!(store.list_mcp_oauth_clients().unwrap().is_empty());
        assert_eq!(
            exchange(&pending).unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
        assert_eq!(
            store
                .verify_mcp_oauth_access_token(&issued.access_token, RESOURCE)
                .unwrap(),
            VerifyMcpOAuthTokenOutcome::Invalid
        );
        assert_eq!(
            store
                .exchange_mcp_oauth_refresh_token(
                    issued.refresh_token.as_deref().unwrap(),
                    &reg.client_id,
                    None,
                    RESOURCE
                )
                .unwrap_err(),
            OAuthTokenError::InvalidGrant
        );
        assert!(exchange(&authorize()).is_ok());
    }

    #[test]
    fn failed_token_insert_rolls_back_code_consumption_and_refresh_rotation() {
        let (_dir, store, session) = test_store_with_owner();
        let redirect = "https://example.test/callback";
        let client = store
            .create_mcp_oauth_client(
                store.settings().mcp_revision,
                &session,
                "Manual",
                &[redirect.to_owned()],
            )
            .unwrap();
        let code = store
            .create_mcp_oauth_code(
                &session,
                &client.client_id,
                redirect,
                DEFAULT_MCP_OAUTH_SCOPES,
                None,
                &consent(&store),
            )
            .unwrap();
        let exchange =
            || store.consume_mcp_oauth_code(&code, &client.client_id, redirect, None, RESOURCE);
        let block_insert = || {
            store
                .lock_conn()
                .unwrap()
                .execute_batch(
                    "CREATE TEMP TRIGGER fail_refresh BEFORE INSERT ON mcp_oauth_refresh_tokens
                     BEGIN SELECT RAISE(ABORT, 'simulated insert failure'); END;",
                )
                .unwrap()
        };
        let unblock_insert = || {
            store
                .lock_conn()
                .unwrap()
                .execute_batch("DROP TRIGGER fail_refresh")
                .unwrap()
        };

        block_insert();
        assert!(matches!(exchange(), Err(OAuthTokenError::Internal(_))));
        assert_eq!(
            store.list_mcp_oauth_clients().unwrap()[0].active_token_count,
            0
        );
        unblock_insert();
        let issued = exchange().unwrap();
        let refresh = || {
            store.exchange_mcp_oauth_refresh_token(
                issued.refresh_token.as_deref().unwrap(),
                &client.client_id,
                None,
                RESOURCE,
            )
        };
        block_insert();
        assert!(matches!(refresh(), Err(OAuthTokenError::Internal(_))));
        assert_eq!(
            store.list_mcp_oauth_clients().unwrap()[0].active_token_count,
            2
        );
        unblock_insert();
        assert!(refresh().is_ok());
    }
}
