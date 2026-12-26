//! Local sign-in and reauthentication use separate rate limits and share single-use factors.

use std::collections::HashSet;

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::{
    AuthError, AuthStore, CreatedSession, LOCAL_PROVIDER, RATE_LIMIT_ACCOUNT_THRESHOLD,
    RATE_LIMIT_PAIR_THRESHOLD, SESSION_TTL_SECS, ValidatedSession, normalize_email, sha256_hex,
    totp, verify_password_argon2id,
};

fn database_error(err: rusqlite::Error) -> AuthError {
    AuthError::Internal(err.to_string())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LocalProof {
    pub password: String,
    pub totp_code: Option<String>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreparedEnrollment {
    pub prepare_token: String,
    pub totp_secret: String,
    pub otpauth_uri: String,
}

pub(super) struct PendingEnrollment {
    session_hash: String,
    user_id: String,
    secret: zeroize::Zeroizing<String>,
    expires_at: i64,
    failures: u8,
}

impl AuthStore {
    pub(crate) fn prepare_enrollment(
        &self,
        session: &ValidatedSession,
        password: &str,
        client_ip: &str,
        issuer: &str,
    ) -> Result<PreparedEnrollment, AuthError> {
        if session.user.totp_enabled {
            return Err(AuthError::Validation(
                "Two-factor authentication is already enabled.".into(),
            ));
        }
        self.with_verified_local_account(
            &session.user.email,
            password,
            None,
            client_ip,
            Some(session),
            |_, _, _| Ok(()),
        )?;
        let secret = totp::generate_totp_secret_base32().map_err(AuthError::Internal)?;
        let token = super::random_url_token(32).map_err(AuthError::Internal)?;
        let now = Utc::now().timestamp();
        let mut entries = self
            .pending_enrollments
            .lock()
            .map_err(|_| AuthError::Internal("enrollment lock failed".into()))?;
        entries
            .retain(|_, item| item.expires_at > now && item.session_hash != session.session_hash);
        if entries.len() >= super::MAX_PENDING_SETUPS {
            return Err(AuthError::RateLimited {
                retry_after_secs: super::PENDING_SETUP_TTL_SECS,
            });
        }
        entries.insert(
            sha256_hex(&token),
            PendingEnrollment {
                session_hash: session.session_hash.clone(),
                user_id: session.user.id.clone(),
                secret: zeroize::Zeroizing::new(secret.clone()),
                expires_at: session.expires_at.min(now + super::PENDING_SETUP_TTL_SECS),
                failures: 0,
            },
        );
        Ok(PreparedEnrollment {
            prepare_token: token,
            otpauth_uri: totp::build_otpauth_uri(issuer, &session.user.email, &secret),
            totp_secret: secret,
        })
    }

    pub(crate) fn complete_enrollment(
        &self,
        session: &ValidatedSession,
        token: &str,
        code: &str,
    ) -> Result<(CreatedSession, Vec<String>), AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        session.require_current(&tx, now)?;
        let key = sha256_hex(token.trim());
        let mut entries = self
            .pending_enrollments
            .lock()
            .map_err(|_| AuthError::Internal("enrollment lock failed".into()))?;
        entries.retain(|_, item| item.expires_at > now);
        let entry = entries
            .get_mut(&key)
            .filter(|item| {
                item.session_hash == session.session_hash && item.user_id == session.user.id
            })
            .ok_or(AuthError::InvalidPrepareToken)?;
        let Some(step) =
            totp::verify_totp_step(&entry.secret, code.trim(), now.max(0) as u64, None)
        else {
            entry.failures += 1;
            if entry.failures >= super::MAX_PENDING_SETUP_TOTP_ATTEMPTS {
                entries.remove(&key);
            }
            return Err(AuthError::InvalidTotp);
        };
        let stored = self.encrypt_totp_secret(&session.user.id, &entry.secret)?;
        let changed = tx.execute(
            "UPDATE local_credentials SET totp_enabled = 1, totp_secret = ?1, last_totp_step = ?2,
             updated_at = ?3 WHERE user_id = ?4 AND totp_enabled = 0",
            params![stored, step, now, session.user.id],
        ).map_err(database_error)?;
        if changed != 1 {
            return Err(AuthError::InvalidPrepareToken);
        }
        let codes = Self::replace_recovery_codes(&tx, &session.user.id, now)?;
        let created = Self::rotate_after_factor_change(&tx, session, now, "totp_enabled")?;
        tx.commit().map_err(database_error)?;
        self.session_changes.send_replace(());
        entries.retain(|_, item| item.user_id != session.user.id);
        Ok((created, codes))
    }

    fn rotate_after_factor_change(
        tx: &Transaction<'_>,
        session: &ValidatedSession,
        now: i64,
        action: &str,
    ) -> Result<CreatedSession, AuthError> {
        tx.execute(
            "UPDATE sessions SET revoked_at = ?1 WHERE user_id = ?2 AND revoked_at IS NULL",
            params![now, session.user.id],
        )
        .map_err(database_error)?;
        super::record_audit_tx(tx, Some(&session.user.id), action, "{}")?;
        Self::issue_session_at(
            tx,
            &session.user.id,
            LOCAL_PROVIDER,
            now,
            session.expires_at,
        )
    }

    pub(crate) fn disable_totp(
        &self,
        session: &ValidatedSession,
        proof: &LocalProof,
        client_ip: &str,
    ) -> Result<CreatedSession, AuthError> {
        let created = self.with_verified_local_account(
            &session.user.email,
            &proof.password,
            proof.totp_code.as_deref(),
            client_ip,
            Some(session),
            |tx, account, now| {
                if !account.totp_enabled {
                    return Err(AuthError::Validation(
                        "Two-factor authentication is disabled.".into(),
                    ));
                }
                tx.execute(
                    "UPDATE local_credentials SET totp_enabled = 0, totp_secret = NULL,
                     last_totp_step = NULL, updated_at = ?1 WHERE user_id = ?2",
                    params![now, account.id],
                )
                .map_err(database_error)?;
                tx.execute(
                    "DELETE FROM totp_recovery_codes WHERE user_id = ?1",
                    [&account.id],
                )
                .map_err(database_error)?;
                Self::rotate_after_factor_change(tx, session, now, "totp_disabled")
            },
        )?;
        self.session_changes.send_replace(());
        Ok(created)
    }

    pub(crate) fn regenerate_totp_recovery_codes(
        &self,
        session: &ValidatedSession,
        proof: &LocalProof,
        client_ip: &str,
    ) -> Result<Vec<String>, AuthError> {
        self.with_verified_local_account(
            &session.user.email,
            &proof.password,
            proof.totp_code.as_deref(),
            client_ip,
            Some(session),
            |tx, account, now| {
                if !account.totp_enabled {
                    return Err(AuthError::Validation(
                        "Two-factor authentication is disabled.".into(),
                    ));
                }
                let codes = Self::replace_recovery_codes(tx, &account.id, now)?;
                super::record_audit_tx(
                    tx,
                    Some(&account.id),
                    "totp_recovery_codes_regenerated",
                    "{}",
                )?;
                Ok(codes)
            },
        )
    }
}

struct LocalAccount {
    id: String,
    password_hash: String,
    active: bool,
    totp_enabled: bool,
    secret: Option<String>,
    last_step: Option<i64>,
}

impl LocalAccount {
    fn find(conn: &Connection, email: &str) -> Result<Option<Self>, AuthError> {
        conn.query_row(
            "SELECT lc.user_id, lc.password_hash, u.status = 'active', lc.totp_enabled,
                    lc.totp_secret, lc.last_totp_step
             FROM local_credentials lc JOIN users u ON u.id = lc.user_id WHERE lc.email = ?1",
            [email],
            |row| {
                Ok(Self {
                    id: row.get(0)?,
                    password_hash: row.get(1)?,
                    active: row.get(2)?,
                    totp_enabled: row.get(3)?,
                    secret: row.get(4)?,
                    last_step: row.get(5)?,
                })
            },
        )
        .optional()
        .map_err(database_error)
    }
}

impl ValidatedSession {
    fn require_current(&self, conn: &Connection, now: i64) -> Result<(), AuthError> {
        let valid: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions s JOIN users u ON s.user_id = u.id
             WHERE s.session_hash = ?1 AND s.user_id = ?2 AND s.provider = 'local'
             AND s.revoked_at IS NULL AND s.expires_at > ?3 AND u.status = 'active')",
                params![self.session_hash, self.user.id, now],
                |row| row.get(0),
            )
            .map_err(database_error)?;
        if !valid {
            return Err(AuthError::Unauthenticated);
        }
        Ok(())
    }
}

