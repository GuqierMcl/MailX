//! Browser push subscriptions are grants of the creating login and workbench origin.

mod storage;
mod verification;
pub(crate) use verification::VerificationMode;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use chrono::Utc;
use mailx_core::{MailxCore, NotificationRecovery, SettingsStore};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    AuthError, AuthStore, LocalProof, ValidatedSession, database_error,
    notifications::{Source, validate_sources},
    record_audit_tx, sha256_hex,
};
use crate::notifications::push_wire::{self, Subscription};

pub(crate) use storage::{create_tables, retain_allowed_origins};

const MAX_SUBSCRIPTIONS: usize = 32;
const PURPOSE: &str = "web-push-subscription-v1";
const KEY_PURPOSE: &[u8] = b"web-push-vapid-v1\0";

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[serde(try_from = "verification::SavedSource")]
pub(crate) struct PushSource {
    pub account_id: String,
    pub mailbox_source_id: String,
    pub verification_mode: VerificationMode,
    pub verification_grant: VerificationMode,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PushGrant {
    pub id: String,
    pub revision: u32,
    pub session_hash: String,
    pub origin: String,
    /// Earlier of the login and browser subscription deadlines, in Unix milliseconds.
    pub expires_at: i64,
    pub sources: Vec<PushSource>,
}

impl PushGrant {
    fn binding(&self) -> Value {
        let sources: Vec<_> = self
            .sources
            .iter()
            .map(|source| {
                json!({
                    "accountId":source.account_id, "mailboxSourceId":source.mailbox_source_id,
                    "verificationMode":source.verification_mode,
                    "verificationHint":source.verification_mode!=VerificationMode::Off,
                })
            })
            .collect();
        json!({"id": self.id, "revision": self.revision, "origin": self.origin,
            "expiresAt": self.expires_at, "sources": sources})
    }

