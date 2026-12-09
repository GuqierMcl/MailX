//! Wire types, public DTOs (`ts-rs`), and configuration models for E2EE sync & backup.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::accounts::types::SecretUpdate;
use crate::error::AppError;
use crate::net::certificate::CertificateDetails;
use crate::secrets::SecretValue;
use crate::settings::ServiceRoute;

use super::crypto::KeySlot;

pub const SYNC_DOCUMENT_FILENAME: &str = "mailx-sync.v1.json";
pub const CURRENT_APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GIST_MAX_INLINE_BLOB_BYTES: usize = 256 * 1024;
pub const GIST_MAX_TOTAL_INLINE_BYTES: usize = 2 * 1024 * 1024;
pub const TOMBSTONE_TTL_MS: u64 = 90 * 24 * 60 * 60 * 1000;

/// Diagnostic-only origin tag for an encrypted `SyncDocument` envelope.
/// NEVER used for compatibility or migration branching.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum E2eeDocumentSource {
    CloudSync,
    ManualBackup,
    SafetySnapshot,
}

impl E2eeDocumentSource {
    pub fn as_tag(self) -> &'static str {
        match self {
            Self::CloudSync => "cloudSync",
            Self::ManualBackup => "manualBackup",
            Self::SafetySnapshot => "safetySnapshot",
        }
    }
}

/// User-controlled category switches for what Layer 1 data participates in sync.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct E2eeSyncCategories {
    pub accounts: bool,
    /// Explicitly opt-in: syncs non-OAuth passwords and API keys as separate records.
    pub secrets: bool,
    pub compose_assets: bool,
    pub organize: bool,
    pub preferences: bool,
}