impl AuthStore {
    pub fn login_local(
        &self,
        email: &str,
        password: &str,
        totp_or_recovery: Option<&str>,
        client_ip: &str,
        previous_cookie: Option<&str>,
    ) -> Result<CreatedSession, AuthError> {
        self.login_local_with_lifetime(
            email,
            password,
            totp_or_recovery,
            client_ip,
            previous_cookie,
            false,
        )
    }

    pub(crate) fn login_local_with_lifetime(
        &self,
        email: &str,
        password: &str,
        totp_or_recovery: Option<&str>,
        client_ip: &str,
        previous_cookie: Option<&str>,
        remember_me: bool,
    ) -> Result<CreatedSession, AuthError> {
        let ttl = if remember_me {
            super::REMEMBERED_SESSION_TTL_SECS
        } else {
            SESSION_TTL_SECS
        };
        let created = self.with_verified_local_account(
            email, password, totp_or_recovery, client_ip, None,
            |tx, account, now| {
                if let Some(previous) = previous_cookie {
                    tx.execute(
                        "UPDATE sessions SET revoked_at = ?1 WHERE session_hash = ?2 AND revoked_at IS NULL",
                        params![now, sha256_hex(previous.trim())],
                    ).map_err(database_error)?;
                }
                Self::issue_session_at(tx, &account.id, LOCAL_PROVIDER, now, now + ttl)
            },
        )?;
        if previous_cookie.is_some() {
            self.session_changes.send_replace(());
        }
        Ok(created)
    }

