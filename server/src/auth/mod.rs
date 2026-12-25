//! Central authentication store (`/data/auth/mailx-auth.sqlite3`), pluggable
//! Local (Argon2id + TOTP + recovery codes + persistent rate-limiting) and OIDC
//! identity bindings, browser session management, CSRF/Origin validation, and
//! per-user Remote MCP token management.

mod local;
pub(crate) use local::LocalProof;
pub mod mcp_oauth;
pub mod oidc;
pub mod totp;

use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Mutex;

use argon2::password_hash::SaltString;
use argon2::password_hash::rand_core::OsRng;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use chrono::Utc;
use hkdf::Hkdf;
use http::{HeaderMap, Method, header};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::config::ServerConfig;

pub const SESSION_COOKIE_NAME: &str = "mailx_web_session";
pub const OIDC_TX_COOKIE_NAME: &str = "mailx_oidc_tx";
const LOCAL_PROVIDER: &str = "local";
const SESSION_TTL_SECS: i64 = 12 * 3600;
const REMEMBERED_SESSION_TTL_SECS: i64 = 30 * 86_400;
const OIDC_TX_TTL_SECS: i64 = 300;
const PENDING_SETUP_TTL_SECS: i64 = 15 * 60;
const MAX_PENDING_SETUPS: usize = 16;
const MAX_PENDING_SETUP_TOTP_ATTEMPTS: u8 = 5;
const AUTH_ACTIVITY_WRITE_INTERVAL_SECS: i64 = 60;
const AUDIT_LOG_RETENTION_SECS: i64 = 90 * 86_400;
const RATE_LIMIT_BASE_SECS: i64 = 2;
const RATE_LIMIT_MAX_SECS: i64 = 900;
const RATE_LIMIT_PAIR_THRESHOLD: i64 = 5;
const RATE_LIMIT_ACCOUNT_THRESHOLD: i64 = 10;
const TOTP_ENC_PREFIX: &str = "enc:v1:";
const TOTP_HKDF_INFO: &[u8] = b"mailx-auth-totp-v1";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthUser {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub role: String,
    pub provider: String,
    pub totp_enabled: bool,
}

impl AuthUser {
    pub(crate) fn is_local(&self) -> bool {
        self.provider == LOCAL_PROVIDER
    }
}

