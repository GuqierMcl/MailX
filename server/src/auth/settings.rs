//! Instance-wide settings are available as soon as authentication opens.
//! The mailbox core and its per-workspace preferences have a separate lifetime.

use std::net::SocketAddr;
use std::sync::Arc;

use crate::access::{Access, Network, PendingAccess, browser_origin, host_matches};
use crate::state::AppState;
use chrono::Utc;
use http::HeaderMap;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::LocalProof;
use super::binding::{Binding, PendingBinding, callback_url, require_local, require_main_site};
use super::oidc::OidcAuthProvider;
use super::remote::RemoteMcp;
use super::secrets::InstanceCipher;
use super::{AuthError, AuthStore, ValidatedSession, database_error, record_audit_tx};
use zeroize::{ZeroizeOnDrop, Zeroizing};

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize, ZeroizeOnDrop)]
#[serde(transparent)]
pub(crate) struct Secret(String);

impl Secret {
    pub(super) fn new(raw: String) -> Self {
        Self(raw)
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum SecretEdit {
    Keep {},
    Clear {},
    Replace { value: Secret },
}

impl SecretEdit {
    pub(super) fn resolve(
        self,
        previous: Option<&Secret>,
        field: &'static str,
    ) -> Result<Option<Secret>, AuthError> {
        match self {
            Self::Keep {} => previous
                .cloned()
                .map(Some)
                .ok_or(AuthError::InvalidSetting(field)),
            Self::Clear {} => Ok(None),
            Self::Replace { value } => {
                if value.0.trim().is_empty()
                    || value.0.len() > 4096
                    || value.0.chars().any(char::is_control)
                {
                    return Err(AuthError::InvalidSetting(field));
                }
                Ok(Some(value))
            }
        }
    }
}

/// Serialized only into an encrypted blob, never into public settings JSON.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InstanceSecrets {
    pub oidc: Option<Secret>,
    pub introspection: Option<Secret>,
}

impl InstanceSecrets {
    fn seal(&self, cipher: &InstanceCipher) -> Result<Option<Vec<u8>>, AuthError> {
        if self.oidc.is_none() && self.introspection.is_none() {
            return Ok(None);
        }
        let bytes = Zeroizing::new(
            serde_json::to_vec(self)
                .map_err(|_| AuthError::Internal("Cannot encode instance secrets".into()))?,
        );
        cipher.seal(&bytes).map(Some)
    }

