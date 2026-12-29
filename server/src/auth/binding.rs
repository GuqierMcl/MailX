//! A binding belongs to a local browser session. Only the confirmed identity
//! and its client configuration are persisted. Login never mutates a binding.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use http::HeaderMap;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use uuid::Uuid;

use super::oidc::{Authorization, OidcAuthProvider, validated_url};
use super::settings::{InstanceSettings, SecretEdit};
use super::{
    AuthError, AuthStore, LOCAL_PROVIDER, OIDC_TX_TTL_SECS, ValidatedSession, database_error,
    sha256_hex,
};
use crate::access::{Access, browser_origin};

pub(crate) fn callback_url(access: &Access) -> Option<String> {
    let origin = &access.public_origin;
    validated_url(origin).ok()?;
    Some(format!("{origin}/api/v1/auth/oidc/callback"))
}

pub(crate) fn require_local(session: &ValidatedSession) -> Result<(), AuthError> {
    if session.login_method != LOCAL_PROVIDER {
        return Err(AuthError::InvalidSetting("oidcLocal"));
    }
    Ok(())
}

pub(crate) fn require_main_site(
    access: &Access,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
) -> Result<String, AuthError> {
    if browser_origin(headers).as_deref() != Some(access.public_origin.as_str())
        || !access.matches_site(headers, peer, &access.public_origin)
    {
        return Err(AuthError::InvalidSetting("oidcOrigin"));
    }
    callback_url(access).ok_or(AuthError::InvalidSetting("oidcOrigin"))
}

#[derive(Clone)]
pub(crate) struct OidcClient {
    pub issuer: String,
    pub client_id: String,
    pub provider_name: String,
    pub scopes: String,
}