#[derive(Clone, Debug)]
pub struct ValidatedSession {
    pub(crate) session_hash: String,
    pub expires_at: i64,
    pub csrf_token: String,
    pub user: AuthUser,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedSession {
    pub cookie_value: String,
    pub csrf_token: String,
    pub user: AuthUser,
    pub expires_at: i64,
}

impl CreatedSession {
    pub(crate) fn validated(&self) -> ValidatedSession {
        ValidatedSession {
            session_hash: sha256_hex(&self.cookie_value),
            expires_at: self.expires_at,
            csrf_token: self.csrf_token.clone(),
            user: self.user.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedLocalSetup {
    pub prepare_token: String,
    pub email: String,
    pub display_name: String,
    pub totp_secret: String,
    pub otpauth_uri: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSetupResult {
    pub session: AuthSessionResponse,
    pub totp_secret: Option<String>,
    pub otpauth_uri: Option<String>,
    pub recovery_codes_version: Option<String>,
    pub recovery_codes: Vec<String>,
}

/// A fingerprint of the whole batch, independent of which codes have been used.
/// A replacement can occur within the same second as the original issuance.
pub(crate) fn recovery_codes_version(codes: &[String]) -> Option<String> {
    let mut hashes: Vec<_> = codes
        .iter()
        .map(|code| sha256_hex(&totp::normalize_recovery_code(code)))
        .collect();
    hashes.sort_unstable();
    (!hashes.is_empty()).then(|| sha256_hex(&hashes.concat()))
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthSessionResponse {
    pub expires_at: Option<i64>,
    pub authenticated: bool,
    pub auth_mode: String,
    pub oidc_enabled: bool,
    pub oidc_provider_name: Option<String>,
    pub local_enabled: bool,
    pub setup_required: bool,
    pub remote_mcp_enabled: bool,
    #[serde(rename = "mcpOAuthMode")]
    pub mcp_oauth_mode: &'static str,
    #[serde(rename = "mcpOAuthDcrEnabled")]
    pub mcp_oauth_dcr_enabled: bool,
    #[serde(rename = "mcpOAuthDcrAllowedHosts")]
    pub mcp_oauth_dcr_allowed_hosts: Vec<String>,
    pub allow_private_outbound: bool,
    pub allowed_private_hosts: Vec<String>,
    pub allow_custom_proxies: bool,
    pub body_origin: String,
    pub csrf_token: Option<String>,
    pub user: Option<AuthUser>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branding: Option<crate::web_branding::WebBrandingDto>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpTokenSummary {
    pub id: String,
    pub name: String,
    pub token_prefix: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedMcpToken {
    pub token: String,
    pub item: McpTokenSummary,
}

#[derive(Clone, Debug)]
pub struct OidcTxState {
    pub nonce: String,
    pub code_verifier: String,
    pub return_to: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AuthError {
    SetupUnavailable,
    InvalidPrepareToken,
    InvalidCredentials,
    TotpRequired,
    InvalidTotp,
    RateLimited { retry_after_secs: i64 },
    AccountDisabled,
    Unauthenticated,
    CsrfInvalid,
    Validation(String),
    Internal(String),
}

impl AuthError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::SetupUnavailable => "setup_unavailable",
            Self::InvalidPrepareToken => "invalid_prepare_token",
            Self::InvalidCredentials => "invalid_credentials",
            Self::TotpRequired => "totp_required",
            Self::InvalidTotp => "invalid_totp",
            Self::RateLimited { .. } => "rate_limited",
            Self::AccountDisabled => "account_disabled",
            Self::Unauthenticated => "unauthenticated",
            Self::CsrfInvalid => "csrf_invalid",
            Self::Validation(_) => "validation",
            Self::Internal(_) => "internal",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::SetupUnavailable => "Local administrator setup is unavailable.".to_owned(),
            Self::InvalidPrepareToken => {
                "Two-factor verification has expired or is invalid. Start again.".to_owned()
            }
            Self::InvalidCredentials => "Invalid email or password.".to_owned(),
            Self::TotpRequired => "Two-factor verification code is required.".to_owned(),
            Self::InvalidTotp => "Invalid two-factor code or recovery code.".to_owned(),
            Self::RateLimited { retry_after_secs } => {
                format!("Too many requests. Try again in {retry_after_secs}s.")
            }
            Self::AccountDisabled => "This account has been disabled.".to_owned(),
            Self::Unauthenticated => "Authentication required.".to_owned(),
            Self::CsrfInvalid => "Cross-site request validation failed.".to_owned(),
            Self::Validation(msg) => msg.clone(),
            Self::Internal(msg) => msg.clone(),
        }
    }
}

struct PendingAdminSetup {
    email: String,
    display_name: String,
    password_hash: String,
    totp_secret: Zeroizing<String>,
    otpauth_uri: String,
    expires_at: i64,
    failed_attempts: u8,
}

pub struct AuthStore {
    totp_master_key: Option<Zeroizing<[u8; 32]>>,
    conn: Mutex<Connection>,
    session_changes: tokio::sync::watch::Sender<()>,
    pending_enrollments: Mutex<HashMap<String, local::PendingEnrollment>>,
    pending_setups: Mutex<HashMap<String, PendingAdminSetup>>,
}

impl AuthStore {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        Self::open_with_key(data_dir, None)
    }

    pub fn open_with_key(data_dir: &Path, master_key: Option<&[u8; 32]>) -> Result<Self, String> {
        let auth_dir = data_dir.join("auth");
        fs::create_dir_all(&auth_dir).map_err(|e| {
            format!(
                "failed to create auth directory '{}': {e}",
                auth_dir.display()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&auth_dir, fs::Permissions::from_mode(0o700));
        }
        let db_path = auth_dir.join("mailx-auth.sqlite3");
        let conn = Connection::open(&db_path)
            .map_err(|e| format!("failed to open auth sqlite '{}': {e}", db_path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| format!("pragma journal_mode WAL: {e}"))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| format!("pragma synchronous NORMAL: {e}"))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| format!("pragma foreign_keys ON: {e}"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("busy_timeout: {e}"))?;

        init_schema(&conn)?;

        Ok(Self {
            totp_master_key: master_key.map(|k| Zeroizing::new(*k)),
            conn: Mutex::new(conn),
            session_changes: tokio::sync::watch::Sender::new(()),
            pending_enrollments: Mutex::new(HashMap::new()),
            pending_setups: Mutex::new(HashMap::new()),
        })
    }

    pub fn ready_check(&self) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "auth store mutex poisoned".to_owned())?;
        let one: i64 = conn
            .query_row("SELECT 1", [], |row| row.get(0))
            .map_err(|e| format!("auth sqlite check failed: {e}"))?;
        if one == 1 {
            Ok(())
        } else {
            Err("unexpected sqlite probe value".to_owned())
        }
    }

    pub fn has_local_admin(&self) -> Result<bool, AuthError> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row("SELECT COUNT(1) FROM local_credentials", [], |r| r.get(0))
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        Ok(count > 0)
    }

    // OIDC can provision the first user while a local setup is in progress.
    fn users_empty(conn: &Connection) -> Result<bool, AuthError> {
        conn.query_row("SELECT NOT EXISTS(SELECT 1 FROM users)", [], |r| r.get(0))
            .map_err(|e| AuthError::Internal(e.to_string()))
    }

    pub(crate) fn setup_available(&self) -> Result<bool, AuthError> {
        let conn = self.lock_conn()?;
        Self::users_empty(&conn)
    }

    fn require_setup_available(&self) -> Result<(), AuthError> {
        if !self.setup_available()? {
            return Err(AuthError::SetupUnavailable);
        }
        Ok(())
    }

    fn available_setup_slots(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, HashMap<String, PendingAdminSetup>>, AuthError> {
        let mut pending = self
            .pending_setups
            .lock()
            .map_err(|_| AuthError::Internal("pending setups mutex poisoned".to_owned()))?;
        let now = Utc::now().timestamp();
        pending.retain(|_, item| item.expires_at > now);
        if pending.len() >= MAX_PENDING_SETUPS {
            return Err(AuthError::RateLimited {
                retry_after_secs: pending
                    .values()
                    .map(|item| item.expires_at - now)
                    .min()
                    .unwrap_or(PENDING_SETUP_TTL_SECS),
            });
        }
        Ok(pending)
    }

    /// Stage the administrator until the user verifies the new TOTP secret.
    pub fn prepare_local_admin_setup(
        &self,
        email: &str,
        display_name: &str,
        password: &str,
        issuer_label: &str,
    ) -> Result<PreparedLocalSetup, AuthError> {
        self.require_setup_available()?;
        let normalized_email = normalize_email(email)?;
        validate_password(password)?;
        let clean_name = normalize_display_name(display_name, &normalized_email);

        // Reject a full queue before hashing. Recheck under the insertion lock afterwards.
        drop(self.available_setup_slots()?);
        let password_hash = hash_password_argon2id(password)?;
        let totp_secret = totp::generate_totp_secret_base32().map_err(AuthError::Internal)?;
        let otpauth_uri = totp::build_otpauth_uri(issuer_label, &normalized_email, &totp_secret);
        let prepare_token = random_url_token(32).map_err(AuthError::Internal)?;
        let now = Utc::now().timestamp();

        let mut pending = self.available_setup_slots()?;
        // Another request may have created the administrator during password hashing.
        self.require_setup_available()?;
        pending.insert(
            prepare_token.clone(),
            PendingAdminSetup {
                email: normalized_email.clone(),
                display_name: clean_name.clone(),
                password_hash,
                totp_secret: Zeroizing::new(totp_secret.clone()),
                otpauth_uri: otpauth_uri.clone(),
                expires_at: now + PENDING_SETUP_TTL_SECS,
                failed_attempts: 0,
            },
        );

        Ok(PreparedLocalSetup {
            prepare_token,
            email: normalized_email,
            display_name: clean_name,
            totp_secret,
            otpauth_uri,
        })
    }

    /// Verify the staged secret and create the administrator and first session atomically.
    pub fn complete_local_admin_setup(
        &self,
        prepare_token: &str,
        totp_code: &str,
    ) -> Result<(CreatedSession, String, String, Vec<String>), AuthError> {
        let trimmed_prepare = prepare_token.trim();
        let trimmed_code = totp_code.trim();
        if trimmed_prepare.is_empty() {
            return Err(AuthError::InvalidPrepareToken);
        }
        if trimmed_code.is_empty() {
            return Err(AuthError::TotpRequired);
        }

        let now = Utc::now().timestamp();
        let (email, display_name, password_hash, totp_secret, otpauth_uri, matched_step) = {
            let mut pending = self
                .pending_setups
                .lock()
                .map_err(|_| AuthError::Internal("pending setups mutex poisoned".to_owned()))?;
            self.require_setup_available()?;
            pending.retain(|_, item| item.expires_at > now);
            let Some(entry) = pending.get_mut(trimmed_prepare) else {
                return Err(AuthError::InvalidPrepareToken);
            };
            let Some(step) =
                totp::verify_totp_step(&entry.totp_secret, trimmed_code, now.max(0) as u64, None)
            else {
                entry.failed_attempts = entry.failed_attempts.saturating_add(1);
                if entry.failed_attempts >= MAX_PENDING_SETUP_TOTP_ATTEMPTS {
                    pending.remove(trimmed_prepare);
                }
                return Err(AuthError::InvalidTotp);
            };
            // Keep this QR code usable if the transaction rolls back. A successful
            // commit closes registration and clears all pending setups.
            (
                entry.email.clone(),
                entry.display_name.clone(),
                entry.password_hash.clone(),
                entry.totp_secret.to_string(),
                entry.otpauth_uri.clone(),
                step,
            )
        };

        let (session, recovery_codes) = self.create_local_admin(
            &email,
            &display_name,
            &password_hash,
            Some(&totp_secret),
            Some(matched_step),
        )?;
        Ok((session, totp_secret, otpauth_uri, recovery_codes))
    }

    pub(crate) fn setup_password_only(
        &self,
        request: &LocalSetupRequest,
    ) -> Result<CreatedSession, AuthError> {
        self.require_setup_available()?;
        let email = normalize_email(&request.email)?;
        validate_password(&request.password)?;
        let name = normalize_display_name(&request.display_name, &email);
        let hash = hash_password_argon2id(&request.password)?;
        let (created, _) = self.create_local_admin(&email, &name, &hash, None, None)?;
        Ok(created)
    }

    fn create_local_admin(
        &self,
        email: &str,
        display_name: &str,
        password_hash: &str,
        secret: Option<&str>,
        matched_step: Option<i64>,
    ) -> Result<(CreatedSession, Vec<String>), AuthError> {
        let user_id = Uuid::new_v4().hyphenated().to_string();
        let now = Utc::now().timestamp();
        let result = {
            let mut conn = self.lock_conn()?;
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| AuthError::Internal(e.to_string()))?;
            if !Self::users_empty(&tx)? {
                return Err(AuthError::SetupUnavailable);
            }

            tx.execute(
                "INSERT INTO users (id, email, display_name, role, status, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'admin', 'active', ?4, ?4)",
                params![user_id, email, display_name, now],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;

            tx.execute(
                "INSERT INTO auth_identities (provider, subject, user_id, email, created_at, updated_at)
                 VALUES ('local', ?1, ?2, ?1, ?3, ?3)",
                params![email, user_id, now],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;

            let stored = secret
                .map(|value| self.encrypt_totp_secret(&user_id, value))
                .transpose()?;
            tx.execute(
                "INSERT INTO local_credentials (user_id, email, password_hash, totp_secret, totp_enabled, last_totp_step, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![user_id, email, password_hash, stored, secret.is_some(), matched_step, now],
            ).map_err(|e| AuthError::Internal(e.to_string()))?;
            let codes = if secret.is_some() {
                Self::replace_recovery_codes(&tx, &user_id, now)?
            } else {
                Vec::new()
            };
            record_audit_tx(&tx, Some(&user_id), "local_admin_setup", "{}")?;
            let session =
                Self::issue_session_at(&tx, &user_id, LOCAL_PROVIDER, now, now + SESSION_TTL_SECS)?;
            tx.commit()
                .map_err(|e| AuthError::Internal(e.to_string()))?;
            (session, codes)
        };
        if let Ok(mut pending) = self.pending_setups.lock() {
            pending.clear();
        }
        Ok(result)
    }

    pub fn setup_local_admin(
        &self,
        email: &str,
        display_name: &str,
        password: &str,
        issuer_label: &str,
    ) -> Result<(CreatedSession, String, String, Vec<String>), AuthError> {
        self.require_setup_available()?;
        let normalized_email = normalize_email(email)?;
        validate_password(password)?;
        let clean_name = normalize_display_name(display_name, &normalized_email);

        let password_hash = hash_password_argon2id(password)?;
        let totp_secret = totp::generate_totp_secret_base32().map_err(AuthError::Internal)?;
        let otpauth_uri = totp::build_otpauth_uri(issuer_label, &normalized_email, &totp_secret);
        let (session, recovery_codes) = self.create_local_admin(
            &normalized_email,
            &clean_name,
            &password_hash,
            Some(&totp_secret),
            None,
        )?;
        Ok((session, totp_secret, otpauth_uri, recovery_codes))
    }

    pub fn login_or_provision_oidc(
        &self,
        subject: &str,
        email: &str,
        display_name: &str,
        role: &str,
        previous_cookie: Option<&str>,
    ) -> Result<CreatedSession, AuthError> {
        let user_id =
            self.resolve_or_provision_oidc_user(subject, email, display_name, role, true)?;

        if let Some(prev) = previous_cookie {
            self.revoke_session_cookie(prev)?;
        }
        self.issue_session(&user_id, "oidc")
    }

    pub fn resolve_or_provision_oidc_user(
        &self,
        subject: &str,
        email: &str,
        display_name: &str,
        role: &str,
        record_login_audit: bool,
    ) -> Result<String, AuthError> {
        let sub = subject.trim();
        if sub.is_empty() || sub.len() > 512 {
            return Err(AuthError::Validation("invalid OIDC subject".to_owned()));
        }
        let clean_email = if email.trim().is_empty() {
            format!(
                "oidc-{}@users.invalid",
                sha256_hex(sub).chars().take(16).collect::<String>()
            )
        } else {
            email.trim().to_ascii_lowercase()
        };
        let clean_name = normalize_display_name(display_name, &clean_email);
        let clean_role = if role.trim().is_empty() {
            "user"
        } else {
            role.trim()
        };
        let now = Utc::now().timestamp();

        let user_id = {
            let mut conn = self.lock_conn()?;
            let tx = conn
                .transaction()
                .map_err(|e| AuthError::Internal(e.to_string()))?;

            let mut existing: Option<(String, String, String, String, String)> = tx
                .query_row(
                    "SELECT ai.user_id, u.status, u.email, u.display_name, u.role
                     FROM auth_identities ai
                     JOIN users u ON u.id = ai.user_id
                     WHERE ai.provider = 'oidc' AND ai.subject = ?1",
                    params![sub],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(|e| AuthError::Internal(e.to_string()))?;

            if existing.is_none()
                && let Some((_issuer_prefix, legacy_sub)) = sub.rsplit_once('|')
                && !legacy_sub.is_empty()
            {
                let legacy: Option<(String, String, String, String, String)> = tx
                    .query_row(
                        "SELECT ai.user_id, u.status, u.email, u.display_name, u.role
                         FROM auth_identities ai
                         JOIN users u ON u.id = ai.user_id
                         WHERE ai.provider = 'oidc' AND ai.subject = ?1",
                        params![legacy_sub],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )
                    .optional()
                    .map_err(|e| AuthError::Internal(e.to_string()))?;
                if legacy.is_some() {
                    tx.execute(
                        "UPDATE auth_identities SET subject = ?1, updated_at = ?2
                         WHERE provider = 'oidc' AND subject = ?3",
                        params![sub, now, legacy_sub],
                    )
                    .map_err(|e| AuthError::Internal(e.to_string()))?;
                    existing = legacy;
                }
            }

            let mut provisioned = false;
            let resolved_user_id = match existing {
                Some((uid, status, stored_email, stored_name, stored_role)) => {
                    if status != "active" {
                        return Err(AuthError::AccountDisabled);
                    }
                    if stored_email != clean_email
                        || stored_name != clean_name
                        || stored_role != clean_role
                    {
                        tx.execute(
                            "UPDATE users SET email = ?1, display_name = ?2, role = ?3, updated_at = ?4 WHERE id = ?5",
                            params![clean_email, clean_name, clean_role, now, uid],
                        )
                        .map_err(|e| AuthError::Internal(e.to_string()))?;
                    }
                    let identity_email: String = tx
                        .query_row(
                            "SELECT email FROM auth_identities WHERE provider = 'oidc' AND subject = ?1",
                            params![sub],
                            |r| r.get(0),
                        )
                        .map_err(|e| AuthError::Internal(e.to_string()))?;
                    if identity_email != clean_email {
                        tx.execute(
                            "UPDATE auth_identities SET email = ?1, updated_at = ?2 WHERE provider = 'oidc' AND subject = ?3",
                            params![clean_email, now, sub],
                        )
                        .map_err(|e| AuthError::Internal(e.to_string()))?;
                    }
                    uid
                }
                None => {
                    provisioned = true;
                    let uid = Uuid::new_v4().hyphenated().to_string();
                    tx.execute(
                        "INSERT INTO users (id, email, display_name, role, status, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?5)",
                        params![uid, clean_email, clean_name, clean_role, now],
                    )
                    .map_err(|e| AuthError::Internal(e.to_string()))?;
                    tx.execute(
                        "INSERT INTO auth_identities (provider, subject, user_id, email, created_at, updated_at)
                         VALUES ('oidc', ?1, ?2, ?3, ?4, ?4)",
                        params![sub, uid, clean_email, now],
                    )
                    .map_err(|e| AuthError::Internal(e.to_string()))?;
                    uid
                }
            };

            if record_login_audit || provisioned {
                let action = if record_login_audit {
                    "oidc_login"
                } else {
                    "oidc_mcp_provision"
                };
                record_audit_tx(&tx, Some(&resolved_user_id), action, "{}")?;
            }
            tx.commit()
                .map_err(|e| AuthError::Internal(e.to_string()))?;
            resolved_user_id
        };

        Ok(user_id)
    }

    pub fn issue_session(
        &self,
        user_id: &str,
        provider: &str,
    ) -> Result<CreatedSession, AuthError> {
        let conn = self.lock_conn()?;
        let now = Utc::now().timestamp();
        Self::issue_session_at(&conn, user_id, provider, now, now + SESSION_TTL_SECS)
    }

    fn issue_session_at(
        conn: &Connection,
        user_id: &str,
        provider: &str,
        now: i64,
        expires_at: i64,
    ) -> Result<CreatedSession, AuthError> {
        let cookie_value = random_url_token(32).map_err(AuthError::Internal)?;
        let csrf_token = random_url_token(32).map_err(AuthError::Internal)?;
        let session_hash = sha256_hex(&cookie_value);
        conn.execute(
            "DELETE FROM sessions WHERE expires_at <= ?1",
            params![now - 3600],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;
        conn.execute("DELETE FROM sessions WHERE revoked_at IS NOT NULL", [])
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        conn.execute(
            "INSERT INTO sessions (session_hash, user_id, provider, csrf_token, expires_at, created_at, last_seen_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![session_hash, user_id, provider, csrf_token, expires_at, now],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;

        let user = load_user_by_id(conn, user_id, provider)?;
        Ok(CreatedSession {
            cookie_value,
            csrf_token,
            user,
            expires_at,
        })
    }

    pub fn validate_session(
        &self,
        raw_cookie: &str,
    ) -> Result<Option<ValidatedSession>, AuthError> {
        self.validate_session_at(raw_cookie, Utc::now().timestamp())
    }

    fn validate_session_at(
        &self,
        raw_cookie: &str,
        now: i64,
    ) -> Result<Option<ValidatedSession>, AuthError> {
        let trimmed = raw_cookie.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let session_hash = sha256_hex(trimmed);
        let conn = self.lock_conn()?;

        let row: Option<(String, String, String, i64, String, Option<i64>)> = conn
            .query_row(
                "SELECT s.user_id, s.provider, s.csrf_token, s.expires_at, u.status, s.last_seen_at
                 FROM sessions s
                 JOIN users u ON u.id = s.user_id
                 WHERE s.session_hash = ?1 AND s.revoked_at IS NULL AND s.expires_at > ?2",
                params![session_hash, now],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| AuthError::Internal(e.to_string()))?;

        let Some((user_id, provider, csrf_token, expires_at, status, last_seen_at)) = row else {
            return Ok(None);
        };
        if status != "active" {
            return Ok(None);
        }
        if auth_activity_write_due(now, last_seen_at) {
            let _ = conn.execute(
                "UPDATE sessions SET last_seen_at = ?1 WHERE session_hash = ?2",
                params![now, session_hash],
            );
        }
        let user = load_user_by_id(&conn, &user_id, &provider)?;
        Ok(Some(ValidatedSession {
            session_hash,
            csrf_token,
            user,
            expires_at,
        }))
    }

    pub(crate) fn subscribe_session_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.session_changes.subscribe()
    }

    pub(crate) fn session_is_active(&self, hash: &str) -> Result<bool, AuthError> {
        Ok(self.with_active_session(hash, |_| ())?.is_some())
    }

    /// Keep the auth lock until a short, synchronous grant has been registered.
    /// A concurrent sign-out either observes the grant or prevents its creation.
    pub(crate) fn with_active_session<T>(
        &self,
        hash: &str,
        grant: impl FnOnce(i64) -> T,
    ) -> Result<Option<T>, AuthError> {
        let conn = self.lock_conn()?;
        let expires_at = conn
            .query_row(
                "SELECT s.expires_at FROM sessions s JOIN users u ON s.user_id = u.id
                 WHERE s.session_hash = ?1 AND s.revoked_at IS NULL
                   AND s.expires_at > ?2 AND u.status = 'active'",
                params![hash, Utc::now().timestamp()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        Ok(expires_at.map(grant))
    }

    pub fn revoke_session_cookie(&self, raw_cookie: &str) -> Result<(), AuthError> {
        let trimmed = raw_cookie.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let session_hash = sha256_hex(trimmed);
        let now = Utc::now().timestamp();
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE sessions SET revoked_at = ?1 WHERE session_hash = ?2 AND revoked_at IS NULL",
            params![now, session_hash],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;
        self.session_changes.send_replace(());
        Ok(())
    }

    pub fn save_oidc_tx_bound(
        &self,
        state: &str,
        nonce: &str,
        code_verifier: &str,
        return_to: &str,
        browser_token: Option<&str>,
    ) -> Result<(), AuthError> {
        let now = Utc::now().timestamp();
        let expires_at = now + OIDC_TX_TTL_SECS;
        let state_hash = sha256_hex(state);
        let browser_hash = browser_token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(sha256_hex);
        let conn = self.lock_conn()?;
        let _ = conn.execute(
            "DELETE FROM oidc_tx_states WHERE expires_at <= ?1",
            params![now - 60],
        );
        let _ = conn.execute(
            "DELETE FROM oidc_tx_states WHERE consumed_at IS NOT NULL",
            [],
        );
        conn.execute(
            "INSERT INTO oidc_tx_states (state_hash, nonce, code_verifier, return_to, browser_hash, expires_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![state_hash, nonce, code_verifier, return_to, browser_hash, expires_at, now],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;
        Ok(())
    }

    pub fn consume_oidc_tx_bound(
        &self,
        state: &str,
        supplied_browser_token: Option<&str>,
    ) -> Result<Option<OidcTxState>, AuthError> {
        let trimmed = state.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let state_hash = sha256_hex(trimmed);
        let now = Utc::now().timestamp();
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        let row: Option<(String, String, String, Option<String>)> = tx
            .query_row(
                "SELECT nonce, code_verifier, return_to, browser_hash
                 FROM oidc_tx_states
                 WHERE state_hash = ?1 AND consumed_at IS NULL AND expires_at > ?2",
                params![state_hash, now],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        let Some((nonce, code_verifier, return_to, expected_browser_hash)) = row else {
            return Ok(None);
        };
        // Verify browser cookie binding before marking `consumed_at` so cross-browser
        // probes or link-preview bots without the cookie cannot burn pending login state.
        if let Some(expected_hash) = expected_browser_hash {
            let supplied = supplied_browser_token.map(str::trim).unwrap_or("");
            if supplied.is_empty()
                || !bool::from(
                    sha256_hex(supplied)
                        .as_bytes()
                        .ct_eq(expected_hash.as_bytes()),
                )
            {
                return Ok(None);
            }
        }
        let updated = tx
            .execute(
                "UPDATE oidc_tx_states SET consumed_at = ?1 WHERE state_hash = ?2 AND consumed_at IS NULL",
                params![now, state_hash],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        if updated != 1 {
            return Ok(None);
        }
        tx.commit()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        Ok(Some(OidcTxState {
            nonce,
            code_verifier,
            return_to,
        }))
    }

    fn replace_recovery_codes(
        tx: &rusqlite::Transaction<'_>,
        user_id: &str,
        now: i64,
    ) -> Result<Vec<String>, AuthError> {
        let codes = totp::generate_recovery_codes().map_err(AuthError::Internal)?;
        tx.execute(
            "DELETE FROM totp_recovery_codes WHERE user_id = ?1",
            params![user_id],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;
        for code in &codes {
            let code_hash = sha256_hex(&totp::normalize_recovery_code(code));
            tx.execute(
                "INSERT INTO totp_recovery_codes (user_id, code_hash, created_at)
                 VALUES (?1, ?2, ?3)",
                params![user_id, code_hash, now],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        }
        Ok(codes)
    }

    pub fn remaining_recovery_code_count(&self, user_id: &str) -> Result<u32, AuthError> {
        self.lock_conn()?
            .query_row(
                "SELECT COUNT(*) FROM totp_recovery_codes WHERE user_id = ?1 AND used_at IS NULL",
                [user_id],
                |row| row.get(0),
            )
            .map_err(|err| AuthError::Internal(err.to_string()))
    }

    pub(crate) fn totp_status(
        &self,
        session: &ValidatedSession,
    ) -> Result<(bool, u32, Option<String>), AuthError> {
        // One snapshot for the session, factor and batch, including a batch
        // whose last code has already been consumed.
        let conn = self.lock_conn()?;
        let (enabled, remaining, batch): (bool, u32, Option<String>) = conn.query_row(
            "SELECT COALESCE(c.totp_enabled, 0), COUNT(r.code_hash) FILTER (WHERE r.used_at IS NULL),
                    group_concat(r.code_hash, '' ORDER BY r.code_hash)
             FROM sessions s JOIN users u ON u.id = s.user_id
             LEFT JOIN local_credentials c ON c.user_id = s.user_id
             LEFT JOIN totp_recovery_codes r ON r.user_id = s.user_id
             WHERE s.session_hash = ?1 AND s.revoked_at IS NULL AND s.expires_at > ?2 AND u.status = 'active'
             GROUP BY s.session_hash, c.totp_enabled",
            params![session.session_hash, Utc::now().timestamp()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional().map_err(|e| AuthError::Internal(e.to_string()))?
            .ok_or(AuthError::Unauthenticated)?;
        Ok((enabled, remaining, batch.map(|hashes| sha256_hex(&hashes))))
    }

    pub fn create_mcp_token(
        &self,
        user_id: &str,
        name: &str,
        ttl_days: Option<u32>,
    ) -> Result<CreatedMcpToken, AuthError> {
        let clean_name = name.trim();
        if clean_name.is_empty() || clean_name.len() > 64 {
            return Err(AuthError::Validation(
                "token name must be 1..=64 characters".to_owned(),
            ));
        }
        let secret_part = random_url_token(32).map_err(AuthError::Internal)?;
        let raw_token = format!("mxmcp_{secret_part}");
        let token_prefix = raw_token.chars().take(12).collect::<String>();
        let token_hash = sha256_hex(&raw_token);
        let id = Uuid::new_v4().hyphenated().to_string();
        let now = Utc::now().timestamp();
        let expires_at = ttl_days
            .filter(|&d| d > 0)
            .map(|days| now + i64::from(days) * 86_400);

        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO mcp_tokens (id, token_hash, token_prefix, user_id, name, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, token_hash, token_prefix, user_id, clean_name, now, expires_at],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;

        Ok(CreatedMcpToken {
            token: raw_token,
            item: McpTokenSummary {
                id,
                name: clean_name.to_owned(),
                token_prefix,
                created_at: now,
                last_used_at: None,
                expires_at,
                revoked_at: None,
            },
        })
    }

    pub fn list_mcp_tokens(&self, user_id: &str) -> Result<Vec<McpTokenSummary>, AuthError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, token_prefix, created_at, last_used_at, expires_at, revoked_at
                 FROM mcp_tokens
                 WHERE user_id = ?1
                 ORDER BY created_at DESC",
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        let rows = stmt
            .query_map(params![user_id], |r| {
                Ok(McpTokenSummary {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    token_prefix: r.get(2)?,
                    created_at: r.get(3)?,
                    last_used_at: r.get(4)?,
                    expires_at: r.get(5)?,
                    revoked_at: r.get(6)?,
                })
            })
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| AuthError::Internal(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn revoke_mcp_token(&self, user_id: &str, token_id: &str) -> Result<bool, AuthError> {
        let now = Utc::now().timestamp();
        let conn = self.lock_conn()?;
        let changed = conn
            .execute(
                "UPDATE mcp_tokens SET revoked_at = ?1
                 WHERE id = ?2 AND user_id = ?3 AND revoked_at IS NULL",
                params![now, token_id.trim(), user_id],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        Ok(changed > 0)
    }

    pub fn verify_mcp_token(
        &self,
        raw_bearer: &str,
    ) -> Result<Option<(String, String)>, AuthError> {
        let trimmed = raw_bearer.trim();
        if !trimmed.starts_with("mxmcp_") {
            return Ok(None);
        }
        let token_hash = sha256_hex(trimmed);
        let now = Utc::now().timestamp();
        let conn = self.lock_conn()?;
        let row: Option<(String, String, String, Option<i64>)> = conn
            .query_row(
                "SELECT t.id, t.user_id, u.status, t.last_used_at
                 FROM mcp_tokens t
                 JOIN users u ON u.id = t.user_id
                 WHERE t.token_hash = ?1
                   AND t.revoked_at IS NULL
                   AND (t.expires_at IS NULL OR t.expires_at > ?2)",
                params![token_hash, now],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        let Some((token_id, user_id, status, last_used_at)) = row else {
            return Ok(None);
        };
        if status != "active" {
            return Ok(None);
        }
        if auth_activity_write_due(now, last_used_at) {
            let _ = conn.execute(
                "UPDATE mcp_tokens SET last_used_at = ?1 WHERE id = ?2",
                params![now, token_id],
            );
        }
        Ok(Some((token_id, user_id)))
    }

    /// CLI maintenance subcommand: `mailx-server reset-local-admin --data-dir /data --email ...`
    /// Creates or resets the sole local administrator and revokes that user's Web sessions.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn reset_local_admin_cli(
        data_dir: &Path,
        email: &str,
        issuer_label: &str,
    ) -> Result<(String, String, String, Vec<String>), String> {
        Self::reset_local_admin_cli_with_key(data_dir, email, issuer_label, None)
    }

    pub fn reset_local_admin_cli_with_key(
        data_dir: &Path,
        email: &str,
        issuer_label: &str,
        master_key: Option<&[u8; 32]>,
    ) -> Result<(String, String, String, Vec<String>), String> {
        let store = Self::open_with_key(data_dir, master_key)?;
        let normalized_email = normalize_email(email).map_err(|e| e.message())?;
        let temp_password = random_url_token(18)?;
        let password_hash = hash_password_argon2id(&temp_password).map_err(|e| e.message())?;
        let totp_secret = totp::generate_totp_secret_base32()?;
        let otpauth_uri = totp::build_otpauth_uri(issuer_label, &normalized_email, &totp_secret);
        let now = Utc::now().timestamp();

        let mut conn = store.lock_conn().map_err(|e| e.message())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;

        // The supplied email is the new login. The original ID owns the mailbox data.
        let local_ids = tx
            .prepare("SELECT user_id FROM local_credentials LIMIT 2")
            .map_err(|e| e.to_string())?
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        let user_id = match local_ids.as_slice() {
            [uid] => {
                let stored_totp = store
                    .encrypt_totp_secret(uid, &totp_secret)
                    .map_err(|e| e.message())?;
                tx.execute(
                    "UPDATE local_credentials
                     SET email = ?1, password_hash = ?2, totp_secret = ?3, totp_enabled = 1,
                         last_totp_step = NULL, updated_at = ?4 WHERE user_id = ?5",
                    params![normalized_email, password_hash, stored_totp, now, uid],
                )
                .map_err(|e| e.to_string())?;
                tx.execute(
                    "UPDATE users SET email = ?1, role = 'admin', status = 'active', updated_at = ?2 WHERE id = ?3",
                    params![normalized_email, now, uid],
                )
                .map_err(|e| e.to_string())?;
                let updated = tx.execute(
                    "UPDATE auth_identities SET subject = ?1, email = ?1, updated_at = ?2
                     WHERE provider = 'local' AND user_id = ?3",
                    params![normalized_email, now, uid],
                ).map_err(|e| e.to_string())?;
                if updated != 1 {
                    return Err("Check the administrator's local identity before resetting it.".into());
                }
                uid.clone()
            }
            [] => {
                let uid = Uuid::new_v4().hyphenated().to_string();
                let stored_totp = store
                    .encrypt_totp_secret(&uid, &totp_secret)
                    .map_err(|e| e.message())?;
                let name = normalize_display_name("", &normalized_email);
                tx.execute(
                    "INSERT INTO users (id, email, display_name, role, status, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'admin', 'active', ?4, ?4)",
                    params![uid, normalized_email, name, now],
                )
                .map_err(|e| e.to_string())?;
                tx.execute(
                    "INSERT INTO auth_identities (provider, subject, user_id, email, created_at, updated_at)
                     VALUES ('local', ?1, ?2, ?1, ?3, ?3)",
                    params![normalized_email, uid, now],
                )
                .map_err(|e| e.to_string())?;
                tx.execute(
                    "INSERT INTO local_credentials (user_id, email, password_hash, totp_secret, totp_enabled, last_totp_step, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 1, NULL, ?5, ?5)",
                    params![uid, normalized_email, password_hash, stored_totp, now],
                )
                .map_err(|e| e.to_string())?;
                uid
            }
            _ => return Err("Multiple local administrators found. Check account and data ownership before resetting credentials.".into()),
        };

        let recovery_codes =
            Self::replace_recovery_codes(&tx, &user_id, now).map_err(|e| e.message())?;

        // Immediately revoke all existing sessions for this user and clear rate limits.
        tx.execute(
            "UPDATE sessions SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
            params![now, user_id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM login_rate_limits", [])
            .map_err(|e| e.to_string())?;
        record_audit_tx(&tx, Some(&user_id), "cli_reset_local_admin", "{}")
            .map_err(|e| e.message())?;
        tx.commit().map_err(|e| e.to_string())?;

        Ok((temp_password, totp_secret, otpauth_uri, recovery_codes))
    }

    fn derive_totp_cipher(&self, user_id: &str) -> Result<Option<XChaCha20Poly1305>, AuthError> {
        let Some(master) = self.totp_master_key.as_ref() else {
            return Ok(None);
        };
        let hk = Hkdf::<Sha256>::new(Some(user_id.as_bytes()), &**master);
        let mut okm = Zeroizing::new([0_u8; 32]);
        hk.expand(TOTP_HKDF_INFO, &mut *okm)
            .map_err(|_| AuthError::Internal("HKDF expand failed".to_owned()))?;
        Ok(Some(XChaCha20Poly1305::new(Key::from_slice(&*okm))))
    }

    fn encrypt_totp_secret(&self, user_id: &str, plaintext: &str) -> Result<String, AuthError> {
        let Some(cipher) = self.derive_totp_cipher(user_id)? else {
            return Ok(plaintext.to_owned());
        };
        let mut nonce_bytes = [0_u8; 24];
        getrandom::fill(&mut nonce_bytes)
            .map_err(|e| AuthError::Internal(format!("RNG error: {e}")))?;
        let ct = cipher
            .encrypt(
                XNonce::from_slice(&nonce_bytes),
                Payload {
                    msg: plaintext.as_bytes(),
                    aad: user_id.as_bytes(),
                },
            )
            .map_err(|_| AuthError::Internal("TOTP secret encryption failed".to_owned()))?;
        let mut combined = Vec::with_capacity(24 + ct.len());
        combined.extend_from_slice(&nonce_bytes);
        combined.extend_from_slice(&ct);
        Ok(format!(
            "{TOTP_ENC_PREFIX}{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(combined)
        ))
    }

    fn decrypt_totp_secret(&self, user_id: &str, stored: &str) -> Result<String, AuthError> {
        let Some(encoded) = stored.strip_prefix(TOTP_ENC_PREFIX) else {
            return Ok(stored.to_owned());
        };
        let cipher = self.derive_totp_cipher(user_id)?.ok_or_else(|| {
            AuthError::Internal("encrypted TOTP secret requires MAILX_MASTER_KEY".to_owned())
        })?;
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|_| AuthError::Internal("corrupt TOTP secret encoding".to_owned()))?;
        if raw.len() < 24 + 16 {
            return Err(AuthError::Internal(
                "truncated TOTP secret ciphertext".to_owned(),
            ));
        }
        let pt = cipher
            .decrypt(
                XNonce::from_slice(&raw[..24]),
                Payload {
                    msg: &raw[24..],
                    aad: user_id.as_bytes(),
                },
            )
            .map_err(|_| AuthError::Internal("TOTP secret decryption failed".to_owned()))?;
        String::from_utf8(pt)
            .map_err(|_| AuthError::Internal("invalid UTF-8 in TOTP secret".to_owned()))
    }

    fn check_rate_limit(conn: &Connection, rate_key: &str, now: i64) -> Result<(), AuthError> {
        let blocked_until: Option<i64> = conn
            .query_row(
                "SELECT blocked_until FROM login_rate_limits WHERE rate_key = ?1",
                params![rate_key],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        if let Some(until) = blocked_until
            && until > now
        {
            return Err(AuthError::RateLimited {
                retry_after_secs: until - now,
            });
        }
        Ok(())
    }

    fn record_login_failure(
        conn: &Connection,
        rate_key: &str,
        threshold: i64,
        now: i64,
    ) -> Result<(), AuthError> {
        conn.execute(
            "DELETE FROM login_rate_limits WHERE updated_at <= ?1 AND blocked_until <= ?2",
            params![now - 86_400, now],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;
        let current: Option<i64> = conn
            .query_row(
                "SELECT failures FROM login_rate_limits WHERE rate_key = ?1",
                params![rate_key],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        let next_failures = current.unwrap_or(0).saturating_add(1);
        let blocked_until = if next_failures >= threshold {
            let exp = u32::try_from((next_failures - threshold).min(10)).unwrap_or(0);
            let backoff =
                (RATE_LIMIT_BASE_SECS.saturating_mul(1_i64 << exp)).min(RATE_LIMIT_MAX_SECS);
            now + backoff
        } else {
            0
        };
        conn.execute(
            "INSERT INTO login_rate_limits (rate_key, failures, blocked_until, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(rate_key) DO UPDATE SET
               failures = excluded.failures,
               blocked_until = excluded.blocked_until,
               updated_at = excluded.updated_at",
            params![rate_key, next_failures, blocked_until, now],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;
        Ok(())
    }

    pub(super) fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, AuthError> {
        self.conn
            .lock()
            .map_err(|_| AuthError::Internal("auth sqlite mutex poisoned".to_owned()))
    }
}

fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS users (
            id TEXT PRIMARY KEY,
            email TEXT NOT NULL,
            display_name TEXT NOT NULL,
            role TEXT NOT NULL DEFAULT 'user',
            status TEXT NOT NULL DEFAULT 'active',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS auth_identities (
            provider TEXT NOT NULL,
            subject TEXT NOT NULL,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            email TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            PRIMARY KEY (provider, subject)
        );
        CREATE INDEX IF NOT EXISTS idx_auth_identities_user ON auth_identities(user_id);

        CREATE TABLE IF NOT EXISTS local_credentials (
            user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
            email TEXT NOT NULL UNIQUE,
            password_hash TEXT NOT NULL,
            totp_secret TEXT,
            totp_enabled INTEGER NOT NULL DEFAULT 1,
            last_totp_step INTEGER,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS totp_recovery_codes (
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            code_hash TEXT NOT NULL,
            used_at INTEGER,
            created_at INTEGER NOT NULL,
            PRIMARY KEY (user_id, code_hash)
        );

        CREATE TABLE IF NOT EXISTS sessions (
            session_hash TEXT PRIMARY KEY,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            provider TEXT NOT NULL,
            csrf_token TEXT NOT NULL,
            expires_at INTEGER NOT NULL,
            revoked_at INTEGER,
            created_at INTEGER NOT NULL,
            last_seen_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);
        CREATE INDEX IF NOT EXISTS idx_sessions_expires_at ON sessions(expires_at);
        CREATE INDEX IF NOT EXISTS idx_sessions_revoked_at ON sessions(revoked_at) WHERE revoked_at IS NOT NULL;

        CREATE TABLE IF NOT EXISTS login_rate_limits (
            rate_key TEXT PRIMARY KEY,
            failures INTEGER NOT NULL,
            blocked_until INTEGER NOT NULL DEFAULT 0,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS oidc_tx_states (
            state_hash TEXT PRIMARY KEY,
            nonce TEXT NOT NULL,
            code_verifier TEXT NOT NULL,
            return_to TEXT NOT NULL DEFAULT '/',
            browser_hash TEXT,
            expires_at INTEGER NOT NULL,
            consumed_at INTEGER,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_oidc_tx_states_expires_at ON oidc_tx_states(expires_at);
        CREATE INDEX IF NOT EXISTS idx_oidc_tx_states_consumed_at ON oidc_tx_states(consumed_at) WHERE consumed_at IS NOT NULL;

        CREATE TABLE IF NOT EXISTS mcp_tokens (
            id TEXT PRIMARY KEY,
            token_hash TEXT NOT NULL UNIQUE,
            token_prefix TEXT NOT NULL,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            last_used_at INTEGER,
            expires_at INTEGER,
            revoked_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_mcp_tokens_user ON mcp_tokens(user_id);

        CREATE TABLE IF NOT EXISTS mcp_oauth_clients (
            client_id TEXT PRIMARY KEY,
            client_secret_hash TEXT,
            client_secret_prefix TEXT,
            name TEXT NOT NULL,
            redirect_uris_json TEXT NOT NULL,
            grant_types_json TEXT NOT NULL,
            token_endpoint_auth_method TEXT NOT NULL,
            registration_source TEXT NOT NULL,
            owner_user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
            created_at INTEGER NOT NULL,
            last_used_at INTEGER,
            revoked_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_mcp_oauth_clients_owner ON mcp_oauth_clients(owner_user_id);

        CREATE TABLE IF NOT EXISTS mcp_oauth_codes (
            code_hash TEXT PRIMARY KEY,
            client_id TEXT NOT NULL REFERENCES mcp_oauth_clients(client_id) ON DELETE CASCADE,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            redirect_uri TEXT NOT NULL,
            scope TEXT NOT NULL,
            code_challenge TEXT,
            code_challenge_method TEXT,
            resource TEXT,
            expires_at INTEGER NOT NULL,
            consumed_at INTEGER,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_mcp_oauth_codes_exp ON mcp_oauth_codes(expires_at);

        CREATE TABLE IF NOT EXISTS mcp_oauth_access_tokens (
            id TEXT PRIMARY KEY,
            token_hash TEXT NOT NULL UNIQUE,
            family_id TEXT NOT NULL,
            client_id TEXT NOT NULL REFERENCES mcp_oauth_clients(client_id) ON DELETE CASCADE,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            scope TEXT NOT NULL,
            expires_at INTEGER NOT NULL,
            last_used_at INTEGER,
            revoked_at INTEGER,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_mcp_oauth_access_user ON mcp_oauth_access_tokens(user_id);
        CREATE INDEX IF NOT EXISTS idx_mcp_oauth_access_family ON mcp_oauth_access_tokens(family_id);
        CREATE INDEX IF NOT EXISTS idx_mcp_oauth_access_tokens_expires_at ON mcp_oauth_access_tokens(expires_at);
        CREATE INDEX IF NOT EXISTS idx_mcp_oauth_access_tokens_revoked_at ON mcp_oauth_access_tokens(revoked_at) WHERE revoked_at IS NOT NULL;

        CREATE TABLE IF NOT EXISTS mcp_oauth_refresh_tokens (
            id TEXT PRIMARY KEY,
            token_hash TEXT NOT NULL UNIQUE,
            family_id TEXT NOT NULL,
            client_id TEXT NOT NULL REFERENCES mcp_oauth_clients(client_id) ON DELETE CASCADE,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            scope TEXT NOT NULL,
            expires_at INTEGER NOT NULL,
            consumed_at INTEGER,
            revoked_at INTEGER,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_mcp_oauth_refresh_user ON mcp_oauth_refresh_tokens(user_id);
        CREATE INDEX IF NOT EXISTS idx_mcp_oauth_refresh_family ON mcp_oauth_refresh_tokens(family_id);
        CREATE INDEX IF NOT EXISTS idx_mcp_oauth_refresh_tokens_expires_at ON mcp_oauth_refresh_tokens(expires_at);
        CREATE INDEX IF NOT EXISTS idx_mcp_oauth_refresh_tokens_revoked_at ON mcp_oauth_refresh_tokens(revoked_at) WHERE revoked_at IS NOT NULL;

        CREATE TABLE IF NOT EXISTS audit_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id TEXT,
            action TEXT NOT NULL,
            detail_json TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_audit_log_created_at ON audit_log(created_at);
        ",
    )
    .map_err(|e| format!("initialize auth schema: {e}"))?;
    let _ = conn.execute(
        "ALTER TABLE local_credentials ADD COLUMN last_totp_step INTEGER",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE oidc_tx_states ADD COLUMN browser_hash TEXT",
        [],
    );
    Ok(())
}

fn load_user_by_id(
    conn: &Connection,
    user_id: &str,
    provider: &str,
) -> Result<AuthUser, AuthError> {
    let (email, display_name, role): (String, String, String) = conn
        .query_row(
            "SELECT email, display_name, role FROM users WHERE id = ?1",
            params![user_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;

    let totp_enabled: bool = conn
        .query_row(
            "SELECT totp_enabled FROM local_credentials WHERE user_id = ?1",
            params![user_id],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| AuthError::Internal(e.to_string()))?
        .is_some_and(|v| v != 0);

    Ok(AuthUser {
        id: user_id.to_owned(),
        email,
        display_name,
        role,
        provider: provider.to_owned(),
        totp_enabled,
    })
}

fn auth_activity_write_due(now: i64, previous: Option<i64>) -> bool {
    previous
        .is_none_or(|previous| now.saturating_sub(previous) >= AUTH_ACTIVITY_WRITE_INTERVAL_SECS)
}

pub(super) fn record_audit_tx(
    tx: &rusqlite::Transaction<'_>,
    user_id: Option<&str>,
    action: &str,
    detail_json: &str,
) -> Result<(), AuthError> {
    let now = Utc::now().timestamp();
    tx.execute(
        "INSERT INTO audit_log (user_id, action, detail_json, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![user_id, action, detail_json, now],
    )
    .map_err(|e| AuthError::Internal(e.to_string()))?;
    if let Err(error) = tx.execute(
        "DELETE FROM audit_log WHERE created_at < ?1",
        [now - AUDIT_LOG_RETENTION_SECS],
    ) {
        if tx.is_autocommit() {
            return Err(AuthError::Internal(error.to_string()));
        }
        eprintln!("[mailx-server:auth] audit log retention cleanup failed: {error}");
    }
    Ok(())
}

pub fn random_url_token(num_bytes: usize) -> Result<String, String> {
    let mut buf = vec![0_u8; num_bytes];
    getrandom::fill(&mut buf).map_err(|e| format!("RNG failure: {e}"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

pub fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    hex::encode(digest)
}

fn normalize_email(raw: &str) -> Result<String, AuthError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.len() < 3 || trimmed.len() > 254 || !trimmed.contains('@') {
        return Err(AuthError::Validation("invalid email address".to_owned()));
    }
    Ok(trimmed)
}

fn normalize_display_name(raw: &str, fallback_email: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.is_empty() {
        return trimmed.chars().take(80).collect();
    }
    fallback_email
        .split('@')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("User")
        .to_owned()
}

fn validate_password(password: &str) -> Result<(), AuthError> {
    if password.len() < 8 || password.len() > 256 {
        return Err(AuthError::Validation(
            "password must be between 8 and 256 bytes".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(not(test))]
fn password_hasher() -> Argon2<'static> {
    Argon2::default()
}

/// Fast Argon2id parameters for unit tests only; production builds always use
/// `Argon2::default()`, and `production_argon2id_default_params_roundtrip`
/// verifies the production default directly.
#[cfg(test)]
fn password_hasher() -> Argon2<'static> {
    Argon2::new(
        argon2::Algorithm::Argon2id,
        argon2::Version::V0x13,
        argon2::Params::new(1024, 1, 1, None).expect("valid test argon2 params"),
    )
}

fn hash_password_argon2id(password: &str) -> Result<String, AuthError> {
    let salt = SaltString::generate(&mut OsRng);
    password_hasher()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AuthError::Internal(format!("argon2 hash failed: {e}")))
}

fn verify_password_argon2id(password: &str, encoded_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(encoded_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for val in headers.get_all(header::COOKIE) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            let trimmed = pair.trim();
            if let Some((k, v)) = trimmed.split_once('=')
                && k.trim() == name
            {
                let v = v.trim();
                if !v.is_empty() {
                    return Some(v.to_owned());
                }
            }
        }
    }
    None
}

pub fn build_session_set_cookie(cookie_value: &str, secure: bool, max_age_secs: i64) -> String {
    build_session_cookie_for_path(cookie_value, "/api", secure, max_age_secs)
}

fn build_session_cookie_for_path(
    cookie_value: &str,
    path: &str,
    secure: bool,
    max_age_secs: i64,
) -> String {
    let mut parts = vec![
        format!("{SESSION_COOKIE_NAME}={cookie_value}"),
        format!("Path={path}"),
        "HttpOnly".to_owned(),
        "SameSite=Lax".to_owned(),
        format!("Max-Age={}", max_age_secs.max(0)),
    ];
    if secure {
        parts.push("Secure".to_owned());
    }
    parts.join("; ")
}

pub fn build_clear_session_cookie(secure: bool) -> String {
    build_session_set_cookie("", secure, 0)
}

/// Clears any legacy `Path=/` session cookie set by older server versions on logout.
pub fn build_clear_legacy_root_session_cookie(secure: bool) -> String {
    build_session_cookie_for_path("", "/", secure, 0)
}

pub fn build_oidc_tx_set_cookie(cookie_value: &str, secure: bool) -> String {
    build_oidc_tx_cookie_internal(cookie_value, secure, OIDC_TX_TTL_SECS)
}

pub fn build_clear_oidc_tx_cookie(secure: bool) -> String {
    build_oidc_tx_cookie_internal("", secure, 0)
}

fn build_oidc_tx_cookie_internal(cookie_value: &str, secure: bool, max_age_secs: i64) -> String {
    let mut parts = vec![
        format!("{OIDC_TX_COOKIE_NAME}={cookie_value}"),
        "Path=/api/v1/auth/oidc/callback".to_owned(),
        "HttpOnly".to_owned(),
        "SameSite=Lax".to_owned(),
        format!("Max-Age={}", max_age_secs.max(0)),
    ];
    if secure {
        parts.push("Secure".to_owned());
    }
    parts.join("; ")
}

/// Determines whether cookies issued for this request should carry the `Secure` attribute.
/// When explicit `MAILX_PUBLIC_ORIGIN(S)` are all HTTPS, `Secure` is always enforced.
/// In zero-config mode or mixed HTTP+HTTPS `MAILX_PUBLIC_ORIGINS`, HTTPS origins or
/// trusted-proxy `X-Forwarded-Proto: https` enable `Secure` while plain LAN HTTP stays usable.
pub fn effective_cookie_secure(
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    config: &ServerConfig,
) -> bool {
    if config.public_origin_explicit
        && !config.allowed_public_origins.is_empty()
        && config
            .allowed_public_origins
            .iter()
            .all(|origin| origin.starts_with("https://"))
    {
        return true;
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && origin.trim().starts_with("https://")
    {
        return true;
    }
    if let Some(peer_addr) = peer
        && config.is_trusted_proxy(peer_addr.ip())
        && let Some(proto) = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
        && proto
            .split(',')
            .next()
            .is_some_and(|first| first.trim().eq_ignore_ascii_case("https"))
    {
        return true;
    }
    false
}

fn origin_matches_request_host(parsed_origin: &Url, raw_host: &str) -> bool {
    if !matches!(parsed_origin.scheme(), "http" | "https") {
        return false;
    }
    let host_trimmed = raw_host.trim();
    if host_trimmed.is_empty()
        || host_trimmed.contains('/')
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

/// Validates Origin / Sec-Fetch-Site and constant-time `X-CSRF-Token` using the active
/// `ServerConfig` policy (explicit allowed origins list or zero-config same-Host matching).
pub fn verify_csrf_and_origin_for_config(
    method: &Method,
    headers: &HeaderMap,
    config: &ServerConfig,
    expected_csrf_token: Option<&str>,
) -> Result<(), AuthError> {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return Ok(());
    }

    let has_sec_fetch_site = if let Some(raw_sec) = headers.get("sec-fetch-site") {
        let sec_site = raw_sec.to_str().map_err(|_| AuthError::CsrfInvalid)?.trim();
        if !sec_site.eq_ignore_ascii_case("same-origin") && !sec_site.eq_ignore_ascii_case("none") {
            return Err(AuthError::CsrfInvalid);
        }
        true
    } else {
        false
    };

    let check_candidate = |raw: &str| -> Result<(), AuthError> {
        let parsed = Url::parse(raw.trim()).map_err(|_| AuthError::CsrfInvalid)?;
        if config.public_origin_explicit {
            let serialized = parsed.origin().ascii_serialization();
            if !config
                .allowed_public_origins
                .iter()
                .any(|allowed| allowed == &serialized)
            {
                return Err(AuthError::CsrfInvalid);
            }
            Ok(())
        } else {
            let host_header = headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .ok_or(AuthError::CsrfInvalid)?;
            if !origin_matches_request_host(&parsed, host_header) {
                return Err(AuthError::CsrfInvalid);
            }
            Ok(())
        }
    };

    if let Some(raw_origin) = headers.get(header::ORIGIN) {
        let origin_str = raw_origin.to_str().map_err(|_| AuthError::CsrfInvalid)?;
        check_candidate(origin_str)?;
    } else if !has_sec_fetch_site && let Some(raw_referer) = headers.get(header::REFERER) {
        let referer_str = raw_referer.to_str().map_err(|_| AuthError::CsrfInvalid)?;
        check_candidate(referer_str)?;
    }

    if let Some(expected) = expected_csrf_token {
        let supplied = headers
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .unwrap_or("");
        if supplied.is_empty()
            || !bool::from(
                sha256_hex(supplied)
                    .as_bytes()
                    .ct_eq(sha256_hex(expected).as_bytes()),
            )
        {
            return Err(AuthError::CsrfInvalid);
        }
    }
    Ok(())
}

/// Validates Origin / Sec-Fetch-Site and constant-time `X-CSRF-Token` for state-changing requests.
pub fn verify_csrf_and_origin(
    method: &Method,
    headers: &HeaderMap,
    public_origin: &str,
    expected_csrf_token: Option<&str>,
) -> Result<(), AuthError> {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return Ok(());
    }

    // 1. Strict Origin, Sec-Fetch-Site & Referer verification
    let has_sec_fetch_site = if let Some(raw_sec) = headers.get("sec-fetch-site") {
        let sec_site = raw_sec.to_str().map_err(|_| AuthError::CsrfInvalid)?.trim();
        if !sec_site.eq_ignore_ascii_case("same-origin") && !sec_site.eq_ignore_ascii_case("none") {
            return Err(AuthError::CsrfInvalid);
        }
        true
    } else {
        false
    };

    if let Some(raw_origin) = headers.get(header::ORIGIN) {
        let origin_str = raw_origin
            .to_str()
            .map_err(|_| AuthError::CsrfInvalid)?
            .trim();
        let parsed = Url::parse(origin_str).map_err(|_| AuthError::CsrfInvalid)?;
        if parsed.origin().ascii_serialization() != public_origin {
            return Err(AuthError::CsrfInvalid);
        }
    } else if !has_sec_fetch_site && let Some(raw_referer) = headers.get(header::REFERER) {
        let referer_str = raw_referer
            .to_str()
            .map_err(|_| AuthError::CsrfInvalid)?
            .trim();
        let parsed = Url::parse(referer_str).map_err(|_| AuthError::CsrfInvalid)?;
        if parsed.origin().ascii_serialization() != public_origin {
            return Err(AuthError::CsrfInvalid);
        }
    }

    // 2. Session-bound CSRF token verification (when authenticated session is required)
    if let Some(expected) = expected_csrf_token {
        let supplied = headers
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .unwrap_or("");
        if supplied.is_empty()
            || !bool::from(
                sha256_hex(supplied)
                    .as_bytes()
                    .ct_eq(sha256_hex(expected).as_bytes()),
            )
        {
            return Err(AuthError::CsrfInvalid);
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalSetupRequest {
    #[serde(default = "enable_totp_by_default")]
    pub enable_totp: bool,
    pub email: String,
    #[serde(default)]
    pub display_name: String,
    pub password: String,
}

fn enable_totp_by_default() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalSetupCompleteRequest {
    pub prepare_token: String,
    pub totp_code: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalLoginRequest {
    #[serde(default)]
    pub remember_me: bool,
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub totp_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateMcpTokenRequest {
    pub name: String,
    #[serde(default)]
    pub ttl_days: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_and_mcp_token_activity_writes_are_throttled() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::open(dir.path()).unwrap();
        let user_id = store
            .resolve_or_provision_oidc_user("subject", "user@example.test", "User", "user", false)
            .unwrap();
        let session = store.issue_session(&user_id, "oidc").unwrap();
        let token = store.create_mcp_token(&user_id, "test", None).unwrap();
        let changes = || store.lock_conn().unwrap().total_changes();
        let before = changes();
        assert!(
            store
                .validate_session(&session.cookie_value)
                .unwrap()
                .is_some()
        );
        assert_eq!(changes(), before);
        assert!(store.verify_mcp_token(&token.token).unwrap().is_some());
        assert_eq!(changes(), before + 1);
        assert!(
            store.list_mcp_tokens(&user_id).unwrap()[0]
                .last_used_at
                .is_some()
        );
        assert!(store.verify_mcp_token(&token.token).unwrap().is_some());
        assert_eq!(changes(), before + 1);

        let old = Utc::now().timestamp() - 60;
        {
            let conn = store.lock_conn().unwrap();
            conn.execute("UPDATE sessions SET last_seen_at = ?1", [old])
                .unwrap();
            conn.execute("UPDATE mcp_tokens SET last_used_at = ?1", [old])
                .unwrap();
        }
        let before = changes();
        assert!(
            store
                .validate_session(&session.cookie_value)
                .unwrap()
                .is_some()
        );
        assert!(store.verify_mcp_token(&token.token).unwrap().is_some());
        assert_eq!(changes(), before + 2);
    }

    #[test]
    fn auth_store_adds_expiry_indexes_and_prunes_the_audit_log_on_write() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::open(dir.path()).unwrap();
        let mut conn = store.lock_conn().unwrap();
        assert_eq!(
            conn.pragma_query_value(None, "synchronous", |row| row.get::<_, i64>(0))
                .unwrap(),
            1,
        );
        for (name, column) in [
            ("idx_sessions_expires_at", "expires_at"),
            ("idx_oidc_tx_states_expires_at", "expires_at"),
            ("idx_mcp_oauth_access_tokens_expires_at", "expires_at"),
            ("idx_mcp_oauth_refresh_tokens_expires_at", "expires_at"),
            ("idx_audit_log_created_at", "created_at"),
        ] {
            let actual: String = conn
                .query_row("SELECT name FROM pragma_index_info(?1)", [name], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(actual, column);
        }
        let cutoff = Utc::now().timestamp() - AUDIT_LOG_RETENTION_SECS;
        conn.execute(
            "INSERT INTO audit_log(action, detail_json, created_at)
             VALUES ('old', '{}', ?1), ('recent', '{}', ?2)",
            params![cutoff - 60, cutoff + 60],
        )
        .unwrap();
        let tx = conn.transaction().unwrap();
        record_audit_tx(&tx, None, "new", "{}").unwrap();
        tx.commit().unwrap();
        let mut actions = conn
            .prepare("SELECT action FROM audit_log ORDER BY id")
            .unwrap();
        let actual = actions
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(actual, ["recent", "new"]);
    }

    fn audit_actions(store: &AuthStore, user_id: &str) -> Vec<String> {
        let conn = store.lock_conn().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT action FROM audit_log
                 WHERE user_id = ?1
                 ORDER BY id",
            )
            .unwrap();
        stmt.query_map(params![user_id], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn oidc_resolution_updates_only_changed_fields_and_audits_provision() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::open(dir.path()).unwrap();
        let user_id = store
            .resolve_or_provision_oidc_user(
                "subject-one",
                "one@example.test",
                "User One",
                "member",
                false,
            )
            .unwrap();
        assert_eq!(
            audit_actions(&store, &user_id),
            vec!["oidc_mcp_provision".to_owned()]
        );

        let stored_timestamp: i64 = {
            let conn = store.lock_conn().unwrap();
            conn.query_row(
                "SELECT updated_at FROM users WHERE id = ?1",
                params![user_id],
                |r| r.get(0),
            )
            .unwrap()
        };
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(
            store
                .resolve_or_provision_oidc_user(
                    "subject-one",
                    "one@example.test",
                    "User One",
                    "member",
                    false,
                )
                .unwrap(),
            user_id
        );
        let unchanged_timestamp: i64 = {
            let conn = store.lock_conn().unwrap();
            conn.query_row(
                "SELECT updated_at FROM users WHERE id = ?1",
                params![user_id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(stored_timestamp, unchanged_timestamp);
        assert_eq!(
            audit_actions(&store, &user_id),
            vec!["oidc_mcp_provision".to_owned()]
        );

        store
            .resolve_or_provision_oidc_user(
                "subject-one",
                "renamed@example.test",
                "Renamed",
                "admin",
                true,
            )
            .unwrap();
        assert_eq!(
            audit_actions(&store, &user_id),
            vec!["oidc_mcp_provision".to_owned(), "oidc_login".to_owned()]
        );
        let (email, name, role, status): (String, String, String, String) = {
            let conn = store.lock_conn().unwrap();
            conn.query_row(
                "SELECT email, display_name, role, status FROM users WHERE id = ?1",
                params![user_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
        };
        assert_eq!(email, "renamed@example.test");
        assert_eq!(name, "Renamed");
        assert_eq!(role, "admin");
        assert_eq!(status, "active");
        let identity_email: String = {
            let conn = store.lock_conn().unwrap();
            conn.query_row(
                "SELECT email FROM auth_identities
                 WHERE provider = 'oidc' AND subject = 'subject-one'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(identity_email, "renamed@example.test");

        disable_user_in_store(&store, &user_id);
        assert_eq!(
            store
                .resolve_or_provision_oidc_user(
                    "subject-one",
                    "renamed@example.test",
                    "Renamed",
                    "admin",
                    false,
                )
                .unwrap_err(),
            AuthError::AccountDisabled
        );
    }

    fn disable_user_in_store(store: &AuthStore, user_id: &str) {
        let conn = store.lock_conn().unwrap();
        conn.execute(
            "UPDATE users SET status = 'disabled' WHERE id = ?1",
            params![user_id],
        )
        .unwrap();
    }

    #[test]
    fn administrator_setup_can_retry_the_same_enrollment_after_a_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::open(dir.path()).unwrap();
        let prepared = store
            .prepare_local_admin_setup("admin@example.test", "Admin", "example passphrase", "MailX")
            .unwrap();
        let complete = || {
            let code = totp::compute_totp_at(&prepared.totp_secret, Utc::now().timestamp() as u64)
                .unwrap();
            store.complete_local_admin_setup(&prepared.prepare_token, &code)
        };
        store
            .lock_conn()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER fail_first_session BEFORE INSERT ON sessions
             BEGIN SELECT RAISE(ABORT, 'session write failed'); END;",
            )
            .unwrap();
        assert!(matches!(complete(), Err(AuthError::Internal(_))));
        assert!(!store.has_local_admin().unwrap());
        store
            .lock_conn()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_first_session")
            .unwrap();
        let (session, _, _, codes) = complete().unwrap();
        assert_eq!(session.user.role, "admin");
        assert_eq!(codes.len(), 8);
        assert!(store.pending_setups.lock().unwrap().is_empty());
        assert_eq!(complete().unwrap_err(), AuthError::SetupUnavailable);
    }

    #[test]
    fn reset_renames_the_original_administrator_and_keeps_oidc_separate() {
        let dir = tempfile::tempdir().unwrap();
        let key = [8; 32];
        let store = AuthStore::open_with_key(dir.path(), Some(&key)).unwrap();
        let email = "admin@example.test";
        let next = "updated@example.test";
        let oidc = store
            .login_or_provision_oidc("subject", next, "Other", "user", None)
            .unwrap();
        let reset = |addr| {
            AuthStore::reset_local_admin_cli_with_key(dir.path(), addr, "MailX", Some(&key))
                .unwrap()
        };
        let (old_password, _, _, old_codes) = reset(email);
        let old = store
            .login_local_with_lifetime(
                email,
                &old_password,
                Some(&old_codes[0]),
                "test",
                None,
                true,
            )
            .unwrap();
        let (new_password, _, _, codes) = reset(next);
        assert!(store.validate_session(&old.cookie_value).unwrap().is_none());
        assert!(
            store
                .validate_session(&oidc.cookie_value)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            store
                .login_local(email, &old_password, Some(&old_codes[1]), "test", None)
                .unwrap_err(),
            AuthError::InvalidCredentials
        );
        assert_eq!(
            store
                .login_local(next, &new_password, Some(&old_codes[1]), "test", None)
                .unwrap_err(),
            AuthError::InvalidTotp
        );
        let current = store
            .login_local(next, &new_password, Some(&codes[0]), "test", None)
            .unwrap();
        assert_eq!(current.user.id, old.user.id);
        assert_eq!(current.user.email, next);
        let conn = store.lock_conn().unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM local_credentials", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let identity: (String, String) = conn.query_row(
            "SELECT subject, email FROM auth_identities WHERE provider = 'local' AND user_id = ?1",
            [old.user.id], |r| Ok((r.get(0)?, r.get(1)?)),
        ).unwrap();
        assert_eq!(identity, (next.into(), next.into()));
    }

    #[test]
    fn reset_rejects_ambiguous_legacy_administrators_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::open(dir.path()).unwrap();
        let email = "admin@example.test";
        let (session, _, _, codes) = store
            .setup_local_admin(email, "Admin", "example passphrase", "MailX")
            .unwrap();
        store.lock_conn().unwrap().execute_batch(
            "INSERT INTO users VALUES ('legacy', 'legacy@example.test', 'Legacy', 'admin', 'active', 0, 0);
             INSERT INTO local_credentials (user_id, email, password_hash, created_at, updated_at)
             VALUES ('legacy', 'legacy@example.test', 'legacy', 0, 0);",
        ).unwrap();
        let error = AuthStore::reset_local_admin_cli(dir.path(), email, "MailX").unwrap_err();
        assert!(error.contains("Multiple local administrators"));
        assert!(
            store
                .validate_session(&session.cookie_value)
                .unwrap()
                .is_some()
        );
        store
            .login_local(email, "example passphrase", Some(&codes[0]), "test", None)
            .unwrap();
    }

    #[test]
    fn local_setup_login_totp_recovery_and_cli_reset_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::open(dir.path()).unwrap();
        assert!(!store.has_local_admin().unwrap());

        let (created, secret, _uri, recovery) = store
            .setup_local_admin(
                "admin@example.test",
                "Admin",
                "CorrectHorseBattery1!",
                "MailX",
            )
            .unwrap();
        assert!(store.has_local_admin().unwrap());
        assert_eq!(recovery.len(), 8);

        let validated = store
            .validate_session(&created.cookie_value)
            .unwrap()
            .unwrap();
        assert_eq!(validated.user.email, "admin@example.test");

        // Second setup attempt must be rejected permanently.
        assert_eq!(
            store
                .setup_local_admin(
                    "other@example.test",
                    "Other",
                    "CorrectHorseBattery1!",
                    "MailX"
                )
                .unwrap_err(),
            AuthError::SetupUnavailable
        );

        // Login with TOTP code succeeds.
        let code = totp::compute_totp_at(&secret, Utc::now().timestamp().max(0) as u64).unwrap();
        let session2 = store
            .login_local(
                "admin@example.test",
                "CorrectHorseBattery1!",
                Some(&code),
                "127.0.0.1",
                Some(&created.cookie_value),
            )
            .unwrap();
        // Previous session rotated/revoked
        assert!(
            store
                .validate_session(&created.cookie_value)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .validate_session(&session2.cookie_value)
                .unwrap()
                .is_some()
        );

        // Login with one-time recovery code succeeds once and cannot be replayed.
        let session3 = store
            .login_local(
                "admin@example.test",
                "CorrectHorseBattery1!",
                Some(&recovery[0]),
                "127.0.0.1",
                None,
            )
            .unwrap();
        assert!(
            store
                .validate_session(&session3.cookie_value)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            store
                .login_local(
                    "admin@example.test",
                    "CorrectHorseBattery1!",
                    Some(&recovery[0]),
                    "127.0.0.1",
                    None,
                )
                .unwrap_err(),
            AuthError::InvalidTotp
        );

        // CLI reset revokes existing sessions and rotates credentials.
        let (new_pw, new_secret, _, _) =
            AuthStore::reset_local_admin_cli(dir.path(), "admin@example.test", "MailX").unwrap();
        assert!(
            store
                .validate_session(&session3.cookie_value)
                .unwrap()
                .is_none()
        );
        let new_totp =
            totp::compute_totp_at(&new_secret, Utc::now().timestamp().max(0) as u64).unwrap();
        assert!(
            store
                .login_local(
                    "admin@example.test",
                    &new_pw,
                    Some(&new_totp),
                    "127.0.0.1",
                    None
                )
                .is_ok()
        );
    }

    #[test]
    fn encrypted_totp_replay_guard_oidc_cookie_binding_and_strict_csrf() {
        let dir = tempfile::tempdir().unwrap();
        let master_key = [0x42_u8; 32];
        let store = AuthStore::open_with_key(dir.path(), Some(&master_key)).unwrap();
        let (_session, secret, _uri, _recovery) = store
            .setup_local_admin(
                "sec@example.test",
                "SecAdmin",
                "CorrectHorseBattery1!",
                "MailX",
            )
            .unwrap();

        // Stored TOTP secret must be AEAD-encrypted at rest.
        let raw_stored: String = {
            let conn = store.lock_conn().unwrap();
            conn.query_row(
                "SELECT totp_secret FROM local_credentials WHERE email = 'sec@example.test'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert!(raw_stored.starts_with(TOTP_ENC_PREFIX), "{raw_stored}");

        // First login in current 30s TOTP step succeeds; immediate replay of the same code fails!
        let now_secs = Utc::now().timestamp().max(0) as u64;
        let code = totp::compute_totp_at(&secret, now_secs).unwrap();
        assert!(
            store
                .login_local(
                    "sec@example.test",
                    "CorrectHorseBattery1!",
                    Some(&code),
                    "198.51.100.1",
                    None
                )
                .is_ok()
        );
        assert_eq!(
            store
                .login_local(
                    "sec@example.test",
                    "CorrectHorseBattery1!",
                    Some(&code),
                    "198.51.100.1",
                    None
                )
                .unwrap_err(),
            AuthError::InvalidTotp
        );

        // OIDC state bound to browser cookie rejects missing, blank, or wrong cookie
        // without burning the pending state, then lets the initiating browser consume
        // it once and rejects replay.
        store
            .save_oidc_tx_bound("st-1", "n-1", "v-1", "/?view=inbox", Some("browser-tok-a"))
            .unwrap();
        assert!(store.consume_oidc_tx_bound("st-1", None).unwrap().is_none());
        assert!(
            store
                .consume_oidc_tx_bound("st-1", Some("   "))
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .consume_oidc_tx_bound("st-1", Some("wrong-tok"))
                .unwrap()
                .is_none()
        );
        let consumed = store
            .consume_oidc_tx_bound("st-1", Some("browser-tok-a"))
            .unwrap()
            .expect("initiating browser cookie must still consume pending OIDC state");
        assert_eq!(consumed.nonce, "n-1");
        assert_eq!(consumed.code_verifier, "v-1");
        assert_eq!(consumed.return_to, "/?view=inbox");
        assert!(
            store
                .consume_oidc_tx_bound("st-1", Some("browser-tok-a"))
                .unwrap()
                .is_none()
        );

        // Legacy unscoped OIDC subject transparently migrates to issuer-scoped subject,
        // while a different issuer cannot hijack the migrated account.
        let uid = store
            .resolve_or_provision_oidc_user("legacy-sub-7", "u@example.test", "U", "user", false)
            .unwrap();
        let migrated_uid = store
            .resolve_or_provision_oidc_user(
                "https://idp-a.example|legacy-sub-7",
                "u@example.test",
                "U",
                "user",
                false,
            )
            .unwrap();
        assert_eq!(uid, migrated_uid);
        let other_idp_uid = store
            .resolve_or_provision_oidc_user(
                "https://idp-b.example|legacy-sub-7",
                "u@example.test",
                "U",
                "user",
                false,
            )
            .unwrap();
        assert_ne!(uid, other_idp_uid);

        // Strict Origin / Referer / Sec-Fetch-Site checks block subdomain suffix & same-site bypasses.
        let mut bad_ref = HeaderMap::new();
        bad_ref.insert(
            header::REFERER,
            "https://mail.example.test.attacker.tld/pwn"
                .parse()
                .unwrap(),
        );
        assert_eq!(
            verify_csrf_and_origin(&Method::POST, &bad_ref, "https://mail.example.test", None),
            Err(AuthError::CsrfInvalid)
        );
        let mut same_site = HeaderMap::new();
        same_site.insert("sec-fetch-site", "same-site".parse().unwrap());
        assert_eq!(
            verify_csrf_and_origin(&Method::POST, &same_site, "https://mail.example.test", None),
            Err(AuthError::CsrfInvalid)
        );
    }

    #[test]
    fn cleanup_queries_use_indexes_without_table_scans() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuthStore::open_with_key(dir.path(), None).unwrap();
        let uid = store
            .resolve_or_provision_oidc_user("sub-cleanup-idx", "c@example.test", "C", "user", false)
            .unwrap();
        let expired_sess = store.issue_session(&uid, "oidc").unwrap();
        let revoked_sess = store.issue_session(&uid, "oidc").unwrap();
        let keep_sess = store.issue_session(&uid, "oidc").unwrap();

        let conn = store.lock_conn().unwrap();
        let now = Utc::now().timestamp();
        conn.execute(
            "UPDATE sessions SET expires_at = ?1 WHERE session_hash = ?2",
            params![now - 7200, sha256_hex(&expired_sess.cookie_value)],
        )
        .unwrap();
        conn.execute(
            "UPDATE sessions SET revoked_at = ?1 WHERE session_hash = ?2",
            params![now - 10, sha256_hex(&revoked_sess.cookie_value)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO oidc_tx_states (state_hash, nonce, code_verifier, return_to, expires_at, consumed_at, created_at)
             VALUES ('st-exp', 'n1', 'v1', '/', ?1, NULL, ?1),
                    ('st-cons', 'n2', 'v2', '/', ?2, ?3, ?3),
                    ('st-live', 'n3', 'v3', '/', ?2, NULL, ?3)",
            params![now - 120, now + 300, now - 10],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mcp_oauth_clients (client_id, name, redirect_uris_json, grant_types_json, token_endpoint_auth_method, registration_source, owner_user_id, created_at)
             VALUES ('cli-1', 'Cli', '[\"https://client.example/cb\"]', '[\"authorization_code\"]', 'none', 'manual', ?1, ?2)",
            params![uid, now - 100],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mcp_oauth_access_tokens (id, token_hash, family_id, client_id, user_id, scope, expires_at, revoked_at, created_at)
             VALUES ('at-exp', 'ath-1', 'fam-1', 'cli-1', ?1, 'mail', ?2, NULL, ?2),
                    ('at-rev', 'ath-2', 'fam-1', 'cli-1', ?1, 'mail', ?3, ?2, ?2),
                    ('at-live', 'ath-3', 'fam-1', 'cli-1', ?1, 'mail', ?3, NULL, ?2)",
            params![uid, now - 1000, now + 3600],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mcp_oauth_refresh_tokens (id, token_hash, family_id, client_id, user_id, scope, expires_at, revoked_at, created_at)
             VALUES ('rt-exp', 'rth-1', 'fam-1', 'cli-1', ?1, 'mail', ?2, NULL, ?2),
                    ('rt-rev', 'rth-2', 'fam-1', 'cli-1', ?1, 'mail', ?3, ?2, ?2),
                    ('rt-live', 'rth-3', 'fam-1', 'cli-1', ?1, 'mail', ?3, NULL, ?2)",
            params![uid, now - 1000, now + 3600],
        )
        .unwrap();

        let queries = [
            "EXPLAIN QUERY PLAN DELETE FROM sessions WHERE expires_at <= 100",
            "EXPLAIN QUERY PLAN DELETE FROM sessions WHERE revoked_at IS NOT NULL",
            "EXPLAIN QUERY PLAN DELETE FROM oidc_tx_states WHERE expires_at <= 100",
            "EXPLAIN QUERY PLAN DELETE FROM oidc_tx_states WHERE consumed_at IS NOT NULL",
            "EXPLAIN QUERY PLAN DELETE FROM mcp_oauth_access_tokens WHERE expires_at < 100",
            "EXPLAIN QUERY PLAN DELETE FROM mcp_oauth_access_tokens WHERE revoked_at IS NOT NULL AND revoked_at < 100",
            "EXPLAIN QUERY PLAN DELETE FROM mcp_oauth_refresh_tokens WHERE expires_at < 100",
            "EXPLAIN QUERY PLAN DELETE FROM mcp_oauth_refresh_tokens WHERE revoked_at IS NOT NULL AND revoked_at < 100",
        ];
        for sql in queries {
            let mut stmt = conn.prepare(sql).unwrap();
            let details: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(3))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            let plan = details.join(" | ");
            assert!(
                plan.contains("USING INDEX") || plan.contains("USING COVERING INDEX"),
                "expected index scan for `{sql}`, got: {plan}"
            );
            assert!(
                !plan.contains("SCAN "),
                "unexpected full table scan for `{sql}`: {plan}"
            );
        }
        drop(conn);

        // Functional cleanup verification: invoking issue_session & save_oidc_tx_bound
        // clears expired and revoked/consumed rows while preserving active rows.
        let _extra = store.issue_session(&uid, "oidc").unwrap();
        store
            .save_oidc_tx_bound("st-new", "n-new", "v-new", "/", Some("b"))
            .unwrap();
        assert!(
            store
                .validate_session(&keep_sess.cookie_value)
                .unwrap()
                .is_some()
        );
        let conn = store.lock_conn().unwrap();
        let sess_remaining: Vec<String> = conn
            .prepare("SELECT session_hash FROM sessions")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(!sess_remaining.contains(&sha256_hex(&expired_sess.cookie_value)));
        assert!(!sess_remaining.contains(&sha256_hex(&revoked_sess.cookie_value)));
        let tx_remaining: Vec<String> = conn
            .prepare("SELECT state_hash FROM oidc_tx_states")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            tx_remaining
                .into_iter()
                .filter(|h| h == "st-exp" || h == "st-cons")
                .count(),
            0
        );
    }

    #[test]
    fn mixed_public_origins_cookie_secure_and_host_port_matching_behave_safely() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_string_lossy().into_owned();
        let cfg = crate::config::ServerConfig::from_lookup(|k| match k {
            "MAILX_DATA_DIR" => Some(data_dir.clone()),
            "MAILX_PUBLIC_ORIGINS" => {
                Some("https://my-nas.fnid.5ddd.com,http://192.168.1.50:8080".to_owned())
            }
            _ => None,
        })
        .unwrap();

        let mut lan_headers = HeaderMap::new();
        lan_headers.insert(header::ORIGIN, "http://192.168.1.50:8080".parse().unwrap());
        assert!(!effective_cookie_secure(&lan_headers, None, &cfg));

        let mut https_headers = HeaderMap::new();
        https_headers.insert(
            header::ORIGIN,
            "https://my-nas.fnid.5ddd.com".parse().unwrap(),
        );
        assert!(effective_cookie_secure(&https_headers, None, &cfg));

        let mut proxy_headers = HeaderMap::new();
        proxy_headers.insert("x-forwarded-proto", "https".parse().unwrap());
        let trusted_peer: SocketAddr = "127.0.0.1:43210".parse().unwrap();
        assert!(effective_cookie_secure(
            &proxy_headers,
            Some(trusted_peer),
            &cfg
        ));

        // HTTPS origin must not match explicit HTTP port :80 in Host header.
        let https_origin = Url::parse("https://example.com").unwrap();
        assert!(!origin_matches_request_host(
            &https_origin,
            "example.com:80"
        ));
        assert!(origin_matches_request_host(&https_origin, "example.com"));
        assert!(origin_matches_request_host(
            &https_origin,
            "example.com:443"
        ));
    }

    #[test]
    fn production_argon2id_default_params_roundtrip() {
        let salt = SaltString::generate(&mut OsRng);
        let encoded = Argon2::default()
            .hash_password(b"prod-baseline-secret", &salt)
            .expect("production argon2 hash")
            .to_string();
        assert!(encoded.starts_with("$argon2id$"));
        assert!(verify_password_argon2id("prod-baseline-secret", &encoded));
        assert!(!verify_password_argon2id("wrong-secret", &encoded));
    }
}
