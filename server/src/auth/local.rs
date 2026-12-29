//! Local sign-in and reauthentication use separate rate limits and share single-use factors.

use super::sessions::LoginSource;
use std::collections::HashSet;

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::{
    AuthError, AuthStore, CreatedSession, LOCAL_PROVIDER, RATE_LIMIT_ACCOUNT_THRESHOLD,
    RATE_LIMIT_IP_THRESHOLD, RATE_LIMIT_PAIR_THRESHOLD, SESSION_TTL_SECS, ValidatedSession,
    database_error, normalize_email, sha256_hex, totp, verify_password_argon2id,
};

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
    secret: zeroize::Zeroizing<String>,
    expires_at: i64,
    failures: u8,
}

impl AuthStore {
    pub(crate) fn prepare_enrollment(
        &self,
        session: &ValidatedSession,
        proof: &LocalProof,
        client_ip: &str,
        issuer: &str,
    ) -> Result<PreparedEnrollment, AuthError> {
        if session.owner.totp_enabled {
            return Err(AuthError::Validation(
                "Two-factor authentication is already enabled.".into(),
            ));
        }
        self.with_local_proof(session, proof, client_ip, |_, _| Ok(()))?;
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
                secret: zeroize::Zeroizing::new(secret.clone()),
                expires_at: session.expires_at.min(now + super::PENDING_SETUP_TTL_SECS),
                failures: 0,
            },
        );
        Ok(PreparedEnrollment {
            prepare_token: token,
            otpauth_uri: totp::build_otpauth_uri(issuer, &session.owner.email, &secret),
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
            .filter(|item| item.session_hash == session.session_hash)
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
        let stored = self.encrypt_totp_secret(&entry.secret)?;
        let changed = tx
            .execute(
                "UPDATE owner SET totp_enabled = 1, totp_secret = ?1, last_totp_step = ?2,
             updated_at = ?3 WHERE totp_enabled = 0",
                params![stored, step, now],
            )
            .map_err(database_error)?;
        if changed != 1 {
            return Err(AuthError::InvalidPrepareToken);
        }
        let codes = Self::replace_recovery_codes(&tx, now)?;
        let created = Self::rotate_after_factor_change(&tx, session, now, "totp_enabled")?;
        tx.commit().map_err(database_error)?;
        self.session_changes.send_replace(());
        entries.clear();
        Ok((created, codes))
    }

    fn rotate_after_factor_change(
        tx: &Transaction<'_>,
        session: &ValidatedSession,
        now: i64,
        action: &str,
    ) -> Result<CreatedSession, AuthError> {
        tx.execute(
            "UPDATE sessions SET revoked_at = ?1 WHERE revoked_at IS NULL",
            [now],
        )
        .map_err(database_error)?;
        super::record_audit_tx(tx, action, "{}")?;
        let created = Self::issue_session_at(tx, &session.login_method, now, session.expires_at)?;
        tx.execute("UPDATE web_session_details SET session_hash=?1, public_id=?2, claim_id=NULL,claim_until=NULL,claim_through=NULL WHERE session_hash=?3",
          params![sha256_hex(&created.cookie_value),uuid::Uuid::new_v4().to_string(),session.session_hash]).map_err(database_error)?;
        tx.execute("DELETE FROM sessions WHERE revoked_at IS NOT NULL", [])
            .map_err(database_error)?;
        Ok(created)
    }

    pub(crate) fn change_password(
        &self,
        session: &ValidatedSession,
        proof: &LocalProof,
        new_password: &str,
        client_ip: &str,
    ) -> Result<CreatedSession, AuthError> {
        let new_password = super::normalize_password(new_password)?;
        // Check throttling before either costly hash. The write transaction
        // re-checks the limits and the session before consuming a factor.
        let (pair_key, account_key) = reauth_keys(client_ip);
        {
            let conn = self.lock_conn()?;
            let now = Utc::now().timestamp();
            session.require_current(&conn, now)?;
            Self::check_rate_limit(&conn, &pair_key, now)?;
            Self::check_rate_limit(&conn, &account_key, now)?;
        }
        let hash = super::hash_password_argon2id(new_password)?;
        let created = self.with_local_proof(session, proof, client_ip, |tx, now| {
            tx.execute(
                "UPDATE owner SET password_hash = ?1, updated_at = ?2 WHERE id = 1",
                params![hash, now],
            )
            .map_err(database_error)?;
            Self::rotate_after_factor_change(tx, session, now, "password_changed")
        })?;
        self.session_changes.send_replace(());
        Ok(created)
    }

    pub(crate) fn disable_totp(
        &self,
        session: &ValidatedSession,
        proof: &LocalProof,
        client_ip: &str,
    ) -> Result<CreatedSession, AuthError> {
        let created = self.with_local_proof(session, proof, client_ip, |tx, now| {
            require_totp_enabled(session)?;
            tx.execute(
                "UPDATE owner SET totp_enabled = 0, totp_secret = NULL,
                     last_totp_step = NULL, updated_at = ?1",
                [now],
            )
            .map_err(database_error)?;
            tx.execute("DELETE FROM recovery_codes", [])
                .map_err(database_error)?;
            Self::rotate_after_factor_change(tx, session, now, "totp_disabled")
        })?;
        self.session_changes.send_replace(());
        Ok(created)
    }

    pub(crate) fn regenerate_totp_recovery_codes(
        &self,
        session: &ValidatedSession,
        proof: &LocalProof,
        client_ip: &str,
    ) -> Result<Vec<String>, AuthError> {
        self.with_local_proof(session, proof, client_ip, |tx, now| {
            require_totp_enabled(session)?;
            let codes = Self::replace_recovery_codes(tx, now)?;
            super::record_audit_tx(tx, "recovery_codes_regenerated", "{}")?;
            Ok(codes)
        })
    }
}

