//! Browser login metadata is descriptive only. Authorization always uses owner_sessions.
use super::{AuthError, AuthStore, CreatedSession, database_error, record_audit_tx, sha256_hex};
use rusqlite::{Connection, Transaction, params};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct LoginSource {
    pub(crate) ip: String,
    pub(super) browser: &'static str,
    pub(super) os: &'static str,
    device_type: &'static str,
}

impl LoginSource {
    pub(crate) fn new(ip: String, agent: &str) -> Self {
        // Do not store user-provided text, exact versions or a cross-login identifier.
        let ua = agent.get(..agent.len().min(1024)).unwrap_or_default();
        let has = |names: &[&str]| names.iter().any(|name| ua.contains(name));
        let browser = if has(&["Edg/", "EdgiOS/", "EdgA/", "Edge/"]) {
            "Edge"
        } else if has(&["SamsungBrowser/"]) {
            "Samsung Internet"
        } else if has(&["OPR/", "OPiOS/", "Opera/"]) {
            "Opera"
        } else if has(&["Firefox/", "FxiOS/"]) {
            "Firefox"
        } else if has(&["Chrome/", "CriOS/"]) {
            "Chrome"
        } else if has(&["Safari/"]) && has(&["Version/"]) {
            "Safari"
        } else {
            ""
        };
        let (os, device_type) = if has(&["iPad"]) {
            ("iPadOS", "tablet")
        } else if has(&["iPhone", "iPod"]) {
            ("iOS", "phone")
        } else if has(&["Android"]) {
            ("Android", if has(&["Mobile"]) { "phone" } else { "tablet" })
        } else if has(&["Windows"]) {
            ("Windows", "desktop")
        } else if has(&["Macintosh", "Mac OS X"]) {
            ("macOS", "desktop")
        } else if has(&["Linux"]) {
            ("Linux", "desktop")
        } else {
            ("", "unknown")
        };
        Self {
            ip,
            browser,
            os,
            device_type,
        }
    }

    pub(super) fn address(&self) -> Option<String> {
        self.ip
            .parse::<std::net::IpAddr>()
            .ok()
            .map(|ip| ip.to_string())
    }
}

pub(crate) fn create_tables(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS web_session_details (
        session_hash TEXT PRIMARY KEY NOT NULL REFERENCES sessions(session_hash) ON DELETE CASCADE,
        public_id TEXT NOT NULL UNIQUE, login_at INTEGER NOT NULL, login_id INTEGER,
        browser TEXT, os TEXT, device_type TEXT, login_ip TEXT, label TEXT,
        notified_id INTEGER NOT NULL, claim_id TEXT, claim_until INTEGER, claim_through INTEGER
    );
    CREATE TABLE IF NOT EXISTS web_login_failure_buckets (
        id INTEGER PRIMARY KEY AUTOINCREMENT, window INTEGER NOT NULL, ip TEXT NOT NULL,
        method TEXT NOT NULL, reason TEXT NOT NULL, browser TEXT, os TEXT,
        first_at INTEGER NOT NULL, last_at INTEGER NOT NULL, attempts INTEGER NOT NULL,
        UNIQUE(window,ip,method,reason)
    );
    CREATE INDEX IF NOT EXISTS idx_web_login_failures_time ON web_login_failure_buckets(last_at);",
    )
}

pub(crate) fn migrate_active_sessions(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    create_tables(tx)?;
    // Old sessions have no reliable source information. Keep their original deadlines.
    tx.execute(
        "INSERT INTO web_session_details(session_hash,public_id,login_at,notified_id)
        SELECT s.session_hash,lower(hex(randomblob(16))),s.created_at,(SELECT coalesce(max(id),0) FROM audit_log)
        FROM sessions s WHERE s.revoked_at IS NULL AND s.expires_at > unixepoch()
        AND NOT EXISTS(SELECT 1 FROM web_session_details d WHERE d.session_hash=s.session_hash)",
        [],
    )?;
    Ok(())
}

// Called only on the authenticated, writable instance, never during backup inspection.
pub(crate) fn initialize(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    migrate_active_sessions(&tx)?;
    super::history::initialize(&tx)?;
    check_storage(&tx)?;
    tx.commit()
}

fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |row| row.get(0),
    )
}

fn check_session_details_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.prepare(
        "SELECT session_hash, public_id, login_at, login_id, browser, os, device_type,
        login_ip, label, notified_id, claim_id, claim_until, claim_through FROM web_session_details",
    )?;
    Ok(())
}