    fn open(cipher: &InstanceCipher, bytes: Option<&[u8]>) -> Result<Self, AuthError> {
        match bytes {
            Some(raw) => serde_json::from_slice(&cipher.open(raw)?)
                .map_err(|_| AuthError::Internal("Invalid instance secret data".into())),
            None => Ok(Self::default()),
        }
    }
}

pub(super) struct StoredSettings {
    revision: u32,
    values: Settings,
    oidc: Option<Binding>,
    encrypted: Option<Vec<u8>>,
}

/// Stored values are decoded strictly. An invalid record must not silently reset
/// the operator's choices (including which outbound requests are permitted).
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Settings {
    pub update_check_enabled: bool,
    pub access: Access,
    pub network: Network,
    pub remote_mcp: RemoteMcp,
}

#[derive(Clone)]
pub(crate) struct InstanceSettings {
    pub revision: u32,
    /// Only changes that affect active MCP grants invalidate transport sessions.
    pub mcp_revision: u32,
    pub values: Settings,
    pub oidc: Option<Binding>,
    pub provider: Option<Arc<OidcAuthProvider>>,
    pub secrets: InstanceSecrets,
    pub pending_oidc: Option<Arc<PendingBinding>>,
    pub pending: Option<Arc<PendingAccess>>,
}

pub(crate) enum Edit {
    VersionCheck(bool),
    Network(Network),
    RemoteMcp(RemoteMcp, Option<SecretEdit>),
    BeginAccess(Access),
    ConfirmAccess(Uuid),
    CancelAccess(Uuid),
    ConfirmOidc(Uuid),
    CancelOidc(Uuid),
    UnbindOidc(LocalProof),
}

impl InstanceSettings {
    pub(super) fn stored_revision(conn: &Connection) -> Result<u32, AuthError> {
        conn.query_row(
            "SELECT revision FROM instance_settings WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(database_error)
    }

    fn suspend_oidc(&mut self) {
        if let Some(binding) = &mut self.oidc {
            binding.verified = false;
        }
        self.provider = None;
        self.pending_oidc = None;
        if self.values.remote_mcp.external() {
            self.values.remote_mcp = RemoteMcp::Disabled {};
            self.secrets.introspection = None;
        }
    }

    fn persist(
        &mut self,
        tx: &rusqlite::Transaction<'_>,
        cipher: &InstanceCipher,
    ) -> Result<(), AuthError> {
        let encrypted = self.secrets.seal(cipher)?;
        let encoded = serde_json::to_string(&self.values)
            .map_err(|_| AuthError::Internal("Cannot encode instance settings".into()))?;
        self.revision = tx.query_row(
            "UPDATE instance_settings SET config_json = ?1, encrypted_secrets = ?2, revision = revision + 1
             WHERE id = 1 AND revision = ?3 RETURNING revision",
            params![encoded, encrypted, self.revision], |row| row.get(0),
        ).optional().map_err(database_error)?.ok_or(AuthError::RevisionConflict)?;
        Ok(())
    }

    pub(super) fn read_storage(conn: &Connection) -> Result<StoredSettings, AuthError> {
        let (revision, config, encrypted) = conn.query_row(
                "SELECT revision, config_json, encrypted_secrets FROM instance_settings WHERE id = 1", [],
                |row| Ok((row.get(0)?, row.get::<_, String>(1)?, row.get(2)?)),
            ).map_err(database_error)?;
        let mut values: Settings = serde_json::from_str(&config)
            .map_err(|_| AuthError::Internal("Invalid instance settings".into()))?;
        values.access.normalize("")?;
        values.network.normalize()?;
        let oidc = Binding::read(conn)?;
        values
            .remote_mcp
            .normalize(&values.access.public_origin, oidc.as_ref())?;
        Ok(StoredSettings {
            revision,
            values,
            oidc,
            encrypted,
        })
    }

    pub(super) fn read(conn: &Connection, cipher: &InstanceCipher) -> Result<Self, AuthError> {
        let stored = Self::read_storage(conn)?;
        let secrets = InstanceSecrets::open(cipher, stored.encrypted.as_deref())?;
        if stored.oidc.as_ref().is_some_and(|b| b.client_secret_set) != secrets.oidc.is_some() {
            return Err(AuthError::InvalidSetting("oidcBinding"));
        }
        if stored.values.remote_mcp.introspection_id().is_some() != secrets.introspection.is_some()
        {
            return Err(AuthError::InvalidSetting("introspectionSecret"));
        }
        let provider = stored
            .oidc
            .as_ref()
            .filter(|b| b.verified)
            .map(|binding| {
                let callback = callback_url(&stored.values.access)
                    .ok_or(AuthError::InvalidSetting("oidcOrigin"))?;
                OidcAuthProvider::new(binding.client.clone(), secrets.oidc.clone(), callback)
                    .map(Arc::new)
                    .map_err(AuthError::Internal)
            })
            .transpose()?;
        Ok(Self {
            revision: stored.revision,
            mcp_revision: stored.revision,
            values: stored.values,
            oidc: stored.oidc,
            provider,
            secrets,
            pending: None,
            pending_oidc: None,
        })
    }

    pub(crate) fn pending_access(&self) -> Option<&Arc<PendingAccess>> {
        self.pending.as_ref().filter(|p| p.active())
    }

    pub(crate) fn access_for(&self, headers: &HeaderMap) -> &Access {
        if let Some(pending) = self.pending_access()
            && (pending.matches_target(headers)
                || (!headers.contains_key(http::header::ORIGIN)
                    && host_matches(headers, &pending.confirmation_origin)))
        {
            return &pending.access;
        }
        &self.values.access
    }

    fn apply(
        &mut self,
        edit: Edit,
        session: &ValidatedSession,
        headers: &HeaderMap,
        peer: Option<SocketAddr>,
        body_origin: &str,
    ) -> Result<Option<&'static str>, AuthError> {
        let action = match edit {
            Edit::VersionCheck(enabled) => {
                if self.values.update_check_enabled == enabled {
                    return Ok(None);
                }
                self.values.update_check_enabled = enabled;
                "instance_settings_changed"
            }
            Edit::Network(mut network) => {
                network.normalize()?;
                if self.values.network == network {
                    return Ok(None);
                }
                self.values.network = network;
                "network_changed"
            }
            Edit::RemoteMcp(remote, secret) => {
                if !self.update_remote_mcp(remote, secret)? {
                    return Ok(None);
                }
                "remote_mcp_changed"
            }
            Edit::BeginAccess(mut access) => {
                if self.pending_access().is_some() {
                    return Err(AuthError::RevisionConflict);
                }
                access.normalize(body_origin)?;
                if self.values.access == access {
                    return Ok(None);
                }
                let origin = browser_origin(headers).ok_or(AuthError::CsrfInvalid)?;
                self.pending = Some(Arc::new(PendingAccess::new(access, origin)));
                "access_pending"
            }
            Edit::ConfirmAccess(id) | Edit::CancelAccess(id) => {
                let pending = self
                    .pending_access()
                    .filter(|p| p.id == id)
                    .ok_or(AuthError::RevisionConflict)?;
                let action = if matches!(edit, Edit::ConfirmAccess(_)) {
                    if !pending.can_confirm(headers, peer, session) {
                        return Err(AuthError::InvalidSetting("confirmationOrigin"));
                    }
                    self.values.access = pending.access.clone();
                    "access_confirmed"
                } else {
                    "access_cancelled"
                };
                self.pending = None;
                action
            }
            Edit::ConfirmOidc(id) => {
                require_main_site(&self.values.access, headers, peer)?;
                self.confirm_binding(id, session)?;
                "oidc_bound"
            }
            Edit::CancelOidc(_) | Edit::UnbindOidc(_) => {
                return Err(AuthError::InvalidSetting("request"));
            }
        };
        Ok(Some(action))
    }
}

impl AuthStore {
    pub(super) fn validate_settings_secrets(&self, conn: &Connection) -> Result<(), AuthError> {
        let bytes: Option<Vec<u8>> = conn
            .query_row(
                "SELECT encrypted_secrets FROM instance_settings WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .map_err(database_error)?;
        let secrets = InstanceSecrets::open(&self.settings_cipher, bytes.as_deref())?;
        let current = self.settings();
        if secrets.oidc != current.secrets.oidc
            || secrets.introspection != current.secrets.introspection
        {
            return Err(AuthError::Internal(
                "Instance secret storage changed".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn settings(&self) -> Arc<InstanceSettings> {
        Arc::clone(&self.settings.borrow())
    }

    // The CLI can share this database with a live server. Read after taking
    // the write lock so a concurrent settings edit is included in the reset.
    pub(super) fn reset_owner_settings(
        &self,
        tx: &rusqlite::Transaction<'_>,
    ) -> Result<InstanceSettings, AuthError> {
        let mut current = InstanceSettings::read(tx, &self.settings_cipher)?;
        current.suspend_oidc();
        tx.execute("UPDATE oidc_binding SET verified = 0 WHERE id = 1", [])
            .map_err(database_error)?;
        tx.execute("DELETE FROM oidc_tx_states", [])
            .map_err(database_error)?;
        current.persist(tx, &self.settings_cipher)?;
        let before = self.settings();
        current.mcp_revision = if before.values.remote_mcp != current.values.remote_mcp {
            current.revision
        } else {
            before.mcp_revision
        };
        Ok(current)
    }

    pub(super) fn init_owner_settings(
        &self,
        tx: &rusqlite::Transaction<'_>,
        options: &crate::instance::InitOwnerOptions,
        body_origin: &str,
    ) -> Result<InstanceSettings, AuthError> {
        let mut current = InstanceSettings::read(tx, &self.settings_cipher)?;
        let mut changed = false;

        if let Some(origin) = options.public_origin.as_deref() {
            current.values.access.public_origin = origin.trim().to_owned();
            changed = true;
        }
        if !options.trusted_proxies.is_empty() {
            for raw in &options.trusted_proxies {
                let parsed = crate::access::IpNet::parse(raw)
                    .map_err(|_| AuthError::InvalidSetting("trustedProxies"))?;
                current.values.access.trusted_proxies.push(parsed);
            }
            changed = true;
        }
        if changed {
            current.values.access.normalize(body_origin)?;
        }

        if let Some(oidc) = options.oidc.as_ref() {
            let callback = callback_url(&current.values.access)
                .ok_or(AuthError::InvalidSetting("oidcOrigin"))?;
            let scopes = oidc
                .scopes
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("openid profile email")
                .split_ascii_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let provider_name = oidc
                .provider_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("SSO")
                .to_owned();
            let client = super::binding::OidcClient {
                issuer: oidc.issuer.trim().to_owned(),
                client_id: oidc.client_id.trim().to_owned(),
                provider_name,
                scopes,
            };
            client.validate()?;
            let subject = oidc.subject.trim().to_owned();
            if subject.is_empty() || subject.len() > 512 || subject.chars().any(char::is_control) {
                return Err(AuthError::InvalidSetting("oidcBinding"));
            }
            let secret = match oidc.client_secret_file.as_deref() {
                Some(path) => {
                    let raw = crate::secret_store::read_trimmed_first_line(path)
                        .map_err(AuthError::Validation)?;
                    SecretEdit::Replace {
                        value: Secret::new(raw),
                    }
                    .resolve(None, "clientSecret")?
                }
                None => None,
            };
            let provider = OidcAuthProvider::new(client.clone(), secret.clone(), callback)
                .map_err(|_| AuthError::OidcUnavailable)?;
            let client_secret_set = secret.is_some();
            current.secrets.oidc = secret;
            current.oidc = Some(Binding {
                client,
                subject,
                verified: true,
                client_secret_set,
            });
            current.provider = Some(Arc::new(provider));
            Binding::persist(tx, current.oidc.as_ref())?;
            changed = true;
        }

        if changed {
            current.persist(tx, &self.settings_cipher)?;
            current.mcp_revision = current.revision;
        }
        Ok(current)
    }

    /// reset-owner is the only external settings writer allowed during service.
    pub(crate) fn refresh_after_reset(&self, state: &AppState) -> Result<(), AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(database_error)?;
        let before = self.settings();
        if InstanceSettings::stored_revision(&tx)? == before.revision {
            return Ok(());
        }
        let mut current = InstanceSettings::read(&tx, &self.settings_cipher)?;
        tx.commit().map_err(database_error)?;
        let mcp_changed = before.values.remote_mcp != current.values.remote_mcp;
        if !mcp_changed {
            current.mcp_revision = before.mcp_revision;
        }
        self.settings.send_replace(Arc::new(current));
        self.session_changes.send_replace(());
        if mcp_changed {
            state.mcp_sessions.disconnect_all(self);
            if let Some(runtime) = state.ready_runtime() {
                crate::mcp_http::emit_status(&runtime, false);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_test_binding(&self, issuer: &str) {
        let conn = self.lock_conn().unwrap();
        conn.execute("INSERT INTO oidc_binding(id, issuer, subject, client_id, provider_name, scopes) VALUES(1, ?1, 'owner', 'web', 'OIDC', 'openid')", [issuer]).unwrap();
        self.settings.send_replace(Arc::new(
            InstanceSettings::read(&conn, &self.settings_cipher).unwrap(),
        ));
    }

    #[cfg(test)]
    pub(crate) fn set_test_mcp(&self, origin: &str, dcr_hosts: Option<&[&str]>) {
        let conn = self.lock_conn().unwrap();
        let remote = serde_json::json!({"mode":"builtin", "dcrAllowedHosts":dcr_hosts});
        conn.execute("UPDATE instance_settings SET config_json = json_set(config_json, '$.access.publicOrigin', ?1, '$.remoteMcp', json(?2))", params![origin,remote.to_string()]).unwrap();
        self.settings.send_replace(Arc::new(
            InstanceSettings::read(&conn, &self.settings_cipher).unwrap(),
        ));
    }

    /// Publish after commit, while still serializing writers. A disconnected
    /// HTTP client cannot interrupt the transition between storage and use.
    pub(crate) fn update_settings(
        &self,
        state: &AppState,
        session: &ValidatedSession,
        headers: &HeaderMap,
        peer: Option<SocketAddr>,
        revision: u32,
        edit: Edit,
    ) -> Result<Arc<InstanceSettings>, AuthError> {
        if let Edit::UnbindOidc(proof) = edit {
            require_local(session)?;
            let ip = crate::api::extract_client_ip(headers, peer, &self.settings().values.access);
            return self.with_proof_transaction(session, &proof, &ip, |tx, now| {
                let mut current = self.for_revision(&tx, revision)?;
                if current.oidc.take().is_none() {
                    return Err(AuthError::InvalidSetting("oidcBinding"));
                }
                current.provider = None;
                current.secrets.oidc = None;
                self.commit_settings(tx, Some(state), current, "oidc_unbound", true, now)
            });
        }
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let now = Utc::now().timestamp();
        session.require_current(&tx, now)?;
        let mut current = self.for_revision(&tx, revision)?;
        if let Edit::CancelOidc(id) = edit {
            require_main_site(&current.values.access, headers, peer)?;
            current
                .binding_for(session)
                .filter(|p| p.id == id)
                .ok_or(AuthError::RevisionConflict)?;
            tx.execute(
                "DELETE FROM oidc_tx_states WHERE binding_id = ?1",
                [id.to_string()],
            )
            .map_err(database_error)?;
            tx.commit().map_err(database_error)?;
            current.pending_oidc = None;
            let current = Arc::new(current);
            self.settings.send_replace(Arc::clone(&current));
            return Ok(current);
        }
        let binding_changed = matches!(edit, Edit::ConfirmOidc(_));
        let Some(action) =
            current.apply(edit, session, headers, peer, &state.config.body_origin)?
        else {
            return Ok(self.settings());
        };
        self.commit_settings(tx, Some(state), current, action, binding_changed, now)
    }

    /// Only the offline CLI holding the instance lock can reset the entrypoint.
    pub(crate) fn recover_access(
        &self,
        origin: String,
        body_origin: &str,
    ) -> Result<(), AuthError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        let mut current = self.settings().as_ref().clone();
        current.values.access = Access {
            public_origin: origin,
            additional_origins: Vec::new(),
            trusted_proxies: Vec::new(),
        };
        current.values.access.normalize(body_origin)?;
        current.values.remote_mcp = RemoteMcp::Disabled {};
        current.secrets.introspection = None;
        self.commit_settings(
            tx,
            None,
            current,
            "cli_recover_access",
            false,
            Utc::now().timestamp(),
        )?;
        Ok(())
    }

    fn for_revision(
        &self,
        conn: &Connection,
        revision: u32,
    ) -> Result<InstanceSettings, AuthError> {
        let before = self.settings();
        if before.revision != revision || InstanceSettings::stored_revision(conn)? != revision {
            return Err(AuthError::RevisionConflict);
        }
        Ok(before.as_ref().clone())
    }

    fn commit_settings(
        &self,
        tx: rusqlite::Transaction<'_>,
        state: Option<&AppState>,
        mut current: InstanceSettings,
        action: &str,
        binding_changed: bool,
        now: i64,
    ) -> Result<Arc<InstanceSettings>, AuthError> {
        let before = self.settings();
        // Offline recovery invalidates all pending authorizations even if the
        // operator is repairing a proxy configuration at the same address.
        let resource_changed = state.is_none()
            || before.values.access.public_origin != current.values.access.public_origin;
        if resource_changed {
            current.suspend_oidc();
        }
        if current.values.access.public_origin.is_empty()
            || (binding_changed && current.values.remote_mcp.external())
        {
            current.values.remote_mcp = RemoteMcp::Disabled {};
            current.secrets.introspection = None;
        }
        let mode_changed = before.values.remote_mcp.mode() != current.values.remote_mcp.mode();
        if resource_changed || (mode_changed && before.values.remote_mcp.builtin()) {
            Self::revoke_resource(&tx, now)?;
        }
        if before.values.remote_mcp.dcr_hosts() != current.values.remote_mcp.dcr_hosts() {
            super::mcp_oauth::retire_dcr_clients(
                &tx,
                current.values.remote_mcp.dcr_hosts().unwrap_or_default(),
                now,
            )?;
        }
        let mcp_changed = resource_changed
            || before.values.access.trusted_proxies != current.values.access.trusted_proxies
            || before.values.remote_mcp != current.values.remote_mcp
            || before.secrets.introspection != current.secrets.introspection;
        let revoked = if resource_changed || binding_changed {
            Binding::persist(&tx, current.oidc.as_ref())?
        } else {
            Default::default()
        };
        if current.pending_oidc.take().is_some() {
            tx.execute(
                "DELETE FROM oidc_tx_states WHERE binding_id IS NOT NULL",
                [],
            )
            .map_err(database_error)?;
        }
        current.persist(&tx, &self.settings_cipher)?;
        if mcp_changed {
            current.mcp_revision = current.revision;
        }
        record_audit_tx(&tx, action, "{}")?;
        tx.commit().map_err(database_error)?;
        let current = Arc::new(current);
        let Some(state) = state else {
            return Ok(current);
        };
        if before.values.network != current.values.network {
            current.values.network.apply();
        }
        state
            .updater
            .set_enabled(current.values.update_check_enabled);
        self.settings.send_replace(Arc::clone(&current));
        let access_changed = before.values.access != current.values.access;
        if !revoked.is_empty() || access_changed {
            if let Some(runtime) = state.ready_runtime() {
                runtime
                    .body_store
                    .revoke_sessions(|hash| access_changed || revoked.contains(hash));
            }
            self.session_changes.send_replace(());
        }
        if mcp_changed {
            state.mcp_sessions.disconnect_all(self);
            if let Some(runtime) = state.ready_runtime() {
                crate::mcp_http::emit_status(&runtime, current.values.remote_mcp.enabled());
            }
        }
        Ok(current)
    }

    fn revoke_resource(tx: &rusqlite::Transaction<'_>, now: i64) -> Result<(), AuthError> {
        tx.execute("DELETE FROM mcp_oauth_codes", [])
            .map_err(database_error)?;
        tx.execute(
            "UPDATE mcp_oauth_access_tokens SET revoked_at = ?1 WHERE revoked_at IS NULL",
            [now],
        )
        .map_err(database_error)?;
        tx.execute(
            "UPDATE mcp_oauth_refresh_tokens SET revoked_at = ?1 WHERE revoked_at IS NULL",
            [now],
        )
        .map_err(database_error)?;
        Ok(())
    }
}
