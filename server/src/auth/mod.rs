//! Instance authentication, local credentials, OIDC binding, sessions and MCP grants.

mod alerts;
pub(crate) mod binding;
pub(crate) mod history;
mod local;
pub(crate) mod notifications;
mod secrets;
pub(crate) mod sessions;
pub(crate) mod web_push;
pub(crate) use local::LocalProof;
use sessions::LoginSource;
pub mod mcp_oauth;
pub mod oidc;
pub(crate) mod remote;
pub(crate) mod settings;
pub mod totp;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{ParamsString, Salt, SaltString};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use base64::Engine as _;
use chrono::Utc;
use http::{HeaderMap, Method, header};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(test)]
use crate::access::origin_matches_request_host;
use crate::access::{Access, IpNet};
#[cfg(test)]
use crate::config::ServerConfig;
use crate::instance::{InitOwnerOptions, InitOwnerOutcome, InstanceLock};
use crate::secret_store::EncryptedVaultStore;

pub const SESSION_COOKIE_NAME: &str = "mailx_web_session";
pub const SECURE_SESSION_COOKIE_NAME: &str = "__Secure-mailx_web_session";
pub(crate) const LOCAL_PROVIDER: &str = "local";
const VALIDATE_SESSION_SQL: &str =
    "SELECT email, display_name, totp_enabled, login_method, csrf_token, expires_at, last_seen_at
     FROM owner_sessions WHERE session_hash = ?1 AND expires_at > ?2";
const INSERT_SESSION_SQL: &str =
    "INSERT INTO sessions (session_hash, login_method, csrf_token, expires_at, created_at, last_seen_at)
     VALUES (?1, ?2, ?3, ?4, ?5, ?5)";

#[cfg(test)]
pub(crate) const TEST_OWNER_PASSPHRASE: &str = "example owner passphrase";
const SESSION_TTL_SECS: i64 = 12 * 3600;
pub(crate) const REMEMBERED_SESSION_TTL_SECS: i64 = 30 * 86_400;
pub(crate) const OIDC_TX_TTL_SECS: i64 = 300;
const PENDING_SETUP_TTL_SECS: i64 = 15 * 60;
const MAX_PENDING_SETUPS: usize = 16;
const MAX_PENDING_SETUP_TOTP_ATTEMPTS: u8 = 5;
const AUTH_ACTIVITY_WRITE_INTERVAL_SECS: i64 = 60;
const AUDIT_LOG_RETENTION_SECS: i64 = 90 * 86_400;
const RATE_LIMIT_BASE_SECS: i64 = 2;
const RATE_LIMIT_MAX_SECS: i64 = 900;
const RATE_LIMIT_PAIR_THRESHOLD: i64 = 5;
const RATE_LIMIT_ACCOUNT_THRESHOLD: i64 = 10;
const RATE_LIMIT_IP_THRESHOLD: i64 = 10;
const TOTP_ENC_PREFIX: &str = "enc:v1:";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Owner {
    pub email: String,
    pub display_name: String,
    pub totp_enabled: bool,
}

impl Owner {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            email: row.get(0)?,
            display_name: row.get(1)?,
            totp_enabled: row.get(2)?,
        })
    }
}

#[derive(Clone, Debug)]
pub struct ValidatedSession {
    pub(crate) session_hash: String,
    pub expires_at: i64,
    pub csrf_token: String,
    pub owner: Owner,
    pub login_method: String,
}

#[derive(Clone, Debug)]
pub struct CreatedSession {
    pub cookie_value: String,
    pub csrf_token: String,
    pub owner: Owner,
    pub login_method: String,
    pub expires_at: i64,
}

impl CreatedSession {
    pub(crate) fn validated(&self) -> ValidatedSession {
        ValidatedSession {
            session_hash: sha256_hex(&self.cookie_value),
            expires_at: self.expires_at,
            csrf_token: self.csrf_token.clone(),
            owner: self.owner.clone(),
            login_method: self.login_method.clone(),
        }
    }
}

impl ValidatedSession {
    pub(crate) fn require_current(&self, conn: &Connection, now: i64) -> Result<(), AuthError> {
        let active: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM owner_sessions
               WHERE session_hash = ?1 AND expires_at > ?2 AND login_method = ?3)",
                params![self.session_hash, now, self.login_method],
                |row| row.get(0),
            )
            .map_err(database_error)?;
        active.then_some(()).ok_or(AuthError::Unauthenticated)
    }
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
    pub oidc_enabled: bool,
    pub confirmation_only: bool,
    pub oidc_provider_name: Option<String>,
    pub setup_required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_origin: Option<String>,
    pub csrf_token: Option<String>,
    pub owner: Option<Owner>,
    pub instance_id: Option<String>,
    pub login_method: Option<String>,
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

#[derive(Clone)]
pub(crate) struct OidcTxState {
    pub nonce: String,
    pub code_verifier: String,
    pub return_to: String,
    pub binding_id: Option<String>,
    pub expires_at: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AuthError {
    SetupUnavailable,
    RevisionConflict,
    SessionUnavailable,
    OidcUnavailable,
    InvalidPrepareToken,
    InvalidCredentials,
    TotpRequired,
    InvalidTotp,
    RateLimited { retry_after_secs: i64 },
    Unauthenticated,
    CsrfInvalid,
    InvalidSetting(&'static str),
    Validation(String),
    Internal(String),
}

impl AuthError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::SetupUnavailable => "setup_unavailable",
            Self::RevisionConflict => "revision_conflict",
            Self::SessionUnavailable => "session_unavailable",
            Self::OidcUnavailable => "oidc_unavailable",
            Self::InvalidPrepareToken => "invalid_prepare_token",
            Self::InvalidCredentials => "invalid_credentials",
            Self::TotpRequired => "totp_required",
            Self::InvalidTotp => "invalid_totp",
            Self::RateLimited { .. } => "rate_limited",
            Self::Unauthenticated => "unauthenticated",
            Self::CsrfInvalid => "csrf_invalid",
            Self::Validation(_) | Self::InvalidSetting(_) => "validation",
            Self::Internal(_) => "internal",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::SetupUnavailable => "Owner registration is unavailable.".to_owned(),
            Self::OidcUnavailable => "The identity provider could not be verified.".into(),
            Self::SessionUnavailable => "The selected session is no longer available.".into(),
            Self::RevisionConflict => {
                "Instance settings have changed. Reload and try again.".into()
            }
            Self::InvalidPrepareToken => {
                "Two-factor verification has expired or is invalid. Start again.".to_owned()
            }
            Self::InvalidCredentials => "Invalid email or password.".to_owned(),
            Self::TotpRequired => "Two-factor verification code is required.".to_owned(),
            Self::InvalidTotp => "Invalid two-factor code or recovery code.".to_owned(),
            Self::RateLimited { retry_after_secs } => {
                format!("Too many requests. Try again in {retry_after_secs}s.")
            }
            Self::Unauthenticated => "Authentication required.".to_owned(),
            Self::CsrfInvalid => "Cross-site request validation failed.".to_owned(),
            Self::InvalidSetting(field) => format!("Invalid setting: {field}."),
            Self::Validation(msg) => msg.clone(),
            Self::Internal(msg) => msg.clone(),
        }
    }
}

struct PendingOwnerSetup {
    email: String,
    display_name: String,
    password_hash: String,
    totp_secret: Zeroizing<String>,
    expires_at: i64,
    failed_attempts: u8,
}

pub struct AuthStore {
    pub(super) instance_id: Uuid,
    pub(super) local_master_key: bool,
    totp_cipher: secrets::InstanceCipher,
    settings_cipher: secrets::InstanceCipher,
    rejected_targets: notifications::RejectedVersions,
    rejected_pushes: notifications::RejectedVersions,
    notification_grants: std::sync::RwLock<Arc<Vec<notifications::Grant>>>,
    push_grants: std::sync::RwLock<Arc<Vec<web_push::PushGrant>>>,
    pub(crate) notification_changes: tokio::sync::watch::Sender<()>,
    conn: Mutex<Connection>,
    settings: tokio::sync::watch::Sender<Arc<settings::InstanceSettings>>,
    vault: Arc<EncryptedVaultStore>,
    // Keep the serving process exclusive even before the owner registers.
    _instance_lock: Option<InstanceLock>,
    session_changes: tokio::sync::watch::Sender<()>,
    // A new store invalidates every consent page from the previous process.
    mcp_consent_revision: Mutex<String>,
    mcp_revocations: tokio::sync::broadcast::Sender<mcp_oauth::Revocation>,
    pending_enrollments: Mutex<HashMap<String, local::PendingEnrollment>>,
    pending_setups: Mutex<HashMap<String, PendingOwnerSetup>>,
}