    pub(crate) fn revoke_other_sessions(
        &self,
        session: &ValidatedSession,
        proof: &LocalProof,
        client_ip: &str,
    ) -> Result<HashSet<String>, AuthError> {
        let revoked = self.with_verified_local_account(
            &session.user.email,
            &proof.password,
            proof.totp_code.as_deref(),
            client_ip,
            Some(session),
            |tx, account, now| {
                let mut statement = tx.prepare(
                    "UPDATE sessions SET revoked_at = ?1 WHERE user_id = ?2 AND session_hash <> ?3
                     AND revoked_at IS NULL AND expires_at > ?1 RETURNING session_hash",
                ).map_err(database_error)?;
                let revoked = statement
                    .query_map(params![now, account.id, session.session_hash], |row| {
                        row.get(0)
                    })
                    .map_err(database_error)?
                    .collect::<rusqlite::Result<HashSet<String>>>()
                    .map_err(database_error)?;
                super::record_audit_tx(tx, Some(&account.id), "other_sessions_revoked", "{}")?;
                Ok(revoked)
            },
        )?;
        if !revoked.is_empty() {
            self.session_changes.send_replace(());
        }
        Ok(revoked)
    }

    fn with_verified_local_account<T>(
        &self,
        email: &str,
        password: &str,
        code: Option<&str>,
        client_ip: &str,
        session: Option<&ValidatedSession>,
        action: impl FnOnce(&Transaction<'_>, &LocalAccount, i64) -> Result<T, AuthError>,
    ) -> Result<T, AuthError> {
        let email = normalize_email(email)?;
        let ip = client_ip.trim();
        let (pair_key, account_key) = match session {
            Some(session) => (
                format!("reauth_pair:{}|{ip}", session.user.id),
                format!("reauth:{}", session.user.id),
            ),
            None => (format!("pair:{email}|{ip}"), format!("acct:{email}")),
        };
        let check_limits = |conn: &Connection, now| {
            Self::check_rate_limit(conn, &pair_key, now)?;
            Self::check_rate_limit(conn, &account_key, now)
        };
        let snapshot = {
            let conn = self.lock_conn()?;
            check_limits(&conn, Utc::now().timestamp())?;
            LocalAccount::find(&conn, &email)?
        };
        // Keep Argon2 outside the database lock. Re-read the credentials in the
        // write transaction so a concurrent reset or factor change takes effect.
        let verified =
            snapshot.filter(|user| verify_password_argon2id(password, &user.password_hash));
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        check_limits(&tx, now)?;
        if let Some(session) = session {
            session.require_current(&tx, now)?;
        }
        let account = LocalAccount::find(&tx, &email)?.filter(|current| {
            verified.is_some_and(|old| {
                old.id == current.id && old.password_hash == current.password_hash
            })
        });
        let failure = |tx: Transaction<'_>, err| {
            Self::record_login_failure(&tx, &pair_key, RATE_LIMIT_PAIR_THRESHOLD, now)?;
            Self::record_login_failure(&tx, &account_key, RATE_LIMIT_ACCOUNT_THRESHOLD, now)?;
            tx.commit().map_err(database_error)?;
            Err(err)
        };
        let Some(account) = account else {
            return failure(tx, AuthError::InvalidCredentials);
        };
        if !account.active {
            return Err(AuthError::AccountDisabled);
        }
        if session.is_some_and(|s| s.user.id != account.id) {
            return Err(AuthError::Unauthenticated);
        }
        if account.totp_enabled {
            let code = code
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(AuthError::TotpRequired)?;
            if !self.consume_factor(&tx, &account, code, now)? {
                return failure(tx, AuthError::InvalidTotp);
            }
        }
        let result = action(&tx, &account, now)?;
        tx.execute(
            "DELETE FROM login_rate_limits WHERE rate_key IN (?1, ?2)",
            params![pair_key, account_key],
        )
        .map_err(database_error)?;
        tx.commit().map_err(database_error)?;
        Ok(result)
    }