impl OidcClient {
    fn validate(&self) -> Result<(), AuthError> {
        let invalid = AuthError::InvalidSetting;
        if validated_url(&self.issuer).is_err() || self.issuer.contains('?') {
            return Err(invalid("issuer"));
        }
        if self.client_id.is_empty()
            || self.client_id.len() > 512
            || self.client_id.chars().any(char::is_control)
        {
            return Err(invalid("clientId"));
        }
        if self.provider_name.is_empty()
            || self.provider_name.chars().count() > 80
            || self.provider_name.chars().any(char::is_control)
        {
            return Err(invalid("providerName"));
        }
        if self.scopes.len() > 512
            || !self.scopes.split(' ').any(|s| s == "openid")
            || !self
                .scopes
                .bytes()
                .all(|b| (b' '..=b'~').contains(&b) && !matches!(b, b'"' | b'\\'))
        {
            return Err(invalid("scopes"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CandidateInput {
    issuer: String,
    client_id: String,
    provider_name: String,
    scopes: String,
    client_secret: SecretEdit,
}

impl CandidateInput {
    pub(crate) fn prepare(
        self,
        snapshot: &InstanceSettings,
        callback: String,
    ) -> Result<OidcAuthProvider, AuthError> {
        let client = OidcClient {
            issuer: self.issuer.trim().into(),
            client_id: self.client_id.trim().into(),
            provider_name: self.provider_name.trim().into(),
            scopes: self
                .scopes
                .split_ascii_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        };
        client.validate()?;
        let previous = snapshot.secrets.oidc.as_ref().filter(|_| {
            snapshot.oidc.as_ref().is_some_and(|old| {
                old.client.issuer == client.issuer && old.client.client_id == client.client_id
            })
        });
        let secret = self.client_secret.resolve(previous, "clientSecret")?;
        OidcAuthProvider::new(client, secret, callback).map_err(|_| AuthError::OidcUnavailable)
    }
}

#[derive(Clone)]
pub(crate) struct Binding {
    pub client: OidcClient,
    pub subject: String,
    pub verified: bool,
    pub client_secret_set: bool,
}

impl Binding {
    pub(super) fn read(conn: &Connection) -> Result<Option<Self>, AuthError> {
        let record = conn.query_row(
            "SELECT issuer, client_id, provider_name, scopes, subject, verified, client_secret_set FROM oidc_binding WHERE id = 1", [],
            |row| Ok(Self {
                client: OidcClient { issuer: row.get(0)?, client_id: row.get(1)?, provider_name: row.get(2)?, scopes: row.get(3)? },
                subject: row.get(4)?, verified: row.get(5)?, client_secret_set: row.get(6)?,
            })
        ).optional().map_err(database_error)?;
        if let Some(binding) = &record {
            binding.client.validate()?;
            if binding.subject.trim().is_empty() {
                return Err(AuthError::InvalidSetting("oidcBinding"));
            }
        }
        Ok(record)
    }

    pub(super) fn persist(
        tx: &Transaction<'_>,
        binding: Option<&Self>,
    ) -> Result<HashSet<String>, AuthError> {
        super::history::record_end(
            tx,
            chrono::Utc::now().timestamp(),
            super::history::End::Oidc,
            "binding",
        )?;
        tx.execute("DELETE FROM oidc_binding", [])
            .map_err(database_error)?;
        if let Some(binding) = binding {
            let client = &binding.client;
            tx.execute(
                "INSERT INTO oidc_binding (id, issuer, subject, client_id, provider_name, scopes, verified, client_secret_set)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![client.issuer, binding.subject, client.client_id, client.provider_name, client.scopes, binding.verified, binding.client_secret_set],
            ).map_err(database_error)?;
        }
        tx.execute("DELETE FROM oidc_tx_states", [])
            .map_err(database_error)?;
        tx.prepare("DELETE FROM sessions WHERE login_method = 'oidc' RETURNING session_hash")
            .map_err(database_error)?
            .query_map([], |row| row.get(0))
            .map_err(database_error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(database_error)
    }
}

pub(crate) struct PendingBinding {
    pub id: Uuid,
    pub provider: Arc<OidcAuthProvider>,
    session_hash: String,
    expires: Instant,
    pub subject: OnceLock<String>,
}

impl PendingBinding {
    pub(crate) fn remaining_ms(&self) -> u64 {
        self.expires
            .saturating_duration_since(Instant::now())
            .as_millis() as u64
    }

    pub(crate) fn belongs_to(&self, session: &ValidatedSession) -> bool {
        self.remaining_ms() > 0
            && session.login_method == LOCAL_PROVIDER
            && session.session_hash == self.session_hash
    }
}

impl InstanceSettings {
    pub(crate) fn binding_for(&self, session: &ValidatedSession) -> Option<&PendingBinding> {
        self.pending_oidc
            .as_deref()
            .filter(|p| p.belongs_to(session))
    }

    pub(super) fn confirm_binding(
        &mut self,
        id: Uuid,
        session: &ValidatedSession,
    ) -> Result<(), AuthError> {
        let candidate = self
            .binding_for(session)
            .filter(|p| p.id == id)
            .ok_or(AuthError::RevisionConflict)?;
        let subject = candidate
            .subject
            .get()
            .cloned()
            .ok_or(AuthError::InvalidSetting("oidcBinding"))?;
        let provider = Arc::clone(&candidate.provider);
        self.oidc = Some(Binding {
            client: provider.client.clone(),
            subject,
            verified: true,
            client_secret_set: provider.has_client_secret(),
        });
        self.secrets.oidc = provider.client_secret.clone();
        self.provider = Some(provider);
        Ok(())
    }
}

/// The absence of a binding ID denotes a sign-in transaction. A binding has a
/// separate, process-local client and can never turn into a login on restart.
pub(crate) enum Purpose {
    Login(String),
    Bind {
        session: ValidatedSession,
        provider: Arc<OidcAuthProvider>,
    },
}

impl AuthStore {
    pub(crate) fn save_authorization(
        &self,
        revision: u32,
        request: &Authorization,
        purpose: Purpose,
    ) -> Result<Option<Uuid>, AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(database_error)?;
        let current = self.settings();
        if current.revision != revision || InstanceSettings::stored_revision(&tx)? != revision {
            return Err(AuthError::RevisionConflict);
        }
        let now = Utc::now().timestamp();
        let (return_to, pending) = match purpose {
            Purpose::Login(path) => (path, None),
            Purpose::Bind { session, provider } => {
                require_local(&session)?;
                session.require_current(&tx, now)?;
                let pending = PendingBinding {
                    id: Uuid::new_v4(),
                    provider,
                    session_hash: session.session_hash,
                    expires: Instant::now() + Duration::from_secs(OIDC_TX_TTL_SECS as u64),
                    subject: OnceLock::new(),
                };
                tx.execute(
                    "DELETE FROM oidc_tx_states WHERE binding_id IS NOT NULL",
                    [],
                )
                .map_err(database_error)?;
                ("/".to_owned(), Some(pending))
            }
        };
        let id = pending.as_ref().map(|p| p.id);
        tx.execute("DELETE FROM oidc_tx_states WHERE expires_at <= ?1", [now])
            .map_err(database_error)?;
        tx.execute(
            "DELETE FROM oidc_tx_states WHERE consumed_at IS NOT NULL",
            [],
        )
        .map_err(database_error)?;
        tx.execute(
            "INSERT INTO oidc_tx_states (state_hash, nonce, code_verifier, return_to, browser_hash, expires_at, created_at, binding_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![sha256_hex(&request.state), request.nonce, request.code_verifier, return_to, sha256_hex(&request.browser_token), now + OIDC_TX_TTL_SECS, now, id.map(|v| v.to_string())]
        ).map_err(database_error)?;
        tx.commit().map_err(database_error)?;
        if let Some(pending) = pending {
            let mut next = current.as_ref().clone();
            next.pending_oidc = Some(Arc::new(pending));
            self.settings.send_replace(Arc::new(next));
        }
        Ok(id)
    }

    pub(crate) fn discard_binding(&self, id: Uuid) -> Result<(), AuthError> {
        let conn = self.lock_conn()?;
        let current = self.settings();
        if current
            .pending_oidc
            .as_ref()
            .is_some_and(|pending| pending.id == id)
        {
            conn.execute(
                "DELETE FROM oidc_tx_states WHERE binding_id = ?1",
                [id.to_string()],
            )
            .map_err(database_error)?;
            let mut next = current.as_ref().clone();
            next.pending_oidc = None;
            self.settings.send_replace(Arc::new(next));
        }
        Ok(())
    }

    pub(crate) fn verify_binding(
        &self,
        session: &ValidatedSession,
        id: Uuid,
        subject: String,
    ) -> Result<(), AuthError> {
        let conn = self.lock_conn()?;
        session.require_current(&conn, Utc::now().timestamp())?;
        self.settings()
            .binding_for(session)
            .filter(|p| p.id == id)
            .ok_or(AuthError::RevisionConflict)?
            .subject
            .set(subject)
            .map_err(|_| AuthError::RevisionConflict)
    }
}
