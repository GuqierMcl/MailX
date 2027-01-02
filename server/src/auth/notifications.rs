//! Instance-local notification grants. Only opaque IDs and the minimum
//! routing information needed at arrival leave the authorization store.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, RwLock},
};

use chrono::Utc;
use mailx_core::{MailConnection, MailxCore, NotificationRecovery};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{AuthError, AuthStore, LocalProof, ValidatedSession, database_error, record_audit_tx};
use crate::notifications::channels::{Destination, DestinationEdit, Template};

pub(crate) const MAX_TARGETS: usize = 32;
const MAX_SOURCES: usize = 64;

/// A definitive rejection must take effect even if SQLite cannot yet persist
/// the pause or deletion. Keep at most one rejected revision per destination.
#[derive(Default)]
pub(super) struct RejectedVersions(Mutex<HashMap<String, u32>>);

impl RejectedVersions {
    pub(super) fn retain(&self, ids: &[String]) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|id, _| ids.contains(id));
    }

    pub(super) fn check(&self, id: &str, revision: u32) -> Result<(), AuthError> {
        if self.0.lock().unwrap_or_else(|e| e.into_inner()).get(id) == Some(&revision) {
            return Err(AuthError::RevisionConflict);
        }
        Ok(())
    }
}

pub(crate) fn create_tables(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS notification_targets (
            id TEXT PRIMARY KEY NOT NULL,
            revision INTEGER NOT NULL CHECK(revision > 0),
            kind TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('disabled','enabled','paused')),
            pause_reason TEXT,
            http_confirmation INTEGER,
            config BLOB NOT NULL
        );
        CREATE TABLE IF NOT EXISTS notification_sources (
            target_id TEXT NOT NULL REFERENCES notification_targets(id) ON DELETE CASCADE,
            account_id TEXT NOT NULL,
            mailbox_source_id TEXT NOT NULL,
            PRIMARY KEY(target_id, account_id)
        );",
    )
}