    fn consume_factor(
        &self,
        tx: &Transaction<'_>,
        account: &LocalAccount,
        code: &str,
        now: i64,
    ) -> Result<bool, AuthError> {
        if let Some(stored) = &account.secret {
            let secret = self.decrypt_totp_secret(&account.id, stored)?;
            if let Some(step) =
                totp::verify_totp_step(&secret, code, now.max(0) as u64, account.last_step)
            {
                let changed = tx
                    .execute(
                        "UPDATE local_credentials SET last_totp_step = ?1, updated_at = ?2
                     WHERE user_id = ?3 AND (last_totp_step IS NULL OR last_totp_step < ?1)",
                        params![step, now, account.id],
                    )
                    .map_err(database_error)?;
                return Ok(changed == 1);
            }
        }
        let normalized = totp::normalize_recovery_code(code);
        if normalized.len() < 6 {
            return Ok(false);
        }
        let changed = tx
            .execute(
                "UPDATE totp_recovery_codes SET used_at = ?1
             WHERE user_id = ?2 AND code_hash = ?3 AND used_at IS NULL",
                params![now, account.id, sha256_hex(&normalized)],
            )
            .map_err(database_error)?;
        Ok(changed == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::LocalSetupRequest;

    const PASSWORD: &str = "CorrectHorseBattery1!";

    fn password_only_admin(dir: &std::path::Path) -> (AuthStore, CreatedSession) {
        let store = AuthStore::open_with_key(dir, Some(&[8; 32])).unwrap();
        let created = store
            .setup_password_only(&LocalSetupRequest {
                email: "admin@example.test".into(),
                display_name: "Admin".into(),
                password: PASSWORD.into(),
                enable_totp: false,
            })
            .unwrap();
        (store, created)
    }

    #[test]
    fn local_sessions_expire_at_the_original_deadline_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = password_only_admin(dir.path());
        for (remember, duration) in [(false, 43_200), (true, 2_592_000)] {
            let created = store
                .login_local_with_lifetime(
                    "admin@example.test",
                    PASSWORD,
                    None,
                    "test",
                    None,
                    remember,
                )
                .unwrap();
            let conn = store.lock_conn().unwrap();
            let issued_at: i64 = conn
                .query_row(
                    "SELECT created_at FROM sessions WHERE session_hash = ?1",
                    [created.validated().session_hash],
                    |r| r.get(0),
                )
                .unwrap();
            drop(conn);
            assert_eq!(created.expires_at, issued_at + duration);
            let reopened = AuthStore::open_with_key(dir.path(), Some(&[8; 32])).unwrap();
            for offset in [-1, 0, 1] {
                let current = reopened
                    .validate_session_at(&created.cookie_value, created.expires_at + offset)
                    .unwrap();
                assert_eq!(current.is_some(), offset < 0);
            }
        }
    }

    #[test]
    fn login_and_reauthentication_limits_are_independent_for_the_same_ip_and_account() {
        let dir = tempfile::tempdir().unwrap();
        let (store, created) = password_only_admin(dir.path());
        let session = created.validated();
        let login = || store.login_local(&session.user.email, PASSWORD, None, "test", None);
        let reauth = || store.prepare_enrollment(&session, PASSWORD, "test", "MailX");
        let block = |key: String| {
            let conn = store.lock_conn().unwrap();
            conn.execute("DELETE FROM login_rate_limits", []).unwrap();
            conn.execute(
                "INSERT INTO login_rate_limits VALUES (?1, 10, ?2, ?3)",
                params![key, Utc::now().timestamp() + 600, Utc::now().timestamp()],
            )
            .unwrap();
        };
        for key in [
            format!("pair:{}|test", session.user.email),
            format!("acct:{}", session.user.email),
        ] {
            block(key);
            reauth().unwrap();
            assert!(matches!(login(), Err(AuthError::RateLimited { .. })));
        }
        for key in [
            format!("reauth_pair:{}|test", session.user.id),
            format!("reauth:{}", session.user.id),
        ] {
            block(key);
            login().unwrap();
            assert!(matches!(reauth(), Err(AuthError::RateLimited { .. })));
        }
    }

    #[test]
    fn enrollment_expires_and_limits_attempts_without_locking_out_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let (store, created) = password_only_admin(dir.path());
        let session = created.validated();
        let prepare = || {
            store
                .prepare_enrollment(&session, PASSWORD, "test", "MailX")
                .unwrap()
                .prepare_token
        };
        let expired = prepare();
        store
            .pending_enrollments
            .lock()
            .unwrap()
            .get_mut(&sha256_hex(&expired))
            .unwrap()
            .expires_at = 0;
        assert!(matches!(
            store.complete_enrollment(&session, &expired, "bad"),
            Err(AuthError::InvalidPrepareToken)
        ));
        let token = prepare();
        for _ in 0..5 {
            assert!(matches!(
                store.complete_enrollment(&session, &token, "bad"),
                Err(AuthError::InvalidTotp)
            ));
        }
        assert!(matches!(
            store.complete_enrollment(&session, &token, "bad"),
            Err(AuthError::InvalidPrepareToken)
        ));
        assert!(
            !store
                .validate_session(&created.cookie_value)
                .unwrap()
                .unwrap()
                .user
                .totp_enabled
        );
        assert_eq!(
            store
                .remaining_recovery_code_count(&session.user.id)
                .unwrap(),
            0
        );
    }

