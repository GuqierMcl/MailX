//! A read-only projection of browser events. Never expose arbitrary audit payloads.
use super::{
    AUDIT_LOG_RETENTION_SECS, AuthError, AuthStore, ValidatedSession, database_error,
    sessions::LoginSource,
};
use chrono::Utc;
use rusqlite::{Connection, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) fn initialize(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    // Scope all three readers (history, summary and alerts) to structured sign-ins.
    // A connection-local view needs no schema migration and leaves old audit rows intact.
    tx.execute_batch("CREATE TEMP VIEW IF NOT EXISTS web_successful_logins AS
        SELECT id, created_at, action, detail_json FROM audit_log
        WHERE action IN ('local_login','owner_registered','oidc_login')
          AND CASE WHEN json_valid(detail_json)
                   THEN json_type(detail_json,'$.expiresAt') IN ('integer','real') ELSE 0 END;
        CREATE TABLE IF NOT EXISTS web_login_failure_buckets (
        id INTEGER PRIMARY KEY AUTOINCREMENT, window INTEGER NOT NULL, ip TEXT NOT NULL,
        method TEXT NOT NULL, reason TEXT NOT NULL, browser TEXT, os TEXT,
        first_at INTEGER NOT NULL, last_at INTEGER NOT NULL, attempts INTEGER NOT NULL,
        UNIQUE(window,ip,method,reason));
        CREATE INDEX IF NOT EXISTS idx_web_login_failures_time ON web_login_failure_buckets(last_at);")?;
    prune(tx, Utc::now().timestamp())
}

// Archive the end at its own timestamp before any cleanup or revocation.
// The original login may age out of the audit log weeks before its expiry.
pub(super) fn archive_expired(tx: &Transaction<'_>, now: i64) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO audit_log(action,detail_json,created_at)
         SELECT 'web_session_ended',json_object('reason','expired','loginMethod',s.login_method,
                'browser',d.browser,'os',d.os,'loginIp',d.login_ip,'label',d.label),s.expires_at
         FROM sessions s JOIN web_session_details d USING(session_hash)
         WHERE s.revoked_at IS NULL AND s.expires_at BETWEEN ?1 AND ?2",
        params![now - AUDIT_LOG_RETENTION_SECS, now],
    )?;
    tx.execute("DELETE FROM sessions WHERE expires_at <= ?1", [now])?;
    Ok(())
}

pub(super) fn prune(conn: &Transaction<'_>, now: i64) -> rusqlite::Result<()> {
    archive_expired(conn, now)?;
    let cutoff = now - AUDIT_LOG_RETENTION_SECS;
    conn.execute(
        "DELETE FROM web_login_failure_buckets WHERE last_at < ?1",
        [cutoff],
    )?;
    conn.execute("DELETE FROM audit_log WHERE created_at < ?1", [cutoff])?;
    Ok(())
}

pub(super) fn failure(
    conn: &Connection,
    source: &LoginSource,
    method: &str,
    reason: &str,
    now: i64,
) -> Result<(), AuthError> {
    // Limit distinct groups per five minutes. Existing groups keep their own counters.
    let window = now.div_euclid(300);
    let ip = source.address().unwrap_or_default();
    let overflow: bool = conn.query_row(
        "SELECT (SELECT count(*) FROM web_login_failure_buckets WHERE window=?1)>=64
        AND NOT EXISTS(SELECT 1 FROM web_login_failure_buckets WHERE window=?1 AND ip=?2 AND method=?3 AND reason=?4)",
        params![window, ip, method, reason],
        |r| r.get(0),
    ).map_err(database_error)?;
    conn.execute("INSERT INTO web_login_failure_buckets(window,ip,method,reason,browser,os,first_at,last_at,attempts)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?7,1) ON CONFLICT(window,ip,method,reason) DO UPDATE SET
        last_at=max(last_at,excluded.last_at), attempts=attempts+1,
        browser=CASE WHEN browser=excluded.browser THEN browser END,os=CASE WHEN os=excluded.os THEN os END",
        params![
            window, if overflow { "*" } else { &ip }, method, reason,
            (!overflow).then_some(source.browser), (!overflow).then_some(source.os), now,
        ],
    ).map_err(database_error)?;
    Ok(())
}

