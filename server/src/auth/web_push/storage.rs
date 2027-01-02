use super::*;
use crate::access::Access;

pub(crate) fn create_tables(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS web_push_identity (
            id INTEGER PRIMARY KEY CHECK(id=1),
            key_version TEXT NOT NULL,
            secret BLOB NOT NULL
        );
        CREATE TABLE IF NOT EXISTS web_push_subscriptions (
            id TEXT PRIMARY KEY NOT NULL,
            revision INTEGER NOT NULL CHECK(revision > 0),
            session_hash TEXT NOT NULL REFERENCES sessions(session_hash) ON DELETE CASCADE,
            origin TEXT NOT NULL,
            expires_at INTEGER NOT NULL,
            key_version TEXT NOT NULL,
            endpoint_hash TEXT NOT NULL UNIQUE,
            config BLOB NOT NULL,
            UNIQUE(session_hash,origin)
        );
        CREATE TABLE IF NOT EXISTS web_push_sources (
            subscription_id TEXT NOT NULL REFERENCES web_push_subscriptions(id) ON DELETE CASCADE,
            account_id TEXT NOT NULL,
            mailbox_source_id TEXT NOT NULL,
            verification_hint INTEGER NOT NULL DEFAULT 0 CHECK(verification_hint IN (0,1)),
            PRIMARY KEY(subscription_id,account_id)
        );
        CREATE TRIGGER IF NOT EXISTS web_push_session_revoked
        AFTER UPDATE OF revoked_at ON sessions WHEN NEW.revoked_at IS NOT NULL
        BEGIN
            DELETE FROM web_push_subscriptions WHERE session_hash=NEW.session_hash;
        END;",
    )?;
    // The legacy hint is the only consent a pre-upgrade record can possess.
    // The sealed record is upgraded lazily on its next authenticated write.
    let upgraded: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('web_push_sources') WHERE name='verification_mode')", [],|r|r.get(0))?;
    if !upgraded {
        tx.execute_batch("ALTER TABLE web_push_sources ADD COLUMN verification_mode INTEGER NOT NULL DEFAULT 0 CHECK(verification_mode BETWEEN 0 AND 2);
        ALTER TABLE web_push_sources ADD COLUMN verification_grant INTEGER NOT NULL DEFAULT 0 CHECK(verification_grant BETWEEN 0 AND 2);
        UPDATE web_push_sources SET verification_mode=1,verification_grant=1 WHERE verification_hint=1;")?;
    }
    Ok(())
}