impl AuthStore {
    #[cfg(test)]
    pub(crate) fn open(data_dir: &std::path::Path) -> Result<Self, String> {
        let config = ServerConfig::from_lookup(|key| {
            (key == "MAILX_DATA_DIR").then(|| data_dir.to_string_lossy().into_owned())
        })?;
        Ok(crate::instance::Instance::open(&config)?.auth)
    }

    pub(crate) fn from_instance(
        conn: Connection,
        instance_id: Uuid,
        totp_key: Zeroizing<[u8; 32]>,
        settings_key: Zeroizing<[u8; 32]>,
        instance_lock: Option<InstanceLock>,
        vault: Arc<EncryptedVaultStore>,
        local_master_key: bool,
    ) -> Result<Self, String> {
        let settings_cipher = secrets::InstanceCipher::new(settings_key, instance_id);
        let settings =
            settings::InstanceSettings::read(&conn, &settings_cipher).map_err(|e| e.message())?;
        Ok(Self {
            settings: tokio::sync::watch::Sender::new(Arc::new(settings)),
            instance_id,
            local_master_key,
            totp_cipher: secrets::InstanceCipher::new(totp_key, instance_id),
            settings_cipher,
            rejected_targets: Default::default(),
            rejected_pushes: Default::default(),
            notification_grants: Default::default(),
            push_grants: Default::default(),
            notification_changes: tokio::sync::watch::channel(()).0,
            conn: Mutex::new(conn),
            vault,
            _instance_lock: instance_lock,
            session_changes: tokio::sync::watch::Sender::new(()),
            mcp_consent_revision: Mutex::new(Uuid::new_v4().to_string()),
            mcp_revocations: tokio::sync::broadcast::Sender::new(64),
            pending_enrollments: Mutex::new(HashMap::new()),
            pending_setups: Mutex::new(HashMap::new()),
        })
    }

    pub(super) fn mailbox_initialized(&self, conn: &Connection) -> Result<bool, String> {
        conn.query_row(
            "SELECT setup_state = 'initialized' FROM instance
             WHERE id = 1 AND instance_id = ?1 AND format_version = 1 AND initialized_at > 0
                AND length(key_check) = 32 AND setup_state IN ('empty', 'registered', 'initialized')",
            [self.instance_id.to_string()],
            |row| row.get(0),
        )
        .map_err(|e| format!("check instance state: {e}"))
    }

    fn check_core_ready(&self, conn: &Connection) -> Result<(), String> {
        check_schema(conn)?;
        self.mailbox_initialized(conn)?;
        self.validate_settings_secrets(conn)
            .map_err(|e| e.message())?;
        if !existing_owner(conn)? {
            return self.vault.validate_unused();
        }
        let (hash, enabled, stored): (String, bool, Option<String>) = conn
            .query_row(
                "SELECT password_hash, totp_enabled, totp_secret FROM registered_owner",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(|e| format!("check owner credentials: {e}"))?;
        parse_owner_hash(&hash, password_hasher().params())
            .ok_or("Invalid owner password hash. Run reset-owner to restore access.")?;
        if enabled != stored.is_some() {
            return Err("Invalid TOTP state. Run reset-owner to restore access.".into());
        }
        if let Some(stored) = stored {
            let _secret = self
                .decrypt_totp_secret(&stored)
                .map_err(|_| "Cannot decrypt owner TOTP. Run reset-owner to restore access.")?;
        }
        Ok(())
    }

    pub(crate) fn check_ready_pre_migration(&self) -> Result<(), String> {
        let conn = self.lock_conn().map_err(|e| e.message())?;
        self.check_core_ready(&conn)?;
        sessions::check_existing_storage(&conn)
            .map_err(|err| format!("check session storage: {err}"))?;
        Ok(())
    }

    pub(crate) fn initialize_sessions(&self) -> Result<(), String> {
        let mut conn = self.lock_conn().map_err(|e| e.message())?;
        sessions::initialize(&mut conn).map_err(|e| format!("auth database error: {e}"))
    }

    pub fn ready_check(&self) -> Result<(), String> {
        let conn = self.lock_conn().map_err(|e| e.message())?;
        self.check_core_ready(&conn)?;
        sessions::check_storage(&conn).map_err(|err| format!("check session storage: {err}"))?;
        Ok(())
    }

    pub fn has_owner(&self) -> Result<bool, AuthError> {
        let conn = self.lock_conn()?;
        let registered = existing_owner(&conn).map_err(AuthError::Internal)?;
        if !registered {
            self.vault.validate_unused().map_err(AuthError::Internal)?;
        }
        Ok(registered)
    }

    fn require_setup_available(&self) -> Result<(), AuthError> {
        if self.has_owner()? {
            return Err(AuthError::SetupUnavailable);
        }
        Ok(())
    }

    fn available_setup_slots(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, HashMap<String, PendingOwnerSetup>>, AuthError> {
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

    /// Wait for the owner to verify the new TOTP secret.
    pub(crate) fn prepare_owner_setup(
        &self,
        email: &str,
        display_name: &str,
        password: &str,
        issuer_label: &str,
    ) -> Result<local::PreparedEnrollment, AuthError> {
        self.require_setup_available()?;
        let normalized_email = normalize_email(email)?;
        let password = normalize_password(password)?;
        let clean_name = normalize_display_name(display_name, &normalized_email);

        // Reject a full queue before hashing. Recheck under the insertion lock afterwards.
        drop(self.available_setup_slots()?);
        let password_hash = hash_password_argon2id(password)?;
        let totp_secret = totp::generate_totp_secret_base32().map_err(AuthError::Internal)?;
        let otpauth_uri = totp::build_otpauth_uri(issuer_label, &normalized_email, &totp_secret);
        let prepare_token = random_url_token(32).map_err(AuthError::Internal)?;
        let now = Utc::now().timestamp();

        let mut pending = self.available_setup_slots()?;
        // Another request may have created the owner during password hashing.
        self.require_setup_available()?;
        pending.insert(
            prepare_token.clone(),
            PendingOwnerSetup {
                email: normalized_email,
                display_name: clean_name,
                password_hash,
                totp_secret: Zeroizing::new(totp_secret.clone()),
                expires_at: now + PENDING_SETUP_TTL_SECS,
                failed_attempts: 0,
            },
        );

        Ok(local::PreparedEnrollment {
            prepare_token,
            totp_secret,
            otpauth_uri,
        })
    }

    /// Verify the staged secret and create the owner and first session atomically.
    pub(crate) fn complete_owner_setup(
        &self,
        prepare_token: &str,
        totp_code: &str,
        source: &LoginSource,
    ) -> Result<(CreatedSession, Vec<String>), AuthError> {
        let trimmed_prepare = prepare_token.trim();
        let trimmed_code = totp_code.trim();
        if trimmed_prepare.is_empty() {
            return Err(AuthError::InvalidPrepareToken);
        }
        if trimmed_code.is_empty() {
            return Err(AuthError::TotpRequired);
        }

        let now = Utc::now().timestamp();
        let (email, display_name, password_hash, totp_secret, matched_step) = {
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
                entry.totp_secret.clone(),
                step,
            )
        };

        self.create_owner(
            &email,
            &display_name,
            &password_hash,
            Some((&totp_secret, matched_step)),
            source,
        )
    }

    pub(crate) fn setup_password_only(
        &self,
        request: &LocalSetupRequest,
        source: &LoginSource,
    ) -> Result<CreatedSession, AuthError> {
        self.require_setup_available()?;
        let email = normalize_email(&request.email)?;
        let password = normalize_password(&request.password)?;
        let name = normalize_display_name(&request.display_name, &email);
        let hash = hash_password_argon2id(password)?;
        let (created, _) = self.create_owner(&email, &name, &hash, None, source)?;
        Ok(created)
    }

    fn register_owner_tx(
        &self,
        tx: &rusqlite::Transaction<'_>,
        email: &str,
        display_name: &str,
        password_hash: &str,
        enrollment: Option<(&str, i64)>,
        now: i64,
    ) -> Result<Vec<String>, AuthError> {
        if existing_owner(tx).map_err(AuthError::Internal)? {
            return Err(AuthError::SetupUnavailable);
        }
        self.vault.validate_unused().map_err(AuthError::Internal)?;

        let (stored, matched_step) = match enrollment {
            Some((secret, step)) => (Some(self.encrypt_totp_secret(secret)?), Some(step)),
            None => (None, None),
        };
        tx.execute(
            "INSERT INTO owner (id, email, display_name, password_hash, totp_secret, totp_enabled,
                                last_totp_step, created_at, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                email,
                display_name,
                password_hash,
                stored,
                enrollment.is_some(),
                matched_step,
                now
            ],
        )
        .map_err(database_error)?;
        tx.execute(
            "UPDATE instance SET setup_state = 'registered' WHERE id = 1",
            [],
        )
        .map_err(database_error)?;
        if enrollment.is_some() {
            Self::replace_recovery_codes(tx, now)
        } else {
            Ok(Vec::new())
        }
    }

    fn create_owner(
        &self,
        email: &str,
        display_name: &str,
        password_hash: &str,
        enrollment: Option<(&str, i64)>,
        source: &LoginSource,
    ) -> Result<(CreatedSession, Vec<String>), AuthError> {
        let now = Utc::now().timestamp();
        let result = {
            let mut conn = self.lock_conn()?;
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| AuthError::Internal(e.to_string()))?;
            let codes =
                self.register_owner_tx(&tx, email, display_name, password_hash, enrollment, now)?;
            let session = Self::issue_login(
                &tx,
                LOCAL_PROVIDER,
                now,
                now + SESSION_TTL_SECS,
                "owner_registered",
                source,
            )?;
            tx.commit()
                .map_err(|e| AuthError::Internal(e.to_string()))?;
            (session, codes)
        };
        if let Ok(mut pending) = self.pending_setups.lock() {
            pending.clear();
        }
        Ok(result)
    }