fn check_login_failures_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.prepare(
        "SELECT id, window, ip, method, reason, browser, os, first_at, last_at, attempts
        FROM web_login_failure_buckets",
    )?;
    Ok(())
}

// Only require these tables after migration. Pre-upgrade backup inspection
// must still accept the original authentication schema without writing to it.
pub(super) fn check_storage(conn: &Connection) -> rusqlite::Result<()> {
    check_session_details_table(conn)?;
    check_login_failures_table(conn)
}

pub(crate) fn check_existing_storage(conn: &Connection) -> rusqlite::Result<()> {
    if table_exists(conn, "web_session_details")? {
        check_session_details_table(conn)?;
    }
    if table_exists(conn, "web_login_failure_buckets")? {
        check_login_failures_table(conn)?;
    }
    Ok(())
}

impl AuthStore {
    pub(super) fn issue_login(
        tx: &Transaction<'_>,
        method: &str,
        now: i64,
        expires: i64,
        action: &str,
        source: &LoginSource,
    ) -> Result<CreatedSession, AuthError> {
        tx.execute("DELETE FROM sessions WHERE revoked_at IS NOT NULL", [])
            .map_err(database_error)?;
        let created = Self::issue_session_at(tx, method, now, expires)?;
        let ip = source.address();
        let details = serde_json::json!({"loginIp":ip,"browser":source.browser,"os":source.os,
            "deviceType":source.device_type,"expiresAt":expires});
        record_audit_tx(tx, action, &details.to_string())?;
        let login_id = tx.last_insert_rowid();
        tx.execute("INSERT INTO web_session_details(session_hash,public_id,login_at,login_id,browser,os,device_type,login_ip,notified_id)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?4)",params![sha256_hex(&created.cookie_value),Uuid::new_v4().to_string(),now,login_id,source.browser,source.os,source.device_type,ip]).map_err(database_error)?;
        Ok(created)
    }
}

use super::{LocalProof, ValidatedSession};
use chrono::Utc;
use std::collections::HashSet;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionInfo {
    id: String,
    current: bool,
    label: Option<String>,
    browser: Option<String>,
    os: Option<String>,
    device_type: Option<String>,
    login_ip: Option<String>,
    login_method: String,
    login_at: i64,
    last_seen_at: i64,
    expires_at: i64,
}

impl AuthStore {
    pub(crate) fn active_sessions(
        &self,
        session: &ValidatedSession,
    ) -> Result<Vec<SessionInfo>, AuthError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction().map_err(database_error)?;
        let now = Utc::now().timestamp();
        session.require_current(&tx, now)?;
        let mut stmt = tx.prepare(
            "SELECT d.public_id, s.session_hash=?1 AS current, d.label,d.browser,d.os,d.device_type,d.login_ip,
                    s.login_method,d.login_at,s.last_seen_at,s.expires_at
             FROM owner_sessions s JOIN web_session_details d USING(session_hash)
             WHERE s.expires_at>?2 ORDER BY current DESC,s.last_seen_at DESC,d.login_at DESC,d.public_id",
        ).map_err(database_error)?;
        stmt.query_map(params![session.session_hash, now], |r| {
            Ok(SessionInfo {
                id: r.get(0)?,
                current: r.get(1)?,
                label: r.get(2)?,
                browser: r.get(3)?,
                os: r.get(4)?,
                device_type: r.get(5)?,
                login_ip: r.get(6)?,
                login_method: r.get(7)?,
                login_at: r.get(8)?,
                last_seen_at: r.get(9)?,
                expires_at: r.get(10)?,
            })
        })
        .map_err(database_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(database_error)
    }

    pub(crate) fn rename_session(
        &self,
        session: &ValidatedSession,
        id: &str,
        label: &str,
    ) -> Result<(), AuthError> {
        if label.chars().any(char::is_control) || label.trim().chars().count() > 32 {
            return Err(AuthError::InvalidSetting("label"));
        }
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        session.require_current(&tx, now)?;
        let updated = tx.execute(
            "UPDATE web_session_details SET label=nullif(?1,'') WHERE public_id=?2 AND session_hash IN
            (SELECT session_hash FROM owner_sessions WHERE expires_at>?3)",
            params![label.trim(), id, now],
        ).map_err(database_error)?;
        if updated != 1 {
            return Err(AuthError::SessionUnavailable);
        }
        tx.commit().map_err(database_error)
    }