/// Remove grants in the same transaction as the access change, so restoring an
/// origin later cannot reactivate an earlier registration.
pub(crate) fn retain_allowed_origins(
    tx: &Transaction<'_>,
    access: &Access,
) -> Result<(), AuthError> {
    if access.public_origin.is_empty()
        || !tx
            .table_exists(None, "web_push_subscriptions")
            .map_err(database_error)?
    {
        return Ok(());
    }
    let mut statement = tx
        .prepare("SELECT DISTINCT origin FROM web_push_subscriptions")
        .map_err(database_error)?;
    let origins = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(database_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(database_error)?;
    for origin in origins {
        if !access.allows(&origin) {
            tx.execute(
                "DELETE FROM web_push_subscriptions WHERE origin=?1",
                [origin],
            )
            .map_err(database_error)?;
        }
    }
    Ok(())
}

pub(super) fn ids(conn: &Connection) -> Result<Vec<String>, AuthError> {
    let mut statement = conn
        .prepare_cached("SELECT id FROM web_push_subscriptions ORDER BY rowid LIMIT ?1")
        .map_err(database_error)?;
    statement
        .query_map([MAX_SUBSCRIPTIONS as i64], |row| row.get(0))
        .map_err(database_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(database_error)
}

fn sources(conn: &Connection, id: &str) -> Result<Vec<PushSource>, AuthError> {
    let mut statement = conn
        .prepare_cached(
            "SELECT account_id,mailbox_source_id,verification_mode,verification_grant
        FROM web_push_sources WHERE subscription_id=?1 ORDER BY account_id LIMIT 65",
        )
        .map_err(database_error)?;
    statement
        .query_map([id], |row| {
            Ok(PushSource {
                account_id: row.get(0)?,
                mailbox_source_id: row.get(1)?,
                verification_mode: VerificationMode::from_index(row.get(2)?)?,
                verification_grant: VerificationMode::from_index(row.get(3)?)?,
            })
        })
        .map_err(database_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(database_error)
}

impl AuthStore {
    pub(super) fn push_identity(&self, conn: &Connection) -> Result<Option<Identity>, AuthError> {
        let row = conn
            .query_row(
                "SELECT key_version, CAST(secret AS BLOB) FROM web_push_identity WHERE id=1",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
            .optional()
            .map_err(database_error)?;
        let Some((version, sealed)) = row else {
            return Ok(None);
        };
        let Ok(raw) = self.settings_cipher.open(&sealed) else {
            return Ok(None);
        };
        let Some(key) = raw.strip_prefix(KEY_PURPOSE) else {
            return Ok(None);
        };
        Ok(Identity::from_key(Zeroizing::new(key.to_vec()))
            .ok()
            .filter(|identity| identity.version == version))
    }

    pub(super) fn push_record(
        &self,
        conn: &Connection,
        id: &str,
        version: &str,
        now_ms: i64,
    ) -> Result<Option<Record>, AuthError> {
        let mut statement = conn.prepare_cached(
            "SELECT w.revision,w.session_hash,w.origin,w.expires_at,w.endpoint_hash,CAST(w.config AS BLOB),s.expires_at
             FROM web_push_subscriptions w JOIN owner_sessions s ON s.session_hash=w.session_hash
             WHERE w.id=?1 AND w.key_version=?2 AND w.expires_at>?3 AND s.expires_at>?4"
        ).map_err(database_error)?;
        let mut rows = statement
            .query(params![id, version, now_ms, now_ms / 1000])
            .map_err(database_error)?;
        let Some(row) = rows.next().map_err(database_error)? else {
            return Ok(None);
        };
        let sealed: Vec<u8> = row.get(5).map_err(database_error)?;
        let Ok(bytes) = self.settings_cipher.open(&sealed) else {
            return Ok(None);
        };
        let Ok(mut record) = serde_json::from_slice::<Record>(&bytes) else {
            return Ok(None);
        };
        let grant = &mut record.grant;
        if record.purpose != PURPOSE
            || record.key_version != version
            || grant.id != id
            || grant.revision != row.get::<_, u32>(0).map_err(database_error)?
            || grant.session_hash != row.get::<_, String>(1).map_err(database_error)?
            || grant.origin != row.get::<_, String>(2).map_err(database_error)?
            || grant.expires_at != row.get::<_, i64>(3).map_err(database_error)?
            || sha256_hex(&record.subscription.endpoint)
                != row.get::<_, String>(4).map_err(database_error)?
            || grant.sources.is_empty()
            || grant.sources != sources(conn, id)?
            || record.subscription.validate().is_err()
            || self.require_push_origin(&grant.origin).is_err()
        {
            return Ok(None);
        }
        let login_deadline = row
            .get::<_, i64>(6)
            .map_err(database_error)?
            .saturating_mul(1000);
        grant.expires_at = grant.expires_at.min(login_deadline);
        Ok(Some(record))
    }

    pub(super) fn write_push_record(
        &self,
        tx: &Transaction<'_>,
        record: &Record,
    ) -> Result<(), AuthError> {
        let bytes = Zeroizing::new(
            serde_json::to_vec(record)
                .map_err(|_| AuthError::InvalidSetting("pushSubscription"))?,
        );
        let sealed = self.settings_cipher.seal(&bytes)?;
        let grant = &record.grant;
        tx.execute("INSERT INTO web_push_subscriptions (id,revision,session_hash,origin,expires_at,key_version,endpoint_hash,config)
            VALUES (?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,
            expires_at=excluded.expires_at, endpoint_hash=excluded.endpoint_hash,config=excluded.config",
            params![grant.id,grant.revision,grant.session_hash,grant.origin,grant.expires_at,record.key_version,
                sha256_hex(&record.subscription.endpoint),sealed]).map_err(database_error)?;
        tx.execute(
            "DELETE FROM web_push_sources WHERE subscription_id=?1",
            [&grant.id],
        )
        .map_err(database_error)?;
        for source in &grant.sources {
            tx.execute("INSERT INTO web_push_sources (subscription_id,account_id,mailbox_source_id,verification_hint,verification_mode,verification_grant)
                VALUES (?1,?2,?3,?4,?5,?6)",params![grant.id,source.account_id,source.mailbox_source_id,source.verification_mode!=VerificationMode::Off,source.verification_mode as u8,source.verification_grant as u8])
                .map_err(database_error)?;
        }
        Ok(())
    }

    pub(super) fn register_push_record(
        &self,
        tx: &Transaction<'_>,
        session: &ValidatedSession,
        mut record: Record,
    ) -> Result<PushGrant, AuthError> {
        let now = Utc::now();
        session.require_current(tx, now.timestamp())?;
        self.require_push_origin(&record.grant.origin)?;
        let identity = self.push_identity(tx)?.ok_or(AuthError::RevisionConflict)?;
        if identity.version != record.key_version {
            return Err(AuthError::RevisionConflict);
        }
        let login_deadline = tx
            .query_row(
                "SELECT expires_at FROM owner_sessions WHERE session_hash=?1",
                [&session.session_hash],
                |row| row.get::<_, i64>(0),
            )
            .map_err(database_error)?
            .saturating_mul(1000);
        record.grant.expires_at = record.grant.expires_at.min(login_deadline);
        if record.grant.expires_at <= now.timestamp_millis() {
            return Err(AuthError::InvalidSetting("expirationTime"));
        }
        let editing = !record.grant.id.is_empty();
        let mut occupied = 0;
        let mut previous = None;
        for id in ids(tx)? {
            let Some(old) = self.push_record(tx, &id, &identity.version, now.timestamp_millis())?
            else {
                tx.execute("DELETE FROM web_push_subscriptions WHERE id=?1", [id])
                    .map_err(database_error)?;
                continue;
            };
            occupied += 1;
            if old.grant.session_hash == session.session_hash
                && old.grant.origin == record.grant.origin
            {
                previous = Some(old);
            } else if old.subscription.endpoint == record.subscription.endpoint {
                return Err(AuthError::RevisionConflict);
            }
        }
        if let Some(old) = previous {
            if editing
                && (old.grant.id != record.grant.id || old.grant.revision != record.grant.revision)
            {
                return Err(AuthError::RevisionConflict);
            }
            record.grant.id.clone_from(&old.grant.id);
            record.grant.revision = old.grant.revision;
            if record == old {
                return Ok(old.grant);
            }
            if !editing {
                return Err(AuthError::RevisionConflict);
            }
        } else if editing {
            return Err(AuthError::RevisionConflict);
        } else {
            if occupied >= MAX_SUBSCRIPTIONS {
                return Err(AuthError::InvalidSetting("pushSubscriptions"));
            }
            record.grant.id = Uuid::new_v4().to_string();
        }
        record.grant.revision = record
            .grant
            .revision
            .checked_add(1)
            .ok_or(AuthError::RevisionConflict)?;
        self.write_push_record(tx, &record)?;
        audit(tx, "web_push_registered", &record.grant.id)?;
        Ok(record.grant)
    }

    pub(super) fn commit_push_grants(
        &self,
        tx: Transaction<'_>,
        remove_hints: bool,
    ) -> Result<(), AuthError> {
        let now = Utc::now().timestamp_millis();
        let mut grants = Vec::new();
        let ids = ids(&tx)?;
        if !ids.is_empty() {
            let identity = self.push_identity(&tx)?;
            for id in &ids {
                let valid = match &identity {
                    Some(identity) => self.push_record(&tx, id, &identity.version, now)?,
                    None => None,
                };
                let Some(mut record) = valid else {
                    tx.execute("DELETE FROM web_push_subscriptions WHERE id=?1", [id])
                        .map_err(database_error)?;
                    continue;
                };
                if remove_hints
                    && record
                        .grant
                        .sources
                        .iter()
                        .any(|source| source.verification_grant != VerificationMode::Off)
                {
                    for source in &mut record.grant.sources {
                        source.verification_mode = VerificationMode::Off;
                        source.verification_grant = VerificationMode::Off;
                    }
                    record.grant.revision = record
                        .grant
                        .revision
                        .checked_add(1)
                        .ok_or(AuthError::RevisionConflict)?;
                    self.write_push_record(&tx, &record)?;
                    audit(&tx, "web_push_hints_revoked", &record.grant.id)?;
                }
                grants.push(record.grant);
            }
        }
        self.commit_grant_snapshot(tx, &self.push_grants, grants)?;
        self.rejected_pushes.retain(&ids);
        Ok(())
    }
}
