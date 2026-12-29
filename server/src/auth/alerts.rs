//! Each browser login owns its own delivery position. Tabs share a short lease.
use super::{AUDIT_LOG_RETENTION_SECS, AuthError, AuthStore, ValidatedSession, database_error};
use chrono::Utc;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

const LEASE_SECONDS: i64 = 20;

impl AuthStore {
    pub(crate) fn claim_login_alert(&self, session: &ValidatedSession) -> Result<Value, AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        session.require_current(&tx, now)?;
        let (after, until): (i64, Option<i64>) = tx
            .query_row(
                "SELECT notified_id, claim_until FROM web_session_details WHERE session_hash=?1",
                [&session.session_hash],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(database_error)?;
        if let Some(until) = until.filter(|deadline| *deadline > now) {
            return Ok(json!({"alert": null, "retryAfter": until - now}));
        }
        let latest = tx.query_row(
            "SELECT id, created_at, action='oidc_login', detail_json->>'browser',
                    detail_json->>'os', detail_json->>'loginIp', count(*) OVER ()
             FROM web_successful_logins WHERE id>?1 AND created_at BETWEEN ?2 AND ?3 AND action IN ('local_login','oidc_login')
             ORDER BY id DESC LIMIT 1",
            params![after, now - AUDIT_LOG_RETENTION_SECS, now],
            |r| {
                let id: i64 = r.get(0)?;
                Ok((id, json!({
                    "id": id.to_string(), "at": r.get::<_, i64>(1)?,
                    "loginMethod": if r.get::<_, bool>(2)? { "oidc" } else { "local" },
                    "browser": r.get::<_, Option<String>>(3)?,
                    "os": r.get::<_, Option<String>>(4)?,
                    "loginIp": r.get::<_, Option<String>>(5)?,
                    "count": r.get::<_, i64>(6)?,
                })))
            },
        ).optional().map_err(database_error)?;
        let Some((through, mut alert)) = latest else {
            return Ok(json!({"alert": null}));
        };
        let claim_id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "UPDATE web_session_details SET claim_id=?1, claim_until=?2, claim_through=?3
             WHERE session_hash=?4",
            params![claim_id, now + LEASE_SECONDS, through, session.session_hash],
        )
        .map_err(database_error)?;
        tx.commit().map_err(database_error)?;
        alert["claimId"] = Value::String(claim_id);
        Ok(json!({"alert": alert}))
    }

    pub(crate) fn acknowledge_login_alert(
        &self,
        session: &ValidatedSession,
        id: &str,
    ) -> Result<bool, AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        session.require_current(&tx, Utc::now().timestamp())?;
        // A late acknowledgement is safe until another tab replaces the claim.
        // Never acknowledge logins that arrived while the alert was being shown.
        let changed = tx
            .execute(
                "UPDATE web_session_details SET notified_id=claim_through,
                claim_id=NULL, claim_until=NULL, claim_through=NULL
             WHERE session_hash=?1 AND claim_id=?2",
                params![session.session_hash, id],
            )
            .map_err(database_error)?;
        tx.commit().map_err(database_error)?;
        Ok(changed == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_tab_can_recover_an_abandoned_claim_after_restart() {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let current = store.test_owner().validated();
        store.issue_session().unwrap();
        let old = store.claim_login_alert(&current).unwrap();
        assert_eq!(old["alert"]["count"], 1);
        drop(store);
        let store = AuthStore::open(dir.path()).unwrap();
        assert!(store.claim_login_alert(&current).unwrap()["alert"].is_null());
        store
            .lock_conn()
            .unwrap()
            .execute("UPDATE web_session_details SET claim_until=0", [])
            .unwrap();
        let new = store.claim_login_alert(&current).unwrap();
        assert_eq!(old["alert"]["id"], new["alert"]["id"]);
        assert!(
            !store
                .acknowledge_login_alert(&current, old["alert"]["claimId"].as_str().unwrap())
                .unwrap()
        );
        assert!(
            store
                .acknowledge_login_alert(&current, new["alert"]["claimId"].as_str().unwrap())
                .unwrap()
        );
        assert!(store.claim_login_alert(&current).unwrap()["alert"].is_null());
    }
}
