//! Browser login metadata is descriptive only. Authorization always uses owner_sessions.
use super::{AuthError, AuthStore, CreatedSession, database_error, record_audit_tx, sha256_hex};
use rusqlite::{Connection, Transaction, params};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct LoginSource {
    pub(crate) ip: String,
    browser: &'static str,
    os: &'static str,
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

// Called only on the authenticated, writable instance, never during backup inspection.
pub(crate) fn initialize(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS web_session_details (
        session_hash TEXT PRIMARY KEY NOT NULL REFERENCES sessions(session_hash) ON DELETE CASCADE,
        public_id TEXT NOT NULL UNIQUE, login_at INTEGER NOT NULL, login_id INTEGER,
        browser TEXT, os TEXT, device_type TEXT, login_ip TEXT, label TEXT,
        notified_id INTEGER NOT NULL, claim_id TEXT, claim_until INTEGER, claim_through INTEGER
    );",
    )?;
    // Old sessions have no reliable source information. Keep their original deadlines.
    tx.execute("INSERT INTO web_session_details(session_hash,public_id,login_at,notified_id)
        SELECT s.session_hash,lower(hex(randomblob(16))),s.created_at,(SELECT coalesce(max(id),0) FROM audit_log)
        FROM sessions s WHERE s.revoked_at IS NULL AND s.expires_at > unixepoch()
        AND NOT EXISTS(SELECT 1 FROM web_session_details d WHERE d.session_hash=s.session_hash)", [])?;
    tx.commit()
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