pub(super) enum End<'a> {
    One(&'a str),
    Others(&'a str),
    Oidc,
    All,
}

pub(super) fn record_end(
    tx: &Transaction<'_>,
    now: i64,
    target: End<'_>,
    reason: &str,
) -> Result<(), AuthError> {
    archive_expired(tx, now).map_err(database_error)?;
    let (scope, hash) = match target {
        End::One(h) => ("one", h),
        End::Others(h) => ("others", h),
        End::Oidc => ("oidc", ""),
        End::All => ("all", ""),
    };
    tx.execute(
        "INSERT INTO audit_log(action,detail_json,created_at)
        SELECT 'web_session_ended',json_object('reason',?1,'loginMethod',s.login_method,
        'browser',d.browser,'os',d.os,'loginIp',d.login_ip,'label',d.label),?2
        FROM sessions s JOIN web_session_details d USING(session_hash)
        WHERE s.revoked_at IS NULL AND s.expires_at>?2 AND
        CASE ?3 WHEN 'one' THEN s.session_hash=?4 WHEN 'others' THEN s.session_hash<>?4
        WHEN 'oidc' THEN s.login_method='oidc' ELSE 1 END",
        params![reason, now, scope, hash],
    )
    .map_err(database_error)?;
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HistoryQuery {
    days: Option<i64>,
    kind: Option<String>,
    method: Option<String>,
    cursor: Option<String>,
}

impl AuthStore {
    /// Called on the server's maintenance timer, even when no browser is signed in.
    pub fn prune_login_history(&self) -> Result<(), AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(database_error)?;
        prune(&tx, Utc::now().timestamp()).map_err(database_error)?;
        tx.commit().map_err(database_error)
    }

    pub(crate) fn record_oidc_failure(&self, source: &LoginSource) -> Result<(), AuthError> {
        let conn = self.lock_conn()?;
        failure(&conn, source, "oidc", "oidc", Utc::now().timestamp())
    }

    pub(crate) fn login_history(
        &self,
        session: &ValidatedSession,
        query: HistoryQuery,
    ) -> Result<Value, AuthError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction().map_err(database_error)?;
        let now = Utc::now().timestamp();
        session.require_current(&tx, now)?;
        let days = query.days.unwrap_or(90);
        let kind = query.kind.as_deref().unwrap_or("all");
        let method = query.method.as_deref().unwrap_or("all");
        if !matches!(days, 1 | 7 | 30 | 90)
            || !matches!(kind, "all" | "success" | "failure" | "limited" | "ended")
            || !matches!(method, "all" | "local" | "oidc")
        {
            return Err(AuthError::InvalidSetting("filter"));
        }
        let (before, key) = match query.cursor.as_deref() {
            Some(cursor) => cursor
                .split_once(':')
                .and_then(|(time, key)| Some((time.parse::<i64>().ok()?, key.parse::<i64>().ok()?)))
                .ok_or(AuthError::InvalidSetting("cursor"))?,
            None => (now + 1, 0),
        };
        archive_expired(&tx, now).map_err(database_error)?;
        let mut events = tx
            .prepare(include_str!("history.sql"))
            .map_err(database_error)?
            .query_map(
                params![now - days * 86400, now, kind, method, before, key],
                |r| {
                    let id: i64 = r.get(1)?;
                    Ok(json!({
                        "at": r.get::<_, i64>(0)?, "id": id.to_string(),
                        "kind": r.get::<_, String>(2)?, "reason": r.get::<_, String>(3)?,
                        "loginMethod": r.get::<_, String>(4)?,
                        "browser": r.get::<_, Option<String>>(5)?,
                        "os": r.get::<_, Option<String>>(6)?,
                        "loginIp": r.get::<_, Option<String>>(7)?,
                        "label": r.get::<_, Option<String>>(8)?,
                        "firstAt": r.get::<_, i64>(9)?, "count": r.get::<_, i64>(10)?,
                    }))
                },
            )
            .map_err(database_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(database_error)?;
        let cursor = if events.len() > 30 {
            events.pop();
            Some(format!(
                "{}:{}",
                events[29]["at"],
                events[29]["id"].as_str().unwrap_or_default()
            ))
        } else {
            None
        };
        let latest: Option<i64> = tx.query_row(
            "SELECT max(created_at) FROM web_successful_logins WHERE created_at BETWEEN ?1 AND ?2",
            [now - AUDIT_LOG_RETENTION_SECS, now], |r| r.get(0),
        ).map_err(database_error)?;
        let failed: i64 = tx.query_row(
            "SELECT coalesce(sum(attempts),0) FROM web_login_failure_buckets WHERE last_at BETWEEN ?1 AND ?2 AND reason<>'limited'",
            [now - 7 * 86400, now], |r| r.get(0),
        ).map_err(database_error)?;
        tx.commit().map_err(database_error)?;
        Ok(
            json!({"events":events,"nextCursor":cursor,"lastLoginAt":latest,"failedLastWeek":failed}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_audit_entries_never_fill_pages_summary_or_alerts() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let current = store.test_owner().validated();
        {
            let conn = store.lock_conn().unwrap();
            conn.execute("UPDATE audit_log SET detail_json='{}'", [])
                .unwrap();
            for detail in [
                "{}",
                "invalid",
                r#"{"expiresAt":null}"#,
                r#"{"expiresAt":"legacy"}"#,
            ] {
                conn.execute("INSERT INTO audit_log(action,detail_json,created_at) VALUES ('oidc_login',?1,unixepoch())", [detail]).unwrap();
            }
        }
        let read = || {
            store
                .login_history(&current, HistoryQuery::default())
                .unwrap()
        };
        let initial = read();
        assert!(initial["events"].as_array().unwrap().is_empty());
        assert!(initial["lastLoginAt"].is_null());
        assert!(store.claim_login_alert(&current).unwrap()["alert"].is_null());
        {
            let conn = store.lock_conn().unwrap();
            for _ in 0..31 {
                conn.execute_batch(
                    "INSERT INTO audit_log(action,detail_json,created_at) VALUES
                    ('local_login',json_object('expiresAt',unixepoch()+60),unixepoch()-10),
                    ('local_login','{}',unixepoch())",
                )
                .unwrap();
            }
        }
        let page = read();
        assert_eq!(page["events"].as_array().unwrap().len(), 30);
        assert_eq!(page["lastLoginAt"], page["events"][0]["at"]);
        let alert = store.claim_login_alert(&current).unwrap();
        assert_eq!(alert["alert"]["count"], 31);
        assert_eq!(alert["alert"]["id"], page["events"][0]["id"]);
        let last = store
            .login_history(
                &current,
                HistoryQuery {
                    cursor: Some(page["nextCursor"].as_str().unwrap().into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(last["events"].as_array().unwrap().len(), 1);
        assert!(last["nextCursor"].is_null());
        assert_eq!(
            store
                .lock_conn()
                .unwrap()
                .query_row(
                    "SELECT count(*) FROM audit_log WHERE detail_json='{}'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            33
        );
    }

    #[test]
    fn upgrade_tracks_only_ends_that_happen_after_the_upgrade() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let owner = store.test_owner();
        let other = store.issue_session().unwrap();
        let expired = store.issue_session().unwrap();
        {
            let conn = store.lock_conn().unwrap();
            conn.execute(
                "UPDATE sessions SET expires_at=unixepoch()-60 WHERE session_hash=?1",
                [super::super::sha256_hex(&expired.cookie_value)],
            )
            .unwrap();
            conn.execute_batch("UPDATE audit_log SET detail_json='{}'; DROP TABLE web_session_details; DROP TABLE web_login_failure_buckets;").unwrap();
        }
        drop(store);
        let store = AuthStore::open(dir.path()).unwrap();
        let current = store
            .validate_session(&owner.cookie_value)
            .unwrap()
            .unwrap();
        assert_eq!(store.active_sessions(&current).unwrap().len(), 2);
        let page = store
            .login_history(&current, HistoryQuery::default())
            .unwrap();
        assert_eq!(page["events"], json!([]));
        assert!(store.claim_login_alert(&current).unwrap()["alert"].is_null());
        store.revoke_session_cookie(&other.cookie_value).unwrap();
        drop(store);
        for _ in 0..2 {
            let store = AuthStore::open(dir.path()).unwrap();
            let page = store
                .login_history(&current, HistoryQuery::default())
                .unwrap();
            assert_eq!(page["events"].as_array().unwrap().len(), 1);
            assert_eq!(page["events"][0]["reason"], "logout");
            assert!(page["lastLoginAt"].is_null());
        }
    }

    #[test]
    fn retention_bounded_aggregation_and_stable_pages() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let current = store.test_owner().validated();
        let now = Utc::now().timestamp();
        {
            let conn = store.lock_conn().unwrap();
            for n in 1..=100 {
                let source = LoginSource::new(format!("192.0.2.{n}"), "Windows Chrome/100");
                failure(&conn, &source, "local", "credentials", now).unwrap();
            }
            failure(
                &conn,
                &LoginSource::default(),
                "local",
                "factor",
                now - AUDIT_LOG_RETENTION_SECS - 1,
            )
            .unwrap();
            conn.execute("INSERT INTO audit_log(action,detail_json,created_at) VALUES ('oidc_login',json_object('expiresAt',?1+60),?1),('mcp_token_created','{}',?1),('local_login',json_object('expiresAt',?2+60),?2)",params![now,now-AUDIT_LOG_RETENTION_SECS-1]).unwrap();
            let tx = conn.unchecked_transaction().unwrap();
            prune(&tx, now).unwrap();
            tx.commit().unwrap();
            let count: i64 = conn
                .query_row("SELECT count(*) FROM web_login_failure_buckets", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(count, 65);
        }
        let mut cursor = None;
        let mut ids = std::collections::HashSet::new();
        loop {
            let page = store
                .login_history(
                    &current,
                    HistoryQuery {
                        cursor,
                        ..Default::default()
                    },
                )
                .unwrap();
            assert_eq!(page["failedLastWeek"], 100);
            for event in page["events"].as_array().unwrap() {
                assert!(ids.insert(event["id"].to_string()));
                assert_ne!(event["reason"], "mcp_token_created");
            }
            cursor = page["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(ids.len(), 67);
        let oidc = store
            .login_history(
                &current,
                HistoryQuery {
                    method: Some("oidc".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(oidc["events"].as_array().unwrap().len(), 1);
        assert!(oidc["events"][0]["loginIp"].is_null());
    }

    #[test]
    fn expiry_survives_pruning_the_login_without_duplicating_logout() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let current = store.test_owner().validated();
        let other = store.issue_session().unwrap();
        store.revoke_session_cookie(&other.cookie_value).unwrap();
        let now = Utc::now().timestamp();
        let expiring = store.issue_session().unwrap();
        {
            let conn = store.lock_conn().unwrap();
            let tx = conn.unchecked_transaction().unwrap();
            tx.execute(
                "UPDATE sessions SET expires_at=?1 WHERE session_hash=?2",
                params![now - 60, super::super::sha256_hex(&expiring.cookie_value)],
            )
            .unwrap();
            tx.execute(
                "UPDATE audit_log SET created_at=?1 WHERE action='local_login'",
                [now - AUDIT_LOG_RETENTION_SECS - 1],
            )
            .unwrap();
            prune(&tx, now).unwrap();
            tx.commit().unwrap();
        }
        let ended = || {
            store
                .login_history(
                    &current,
                    HistoryQuery {
                        kind: Some("ended".into()),
                        ..Default::default()
                    },
                )
                .unwrap()
        };
        for _ in 0..2 {
            let page = ended();
            assert_eq!(page["events"].as_array().unwrap().len(), 2);
            assert_eq!(page["events"][0]["reason"], "logout");
            assert_eq!(page["events"][1]["reason"], "expired");
        }
    }
}