    pub(crate) fn revoke_other_sessions(
        &self,
        session: &ValidatedSession,
        proof: &LocalProof,
        client_ip: &str,
        target: Option<&str>,
    ) -> Result<HashSet<String>, AuthError> {
        let revoked = self.with_local_proof(session, proof, client_ip, |tx, now| {
            use super::history::{End, record_end};
            use rusqlite::OptionalExtension;
            let selected = if let Some(id) = target {
                let hash: String = tx.query_row(
                    "SELECT session_hash FROM owner_sessions JOIN web_session_details USING(session_hash)
                     WHERE public_id=?1 AND expires_at>?2 AND session_hash<>?3",
                    params![id, now, session.session_hash], |r| r.get(0),
                ).optional().map_err(database_error)?.ok_or(AuthError::SessionUnavailable)?;
                record_end(tx, now, End::One(&hash), "revoked")?;
                Some(hash)
            } else {
                record_end(tx, now, End::Others(&session.session_hash), "batch")?;
                None
            };
            let mut stmt = tx.prepare(
                "UPDATE sessions SET revoked_at=?1 WHERE session_hash<>?2 AND revoked_at IS NULL AND expires_at>?1
                 AND (?3 IS NULL OR session_hash=?3) RETURNING session_hash",
            ).map_err(database_error)?;
            let hashes = stmt.query_map(params![now, session.session_hash, selected], |r| r.get(0))
                .map_err(database_error)?.collect::<rusqlite::Result<HashSet<String>>>().map_err(database_error)?;
            record_audit_tx(tx, "other_sessions_revoked", &serde_json::json!({"count":hashes.len()}).to_string())?;
            Ok(hashes)
        })?;
        if !revoked.is_empty() {
            self.session_changes.send_replace(());
        }
        Ok(revoked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_and_device_categories_are_bounded() {
        for (agent, expected) in [
            (
                "Windows Chrome/120 Safari/537 Edg/120",
                ("Edge", "Windows", "desktop"),
            ),
            (
                "Android Linux Mobile Chrome/105 SamsungBrowser/10",
                ("Samsung Internet", "Android", "phone"),
            ),
            (
                "iPad like Mac OS X Version/17 Safari/605",
                ("Safari", "iPadOS", "tablet"),
            ),
            ("iPhone FxiOS/17 Safari/605", ("Firefox", "iOS", "phone")),
            ("unrecognized", ("", "", "unknown")),
        ] {
            let source = LoginSource::new("unknown".into(), agent);
            assert_eq!((source.browser, source.os, source.device_type), expected);
            assert_eq!(source.address(), None);
        }
    }

    #[test]
    fn rotation_preserves_login_and_label_without_new_login() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let old = store.test_owner().validated();
        let read = || {
            store
                .lock_conn()
                .unwrap()
                .query_row(
                    "SELECT public_id, login_id, login_at, label FROM web_session_details",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    },
                )
                .unwrap()
        };
        store
            .lock_conn()
            .unwrap()
            .execute("UPDATE web_session_details SET label='office'", [])
            .unwrap();
        let before = read();
        let changed = store
            .change_password(
                &old,
                &crate::auth::LocalProof {
                    password: crate::auth::TEST_OWNER_PASSPHRASE.into(),
                    totp_code: None,
                },
                "a different passphrase",
                "test",
            )
            .unwrap();
        let after = read();
        assert_ne!(before.0, after.0);
        assert_eq!((before.1, before.2, before.3), (after.1, after.2, after.3));
        assert_eq!(changed.expires_at, old.expires_at);
        assert!(store.claim_login_alert(&changed.validated()).unwrap()["alert"].is_null());
    }

    #[test]
    fn legacy_session_is_backfilled_once_without_inventing_a_device() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let login = store.test_owner();
        store
            .lock_conn()
            .unwrap()
            .execute_batch("DROP TABLE web_session_details")
            .unwrap();
        drop(store);
        let read = || {
            let store = AuthStore::open(dir.path()).unwrap();
            let current = store
                .validate_session(&login.cookie_value)
                .unwrap()
                .unwrap();
            assert_eq!(current.expires_at, login.expires_at);
            store.lock_conn().unwrap().query_row("SELECT public_id FROM web_session_details WHERE login_ip IS NULL AND browser IS NULL AND login_id IS NULL",[],|r|r.get::<_,String>(0)).unwrap()
        };
        assert_eq!(read(), read());
    }
}