impl Default for E2eeSyncCategories {
    fn default() -> Self {
        Self {
            accounts: true,
            secrets: false,
            compose_assets: true,
            organize: true,
            preferences: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum E2eeBackendKind {
    Webdav,
    S3,
    GithubGist,
    Gitee,
}

/// Persisted (non-secret) backend configuration stored in `e2ee_sync_state.config_json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum StoredBackendConfig {
    Webdav {
        url: String,
        #[serde(default)]
        remote_path: String,
        #[serde(default)]
        username: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    S3 {
        endpoint: String,
        region: String,
        bucket: String,
        #[serde(default)]
        prefix: String,
        access_key_id: String,
        #[serde(default)]
        path_style: bool,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    GithubGist {
        #[serde(default)]
        gist_id: String,
        #[serde(default)]
        filename: String,
    },
    Gitee {
        #[serde(default)]
        gist_id: String,
        #[serde(default)]
        filename: String,
    },
}

impl StoredBackendConfig {
    /// Canonical endpoint identity used to invalidate dangerous-option confirmations
    /// whenever host, port, scheme, or URL changes.
    pub(crate) fn endpoint_identity(&self) -> String {
        match self {
            Self::Webdav { url, .. } => format!("webdav:{}", url.trim()),
            Self::S3 {
                endpoint,
                bucket,
                path_style,
                ..
            } => format!("s3:{}:{}:{}", endpoint.trim(), bucket.trim(), path_style),
            Self::GithubGist { .. } => "github-gist".to_owned(),
            Self::Gitee { .. } => "gitee".to_owned(),
        }
    }

    /// Full remote vault location identity used to detect when the user points
    /// sync at a different remote vault (different gist ID, filename, path,
    /// prefix, bucket, or server) so stale vault IDs, DEKs, ETags, blob caches,
    /// and tracking rows are cleanly reset.
    pub(crate) fn vault_location_identity(&self) -> String {
        match self {
            Self::Webdav {
                url,
                remote_path,
                username,
                ..
            } => format!(
                "webdav:{}:{}:{}",
                url.trim(),
                remote_path.trim().trim_matches('/'),
                username.trim()
            ),
            Self::S3 {
                endpoint,
                region,
                bucket,
                prefix,
                path_style,
                ..
            } => format!(
                "s3:{}:{}:{}:{}:{}",
                endpoint.trim(),
                region.trim(),
                bucket.trim(),
                prefix.trim().trim_matches('/'),
                path_style
            ),
            Self::GithubGist { gist_id, filename } => {
                format!("github-gist:{}:{}", gist_id.trim(), filename.trim())
            }
            Self::Gitee { gist_id, filename } => {
                format!("gitee:{}:{}", gist_id.trim(), filename.trim())
            }
        }
    }

    /// Credential boundary identity used to ensure `SecretUpdate::Keep` NEVER
    /// reuses a stored password/token across a different provider, host, bucket,
    /// or username/access-key.
    pub(crate) fn credential_scope_identity(&self) -> String {
        match self {
            Self::Webdav { url, username, .. } => {
                format!("webdav:{}:{}", url.trim(), username.trim())
            }
            Self::S3 {
                endpoint,
                bucket,
                access_key_id,
                ..
            } => format!(
                "s3:{}:{}:{}",
                endpoint.trim(),
                bucket.trim(),
                access_key_id.trim()
            ),
            Self::GithubGist { .. } => "github-gist".to_owned(),
            Self::Gitee { .. } => "gitee".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct StoredRemoteMeta {
    pub app_version: Option<String>,
    pub updated_by_device: Option<String>,
    pub updated_at_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct StoredSyncConfig {
    pub backend: Option<StoredBackendConfig>,
    pub categories: E2eeSyncCategories,
    pub auto_sync: bool,
    pub route: ServiceRoute,
    pub last_remote_meta: Option<StoredRemoteMeta>,
    /// Maps `local_account_id -> canonical_vault_account_id` when two devices
    /// independently added the same `(email, backend, host)` before syncing.
    pub account_id_aliases: BTreeMap<String, String>,
}

fn default_secret_update() -> SecretUpdate {
    SecretUpdate::Keep
}

/// Write-only backend configuration input received from UI. Secrets never serialize back.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum E2eeBackendConfigInput {
    Webdav {
        url: String,
        #[serde(default)]
        remote_path: String,
        #[serde(default)]
        username: String,
        #[serde(default = "default_secret_update")]
        password: SecretUpdate,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    S3 {
        endpoint: String,
        region: String,
        bucket: String,
        #[serde(default)]
        prefix: String,
        access_key_id: String,
        #[serde(default = "default_secret_update")]
        secret_access_key: SecretUpdate,
        #[serde(default)]
        path_style: bool,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    GithubGist {
        #[serde(default)]
        gist_id: String,
        #[serde(default)]
        filename: String,
        #[serde(default = "default_secret_update")]
        token: SecretUpdate,
    },
    Gitee {
        #[serde(default)]
        gist_id: String,
        #[serde(default)]
        filename: String,
        #[serde(default = "default_secret_update")]
        token: SecretUpdate,
    },
}

/// Redacted backend summary returned to UI. Never carries passwords or tokens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum E2eeBackendSummary {
    Webdav {
        url: String,
        remote_path: String,
        username: String,
        credential_configured: bool,
        allow_insecure_http: bool,
        trusted_certificate: Option<String>,
    },
    S3 {
        endpoint: String,
        region: String,
        bucket: String,
        prefix: String,
        access_key_id: String,
        credential_configured: bool,
        path_style: bool,
        allow_insecure_http: bool,
        trusted_certificate: Option<String>,
    },
    GithubGist {
        gist_id: String,
        filename: String,
        credential_configured: bool,
    },
    Gitee {
        gist_id: String,
        filename: String,
        credential_configured: bool,
    },
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct E2eeSyncConfigInput {
    pub backend: Option<E2eeBackendConfigInput>,
    pub categories: E2eeSyncCategories,
    pub auto_sync: bool,
    #[serde(default)]
    pub route: ServiceRoute,
    #[serde(default = "default_secret_update")]
    pub route_password: SecretUpdate,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct E2eeConnectionTestInput {
    pub backend: E2eeBackendConfigInput,
    #[serde(default)]
    pub route: ServiceRoute,
    #[serde(default = "default_secret_update")]
    pub route_password: SecretUpdate,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct E2eeConnectionTestResult {
    pub reachable: bool,
    pub remote_vault_exists: bool,
    pub remote_vault_id: Option<String>,
    #[ts(optional, type = "number")]
    pub remote_format_version: Option<u16>,
    pub remote_app_version: Option<String>,
    #[ts(optional, type = "number")]
    pub remote_updated_at_ms: Option<u64>,
    pub remote_incompatible_format: bool,
    pub certificate_rejected: Option<CertificateDetails>,
    pub error: Option<AppError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum E2eeSyncPhase {
    Unconfigured,
    Locked,
    Idle,
    Debouncing,
    Syncing,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct E2eeSyncStatus {
    pub phase: E2eeSyncPhase,
    pub auto_sync: bool,
    pub categories: E2eeSyncCategories,
    pub backend: Option<E2eeBackendSummary>,
    pub route: ServiceRoute,
    pub route_password_configured: bool,
    pub device_id: Option<String>,
    pub vault_id: Option<String>,
    pub remote_app_version: Option<String>,
    pub remote_updated_by_device: Option<String>,
    #[ts(optional, type = "number")]
    pub remote_updated_at_ms: Option<u64>,
    #[ts(type = "number")]
    pub pending_changes: u32,
    pub last_sync_at: Option<String>,
    pub last_error: Option<AppError>,
    pub accounts_needing_oauth: Vec<String>,
    pub accounts_needing_security_confirmation: Vec<String>,
    #[ts(type = "number")]
    pub skipped_attachments_count: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum E2eeMergeStrategy {
    #[default]
    Merge,
    PreferRemote,
    PreferLocal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct E2eeMergePreview {
    pub vault_id: String,
    #[ts(type = "number")]
    pub format_version: u16,
    pub app_version: Option<String>,
    pub source_kind: Option<E2eeDocumentSource>,
    #[ts(optional, type = "number")]
    pub created_at_ms: Option<u64>,
    #[ts(type = "number")]
    pub updated_at_ms: u64,
    pub updated_by_device: String,
    #[ts(type = "number")]
    pub remote_account_count: u32,
    #[ts(type = "number")]
    pub remote_signature_count: u32,
    #[ts(type = "number")]
    pub remote_template_count: u32,
    #[ts(type = "number")]
    pub remote_tag_count: u32,
    #[ts(type = "number")]
    pub remote_rule_count: u32,
    pub has_remote_preferences: bool,
    pub has_remote_secrets: bool,
    #[ts(type = "number")]
    pub passthrough_record_count: u32,
    pub duplicate_account_emails: Vec<String>,
    pub stale_device_warning: bool,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct E2eeSetupOrUnlockRequest {
    #[ts(type = "string")]
    pub passphrase: SecretValue,
    #[serde(default)]
    pub confirm_merge: Option<E2eeMergeStrategy>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum E2eeSetupOrUnlockOutcome {
    Ready { status: Box<E2eeSyncStatus> },
    NeedsMergeConfirmation { preview: E2eeMergePreview },
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct E2eeChangePassphraseRequest {
    #[serde(default)]
    #[ts(optional, type = "string")]
    pub current_passphrase: Option<SecretValue>,
    #[ts(type = "string")]
    pub new_passphrase: SecretValue,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct E2eeBackupExportRequest {
    #[ts(type = "string")]
    pub passphrase: SecretValue,
    #[serde(default)]
    pub include_secrets: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct E2eePickedBackup {
    pub backup_token: String,
    pub file_name: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct E2eeBackupPreviewRequest {
    pub backup_token: String,
    #[ts(type = "string")]
    pub passphrase: SecretValue,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct E2eeBackupImportRequest {
    pub backup_token: String,
    #[ts(type = "string")]
    pub passphrase: SecretValue,
    #[serde(default)]
    pub strategy: E2eeMergeStrategy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct E2eeBackupImportOutcome {
    #[ts(type = "number")]
    pub applied_records: u32,
    pub accounts_needing_oauth: Vec<String>,
    pub accounts_needing_security_confirmation: Vec<String>,
}

/// CoreEvent payload emitted whenever E2EE sync phase, status, or applied state changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct E2eeSyncChanged {
    pub status: E2eeSyncStatus,
    #[ts(type = "number")]
    pub applied_records: u32,
    #[ts(optional, type = "number")]
    pub settings_revision: Option<u64>,
}

// --- Encrypted Wire Document Structures ---

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncOrigin {
    LocalUser,
    RemoteApply,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncRecordEnvelope {
    pub kind: String,
    pub id: String,
    pub schema_version: u16,
    pub hlc: String,
    pub deleted: bool,
    #[serde(default)]
    pub deleted_at_ms: Option<u64>,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineBlob {
    pub data_b64: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncDocument {
    pub format: String,
    pub format_version: u16,
    pub vault_id: String,
    /// Diagnostic-only SemVer of the MailX build that last wrote this envelope.
    /// NEVER inspected for compatibility or migration logic (`format_version`
    /// and per-record `schema_version` are authoritative).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    /// Diagnostic timestamp when this vault or backup archive was initially created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<u64>,
    /// Diagnostic origin (`cloudSync`, `manualBackup`, or `safetySnapshot`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<E2eeDocumentSource>,
    pub tombstone_gc_watermark_hlc: String,
    pub updated_at_ms: u64,
    pub updated_by_device: String,
    pub document_mac_b64: String,
    pub key_slots: Vec<KeySlot>,
    #[serde(default)]
    pub records: BTreeMap<String, SyncRecordEnvelope>,
    #[serde(default)]
    pub inline_blobs: BTreeMap<String, InlineBlob>,
}

/// Canonical record kind string identifiers.
pub mod record_kinds {
    pub const ACCOUNT: &str = "account";
    pub const SENDER_IDENTITY: &str = "sender_identity";
    pub const IDENTITY_DISMISSAL: &str = "identity_dismissal";
    pub const SIGNATURE: &str = "signature";
    pub const SIGNATURE_BINDING: &str = "signature_binding";
    pub const TEMPLATE: &str = "template";
    pub const TEMPLATE_BINDING: &str = "template_binding";
    pub const MAIL_TAG: &str = "mail_tag";
    pub const SENDER_RULE: &str = "sender_rule";
    pub const PREF_GENERAL: &str = "pref_general";
    pub const PREF_APPEARANCE: &str = "pref_appearance";
    pub const PREF_MAIL: &str = "pref_mail";
    pub const PREF_SECURITY: &str = "pref_security";
    pub const PREF_COMPOSE: &str = "pref_compose";
    pub const PREF_TRANSLATION: &str = "pref_translation";
    pub const PREF_ASSISTANT: &str = "pref_assistant";
    pub const PREF_NOW: &str = "pref_now";
    pub const PREF_AI: &str = "pref_ai";
    pub const SECRET_ACCOUNT: &str = "secret_account";
    pub const SECRET_IDENTITY_SMTP: &str = "secret_identity_smtp";
    pub const SECRET_AI: &str = "secret_ai";
    pub const SECRET_TRANSLATION: &str = "secret_translation";

    pub fn is_known(kind: &str) -> bool {
        matches!(
            kind,
            ACCOUNT
                | SENDER_IDENTITY
                | IDENTITY_DISMISSAL
                | SIGNATURE
                | SIGNATURE_BINDING
                | TEMPLATE
                | TEMPLATE_BINDING
                | MAIL_TAG
                | SENDER_RULE
                | PREF_GENERAL
                | PREF_APPEARANCE
                | PREF_MAIL
                | PREF_SECURITY
                | PREF_COMPOSE
                | PREF_TRANSLATION
                | PREF_ASSISTANT
                | PREF_NOW
                | PREF_AI
                | SECRET_ACCOUNT
                | SECRET_IDENTITY_SMTP
                | SECRET_AI
                | SECRET_TRANSLATION
        )
    }

    pub fn is_secret(kind: &str) -> bool {
        matches!(
            kind,
            SECRET_ACCOUNT | SECRET_IDENTITY_SMTP | SECRET_AI | SECRET_TRANSLATION
        )
    }

    pub fn enabled_by(kind: &str, categories: &super::E2eeSyncCategories) -> bool {
        match kind {
            ACCOUNT | SENDER_IDENTITY | IDENTITY_DISMISSAL => categories.accounts,
            SECRET_ACCOUNT | SECRET_IDENTITY_SMTP | SECRET_AI | SECRET_TRANSLATION => {
                categories.secrets
            }
            SIGNATURE | SIGNATURE_BINDING | TEMPLATE | TEMPLATE_BINDING => {
                categories.compose_assets
            }
            MAIL_TAG | SENDER_RULE => categories.organize,
            PREF_GENERAL | PREF_APPEARANCE | PREF_MAIL | PREF_SECURITY | PREF_COMPOSE
            | PREF_TRANSLATION | PREF_ASSISTANT | PREF_NOW | PREF_AI => categories.preferences,
            _ => false,
        }
    }
}