    fn view(&self, conn: &Connection, local: bool) -> Result<Value, AuthError> {
        let mut view = self.binding();
        if local {
            for (index, source) in self.sources.iter().enumerate() {
                view["sources"][index]["verificationGrant"] = json!(source.verification_grant);
            }
        }
        let label:Option<String> = conn.query_row(
            "SELECT COALESCE(NULLIF(label,''),trim(COALESCE(browser,'') || ' ' || COALESCE(os,''))) FROM web_session_details WHERE session_hash=?1",
            [&self.session_hash], |row|row.get(0),
        ).optional().map_err(database_error)?;
        if let Some(label) = label.filter(|s| !s.is_empty()) {
            view["deviceLabel"] = json!(label);
        }
        Ok(view)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RegistrationSource {
    account_id: String,
    mailbox_source_id: String,
    verification_hint: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Register {
    id: Option<String>,
    revision: Option<u32>,
    proof: LocalProof,
    sources: Vec<RegistrationSource>,
    key_version: String,
    subscription: Subscription,
    expiration_time: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PushRef {
    pub id: String,
    pub revision: u32,
    proof: Option<LocalProof>,
}

pub(crate) struct PushConfig {
    pub grant: PushGrant,
    pub subscription: Subscription,
    pub key: Zeroizing<Vec<u8>>,
    /// The operator contact disclosed to the push service.
    pub contact: Option<String>,
}

struct Identity {
    key: Zeroizing<Vec<u8>>,
    public: String,
    version: String,
}

impl Identity {
    fn from_key(key: Zeroizing<Vec<u8>>) -> Result<Self, AuthError> {
        let public = push_wire::public_key(&key)?;
        let version = sha256_hex(&public);
        Ok(Self {
            key,
            public,
            version,
        })
    }

    fn view(&self) -> Value {
        json!({"keyVersion":self.version, "publicKey":self.public})
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(test, derive(Clone))]
#[serde(deny_unknown_fields)]
struct Record {
    purpose: String,
    grant: PushGrant,
    key_version: String,
    subscription: Subscription,
}

fn audit(tx: &Transaction<'_>, action: &str, id: &str) -> Result<(), AuthError> {
    record_audit_tx(tx, action, &json!({"id": id}).to_string())
}

impl AuthStore {
    fn require_push_origin(&self, origin: &str) -> Result<(), AuthError> {
        if !self.settings().values.access.allows(origin)
            || !Url::parse(origin).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.origin().ascii_serialization() == origin
            })
        {
            return Err(AuthError::InvalidSetting("origin"));
        }
        Ok(())
    }

    pub(crate) fn push_grants(&self) -> Option<Arc<Vec<PushGrant>>> {
        let mut grants = self.push_grants.read().ok()?.clone();
        // A subscription may expire without any session or database change.
        // Keep snapshots already attached to earlier SSE events intact.
        let now = Utc::now().timestamp_millis();
        if grants.iter().any(|grant| grant.expires_at <= now) {
            Arc::make_mut(&mut grants).retain(|grant| grant.expires_at > now);
        }
        Some(grants)
    }

    pub(crate) fn prepare_push_grants(
        &self,
        recovery: NotificationRecovery,
    ) -> Result<(), AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(database_error)?;
        if recovery == NotificationRecovery::Delivery {
            tx.execute("DELETE FROM web_push_subscriptions", [])
                .map_err(database_error)?;
        }
        self.commit_push_grants(tx, recovery == NotificationRecovery::Preview)
    }

    pub(crate) fn revoke_push_hints(&self) -> Result<(), AuthError> {
        self.prepare_push_grants(NotificationRecovery::Preview)
    }

    pub(crate) fn refresh_push_grants(&self) -> Result<(), AuthError> {
        self.prepare_push_grants(NotificationRecovery::Intact)
    }

    pub(crate) fn get_web_push(
        &self,
        session: &ValidatedSession,
        origin: &str,
    ) -> Result<Value, AuthError> {
        let conn = self.lock_conn()?;
        let now = Utc::now();
        session.require_current(&conn, now.timestamp())?;
        self.require_push_origin(origin)?;
        let identity = self.push_identity(&conn)?;
        let mut current = None;
        let mut others = Vec::new();
        if let Some(identity) = &identity {
            for id in storage::ids(&conn)? {
                let Some(record) =
                    self.push_record(&conn, &id, &identity.version, now.timestamp_millis())?
                else {
                    continue;
                };
                let grant = &record.grant;
                if grant.session_hash == session.session_hash && grant.origin == origin {
                    let mut view = grant.view(&conn, true)?;
                    view["endpointHash"] = json!(sha256_hex(&record.subscription.endpoint));
                    current = Some(view);
                } else {
                    others.push(grant.view(&conn, false)?);
                }
            }
        }
        Ok(
            json!({"identity":identity.as_ref().map(Identity::view),"current":current,"others":others}),
        )
    }

    pub(crate) fn prepare_web_push(
        &self,
        session: &ValidatedSession,
        origin: &str,
    ) -> Result<Value, AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        session.require_current(&tx, Utc::now().timestamp())?;
        self.require_push_origin(origin)?;
        if let Some(identity) = self.push_identity(&tx)? {
            return Ok(identity.view());
        }
        let identity = Identity::from_key(push_wire::generate_key()?)?;
        let mut raw = Zeroizing::new(Vec::with_capacity(KEY_PURPOSE.len() + identity.key.len()));
        raw.extend_from_slice(KEY_PURPOSE);
        raw.extend_from_slice(&identity.key);
        let sealed = self.settings_cipher.seal(&raw)?;
        // A replacement identity requires fresh browser registration.
        tx.execute("DELETE FROM web_push_subscriptions", [])
            .map_err(database_error)?;
        tx.execute(
            "INSERT INTO web_push_identity(id,key_version,secret) VALUES (1,?1,?2)
            ON CONFLICT(id) DO UPDATE SET key_version=excluded.key_version,secret=excluded.secret",
            params![identity.version, sealed],
        )
        .map_err(database_error)?;
        record_audit_tx(&tx, "web_push_prepared", "{}")?;
        self.commit_push_grants(tx, false)?;
        Ok(identity.view())
    }

    pub(crate) fn register_web_push(
        &self,
        session: &ValidatedSession,
        origin: &str,
        ip: &str,
        core: &MailxCore,
        settings: &SettingsStore,
        request: Register,
    ) -> Result<Value, AuthError> {
        let Register {
            id,
            revision,
            proof,
            mut sources,
            key_version,
            subscription,
            expiration_time,
        } = request;
        let (id, revision) = match (id, revision) {
            (None, None) => (String::new(), 0),
            (Some(id), Some(revision)) if !id.is_empty() && revision > 0 => (id, revision),
            _ => return Err(AuthError::InvalidSetting("revision")),
        };
        subscription.validate()?;
        sources.sort_by(|a, b| a.account_id.cmp(&b.account_id));
        let selected: Vec<_> = sources
            .iter()
            .map(|item| Source {
                account_id: item.account_id.clone(),
                mailbox_source_id: item.mailbox_source_id.clone(),
            })
            .collect();
        self.with_proof_transaction(session, &proof, ip, |tx, _| {
            validate_sources(core, &selected)?;
            if sources
                .iter()
                .any(|source| source.verification_hint == Some(true))
                && !settings
                    .get()
                    .is_ok_and(|snapshot| snapshot.settings.notifications.show_preview)
            {
                return Err(AuthError::InvalidSetting("verificationHint"));
            }
            let old = self.push_record(&tx, &id, &key_version, Utc::now().timestamp_millis())?;
            let mut bindings = Vec::with_capacity(sources.len());
            for item in sources {
                let mode = VerificationMode::legacy(item.verification_hint.unwrap_or(false));
                let mut binding = PushSource {
                    account_id: item.account_id,
                    mailbox_source_id: item.mailbox_source_id,
                    verification_mode: mode,
                    verification_grant: mode,
                };
                if let Some(previous) = old
                    .as_ref()
                    .filter(|r| r.subscription == subscription)
                    .and_then(|r| {
                        r.grant.sources.iter().find(|s| {
                            s.account_id == binding.account_id
                                && s.mailbox_source_id == binding.mailbox_source_id
                        })
                    })
                {
                    if item.verification_hint.is_none() {
                        binding = previous.clone();
                    } else if previous.verification_grant == VerificationMode::Code {
                        // An older page cannot represent the code mode or its retained consent.
                        return Err(AuthError::RevisionConflict);
                    }
                }
                bindings.push(binding);
            }
            let grant = PushGrant {
                id,
                revision,
                session_hash: session.session_hash.clone(),
                origin: origin.into(),
                expires_at: expiration_time.unwrap_or(i64::MAX),
                sources: bindings,
            };
            let record = Record {
                purpose: PURPOSE.into(),
                grant,
                key_version,
                subscription,
            };
            let endpoint_hash = sha256_hex(&record.subscription.endpoint);
            let binding = self.register_push_record(&tx, session, record)?;
            let mut view = binding.view(&tx, true)?;
            self.commit_push_grants(tx, false)?;
            view["endpointHash"] = json!(endpoint_hash);
            Ok(view)
        })
    }

    pub(crate) fn test_web_push(
        &self,
        session: &ValidatedSession,
        origin: &str,
        ip: &str,
        target: &PushRef,
    ) -> Result<PushGrant, AuthError> {
        let proof = target
            .proof
            .as_ref()
            .ok_or(AuthError::InvalidSetting("proof"))?;
        self.with_proof_transaction(session, proof, ip, |tx, _| {
            let config =
                self.load_push_delivery(&tx, &target.id, target.revision, Some(session), None)?;
            if config.grant.origin != origin {
                return Err(AuthError::RevisionConflict);
            }
            audit(&tx, "web_push_test", &target.id)?;
            tx.commit().map_err(database_error)?;
            Ok(config.grant)
        })
    }

    pub(crate) fn revoke_web_push(
        &self,
        session: &ValidatedSession,
        target: &PushRef,
    ) -> Result<Value, AuthError> {
        self.delete_push_binding(Some(session), &target.id, target.revision)?;
        Ok(json!({}))
    }

    pub(crate) fn expire_web_push(&self, id: &str, revision: u32) -> Result<(), AuthError> {
        self.delete_push_binding(None, id, revision)
    }

    fn delete_push_binding(
        &self,
        session: Option<&ValidatedSession>,
        id: &str,
        revision: u32,
    ) -> Result<(), AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        if let Some(session) = session {
            session.require_current(&tx, Utc::now().timestamp())?;
        }
        let removed = tx
            .execute(
                "DELETE FROM web_push_subscriptions WHERE id=?1 AND revision=?2",
                params![id, revision],
            )
            .map_err(database_error)?;
        if removed == 0 {
            return if session.is_some() {
                Err(AuthError::RevisionConflict)
            } else {
                Ok(())
            };
        }
        let action = if session.is_some() {
            "web_push_revoked"
        } else {
            "web_push_expired"
        };
        audit(&tx, action, id)?;
        self.commit_push_grants(tx, false)
    }