fn reauth_keys(client_ip: &str) -> (String, String) {
    (
        format!("reauth_pair:{}", client_ip.trim()),
        "reauth".to_owned(),
    )
}

fn require_totp_enabled(session: &ValidatedSession) -> Result<(), AuthError> {
    if !session.owner.totp_enabled {
        return Err(AuthError::Validation(
            "Two-factor authentication is disabled.".into(),
        ));
    }
    Ok(())
}

struct LocalAccount {
    email: String,
    password_hash: String,
    totp_enabled: bool,
    secret: Option<String>,
    last_step: Option<i64>,
}

impl LocalAccount {
    fn read(conn: &Connection) -> Result<Option<Self>, AuthError> {
        conn.query_row(
            "SELECT password_hash, totp_enabled, totp_secret, last_totp_step, email
             FROM registered_owner WHERE id = 1",
            [],
            |row| {
                Ok(Self {
                    email: row.get(4)?,
                    password_hash: row.get(0)?,
                    totp_enabled: row.get(1)?,
                    secret: row.get(2)?,
                    last_step: row.get(3)?,
                })
            },
        )
        .optional()
        .map_err(database_error)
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
            &LoginSource::new(client_ip.into(), ""),
            previous_cookie,
            false,
        )
    }

    pub(crate) fn login_local_with_lifetime(
        &self,
        email: &str,
        password: &str,
        totp_or_recovery: Option<&str>,
        source: &LoginSource,
        previous_cookie: Option<&str>,
        remember_me: bool,
    ) -> Result<CreatedSession, AuthError> {
        let ttl = if remember_me {
            super::REMEMBERED_SESSION_TTL_SECS
        } else {
            SESSION_TTL_SECS
        };
        let created = self.with_verified_local_account(
            email, password, totp_or_recovery, &source.ip, None,
            |tx, now| {
                if let Some(previous) = previous_cookie {
                    tx.execute(
                        "UPDATE sessions SET revoked_at = ?1 WHERE session_hash = ?2 AND revoked_at IS NULL",
                        params![now, sha256_hex(previous.trim())],
                    ).map_err(database_error)?;
                }
                let session = Self::issue_login(&tx, LOCAL_PROVIDER, now, now + ttl,"local_login",source)?;
                tx.commit().map_err(database_error)?;
                Ok(session)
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
        let revoked = self.with_local_proof(session, proof, client_ip, |tx, now| {
            let mut statement = tx
                .prepare(
                    "UPDATE sessions SET revoked_at = ?1 WHERE session_hash <> ?2
                     AND revoked_at IS NULL AND expires_at > ?1 RETURNING session_hash",
                )
                .map_err(database_error)?;
            let revoked = statement
                .query_map(params![now, session.session_hash], |row| row.get(0))
                .map_err(database_error)?
                .collect::<rusqlite::Result<HashSet<String>>>()
                .map_err(database_error)?;
            super::record_audit_tx(tx, "other_sessions_revoked", "{}")?;
            Ok(revoked)
        })?;
        if !revoked.is_empty() {
            self.session_changes.send_replace(());
        }
        Ok(revoked)
    }

    /// Revalidate the active session and consume any required factor in the same
    /// transaction as the authorized write, including for OIDC sessions.
    pub(crate) fn with_local_proof<T>(
        &self,
        session: &ValidatedSession,
        proof: &LocalProof,
        client_ip: &str,
        action: impl FnOnce(&Transaction<'_>, i64) -> Result<T, AuthError>,
    ) -> Result<T, AuthError> {
        self.with_proof_transaction(session, proof, client_ip, |tx, now| {
            let result = action(&tx, now)?;
            tx.commit().map_err(database_error)?;
            Ok(result)
        })
    }

    // Settings writes must publish their new snapshot after commit, while the
    // connection still serializes writers. The operation owns this transaction.
    pub(super) fn with_proof_transaction<T>(
        &self,
        session: &ValidatedSession,
        proof: &LocalProof,
        client_ip: &str,
        action: impl FnOnce(Transaction<'_>, i64) -> Result<T, AuthError>,
    ) -> Result<T, AuthError> {
        self.with_verified_local_account(
            &session.owner.email,
            &proof.password,
            proof.totp_code.as_deref(),
            client_ip,
            Some(session),
            action,
        )
    }

    fn with_verified_local_account<T>(
        &self,
        email: &str,
        password: &str,
        code: Option<&str>,
        client_ip: &str,
        session: Option<&ValidatedSession>,
        action: impl FnOnce(Transaction<'_>, i64) -> Result<T, AuthError>,
    ) -> Result<T, AuthError> {
        let email = normalize_email(email)?;
        let ip = client_ip.trim();
        let ip_key = session.is_none().then(|| format!("login_ip:{ip}"));
        let (pair_key, account_key) = match session {
            Some(_) => reauth_keys(ip),
            None => (format!("pair:{email}|{ip}"), format!("acct:{email}")),
        };
        let check_limits = |conn: &Connection, now| {
            if let Some(key) = &ip_key {
                Self::check_rate_limit(conn, key, now)?;
            }
            Self::check_rate_limit(conn, &pair_key, now)?;
            Self::check_rate_limit(conn, &account_key, now)
        };
        let snapshot = {
            let conn = self.lock_conn()?;
            check_limits(&conn, Utc::now().timestamp())?;
            LocalAccount::read(&conn)?
        };
        // Keep Argon2 outside the database lock. Re-read the credentials in the
        // write transaction so a concurrent reset or factor change takes effect.
        // All valid addresses pay the same verification cost for a registered owner.
        let verified = snapshot.filter(|account| {
            verify_password_argon2id(password, &account.password_hash) && account.email == email
        });
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        check_limits(&tx, now)?;
        if let Some(session) = session {
            session.require_current(&tx, now)?;
        }
        let account = LocalAccount::read(&tx)?.filter(|current| {
            verified.is_some_and(|old| {
                old.email == current.email && old.password_hash == current.password_hash
            })
        });
        let failure = |tx: Transaction<'_>, err| {
            tx.execute(
                "DELETE FROM login_rate_limits WHERE updated_at <= ?1 AND blocked_until <= ?2",
                params![now - 86_400, now],
            )
            .map_err(database_error)?;
            if let Some(key) = &ip_key {
                Self::record_login_failure(&tx, key, RATE_LIMIT_IP_THRESHOLD, now)?;
            }
            Self::record_login_failure(&tx, &pair_key, RATE_LIMIT_PAIR_THRESHOLD, now)?;
            Self::record_login_failure(&tx, &account_key, RATE_LIMIT_ACCOUNT_THRESHOLD, now)?;
            tx.commit().map_err(database_error)?;
            Err(err)
        };
        let Some(account) = account else {
            return failure(tx, AuthError::InvalidCredentials);
        };
        if account.totp_enabled {
            let code = code
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(AuthError::TotpRequired)?;
            if !self.consume_factor(&tx, &account, code, now)? {
                return failure(tx, AuthError::InvalidTotp);
            }
        }
        tx.execute(
            "DELETE FROM login_rate_limits WHERE rate_key IN (?1, ?2, ?3)",
            params![pair_key, account_key, ip_key],
        )
        .map_err(database_error)?;
        action(tx, now)
    }

    fn consume_factor(
        &self,
        tx: &Transaction<'_>,
        account: &LocalAccount,
        code: &str,
        now: i64,
    ) -> Result<bool, AuthError> {
        if let Some(stored) = &account.secret {
            let secret = self.decrypt_totp_secret(stored)?;
            if let Some(step) =
                totp::verify_totp_step(&secret, code, now.max(0) as u64, account.last_step)
            {
                let changed = tx
                    .execute(
                        "UPDATE owner SET last_totp_step = ?1, updated_at = ?2
                         WHERE last_totp_step IS NULL OR last_totp_step < ?1",
                        params![step, now],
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
                "UPDATE recovery_codes SET used_at = ?1
                 WHERE code_hash = ?2 AND used_at IS NULL",
                params![now, sha256_hex(&normalized)],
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

    fn password_proof() -> LocalProof {
        LocalProof {
            password: PASSWORD.into(),
            totp_code: None,
        }
    }

    fn password_only_owner(dir: &std::path::Path) -> (AuthStore, CreatedSession) {
        let store = AuthStore::open(dir).unwrap();
        let created = store
            .setup_password_only(
                &LocalSetupRequest {
                    email: "owner@example.test".into(),
                    display_name: "Owner".into(),
                    password: PASSWORD.into(),
                },
                &Default::default(),
            )
            .unwrap();
        (store, created)
    }

    #[test]
    fn local_sessions_expire_at_the_original_deadline_across_restarts() {
        for (remember, duration) in [(false, 43_200), (true, 2_592_000)] {
            let dir = crate::test_support::instance_dir();
            let (store, _) = password_only_owner(dir.path());
            let created = store
                .login_local_with_lifetime(
                    "owner@example.test",
                    PASSWORD,
                    None,
                    &LoginSource::new("test".into(), ""),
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
            drop(store);
            let reopened = AuthStore::open(dir.path()).unwrap();
            for offset in [-1, 0, 1] {
                let conn = reopened.lock_conn().unwrap();
                let current = AuthStore::validate_session_at(
                    &conn,
                    &created.cookie_value,
                    created.expires_at + offset,
                )
                .unwrap();
                assert_eq!(current.is_some(), offset < 0);
            }
        }
    }

    #[test]
    fn login_limits_follow_the_client_across_addresses_and_clear_on_success() {
        let dir = crate::test_support::instance_dir();
        let (store, created) = password_only_owner(dir.path());
        let session = created.validated();
        let login = |email: &str, ip: &str| store.login_local(email, PASSWORD, None, ip, None);
        for index in 0..RATE_LIMIT_IP_THRESHOLD {
            let email = format!("other{index}@example.test");
            assert!(matches!(
                login(&email, "first"),
                Err(AuthError::InvalidCredentials)
            ));
        }
        assert!(matches!(
            login(&session.owner.email, "first"),
            Err(AuthError::RateLimited { .. })
        ));
        store
            .prepare_enrollment(&session, &password_proof(), "first", "MailX")
            .unwrap();
        assert!(matches!(
            login("other@example.test", "second"),
            Err(AuthError::InvalidCredentials)
        ));
        login("  OWNER@example.test ", "second").unwrap();
        let conn = store.lock_conn().unwrap();
        let keys: Vec<String> = conn
            .prepare("SELECT rate_key FROM login_rate_limits WHERE rate_key LIKE 'login_ip:%'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(keys, ["login_ip:first"]);
    }

    #[test]
    fn login_and_reauthentication_limits_are_independent_for_the_same_ip_and_account() {
        let dir = crate::test_support::instance_dir();
        let (store, created) = password_only_owner(dir.path());
        let session = created.validated();
        let login = || store.login_local(&session.owner.email, PASSWORD, None, "test", None);
        let reauth = || store.prepare_enrollment(&session, &password_proof(), "test", "MailX");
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
            format!("pair:{}|test", session.owner.email),
            format!("acct:{}", session.owner.email),
            "login_ip:test".to_owned(),
        ] {
            block(key);
            reauth().unwrap();
            assert!(matches!(login(), Err(AuthError::RateLimited { .. })));
        }
        for key in ["reauth_pair:test".to_owned(), "reauth".to_owned()] {
            block(key);
            login().unwrap();
            assert!(matches!(reauth(), Err(AuthError::RateLimited { .. })));
        }
    }

    #[test]
    fn enrollment_expires_and_limits_attempts_without_locking_out_the_user() {
        let dir = crate::test_support::instance_dir();
        let (store, created) = password_only_owner(dir.path());
        let session = created.validated();
        let prepare = || {
            store
                .prepare_enrollment(&session, &password_proof(), "test", "MailX")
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
                .owner
                .totp_enabled
        );
        assert_eq!(store.remaining_recovery_code_count().unwrap(), 0);
    }

    #[test]
    fn failed_session_write_rolls_back_factor_change_and_consumed_recovery_code() {
        let dir = crate::test_support::instance_dir();
        let (store, created) = password_only_owner(dir.path());
        let session = created.validated();
        let prepared = store
            .prepare_enrollment(&session, &password_proof(), "test", "MailX")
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
            store.change_password(
                &enabled.validated(),
                &proof,
                "replacement passphrase",
                "test"
            ),
            Err(AuthError::Internal(_))
        ));
        assert!(matches!(
            store.disable_totp(&enabled.validated(), &proof, "test"),
            Err(AuthError::Internal(_))
        ));
        assert!(
            store
                .validate_session(&enabled.cookie_value)
                .unwrap()
                .unwrap()
                .owner
                .totp_enabled
        );
        assert_eq!(store.remaining_recovery_code_count().unwrap(), 8);
        store
            .lock_conn()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_session")
            .unwrap();
        let disabled = store
            .disable_totp(&enabled.validated(), &proof, "test")
            .unwrap();
        assert!(!disabled.owner.totp_enabled);
        assert_eq!(
            store.totp_status(&enabled.validated()),
            Err(AuthError::Unauthenticated)
        );
        assert_eq!(
            store.totp_status(&disabled.validated()).unwrap(),
            (false, 0, None)
        );
        assert_eq!(store.remaining_recovery_code_count().unwrap(), 0);
    }
}