pub(super) fn pause_all(tx: &Transaction<'_>, reason: &str) -> rusqlite::Result<()> {
    tx.execute("UPDATE notification_targets SET state='paused', pause_reason=?1,
                revision=revision+1, http_confirmation=CASE WHEN http_confirmation=revision THEN revision+1 END", [reason])?;
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Source {
    pub account_id: String,
    pub mailbox_source_id: String,
}

impl Source {
    pub(crate) fn current(&self, core: &MailxCore) -> bool {
        core.get_account(&self.account_id).is_ok_and(|account| {
            account.mailbox_source_id == self.mailbox_source_id
                && !matches!(account.connection, MailConnection::Local { .. })
                && account
                    .connection
                    .pop3()
                    .is_none_or(|p| p.initial_sync_completed_at.is_some())
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Grant {
    pub id: String,
    pub revision: u32,
    pub sources: Vec<Source>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Save {
    id: Option<String>,
    revision: Option<u32>,
    name: String,
    sources: Vec<Source>,
    template: Template,
    destination: DestinationEdit,
    confirm_http: bool,
    proof: LocalProof,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TargetRef {
    pub id: String,
    pub revision: u32,
    pub proof: Option<LocalProof>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Enable,
    Disable,
    Delete,
    Reconfirm,
    Test,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    purpose: String,
    id: String,
    name: String,
    sources: Vec<Source>,
    pub template: Template,
    pub destination: Destination,
}

struct Row {
    grant: Grant,
    state: String,
    reason: Option<String>,
    kind: String,
    http_confirmation: Option<u32>,
    config: Vec<u8>,
}

fn payload_too_large(error: &AuthError) -> bool {
    matches!(
        error,
        AuthError::InvalidSetting("barkPayload" | "ntfyPayload")
    )
}

fn read_target(conn: &Connection, id: &str) -> Result<Row, AuthError> {
    let mut row = conn
        .query_row(
            "SELECT revision,kind,state,pause_reason,http_confirmation,CAST(config AS BLOB)
         FROM notification_targets WHERE id=?1",
            [id],
            |r| {
                Ok(Row {
                    grant: Grant {
                        id: id.into(),
                        revision: r.get(0)?,
                        sources: Vec::new(),
                    },
                    kind: r.get(1)?,
                    state: r.get(2)?,
                    reason: r.get(3)?,
                    http_confirmation: r.get(4)?,
                    config: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(database_error)?
        .ok_or(AuthError::RevisionConflict)?;
    let mut statement = conn
        .prepare_cached(
            "SELECT account_id, mailbox_source_id FROM notification_sources
         WHERE target_id=?1 ORDER BY account_id LIMIT 65",
        )
        .map_err(database_error)?;
    row.grant.sources = statement
        .query_map([id], |r| {
            Ok(Source {
                account_id: r.get(0)?,
                mailbox_source_id: r.get(1)?,
            })
        })
        .map_err(database_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(database_error)?;
    Ok(row)
}

fn target_ids(conn: &Connection) -> Result<Vec<String>, AuthError> {
    let mut statement = conn
        .prepare_cached("SELECT id FROM notification_targets ORDER BY rowid LIMIT ?1")
        .map_err(database_error)?;
    statement
        .query_map([MAX_TARGETS as i64], |row| row.get(0))
        .map_err(database_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(database_error)
}

pub(super) fn validate_sources(core: &MailxCore, sources: &[Source]) -> Result<(), AuthError> {
    if sources.is_empty()
        || sources.len() > MAX_SOURCES
        || sources
            .windows(2)
            .any(|pair| pair[0].account_id == pair[1].account_id)
        || sources
            .iter()
            .any(|s| s.account_id.is_empty() || s.mailbox_source_id.is_empty() || !s.current(core))
    {
        return Err(AuthError::InvalidSetting("sources"));
    }
    Ok(())
}

fn audit(tx: &Transaction<'_>, action: &str, id: &str) -> Result<(), AuthError> {
    record_audit_tx(tx, action, &json!({"id":id}).to_string())
}

fn next(revision: u32) -> Result<u32, AuthError> {
    revision.checked_add(1).ok_or(AuthError::RevisionConflict)
}

impl AuthStore {
    #[cfg(test)]
    pub(crate) fn synthetic_target(&self, id: &str) {
        self.synthetic_destination(
            id,
            json!({"kind":"webhook","url":format!("https://example.test/{id}"),"token":null}),
        );
    }

    #[cfg(test)]
    pub(crate) fn synthetic_destination(&self, id: &str, destination: Value) {
        let kind = destination["kind"].as_str().unwrap();
        let config = json!({
            "purpose":"notification-target-v1","id":id,"name":"Fixture",
            "sources":[{"accountId":"a","mailboxSourceId":"current"}],
            "destination":destination,
            "template":{"title":"Mail","text":"{{count}} new"}
        });
        let sealed = self
            .settings_cipher
            .seal(&serde_json::to_vec(&config).unwrap())
            .unwrap();
        let mut conn = self.lock_conn().unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute("INSERT INTO notification_targets (id, revision, kind, state, config) VALUES (?1,1,?2,'enabled',?3)",params![id,kind,sealed]).unwrap();
        tx.execute(
            "INSERT INTO notification_sources VALUES (?1,'a','current')",
            [id],
        )
        .unwrap();
        self.commit_targets(tx).unwrap();
    }

    #[cfg(test)]
    pub(crate) fn install_legacy_template(&self, id: &str, text: String) {
        let conn = self.lock_conn().unwrap();
        let row = read_target(&conn, id).unwrap();
        let mut config = self.open_target(&row).unwrap();
        config.template.text = text;
        let sealed = self
            .settings_cipher
            .seal(&serde_json::to_vec(&config).unwrap())
            .unwrap();
        conn.execute(
            "UPDATE notification_targets SET config=?1 WHERE id=?2",
            params![sealed, id],
        )
        .unwrap();
    }

    fn decode_target(&self, row: &Row) -> Result<Config, AuthError> {
        let bytes = self.settings_cipher.open(&row.config)?;
        let config: Config =
            serde_json::from_slice(&bytes).map_err(|_| AuthError::InvalidSetting("destination"))?;
        if config.purpose != "notification-target-v1"
            || config.id != row.grant.id
            || config.destination.kind() != row.kind
            || config.sources != row.grant.sources
            || (config.destination.is_http() && row.http_confirmation != Some(row.grant.revision))
        {
            return Err(AuthError::InvalidSetting("destination"));
        }
        Ok(config)
    }

    fn open_target(&self, row: &Row) -> Result<Config, AuthError> {
        let config = self.decode_target(row)?;
        config.destination.validate(&config.template)?;
        Ok(config)
    }

    // Older templates may exceed the gateway's encoded limit. Preserve only
    // the edit path (including keep) after checking binding and HTTP consent.
    fn editable_target(&self, row: &Row) -> Option<Config> {
        let config = self.decode_target(row).ok()?;
        if let Err(error) = config.destination.validate(&config.template)
            && !payload_too_large(&error)
        {
            return None;
        }
        Some(config)
    }

    pub(crate) fn initialize_notifications(&self) -> Result<(), AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        create_tables(&tx).map_err(database_error)?;
        super::web_push::create_tables(&tx).map_err(database_error)?;
        tx.commit().map_err(database_error)
    }

    pub(crate) fn prepare_notifications(
        &self,
        recovery: NotificationRecovery,
    ) -> Result<(), AuthError> {
        let mut conn = self.lock_conn()?;
        // Normal startup only reads. Claim a write lock only for an actual
        // repair, preserving the mailbox startup and shutdown ordering.
        let tx = conn.transaction().map_err(database_error)?;
        if recovery == NotificationRecovery::Delivery {
            pause_all(&tx, "settings").map_err(database_error)?;
        }
        for id in target_ids(&tx)? {
            let Ok(row) = read_target(&tx, &id) else {
                // A malformed row must never prevent the mailbox from opening.
                tx.execute(
                    "UPDATE notification_targets SET state='paused', pause_reason='configuration',
                    http_confirmation=NULL WHERE id=?1",
                    [&id],
                )
                .map_err(database_error)?;
                continue;
            };
            if row.state != "paused"
                && let Err(error) = self.open_target(&row)
            {
                tx.execute(
                    "UPDATE notification_targets SET state='paused',
                    pause_reason=CASE WHEN ?2 THEN 'payloadTooLarge' ELSE 'configuration' END,
                    revision=revision+1, http_confirmation=CASE WHEN ?2 AND http_confirmation=revision
                    THEN revision+1 END WHERE id=?1",
                    params![id, payload_too_large(&error)],
                )
                .map_err(database_error)?;
            }
        }
        self.commit_targets(tx)
    }

    pub(crate) fn reject_delivery(&self, id: &str, revision: u32, push: bool) {
        let rejected = if push {
            &self.rejected_pushes
        } else {
            &self.rejected_targets
        };
        rejected
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_owned(), revision);
        self.notification_changes.send_replace(());
    }

    fn commit_targets(&self, tx: Transaction<'_>) -> Result<(), AuthError> {
        let mut grants = Vec::new();
        let ids = target_ids(&tx)?;
        for id in &ids {
            if let Ok(row) = read_target(&tx, id)
                && row.state == "enabled"
            {
                grants.push(row.grant);
            }
        }
        self.commit_grant_snapshot(tx, &self.notification_grants, grants)?;
        self.rejected_targets.retain(&ids);
        Ok(())
    }

    pub(super) fn commit_grant_snapshot<T: Eq>(
        &self,
        tx: Transaction<'_>,
        snapshot: &RwLock<Arc<Vec<T>>>,
        grants: Vec<T>,
    ) -> Result<(), AuthError> {
        // The caller holds the single auth connection through publication. Readers
        // can keep using the last snapshot while SQLite commits. Every delivery
        // rechecks the captured revision against the database before attempting it.
        let previous = snapshot
            .read()
            .map_err(|_| AuthError::Internal("notification grants unavailable".into()))?
            .clone();
        tx.commit().map_err(database_error)?;
        if *previous != grants {
            let next = Arc::new(grants);
            *snapshot.write().unwrap_or_else(|e| e.into_inner()) = next;
            self.notification_changes.send_replace(());
        }
        Ok(())
    }

    pub(crate) fn notification_grants(&self) -> Option<Arc<Vec<Grant>>> {
        Some(self.notification_grants.read().ok()?.clone())
    }

    pub(crate) fn notification_targets(
        &self,
        session: &ValidatedSession,
    ) -> Result<Vec<Value>, AuthError> {
        let conn = self.lock_conn()?;
        session.require_current(&conn, Utc::now().timestamp())?;
        let mut targets = Vec::new();
        for id in target_ids(&conn)? {
            let Ok(row) = read_target(&conn, &id) else {
                continue;
            };
            let config = self.editable_target(&row);
            let summary = config.as_ref().and_then(|c| c.destination.summary().ok());
            let invalid = summary.is_none();
            targets.push(json!({
                "id":id, "revision":row.grant.revision, "sources":row.grant.sources,
                "state":if invalid { "paused" } else { &row.state },
                "pauseReason":if invalid { Some("configuration") } else { row.reason.as_deref() },
                "name":config.as_ref().map(|c| c.name.as_str()).unwrap_or_default(),
                "template":config.as_ref().map(|c| &c.template),
                "destination":summary.unwrap_or_else(|| json!({"kind":row.kind,"origin":""})),
                "lastResult":null,"dropped":0
            }));
        }
        Ok(targets)
    }

    pub(crate) fn save_notification_target(
        &self,
        session: &ValidatedSession,
        ip: &str,
        core: &MailxCore,
        request: Save,
    ) -> Result<Value, AuthError> {
        let Save {
            id,
            revision,
            name,
            mut sources,
            template,
            destination,
            confirm_http,
            proof,
        } = request;
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err(AuthError::InvalidSetting("name"));
        }
        sources.sort();
        self.with_proof_transaction(session, &proof, ip, |tx, _| {
            validate_sources(core, &sources)?;
            let old = match (id.as_deref(), revision) {
                (None, None) => {
                    if target_ids(&tx)?.len() >= MAX_TARGETS { return Err(AuthError::InvalidSetting("targets")); }
                    None
                }
                (Some(key), Some(v)) => {
                    let row = read_target(&tx, key)?;
                    if row.grant.revision != v { return Err(AuthError::RevisionConflict); }
                    Some(row)
                }
                _ => return Err(AuthError::InvalidSetting("revision")),
            };
            let previous = old.as_ref().and_then(|row| self.editable_target(row));
            let destination = destination.resolve(previous.as_ref().map(|c| &c.destination))?;
            destination.validate(&template)?;
            let id = id.unwrap_or_else(|| Uuid::new_v4().to_string());
            let config = Config { purpose: "notification-target-v1".into(), id:id.clone(), name:name.into(), sources, template, destination };
            if Some(&config) == previous.as_ref() {
                tx.commit().map_err(database_error)?;
                return Ok(json!({"id":id,"revision":revision}));
            }
            if config.destination.is_http() && !confirm_http {
                return Err(AuthError::InvalidSetting("confirmHttp"));
            }
            let revision = next(revision.unwrap_or(0))?;
            let reason = old.as_ref().and_then(|row| {
                if previous.is_none() { Some("configuration") }
                else if row.state == "paused" { Some(row.reason.as_deref().unwrap_or("configuration")) }
                else { None }
            });
            let state = if reason.is_some() { "paused" } else { "disabled" };
            let bytes = Zeroizing::new(serde_json::to_vec(&config).map_err(|_| AuthError::InvalidSetting("destination"))?);
            let sealed = self.settings_cipher.seal(&bytes)?;
            let confirmation = config.destination.is_http().then_some(revision);
            tx.execute("INSERT INTO notification_targets (id,revision,kind,state,pause_reason,http_confirmation,config)
                VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,
                kind=excluded.kind,state=excluded.state,pause_reason=excluded.pause_reason,
                http_confirmation=excluded.http_confirmation,config=excluded.config",
                params![id,revision,config.destination.kind(),state,reason,confirmation,sealed]).map_err(database_error)?;
            tx.execute("DELETE FROM notification_sources WHERE target_id=?1", [&id]).map_err(database_error)?;
            for source in &config.sources {
                tx.execute("INSERT INTO notification_sources (target_id,account_id,mailbox_source_id) VALUES (?1,?2,?3)",
                    params![id,source.account_id,source.mailbox_source_id]).map_err(database_error)?;
            }
            audit(&tx, "notification_saved", &id)?;
            self.commit_targets(tx)?;
            Ok(json!({"id":id,"revision":revision}))
        })
    }

    pub(crate) fn change_notification_target(
        &self,
        session: &ValidatedSession,
        ip: &str,
        core: Option<&MailxCore>,
        action: Action,
        target: &TargetRef,
    ) -> Result<Value, AuthError> {
        let apply = |tx: Transaction<'_>, now| {
            session.require_current(&tx, now)?;
            let id = &target.id;
            let row = read_target(&tx, id)?;
            if row.grant.revision != target.revision {
                return Err(AuthError::RevisionConflict);
            }
            let mut revision = target.revision;
            match action {
                Action::Delete => {
                    tx.execute("DELETE FROM notification_sources WHERE target_id=?1", [id])
                        .map_err(database_error)?;
                    tx.execute("DELETE FROM notification_targets WHERE id=?1", [id])
                        .map_err(database_error)?;
                    audit(&tx, "notification_deleted", id)?;
                }
                Action::Test => {
                    if row.state == "paused" {
                        return Err(AuthError::InvalidSetting("state"));
                    }
                    self.open_target(&row)?;
                    audit(&tx, "notification_test", id)?;
                }
                Action::Disable if row.state != "enabled" => {}
                Action::Enable if row.state == "enabled" => {}
                Action::Disable | Action::Enable | Action::Reconfirm => {
                    if (action == Action::Reconfirm) != (row.state == "paused") {
                        return Err(AuthError::InvalidSetting("state"));
                    }
                    if action != Action::Disable {
                        validate_sources(
                            core.ok_or(AuthError::InvalidSetting("sources"))?,
                            &row.grant.sources,
                        )?;
                    }
                    let valid = self.open_target(&row);
                    let (state, audit_action) = match action {
                        Action::Enable => ("enabled", "notification_enabled"),
                        Action::Reconfirm => ("disabled", "notification_reconfirmed"),
                        _ => ("disabled", "notification_disabled"),
                    };
                    revision = next(revision)?;
                    let (state, reason, confirmation) = match valid {
                        Ok(config) => (
                            state,
                            None,
                            config.destination.is_http().then_some(revision),
                        ),
                        Err(_) if action == Action::Disable => {
                            ("paused", Some("configuration"), None)
                        }
                        Err(error) => return Err(error),
                    };
                    tx.execute("UPDATE notification_targets SET revision=?2,state=?3,pause_reason=?4,http_confirmation=?5 WHERE id=?1",
                        params![id,revision,state,reason,confirmation]).map_err(database_error)?;
                    audit(&tx, audit_action, id)?;
                }
            }
            self.commit_targets(tx)?;
            Ok(json!({"id":id,"revision":revision}))
        };
        if action == Action::Disable {
            let mut conn = self.lock_conn()?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(database_error)?;
            apply(tx, Utc::now().timestamp())
        } else {
            let proof = target
                .proof
                .as_ref()
                .ok_or(AuthError::InvalidSetting("proof"))?;
            self.with_proof_transaction(session, proof, ip, apply)
        }
    }

    /// Every attempt reads the database, including while there are no sessions.
    pub(crate) fn with_delivery<T>(
        &self,
        id: &str,
        revision: u32,
        test_session: Option<&ValidatedSession>,
        source: Option<&Source>,
        authorize: impl FnOnce(Config) -> T,
    ) -> Result<T, AuthError> {
        let conn = self.lock_conn()?;
        self.rejected_targets.check(id, revision)?;
        let row = read_target(&conn, id)?;
        if row.grant.revision != revision || row.state == "paused" {
            return Err(AuthError::RevisionConflict);
        }
        if let Some(session) = test_session {
            session.require_current(&conn, Utc::now().timestamp())?;
        } else if row.state != "enabled" || !source.is_some_and(|s| row.grant.sources.contains(s)) {
            return Err(AuthError::RevisionConflict);
        }
        // Hand off under the same short lock as disable/delete. No database
        // guard is retained while polling the returned transport future.
        Ok(authorize(self.open_target(&row)?))
    }

    pub(crate) fn suspend_notification_target(
        &self,
        id: &str,
        revision: u32,
        reason: &'static str,
    ) -> Result<(), AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let changed = tx.execute("UPDATE notification_targets SET revision=revision+1,state='paused',pause_reason=?3,
            http_confirmation=CASE WHEN http_confirmation=revision THEN revision+1 END WHERE id=?1 AND revision=?2",
            params![id,revision,reason]).map_err(database_error)?;
        if changed != 0 {
            audit(&tx, "notification_paused", id)?;
        }
        self.commit_targets(tx)
    }
}