    #[test]
    fn failed_session_write_rolls_back_factor_change_and_consumed_recovery_code() {
        let dir = tempfile::tempdir().unwrap();
        let (store, created) = password_only_admin(dir.path());
        let session = created.validated();
        let prepared = store
            .prepare_enrollment(&session, PASSWORD, "test", "MailX")
            .unwrap();
        let code =
            totp::compute_totp_at(&prepared.totp_secret, Utc::now().timestamp() as u64).unwrap();
        let (enabled, codes) = store
            .complete_enrollment(&session, &prepared.prepare_token, &code)
            .unwrap();
        let proof = LocalProof {
            password: PASSWORD.into(),
            totp_code: Some(codes[0].clone()),
        };
        store.lock_conn().unwrap().execute_batch(
            "CREATE TEMP TRIGGER fail_session BEFORE INSERT ON sessions BEGIN SELECT RAISE(ABORT, 'write failed'); END;"
        ).unwrap();
        assert!(matches!(
            store.disable_totp(&enabled.validated(), &proof, "test"),
            Err(AuthError::Internal(_))
        ));
        assert!(
            store
                .validate_session(&enabled.cookie_value)
                .unwrap()
                .unwrap()
                .user
                .totp_enabled
        );
        assert_eq!(
            store
                .remaining_recovery_code_count(&session.user.id)
                .unwrap(),
            8
        );
        store
            .lock_conn()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_session")
            .unwrap();
        let disabled = store
            .disable_totp(&enabled.validated(), &proof, "test")
            .unwrap();
        assert!(!disabled.user.totp_enabled);
        assert_eq!(
            store.totp_status(&enabled.validated()),
            Err(AuthError::Unauthenticated)
        );
        assert_eq!(
            store.totp_status(&disabled.validated()).unwrap(),
            (false, 0, None)
        );
        assert_eq!(
            store
                .remaining_recovery_code_count(&session.user.id)
                .unwrap(),
            0
        );
    }
}
