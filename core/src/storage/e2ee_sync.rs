//! SQLite persistence for E2EE sync metadata tables and Layer 1 entity collection/apply.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Storage, encode, proxy_endpoint};
use crate::accounts::backend::MailBackend;
use crate::accounts::model::{Snapshot, TrustEndpoint};
use crate::accounts::types::{
    ConnectionConfig, EwsConnectionConfig, LeaveOnServerPolicy, MailConnection, Pop3Connection,
    ProxyKind, RouteConfig, TlsMode,
};
use crate::auth::GrantBinding;
use crate::e2ee_sync::hlc::HlcTimestamp;
use crate::e2ee_sync::model::{
    E2eeSyncCategories, StoredSyncConfig, SyncRecordEnvelope, record_kinds,
};
use crate::error::{AppError, ErrorCode};
use crate::mail::MailCategory;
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

pub(crate) type AccountAttentionLists = (Vec<String>, Vec<String>, Vec<String>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedAccountPayload {
    pub id: String,
    pub display_name: String,
    pub color: Option<String>,
    pub sender_name: Option<String>,
    pub use_provider_icon: bool,
    #[serde(default)]
    pub icon: Option<crate::accounts::types::AccountIcon>,
    #[serde(default)]
    pub icon_blob_size: Option<u64>,
    pub sync_window: Option<SyncWindow>,
    #[serde(default)]
    pub sync_interval: Option<crate::settings::SyncInterval>,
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
    /// True if the source device had plaintext (`none` / `http://`) transport.
    pub has_dangerous_connection: bool,
    /// True when `connection` carries authoritative `trusted_certificate` pins
    /// (so absent pins mean untrusted rather than legacy export stripping).
    #[serde(default)]
    pub certificate_pins_synced: bool,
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
    #[serde(default)]
    pub has_dangerous_connection: bool,
    #[serde(default)]
    pub certificate_pins_synced: bool,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<crate::mail::MailAddress>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cc: Vec<crate::mail::MailAddress>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bcc: Vec<crate::mail::MailAddress>,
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
pub(crate) struct SyncedMessageTagPayload {
    pub account_id: String,
    pub message_id: String,
    #[serde(default)]
    pub tag_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedSenderRulePayload {
    pub address: String,
    pub is_priority: bool,
    pub is_blocked: bool,
    #[serde(default)]
    pub category_override: Option<MailCategory>,
    #[serde(default)]
    pub show_in_main_list: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedMailRulePayload {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub sort_order: i32,
    #[serde(default)]
    pub account_id: Option<String>,
    pub match_mode: crate::mail::MailRuleMatchMode,
    pub conditions: Vec<crate::mail::MailRuleCondition>,
    #[serde(default)]
    pub tag_ids: Vec<String>,
    #[serde(default)]
    pub skip_inbox: bool,
    #[serde(default)]
    pub move_to_folder_remote_name: Option<String>,
    #[serde(default)]
    pub mark_read: bool,
    #[serde(default)]
    pub mark_starred: bool,
    #[serde(default)]
    pub mute_notification: bool,
    #[serde(default)]
    pub move_to_trash: bool,
    #[serde(default)]
    pub set_category: Option<MailCategory>,
    #[serde(default)]
    pub stop_processing: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedContactGroupPayload {
    pub id: String,
    pub name: String,
    pub sort_order: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedContactEmailPayload {
    pub address: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub is_primary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedContactPayload {
    pub id: String,
    pub uid: String,
    pub display_name: String,
    pub emails: Vec<SyncedContactEmailPayload>,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub is_starred: bool,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub group_ids: Vec<String>,
    #[serde(default)]
    pub vcard_extra: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedSentFolderTargetPayload {
    /// `"account"` or `"identity"`.
    pub scope: String,
    pub target_id: String,
    pub remote_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedFolderRoleOverridePayload {
    pub account_id: String,
    /// `"sent"`, `"drafts"`, `"archive"`, `"junk"`, or `"trash"`.
    pub role: String,
    pub remote_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedFolderPrefPayload {
    pub account_id: String,
    pub remote_name: String,
    #[serde(default)]
    pub pinned_position: Option<i64>,
    #[serde(default)]
    pub pinned_alias: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub sync_paused: bool,
    #[serde(default)]
    pub sort_order: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedContactAggregationPayload {
    pub address: String,
    #[serde(default)]
    pub sender_name_key: String,
    #[serde(default)]
    pub sender_name: Option<String>,
    #[serde(default)]
    pub custom_name: Option<String>,
    #[serde(default)]
    pub group_by_subject: bool,
    #[serde(default)]
    pub exempt: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedContactSuppressionPayload {
    pub address: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedOpenPgpKeyPayload {
    pub fingerprint: String,
    pub public_key_b64: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedOpenPgpSecretPayload {
    pub fingerprint: String,
    pub secret_key_b64: String,
}

impl Drop for SyncedOpenPgpSecretPayload {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.secret_key_b64.zeroize();
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncedOpenPgpSenderKeyPayload {
    pub address: String,
    pub fingerprint: String,
    #[serde(default)]
    pub encrypt_by_default: bool,
    #[serde(default)]
    pub sign_by_default: bool,
}

/// Exported OpenPGP keyring row `(fingerprint, public_key_bytes, Option<(secret_key_bytes, secret_ref)>)`.
pub(crate) type ExportedOpenPgpKeyRow = (String, Vec<u8>, Option<(Vec<u8>, String)>);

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
            imap.tls == TlsMode::Plaintext || smtp.tls == TlsMode::Plaintext
        }
        MailConnection::Ews { ews, .. } => {
            !ews.url.trim().to_ascii_lowercase().starts_with("https://")
        }
        MailConnection::Pop3 { pop3, smtp, .. } => {
            pop3.tls == TlsMode::Plaintext
                || smtp.as_ref().is_some_and(|s| s.tls == TlsMode::Plaintext)
        }
        MailConnection::Graph { .. } | MailConnection::Local { .. } => false,
    }
}

fn sanitize_mail_pin(pin: Option<&str>, tls: TlsMode, is_oauth: bool) -> Option<String> {
    if is_oauth || tls == TlsMode::Plaintext {
        return None;
    }
    pin.filter(|s| crate::net::CertificatePin::parse(s).is_some())
        .map(str::to_owned)
}

fn sanitize_ews_pin(pin: Option<&str>, url: &str) -> Option<String> {
    // Match SQLite's `url LIKE 'https://%'` constraint strictly (no leading
    // whitespace and canonical lowercase `https://` scheme).
    if !url.starts_with("https://") {
        return None;
    }
    pin.filter(|s| crate::net::CertificatePin::parse(s).is_some())
        .map(str::to_owned)
}

fn sanitize_connection_pins(conn: &MailConnection, is_oauth: bool) -> MailConnection {
    match conn.clone() {
        MailConnection::ImapSmtp { mut imap, mut smtp } => {
            imap.trusted_certificate =
                sanitize_mail_pin(imap.trusted_certificate.as_deref(), imap.tls, is_oauth);
            smtp.trusted_certificate =
                sanitize_mail_pin(smtp.trusted_certificate.as_deref(), smtp.tls, is_oauth);
            MailConnection::ImapSmtp { imap, smtp }
        }
        MailConnection::Ews { backend, mut ews } => {
            ews.trusted_certificate = if is_oauth {
                None
            } else {
                sanitize_ews_pin(ews.trusted_certificate.as_deref(), &ews.url)
            };
            MailConnection::Ews { backend, ews }
        }
        MailConnection::Pop3 {
            backend,
            mut pop3,
            mut smtp,
        } => {
            pop3.trusted_certificate =
                sanitize_mail_pin(pop3.trusted_certificate.as_deref(), pop3.tls, is_oauth);
            // Strip per-device POP3 runtime probe/sync stamps so two devices
            // converge to the exact same payload hash without ping-ponging.
            pop3.initial_sync_completed_at = None;
            pop3.supports_uidl = None;
            pop3.supports_top = None;
            if let Some(s) = smtp.as_mut() {
                s.trusted_certificate =
                    sanitize_mail_pin(s.trusted_certificate.as_deref(), s.tls, is_oauth);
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

fn same_tls_endpoint(
    a_host: &str,
    a_port: u16,
    a_tls: TlsMode,
    b_host: &str,
    b_port: u16,
    b_tls: TlsMode,
) -> bool {
    a_tls != TlsMode::Plaintext
        && a_tls == b_tls
        && a_port == b_port
        && a_host.trim().eq_ignore_ascii_case(b_host.trim())
}

/// Preserves locally confirmed certificate pins per individual TLS endpoint
/// when applying a legacy sync/backup record (`certificate_pins_synced == false`)
/// whose exporter stripped pins. Ignores `username` and POP3 runtime/policy fields.
fn merge_legacy_local_pins(
    incoming: MailConnection,
    existing: Option<&MailConnection>,
    is_oauth: bool,
) -> MailConnection {
    if is_oauth {
        return incoming;
    }
    let Some(existing) = existing else {
        return incoming;
    };
    match (incoming, existing) {
        (
            MailConnection::ImapSmtp { mut imap, mut smtp },
            MailConnection::ImapSmtp {
                imap: ex_imap,
                smtp: ex_smtp,
            },
        ) => {
            if imap.trusted_certificate.is_none()
                && same_tls_endpoint(
                    &imap.host,
                    imap.port,
                    imap.tls,
                    &ex_imap.host,
                    ex_imap.port,
                    ex_imap.tls,
                )
            {
                imap.trusted_certificate =
                    sanitize_mail_pin(ex_imap.trusted_certificate.as_deref(), imap.tls, false);
            }
            if smtp.trusted_certificate.is_none()
                && same_tls_endpoint(
                    &smtp.host,
                    smtp.port,
                    smtp.tls,
                    &ex_smtp.host,
                    ex_smtp.port,
                    ex_smtp.tls,
                )
            {
                smtp.trusted_certificate =
                    sanitize_mail_pin(ex_smtp.trusted_certificate.as_deref(), smtp.tls, false);
            }
            MailConnection::ImapSmtp { imap, smtp }
        }
        (MailConnection::Ews { backend, mut ews }, MailConnection::Ews { ews: ex_ews, .. }) => {
            if ews.trusted_certificate.is_none() && ews.url.trim() == ex_ews.url.trim() {
                ews.trusted_certificate =
                    sanitize_ews_pin(ex_ews.trusted_certificate.as_deref(), &ews.url);
            }
            MailConnection::Ews { backend, ews }
        }
        (
            MailConnection::Pop3 {
                backend,
                mut pop3,
                mut smtp,
            },
            MailConnection::Pop3 {
                pop3: ex_pop3,
                smtp: ex_smtp,
                ..
            },
        ) => {
            if pop3.trusted_certificate.is_none()
                && same_tls_endpoint(
                    &pop3.host,
                    pop3.port,
                    pop3.tls,
                    &ex_pop3.host,
                    ex_pop3.port,
                    ex_pop3.tls,
                )
            {
                pop3.trusted_certificate =
                    sanitize_mail_pin(ex_pop3.trusted_certificate.as_deref(), pop3.tls, false);
            }
            if let (Some(s), Some(ex_s)) = (smtp.as_mut(), ex_smtp.as_ref())
                && s.trusted_certificate.is_none()
                && same_tls_endpoint(&s.host, s.port, s.tls, &ex_s.host, ex_s.port, ex_s.tls)
            {
                s.trusted_certificate =
                    sanitize_mail_pin(ex_s.trusted_certificate.as_deref(), s.tls, false);
            }
            MailConnection::Pop3 {
                backend,
                pop3,
                smtp,
            }
        }
        (incoming, _) => incoming,
    }
}

fn graph_host_for_oauth_binding(oauth_binding: Option<&GrantBinding>) -> Option<String> {
    let binding = oauth_binding?;
    let url_str = crate::providers::oauth::authoritative_graph_base_url(binding)?;
    url::Url::parse(&url_str)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
}

/// Returns `(email_lower, backend, receive_host_lower)` for duplicate-account detection.
pub(crate) fn account_dedup_key(payload: &SyncedAccountPayload) -> (String, MailBackend, String) {
    let host = connection_primary_host(&payload.connection, payload.oauth_binding.as_ref(), None);
    (
        payload.email_address.trim().to_ascii_lowercase(),
        payload.connection.backend(),
        host,
    )
}

pub(crate) type AccountSecretRefs = (Option<String>, Option<String>, Option<String>);
pub(crate) type ExportedAccountTuple = (SyncedAccountPayload, AccountSecretRefs);

/// Resolves `(receive_secret_ref, submit_secret_ref, proxy_secret_ref)` by
/// explicit authentication role (`receive()` vs `submit()`) rather than UUID
/// table order, so separate IMAP/SMTP or POP3/SMTP passwords can never swap.
pub(crate) fn account_secret_refs_from_snapshot(snap: &Snapshot) -> AccountSecretRefs {
    let recv_id = snap.account.authentication.receive().id;
    let sub_id = snap.account.authentication.submit().id;
    let receive_ref = snap
        .profile(&recv_id)
        .filter(|p| p.oauth.is_none())
        .map(|p| p.secret_ref.clone());
    let submit_ref = if !sub_id.is_empty() && sub_id != recv_id {
        snap.profile(&sub_id)
            .filter(|p| p.oauth.is_none())
            .map(|p| p.secret_ref.clone())
    } else {
        None
    };
    let proxy_ref = snap.proxy_secret.as_ref().map(|p| p.secret_ref.clone());
    (receive_ref, submit_ref, proxy_ref)
}

fn connection_primary_host(
    conn: &MailConnection,
    oauth_binding: Option<&GrantBinding>,
    stored_graph_base_url: Option<&str>,
) -> String {
    match conn {
        MailConnection::ImapSmtp { imap, .. } => imap.host.trim().to_ascii_lowercase(),
        MailConnection::Ews { ews, .. } => ews.url.trim().to_ascii_lowercase(),
        MailConnection::Pop3 { pop3, .. } => pop3.host.trim().to_ascii_lowercase(),
        MailConnection::Graph { .. } => {
            if let Some(host) = graph_host_for_oauth_binding(oauth_binding) {
                return host;
            }
            if let Some(raw_url) = stored_graph_base_url
                && let Ok(parsed) = url::Url::parse(raw_url)
                && let Some(host) = parsed.host_str()
            {
                return host.to_ascii_lowercase();
            }
            "graph.microsoft.com".to_owned()
        }
        MailConnection::Local { .. } => String::new(),
    }
}

fn resolve_profile_trust(
    endpoints: Vec<(TrustEndpoint, bool)>,
    old_trust: &[TrustEndpoint],
) -> Vec<TrustEndpoint> {
    let mut out = Vec::with_capacity(endpoints.len());
    for (ep, ep_plaintext) in endpoints {
        if ep_plaintext {
            // Plaintext endpoints (`none` / `http://`) stay
            // `NeedsConfirmation` across repeated syncs until explicitly
            // confirmed on THIS device (`old_trust.contains(&ep)`).
            if old_trust.contains(&ep) {
                out.push(ep);
            }
        } else {
            out.push(ep);
        }
    }
    out
}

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

    pub(crate) fn list_e2ee_pending(&self) -> Result<Vec<(String, SyncRecordEnvelope)>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT record_key, envelope_json FROM e2ee_sync_pending ORDER BY hlc, record_key",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::new();
        for (key, json) in rows {
            if let Ok(env) = serde_json::from_str::<SyncRecordEnvelope>(&json) {
                out.push((key, env));
            }
        }
        Ok(out)
    }

    /// Clears all per-vault sync tracking tables when disconnecting or switching
    /// to a different remote vault so stale HMACs, passthrough ciphertexts,
    /// pending envelopes, and blob presence caches cannot leak across vaults.
    pub(crate) fn reset_e2ee_vault_tracking(&self) -> Result<(), AppError> {
        self.db.execute_batch(
            "DELETE FROM e2ee_sync_records;
             DELETE FROM e2ee_sync_passthrough;
             DELETE FROM e2ee_sync_pending;
             DELETE FROM e2ee_sync_blob_cache;",
        )?;
        Ok(())
    }

    /// Clears `dirty = 1` markers on disabled categories so `pending_changes`
    /// never remains permanently non-zero when e.g. `secrets == false`.
    pub(crate) fn clear_disabled_e2ee_dirty_records(
        &self,
        categories: &E2eeSyncCategories,
    ) -> Result<(), AppError> {
        for row in self.list_e2ee_sync_records()? {
            if row.dirty && !record_kinds::enabled_by(&row.kind, categories) {
                if row.payload_hash.is_none() && !row.deleted {
                    self.delete_e2ee_sync_record(&row.record_key)?;
                } else {
                    self.clear_e2ee_record_dirty(&row.record_key)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn clear_e2ee_offline_cache_tracking(&self) -> Result<(), AppError> {
        self.db.execute(
            "DELETE FROM e2ee_sync_records WHERE kind IN (?1, ?2)",
            rusqlite::params![record_kinds::PREF_OFFLINE, record_kinds::ACCOUNT_OFFLINE],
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
            let (reply_to, bcc_json, icon_blob_size): (Option<String>, String, Option<i64>) =
                self.db.query_row(
                    "SELECT reply_to, bcc, icon_blob_size FROM accounts WHERE id = ?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
            let icon_blob_size = icon_blob_size.and_then(|s| u64::try_from(s).ok());
            let bcc: Vec<String> = serde_json::from_str(&bcc_json).unwrap_or_default();
            let oauth_binding = snap.profiles.iter().find_map(|p| p.oauth.clone());
            let shared_password = match &snap.account.authentication {
                crate::accounts::types::AccountAuthenticationSummary::Password(p) => {
                    p.mode == crate::accounts::types::AuthenticationMode::Shared
                }
                _ => false,
            };
            let is_oauth = oauth_binding.is_some();
            let has_dangerous_connection = connection_is_dangerous(&snap.account.connection);
            let payload = SyncedAccountPayload {
                id: snap.account.id.clone(),
                display_name: snap.account.display_name.clone(),
                color: snap.account.color.clone(),
                sender_name: snap.account.sender_name.clone(),
                use_provider_icon: snap.account.use_provider_icon,
                icon: snap.account.icon.clone(),
                icon_blob_size,
                sync_window: snap.account.sync_window,
                sync_interval: snap.account.sync_interval,
                email_address: snap.account.email_address.clone(),
                provider_id: snap.account.provider_id.clone(),
                reply_to,
                bcc,
                connection: sanitize_connection_pins(&snap.account.connection, is_oauth),
                shared_password,
                oauth_binding,
                route: snap.account.route.clone(),
                has_dangerous_connection,
                certificate_pins_synced: true,
            };
            let secret_refs = account_secret_refs_from_snapshot(&snap);
            out.push((payload, secret_refs));
        }
        Ok(out)
    }

    pub(crate) fn export_account_offline_windows(
        &self,
    ) -> Result<Vec<(String, Option<crate::settings::OfflineWindow>)>, AppError> {
        let mut out = Vec::new();
        for id in self.account_ids()? {
            let backend = self.account_backend(&id)?.backend;
            if backend == MailBackend::Local {
                continue;
            }
            let raw: Option<String> = self.db.query_row(
                "SELECT offline_window FROM accounts WHERE id = ?1",
                [&id],
                |r| r.get(0),
            )?;
            let window = raw
                .as_deref()
                .map(|value| {
                    crate::settings::OfflineWindow::from_db_str(value)
                        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))
                })
                .transpose()?;
            out.push((id, window));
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
            let smtp_row: Option<(ConnectionConfig, String, bool)> = self
                .db
                .query_row(
                    "SELECT s.host, s.port, s.tls, s.username, p.secret_ref, s.trusted_certificate
                     FROM identity_smtp s
                     JOIN auth_profiles p ON p.id = s.auth_profile_id
                     WHERE s.identity_id = ?1",
                    [&id],
                    |r| {
                        let tls_str: String = r.get(2)?;
                        let tls = serde_json::from_str(&format!("\"{tls_str}\""))
                            .unwrap_or(TlsMode::Implicit);
                        let trusted_cert: Option<String> = r.get(5)?;
                        let dangerous = tls == TlsMode::Plaintext;
                        Ok((
                            ConnectionConfig {
                                host: r.get(0)?,
                                port: r.get(1)?,
                                tls,
                                username: r.get(3)?,
                                trusted_certificate: sanitize_mail_pin(
                                    trusted_cert.as_deref(),
                                    tls,
                                    false,
                                ),
                            },
                            r.get::<_, String>(4)?,
                            dangerous,
                        ))
                    },
                )
                .optional()?;
            let (smtp, secret_ref, has_dangerous_connection) = match smtp_row {
                Some((cfg, sref, dangerous)) => (Some(cfg), Some(sref), dangerous),
                None => (None, None, false),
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
                    has_dangerous_connection,
                    certificate_pins_synced: true,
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

    pub(crate) fn export_synced_reply_signature_bindings(
        &self,
    ) -> Result<Vec<SyncedSignatureBindingPayload>, AppError> {
        let mut out = Vec::new();
        if let Some((mode, sig_id)) = self
            .db
            .query_row(
                "SELECT mode, signature_id FROM signature_reply_default WHERE id = 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?
        {
            out.push(SyncedSignatureBindingPayload {
                scope: "global".to_owned(),
                target_id: "default".to_owned(),
                mode,
                signature_id: sig_id,
            });
        }
        let mut acct_stmt = self
            .db
            .prepare("SELECT account_id, mode, signature_id FROM account_reply_signatures")?;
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
            .prepare("SELECT identity_id, mode, signature_id FROM identity_reply_signatures")?;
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
            "SELECT id, name, subject, to_addresses, cc_addresses, bcc_addresses, body_html, body_text, sort_order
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
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut out = Vec::new();
        for (id, name, subject, to_raw, cc_raw, bcc_raw, body_html, body_text, sort_order) in rows {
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
                to: super::decode(&to_raw)?,
                cc: super::decode(&cc_raw)?,
                bcc: super::decode(&bcc_raw)?,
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

    pub(crate) fn export_synced_message_tags(
        &self,
    ) -> Result<Vec<SyncedMessageTagPayload>, AppError> {
        let backends = self.account_backend_map()?;
        let mut stmt = self.db.prepare(
            "SELECT account_id,mailbox_source_id,archive_key,tag_id FROM message_tags
            ORDER BY account_id,mailbox_source_id,archive_key,tag_id",
        )?;
        let mut rows = stmt.query([])?;
        let mut groups = BTreeMap::<_, std::collections::BTreeSet<String>>::new();
        while let Some(row) = rows.next()? {
            let (account, source, key, tag) = (
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            );
            if backends
                .get(&account)
                .is_none_or(|b| b.backend == MailBackend::Local)
            {
                continue;
            }
            let header = if let Some(header) = key.strip_prefix("m:") {
                let Some(owner) =
                    super::organization::portable_owner(&self.db, &account, &source, header)?
                else {
                    continue;
                };
                if self.db.prepare_cached("SELECT EXISTS(SELECT 1 FROM organization_decisions
                    WHERE account_id=?1 AND mailbox_source_id=?2 AND archive_key=?3 AND item='tag:'||?4 AND removed=1)")?
                    .query_row(params![account,source,owner,tag],|r|r.get::<_,bool>(0))?{continue;}
                header.to_owned()
            } else {
                let Some(header) =
                    super::organization::portable_header(&self.db, &account, &source, &key)?
                else {
                    continue;
                };
                header
            };
            groups.entry((account, header)).or_default().insert(tag);
        }
        Ok(groups
            .into_iter()
            .map(|((account_id, message_id), tags)| SyncedMessageTagPayload {
                account_id,
                message_id,
                tag_ids: tags.into_iter().collect(),
            })
            .collect())
    }

    pub(crate) fn export_synced_sender_rules(
        &self,
    ) -> Result<Vec<SyncedSenderRulePayload>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT address, is_priority, is_blocked, category_override, show_in_main_list
             FROM sender_rules ORDER BY address",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let raw_cat: Option<String> = r.get(3)?;
                let category_override = raw_cat.as_deref().and_then(MailCategory::from_db_str);
                Ok(SyncedSenderRulePayload {
                    address: r.get(0)?,
                    is_priority: r.get::<_, i64>(1)? != 0,
                    is_blocked: r.get::<_, i64>(2)? != 0,
                    category_override,
                    show_in_main_list: r.get::<_, i64>(4)? != 0,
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
    /// - Preserves valid 64-hex SHA-256 `trusted_certificate` pins on encrypted
    ///   non-OAuth endpoints from authenticated E2EE sync/backup payloads
    ///   (`certificate_pins_synced == true`), and preserves existing local pins
    ///   per `(host, port, tls)` / `https://` URL endpoint when reading legacy
    ///   (`certificate_pins_synced == false`) records.
    /// - Strips invalid pins and any pin on OAuth or plaintext endpoints.
    /// - For plaintext connections (`TlsMode::Plaintext`, `http://` EWS), leaves
    ///   `trusted_endpoints_json` without that endpoint until confirmed on THIS
    ///   device (`CredentialTrust::NeedsConfirmation`).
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

        let server_changed = existing.as_ref().is_some_and(|ex| {
            let ex_oauth = ex.profiles.iter().find_map(|p| p.oauth.as_ref());
            ex.account.connection.backend() != backend
                || connection_primary_host(
                    &ex.account.connection,
                    ex_oauth,
                    ex.graph_base_url.as_deref(),
                ) != connection_primary_host(
                    &payload.connection,
                    payload.oauth_binding.as_ref(),
                    None,
                )
        });
        let existing_source_id = existing
            .as_ref()
            .filter(|_| !server_changed)
            .map(|s| s.account.mailbox_source_id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let is_oauth = payload.oauth_binding.is_some();
        let sanitized = sanitize_connection_pins(&payload.connection, is_oauth);
        let effective_conn = if payload.certificate_pins_synced {
            sanitized
        } else {
            merge_legacy_local_pins(
                sanitized,
                existing.as_ref().map(|ex| &ex.account.connection),
                is_oauth,
            )
        };

        let bcc_json = encode(&payload.bcc)?;
        let sync_window = payload.sync_window.map(SyncWindow::as_db_str);
        let sync_interval = payload
            .sync_interval
            .map(crate::settings::SyncInterval::as_db_str);

        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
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
                payload.icon.as_ref(),
                payload.icon_blob_size,
                sync_window,
                sync_interval,
                &payload.email_address,
                payload.provider_id.as_deref(),
                &existing_source_id,
                payload.reply_to.as_deref(),
                &bcc_json,
                backend,
                now,
            )?;

            // Preserve POP3 server capabilities and one-time initial-sync stamp
            // across synced profile updates on the same POP3 server.
            let pop3_probe = if server_changed {
                None
            } else {
                Storage::pop3_probe_in(&tx, &payload.id)?
            };
            let pop3_initial_sync = if server_changed {
                None
            } else {
                Storage::pop3_initial_sync_completed_at_in(&tx, &payload.id)?
            };

            // Snapshot existing account-level secret refs so any dropped ref is
            // queued for safe Keychain GC instead of leaking.
            let previous_secret_refs: Vec<String> = existing
                .as_ref()
                .map(|ex| {
                    let mut refs: Vec<String> =
                        ex.profiles.iter().map(|p| p.secret_ref.clone()).collect();
                    if let Some(ps) = &ex.proxy_secret {
                        refs.push(ps.secret_ref.clone());
                    }
                    refs
                })
                .unwrap_or_default();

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
                "DELETE FROM graph_connections WHERE account_id = ?1",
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
            let mut retained_secret_refs: Vec<String> = Vec::new();

            let (recv_secret_ref, submit_secret_ref) = match &effective_conn {
                MailConnection::ImapSmtp { imap, smtp } => {
                    let (imap_pid, imap_sref, imap_old_trust) = existing_receive_ref
                        .unwrap_or_else(|| {
                            (
                                Uuid::new_v4().to_string(),
                                make_secret_ref(&payload.id),
                                Vec::new(),
                            )
                        });
                    let imap_ep = TrustEndpoint::mail("imap", imap);
                    let smtp_ep = TrustEndpoint::mail("smtp", smtp);
                    let imap_dangerous = imap.tls == TlsMode::Plaintext;
                    let smtp_dangerous = smtp.tls == TlsMode::Plaintext;

                    if let Some(oauth) = &payload.oauth_binding {
                        let oauth_json = encode(oauth)?;
                        let trust = resolve_profile_trust(
                            vec![(imap_ep, imap_dangerous), (smtp_ep, smtp_dangerous)],
                            &imap_old_trust,
                        );
                        tx.execute(
                        "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                         VALUES (?1,?2,'oauth2',1,1,?3,?4,?5)",
                        params![imap_pid, payload.id, imap_sref, encode(&trust)?, oauth_json],
                    )?;
                        // Seed trusted OAuth client registration (built-in or reconstructed
                        // Gmail BYO policy) so synced OAuth accounts never fail with
                        // StorageUnavailable before re-sign-in.
                        if let Ok(registration) =
                            crate::providers::oauth::reconstruct_trusted_registration(
                                &oauth.provider_id,
                                &oauth.client_registration_id,
                                &oauth.client_id,
                            )
                        {
                            tx.execute(
                            "INSERT INTO oauth_client_registrations(id,provider_id,configuration_json)
                             VALUES (?1,?2,?3)
                             ON CONFLICT(id) DO UPDATE SET configuration_json=excluded.configuration_json
                             WHERE provider_id=excluded.provider_id",
                            params![
                                registration.registration_id,
                                registration.id,
                                encode(&registration)?
                            ],
                        )?;
                        }
                        retained_secret_refs.push(imap_sref);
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
                        let trust = resolve_profile_trust(
                            vec![(imap_ep, imap_dangerous), (smtp_ep, smtp_dangerous)],
                            &imap_old_trust,
                        );
                        tx.execute(
                        "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                         VALUES (?1,?2,'password',1,1,?3,?4,NULL)",
                        params![imap_pid, payload.id, imap_sref, encode(&trust)?],
                    )?;
                        retained_secret_refs.push(imap_sref.clone());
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
                        let imap_trust =
                            resolve_profile_trust(vec![(imap_ep, imap_dangerous)], &imap_old_trust);
                        let smtp_trust =
                            resolve_profile_trust(vec![(smtp_ep, smtp_dangerous)], &smtp_old_trust);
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
                        retained_secret_refs.push(imap_sref.clone());
                        retained_secret_refs.push(smtp_sref.clone());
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
                    let ews_ep = TrustEndpoint::ews(ews)?;
                    let ews_dangerous = ews_ep.tls == Some(TlsMode::Plaintext);
                    let trust = resolve_profile_trust(vec![(ews_ep, ews_dangerous)], &old_trust);
                    tx.execute(
                    "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                     VALUES (?1,?2,'password',1,1,?3,?4,NULL)",
                    params![pid, payload.id, sref, encode(&trust)?],
                )?;
                    retained_secret_refs.push(sref.clone());
                    tx.execute(
                    "INSERT INTO ews_connections(account_id,url,username,auth_profile_id,trusted_certificate)
                     VALUES (?1,?2,?3,?4,?5)",
                    params![payload.id, ews.url, ews.username, pid, ews.trusted_certificate],
                )?;
                    (Some(sref), None)
                }
                MailConnection::Pop3 { pop3, smtp, .. } => {
                    let (pop3_pid, pop3_sref, pop3_old_trust) = existing_receive_ref
                        .unwrap_or_else(|| {
                            (
                                Uuid::new_v4().to_string(),
                                make_secret_ref(&payload.id),
                                Vec::new(),
                            )
                        });
                    let pop3_dangerous = pop3.tls == TlsMode::Plaintext;
                    let pop3_trust = resolve_profile_trust(
                        vec![(TrustEndpoint::pop3(pop3), pop3_dangerous)],
                        &pop3_old_trust,
                    );
                    tx.execute(
                    "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                     VALUES (?1,?2,'password',1,1,?3,?4,NULL)",
                    params![pop3_pid, payload.id, pop3_sref, encode(&pop3_trust)?],
                )?;
                    retained_secret_refs.push(pop3_sref.clone());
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
                        let smtp_dangerous = smtp_cfg.tls == TlsMode::Plaintext;
                        let trust = resolve_profile_trust(
                            vec![(TrustEndpoint::mail("smtp", smtp_cfg), smtp_dangerous)],
                            &old_trust,
                        );
                        tx.execute(
                        "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                         VALUES (?1,?2,'password',1,1,?3,?4,NULL)",
                        params![pid, payload.id, sref, encode(&trust)?],
                    )?;
                        retained_secret_refs.push(sref.clone());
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
                            probe: pop3_probe,
                            initial_sync_completed_at: pop3_initial_sync.as_deref(),
                        },
                    )?;
                    Storage::ensure_pop3_folders(&tx, &payload.id, &existing_source_id)?;
                    (Some(pop3_sref), smtp_sref)
                }
                MailConnection::Graph { .. } => {
                    let (pid, sref, _old_trust) = existing_receive_ref.unwrap_or_else(|| {
                        (
                            Uuid::new_v4().to_string(),
                            make_secret_ref(&payload.id),
                            Vec::new(),
                        )
                    });
                    let oauth = payload
                        .oauth_binding
                        .as_ref()
                        .ok_or_else(|| AppError::new(ErrorCode::SyncCorruptData))?;
                    let base_url_str = crate::providers::oauth::authoritative_graph_base_url(oauth)
                        .unwrap_or_else(|| crate::providers::microsoft::GRAPH_BASE_URL.to_owned());
                    let parsed_url = url::Url::parse(&base_url_str)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let trust = vec![TrustEndpoint::graph(&parsed_url, &payload.email_address)];
                    tx.execute(
                        "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                         VALUES (?1,?2,'oauth2',1,1,?3,?4,?5)",
                        params![pid, payload.id, sref, encode(&trust)?, encode(oauth)?],
                    )?;
                    if let Ok(registration) =
                        crate::providers::oauth::reconstruct_trusted_registration(
                            &oauth.provider_id,
                            &oauth.client_registration_id,
                            &oauth.client_id,
                        )
                    {
                        tx.execute(
                            "INSERT INTO oauth_client_registrations(id,provider_id,configuration_json)
                             VALUES (?1,?2,?3)
                             ON CONFLICT(id) DO UPDATE SET configuration_json=excluded.configuration_json
                             WHERE provider_id=excluded.provider_id",
                            params![
                                registration.registration_id,
                                registration.id,
                                encode(&registration)?
                            ],
                        )?;
                    }
                    retained_secret_refs.push(sref);
                    tx.execute(
                        "INSERT INTO graph_connections(account_id,base_url,auth_profile_id)
                         VALUES (?1,?2,?3)",
                        params![payload.id, base_url_str, pid],
                    )?;
                    // OAuth tokens are never synced.
                    (None, None)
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
                    let (username, sref, generation, trust_json) =
                        if let Some(auth) = authentication {
                            let sref =
                                existing_proxy_ref.unwrap_or_else(|| make_secret_ref(&payload.id));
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

            if let Some(ps) = &proxy_secret_ref {
                retained_secret_refs.push(ps.clone());
            }
            for old_ref in previous_secret_refs {
                if !retained_secret_refs.contains(&old_ref) {
                    tx.execute(
                        "INSERT OR IGNORE INTO secret_gc(secret_ref, account_id) VALUES (?1, ?2)",
                        params![old_ref, payload.id],
                    )?;
                }
            }

            tx.commit()?;
            Ok((recv_secret_ref, submit_secret_ref, proxy_secret_ref))
        })
    }

    pub(crate) fn apply_synced_identity(
        &mut self,
        payload: &SyncedIdentityPayload,
        now: &str,
    ) -> Result<Option<String>, AppError> {
        if !self.account_exists(&payload.account_id)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let is_default = payload.is_default && !payload.is_wildcard;
        let bcc_json = encode(&payload.bcc)?;
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;

            // If `payload.id` already exists under a different account, retire its
            // old alias SMTP profile cleanly before reassigning `account_id`.
            let existing_acct: Option<String> = tx
                .query_row(
                    "SELECT account_id FROM sender_identities WHERE id = ?1",
                    [&payload.id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(old_acct) = existing_acct.as_deref()
                && old_acct != payload.account_id
            {
                Self::retire_alias_smtp(&tx, &payload.id)?;
            }

            // Handle natural-key collision `(account_id, lower(address))` when two
            // devices independently created the same alias with different UUIDs.
            let mut carried_sent_folder: Option<String> = None;
            let mut carried_sig: Option<(String, Option<String>)> = None;
            let mut carried_reply_sig: Option<(String, Option<String>)> = None;
            let mut carried_tmpls: Vec<(String, String, Option<String>)> = Vec::new();
            let dup_row: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT id, sent_folder FROM sender_identities
                 WHERE account_id = ?1 AND lower(address) = lower(?2) AND id <> ?3",
                    params![payload.account_id, payload.address, payload.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((dup_id, dup_sent_folder)) = dup_row {
                carried_sent_folder = dup_sent_folder;
                carried_sig = tx
                    .query_row(
                        "SELECT mode, signature_id FROM identity_signatures WHERE identity_id = ?1",
                        [&dup_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                carried_reply_sig = tx
                    .query_row(
                        "SELECT mode, signature_id FROM identity_reply_signatures WHERE identity_id = ?1",
                        [&dup_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                {
                    let mut stmt = tx.prepare(
                    "SELECT kind, mode, template_id FROM identity_templates WHERE identity_id = ?1",
                )?;
                    carried_tmpls = stmt
                        .query_map([&dup_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                }
                Self::retire_alias_smtp(&tx, &dup_id)?;
                tx.execute("DELETE FROM sender_identities WHERE id = ?1", [&dup_id])?;
                tx.execute(
                    "DELETE FROM e2ee_sync_records WHERE record_key = ?1",
                    [format!("{}:{}", record_kinds::SENDER_IDENTITY, dup_id)],
                )?;
            }

            if is_default {
                tx.execute(
                "UPDATE sender_identities SET is_default = 0 WHERE account_id = ?1 AND id <> ?2",
                params![payload.account_id, payload.id],
            )?;
            }
            tx.execute(
            "INSERT INTO sender_identities(
                 id, account_id, address, sender_name, reply_to, bcc, is_wildcard, hidden, is_default, sent_folder, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)
             ON CONFLICT(id) DO UPDATE SET
                 account_id = excluded.account_id,
                 address = excluded.address,
                 sender_name = excluded.sender_name,
                 reply_to = excluded.reply_to,
                 bcc = excluded.bcc,
                 is_wildcard = excluded.is_wildcard,
                 hidden = excluded.hidden,
                 is_default = excluded.is_default,
                 sent_folder = COALESCE(sender_identities.sent_folder, excluded.sent_folder),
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
                i64::from(is_default),
                carried_sent_folder,
                now,
            ],
        )?;

            if let Some((mode, sig_id)) = carried_sig {
                tx.execute(
                    "INSERT OR IGNORE INTO identity_signatures(identity_id, mode, signature_id)
                 VALUES (?1, ?2, ?3)",
                    params![payload.id, mode, sig_id],
                )?;
            }
            if let Some((mode, sig_id)) = carried_reply_sig {
                tx.execute(
                    "INSERT OR IGNORE INTO identity_reply_signatures(identity_id, mode, signature_id)
                 VALUES (?1, ?2, ?3)",
                    params![payload.id, mode, sig_id],
                )?;
            }
            for (kind, mode, tmpl_id) in carried_tmpls {
                tx.execute(
                    "INSERT OR IGNORE INTO identity_templates(identity_id, kind, mode, template_id)
                 VALUES (?1, ?2, ?3, ?4)",
                    params![payload.id, kind, mode, tmpl_id],
                )?;
            }

            struct ExistingIdentitySmtp {
                auth_profile_id: String,
                secret_ref: String,
                host: String,
                port: u16,
                tls: String,
                trusted_certificate: Option<String>,
                trust: Vec<TrustEndpoint>,
            }
            let existing_smtp: Option<ExistingIdentitySmtp> = tx
                .query_row(
                    "SELECT s.auth_profile_id, p.secret_ref, s.host, s.port, s.tls,
                        s.trusted_certificate, p.trusted_endpoints_json
                 FROM identity_smtp s JOIN auth_profiles p ON p.id = s.auth_profile_id
                 WHERE s.identity_id = ?1",
                    [&payload.id],
                    |r| {
                        let trust_json: String = r.get(6)?;
                        let trust: Vec<TrustEndpoint> =
                            serde_json::from_str(&trust_json).unwrap_or_default();
                        Ok(ExistingIdentitySmtp {
                            auth_profile_id: r.get(0)?,
                            secret_ref: r.get(1)?,
                            host: r.get(2)?,
                            port: r.get(3)?,
                            tls: r.get(4)?,
                            trusted_certificate: r.get(5)?,
                            trust,
                        })
                    },
                )
                .optional()?;

            let smtp_secret_ref = if let Some(smtp) = &payload.smtp {
                let mut effective_smtp = smtp.clone();
                effective_smtp.trusted_certificate = sanitize_mail_pin(
                    effective_smtp.trusted_certificate.as_deref(),
                    effective_smtp.tls,
                    false,
                );
                let (pid, sref, old_trust) = if let Some(prev) = existing_smtp {
                    if !payload.certificate_pins_synced
                        && effective_smtp.trusted_certificate.is_none()
                    {
                        let same_endpoint = prev
                            .host
                            .trim()
                            .eq_ignore_ascii_case(effective_smtp.host.trim())
                            && prev.port == effective_smtp.port
                            && prev.tls == tls_to_db(effective_smtp.tls);
                        if same_endpoint {
                            effective_smtp.trusted_certificate = sanitize_mail_pin(
                                prev.trusted_certificate.as_deref(),
                                effective_smtp.tls,
                                false,
                            );
                        }
                    }
                    (prev.auth_profile_id, prev.secret_ref, prev.trust)
                } else {
                    (
                        Uuid::new_v4().to_string(),
                        format!("mailx/{}/{}", payload.account_id, Uuid::new_v4()),
                        Vec::new(),
                    )
                };
                let ep = TrustEndpoint::mail("smtp", &effective_smtp);
                let ep_dangerous = effective_smtp.tls == TlsMode::Plaintext;
                let trust = resolve_profile_trust(vec![(ep, ep_dangerous)], &old_trust);
                tx.execute(
                "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json)
                 VALUES (?1,?2,'password',1,1,?3,?4,NULL)
                 ON CONFLICT(id) DO UPDATE SET
                     account_id = excluded.account_id,
                     secret_ref = excluded.secret_ref,
                     trusted_endpoints_json = excluded.trusted_endpoints_json",
                params![pid, payload.account_id, sref, encode(&trust)?],
            )?;
                tx.execute(
                "INSERT INTO identity_smtp(identity_id, account_id, host, port, tls, username, trusted_certificate, auth_profile_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(identity_id) DO UPDATE SET
                     account_id = excluded.account_id,
                     host = excluded.host,
                     port = excluded.port,
                     tls = excluded.tls,
                     username = excluded.username,
                     trusted_certificate = excluded.trusted_certificate,
                     auth_profile_id = excluded.auth_profile_id",
                params![
                    payload.id,
                    payload.account_id,
                    effective_smtp.host,
                    effective_smtp.port,
                    tls_to_db(effective_smtp.tls),
                    effective_smtp.username,
                    effective_smtp.trusted_certificate,
                    pid,
                ],
            )?;
                Some(sref)
            } else {
                Self::retire_alias_smtp(&tx, &payload.id)?;
                None
            };
            tx.commit()?;
            Ok(smtp_secret_ref)
        })
    }

    pub(crate) fn delete_synced_identity(&mut self, identity_id: &str) -> Result<(), AppError> {
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            Self::retire_alias_smtp(&tx, identity_id)?;
            tx.execute("DELETE FROM sender_identities WHERE id = ?1", [identity_id])?;
            tx.commit()?;
            Ok(())
        })
    }

    pub(crate) fn delete_synced_identity_dismissal(
        &self,
        account_id: &str,
        address: &str,
    ) -> Result<(), AppError> {
        self.db.execute(
            "DELETE FROM identity_suggestion_dismissals WHERE account_id = ?1 AND lower(address) = lower(?2)",
            params![account_id, address],
        )?;
        Ok(())
    }

    pub(crate) fn delete_synced_signature_binding(
        &self,
        scope: &str,
        target_id: &str,
    ) -> Result<(), AppError> {
        match scope {
            "account" => {
                self.db.execute(
                    "DELETE FROM account_signatures WHERE account_id = ?1",
                    [target_id],
                )?;
            }
            "identity" => {
                self.db.execute(
                    "DELETE FROM identity_signatures WHERE identity_id = ?1",
                    [target_id],
                )?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn delete_synced_reply_signature_binding(
        &self,
        scope: &str,
        target_id: &str,
    ) -> Result<(), AppError> {
        match scope {
            "global" => {
                self.db
                    .execute("DELETE FROM signature_reply_default WHERE id = 1", [])?;
            }
            "account" => {
                self.db.execute(
                    "DELETE FROM account_reply_signatures WHERE account_id = ?1",
                    [target_id],
                )?;
            }
            "identity" => {
                self.db.execute(
                    "DELETE FROM identity_reply_signatures WHERE identity_id = ?1",
                    [target_id],
                )?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn delete_synced_template_binding(
        &self,
        scope: &str,
        target_id: Option<&str>,
        kind: &str,
    ) -> Result<(), AppError> {
        match scope {
            "default" => {
                self.db
                    .execute("DELETE FROM template_defaults WHERE kind = ?1", [kind])?;
            }
            "account" => {
                if let Some(tid) = target_id {
                    self.db.execute(
                        "DELETE FROM account_templates WHERE account_id = ?1 AND kind = ?2",
                        params![tid, kind],
                    )?;
                }
            }
            "identity" => {
                if let Some(tid) = target_id {
                    self.db.execute(
                        "DELETE FROM identity_templates WHERE identity_id = ?1 AND kind = ?2",
                        params![tid, kind],
                    )?;
                }
            }
            _ => {}
        }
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

    pub(crate) fn apply_synced_reply_signature_binding(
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
            "global" => {
                let valid = matches!(
                    (payload.mode.as_str(), payload.signature_id.is_some()),
                    ("none", false) | ("specific", true)
                );
                if !valid {
                    return Err(AppError::validation("mode"));
                }
                self.db.execute(
                    "INSERT INTO signature_reply_default(id, mode, signature_id)
                     VALUES (1, ?1, ?2)
                     ON CONFLICT(id) DO UPDATE SET
                         mode = excluded.mode, signature_id = excluded.signature_id",
                    params![payload.mode, payload.signature_id],
                )?;
            }
            "account" => {
                if !self.account_exists(&payload.target_id)? {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                let valid = matches!(
                    (payload.mode.as_str(), payload.signature_id.is_some()),
                    ("followGlobal" | "sameAsNew" | "none", false) | ("specific", true)
                );
                if !valid {
                    return Err(AppError::validation("mode"));
                }
                self.db.execute(
                    "INSERT INTO account_reply_signatures(account_id, mode, signature_id)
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
                let valid = matches!(
                    (payload.mode.as_str(), payload.signature_id.is_some()),
                    ("followAccount" | "sameAsNew" | "none", false) | ("specific", true)
                );
                if !valid {
                    return Err(AppError::validation("mode"));
                }
                self.db.execute(
                    "INSERT INTO identity_reply_signatures(identity_id, mode, signature_id)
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
        let mut remaining = crate::drafts::validate::MAX_RECIPIENTS;
        let mut seen = std::collections::HashSet::new();
        let mut clean_bucket =
            |list: &[crate::mail::MailAddress]| -> Vec<crate::mail::MailAddress> {
                let mut out = Vec::new();
                for entry in list {
                    if remaining == 0 {
                        break;
                    }
                    let Some(cleaned) = crate::drafts::validate::clean_address(entry) else {
                        continue;
                    };
                    if seen.insert(cleaned.address.to_ascii_lowercase()) {
                        out.push(cleaned);
                        remaining -= 1;
                    }
                }
                out
            };
        let to = clean_bucket(&payload.to);
        let cc = clean_bucket(&payload.cc);
        let bcc = clean_bucket(&payload.bcc);
        let to_json = super::encode(&to)?;
        let cc_json = super::encode(&cc)?;
        let bcc_json = super::encode(&bcc)?;
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO templates(id, name, subject, to_addresses, cc_addresses, bcc_addresses, body_html, body_text, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name,
                 subject = excluded.subject,
                 to_addresses = excluded.to_addresses,
                 cc_addresses = excluded.cc_addresses,
                 bcc_addresses = excluded.bcc_addresses,
                 body_html = excluded.body_html,
                 body_text = excluded.body_text,
                 sort_order = excluded.sort_order,
                 updated_at = excluded.updated_at",
            params![
                payload.id,
                payload.name,
                payload.subject,
                to_json,
                cc_json,
                bcc_json,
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
        &mut self,
        payload: &SyncedMailTagPayload,
        now: &str,
    ) -> Result<(), AppError> {
        let name = payload.name.trim();
        let color = payload.color.trim().to_ascii_lowercase();
        let valid_uuid = Uuid::parse_str(&payload.id).is_ok() && payload.id.len() == 36;
        let valid_name = !name.is_empty() && name.chars().count() <= 64 && name.len() <= 64;
        let valid_color = color.len() == 7
            && color.starts_with('#')
            && color[1..]
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !valid_uuid || !valid_name || !valid_color {
            return Err(AppError::new(ErrorCode::SyncCorruptData));
        }

        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO mail_tags(id, name, color, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name,
                 color = excluded.color,
                 sort_order = excluded.sort_order,
                 updated_at = excluded.updated_at",
            params![payload.id, name, color, payload.sort_order, now],
        )?;

        // Merge any duplicate local tag with the same case-insensitive name but
        // a different UUID so `update_mail_tag`'s uniqueness check never fails.
        let mut stmt = tx.prepare("SELECT id, name FROM mail_tags WHERE id <> ?1")?;
        let dup_ids: Vec<String> = stmt
            .query_map([&payload.id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .filter_map(|r| r.ok())
            .filter(|(_, existing_name)| existing_name.to_lowercase() == name.to_lowercase())
            .map(|(id, _)| id)
            .collect();
        drop(stmt);

        for dup_id in dup_ids {
            tx.execute(
                "INSERT OR IGNORE INTO message_tags(account_id, mailbox_source_id, archive_key, tag_id, created_at)
                 SELECT account_id, mailbox_source_id, archive_key, ?1, created_at
                 FROM message_tags WHERE tag_id = ?2",
                params![payload.id, dup_id],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO mail_rule_tags(rule_id, tag_id)
                 SELECT rule_id, ?1 FROM mail_rule_tags WHERE tag_id = ?2",
                params![payload.id, dup_id],
            )?;
            tx.execute("DELETE FROM mail_tags WHERE id = ?1", [&dup_id])?;
            tx.execute(
                "DELETE FROM e2ee_sync_records WHERE record_key = ?1",
                [format!("{}:{}", record_kinds::MAIL_TAG, dup_id)],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    pub(crate) fn delete_synced_mail_tag(&self, id: &str) -> Result<(), AppError> {
        self.db
            .execute("DELETE FROM mail_tags WHERE id = ?1", [id])?;
        Ok(())
    }

    pub(crate) fn apply_synced_message_tag(
        &mut self,
        payload: &SyncedMessageTagPayload,
        now: &str,
    ) -> Result<(), AppError> {
        let message_id = payload.message_id.trim();
        if message_id.is_empty() {
            return Ok(());
        }
        let backend = self.account_backend(&payload.account_id)?.backend;
        if backend == MailBackend::Local {
            return Ok(());
        }
        let Some(mailbox_source_id): Option<String> = self
            .db
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [&payload.account_id],
                |r| r.get(0),
            )
            .optional()?
        else {
            return Err(AppError::new(ErrorCode::NotFound));
        };

        let archive_key = super::organization::portable_owner(
            &self.db,
            &payload.account_id,
            &mailbox_source_id,
            message_id,
        )?
        .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let mut valid_tag_ids = Vec::new();
        let mut seen_tags = std::collections::HashSet::new();
        for raw_tag_id in &payload.tag_ids {
            if !seen_tags.insert(raw_tag_id.as_str()) {
                continue;
            }
            let exists: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM mail_tags WHERE id = ?1)",
                [raw_tag_id],
                |r| r.get(0),
            )?;
            if exists {
                valid_tag_ids.push(raw_tag_id.clone());
                continue;
            }
            let tombstoned: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM e2ee_sync_records WHERE kind = 'mail_tag' AND record_id = ?1 AND deleted = 1)",
                [raw_tag_id],
                |r| r.get(0),
            )?;
            if !tombstoned {
                // Defer to pending instead of silently narrowing the binding set,
                // which would otherwise tick a new HLC and overwrite remote tags.
                return Err(AppError::new(ErrorCode::NotFound));
            }
        }

        let tx = self.db.transaction()?;
        Self::clear_portable_tags(
            &tx,
            &payload.account_id,
            &mailbox_source_id,
            &archive_key,
            message_id,
        )?;
        for tag_id in &valid_tag_ids {
            tx.execute(
                "INSERT OR IGNORE INTO message_tags(account_id, mailbox_source_id, archive_key, tag_id, created_at)
                 SELECT ?1, ?2, ?3, ?4, ?5 WHERE NOT EXISTS(SELECT 1 FROM organization_decisions
                    WHERE account_id=?1 AND mailbox_source_id=?2 AND archive_key=?3 AND item='tag:'||?4 AND local_only=1)",
                params![payload.account_id, mailbox_source_id, archive_key, tag_id, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn delete_synced_message_tag(
        &self,
        account_id: &str,
        message_id: &str,
    ) -> Result<(), AppError> {
        let trimmed = message_id.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let Some(source) = self
            .db
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id=?1",
                [account_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(());
        };
        if let Some(key) =
            super::organization::portable_owner(&self.db, account_id, &source, trimmed)?
        {
            Self::clear_portable_tags(&self.db, account_id, &source, &key, trimmed)?;
        }
        Ok(())
    }

    fn clear_portable_tags(
        db: &rusqlite::Connection,
        account: &str,
        source: &str,
        key: &str,
        header: &str,
    ) -> Result<(), AppError> {
        db.prepare_cached("DELETE FROM message_tags WHERE account_id=?1 AND mailbox_source_id=?2
            AND (archive_key='m:'||?4 OR (archive_key=?3 AND NOT EXISTS(SELECT 1 FROM organization_decisions
               WHERE account_id=?1 AND mailbox_source_id=?2 AND archive_key=?3 AND item='tag:'||message_tags.tag_id AND local_only=1)))")?
            .execute(params![account,source,key,header])?;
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
        let mut show_in_main_list = payload.show_in_main_list;
        if payload.is_blocked
            || payload
                .category_override
                .as_ref()
                .is_some_and(MailCategory::is_personal)
        {
            show_in_main_list = false;
        }
        if !payload.is_priority
            && !payload.is_blocked
            && payload.category_override.is_none()
            && !show_in_main_list
        {
            self.db
                .execute("DELETE FROM sender_rules WHERE address = ?1", [&addr])?;
            return Ok(());
        }
        self.db.execute(
            "INSERT INTO sender_rules(address, is_priority, is_blocked, category_override, show_in_main_list, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(address) DO UPDATE SET
                 is_priority = excluded.is_priority,
                 is_blocked = excluded.is_blocked,
                 category_override = excluded.category_override,
                 show_in_main_list = excluded.show_in_main_list,
                 updated_at = excluded.updated_at",
            params![
                addr,
                i64::from(payload.is_priority),
                i64::from(payload.is_blocked),
                payload
                    .category_override
                    .as_ref()
                    .map(MailCategory::as_db_str),
                i64::from(show_in_main_list),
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

    pub(crate) fn export_synced_contact_groups(
        &self,
    ) -> Result<Vec<SyncedContactGroupPayload>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT id, name, sort_order FROM contact_groups
             WHERE book_id = ?1
             ORDER BY sort_order ASC, id ASC",
        )?;
        Ok(stmt
            .query_map([crate::contacts::LOCAL_DEFAULT_BOOK_ID], |r| {
                Ok(SyncedContactGroupPayload {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    sort_order: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn apply_synced_contact_group(
        &mut self,
        payload: &SyncedContactGroupPayload,
        now: &str,
        now_ms: u64,
    ) -> Result<bool, AppError> {
        let book_id = crate::contacts::LOCAL_DEFAULT_BOOK_ID;
        let name = payload.name.trim();
        if payload.id.trim().is_empty()
            || name.is_empty()
            || name.chars().count() > crate::contacts::MAX_CONTACT_GROUP_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(AppError::new(ErrorCode::SyncCorruptData));
        }

        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO contact_groups(id, book_id, name, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name,
                 sort_order = excluded.sort_order,
                 updated_at = excluded.updated_at",
            params![payload.id, book_id, name, payload.sort_order, now],
        )?;

        // Merge any duplicate local group with the same case-insensitive name.
        let dup_ids: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT id, name FROM contact_groups WHERE book_id = ?1 AND id <> ?2")?;
            stmt.query_map(params![book_id, &payload.id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|(_, existing)| existing.to_lowercase() == name.to_lowercase())
            .map(|(id, _)| id)
            .collect()
        };
        let merged_duplicates = !dup_ids.is_empty();
        for dup_id in dup_ids {
            let affected_contacts: Vec<String> = {
                let mut cstmt =
                    tx.prepare("SELECT contact_id FROM contact_group_members WHERE group_id = ?1")?;
                cstmt
                    .query_map([&dup_id], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            tx.execute(
                "INSERT OR IGNORE INTO contact_group_members(group_id, contact_id, book_id, added_at)
                 SELECT ?1, contact_id, book_id, added_at
                 FROM contact_group_members WHERE group_id = ?2",
                params![payload.id, dup_id],
            )?;
            tx.execute("DELETE FROM contact_groups WHERE id = ?1", [&dup_id])?;
            // Keep a dirty tombstone for the superseded group ID and clear cached
            // payload hashes on affected contacts so re-collection ticks a fresh
            // HLC while preserving any existing dirty flag.
            tx.execute(
                "INSERT INTO e2ee_sync_records(
                     record_key, kind, record_id, hlc, deleted, deleted_at_ms, dirty, payload_hash
                 ) VALUES (?1, ?2, ?3, '', 1, ?4, 1, NULL)
                 ON CONFLICT(record_key) DO UPDATE SET
                     hlc = '',
                     deleted = 1,
                     deleted_at_ms = excluded.deleted_at_ms,
                     dirty = 1,
                     payload_hash = NULL",
                params![
                    format!("{}:{}", record_kinds::CONTACT_GROUP, dup_id),
                    record_kinds::CONTACT_GROUP,
                    &dup_id,
                    now_ms as i64,
                ],
            )?;
            for cid in affected_contacts {
                tx.execute(
                    "UPDATE e2ee_sync_records SET payload_hash = NULL
                     WHERE record_key = ?1 AND deleted = 0",
                    [format!("{}:{}", record_kinds::CONTACT, cid)],
                )?;
            }
        }

        tx.commit()?;
        Ok(merged_duplicates)
    }

    pub(crate) fn delete_synced_contact_group(&self, id: &str) -> Result<(), AppError> {
        self.db.execute(
            "DELETE FROM contact_groups WHERE id = ?1 AND book_id = ?2",
            params![id, crate::contacts::LOCAL_DEFAULT_BOOK_ID],
        )?;
        Ok(())
    }

    pub(crate) fn export_synced_contacts(&self) -> Result<Vec<SyncedContactPayload>, AppError> {
        let book_id = crate::contacts::LOCAL_DEFAULT_BOOK_ID;
        let mut stmt = self.db.prepare(
            "SELECT id, uid, display_name, company, title, phone, notes,
                    is_starred, source, vcard_extra
             FROM contacts
             WHERE book_id = ?1
             ORDER BY id ASC",
        )?;
        let mut contacts: Vec<SyncedContactPayload> = stmt
            .query_map([book_id], |r| {
                Ok(SyncedContactPayload {
                    id: r.get(0)?,
                    uid: r.get(1)?,
                    display_name: r.get(2)?,
                    emails: Vec::new(),
                    company: r.get(3)?,
                    title: r.get(4)?,
                    phone: r.get(5)?,
                    notes: r.get(6)?,
                    is_starred: r.get::<_, i64>(7)? != 0,
                    source: r.get(8)?,
                    group_ids: Vec::new(),
                    vcard_extra: r.get(9)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        if contacts.is_empty() {
            return Ok(contacts);
        }

        let mut emails_by_contact: std::collections::HashMap<
            String,
            Vec<SyncedContactEmailPayload>,
        > = std::collections::HashMap::new();
        {
            let mut estmt = self.db.prepare(
                "SELECT contact_id, address, label, is_primary
                 FROM contact_emails
                 WHERE book_id = ?1
                 ORDER BY is_primary DESC, position ASC, address ASC",
            )?;
            let rows = estmt.query_map([book_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    SyncedContactEmailPayload {
                        address: r.get(1)?,
                        label: r.get(2)?,
                        is_primary: r.get::<_, i64>(3)? != 0,
                    },
                ))
            })?;
            for row in rows {
                let (cid, email) = row?;
                emails_by_contact.entry(cid).or_default().push(email);
            }
        }

        let mut groups_by_contact: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        {
            let mut gstmt = self.db.prepare(
                "SELECT contact_id, group_id FROM contact_group_members
                 WHERE book_id = ?1
                 ORDER BY group_id ASC",
            )?;
            let rows = gstmt.query_map([book_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (cid, gid) = row?;
                groups_by_contact.entry(cid).or_default().push(gid);
            }
        }

        for contact in &mut contacts {
            if let Some(emails) = emails_by_contact.remove(&contact.id) {
                contact.emails = emails;
            }
            if let Some(gids) = groups_by_contact.remove(&contact.id) {
                contact.group_ids = gids;
            }
        }
        Ok(contacts)
    }

    pub(crate) fn apply_synced_contact(
        &mut self,
        payload: &SyncedContactPayload,
        now: &str,
        now_ms: u64,
    ) -> Result<bool, AppError> {
        let book_id = crate::contacts::LOCAL_DEFAULT_BOOK_ID;
        let display_name = payload.display_name.trim();
        if payload.id.trim().is_empty()
            || display_name.is_empty()
            || display_name.chars().count() > crate::contacts::MAX_CONTACT_DISPLAY_NAME_CHARS
            || display_name.chars().any(char::is_control)
            || payload.emails.is_empty()
            || payload.emails.len() > crate::contacts::MAX_CONTACT_EMAILS
        {
            return Err(AppError::new(ErrorCode::SyncCorruptData));
        }
        let clean_field =
            |raw: &str, max: usize, allow_newlines: bool| -> Result<String, AppError> {
                let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
                let trimmed = normalized.trim();
                let invalid = if allow_newlines {
                    trimmed
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t')
                } else {
                    trimmed.chars().any(char::is_control)
                };
                if trimmed.chars().count() > max || invalid {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
                Ok(trimmed.to_owned())
            };
        let company = clean_field(
            &payload.company,
            crate::contacts::MAX_CONTACT_FIELD_CHARS,
            false,
        )?;
        let title = clean_field(
            &payload.title,
            crate::contacts::MAX_CONTACT_FIELD_CHARS,
            false,
        )?;
        let phone = clean_field(
            &payload.phone,
            crate::contacts::MAX_CONTACT_FIELD_CHARS,
            false,
        )?;
        let notes = clean_field(
            &payload.notes,
            crate::contacts::MAX_CONTACT_NOTES_CHARS,
            true,
        )?;
        let mut vcard_extra = payload
            .vcard_extra
            .clone()
            .filter(|value| !value.trim().is_empty());
        if let Some(extra) = vcard_extra.as_deref()
            && (extra.len() > crate::contacts::MAX_VCARD_EXTRA_BYTES
                || serde_json::from_str::<Vec<String>>(extra).is_err())
        {
            return Err(AppError::new(ErrorCode::SyncCorruptData));
        }

        let mut normalized_emails = Vec::with_capacity(payload.emails.len());
        let mut seen_addrs = std::collections::HashSet::new();
        for email in &payload.emails {
            let Ok(addr) =
                crate::accounts::contacts::normalize_exact_sender_address(&email.address, "emails")
            else {
                return Err(AppError::new(ErrorCode::SyncCorruptData));
            };
            if seen_addrs.insert(addr.clone()) {
                normalized_emails.push(SyncedContactEmailPayload {
                    address: addr,
                    label: email
                        .label
                        .trim()
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(crate::contacts::MAX_CONTACT_EMAIL_LABEL_CHARS)
                        .collect(),
                    is_primary: email.is_primary,
                });
            }
        }
        if normalized_emails.is_empty() {
            return Err(AppError::new(ErrorCode::SyncCorruptData));
        }
        if let Some(idx) = normalized_emails.iter().position(|e| e.is_primary) {
            for (i, e) in normalized_emails.iter_mut().enumerate() {
                e.is_primary = i == idx;
            }
        } else {
            normalized_emails[0].is_primary = true;
        }

        let source = crate::contacts::ContactSource::from_db_str(&payload.source)
            .unwrap_or(crate::contacts::ContactSource::Manual)
            .as_db_str();
        let uid = if payload.uid.trim().is_empty() {
            payload.id.as_str()
        } else {
            payload.uid.trim()
        };

        let tx = self.db.transaction()?;

        // Resolve natural-key collisions (same email or same uid owned by another local UUID).
        let mut superseded_ids: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        for email in &normalized_emails {
            if let Some(owner_id) = tx
                .query_row(
                    "SELECT contact_id FROM contact_emails WHERE book_id = ?1 AND address = ?2",
                    params![book_id, &email.address],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                && owner_id != payload.id
            {
                superseded_ids.insert(owner_id);
            }
        }
        if let Some(uid_owner) = tx
            .query_row(
                "SELECT id FROM contacts WHERE book_id = ?1 AND uid = ?2",
                params![book_id, uid],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            && uid_owner != payload.id
        {
            superseded_ids.insert(uid_owner);
        }
        let mut merged_company = company;
        let mut merged_title = title;
        let mut merged_phone = phone;
        let mut merged_notes = notes;
        let mut merged_is_starred = payload.is_starred;
        let mut merged_group_ids: Vec<String> = payload.group_ids.clone();
        let merged_duplicates = !superseded_ids.is_empty();
        for dup_id in &superseded_ids {
            // Merge the superseded local contact into the incoming one so notes,
            // extra emails, star state and group memberships are never lost.
            let dup: Option<(String, String, String, String, i64, Option<String>)> = tx
                .query_row(
                    "SELECT company, title, phone, notes, is_starred, vcard_extra
                     FROM contacts WHERE id = ?1 AND book_id = ?2",
                    params![dup_id, book_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )
                .optional()?;
            if let Some((dup_company, dup_title, dup_phone, dup_notes, dup_starred, dup_extra)) =
                dup
            {
                if merged_company.is_empty() {
                    merged_company = dup_company.trim().to_owned();
                }
                if merged_title.is_empty() {
                    merged_title = dup_title.trim().to_owned();
                }
                if merged_phone.is_empty() {
                    merged_phone = dup_phone.trim().to_owned();
                }
                if merged_notes.is_empty() {
                    merged_notes = dup_notes.trim().to_owned();
                }
                if dup_starred != 0 {
                    merged_is_starred = true;
                }
                if vcard_extra.is_none()
                    && let Some(extra) = dup_extra
                    && extra.len() <= crate::contacts::MAX_VCARD_EXTRA_BYTES
                    && serde_json::from_str::<Vec<String>>(&extra).is_ok()
                {
                    vcard_extra = Some(extra);
                }
            }
            let dup_emails: Vec<SyncedContactEmailPayload> = {
                let mut stmt = tx.prepare(
                    "SELECT address, label, is_primary FROM contact_emails
                     WHERE contact_id = ?1 ORDER BY is_primary DESC, position ASC, address ASC",
                )?;
                stmt.query_map([dup_id], |r| {
                    Ok(SyncedContactEmailPayload {
                        address: r.get(0)?,
                        label: r.get(1)?,
                        is_primary: r.get::<_, i64>(2)? != 0,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?
            };
            for mut email in dup_emails {
                if normalized_emails.len() >= crate::contacts::MAX_CONTACT_EMAILS {
                    break;
                }
                if normalized_emails
                    .iter()
                    .any(|existing| existing.address == email.address)
                {
                    continue;
                }
                email.is_primary = false;
                normalized_emails.push(email);
            }
            let dup_groups: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT group_id FROM contact_group_members
                     WHERE contact_id = ?1 ORDER BY group_id ASC",
                )?;
                stmt.query_map([dup_id], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for gid in dup_groups {
                if !merged_group_ids.contains(&gid) {
                    merged_group_ids.push(gid);
                }
            }
            tx.execute("DELETE FROM contact_emails WHERE contact_id = ?1", [dup_id])?;
            tx.execute(
                "DELETE FROM contact_group_members WHERE contact_id = ?1",
                [dup_id],
            )?;
            tx.execute("DELETE FROM contacts WHERE id = ?1", [dup_id])?;
            // Mark the superseded record deleted locally (even if it was created
            // offline and not yet tracked) so the stale remote copy is retired
            // on sync instead of being re-applied.
            tx.execute(
                "INSERT INTO e2ee_sync_records(
                     record_key, kind, record_id, hlc, deleted, deleted_at_ms, dirty, payload_hash
                 ) VALUES (?1, ?2, ?3, '', 1, ?4, 1, NULL)
                 ON CONFLICT(record_key) DO UPDATE SET
                     hlc = '',
                     deleted = 1,
                     deleted_at_ms = excluded.deleted_at_ms,
                     dirty = 1,
                     payload_hash = NULL",
                params![
                    format!("{}:{}", record_kinds::CONTACT, dup_id),
                    record_kinds::CONTACT,
                    dup_id,
                    now_ms as i64,
                ],
            )?;
        }

        tx.execute(
            "INSERT INTO contacts(
                id, book_id, uid, display_name, company, title, phone, notes,
                is_starred, source, vcard_extra, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)
             ON CONFLICT(id) DO UPDATE SET
                 uid = excluded.uid,
                 display_name = excluded.display_name,
                 company = excluded.company,
                 title = excluded.title,
                 phone = excluded.phone,
                 notes = excluded.notes,
                 is_starred = excluded.is_starred,
                 source = excluded.source,
                 vcard_extra = excluded.vcard_extra,
                 updated_at = excluded.updated_at",
            params![
                payload.id,
                book_id,
                uid,
                display_name,
                &merged_company,
                &merged_title,
                &merged_phone,
                &merged_notes,
                i64::from(merged_is_starred),
                source,
                vcard_extra.as_deref(),
                now,
            ],
        )?;
        tx.execute(
            "DELETE FROM contact_emails WHERE contact_id = ?1",
            [&payload.id],
        )?;
        for (pos, email) in normalized_emails.iter().enumerate() {
            tx.execute(
                "INSERT INTO contact_emails(contact_id, book_id, address, label, is_primary, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    &payload.id,
                    book_id,
                    &email.address,
                    &email.label,
                    i64::from(email.is_primary),
                    pos as i64,
                ],
            )?;
            tx.execute(
                "DELETE FROM contact_suggestion_suppressions WHERE address = ?1",
                [&email.address],
            )?;
        }

        tx.execute(
            "DELETE FROM contact_group_members WHERE contact_id = ?1",
            [&payload.id],
        )?;
        for gid in &merged_group_ids {
            let group_exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM contact_groups WHERE id = ?1 AND book_id = ?2)",
                params![gid, book_id],
                |r| r.get(0),
            )?;
            if group_exists {
                tx.execute(
                    "INSERT OR IGNORE INTO contact_group_members(group_id, contact_id, book_id, added_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![gid, &payload.id, book_id, now],
                )?;
            }
        }

        tx.commit()?;
        Ok(merged_duplicates)
    }

    pub(crate) fn delete_synced_contact(&self, id: &str) -> Result<(), AppError> {
        self.db.execute(
            "DELETE FROM contacts WHERE id = ?1 AND book_id = ?2",
            params![id, crate::contacts::LOCAL_DEFAULT_BOOK_ID],
        )?;
        Ok(())
    }

    pub(crate) fn remote_folder_by_id(
        &self,
        folder_id: &str,
    ) -> Result<Option<(String, String)>, AppError> {
        let row: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT f.account_id, f.remote_name
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id
                   AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1 AND f.origin = 'remote'",
                [folder_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            Some((account_id, remote_name))
                if self
                    .account_backend(&account_id)
                    .ok()
                    .is_some_and(|b| b.backend != MailBackend::Local) =>
            {
                Ok(Some((account_id, remote_name)))
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn local_remote_folder_id(
        &self,
        account_id: &str,
        remote_name: &str,
    ) -> Result<Option<String>, AppError> {
        if !self
            .account_backend(account_id)
            .ok()
            .is_some_and(|b| b.backend != MailBackend::Local)
        {
            return Ok(None);
        }
        Ok(self
            .db
            .query_row(
                "SELECT f.id
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id
                   AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.account_id = ?1 AND f.remote_name = ?2
                   AND f.origin = 'remote'",
                params![account_id, remote_name],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub(crate) fn export_synced_sent_folder_targets(
        &self,
    ) -> Result<Vec<SyncedSentFolderTargetPayload>, AppError> {
        let mut out = Vec::new();
        {
            let mut stmt = self.db.prepare(
                "SELECT a.id, f.remote_name
                 FROM accounts a
                 JOIN folders f ON f.id = a.sent_folder
                   AND f.account_id = a.id
                   AND f.mailbox_source_id = a.mailbox_source_id
                 WHERE a.sent_folder IS NOT NULL
                   AND f.origin = 'remote'
                 ORDER BY a.id ASC",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (account_id, remote_name) in rows {
                if self
                    .account_backend(&account_id)
                    .ok()
                    .is_some_and(|b| b.backend != MailBackend::Local)
                {
                    out.push(SyncedSentFolderTargetPayload {
                        scope: "account".to_owned(),
                        target_id: account_id,
                        remote_name,
                    });
                }
            }
        }
        {
            let mut stmt = self.db.prepare(
                "SELECT s.id, s.account_id, f.remote_name
                 FROM sender_identities s
                 JOIN accounts a ON a.id = s.account_id
                 JOIN folders f ON f.id = s.sent_folder
                   AND f.account_id = s.account_id
                   AND f.mailbox_source_id = a.mailbox_source_id
                 WHERE s.sent_folder IS NOT NULL
                   AND f.origin = 'remote'
                 ORDER BY s.id ASC",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (identity_id, account_id, remote_name) in rows {
                if self
                    .account_backend(&account_id)
                    .ok()
                    .is_some_and(|b| b.backend != MailBackend::Local)
                {
                    out.push(SyncedSentFolderTargetPayload {
                        scope: "identity".to_owned(),
                        target_id: identity_id,
                        remote_name,
                    });
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn apply_synced_sent_folder_target(
        &self,
        payload: &SyncedSentFolderTargetPayload,
    ) -> Result<(), AppError> {
        let resolve_eligible = |account_id: &str| -> Result<Option<String>, AppError> {
            if !self
                .account_backend(account_id)
                .ok()
                .is_some_and(|b| b.backend != MailBackend::Local)
            {
                return Ok(None);
            }
            Ok(self
                .db
                .query_row(
                    "SELECT f.id
                     FROM folders f
                     JOIN accounts a ON a.id = f.account_id
                       AND a.mailbox_source_id = f.mailbox_source_id
                     WHERE f.account_id = ?1 AND f.remote_name = ?2
                       AND f.origin = 'remote' AND f.selectable = 1
                       AND f.role NOT IN ('trash', 'junk')",
                    params![account_id, &payload.remote_name],
                    |r| r.get(0),
                )
                .optional()?)
        };
        match payload.scope.as_str() {
            "account" => {
                let Some(folder_id) = resolve_eligible(&payload.target_id)? else {
                    return Err(AppError::new(ErrorCode::NotFound));
                };
                self.db.execute(
                    "UPDATE accounts SET sent_folder = ?2 WHERE id = ?1",
                    params![&payload.target_id, &folder_id],
                )?;
            }
            "identity" => {
                let account_id: Option<String> = self
                    .db
                    .query_row(
                        "SELECT account_id FROM sender_identities WHERE id = ?1",
                        [&payload.target_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(account_id) = account_id else {
                    return Err(AppError::new(ErrorCode::NotFound));
                };
                let Some(folder_id) = resolve_eligible(&account_id)? else {
                    return Err(AppError::new(ErrorCode::NotFound));
                };
                self.db.execute(
                    "UPDATE sender_identities SET sent_folder = ?2 WHERE id = ?1",
                    params![&payload.target_id, &folder_id],
                )?;
            }
            _ => return Err(AppError::new(ErrorCode::SyncCorruptData)),
        }
        Ok(())
    }

    pub(crate) fn delete_synced_sent_folder_target(
        &self,
        scope: &str,
        target_id: &str,
    ) -> Result<(), AppError> {
        match scope {
            "account" => {
                self.db.execute(
                    "UPDATE accounts SET sent_folder = NULL WHERE id = ?1",
                    [target_id],
                )?;
            }
            "identity" => {
                self.db.execute(
                    "UPDATE sender_identities SET sent_folder = NULL WHERE id = ?1",
                    [target_id],
                )?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn export_synced_folder_role_overrides(
        &self,
    ) -> Result<Vec<SyncedFolderRoleOverridePayload>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT o.account_id, o.role, f.remote_name
             FROM account_folder_role_overrides o
             JOIN accounts a ON a.id = o.account_id
               AND a.mailbox_source_id = o.mailbox_source_id
             JOIN folders f ON f.id = o.folder_id
             WHERE f.origin = 'remote'
             ORDER BY o.account_id ASC, o.role ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SyncedFolderRoleOverridePayload {
                    account_id: r.get(0)?,
                    role: r.get(1)?,
                    remote_name: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter(|row| {
                self.account_backend(&row.account_id)
                    .ok()
                    .is_some_and(|b| b.backend != MailBackend::Local)
            })
            .collect())
    }

    fn parse_overridable_folder_role(role: &str) -> Option<crate::mail::FolderRole> {
        match role {
            "sent" => Some(crate::mail::FolderRole::Sent),
            "drafts" => Some(crate::mail::FolderRole::Drafts),
            "archive" => Some(crate::mail::FolderRole::Archive),
            "junk" => Some(crate::mail::FolderRole::Junk),
            "trash" => Some(crate::mail::FolderRole::Trash),
            _ => None,
        }
    }

    pub(crate) fn apply_synced_folder_role_override(
        &mut self,
        payload: &SyncedFolderRoleOverridePayload,
    ) -> Result<(), AppError> {
        let Some(role) = Self::parse_overridable_folder_role(&payload.role) else {
            return Err(AppError::new(ErrorCode::SyncCorruptData));
        };
        let Some(folder_id) =
            self.local_remote_folder_id(&payload.account_id, &payload.remote_name)?
        else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        match self.set_folder_role_override(&payload.account_id, role, Some(&folder_id)) {
            Ok(_) => Ok(()),
            Err(err) if err.code == ErrorCode::Unsupported => Ok(()),
            Err(err) => Err(err),
        }
    }

    pub(crate) fn delete_synced_folder_role_override(
        &mut self,
        account_id: &str,
        role_str: &str,
    ) -> Result<(), AppError> {
        let Some(role) = Self::parse_overridable_folder_role(role_str) else {
            return Ok(());
        };
        match self.set_folder_role_override(account_id, role, None) {
            Ok(_) => Ok(()),
            Err(err) if matches!(err.code, ErrorCode::NotFound | ErrorCode::Unsupported) => Ok(()),
            Err(err) => Err(err),
        }
    }

    pub(crate) fn export_synced_folder_prefs(
        &self,
    ) -> Result<Vec<SyncedFolderPrefPayload>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT f.account_id, f.remote_name, fp.pinned_position, fp.pinned_alias,
                    fp.hidden, fp.sync_paused, fp.sort_order
             FROM folder_preferences fp
             JOIN folders f ON f.id = fp.folder_id
             JOIN accounts a ON a.id = f.account_id
               AND a.mailbox_source_id = f.mailbox_source_id
             WHERE f.origin = 'remote'
               AND (fp.pinned_position IS NOT NULL
                    OR fp.pinned_alias IS NOT NULL
                    OR fp.hidden = 1
                    OR fp.sync_paused = 1
                    OR fp.sort_order IS NOT NULL)
             ORDER BY f.account_id ASC, f.remote_name ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SyncedFolderPrefPayload {
                    account_id: r.get(0)?,
                    remote_name: r.get(1)?,
                    pinned_position: r.get(2)?,
                    pinned_alias: r.get(3)?,
                    hidden: r.get::<_, i64>(4)? != 0,
                    sync_paused: r.get::<_, i64>(5)? != 0,
                    sort_order: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter(|row| {
                self.account_backend(&row.account_id)
                    .ok()
                    .is_some_and(|b| b.backend != MailBackend::Local)
            })
            .collect())
    }

    pub(crate) fn apply_synced_folder_pref(
        &self,
        payload: &SyncedFolderPrefPayload,
        now: &str,
    ) -> Result<(), AppError> {
        let Some(folder_id) =
            self.local_remote_folder_id(&payload.account_id, &payload.remote_name)?
        else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let pinned_position = payload.pinned_position.filter(|&v| v >= 0);
        let sort_order = payload.sort_order.filter(|&v| v >= 0);
        let pinned_alias = payload.pinned_alias.as_deref().and_then(|raw| {
            let trimmed = raw.trim();
            (!trimmed.is_empty() && raw.chars().count() <= 120).then(|| raw.to_owned())
        });
        let has_any = pinned_position.is_some()
            || pinned_alias.is_some()
            || payload.hidden
            || payload.sync_paused
            || sort_order.is_some();
        if !has_any {
            return self.delete_synced_folder_pref(&payload.account_id, &payload.remote_name, now);
        }
        // Explicitly preserve `keep_offline` on conflict: per-folder offline cache is device-local.
        self.db.execute(
            "INSERT INTO folder_preferences(
                folder_id, pinned_position, pinned_alias, hidden, sync_paused, sort_order, keep_offline, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)
             ON CONFLICT(folder_id) DO UPDATE SET
                pinned_position = excluded.pinned_position,
                pinned_alias = excluded.pinned_alias,
                hidden = excluded.hidden,
                sync_paused = excluded.sync_paused,
                sort_order = excluded.sort_order,
                updated_at = excluded.updated_at",
            params![
                folder_id,
                pinned_position,
                pinned_alias,
                i64::from(payload.hidden),
                i64::from(payload.sync_paused),
                sort_order,
                now,
            ],
        )?;
        Ok(())
    }

    pub(crate) fn delete_synced_folder_pref(
        &self,
        account_id: &str,
        remote_name: &str,
        now: &str,
    ) -> Result<(), AppError> {
        let Some(folder_id) = self.local_remote_folder_id(account_id, remote_name)? else {
            return Ok(());
        };
        self.db.execute(
            "UPDATE folder_preferences
             SET pinned_position = NULL, pinned_alias = NULL, hidden = 0,
                 sync_paused = 0, sort_order = NULL, updated_at = ?2
             WHERE folder_id = ?1",
            params![&folder_id, now],
        )?;
        self.db.execute(
            "DELETE FROM folder_preferences WHERE folder_id = ?1 AND keep_offline = 0",
            [&folder_id],
        )?;
        Ok(())
    }

    pub(crate) fn export_synced_contact_aggregations(
        &self,
    ) -> Result<Vec<SyncedContactAggregationPayload>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT address, sender_name_key, sender_name, custom_name, group_by_subject, exempt
             FROM contact_aggregations
             ORDER BY address ASC, sender_name_key ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SyncedContactAggregationPayload {
                    address: r.get(0)?,
                    sender_name_key: r.get(1)?,
                    sender_name: r.get(2)?,
                    custom_name: r.get(3)?,
                    group_by_subject: r.get::<_, i64>(4)? != 0,
                    exempt: r.get::<_, i64>(5)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub(crate) fn apply_synced_contact_aggregation(
        &self,
        payload: &SyncedContactAggregationPayload,
        now: &str,
    ) -> Result<(), AppError> {
        let address = payload.address.trim().to_ascii_lowercase();
        if address.is_empty() || !address.contains('@') {
            return Err(AppError::new(ErrorCode::SyncCorruptData));
        }
        let (sender_name_key, sender_name) = if payload.exempt || payload.sender_name_key.is_empty()
        {
            (String::new(), None)
        } else {
            let display = payload
                .sender_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| AppError::new(ErrorCode::SyncCorruptData))?;
            (payload.sender_name_key.clone(), Some(display))
        };
        let custom_name = if payload.exempt {
            None
        } else {
            payload
                .custom_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let group_by_subject = if payload.exempt {
            false
        } else {
            payload.group_by_subject
        };
        self.db.execute(
            "INSERT INTO contact_aggregations(
                address, sender_name_key, sender_name, custom_name, created_at, group_by_subject, exempt
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(address, sender_name_key) DO UPDATE SET
                sender_name = excluded.sender_name,
                custom_name = excluded.custom_name,
                group_by_subject = excluded.group_by_subject,
                exempt = excluded.exempt",
            params![
                address,
                sender_name_key,
                sender_name,
                custom_name,
                now,
                i64::from(group_by_subject),
                i64::from(payload.exempt),
            ],
        )?;
        Ok(())
    }

    pub(crate) fn delete_synced_contact_aggregation(
        &self,
        address: &str,
        sender_name_key: &str,
    ) -> Result<(), AppError> {
        self.db.execute(
            "DELETE FROM contact_aggregations WHERE address = ?1 AND sender_name_key = ?2",
            params![address, sender_name_key],
        )?;
        Ok(())
    }

    pub(crate) fn export_synced_contact_suppressions(&self) -> Result<Vec<String>, AppError> {
        let mut stmt = self
            .db
            .prepare("SELECT address FROM contact_suggestion_suppressions ORDER BY address ASC")?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub(crate) fn apply_synced_contact_suppression(
        &self,
        address: &str,
        now: &str,
    ) -> Result<(), AppError> {
        let normalized = address.trim().to_ascii_lowercase();
        let Some((local, domain)) = normalized.split_once('@') else {
            return Err(AppError::new(ErrorCode::SyncCorruptData));
        };
        if local.is_empty() || domain.is_empty() {
            return Err(AppError::new(ErrorCode::SyncCorruptData));
        }
        self.db.execute(
            "INSERT OR IGNORE INTO contact_suggestion_suppressions(address, created_at)
             VALUES (?1, ?2)",
            params![normalized, now],
        )?;
        Ok(())
    }

    pub(crate) fn delete_synced_contact_suppression(&self, address: &str) -> Result<(), AppError> {
        self.db.execute(
            "DELETE FROM contact_suggestion_suppressions WHERE address = ?1",
            [address],
        )?;
        Ok(())
    }

    pub(crate) fn export_synced_openpgp_keys(
        &self,
    ) -> Result<Vec<ExportedOpenPgpKeyRow>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT fingerprint, public_key, secret_key, secret_ref
             FROM openpgp_keys ORDER BY fingerprint ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let fp: String = r.get(0)?;
                let pub_key: Vec<u8> = r.get(1)?;
                let sec_key: Option<Vec<u8>> = r.get(2)?;
                let sec_ref: Option<String> = r.get(3)?;
                let secret = sec_key.zip(sec_ref);
                Ok((fp, pub_key, secret))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Replaces the stored secret key bytes AND secret_ref for an existing key
    /// row (used when syncing updated OpenPGP secret key signatures/revocations),
    /// returning the previous `secret_ref` so the caller can remove it from
    /// the local `SecretStore`.
    pub(crate) fn replace_synced_openpgp_secret_key(
        &mut self,
        fingerprint: &str,
        secret_key: &[u8],
        new_secret_ref: &str,
        now: &str,
    ) -> Result<Option<String>, AppError> {
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let previous_ref: Option<String> = db
                .query_row(
                    "SELECT secret_ref FROM openpgp_keys WHERE fingerprint = ?1",
                    [fingerprint],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            db.execute(
                "UPDATE openpgp_keys SET secret_key = ?2, secret_ref = ?3, updated_at = ?4
                 WHERE fingerprint = ?1",
                params![fingerprint, secret_key, new_secret_ref, now],
            )?;
            Ok(previous_ref)
        })
    }

    pub(crate) fn export_synced_openpgp_sender_keys(
        &self,
    ) -> Result<Vec<SyncedOpenPgpSenderKeyPayload>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT address, fingerprint, encrypt_by_default, sign_by_default
             FROM openpgp_sender_keys ORDER BY address ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SyncedOpenPgpSenderKeyPayload {
                    address: r.get(0)?,
                    fingerprint: r.get(1)?,
                    encrypt_by_default: r.get::<_, i64>(2)? != 0,
                    sign_by_default: r.get::<_, i64>(3)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub(crate) fn apply_synced_openpgp_sender_key(
        &mut self,
        payload: &SyncedOpenPgpSenderKeyPayload,
    ) -> Result<(), AppError> {
        let address = payload.address.trim().to_ascii_lowercase();
        let fingerprint =
            crate::openpgp::normalize_fingerprint(&payload.fingerprint, "fingerprint")
                .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
        if !self.openpgp_own_addresses()?.contains(&address) {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let Some(key_row) = self.openpgp_key(&fingerprint)? else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if key_row.secret_ref.is_none() {
            // Secret key has not arrived locally yet (e.g. `secrets` is off):
            // defer via `e2ee_sync_pending` instead of failing or wiping remote.
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let public = crate::openpgp::public_from_bytes(&key_row.public_key)?;
        let info = crate::openpgp::summarize(&public, true, None, chrono::Utc::now().timestamp());
        if info.status == crate::openpgp::OpenPgpKeyStatus::Revoked {
            // A revoked key can no longer serve as a sender's personal key.
            self.delete_synced_openpgp_sender_key(&address)?;
            return Ok(());
        }
        self.set_openpgp_sender_key(&address, Some(&fingerprint))?;
        self.set_openpgp_sender_defaults(
            &address,
            payload.encrypt_by_default,
            payload.sign_by_default,
        )?;
        Ok(())
    }

    pub(crate) fn delete_synced_openpgp_sender_key(
        &mut self,
        address: &str,
    ) -> Result<(), AppError> {
        self.db.execute(
            "DELETE FROM openpgp_sender_keys WHERE address = ?1",
            [address],
        )?;
        Ok(())
    }

    pub(crate) fn openpgp_sender_addresses_for_fingerprint(
        &self,
        fingerprint: &str,
    ) -> Result<Vec<String>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT address FROM openpgp_sender_keys WHERE fingerprint = ?1 ORDER BY address ASC",
        )?;
        let rows = stmt
            .query_map([fingerprint], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Returns `(accounts_needing_oauth_labels, accounts_needing_oauth_ids, accounts_needing_security_confirmation)`
    /// for display in「设置 → 同步与备份」.
    ///
    /// When `exclude_remotely_tombstoned` is `true`, local accounts that were deleted on
    /// another device (kept locally only to preserve cached mail) are omitted so they do
    /// not leave stale OAuth/security banners in sync status.
    pub(crate) fn account_attention_lists(
        &self,
        secrets: &dyn crate::secrets::SecretStore,
        exclude_remotely_tombstoned: bool,
    ) -> Result<AccountAttentionLists, AppError> {
        let mut tombstoned_local_ids: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        if exclude_remotely_tombstoned && let Some(state_row) = self.load_e2ee_sync_state()? {
            let records = self.list_e2ee_sync_records()?;
            let mut tombstoned_record_ids: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let mut live_record_ids: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            for row in records {
                if row.kind != record_kinds::ACCOUNT {
                    continue;
                }
                if row.deleted && !row.dirty {
                    tombstoned_record_ids.insert(row.record_id);
                } else if !row.deleted {
                    live_record_ids.insert(row.record_id);
                }
            }
            for id in self.account_ids()? {
                let mapped = state_row
                    .config
                    .account_id_aliases
                    .get(&id)
                    .map(String::as_str)
                    .unwrap_or(id.as_str());
                if !live_record_ids.contains(mapped)
                    && (tombstoned_record_ids.contains(mapped)
                        || tombstoned_record_ids.contains(&id)
                        || state_row.config.pending_rebound_accounts.contains(mapped))
                {
                    tombstoned_local_ids.insert(id);
                }
            }
        }

        let mut needing_oauth = Vec::new();
        let mut needing_oauth_ids = Vec::new();
        let mut needing_security = Vec::new();
        for id in self.account_ids()? {
            if tombstoned_local_ids.contains(&id) {
                continue;
            }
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
                        needing_oauth_ids.push(id);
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
        Ok((needing_oauth, needing_oauth_ids, needing_security))
    }
}

/// Expose `LeaveOnServerPolicy` import check (keeps unused warnings away if needed).
#[allow(dead_code)]
fn _keep_types(_: (EwsConnectionConfig, LeaveOnServerPolicy, Pop3Connection)) {}

#[cfg(test)]
mod contact_sync_tests {
    use super::*;
    use crate::contacts::LOCAL_DEFAULT_BOOK_ID;
    use tempfile::TempDir;

    fn open() -> (TempDir, Storage) {
        let directory = TempDir::new().unwrap();
        let storage = Storage::open(directory.path()).unwrap();
        (directory, storage)
    }

    fn payload(id: &str, display_name: &str, email: &str) -> SyncedContactPayload {
        SyncedContactPayload {
            id: id.into(),
            uid: id.into(),
            display_name: display_name.into(),
            emails: vec![SyncedContactEmailPayload {
                address: email.into(),
                label: String::new(),
                is_primary: true,
            }],
            company: String::new(),
            title: String::new(),
            phone: String::new(),
            notes: String::new(),
            is_starred: false,
            source: "manual".into(),
            group_ids: Vec::new(),
            vcard_extra: None,
        }
    }

    fn insert_local_contact(
        storage: &Storage,
        id: &str,
        display_name: &str,
        company: &str,
        notes: &str,
        is_starred: bool,
        emails: &[(&str, bool)],
    ) {
        storage
            .db
            .execute(
                "INSERT INTO contacts(
                    id, book_id, uid, display_name, company, title, phone, notes,
                    is_starred, source, vcard_extra, created_at, updated_at
                 ) VALUES (?1, ?2, ?1, ?3, ?4, '', '', ?5, ?6, 'manual', '[\"BDAY:19900101\"]',
                           '2026-12-17T00:00:00.000Z', '2026-12-17T00:00:00.000Z')",
                params![
                    id,
                    LOCAL_DEFAULT_BOOK_ID,
                    display_name,
                    company,
                    notes,
                    i64::from(is_starred)
                ],
            )
            .unwrap();
        for (position, (address, primary)) in emails.iter().enumerate() {
            storage
                .db
                .execute(
                    "INSERT INTO contact_emails(contact_id, book_id, address, label, is_primary, position)
                     VALUES (?1, ?2, ?3, '', ?4, ?5)",
                    params![id, LOCAL_DEFAULT_BOOK_ID, address, i64::from(*primary), position as i64],
                )
                .unwrap();
        }
    }

    #[test]
    fn synced_contact_merges_natural_key_collision_and_retires_old_record() {
        let (_directory, mut storage) = open();
        insert_local_contact(
            &storage,
            "old-id",
            "本地名",
            "本地公司",
            "本地备注",
            true,
            &[("shared@example.test", true), ("extra@example.test", false)],
        );
        storage
            .db
            .execute(
                "INSERT INTO contact_groups(id, book_id, name, sort_order, created_at, updated_at)
                 VALUES ('g-1', ?1, 'Team', 0, '2026-12-17T00:00:00.000Z', '2026-12-17T00:00:00.000Z')",
                [LOCAL_DEFAULT_BOOK_ID],
            )
            .unwrap();
        storage
            .db
            .execute(
                "INSERT INTO contact_group_members(group_id, contact_id, book_id, added_at)
                 VALUES ('g-1', 'old-id', ?1, '2026-12-17T00:00:00.000Z')",
                [LOCAL_DEFAULT_BOOK_ID],
            )
            .unwrap();
        storage
            .db
            .execute(
                "INSERT INTO e2ee_sync_records(record_key, kind, record_id, hlc, deleted, deleted_at_ms, dirty)
                 VALUES ('contact:old-id', 'contact', 'old-id', 'hlc-old', 0, NULL, 0)",
                [],
            )
            .unwrap();

        let incoming = payload("new-id", "远程名", "shared@example.test");
        assert!(
            storage
                .apply_synced_contact(&incoming, "2026-12-17T01:00:00.000Z", 1_700_000_000_000)
                .unwrap()
        );

        assert!(storage.get_contact("old-id").unwrap().is_none());
        let merged = storage.get_contact("new-id").unwrap().unwrap();
        assert_eq!(merged.display_name, "远程名");
        assert_eq!(merged.company, "本地公司");
        assert_eq!(merged.notes, "本地备注");
        assert!(merged.is_starred);
        assert_eq!(merged.group_ids, vec!["g-1".to_owned()]);
        let addresses: Vec<&str> = merged
            .emails
            .iter()
            .map(|email| email.address.as_str())
            .collect();
        assert_eq!(addresses, vec!["shared@example.test", "extra@example.test"]);
        assert!(merged.emails[0].is_primary);
        assert!(!merged.emails[1].is_primary);

        let retired: (i64, i64, Option<i64>) = storage
            .db
            .query_row(
                "SELECT deleted, dirty, deleted_at_ms FROM e2ee_sync_records WHERE record_key = 'contact:old-id'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(retired.0, 1);
        assert_eq!(retired.1, 1);
        assert!(retired.2.is_some());
    }

    #[test]
    fn synced_contact_apply_is_idempotent_without_collision() {
        let (_directory, mut storage) = open();
        let incoming = payload("plain-id", "远程名", "plain@example.test");
        assert!(
            !storage
                .apply_synced_contact(&incoming, "2026-12-17T01:00:00.000Z", 1_700_000_000_000)
                .unwrap()
        );
        assert!(
            !storage
                .apply_synced_contact(&incoming, "2026-12-17T02:00:00.000Z", 1_700_000_001_000)
                .unwrap()
        );
        let again = storage.get_contact("plain-id").unwrap().unwrap();
        assert_eq!(again.display_name, "远程名");
        assert_eq!(again.emails.len(), 1);
        assert_eq!(again.emails[0].address, "plain@example.test");
        assert!(again.emails[0].is_primary);
    }

    #[test]
    fn synced_contact_group_merges_duplicate_names_and_members() {
        let (_directory, mut storage) = open();
        insert_local_contact(
            &storage,
            "c-1",
            "张三",
            "",
            "",
            false,
            &[("zhang@example.test", true)],
        );
        storage
            .db
            .execute(
                "INSERT INTO contact_groups(id, book_id, name, sort_order, created_at, updated_at)
                 VALUES ('local-g', ?1, 'Team', 0, '2026-12-17T00:00:00.000Z', '2026-12-17T00:00:00.000Z')",
                [LOCAL_DEFAULT_BOOK_ID],
            )
            .unwrap();
        storage
            .db
            .execute(
                "INSERT INTO contact_group_members(group_id, contact_id, book_id, added_at)
                 VALUES ('local-g', 'c-1', ?1, '2026-12-17T00:00:00.000Z')",
                [LOCAL_DEFAULT_BOOK_ID],
            )
            .unwrap();
        storage
            .db
            .execute(
                "INSERT INTO e2ee_sync_records(record_key, kind, record_id, hlc, deleted, deleted_at_ms, dirty)
                 VALUES ('contact_group:local-g', 'contact_group', 'local-g', 'hlc-old', 0, NULL, 0)",
                [],
            )
            .unwrap();

        assert!(
            storage
                .apply_synced_contact_group(
                    &SyncedContactGroupPayload {
                        id: "remote-g".into(),
                        name: "team".into(),
                        sort_order: 2,
                    },
                    "2026-12-17T01:00:00.000Z",
                    1_700_000_000_000,
                )
                .unwrap()
        );

        let groups = storage.list_contact_groups().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, "remote-g");
        assert_eq!(groups[0].member_contact_ids, vec!["c-1".to_owned()]);
        let retired: (i64, i64) = storage
            .db
            .query_row(
                "SELECT deleted, dirty FROM e2ee_sync_records WHERE record_key = 'contact_group:local-g'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(retired, (1, 1));
    }

    #[test]
    fn synced_contact_rejects_corrupt_or_oversized_payloads() {
        let (_directory, mut storage) = open();
        let base = payload("new-id", "远程名", "shared@example.test");

        let mut too_many_emails = base.clone();
        too_many_emails.emails = (0..=crate::contacts::MAX_CONTACT_EMAILS)
            .map(|index| SyncedContactEmailPayload {
                address: format!("person{index}@example.test"),
                label: String::new(),
                is_primary: index == 0,
            })
            .collect();
        assert_eq!(
            storage
                .apply_synced_contact(
                    &too_many_emails,
                    "2026-12-17T01:00:00.000Z",
                    1_700_000_000_000
                )
                .unwrap_err()
                .code,
            ErrorCode::SyncCorruptData
        );

        let mut control_company = base.clone();
        control_company.company = "Acme\u{0007}".into();
        assert_eq!(
            storage
                .apply_synced_contact(
                    &control_company,
                    "2026-12-17T01:00:00.000Z",
                    1_700_000_000_000
                )
                .unwrap_err()
                .code,
            ErrorCode::SyncCorruptData
        );

        let mut oversized_notes = base.clone();
        oversized_notes.notes = "n".repeat(crate::contacts::MAX_CONTACT_NOTES_CHARS + 1);
        assert_eq!(
            storage
                .apply_synced_contact(
                    &oversized_notes,
                    "2026-12-17T01:00:00.000Z",
                    1_700_000_000_000
                )
                .unwrap_err()
                .code,
            ErrorCode::SyncCorruptData
        );

        let mut bad_extra = base.clone();
        bad_extra.vcard_extra = Some("not json".into());
        assert_eq!(
            storage
                .apply_synced_contact(&bad_extra, "2026-12-17T01:00:00.000Z", 1_700_000_000_000)
                .unwrap_err()
                .code,
            ErrorCode::SyncCorruptData
        );

        let mut oversized_extra = base;
        oversized_extra.vcard_extra = Some(format!(
            "[\"{}\"]",
            "x".repeat(crate::contacts::MAX_VCARD_EXTRA_BYTES)
        ));
        assert_eq!(
            storage
                .apply_synced_contact(
                    &oversized_extra,
                    "2026-12-17T01:00:00.000Z",
                    1_700_000_000_000
                )
                .unwrap_err()
                .code,
            ErrorCode::SyncCorruptData
        );
    }

    #[test]
    fn synced_template_round_trips_recipients_and_defaults_legacy_payloads() {
        let (_directory, mut storage) = open();
        let legacy: SyncedTemplatePayload = serde_json::from_value(serde_json::json!({
            "id": "11111111-1111-4111-8111-111111111111",
            "name": "Legacy",
            "subject": "Hi",
            "bodyHtml": "<p>Hello</p>",
            "bodyText": "Hello",
            "sortOrder": 0,
            "files": []
        }))
        .unwrap();
        assert!(legacy.to.is_empty());
        assert!(legacy.cc.is_empty());
        assert!(legacy.bcc.is_empty());
        storage
            .apply_synced_template(&legacy, "2026-12-21T00:00:00.000Z")
            .unwrap();

        let with_recips = SyncedTemplatePayload {
            id: "22222222-2222-4222-8222-222222222222".into(),
            name: "AutoCC".into(),
            subject: "Report".into(),
            to: vec![
                crate::mail::MailAddress {
                    name: Some("Alice".into()),
                    address: "alice@example.test".into(),
                },
                crate::mail::MailAddress {
                    name: None,
                    address: "not-an-email".into(),
                },
            ],
            cc: vec![
                crate::mail::MailAddress {
                    name: None,
                    address: "ALICE@example.test".into(),
                },
                crate::mail::MailAddress {
                    name: Some("Boss".into()),
                    address: "boss@example.test".into(),
                },
            ],
            bcc: vec![
                crate::mail::MailAddress {
                    name: None,
                    address: "audit@example.test".into(),
                },
                crate::mail::MailAddress {
                    name: None,
                    address: "AUDIT@example.test".into(),
                },
            ],
            body_html: "<p>Weekly</p>".into(),
            body_text: "Weekly".into(),
            sort_order: 1,
            files: vec![],
        };
        storage
            .apply_synced_template(&with_recips, "2026-12-21T00:00:00.000Z")
            .unwrap();

        let exported = storage.export_synced_templates().unwrap();
        let synced = exported
            .iter()
            .find(|item| item.id == "22222222-2222-4222-8222-222222222222")
            .unwrap();
        assert_eq!(synced.to.len(), 1);
        assert_eq!(synced.to[0].address, "alice@example.test");
        assert_eq!(synced.cc.len(), 1);
        assert_eq!(synced.cc[0].address, "boss@example.test");
        assert_eq!(synced.bcc.len(), 1);
        assert_eq!(synced.bcc[0].address, "audit@example.test");
    }

    #[test]
    fn synced_china_21vianet_graph_accounts_preserve_v0_10_0_wire_shape_and_restore_china_graph_host()
     {
        let (_directory, mut storage) = open();
        let client_id = "11111111-2222-3333-4444-555555555555";
        let china_byo_reg = crate::providers::microsoft::china_byo_graph_registration(
            client_id,
            Some("contoso.partner.onmschina.cn"),
            false,
        )
        .unwrap();
        let china_token_reg =
            crate::providers::microsoft::token_import::custom_token_registration_for_cloud(
                crate::accounts::types::MicrosoftCloud::China21Vianet,
                "microsoft-work",
                crate::providers::microsoft::token_import::MicrosoftTokenScopeProfile::GraphReadWriteSend,
                false,
                "organizations",
                client_id,
            )
            .unwrap();

        let byo_payload = SyncedAccountPayload {
            id: "aaaaaaaa-1111-4111-8111-111111111111".into(),
            display_name: "China BYO".into(),
            color: None,
            sender_name: None,
            use_provider_icon: true,
            icon: None,
            icon_blob_size: None,
            sync_window: None,
            sync_interval: None,
            email_address: "lin@contoso.partner.onmschina.cn".into(),
            provider_id: Some("microsoft-work".into()),
            reply_to: None,
            bcc: vec![],
            connection: MailConnection::Graph {
                backend: crate::accounts::types::GraphBackend::Graph,
            },
            shared_password: true,
            oauth_binding: Some(GrantBinding {
                provider_id: "microsoft-work".into(),
                issuer: "https://login.partner.microsoftonline.cn/11111111-2222-3333-4444-555555555555/v2.0".into(),
                client_registration_id: china_byo_reg.registration_id.clone(),
                client_id: client_id.into(),
                subject: "11111111-2222-3333-4444-555555555555/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into(),
                mailbox: "lin@contoso.partner.onmschina.cn".into(),
                grant_id: "bbbbbbbb-1111-4111-8111-111111111111".into(),
                generation: 1,
                resource: None,
                scopes: china_byo_reg.scopes.clone(),
            }),
            route: RouteConfig::Direct,
            has_dangerous_connection: false,
            certificate_pins_synced: true,
        };

        // 1. `MailConnection::Graph` wire JSON MUST remain strictly `{"backend":"graph"}` for v0.10.0/v0.10.1 E2EE peers!
        let wire_json = serde_json::to_value(&byo_payload).unwrap();
        assert_eq!(
            wire_json["connection"],
            serde_json::json!({ "backend": "graph" })
        );

        // 2. `account_dedup_key` distinguishes China 21Vianet Graph (`microsoftgraph.chinacloudapi.cn`) from Global Graph (`graph.microsoft.com`).
        let mut global_payload = byo_payload.clone();
        global_payload.id = "cccccccc-1111-4111-8111-111111111111".into();
        let global_reg = crate::providers::oauth::lookup("microsoft-work")
            .unwrap()
            .registration();
        global_payload.oauth_binding = Some(GrantBinding {
            provider_id: "microsoft-work".into(),
            issuer: "https://login.microsoftonline.com/11111111-2222-3333-4444-555555555555/v2.0"
                .into(),
            client_registration_id: global_reg.registration_id.clone(),
            client_id: global_reg.client_id.clone(),
            subject: "11111111-2222-3333-4444-555555555555/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
                .into(),
            mailbox: "lin@contoso.partner.onmschina.cn".into(),
            grant_id: "dddddddd-1111-4111-8111-111111111111".into(),
            generation: 1,
            resource: None,
            scopes: global_reg.scopes.clone(),
        });
        assert_eq!(
            account_dedup_key(&byo_payload),
            (
                "lin@contoso.partner.onmschina.cn".into(),
                MailBackend::Graph,
                "microsoftgraph.chinacloudapi.cn".into()
            )
        );
        assert_eq!(
            account_dedup_key(&global_payload),
            (
                "lin@contoso.partner.onmschina.cn".into(),
                MailBackend::Graph,
                "graph.microsoft.com".into()
            )
        );

        // 3. Importing both China BYO and China token-imported Graph payloads persists `https://microsoftgraph.chinacloudapi.cn/v1.0` in `graph_connections.base_url`.
        storage
            .apply_synced_account(&byo_payload, "2027-01-02T00:00:00.000Z")
            .unwrap();
        let loaded_byo = storage.load(&byo_payload.id).unwrap();
        assert_eq!(
            loaded_byo.graph_base_url.as_deref(),
            Some("https://microsoftgraph.chinacloudapi.cn/v1.0")
        );

        let mut token_payload = byo_payload.clone();
        token_payload.id = "eeeeeeee-1111-4111-8111-111111111111".into();
        token_payload.email_address = "ops@contoso.partner.onmschina.cn".into();
        token_payload.oauth_binding = Some(GrantBinding {
            provider_id: "microsoft-work".into(),
            issuer: "https://login.partner.microsoftonline.cn/organizations/v2.0".into(),
            client_registration_id: china_token_reg.registration_id.clone(),
            client_id: client_id.into(),
            subject: "graph-inbox:CN-INBOX-99".into(),
            mailbox: "ops@contoso.partner.onmschina.cn".into(),
            grant_id: "ffffffff-1111-4111-8111-111111111111".into(),
            generation: 1,
            resource: None,
            scopes: china_token_reg.scopes.clone(),
        });
        storage
            .apply_synced_account(&token_payload, "2027-01-02T00:00:00.000Z")
            .unwrap();
        let loaded_token = storage.load(&token_payload.id).unwrap();
        assert_eq!(
            loaded_token.graph_base_url.as_deref(),
            Some("https://microsoftgraph.chinacloudapi.cn/v1.0")
        );

        // Re-applying the same China BYO payload preserves `mailbox_source_id` (`server_changed == false`).
        storage
            .apply_synced_account(&byo_payload, "2027-01-02T01:00:00.000Z")
            .unwrap();
        let reloaded_byo = storage.load(&byo_payload.id).unwrap();
        assert_eq!(
            reloaded_byo.account.mailbox_source_id,
            loaded_byo.account.mailbox_source_id
        );
    }
}
