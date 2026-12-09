//! SQLite persistence for E2EE sync metadata tables and Layer 1 entity collection/apply.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Storage, encode, proxy_endpoint};
use crate::accounts::backend::MailBackend;
use crate::accounts::model::{AuthRecord, ProxySecret, TrustEndpoint};
use crate::accounts::types::{
    ConnectionConfig, EwsConnectionConfig, LeaveOnServerPolicy, MailConnection, Pop3Connection,
    ProxyKind, RouteConfig, TlsMode,
};
use crate::auth::GrantBinding;
use crate::e2ee_sync::hlc::HlcTimestamp;
use crate::e2ee_sync::model::{StoredSyncConfig, SyncRecordEnvelope};
use crate::error::{AppError, ErrorCode};
use crate::settings::SyncWindow;

#[derive(Clone, Debug)]
pub(crate) struct E2eeSyncStateRow {
    pub device_id: String,
    pub vault_id: Option<String>,
    pub config: StoredSyncConfig,
    pub last_hlc: String,
    pub last_synced_hlc: Option<String>,
    pub last_remote_etag: Option<String>,
    pub last_remote_updated_at: Option<String>,
    pub last_sync_at: Option<String>,
    pub last_error_code: Option<String>,
    pub skipped_attachments_count: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct E2eeSyncRecordRow {
    pub record_key: String,
    pub kind: String,
    pub record_id: String,
    pub hlc: String,
    pub deleted: bool,
    pub deleted_at_ms: Option<u64>,
    pub dirty: bool,
    pub payload_hash: Option<String>,
}

// --- Serialized Layer 1 Entity Payloads (decrypted inside AEAD records) ---

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedAccountPayload {
    pub id: String,
    pub display_name: String,
    pub color: Option<String>,
    pub sender_name: Option<String>,
    pub use_provider_icon: bool,
    pub sync_window: Option<SyncWindow>,
    pub email_address: String,
    pub provider_id: Option<String>,
    pub reply_to: Option<String>,
    pub bcc: Vec<String>,
    pub connection: MailConnection,
    /// `true` if IMAP and SMTP share one auth profile.
    pub shared_password: bool,
    /// Present only for OAuth accounts (metadata only; tokens are NEVER synced).
    pub oauth_binding: Option<GrantBinding>,
    pub route: RouteConfig,
    /// True if the source device had plaintext (`none` / `http://`) or a pinned certificate.
    pub has_dangerous_connection: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedIdentityPayload {
    pub id: String,
    pub account_id: String,
    pub address: String,
    pub sender_name: Option<String>,
    pub reply_to: Option<String>,
    pub bcc: Vec<String>,
    pub is_wildcard: bool,
    pub hidden: bool,
    pub is_default: bool,
    pub smtp: Option<ConnectionConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedIdentityDismissalPayload {
    pub account_id: String,
    pub address: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedSignatureImage {
    pub id: String,
    pub file_name: String,
    pub media_type: String,
    pub size: u64,
    pub blob_hash: String,
    pub content_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedSignaturePayload {
    pub id: String,
    pub name: String,
    pub body_html: String,
    pub body_text: String,
    pub sort_order: i64,
    pub is_default: bool,
    pub editor_mode: String,
    pub images: Vec<SyncedSignatureImage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedSignatureBindingPayload {
    /// `"account"` or `"identity"`.
    pub scope: String,
    pub target_id: String,
    pub mode: String,
    pub signature_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedTemplateFile {
    pub id: String,
    pub file_name: String,
    pub media_type: String,
    pub size: u64,
    pub blob_hash: String,
    pub inline: bool,
    pub content_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedTemplatePayload {
    pub id: String,
    pub name: String,
    pub subject: String,
    pub body_html: String,
    pub body_text: String,
    pub sort_order: i64,
    pub files: Vec<SyncedTemplateFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedTemplateBindingPayload {
    /// `"default"`, `"account"`, or `"identity"`.
    pub scope: String,
    pub target_id: Option<String>,
    pub kind: String,
    pub mode: String,
    pub template_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedMailTagPayload {
    pub id: String,
    pub name: String,
    pub color: String,
    pub sort_order: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedSenderRulePayload {
    pub address: String,
    pub is_priority: bool,
    pub is_blocked: bool,
}

fn tls_to_db(tls: TlsMode) -> &'static str {
    match tls {
        TlsMode::Implicit => "implicit",
        TlsMode::StartTls => "startTls",
        TlsMode::Plaintext => "none",
    }
}

fn proxy_kind_to_db(kind: ProxyKind) -> &'static str {
    match kind {
        ProxyKind::Socks5 => "socks5",
        ProxyKind::HttpConnect => "httpConnect",
    }
}

fn connection_is_dangerous(conn: &MailConnection) -> bool {
    match conn {
        MailConnection::ImapSmtp { imap, smtp } => {
            imap.tls == TlsMode::Plaintext
                || smtp.tls == TlsMode::Plaintext
                || imap.trusted_certificate.is_some()
                || smtp.trusted_certificate.is_some()
        }
        MailConnection::Ews { ews, .. } => {
            ews.url.trim().to_ascii_lowercase().starts_with("http://")
                || ews.trusted_certificate.is_some()
        }
        MailConnection::Pop3 { pop3, smtp, .. } => {
            pop3.tls == TlsMode::Plaintext
                || pop3.trusted_certificate.is_some()
                || smtp
                    .as_ref()
                    .is_some_and(|s| s.tls == TlsMode::Plaintext || s.trusted_certificate.is_some())
        }
        MailConnection::Local { .. } => false,
    }
}

fn strip_connection_pins(conn: &MailConnection) -> MailConnection {
    match conn.clone() {
        MailConnection::ImapSmtp { mut imap, mut smtp } => {
            imap.trusted_certificate = None;
            smtp.trusted_certificate = None;
            MailConnection::ImapSmtp { imap, smtp }
        }
        MailConnection::Ews { backend, mut ews } => {
            ews.trusted_certificate = None;
            MailConnection::Ews { backend, ews }
        }
        MailConnection::Pop3 {
            backend,
            mut pop3,
            mut smtp,
        } => {
            pop3.trusted_certificate = None;
            if let Some(s) = smtp.as_mut() {
                s.trusted_certificate = None;
            }
            MailConnection::Pop3 {
                backend,
                pop3,
                smtp,
            }
        }
        other => other,
    }
}

/// Returns `(email_lower, backend, receive_host_lower)` for duplicate-account detection.
pub(crate) fn account_dedup_key(payload: &SyncedAccountPayload) -> (String, MailBackend, String) {
    let host = match &payload.connection {
        MailConnection::ImapSmtp { imap, .. } => imap.host.trim().to_ascii_lowercase(),
        MailConnection::Ews { ews, .. } => ews.url.trim().to_ascii_lowercase(),
        MailConnection::Pop3 { pop3, .. } => pop3.host.trim().to_ascii_lowercase(),
        MailConnection::Local { .. } => String::new(),
    };
    (
        payload.email_address.trim().to_ascii_lowercase(),
        payload.connection.backend(),
        host,
    )
}

pub(crate) type ExportedAccountTuple = (SyncedAccountPayload, Vec<AuthRecord>, Option<ProxySecret>);
pub(crate) type AccountSecretRefs = (Option<String>, Option<String>, Option<String>);

impl Storage {
    /// Read-only lookup of `e2ee_sync_state`. Never writes to SQLite when sync
    /// has not been configured on this database.
    pub(crate) fn load_e2ee_sync_state(&self) -> Result<Option<E2eeSyncStateRow>, AppError> {
        let existing: Option<E2eeSyncStateRow> = self
            .db
            .query_row(
                "SELECT device_id, vault_id, config_json, last_hlc, last_synced_hlc,
                        last_remote_etag, last_remote_updated_at, last_sync_at,
                        last_error_code, skipped_attachments_count
                 FROM e2ee_sync_state WHERE singleton = 1",
                [],
                |row| {
                    let config_json: String = row.get(2)?;
                    let config = serde_json::from_str(&config_json).unwrap_or_default();
                    Ok(E2eeSyncStateRow {
                        device_id: row.get(0)?,
                        vault_id: row.get(1)?,
                        config,
                        last_hlc: row.get(3)?,
                        last_synced_hlc: row.get(4)?,
                        last_remote_etag: row.get(5)?,
                        last_remote_updated_at: row.get(6)?,
                        last_sync_at: row.get(7)?,
                        last_error_code: row.get(8)?,
                        skipped_attachments_count: row.get(9)?,
                    })
                },
            )
            .optional()?;
        Ok(existing)
    }

    pub(crate) fn ensure_e2ee_sync_state(&self) -> Result<E2eeSyncStateRow, AppError> {
        if let Some(row) = self.load_e2ee_sync_state()? {
            return Ok(row);
        }
        let short = Uuid::new_v4().simple().to_string();
        let device_id = format!("dev_{}", &short[..8]);
        let row = E2eeSyncStateRow {
            device_id,
            vault_id: None,
            config: StoredSyncConfig::default(),
            last_hlc: HlcTimestamp::zero().encode(),
            last_synced_hlc: None,
            last_remote_etag: None,
            last_remote_updated_at: None,
            last_sync_at: None,
            last_error_code: None,
            skipped_attachments_count: 0,
        };
        self.save_e2ee_sync_state(&row)?;
        Ok(row)
    }

    pub(crate) fn save_e2ee_sync_state(&self, row: &E2eeSyncStateRow) -> Result<(), AppError> {
        let config_json = encode(&row.config)?;
        self.db.execute(
            "INSERT INTO e2ee_sync_state(
                 singleton, device_id, vault_id, config_json, last_hlc, last_synced_hlc,
                 last_remote_etag, last_remote_updated_at, last_sync_at, last_error_code,
                 skipped_attachments_count
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(singleton) DO UPDATE SET
                 device_id = excluded.device_id,
                 vault_id = excluded.vault_id,
                 config_json = excluded.config_json,
                 last_hlc = excluded.last_hlc,
                 last_synced_hlc = excluded.last_synced_hlc,
                 last_remote_etag = excluded.last_remote_etag,
                 last_remote_updated_at = excluded.last_remote_updated_at,
                 last_sync_at = excluded.last_sync_at,
                 last_error_code = excluded.last_error_code,
                 skipped_attachments_count = excluded.skipped_attachments_count",
            params![
                row.device_id,
                row.vault_id,
                config_json,
                row.last_hlc,
                row.last_synced_hlc,
                row.last_remote_etag,
                row.last_remote_updated_at,
                row.last_sync_at,
                row.last_error_code,
                row.skipped_attachments_count,
            ],
        )?;
        Ok(())
    }

    pub(crate) fn list_e2ee_sync_records(&self) -> Result<Vec<E2eeSyncRecordRow>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT record_key, kind, record_id, hlc, deleted, deleted_at_ms, dirty, payload_hash
             FROM e2ee_sync_records ORDER BY record_key",
        )?;
        let rows = stmt
            .query_map([], |row| {
                let deleted_at: Option<i64> = row.get(5)?;
                Ok(E2eeSyncRecordRow {
                    record_key: row.get(0)?,
                    kind: row.get(1)?,
                    record_id: row.get(2)?,
                    hlc: row.get(3)?,
                    deleted: row.get::<_, i64>(4)? != 0,
                    deleted_at_ms: deleted_at.and_then(|v| u64::try_from(v).ok()),
                    dirty: row.get::<_, i64>(6)? != 0,
                    payload_hash: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub(crate) fn upsert_e2ee_sync_record(&self, row: &E2eeSyncRecordRow) -> Result<(), AppError> {
        self.db.execute(
            "INSERT INTO e2ee_sync_records(
                 record_key, kind, record_id, hlc, deleted, deleted_at_ms, dirty, payload_hash
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(record_key) DO UPDATE SET
                 kind = excluded.kind,
                 record_id = excluded.record_id,
                 hlc = excluded.hlc,
                 deleted = excluded.deleted,
                 deleted_at_ms = excluded.deleted_at_ms,
                 dirty = excluded.dirty,
                 payload_hash = excluded.payload_hash",
            params![
                row.record_key,
                row.kind,
                row.record_id,
                row.hlc,
                i64::from(row.deleted),
                row.deleted_at_ms.and_then(|v| i64::try_from(v).ok()),
                i64::from(row.dirty),
                row.payload_hash,
            ],
        )?;
        Ok(())
    }

    pub(crate) fn mark_e2ee_record_dirty(
        &self,
        kind: &str,
        record_id: &str,
        deleted: bool,
        now_ms: u64,
    ) -> Result<String, AppError> {
        let mut state = self.ensure_e2ee_sync_state()?;
        let last = HlcTimestamp::parse(&state.last_hlc).unwrap_or_else(HlcTimestamp::zero);
        let next = HlcTimestamp::tick(&last, now_ms, &state.device_id);
        let hlc = next.encode();
        state.last_hlc = hlc.clone();
        self.save_e2ee_sync_state(&state)?;

        let record_key = format!("{kind}:{record_id}");
        self.upsert_e2ee_sync_record(&E2eeSyncRecordRow {
            record_key,
            kind: kind.to_owned(),
            record_id: record_id.to_owned(),
            hlc: hlc.clone(),
            deleted,
            deleted_at_ms: deleted.then_some(now_ms),
            dirty: true,
            payload_hash: None,
        })?;
        Ok(hlc)
    }

    pub(crate) fn delete_e2ee_sync_record(&self, record_key: &str) -> Result<(), AppError> {
        self.db.execute(
            "DELETE FROM e2ee_sync_records WHERE record_key = ?1",
            [record_key],
        )?;
        Ok(())
    }

    pub(crate) fn clear_e2ee_record_dirty(&self, record_key: &str) -> Result<(), AppError> {
        self.db.execute(
            "UPDATE e2ee_sync_records SET dirty = 0 WHERE record_key = ?1",
            [record_key],
        )?;
        Ok(())
    }

    pub(crate) fn count_e2ee_dirty_records(&self) -> Result<u32, AppError> {
        let count: u32 = self.db.query_row(
            "SELECT COUNT(*) FROM e2ee_sync_records WHERE dirty = 1",
            [],
            |r| r.get(0),
        )?;
        Ok(count)
    }

    pub(crate) fn list_e2ee_passthrough(
        &self,
    ) -> Result<BTreeMap<String, SyncRecordEnvelope>, AppError> {
        let mut stmt = self
            .db
            .prepare("SELECT record_key, envelope_json FROM e2ee_sync_passthrough")?;
        let mut map = BTreeMap::new();
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (key, json) = row?;
            if let Ok(env) = serde_json::from_str::<SyncRecordEnvelope>(&json) {
                map.insert(key, env);
            }
        }
        Ok(map)
    }

    pub(crate) fn replace_e2ee_passthrough(
        &self,
        items: &[(String, SyncRecordEnvelope)],
    ) -> Result<(), AppError> {
        self.db.execute("DELETE FROM e2ee_sync_passthrough", [])?;
        for (key, env) in items {
            let json = encode(env)?;
            self.db.execute(
                "INSERT INTO e2ee_sync_passthrough(record_key, hlc, envelope_json)
                 VALUES (?1, ?2, ?3)",
                params![key, env.hlc, json],
            )?;
        }
        Ok(())
    }

    pub(crate) fn upsert_e2ee_pending(
        &self,
        record_key: &str,
        kind: &str,
        hlc: &str,
        envelope: &SyncRecordEnvelope,
    ) -> Result<(), AppError> {
        let json = encode(envelope)?;
        self.db.execute(
            "INSERT INTO e2ee_sync_pending(record_key, kind, hlc, envelope_json)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(record_key) DO UPDATE SET
                 kind = excluded.kind,
                 hlc = excluded.hlc,
                 envelope_json = excluded.envelope_json",
            params![record_key, kind, hlc, json],
        )?;
        Ok(())
    }

    pub(crate) fn delete_e2ee_pending(&self, record_key: &str) -> Result<(), AppError> {
        self.db.execute(
            "DELETE FROM e2ee_sync_pending WHERE record_key = ?1",
            [record_key],
        )?;
        Ok(())
    }

    pub(crate) fn is_e2ee_blob_remote_present(&self, blob_id: &str) -> Result<bool, AppError> {
        let present: Option<i64> = self
            .db
            .query_row(
                "SELECT remote_present FROM e2ee_sync_blob_cache WHERE blob_id = ?1",
                [blob_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(present == Some(1))
    }

    pub(crate) fn mark_e2ee_blob_remote_present(
        &self,
        blob_id: &str,
        sha256: &str,
    ) -> Result<(), AppError> {
        self.db.execute(
            "INSERT INTO e2ee_sync_blob_cache(blob_id, plain_sha256, remote_present)
             VALUES (?1, ?2, 1)
             ON CONFLICT(blob_id) DO UPDATE SET
                 plain_sha256 = excluded.plain_sha256,
                 remote_present = 1",
            params![blob_id, sha256],
        )?;
        Ok(())
    }

    // --- Layer 1 Entity Export Helpers ---

    pub(crate) fn export_synced_accounts(&self) -> Result<Vec<ExportedAccountTuple>, AppError> {
        let mut out = Vec::new();
        for id in self.account_ids()? {
            let backend = self.account_backend(&id)?.backend;
            if backend == MailBackend::Local {
                continue;
            }
            let snap = self.load(&id)?;
            let (reply_to, bcc_json): (Option<String>, String) = self.db.query_row(
                "SELECT reply_to, bcc FROM accounts WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let bcc: Vec<String> = serde_json::from_str(&bcc_json).unwrap_or_default();
            let oauth_binding = snap.profiles.iter().find_map(|p| p.oauth.clone());
            let shared_password = match &snap.account.authentication {
                crate::accounts::types::AccountAuthenticationSummary::Password(p) => {
                    p.mode == crate::accounts::types::AuthenticationMode::Shared
                }
                _ => false,
            };
            let has_dangerous_connection = connection_is_dangerous(&snap.account.connection);
            let payload = SyncedAccountPayload {
                id: snap.account.id.clone(),
                display_name: snap.account.display_name.clone(),
                color: snap.account.color.clone(),
                sender_name: snap.account.sender_name.clone(),
                use_provider_icon: snap.account.use_provider_icon,
                sync_window: snap.account.sync_window,
                email_address: snap.account.email_address.clone(),
                provider_id: snap.account.provider_id.clone(),
                reply_to,
                bcc,
                connection: strip_connection_pins(&snap.account.connection),
                shared_password,
                oauth_binding,
                route: snap.account.route.clone(),
                has_dangerous_connection,
            };
            out.push((payload, snap.profiles, snap.proxy_secret));
        }
        Ok(out)
    }

    pub(crate) fn export_synced_identities(
        &self,
    ) -> Result<Vec<(SyncedIdentityPayload, Option<String>)>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT id, account_id, address, sender_name, reply_to, bcc, is_wildcard, hidden, is_default
             FROM sender_identities ORDER BY created_at, id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let bcc_json: String = r.get(5)?;
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    serde_json::from_str::<Vec<String>>(&bcc_json).unwrap_or_default(),
                    r.get::<_, bool>(6)?,
                    r.get::<_, bool>(7)?,
                    r.get::<_, bool>(8)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut out = Vec::new();
        for (
            id,
            account_id,
            address,
            sender_name,
            reply_to,
            bcc,
            is_wildcard,
            hidden,
            is_default,
        ) in rows
        {
            let smtp_row: Option<(ConnectionConfig, String)> = self
                .db
                .query_row(
                    "SELECT s.host, s.port, s.tls, s.username, p.secret_ref
                     FROM identity_smtp s
                     JOIN auth_profiles p ON p.id = s.auth_profile_id
                     WHERE s.identity_id = ?1",
                    [&id],
                    |r| {
                        let tls_str: String = r.get(2)?;
                        let tls = serde_json::from_str(&format!("\"{tls_str}\""))
                            .unwrap_or(TlsMode::Implicit);
                        Ok((
                            ConnectionConfig {
                                host: r.get(0)?,
                                port: r.get(1)?,
                                tls,
                                username: r.get(3)?,
                                trusted_certificate: None,
                            },
                            r.get::<_, String>(4)?,
                        ))
                    },
                )
                .optional()?;
            let (smtp, secret_ref) = match smtp_row {
                Some((cfg, sref)) => (Some(cfg), Some(sref)),
                None => (None, None),
            };
            out.push((
                SyncedIdentityPayload {
                    id,
                    account_id,
                    address,
                    sender_name,
                    reply_to,
                    bcc,
                    is_wildcard,
                    hidden,
                    is_default,
                    smtp,
                },
                secret_ref,
            ));
        }
        Ok(out)
    }

    pub(crate) fn export_synced_identity_dismissals(
        &self,
    ) -> Result<Vec<SyncedIdentityDismissalPayload>, AppError> {
        let mut stmt = self
            .db
            .prepare("SELECT account_id, address FROM identity_suggestion_dismissals ORDER BY account_id, address")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SyncedIdentityDismissalPayload {
                    account_id: r.get(0)?,
                    address: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub(crate) fn export_synced_signatures(&self) -> Result<Vec<SyncedSignaturePayload>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT id, name, body_html, body_text, sort_order, is_default, editor_mode
             FROM signatures ORDER BY sort_order, created_at, id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, bool>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut out = Vec::new();
        for (id, name, body_html, body_text, sort_order, is_default, editor_mode) in rows {
            let mut img_stmt = self.db.prepare(
                "SELECT id, file_name, media_type, size, blob_hash, content_id
                 FROM signature_images WHERE signature_id = ?1 ORDER BY rowid",
            )?;
            let images = img_stmt
                .query_map([&id], |r| {
                    Ok(SyncedSignatureImage {
                        id: r.get(0)?,
                        file_name: r.get(1)?,
                        media_type: r.get(2)?,
                        size: u64::try_from(r.get::<_, i64>(3)?).unwrap_or(0),
                        blob_hash: r.get(4)?,
                        content_id: r.get(5)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            out.push(SyncedSignaturePayload {
                id,
                name,
                body_html,
                body_text,
                sort_order,
                is_default,
                editor_mode,
                images,
            });
        }
        Ok(out)
    }

    pub(crate) fn export_synced_signature_bindings(
        &self,
    ) -> Result<Vec<SyncedSignatureBindingPayload>, AppError> {
        let mut out = Vec::new();
        let mut acct_stmt = self
            .db
            .prepare("SELECT account_id, mode, signature_id FROM account_signatures")?;
        for row in acct_stmt.query_map([], |r| {
            Ok(SyncedSignatureBindingPayload {
                scope: "account".to_owned(),
                target_id: r.get(0)?,
                mode: r.get(1)?,
                signature_id: r.get(2)?,
            })
        })? {
            out.push(row?);
        }
        let mut id_stmt = self
            .db
            .prepare("SELECT identity_id, mode, signature_id FROM identity_signatures")?;
        for row in id_stmt.query_map([], |r| {
            Ok(SyncedSignatureBindingPayload {
                scope: "identity".to_owned(),
                target_id: r.get(0)?,
                mode: r.get(1)?,
                signature_id: r.get(2)?,
            })
        })? {
            out.push(row?);
        }
        Ok(out)
    }

    pub(crate) fn export_synced_templates(&self) -> Result<Vec<SyncedTemplatePayload>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT id, name, subject, body_html, body_text, sort_order
             FROM templates ORDER BY sort_order, created_at, id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut out = Vec::new();
        for (id, name, subject, body_html, body_text, sort_order) in rows {
            let mut f_stmt = self.db.prepare(
                "SELECT id, file_name, media_type, size, blob_hash, inline, content_id
                 FROM template_files WHERE template_id = ?1 ORDER BY rowid",
            )?;
            let files = f_stmt
                .query_map([&id], |r| {
                    Ok(SyncedTemplateFile {
                        id: r.get(0)?,
                        file_name: r.get(1)?,
                        media_type: r.get(2)?,
                        size: u64::try_from(r.get::<_, i64>(3)?).unwrap_or(0),
                        blob_hash: r.get(4)?,
                        inline: r.get::<_, i64>(5)? != 0,
                        content_id: r.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            out.push(SyncedTemplatePayload {
                id,
                name,
                subject,
                body_html,
                body_text,
                sort_order,
                files,
            });
        }
        Ok(out)
    }

    pub(crate) fn export_synced_template_bindings(
        &self,
    ) -> Result<Vec<SyncedTemplateBindingPayload>, AppError> {
        let mut out = Vec::new();
        let mut def_stmt = self
            .db
            .prepare("SELECT kind, template_id FROM template_defaults")?;
        for row in def_stmt.query_map([], |r| {
            Ok(SyncedTemplateBindingPayload {
                scope: "default".to_owned(),
                target_id: None,
                kind: r.get(0)?,
                mode: "specific".to_owned(),
                template_id: Some(r.get(1)?),
            })
        })? {
            out.push(row?);
        }
        let mut acct_stmt = self
            .db
            .prepare("SELECT account_id, kind, mode, template_id FROM account_templates")?;
        for row in acct_stmt.query_map([], |r| {
            Ok(SyncedTemplateBindingPayload {
                scope: "account".to_owned(),
                target_id: Some(r.get(0)?),
                kind: r.get(1)?,
                mode: r.get(2)?,
                template_id: r.get(3)?,
            })
        })? {
            out.push(row?);
        }
        let mut id_stmt = self
            .db
            .prepare("SELECT identity_id, kind, mode, template_id FROM identity_templates")?;
        for row in id_stmt.query_map([], |r| {
            Ok(SyncedTemplateBindingPayload {
                scope: "identity".to_owned(),
                target_id: Some(r.get(0)?),
                kind: r.get(1)?,
                mode: r.get(2)?,
                template_id: r.get(3)?,
            })
        })? {
            out.push(row?);
        }
        Ok(out)
    }

    pub(crate) fn export_synced_mail_tags(&self) -> Result<Vec<SyncedMailTagPayload>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT id, name, color, sort_order FROM mail_tags ORDER BY sort_order, created_at, id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SyncedMailTagPayload {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    color: r.get(2)?,
                    sort_order: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub(crate) fn export_synced_sender_rules(
        &self,
    ) -> Result<Vec<SyncedSenderRulePayload>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT address, is_priority, is_blocked FROM sender_rules ORDER BY address",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SyncedSenderRulePayload {
                    address: r.get(0)?,
                    is_priority: r.get::<_, i64>(1)? != 0,
                    is_blocked: r.get::<_, i64>(2)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // --- Layer 1 Entity Apply Helpers (RemoteApply) ---

    /// Applies one synced account configuration into SQLite.
    ///
    /// Security invariants enforced here:
    /// - Never imports `MailBackend::Local`.
    /// - Strips any incoming `trusted_certificate` pin unless this local device already
    ///   has that exact account + endpoint trusted locally.
    /// - For dangerous connections (`TlsMode::Plaintext`, `http://` EWS, or remote pin),
    ///   leaves `trusted_endpoints_json = '[]'` when newly synced/changed so MailX
    ///   reports `CredentialTrust::NeedsConfirmation` and pauses connections until the
    ///   user confirms on this device.
    /// - Returns `(receive_secret_ref, submit_secret_ref, proxy_secret_ref)` so the
    ///   caller can write synced non-OAuth passwords into `SecretStore` if enabled.
    pub(crate) fn apply_synced_account(
        &mut self,
        payload: &SyncedAccountPayload,
        now: &str,
    ) -> Result<AccountSecretRefs, AppError> {
        let backend = payload.connection.backend();
        if backend == MailBackend::Local {
            return Ok((None, None, None));
        }

        let existing = if self
            .db
            .query_row("SELECT 1 FROM accounts WHERE id = ?1", [&payload.id], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
            .is_some()
        {
            self.load(&payload.id).ok()
        } else {
            None
        };

        let existing_source_id = existing
            .as_ref()
            .map(|s| s.account.mailbox_source_id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        // Determine whether this local device already has the exact same dangerous endpoint trusted.
        let mut effective_conn = strip_connection_pins(&payload.connection);
        let locally_confirmed_same_endpoint = existing
            .as_ref()
            .is_some_and(|ex| strip_connection_pins(&ex.account.connection) == effective_conn);
        if locally_confirmed_same_endpoint && let Some(ex) = existing.as_ref() {
            // Keep this device's already-confirmed local certificate pin.
            effective_conn = ex.account.connection.clone();
        }

        let dangerous_unconfirmed = (payload.has_dangerous_connection
            || connection_is_dangerous(&effective_conn))
            && !locally_confirmed_same_endpoint;

        let bcc_json = encode(&payload.bcc)?;
        let sync_window = payload.sync_window.map(SyncWindow::as_db_str);

        let tx = self.db.transaction()?;
        // Clear any stale local removal receipt if this account ID was previously
        // removed on this device before being re-applied via sync or backup.
        tx.execute(
            "DELETE FROM removed_create_requests WHERE account_id = ?1",
            [&payload.id],
        )?;
        tx.execute(
            "DELETE FROM account_removals WHERE account_id = ?1",
            [&payload.id],
        )?;
        Storage::upsert_synced_account_row(
            &tx,
            &payload.id,
            &payload.display_name,
            payload.color.as_deref(),
            payload.sender_name.as_deref(),
            payload.use_provider_icon,
            sync_window,
            &payload.email_address,
            payload.provider_id.as_deref(),
            &existing_source_id,
            payload.reply_to.as_deref(),
            &bcc_json,
            backend,
            now,
        )?;

        tx.execute(
            "DELETE FROM mail_connections WHERE account_id = ?1",
            [&payload.id],
        )?;
        tx.execute(
            "DELETE FROM ews_connections WHERE account_id = ?1",
            [&payload.id],
        )?;
        tx.execute(
            "DELETE FROM pop3_connections WHERE account_id = ?1",
            [&payload.id],
        )?;
        tx.execute(
            "DELETE FROM auth_profiles WHERE account_id = ?1
             AND id NOT IN (SELECT auth_profile_id FROM identity_smtp WHERE account_id = ?1)",
            [&payload.id],
        )?;

        let existing_receive_ref = existing
            .as_ref()
            .and_then(|s| s.profile(&s.account.authentication.receive().id))
            .map(|p| {
                (
                    p.id.clone(),
                    p.secret_ref.clone(),
                    p.trusted_endpoints.clone(),
                )
            });
        let existing_submit_ref = existing
            .as_ref()
            .and_then(|s| s.profile(&s.account.authentication.submit().id))
            .map(|p| {
                (
                    p.id.clone(),
                    p.secret_ref.clone(),
                    p.trusted_endpoints.clone(),
                )
            });

        let make_secret_ref = |acct_id: &str| format!("mailx/{acct_id}/{}", Uuid::new_v4());

        let (recv_secret_ref, submit_secret_ref) = match &effective_conn {
            MailConnection::ImapSmtp { imap, smtp } => {
                let (imap_pid, imap_sref, imap_old_trust) =
                    existing_receive_ref.unwrap_or_else(|| {
                        (
                            Uuid::new_v4().to_string(),
                            make_secret_ref(&payload.id),
                            Vec::new(),
                        )
                    });
                let imap_ep = TrustEndpoint::mail("imap", imap);
                let smtp_ep = TrustEndpoint::mail("smtp", smtp);

                if let Some(oauth) = &payload.oauth_binding {
                    let oauth_json = encode(oauth)?;
                    let trust = if dangerous_unconfirmed {
                        Vec::new()
                    } else {
                        vec![imap_ep, smtp_ep]
                    };
                    tx.execute(
                        "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                         VALUES (?1,?2,'oauth2',1,1,?3,?4,?5)",
                        params![imap_pid, payload.id, imap_sref, encode(&trust)?, oauth_json],
                    )?;
                    for (proto, cfg) in [("imap", imap), ("smtp", smtp)] {
                        tx.execute(
                            "INSERT INTO mail_connections(account_id,protocol,host,port,tls,username,auth_profile_id,trusted_certificate)
                             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                            params![
                                payload.id,
                                proto,
                                cfg.host,
                                cfg.port,
                                tls_to_db(cfg.tls),
                                cfg.username,
                                imap_pid,
                                cfg.trusted_certificate
                            ],
                        )?;
                    }
                    // OAuth tokens are never synced.
                    (None, None)
                } else if payload.shared_password {
                    let trust = if dangerous_unconfirmed {
                        Vec::new()
                    } else if locally_confirmed_same_endpoint && !imap_old_trust.is_empty() {
                        imap_old_trust
                    } else {
                        vec![imap_ep, smtp_ep]
                    };
                    tx.execute(
                        "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                         VALUES (?1,?2,'password',1,1,?3,?4,NULL)",
                        params![imap_pid, payload.id, imap_sref, encode(&trust)?],
                    )?;
                    for (proto, cfg) in [("imap", imap), ("smtp", smtp)] {
                        tx.execute(
                            "INSERT INTO mail_connections(account_id,protocol,host,port,tls,username,auth_profile_id,trusted_certificate)
                             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                            params![
                                payload.id,
                                proto,
                                cfg.host,
                                cfg.port,
                                tls_to_db(cfg.tls),
                                cfg.username,
                                imap_pid,
                                cfg.trusted_certificate
                            ],
                        )?;
                    }
                    (Some(imap_sref), None)
                } else {
                    let (smtp_pid, smtp_sref, smtp_old_trust) = existing_submit_ref
                        .filter(|(id, _, _)| id != &imap_pid)
                        .unwrap_or_else(|| {
                            (
                                Uuid::new_v4().to_string(),
                                make_secret_ref(&payload.id),
                                Vec::new(),
                            )
                        });
                    let imap_trust = if dangerous_unconfirmed {
                        Vec::new()
                    } else if locally_confirmed_same_endpoint && !imap_old_trust.is_empty() {
                        imap_old_trust
                    } else {
                        vec![imap_ep]
                    };
                    let smtp_trust = if dangerous_unconfirmed {
                        Vec::new()
                    } else if locally_confirmed_same_endpoint && !smtp_old_trust.is_empty() {
                        smtp_old_trust
                    } else {
                        vec![smtp_ep]
                    };
                    tx.execute(
                        "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                         VALUES (?1,?2,'password',1,1,?3,?4,NULL)",
                        params![imap_pid, payload.id, imap_sref, encode(&imap_trust)?],
                    )?;
                    tx.execute(
                        "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                         VALUES (?1,?2,'password',1,1,?3,?4,NULL)",
                        params![smtp_pid, payload.id, smtp_sref, encode(&smtp_trust)?],
                    )?;
                    tx.execute(
                        "INSERT INTO mail_connections(account_id,protocol,host,port,tls,username,auth_profile_id,trusted_certificate)
                         VALUES (?1,'imap',?2,?3,?4,?5,?6,?7)",
                        params![
                            payload.id,
                            imap.host,
                            imap.port,
                            tls_to_db(imap.tls),
                            imap.username,
                            imap_pid,
                            imap.trusted_certificate
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO mail_connections(account_id,protocol,host,port,tls,username,auth_profile_id,trusted_certificate)
                         VALUES (?1,'smtp',?2,?3,?4,?5,?6,?7)",
                        params![
                            payload.id,
                            smtp.host,
                            smtp.port,
                            tls_to_db(smtp.tls),
                            smtp.username,
                            smtp_pid,
                            smtp.trusted_certificate
                        ],
                    )?;
                    (Some(imap_sref), Some(smtp_sref))
                }
            }
            MailConnection::Ews { ews, .. } => {
                let (pid, sref, old_trust) = existing_receive_ref.unwrap_or_else(|| {
                    (
                        Uuid::new_v4().to_string(),
                        make_secret_ref(&payload.id),
                        Vec::new(),
                    )
                });
                let trust = if dangerous_unconfirmed {
                    Vec::new()
                } else if locally_confirmed_same_endpoint && !old_trust.is_empty() {
                    old_trust
                } else {
                    vec![TrustEndpoint::ews(ews)?]
                };
                tx.execute(
                    "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                     VALUES (?1,?2,'password',1,1,?3,?4,NULL)",
                    params![pid, payload.id, sref, encode(&trust)?],
                )?;
                tx.execute(
                    "INSERT INTO ews_connections(account_id,url,username,auth_profile_id,trusted_certificate)
                     VALUES (?1,?2,?3,?4,?5)",
                    params![payload.id, ews.url, ews.username, pid, ews.trusted_certificate],
                )?;
                (Some(sref), None)
            }
            MailConnection::Pop3 { pop3, smtp, .. } => {
                let (pop3_pid, pop3_sref, pop3_old_trust) =
                    existing_receive_ref.unwrap_or_else(|| {
                        (
                            Uuid::new_v4().to_string(),
                            make_secret_ref(&payload.id),
                            Vec::new(),
                        )
                    });
                let pop3_trust = if dangerous_unconfirmed {
                    Vec::new()
                } else if locally_confirmed_same_endpoint && !pop3_old_trust.is_empty() {
                    pop3_old_trust
                } else {
                    vec![TrustEndpoint::pop3(pop3)]
                };
                tx.execute(
                    "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                     VALUES (?1,?2,'password',1,1,?3,?4,NULL)",
                    params![pop3_pid, payload.id, pop3_sref, encode(&pop3_trust)?],
                )?;
                let (smtp_pid, smtp_sref) = if let Some(smtp_cfg) = smtp.as_ref() {
                    let (pid, sref, old_trust) = existing_submit_ref
                        .filter(|(id, _, _)| id != &pop3_pid)
                        .unwrap_or_else(|| {
                            (
                                Uuid::new_v4().to_string(),
                                make_secret_ref(&payload.id),
                                Vec::new(),
                            )
                        });
                    let trust = if dangerous_unconfirmed {
                        Vec::new()
                    } else if locally_confirmed_same_endpoint && !old_trust.is_empty() {
                        old_trust
                    } else {
                        vec![TrustEndpoint::mail("smtp", smtp_cfg)]
                    };
                    tx.execute(
                        "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                         VALUES (?1,?2,'password',1,1,?3,?4,NULL)",
                        params![pid, payload.id, sref, encode(&trust)?],
                    )?;
                    (Some(pid), Some(sref))
                } else {
                    (None, None)
                };
                Storage::write_pop3_connection(
                    &tx,
                    &payload.id,
                    pop3,
                    smtp.as_ref(),
                    &pop3_pid,
                    smtp_pid.as_deref(),
                    crate::storage::pop3::Pop3Carried {
                        probe: None,
                        initial_sync_completed_at: None,
                    },
                )?;
                (Some(pop3_sref), smtp_sref)
            }
            MailConnection::Local { .. } => (None, None),
        };

        // Upsert network_routes
        let existing_proxy_ref = existing
            .as_ref()
            .and_then(|s| s.proxy_secret.as_ref())
            .map(|p| p.secret_ref.clone());
        let proxy_secret_ref = match &payload.route {
            RouteConfig::Direct => {
                tx.execute(
                    "INSERT INTO network_routes(account_id,revision,kind,proxy_kind,host,port,dns,username,secret_ref,generation,trusted_endpoint_json,image_proxy_dns)
                     VALUES (?1,1,'direct',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0)
                     ON CONFLICT(account_id) DO UPDATE SET
                         revision = revision + 1, kind='direct', proxy_kind=NULL, host=NULL, port=NULL,
                         dns=NULL, username=NULL, secret_ref=NULL, generation=NULL, trusted_endpoint_json=NULL, image_proxy_dns=0",
                    [&payload.id],
                )?;
                None
            }
            RouteConfig::Inherit => {
                tx.execute(
                    "INSERT INTO network_routes(account_id,revision,kind,proxy_kind,host,port,dns,username,secret_ref,generation,trusted_endpoint_json,image_proxy_dns)
                     VALUES (?1,1,'inherit',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0)
                     ON CONFLICT(account_id) DO UPDATE SET
                         revision = revision + 1, kind='inherit', proxy_kind=NULL, host=NULL, port=NULL,
                         dns=NULL, username=NULL, secret_ref=NULL, generation=NULL, trusted_endpoint_json=NULL, image_proxy_dns=0",
                    [&payload.id],
                )?;
                None
            }
            RouteConfig::Custom {
                proxy_kind,
                host,
                port,
                image_proxy_dns,
                authentication,
                ..
            } => {
                let (username, sref, generation, trust_json) = if let Some(auth) = authentication {
                    let sref = existing_proxy_ref.unwrap_or_else(|| make_secret_ref(&payload.id));
                    let ep = proxy_endpoint(*proxy_kind, host, *port, &auth.username);
                    (
                        Some(auth.username.as_str()),
                        Some(sref),
                        Some(1i64),
                        Some(encode(&ep)?),
                    )
                } else {
                    (None, None, None, None)
                };
                tx.execute(
                    "INSERT INTO network_routes(account_id,revision,kind,proxy_kind,host,port,dns,username,secret_ref,generation,trusted_endpoint_json,image_proxy_dns)
                     VALUES (?1,1,'custom',?2,?3,?4,'proxy',?5,?6,?7,?8,?9)
                     ON CONFLICT(account_id) DO UPDATE SET
                         revision = revision + 1, kind='custom', proxy_kind=excluded.proxy_kind,
                         host=excluded.host, port=excluded.port, dns='proxy', username=excluded.username,
                         secret_ref=excluded.secret_ref, generation=excluded.generation,
                         trusted_endpoint_json=excluded.trusted_endpoint_json,
                         image_proxy_dns=excluded.image_proxy_dns",
                    params![
                        payload.id,
                        proxy_kind_to_db(*proxy_kind),
                        host,
                        port,
                        username,
                        sref,
                        generation,
                        trust_json,
                        i64::from(*image_proxy_dns),
                    ],
                )?;
                sref
            }
        };

        tx.commit()?;
        Ok((recv_secret_ref, submit_secret_ref, proxy_secret_ref))
    }

    pub(crate) fn apply_synced_identity(
        &mut self,
        payload: &SyncedIdentityPayload,
        now: &str,
    ) -> Result<Option<String>, AppError> {
        if !self.account_exists(&payload.account_id)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let bcc_json = encode(&payload.bcc)?;
        let tx = self.db.transaction()?;
        if payload.is_default {
            tx.execute(
                "UPDATE sender_identities SET is_default = 0 WHERE account_id = ?1 AND id <> ?2",
                params![payload.account_id, payload.id],
            )?;
        }
        tx.execute(
            "INSERT INTO sender_identities(
                 id, account_id, address, sender_name, reply_to, bcc, is_wildcard, hidden, is_default, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
             ON CONFLICT(id) DO UPDATE SET
                 address = excluded.address,
                 sender_name = excluded.sender_name,
                 reply_to = excluded.reply_to,
                 bcc = excluded.bcc,
                 is_wildcard = excluded.is_wildcard,
                 hidden = excluded.hidden,
                 is_default = excluded.is_default,
                 updated_at = excluded.updated_at",
            params![
                payload.id,
                payload.account_id,
                payload.address,
                payload.sender_name,
                payload.reply_to,
                bcc_json,
                i64::from(payload.is_wildcard),
                i64::from(payload.hidden),
                i64::from(payload.is_default),
                now,
            ],
        )?;

        let existing_smtp_ref: Option<(String, String)> = tx
            .query_row(
                "SELECT s.auth_profile_id, p.secret_ref
                 FROM identity_smtp s JOIN auth_profiles p ON p.id = s.auth_profile_id
                 WHERE s.identity_id = ?1",
                [&payload.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;

        let smtp_secret_ref = if let Some(smtp) = &payload.smtp {
            let (pid, sref) = existing_smtp_ref.unwrap_or_else(|| {
                (
                    Uuid::new_v4().to_string(),
                    format!("mailx/{}/{}", payload.account_id, Uuid::new_v4()),
                )
            });
            let trust = if smtp.tls == TlsMode::Plaintext {
                Vec::new()
            } else {
                vec![TrustEndpoint::mail("smtp", smtp)]
            };
            tx.execute(
                "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                 VALUES (?1,?2,'password',1,1,?3,?4,NULL)
                 ON CONFLICT(id) DO UPDATE SET
                     secret_ref = excluded.secret_ref,
                     trusted_endpoints_json = excluded.trusted_endpoints_json",
                params![pid, payload.account_id, sref, encode(&trust)?],
            )?;
            tx.execute(
                "INSERT INTO identity_smtp(identity_id, account_id, host, port, tls, username, trusted_certificate, auth_profile_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7)
                 ON CONFLICT(identity_id) DO UPDATE SET
                     host = excluded.host,
                     port = excluded.port,
                     tls = excluded.tls,
                     username = excluded.username,
                     trusted_certificate = NULL,
                     auth_profile_id = excluded.auth_profile_id",
                params![
                    payload.id,
                    payload.account_id,
                    smtp.host,
                    smtp.port,
                    tls_to_db(smtp.tls),
                    smtp.username,
                    pid,
                ],
            )?;
            Some(sref)
        } else {
            tx.execute(
                "DELETE FROM identity_smtp WHERE identity_id = ?1",
                [&payload.id],
            )?;
            None
        };
        tx.commit()?;
        Ok(smtp_secret_ref)
    }

    pub(crate) fn delete_synced_identity(&self, identity_id: &str) -> Result<(), AppError> {
        self.db
            .execute("DELETE FROM sender_identities WHERE id = ?1", [identity_id])?;
        Ok(())
    }

    pub(crate) fn apply_synced_identity_dismissal(
        &self,
        payload: &SyncedIdentityDismissalPayload,
        now: &str,
    ) -> Result<(), AppError> {
        if !self.account_exists(&payload.account_id)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        self.db.execute(
            "INSERT OR IGNORE INTO identity_suggestion_dismissals(account_id, address, created_at)
             VALUES (?1, ?2, ?3)",
            params![payload.account_id, payload.address, now],
        )?;
        Ok(())
    }

    pub(crate) fn apply_synced_signature(
        &mut self,
        payload: &SyncedSignaturePayload,
        now: &str,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        if payload.is_default {
            tx.execute(
                "UPDATE signatures SET is_default = 0 WHERE id <> ?1",
                [&payload.id],
            )?;
        }
        let editor_mode = if payload.editor_mode == "source" {
            "source"
        } else {
            "visual"
        };
        tx.execute(
            "INSERT INTO signatures(id, name, body_html, body_text, sort_order, is_default, editor_mode, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name,
                 body_html = excluded.body_html,
                 body_text = excluded.body_text,
                 sort_order = excluded.sort_order,
                 is_default = excluded.is_default,
                 editor_mode = excluded.editor_mode,
                 updated_at = excluded.updated_at",
            params![
                payload.id,
                payload.name,
                payload.body_html,
                payload.body_text,
                payload.sort_order,
                i64::from(payload.is_default),
                editor_mode,
                now,
            ],
        )?;
        tx.execute(
            "DELETE FROM signature_images WHERE signature_id = ?1",
            [&payload.id],
        )?;
        for img in &payload.images {
            tx.execute(
                "INSERT INTO signature_images(signature_id, id, file_name, media_type, size, blob_hash, content_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    payload.id,
                    img.id,
                    img.file_name,
                    img.media_type,
                    i64::try_from(img.size).unwrap_or(0),
                    img.blob_hash,
                    img.content_id,
                    now,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn delete_synced_signature(&self, id: &str) -> Result<(), AppError> {
        self.db
            .execute("DELETE FROM signatures WHERE id = ?1", [id])?;
        Ok(())
    }

    pub(crate) fn apply_synced_signature_binding(
        &self,
        payload: &SyncedSignatureBindingPayload,
    ) -> Result<(), AppError> {
        if let Some(sig_id) = &payload.signature_id {
            let exists: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM signatures WHERE id = ?1)",
                [sig_id],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(AppError::new(ErrorCode::NotFound));
            }
        }
        match payload.scope.as_str() {
            "account" => {
                if !self.account_exists(&payload.target_id)? {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                self.db.execute(
                    "INSERT INTO account_signatures(account_id, mode, signature_id)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(account_id) DO UPDATE SET
                         mode = excluded.mode, signature_id = excluded.signature_id",
                    params![payload.target_id, payload.mode, payload.signature_id],
                )?;
            }
            "identity" => {
                let exists: bool = self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sender_identities WHERE id = ?1)",
                    [&payload.target_id],
                    |r| r.get(0),
                )?;
                if !exists {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                self.db.execute(
                    "INSERT INTO identity_signatures(identity_id, mode, signature_id)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(identity_id) DO UPDATE SET
                         mode = excluded.mode, signature_id = excluded.signature_id",
                    params![payload.target_id, payload.mode, payload.signature_id],
                )?;
            }
            _ => return Err(AppError::validation("scope")),
        }
        Ok(())
    }

    pub(crate) fn apply_synced_template(
        &mut self,
        payload: &SyncedTemplatePayload,
        now: &str,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO templates(id, name, subject, body_html, body_text, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name,
                 subject = excluded.subject,
                 body_html = excluded.body_html,
                 body_text = excluded.body_text,
                 sort_order = excluded.sort_order,
                 updated_at = excluded.updated_at",
            params![
                payload.id,
                payload.name,
                payload.subject,
                payload.body_html,
                payload.body_text,
                payload.sort_order,
                now,
            ],
        )?;
        tx.execute(
            "DELETE FROM template_files WHERE template_id = ?1",
            [&payload.id],
        )?;
        for file in &payload.files {
            tx.execute(
                "INSERT INTO template_files(template_id, id, file_name, media_type, size, blob_hash, inline, content_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    payload.id,
                    file.id,
                    file.file_name,
                    file.media_type,
                    i64::try_from(file.size).unwrap_or(0),
                    file.blob_hash,
                    i64::from(file.inline),
                    file.content_id,
                    now,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn delete_synced_template(&self, id: &str) -> Result<(), AppError> {
        self.db
            .execute("DELETE FROM templates WHERE id = ?1", [id])?;
        Ok(())
    }

    pub(crate) fn apply_synced_template_binding(
        &self,
        payload: &SyncedTemplateBindingPayload,
    ) -> Result<(), AppError> {
        if let Some(tid) = &payload.template_id {
            let exists: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM templates WHERE id = ?1)",
                [tid],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(AppError::new(ErrorCode::NotFound));
            }
        }
        match payload.scope.as_str() {
            "default" => {
                if let Some(tid) = &payload.template_id {
                    self.db.execute(
                        "INSERT INTO template_defaults(kind, template_id) VALUES (?1, ?2)
                         ON CONFLICT(kind) DO UPDATE SET template_id = excluded.template_id",
                        params![payload.kind, tid],
                    )?;
                } else {
                    self.db.execute(
                        "DELETE FROM template_defaults WHERE kind = ?1",
                        [&payload.kind],
                    )?;
                }
            }
            "account" => {
                let target_id = payload
                    .target_id
                    .as_deref()
                    .ok_or_else(|| AppError::validation("targetId"))?;
                if !self.account_exists(target_id)? {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                self.db.execute(
                    "INSERT INTO account_templates(account_id, kind, mode, template_id)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(account_id, kind) DO UPDATE SET
                         mode = excluded.mode, template_id = excluded.template_id",
                    params![target_id, payload.kind, payload.mode, payload.template_id],
                )?;
            }
            "identity" => {
                let target_id = payload
                    .target_id
                    .as_deref()
                    .ok_or_else(|| AppError::validation("targetId"))?;
                let exists: bool = self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sender_identities WHERE id = ?1)",
                    [target_id],
                    |r| r.get(0),
                )?;
                if !exists {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                self.db.execute(
                    "INSERT INTO identity_templates(identity_id, kind, mode, template_id)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(identity_id, kind) DO UPDATE SET
                         mode = excluded.mode, template_id = excluded.template_id",
                    params![target_id, payload.kind, payload.mode, payload.template_id],
                )?;
            }
            _ => return Err(AppError::validation("scope")),
        }
        Ok(())
    }

    pub(crate) fn apply_synced_mail_tag(
        &self,
        payload: &SyncedMailTagPayload,
        now: &str,
    ) -> Result<(), AppError> {
        self.db.execute(
            "INSERT INTO mail_tags(id, name, color, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name,
                 color = excluded.color,
                 sort_order = excluded.sort_order,
                 updated_at = excluded.updated_at",
            params![
                payload.id,
                payload.name,
                payload.color,
                payload.sort_order,
                now
            ],
        )?;
        Ok(())
    }

    pub(crate) fn delete_synced_mail_tag(&self, id: &str) -> Result<(), AppError> {
        self.db
            .execute("DELETE FROM mail_tags WHERE id = ?1", [id])?;
        Ok(())
    }

    pub(crate) fn apply_synced_sender_rule(
        &self,
        payload: &SyncedSenderRulePayload,
        now: &str,
    ) -> Result<(), AppError> {
        let addr = payload.address.trim().to_ascii_lowercase();
        if addr.is_empty() || (payload.is_priority && payload.is_blocked) {
            return Err(AppError::validation("address"));
        }
        if !payload.is_priority && !payload.is_blocked {
            self.db
                .execute("DELETE FROM sender_rules WHERE address = ?1", [&addr])?;
            return Ok(());
        }
        self.db.execute(
            "INSERT INTO sender_rules(address, is_priority, is_blocked, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(address) DO UPDATE SET
                 is_priority = excluded.is_priority,
                 is_blocked = excluded.is_blocked,
                 updated_at = excluded.updated_at",
            params![
                addr,
                i64::from(payload.is_priority),
                i64::from(payload.is_blocked),
                now
            ],
        )?;
        Ok(())
    }

    pub(crate) fn delete_synced_sender_rule(&self, address: &str) -> Result<(), AppError> {
        let addr = address.trim().to_ascii_lowercase();
        self.db
            .execute("DELETE FROM sender_rules WHERE address = ?1", [&addr])?;
        Ok(())
    }

    /// Returns `(accounts_needing_oauth, accounts_needing_security_confirmation)`
    /// for display in「设置 → 同步与备份」.
    pub(crate) fn account_attention_lists(
        &self,
        secrets: &dyn crate::secrets::SecretStore,
    ) -> Result<(Vec<String>, Vec<String>), AppError> {
        let mut needing_oauth = Vec::new();
        let mut needing_security = Vec::new();
        for id in self.account_ids()? {
            if self.account_backend(&id)?.backend == MailBackend::Local {
                continue;
            }
            let Ok(snap) = self.load(&id) else {
                continue;
            };
            let label = if snap.account.display_name.trim().is_empty() {
                snap.account.email_address.clone()
            } else {
                snap.account.display_name.clone()
            };
            match &snap.account.authentication {
                crate::accounts::types::AccountAuthenticationSummary::OAuth2(_) => {
                    let has_token = snap
                        .profiles
                        .iter()
                        .filter(|p| p.oauth.is_some())
                        .all(|p| secrets.get(&p.secret_ref).ok().flatten().is_some());
                    if !has_token {
                        needing_oauth.push(label);
                    }
                }
                crate::accounts::types::AccountAuthenticationSummary::Password(p) => {
                    if p.imap.trust == crate::accounts::types::CredentialTrust::NeedsConfirmation
                        || p.smtp.trust
                            == crate::accounts::types::CredentialTrust::NeedsConfirmation
                    {
                        needing_security.push(label);
                    }
                }
                crate::accounts::types::AccountAuthenticationSummary::EwsNtlm(e) => {
                    if e.credential.trust
                        == crate::accounts::types::CredentialTrust::NeedsConfirmation
                    {
                        needing_security.push(label);
                    }
                }
                crate::accounts::types::AccountAuthenticationSummary::Pop3(p) => {
                    if p.pop3.trust == crate::accounts::types::CredentialTrust::NeedsConfirmation
                        || p.smtp.as_ref().is_some_and(|s| {
                            s.trust == crate::accounts::types::CredentialTrust::NeedsConfirmation
                        })
                    {
                        needing_security.push(label);
                    }
                }
                crate::accounts::types::AccountAuthenticationSummary::Local => {}
            }
        }
        Ok((needing_oauth, needing_security))
    }
}

/// Expose `LeaveOnServerPolicy` import check (keeps unused warnings away if needed).
#[allow(dead_code)]
fn _keep_types(_: (EwsConnectionConfig, LeaveOnServerPolicy, Pop3Connection)) {}