    pub(crate) fn login_oidc(
        &self,
        issuer: &str,
        subject: &str,
        revision: u32,
        source: &LoginSource,
        previous_cookie: Option<&str>,
    ) -> Result<CreatedSession, AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        if self.settings().revision != revision
            || settings::InstanceSettings::stored_revision(&tx)? != revision
        {
            return Err(AuthError::RevisionConflict);
        }
        let bound: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM oidc_binding WHERE verified = 1 AND issuer = ?1 AND subject = ?2)",
                params![issuer, subject],
                |row| row.get(0),
            )
            .map_err(database_error)?;
        if !bound {
            return Err(AuthError::InvalidCredentials);
        }
        let now = Utc::now().timestamp();
        if let Some(previous) = previous_cookie {
            history::record_end(
                &tx,
                now,
                history::End::One(&sha256_hex(previous.trim())),
                "replaced",
            )?;
            tx.execute(
                "DELETE FROM sessions WHERE session_hash = ?1",
                [sha256_hex(previous.trim())],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        }
        let session = Self::issue_login(
            &tx,
            "oidc",
            now,
            now + SESSION_TTL_SECS,
            "oidc_login",
            source,
        )?;
        tx.commit()
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        if previous_cookie.is_some() {
            self.session_changes.send_replace(());
        }
        Ok(session)
    }

    #[cfg(test)]
    pub(crate) fn test_owner(&self) -> CreatedSession {
        self.setup_password_only(
            &LocalSetupRequest {
                email: "owner@example.test".into(),
                display_name: "Owner".into(),
                password: TEST_OWNER_PASSPHRASE.to_owned(),
            },
            &LoginSource::default(),
        )
        .unwrap()
    }

    #[cfg(test)]
    fn issue_session(&self) -> Result<CreatedSession, AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(database_error)?;
        let now = Utc::now().timestamp();
        let created = Self::issue_login(
            &tx,
            LOCAL_PROVIDER,
            now,
            now + SESSION_TTL_SECS,
            "local_login",
            &LoginSource::default(),
        )?;
        tx.commit().map_err(database_error)?;
        Ok(created)
    }

    fn issue_session_at(
        conn: &rusqlite::Transaction<'_>,
        login_method: &str,
        now: i64,
        expires_at: i64,
    ) -> Result<CreatedSession, AuthError> {
        let cookie_value = random_url_token(32).map_err(AuthError::Internal)?;
        let csrf_token = random_url_token(32).map_err(AuthError::Internal)?;
        let session_hash = sha256_hex(&cookie_value);
        history::archive_expired(conn, now).map_err(database_error)?;
        conn.execute(
            INSERT_SESSION_SQL,
            params![session_hash, login_method, csrf_token, expires_at, now],
        )
        .map_err(|e| AuthError::Internal(e.to_string()))?;

        let owner = conn
            .query_row(
                "SELECT email, display_name, totp_enabled FROM registered_owner",
                [],
                Owner::from_row,
            )
            .map_err(database_error)?;
        Ok(CreatedSession {
            cookie_value,
            csrf_token,
            owner,
            login_method: login_method.to_owned(),
            expires_at,
        })
    }

    pub fn validate_session(
        &self,
        raw_cookie: &str,
    ) -> Result<Option<ValidatedSession>, AuthError> {
        let conn = self.lock_conn()?;
        Self::validate_session_at(&conn, raw_cookie, Utc::now().timestamp())
    }

    fn validate_session_at(
        conn: &Connection,
        raw_cookie: &str,
        now: i64,
    ) -> Result<Option<ValidatedSession>, AuthError> {
        let trimmed = raw_cookie.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let session_hash = sha256_hex(trimmed);

        let row = conn
            .query_row(VALIDATE_SESSION_SQL, params![session_hash, now], |row| {
                Ok((
                    ValidatedSession {
                        owner: Owner::from_row(row)?,
                        login_method: row.get(3)?,
                        csrf_token: row.get(4)?,
                        expires_at: row.get(5)?,
                        session_hash: session_hash.clone(),
                    },
                    row.get(6)?,
                ))
            })
            .optional()
            .map_err(database_error)?;
        let Some((session, last_seen_at)) = row else {
            return Ok(None);
        };
        if auth_activity_write_due(now, last_seen_at) {
            let _ = conn.execute(
                "UPDATE sessions SET last_seen_at = ?1 WHERE session_hash = ?2",
                params![now, session_hash],
            );
        }
        Ok(Some(session))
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
                "SELECT expires_at FROM owner_sessions WHERE session_hash = ?1 AND expires_at > ?2",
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
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(database_error)?;
        history::record_end(&tx, now, history::End::One(&session_hash), "logout")?;
        tx.execute(
            "UPDATE sessions SET revoked_at=?1 WHERE session_hash=?2 AND revoked_at IS NULL",
            params![now, session_hash],
        )
        .map_err(database_error)?;
        tx.commit().map_err(database_error)?;
        self.session_changes.send_replace(());
        Ok(())
    }

    pub(crate) fn consume_oidc_tx_bound(
        &self,
        state: &str,
        supplied_browser_token: Option<&str>,
    ) -> Result<Option<OidcTxState>, AuthError> {
        let Some(browser_token) = supplied_browser_token.filter(|s| !s.trim().is_empty()) else {
            return Ok(None);
        };
        let now = Utc::now().timestamp();
        // Consume exactly once, and only for the initiating browser. A link
        // preview without its cookie must leave the real callback usable.
        self.lock_conn()?
            .query_row(
                "UPDATE oidc_tx_states SET consumed_at = ?1
             WHERE state_hash = ?2 AND browser_hash = ?3 AND consumed_at IS NULL AND expires_at > ?1
             RETURNING nonce, code_verifier, return_to, binding_id, expires_at",
                params![now, sha256_hex(state), sha256_hex(browser_token)],
                |r| {
                    Ok(OidcTxState {
                        nonce: r.get(0)?,
                        code_verifier: r.get(1)?,
                        return_to: r.get(2)?,
                        binding_id: r.get(3)?,
                        expires_at: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(database_error)
    }

    fn replace_recovery_codes(
        tx: &rusqlite::Transaction<'_>,
        now: i64,
    ) -> Result<Vec<String>, AuthError> {
        let codes = totp::generate_recovery_codes().map_err(AuthError::Internal)?;
        tx.execute("DELETE FROM recovery_codes", [])
            .map_err(database_error)?;
        for code in &codes {
            let code_hash = sha256_hex(&totp::normalize_recovery_code(code));
            tx.execute(
                "INSERT INTO recovery_codes (code_hash, created_at) VALUES (?1, ?2)",
                params![code_hash, now],
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        }
        Ok(codes)
    }

    #[cfg(test)]
    fn remaining_recovery_code_count(&self) -> Result<u32, AuthError> {
        self.lock_conn()?
            .query_row(
                "SELECT COUNT(*) FROM recovery_codes WHERE used_at IS NULL",
                [],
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
        let (enabled, remaining, batch): (bool, u32, Option<String>) = conn
            .query_row(
                "SELECT s.totp_enabled, COUNT(r.code_hash) FILTER (WHERE r.used_at IS NULL),
                    group_concat(r.code_hash, '' ORDER BY r.code_hash)
             FROM owner_sessions s LEFT JOIN recovery_codes r ON TRUE
             WHERE s.session_hash = ?1 AND s.expires_at > ?2
             GROUP BY s.session_hash, s.totp_enabled",
                params![session.session_hash, Utc::now().timestamp()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|e| AuthError::Internal(e.to_string()))?
            .ok_or(AuthError::Unauthenticated)?;
        Ok((enabled, remaining, batch.map(|hashes| sha256_hex(&hashes))))
    }

    pub fn create_mcp_token(
        &self,
        expected_revision: u32,
        session: &ValidatedSession,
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
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        session.require_current(&tx, now)?;
        let snapshot = self.settings();
        if snapshot.mcp_revision != expected_revision || !snapshot.values.remote_mcp.enabled() {
            return Err(AuthError::RevisionConflict);
        }
        let expires_at = ttl_days
            .filter(|&d| d > 0)
            .map(|days| now + i64::from(days) * 86_400);

        tx.execute(
            "INSERT INTO mcp_tokens (id, token_hash, token_prefix, name, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, token_hash, token_prefix, clean_name, now, expires_at],
        )
        .map_err(database_error)?;
        record_audit_tx(&tx, "mcp_token_created", "{}")?;
        tx.commit().map_err(database_error)?;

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

    pub fn list_mcp_tokens(&self) -> Result<Vec<McpTokenSummary>, AuthError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, token_prefix, created_at, last_used_at, expires_at, revoked_at
                 FROM mcp_tokens
                 ORDER BY created_at DESC",
            )
            .map_err(|e| AuthError::Internal(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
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

    pub fn revoke_mcp_token(
        &self,
        session: &ValidatedSession,
        token_id: &str,
    ) -> Result<bool, AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        session.require_current(&tx, now)?;
        let changed = tx
            .execute(
                "UPDATE mcp_tokens SET revoked_at = ?1
                 WHERE id = ?2 AND revoked_at IS NULL",
                params![now, token_id.trim()],
            )
            .map_err(database_error)?;
        if changed > 0 {
            record_audit_tx(&tx, "mcp_token_revoked", "{}")?;
        }
        tx.commit().map_err(database_error)?;
        if changed > 0 {
            self.publish_mcp_revocation(mcp_oauth::Revocation::Personal(
                token_id.trim().to_owned(),
            ));
        }
        Ok(changed > 0)
    }

    pub(crate) fn subscribe_mcp_revocations(
        &self,
    ) -> tokio::sync::broadcast::Receiver<mcp_oauth::Revocation> {
        self.mcp_revocations.subscribe()
    }

    pub(crate) fn verify_mcp_token(
        &self,
        raw_bearer: &str,
    ) -> Result<Option<(String, Option<i64>)>, AuthError> {
        let trimmed = raw_bearer.trim();
        if !trimmed.starts_with("mxmcp_") {
            return Ok(None);
        }
        let token_hash = sha256_hex(trimmed);
        let now = Utc::now().timestamp();
        let conn = self.lock_conn()?;
        let row: Option<(String, Option<i64>, Option<i64>)> = conn
            .query_row(
                "SELECT id, last_used_at, expires_at FROM mcp_tokens
                 WHERE token_hash = ?1 AND revoked_at IS NULL
                   AND (expires_at IS NULL OR expires_at > ?2)
                   AND EXISTS (SELECT 1 FROM registered_owner)",
                params![token_hash, now],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(database_error)?;
        let Some((token_id, last_used_at, expires_at)) = row else {
            return Ok(None);
        };
        if auth_activity_write_due(now, last_used_at) {
            let _ = conn.execute(
                "UPDATE mcp_tokens SET last_used_at = ?1 WHERE id = ?2",
                params![now, token_id],
            );
        }
        Ok(Some((token_id, expires_at)))
    }

    /// Recheck ownership in the write transaction after instance validation.
    pub(crate) fn reset_owner(
        &self,
        email: &str,
        issuer_label: &str,
    ) -> Result<(String, String, String, Vec<String>), String> {
        let normalized_email = normalize_email(email).map_err(|e| e.message())?;
        let temp_password = random_url_token(18)?;
        let password_hash = hash_password_argon2id(&temp_password).map_err(|e| e.message())?;
        let totp_secret = totp::generate_totp_secret_base32()?;
        let otpauth_uri = totp::build_otpauth_uri(issuer_label, &normalized_email, &totp_secret);
        let now = Utc::now().timestamp();

        let mut conn = self.lock_conn().map_err(|e| e.message())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;

        if !existing_owner(&tx)? {
            return Err("Register the owner in the web app first".into());
        }
        let stored_totp = self
            .encrypt_totp_secret(&totp_secret)
            .map_err(|e| e.message())?;
        tx.execute(
            "UPDATE owner
             SET email = ?1, password_hash = ?2, totp_secret = ?3, totp_enabled = 1,
                 last_totp_step = NULL, updated_at = ?4 WHERE id = 1",
            params![normalized_email, password_hash, stored_totp, now],
        )
        .map_err(|e| e.to_string())?;
        let recovery_codes = Self::replace_recovery_codes(&tx, now).map_err(|e| e.message())?;

        sessions::migrate_active_sessions(&tx).map_err(|e| e.to_string())?;
        history::record_end(&tx, now, history::End::All, "reset").map_err(|e| e.message())?;
        tx.execute(
            "UPDATE sessions SET revoked_at = ?1 WHERE revoked_at IS NULL",
            [now],
        )
        .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM login_rate_limits", [])
            .map_err(|e| e.to_string())?;
        let settings = self.reset_owner_settings(&tx).map_err(|e| e.message())?;
        notifications::create_tables(&tx).map_err(|e| e.to_string())?;
        notifications::pause_all(&tx, "reset").map_err(|e| e.to_string())?;
        record_audit_tx(&tx, "cli_reset_owner", "{}").map_err(|e| e.message())?;
        tx.commit().map_err(|e| e.to_string())?;
        self.settings.send_replace(Arc::new(settings));
        self.session_changes.send_replace(());

        Ok((temp_password, totp_secret, otpauth_uri, recovery_codes))
    }

    pub(crate) fn init_owner(&self, owner: PreparedInitOwner) -> Result<InitOwnerOutcome, String> {
        // The instance lock covers this check and the write below. Avoid generating
        // or hashing credentials on a deployment restart, or while holding SQLite.
        {
            let conn = self.lock_conn().map_err(|e| e.message())?;
            if existing_owner(&conn)? {
                let email: String = conn
                    .query_row("SELECT email FROM registered_owner", [], |row| row.get(0))
                    .map_err(|e| format!("check owner email: {e}"))?;
                if normalize_email(&email).is_ok_and(|email| email == owner.email) {
                    return Ok(InitOwnerOutcome::AlreadyRegistered);
                }
                return Err("Owner is already registered with a different email. Check the instance or use reset-owner.".into());
            }
        }
        let generated = owner.password.is_none();
        let password = match owner.password {
            Some(password) => password,
            None => Zeroizing::new(random_url_token(18)?),
        };
        let password_hash = hash_password_argon2id(&password).map_err(|e| e.message())?;
        let mut conn = self.lock_conn().map_err(|e| e.message())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        sessions::create_tables(&tx).map_err(|e| e.to_string())?;
        notifications::create_tables(&tx).map_err(|e| e.to_string())?;
        web_push::create_tables(&tx).map_err(|e| e.to_string())?;
        self.register_owner_tx(
            &tx,
            &owner.email,
            &owner.display_name,
            &password_hash,
            None,
            Utc::now().timestamp(),
        )
        .map_err(|e| e.message())?;
        self.init_owner_settings(&tx, owner.public_origin, owner.trusted_proxies)
            .map_err(|e| e.message())?;
        record_audit_tx(&tx, "cli_init_owner", "{}").map_err(|e| e.message())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(InitOwnerOutcome::Created {
            email: owner.email,
            initial_password: generated.then_some(password),
        })
    }

    fn encrypt_totp_secret(&self, plaintext: &str) -> Result<String, AuthError> {
        let combined = self.totp_cipher.seal(plaintext.as_bytes())?;
        Ok(format!(
            "{TOTP_ENC_PREFIX}{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(combined)
        ))
    }

    fn decrypt_totp_secret(&self, stored: &str) -> Result<Zeroizing<String>, AuthError> {
        let encoded = stored
            .strip_prefix(TOTP_ENC_PREFIX)
            .ok_or_else(|| AuthError::Internal("invalid encrypted TOTP secret".to_owned()))?;
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|_| AuthError::Internal("corrupt TOTP secret encoding".to_owned()))?;
        let plaintext = self.totp_cipher.open(&raw)?;
        std::str::from_utf8(&plaintext)
            .map(|s| Zeroizing::new(s.to_owned()))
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

fn database_error(err: rusqlite::Error) -> AuthError {
    AuthError::Internal(err.to_string())
}

/// Losing the owner of a live instance must never reopen registration.
pub(crate) fn existing_owner(conn: &Connection) -> Result<bool, String> {
    let (registered, has_owner): (bool, bool) = conn
        .query_row(
            "SELECT setup_state <> 'empty', EXISTS(SELECT 1 FROM owner WHERE id = 1)
             FROM instance WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| format!("check owner credentials: {e}"))?;
    if registered != has_owner {
        return Err("Missing owner credentials. Restore the matching instance backup.".into());
    }
    Ok(registered)
}

// SQLite's integrity_check also succeeds when an entire table is missing.
pub(crate) fn check_schema(conn: &Connection) -> Result<(), String> {
    let mut check = conn
        .prepare("SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1")
        .map_err(|e| format!("check auth schema: {e}"))?;
    for table in [
        "instance",
        "owner",
        "oidc_binding",
        "instance_settings",
        "recovery_codes",
        "sessions",
        "login_rate_limits",
        "oidc_tx_states",
        "mcp_tokens",
        "mcp_oauth_clients",
        "mcp_oauth_codes",
        "mcp_oauth_access_tokens",
        "mcp_oauth_refresh_tokens",
        "audit_log",
    ] {
        if !check
            .exists([table])
            .map_err(|e| format!("check auth schema: {e}"))?
        {
            return Err(format!(
                "Missing table '{table}' in auth/instance.sqlite3. Restore the matching instance backup."
            ));
        }
    }
    conn.prepare(VALIDATE_SESSION_SQL)
        .map_err(|e| format!("prepare session validation: {e}"))?;
    conn.prepare(INSERT_SESSION_SQL)
        .map_err(|e| format!("prepare session creation: {e}"))?;
    conn.prepare("SELECT password_hash, totp_secret, last_totp_step FROM owner WHERE id = 1")
        .map_err(|e| format!("prepare owner credentials: {e}"))?;
    settings::InstanceSettings::read_storage(conn)
        .map_err(|e| format!("check instance settings: {}", e.message()))?;
    Ok(())
}

pub(crate) fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(include_str!("schema.sql"))
        .map_err(|err| format!("create authentication schema: {err}"))
}

fn auth_activity_write_due(now: i64, previous: Option<i64>) -> bool {
    previous
        .is_none_or(|previous| now.saturating_sub(previous) >= AUTH_ACTIVITY_WRITE_INTERVAL_SECS)
}

pub(super) fn record_audit_tx(
    tx: &rusqlite::Transaction<'_>,
    action: &str,
    detail_json: &str,
) -> Result<(), AuthError> {
    let now = Utc::now().timestamp();
    tx.execute(
        "INSERT INTO audit_log (action, detail_json, created_at) VALUES (?1, ?2, ?3)",
        params![action, detail_json, now],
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

pub(crate) struct PreparedInitOwner {
    email: String,
    display_name: String,
    password: Option<Zeroizing<String>>,
    public_origin: Option<String>,
    trusted_proxies: Option<Vec<IpNet>>,
}

impl PreparedInitOwner {
    pub(crate) fn prepare(options: InitOwnerOptions, body_origin: &str) -> Result<Self, String> {
        let email = normalize_email(&options.email).map_err(|e| e.message())?;
        let display_name =
            normalize_display_name(options.display_name.as_deref().unwrap_or(""), &email);
        let set_origin = options.public_origin.is_some();
        let set_proxies = !options.trusted_proxies.is_empty();
        let mut access = Access {
            public_origin: options.public_origin.unwrap_or_default(),
            additional_origins: Vec::new(),
            trusted_proxies: options
                .trusted_proxies
                .iter()
                .map(|raw| {
                    IpNet::parse(raw)
                        .map_err(|_| AuthError::InvalidSetting("trustedProxies").message())
                })
                .collect::<Result<_, _>>()?,
        };
        access.normalize(body_origin).map_err(|e| e.message())?;
        let password = match options.password_file {
            Some(path) => {
                let raw = crate::secret_store::read_first_line(&path)?;
                let normalized = normalize_password(&raw).map_err(|e| e.message())?;
                Some(Zeroizing::new(normalized.to_owned()))
            }
            None => None,
        };
        Ok(Self {
            email,
            display_name,
            password,
            public_origin: set_origin.then_some(access.public_origin),
            trusted_proxies: set_proxies.then_some(access.trusted_proxies),
        })
    }
}

fn is_email_atext(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'/'
                | b'='
                | b'?'
                | b'^'
                | b'_'
                | b'`'
                | b'{'
                | b'|'
                | b'}'
                | b'~'
        )
}

fn normalize_email(raw: &str) -> Result<String, AuthError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let invalid = || AuthError::Validation("invalid email address".to_owned());
    let Some((local, domain)) = trimmed.split_once('@') else {
        return Err(invalid());
    };
    if trimmed.len() > 254
        || local.is_empty()
        || local.len() > 64
        || domain.is_empty()
        || domain.len() > 253
        || local
            .split('.')
            .any(|part| part.is_empty() || !part.bytes().all(is_email_atext))
        || domain.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(invalid());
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

// Match the Web client: Unicode White_Space plus the byte order mark.
fn trim_password(password: &str) -> &str {
    password.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

pub(super) fn normalize_password(password: &str) -> Result<&str, AuthError> {
    let trimmed = trim_password(password);
    if trimmed.len() < 8 || trimmed.len() > 256 {
        return Err(AuthError::Validation(
            "password must be between 8 and 256 bytes".to_owned(),
        ));
    }
    Ok(trimmed)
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

/// PHC parsing alone also accepts a parameter string without a salt or digest.
fn parse_owner_hash<'a>(encoded: &'a str, expected: &argon2::Params) -> Option<PasswordHash<'a>> {
    let parsed = PasswordHash::new(encoded).ok()?;
    let mut salt = [0u8; Salt::RECOMMENDED_LENGTH];
    if parsed.algorithm != argon2::Algorithm::Argon2id.ident()
        || parsed.version != Some(argon2::Version::V0x13.into())
        || parsed.params != ParamsString::try_from(expected).ok()?
        || parsed.salt?.decode_b64(&mut salt).ok()?.len() != Salt::RECOMMENDED_LENGTH
        || parsed.hash.as_ref()?.len() != argon2::Params::DEFAULT_OUTPUT_LEN
    {
        return None;
    }
    Some(parsed)
}

fn verify_password_argon2id(password: &str, encoded_hash: &str) -> bool {
    let hasher = password_hasher();
    let Some(parsed) = parse_owner_hash(encoded_hash, hasher.params()) else {
        return false;
    };
    hasher
        .verify_password(trim_password(password).as_bytes(), &parsed)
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

pub(crate) fn session_cookie_name(secure: bool) -> &'static str {
    if secure {
        SECURE_SESSION_COOKIE_NAME
    } else {
        SESSION_COOKIE_NAME
    }
}

pub(crate) fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    extract_cookie(headers, SECURE_SESSION_COOKIE_NAME)
        .or_else(|| extract_cookie(headers, SESSION_COOKIE_NAME))
}

pub fn build_session_set_cookie(cookie_value: &str, secure: bool, max_age_secs: i64) -> String {
    let name = session_cookie_name(secure);
    let mut parts = vec![
        format!("{name}={cookie_value}"),
        "Path=/api".to_owned(),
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

/// Transactions in independent tabs can finish in either order.
pub fn oidc_tx_cookie_name(state: &str) -> String {
    format!("mailx_oidc_tx_{}", &sha256_hex(state)[..24])
}

pub(crate) fn oidc_tx_cookie(state: &str, value: Option<&str>, secure: bool) -> String {
    let name = oidc_tx_cookie_name(state);
    let max_age_secs = if value.is_some() { OIDC_TX_TTL_SECS } else { 0 };
    let mut parts = vec![
        format!("{name}={}", value.unwrap_or_default()),
        "Path=/api/v1/auth/oidc/callback".to_owned(),
        "HttpOnly".to_owned(),
        "SameSite=Lax".to_owned(),
        format!("Max-Age={max_age_secs}"),
    ];
    if secure {
        parts.push("Secure".to_owned());
    }
    parts.join("; ")
}

/// Secure all cookies on HTTPS-only sites. Mixed LAN and proxy deployments
/// use the actual origin or the protocol reported by a trusted peer.
pub(crate) fn effective_cookie_secure(
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    config: &Access,
) -> bool {
    if !config.public_origin.is_empty()
        && config
            .origins()
            .all(|origin| origin.starts_with("https://"))
    {
        return true;
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && origin.trim().starts_with("https://")
    {
        return true;
    }
    config.forwarded_https(headers, peer)
}

/// State-changing browser requests must originate at an allowed authority.
pub(crate) fn verify_csrf_and_origin(
    method: &Method,
    headers: &HeaderMap,
    config: &Access,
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

    let candidate = if headers.contains_key(header::ORIGIN) {
        Some(crate::access::browser_origin(headers).ok_or(AuthError::CsrfInvalid)?)
    } else if !has_sec_fetch_site && let Some(value) = headers.get(header::REFERER) {
        let raw = value.to_str().map_err(|_| AuthError::CsrfInvalid)?;
        let parsed = Url::parse(raw).map_err(|_| AuthError::CsrfInvalid)?;
        Some(parsed.origin().ascii_serialization())
    } else if has_sec_fetch_site {
        None
    } else {
        return Err(AuthError::CsrfInvalid);
    };
    if let Some(origin) = candidate
        && (!config.allows(&origin) || !crate::access::host_matches(headers, &origin))
    {
        return Err(AuthError::CsrfInvalid);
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalSetupRequest {
    pub email: String,
    #[serde(default)]
    pub display_name: String,
    pub password: String,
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
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        store.set_test_mcp("https://mail.example.test", None);
        let session = store.test_owner();
        let token = store
            .create_mcp_token(
                store.settings().mcp_revision,
                &session.validated(),
                "test",
                None,
            )
            .unwrap();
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
        assert!(store.list_mcp_tokens().unwrap()[0].last_used_at.is_some());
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
    fn token_changes_recheck_the_session_inside_the_transaction() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let issued = store.test_owner();
        store.set_test_mcp("https://mail.example.test", None);
        let session = issued.validated();
        let token = store
            .create_mcp_token(store.settings().mcp_revision, &session, "first", None)
            .unwrap();
        store.revoke_session_cookie(&issued.cookie_value).unwrap();
        assert!(matches!(
            store.create_mcp_token(store.settings().mcp_revision, &session, "other", None),
            Err(AuthError::Unauthenticated)
        ));
        assert!(matches!(
            store.revoke_mcp_token(&session, &token.item.id),
            Err(AuthError::Unauthenticated)
        ));
        assert_eq!(store.list_mcp_tokens().unwrap().len(), 1);
        assert_eq!(
            store.verify_mcp_token(&token.token).unwrap(),
            Some((token.item.id, None))
        );
    }

    #[test]
    fn readiness_probes_instance_credentials_and_session_storage_even_before_registration() {
        for damage in [
            "DELETE FROM instance",
            "DROP TABLE owner",
            "DROP TABLE instance_settings",
            "DELETE FROM instance_settings",
            "UPDATE instance_settings SET config_json = '{}'",
            "UPDATE instance_settings SET config_json = '{\"updateCheckEnabled\":1}'",
            "DROP TABLE sessions",
            "DROP TABLE oidc_binding",
        ] {
            let dir = crate::test_support::instance_dir();
            let store = AuthStore::open(dir.path()).unwrap();
            store.ready_check().unwrap();
            store.lock_conn().unwrap().execute_batch(damage).unwrap();
            assert!(store.ready_check().is_err(), "{damage}");
        }
    }

    #[test]
    fn readiness_requires_the_same_binding_columns_as_local_session_validation() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let session = store.test_owner();
        store.ready_check().unwrap();
        store
            .lock_conn()
            .unwrap()
            .execute_batch(
                "DROP TABLE oidc_binding; CREATE TABLE oidc_binding (id INTEGER PRIMARY KEY)",
            )
            .unwrap();
        assert!(store.validate_session(&session.cookie_value).is_err());
        assert!(store.ready_check().is_err());
    }

    #[test]
    fn auth_store_adds_expiry_indexes_and_prunes_the_audit_log_on_write() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let mut conn = store.lock_conn().unwrap();
        assert_eq!(
            conn.pragma_query_value(None, "journal_mode", |row| row.get::<_, String>(0))
                .unwrap(),
            "delete",
        );
        assert_eq!(
            conn.pragma_query_value(None, "synchronous", |row| row.get::<_, i64>(0))
                .unwrap(),
            2, // FULL for the instance database's rollback journal.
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
        record_audit_tx(&tx, "new", "{}").unwrap();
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

    #[test]
    fn schema_enforces_one_owner_and_one_external_binding() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let session = store.test_owner();
        let conn = store.lock_conn().unwrap();
        let insert = "INSERT INTO oidc_binding(id, issuer, subject,client_id,provider_name,scopes) VALUES (?1, 'https://id.example', 'one','web','OIDC','openid')";
        conn.execute(insert, [1]).unwrap();
        for (sql, id) in [
            ("UPDATE owner SET id = ?1", 2),
            (insert, 2),
            ("UPDATE instance_settings SET id = ?1", 2),
            ("UPDATE sessions SET login_method = CAST(?1 AS TEXT)", 0),
        ] {
            let error = conn.execute(sql, [id]).unwrap_err();
            assert_eq!(
                error.sqlite_error_code(),
                Some(rusqlite::ErrorCode::ConstraintViolation)
            );
        }
        drop(conn);
        assert!(
            store
                .validate_session(&session.cookie_value)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn lost_owner_before_mailbox_initialization_does_not_reopen_registration() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        store.test_owner();
        {
            let conn = store.lock_conn().unwrap();
            assert!(!store.mailbox_initialized(&conn).unwrap());
            conn.execute_batch("DELETE FROM sessions; DELETE FROM owner;")
                .unwrap();
        }
        assert!(store.require_setup_available().is_err());
        assert!(store.ready_check().is_err());
        drop(store);
        assert!(AuthStore::open(dir.path()).is_err());
    }

    #[test]
    fn oidc_login_requires_exact_binding_and_never_creates_an_owner() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let issuer = "https://issuer.example";
        let subject = "owner|id";
        assert_eq!(
            store
                .login_oidc(issuer, subject, 0, &LoginSource::default(), None)
                .unwrap_err(),
            AuthError::InvalidCredentials
        );
        assert!(!store.has_owner().unwrap());
        let local = store.test_owner();
        store
            .lock_conn()
            .unwrap()
            .execute(
                "INSERT INTO oidc_binding(id, issuer, subject,client_id,provider_name,scopes) VALUES (1, ?1, ?2,'web','OIDC','openid')",
                params![issuer, subject],
            )
            .unwrap();
        for (iss, sub) in [
            ("https://issuer.example/", subject),
            (issuer, "id"),
            (issuer, "owner|ID"),
            (issuer, "owner|id "),
        ] {
            assert_eq!(
                store
                    .login_oidc(
                        iss,
                        sub,
                        0,
                        &LoginSource::default(),
                        Some(&local.cookie_value)
                    )
                    .unwrap_err(),
                AuthError::InvalidCredentials
            );
            assert!(
                store
                    .validate_session(&local.cookie_value)
                    .unwrap()
                    .is_some()
            );
        }
        let external = store
            .login_oidc(
                issuer,
                subject,
                0,
                &LoginSource::default(),
                Some(&local.cookie_value),
            )
            .unwrap();
        assert_eq!(local.owner.email, external.owner.email);
        assert_eq!(external.login_method, "oidc");
        assert!(
            store
                .validate_session(&local.cookie_value)
                .unwrap()
                .is_none()
        );
        let active = store
            .validate_session(&external.cookie_value)
            .unwrap()
            .unwrap();
        assert!(store.session_is_active(&active.session_hash).unwrap());
        store
            .lock_conn()
            .unwrap()
            .execute("DELETE FROM oidc_binding", [])
            .unwrap();
        assert!(
            store
                .validate_session(&external.cookie_value)
                .unwrap()
                .is_none()
        );
        assert!(!store.session_is_active(&active.session_hash).unwrap());
        assert_eq!(store.totp_status(&active), Err(AuthError::Unauthenticated));
    }

    #[test]
    fn owner_setup_can_retry_the_same_enrollment_after_a_rollback() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let prepared = store
            .prepare_owner_setup("owner@example.test", "Owner", "example passphrase", "MailX")
            .unwrap();
        let complete = || {
            let code = totp::compute_totp_at(&prepared.totp_secret, Utc::now().timestamp() as u64)
                .unwrap();
            store.complete_owner_setup(&prepared.prepare_token, &code, &LoginSource::default())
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
        assert!(!store.has_owner().unwrap());
        store
            .lock_conn()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_first_session")
            .unwrap();
        let (session, codes) = complete().unwrap();
        assert_eq!(session.login_method, LOCAL_PROVIDER);
        assert!(session.owner.totp_enabled);
        assert_eq!(codes.len(), 8);
        assert!(store.pending_setups.lock().unwrap().is_empty());
        assert_eq!(complete().unwrap_err(), AuthError::SetupUnavailable);
    }

    #[test]
    fn failed_owner_reset_rolls_back_the_binding_credentials_and_settings() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let session = store.test_owner();
        store.set_test_mcp("https://mail.example.test", None);
        store.set_test_binding("https://issuer.example.test");
        store
            .lock_conn()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_reset BEFORE INSERT ON audit_log
             WHEN NEW.action = 'cli_reset_owner' BEGIN SELECT RAISE(ABORT, 'test'); END;",
            )
            .unwrap();
        assert!(store.reset_owner("new@example.test", "MailX").is_err());
        assert!(
            store
                .validate_session(&session.cookie_value)
                .unwrap()
                .is_some()
        );
        store
            .login_local(
                "owner@example.test",
                TEST_OWNER_PASSPHRASE,
                None,
                "test",
                None,
            )
            .unwrap();
        store
            .login_oidc(
                "https://issuer.example.test",
                "owner",
                0,
                &LoginSource::default(),
                None,
            )
            .unwrap();
        assert!(store.settings().provider.is_some());
    }

    #[test]
    fn reset_renames_the_original_owner_and_revokes_sessions() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let email = "owner@example.test";
        let next = "updated@example.test";
        store.test_owner();
        let reset = |addr| store.reset_owner(addr, "MailX").unwrap();
        let (old_password, _, _, old_codes) = reset(email);
        let old = store
            .login_local_with_lifetime(
                email,
                &old_password,
                Some(&old_codes[0]),
                &LoginSource::new("test".into(), ""),
                None,
                true,
            )
            .unwrap();
        let (new_password, _, _, codes) = reset(next);
        assert!(store.validate_session(&old.cookie_value).unwrap().is_none());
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
        assert_eq!(current.owner.email, next);
        let conn = store.lock_conn().unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM owner", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn local_setup_login_totp_recovery_and_cli_reset_round_trip() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        assert!(!store.has_owner().unwrap());

        let enrollment = store
            .prepare_owner_setup(
                "owner@example.test",
                "Owner",
                "CorrectHorseBattery1!",
                "MailX",
            )
            .unwrap();
        let secret = enrollment.totp_secret;
        let confirmation = totp::compute_totp_at(&secret, Utc::now().timestamp() as u64).unwrap();
        let (created, recovery) = store
            .complete_owner_setup(
                &enrollment.prepare_token,
                &confirmation,
                &LoginSource::default(),
            )
            .unwrap();
        assert!(store.has_owner().unwrap());
        assert_eq!(recovery.len(), 8);

        let validated = store
            .validate_session(&created.cookie_value)
            .unwrap()
            .unwrap();
        assert_eq!(validated.owner.email, "owner@example.test");

        // Second setup attempt must be rejected permanently.
        assert!(matches!(
            store.prepare_owner_setup(
                "other@example.test",
                "Other",
                "CorrectHorseBattery1!",
                "MailX"
            ),
            Err(AuthError::SetupUnavailable)
        ));

        // Login with TOTP code succeeds.
        let code =
            totp::compute_totp_at(&secret, Utc::now().timestamp().max(0) as u64 + 30).unwrap();
        let session2 = store
            .login_local(
                "owner@example.test",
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
                "owner@example.test",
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
                    "owner@example.test",
                    "CorrectHorseBattery1!",
                    Some(&recovery[0]),
                    "127.0.0.1",
                    None,
                )
                .unwrap_err(),
            AuthError::InvalidTotp
        );

        // CLI reset revokes existing sessions and rotates credentials.
        let (new_pw, new_secret, _, _) = store.reset_owner("owner@example.test", "MailX").unwrap();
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
                    "owner@example.test",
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
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let enrollment = store
            .prepare_owner_setup(
                "sec@example.test",
                "Secure Owner",
                "CorrectHorseBattery1!",
                "MailX",
            )
            .unwrap();
        let secret = enrollment.totp_secret;
        let confirmation = totp::compute_totp_at(&secret, Utc::now().timestamp() as u64).unwrap();
        store
            .complete_owner_setup(
                &enrollment.prepare_token,
                &confirmation,
                &LoginSource::default(),
            )
            .unwrap();

        // Stored TOTP secret must be AEAD-encrypted at rest.
        let raw_stored: String = {
            let conn = store.lock_conn().unwrap();
            conn.query_row(
                "SELECT totp_secret FROM owner WHERE email = 'sec@example.test'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert!(raw_stored.starts_with(TOTP_ENC_PREFIX));
        drop(store);
        let store = AuthStore::open(dir.path()).unwrap();
        assert!(store.decrypt_totp_secret(&secret).is_err());

        // First login in next 30s TOTP step succeeds; immediate replay of the same code fails!
        let now_secs = Utc::now().timestamp().max(0) as u64;
        let code = totp::compute_totp_at(&secret, now_secs + 30).unwrap();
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
        let browser_token = random_url_token(32).unwrap();
        store
            .save_authorization(
                0,
                &oidc::Authorization {
                    url: String::new(),
                    state: "st-1".into(),
                    nonce: "n-1".into(),
                    code_verifier: "v-1".into(),
                    browser_token: browser_token.clone(),
                },
                binding::Purpose::Login("/?view=inbox".into()),
            )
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
            .consume_oidc_tx_bound("st-1", Some(&browser_token))
            .unwrap()
            .expect("initiating browser cookie must still consume pending OIDC state");
        assert_eq!(consumed.nonce, "n-1");
        assert_eq!(consumed.code_verifier, "v-1");
        assert_eq!(consumed.return_to, "/?view=inbox");
        assert!(
            store
                .consume_oidc_tx_bound("st-1", Some(&browser_token))
                .unwrap()
                .is_none()
        );

        // Strict Origin / Referer / Sec-Fetch-Site checks block subdomain suffix & same-site bypasses.
        let cfg = Access {
            public_origin: "https://mail.example.test".into(),
            additional_origins: vec![],
            trusted_proxies: vec![],
        };
        let mut bad_ref = HeaderMap::new();
        bad_ref.insert(
            header::REFERER,
            "https://mail.example.test.attacker.tld/pwn"
                .parse()
                .unwrap(),
        );
        assert_eq!(
            verify_csrf_and_origin(&Method::POST, &bad_ref, &cfg, None),
            Err(AuthError::CsrfInvalid)
        );
        let mut same_site = HeaderMap::new();
        same_site.insert("sec-fetch-site", "same-site".parse().unwrap());
        assert_eq!(
            verify_csrf_and_origin(&Method::POST, &same_site, &cfg, None),
            Err(AuthError::CsrfInvalid)
        );
    }

    #[test]
    fn cleanup_queries_use_indexes_without_table_scans() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        store.test_owner();
        let expired_sess = store.issue_session().unwrap();
        let revoked_sess = store.issue_session().unwrap();
        let keep_sess = store.issue_session().unwrap();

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
            "INSERT INTO oidc_tx_states (state_hash, nonce, code_verifier, return_to, expires_at, consumed_at, created_at, browser_hash)
             VALUES ('st-exp', 'n1', 'v1', '/', ?1, NULL, ?1, 'test'),
                    ('st-cons', 'n2', 'v2', '/', ?2, ?3, ?3, 'test'),
                    ('st-live', 'n3', 'v3', '/', ?2, NULL, ?3, 'test')",
            params![now - 120, now + 300, now - 10],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mcp_oauth_clients (client_id, name, redirect_uris_json, grant_types_json, token_endpoint_auth_method, registration_source, created_at)
             VALUES ('cli-1', 'Cli', '[\"https://client.example/cb\"]', '[\"authorization_code\"]', 'none', 'manual', ?1)",
            params![now - 100],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mcp_oauth_access_tokens (id, token_hash, family_id, client_id, resource, scope, expires_at, revoked_at, created_at)
             VALUES ('at-exp', 'ath-1', 'fam-1', 'cli-1', ?1, 'mail', ?2, NULL, ?2),
                    ('at-rev', 'ath-2', 'fam-1', 'cli-1', ?1, 'mail', ?3, ?2, ?2),
                    ('at-live', 'ath-3', 'fam-1', 'cli-1', ?1, 'mail', ?3, NULL, ?2)",
            params!["https://mail.example/mcp", now - 1000, now + 3600],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mcp_oauth_refresh_tokens (id, token_hash, family_id, client_id, resource, scope, expires_at, revoked_at, created_at)
             VALUES ('rt-exp', 'rth-1', 'fam-1', 'cli-1', ?1, 'mail', ?2, NULL, ?2),
                    ('rt-rev', 'rth-2', 'fam-1', 'cli-1', ?1, 'mail', ?3, ?2, ?2),
                    ('rt-live', 'rth-3', 'fam-1', 'cli-1', ?1, 'mail', ?3, NULL, ?2)",
            params!["https://mail.example/mcp", now - 1000, now + 3600],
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

        // Functional cleanup verification: invoking issue_session & save_authorization
        // clears expired and revoked/consumed rows while preserving active rows.
        let _extra = store.issue_session().unwrap();
        store
            .save_authorization(
                0,
                &oidc::Authorization {
                    url: String::new(),
                    state: "st-new".into(),
                    nonce: "n-new".into(),
                    code_verifier: "v-new".into(),
                    browser_token: "b".into(),
                },
                binding::Purpose::Login("/".into()),
            )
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
        let cfg = Access {
            public_origin: "https://my-nas.fnid.5ddd.com".into(),
            additional_origins: vec!["http://192.168.1.50:8080".into()],
            trusted_proxies: vec![crate::access::IpNet::parse("127.0.0.0/8").unwrap()],
        };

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
        let hasher = Argon2::default();
        let parsed = parse_owner_hash(&encoded, hasher.params()).unwrap();
        assert!(
            hasher
                .verify_password(b"prod-baseline-secret", &parsed)
                .is_ok()
        );
        assert!(hasher.verify_password(b"wrong-secret", &parsed).is_err());
    }

    #[test]
    fn email_validation_matches_web_email_input_constraints() {
        for valid in [
            "  Owner.Tag+1@Example.Test  ",
            "admin@localhost",
            "a_b.c-d@sub-1.example.co.uk",
        ] {
            assert!(normalize_email(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "",
            "plainaddress",
            "@example.test",
            "owner@",
            "a@@example.test",
            ".owner@example.test",
            "owner.@example.test",
            "ow..ner@example.test",
            "owner@.example.test",
            "owner@example..test",
            "owner@-example.test",
            "owner@example-.test",
            "owner@exam_ple.test",
            "owner name@example.test",
            "owner@example.test:8080",
        ] {
            assert!(normalize_email(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn local_password_length_counts_utf8_bytes_after_unicode_trimming() {
        let padding = " \u{feff}\u{85}\u{3000}\t";
        for (password, valid) in [
            ("密码1".to_owned(), false),
            ("密码12".to_owned(), true),
            ("密".repeat(85) + "a", true),
            ("密".repeat(85) + "ab", false),
        ] {
            let padded = format!("{padding}{password}{padding}");
            assert_eq!(
                normalize_password(&padded).ok(),
                valid.then_some(password.as_str())
            );
        }
        assert_eq!(
            normalize_password("  one \u{85} two  ").unwrap(),
            "one \u{85} two"
        );
    }

    #[test]
    fn login_and_reauthentication_never_retry_an_untrimmed_password() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let email = "owner@example.test";
        let ip = "127.0.0.1";
        let session = store
            .setup_password_only(
                &LocalSetupRequest {
                    email: email.into(),
                    display_name: "Owner".into(),
                    password: " \u{feff}padded internal passphrase\u{85}".into(),
                },
                &LoginSource::default(),
            )
            .unwrap();
        for input in [
            "padded internal passphrase",
            "\u{85}padded internal passphrase \u{feff}",
        ] {
            store.login_local(email, input, None, ip, None).unwrap();
        }
        let raw = "  legacy-untrimmed-secret  ";
        store
            .lock_conn()
            .unwrap()
            .execute(
                "UPDATE owner SET password_hash = ?1 WHERE id = 1",
                [hash_password_argon2id(raw).unwrap()],
            )
            .unwrap();
        for input in [raw, raw.trim()] {
            assert!(matches!(
                store.login_local(email, input, None, ip, None),
                Err(AuthError::InvalidCredentials)
            ));
            let proof = LocalProof {
                password: input.into(),
                totp_code: None,
            };
            assert!(matches!(
                store.change_password(&session.validated(), &proof, "new password", ip),
                Err(AuthError::InvalidCredentials)
            ));
        }
        assert!(
            store
                .validate_session(&session.cookie_value)
                .unwrap()
                .is_some()
        );
    }
}