    fn load_push_delivery(
        &self,
        conn: &Connection,
        id: &str,
        revision: u32,
        test_session: Option<&ValidatedSession>,
        source: Option<&Source>,
    ) -> Result<PushConfig, AuthError> {
        let identity = self
            .push_identity(conn)?
            .ok_or(AuthError::RevisionConflict)?;
        let now = Utc::now();
        let record = self
            .push_record(conn, id, &identity.version, now.timestamp_millis())?
            .ok_or(AuthError::RevisionConflict)?;
        let grant = record.grant;
        if grant.revision != revision {
            return Err(AuthError::RevisionConflict);
        }
        if let Some(session) = test_session {
            session.require_current(conn, now.timestamp())?;
            if session.session_hash != grant.session_hash {
                return Err(AuthError::RevisionConflict);
            }
        }
        if test_session.is_none() && source.is_none() {
            return Err(AuthError::RevisionConflict);
        }
        if source.is_some_and(|s| {
            !grant.sources.iter().any(|binding| {
                binding.account_id == s.account_id
                    && binding.mailbox_source_id == s.mailbox_source_id
            })
        }) {
            return Err(AuthError::RevisionConflict);
        }
        // Prefer the address the owner published. An installation without one
        // can only name the HTTPS entrance this browser registered from.
        let access = &self.settings().values.access;
        let contact = [&access.public_origin, &grant.origin]
            .into_iter()
            .find(|origin| origin.starts_with("https://"))
            .cloned();
        Ok(PushConfig {
            contact,
            grant,
            subscription: record.subscription,
            key: identity.key,
        })
    }

    pub(crate) fn with_push_delivery<T>(
        &self,
        id: &str,
        revision: u32,
        test_session: Option<&ValidatedSession>,
        source: Option<&Source>,
        authorize: impl FnOnce(PushConfig) -> T,
    ) -> Result<T, AuthError> {
        let conn = self.lock_conn()?;
        self.rejected_pushes.check(id, revision)?;
        Ok(authorize(self.load_push_delivery(
            &conn,
            id,
            revision,
            test_session,
            source,
        )?))
    }
}
