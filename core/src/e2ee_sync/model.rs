//! Wire types, public DTOs (`ts-rs`), and configuration models for E2EE sync & backup.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::accounts::types::SecretUpdate;
use crate::error::AppError;
use crate::net::certificate::CertificateDetails;
use crate::secrets::SecretValue;
use crate::settings::ServiceRoute;

use super::crypto::KeySlot;

pub const SYNC_DOCUMENT_FILENAME: &str = "mailx-sync.v1.json";
pub const DEFAULT_REPO_SYNC_FILE_PATH: &str = "mailx/mailx-sync.v1.json";
pub const DEFAULT_GITHUB_API_URL: &str = "https://api.github.com";
pub const DEFAULT_GITEE_API_URL: &str = "https://gitee.com/api/v5";
pub const DEFAULT_GITEA_SERVER_URL: &str = "https://gitea.com";
pub const DEFAULT_GITLAB_SERVER_URL: &str = "https://gitlab.com";
pub const DEFAULT_CNB_SERVER_URL: &str = "https://cnb.cool";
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct E2eeSyncCategories {
    pub accounts: bool,
    /// Saved contacts, contact groups, sender grouping rules, and suggestion suppressions.
    pub contacts: bool,
    /// Explicitly opt-in: syncs non-OAuth passwords, API keys, and OpenPGP secret keys
    /// as separate encrypted records.
    pub secrets: bool,
    pub compose_assets: bool,
    pub organize: bool,
    pub preferences: bool,
    /// OpenPGP public keys and per-sender encryption/signing defaults (secret keys
    /// sync only when `secrets` is also enabled).
    pub openpgp: bool,
    /// Explicitly opt-in: syncs global default network route and per-feature/account
    /// proxy routes. Never syncs Sync & Backup's own transport route.
    pub network_routes: bool,
    /// Explicitly opt-in: syncs global default and per-account background offline
    /// download windows across devices. Defaults to off so smaller devices do not
    /// inherit large-disk offline download policies automatically.
    pub offline_cache: bool,
}

impl Default for E2eeSyncCategories {
    fn default() -> Self {
        Self {
            accounts: true,
            contacts: true,
            secrets: false,
            compose_assets: true,
            organize: true,
            preferences: true,
            openpgp: true,
            network_routes: false,
            offline_cache: false,
        }
    }
}

impl<'de> Deserialize<'de> for E2eeSyncCategories {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", default)]
        struct RawCategories {
            accounts: bool,
            contacts: Option<bool>,
            secrets: bool,
            compose_assets: bool,
            organize: bool,
            preferences: bool,
            openpgp: Option<bool>,
            network_routes: bool,
            offline_cache: bool,
        }
        impl Default for RawCategories {
            fn default() -> Self {
                Self {
                    accounts: true,
                    contacts: None,
                    secrets: false,
                    compose_assets: true,
                    organize: true,
                    preferences: true,
                    openpgp: None,
                    network_routes: false,
                    offline_cache: false,
                }
            }
        }
        let raw = RawCategories::deserialize(deserializer)?;
        Ok(Self {
            accounts: raw.accounts,
            // Legacy configs before `contacts` existed synced contacts under `organize`.
            contacts: raw.contacts.unwrap_or(raw.organize),
            secrets: raw.secrets,
            compose_assets: raw.compose_assets,
            organize: raw.organize,
            preferences: raw.preferences,
            openpgp: raw.openpgp.unwrap_or(true),
            network_routes: raw.network_routes,
            offline_cache: raw.offline_cache,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum E2eeBackendKind {
    Webdav,
    S3,
    GithubGist,
    Gitee,
    Gitea,
    Gitlab,
    Cnb,
}

/// Returns `true` when `raw_url` points to an official managed host for `kind`
/// (or is blank, meaning the official default host). Official managed hosts
/// NEVER allow `allow_insecure_http` or `trusted_certificate`.
pub fn is_official_provider_url(kind: E2eeBackendKind, raw_url: &str) -> bool {
    if matches!(kind, E2eeBackendKind::Webdav | E2eeBackendKind::S3) {
        return false;
    }
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return true;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    let host = host.trim_end_matches('.');
    let matches_domain = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    match kind {
        E2eeBackendKind::GithubGist => matches_domain("github.com"),
        E2eeBackendKind::Gitee => matches_domain("gitee.com"),
        E2eeBackendKind::Gitea => matches_domain("gitea.com"),
        E2eeBackendKind::Gitlab => matches_domain("gitlab.com"),
        E2eeBackendKind::Cnb => matches_domain("cnb.cool") || matches_domain("cnb.build"),
        E2eeBackendKind::Webdav | E2eeBackendKind::S3 => false,
    }
}

fn normalized_base_url(raw: &str, default: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        default.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn normalized_repo_file_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        DEFAULT_REPO_SYNC_FILE_PATH.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn normalized_gist_filename(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        SYNC_DOCUMENT_FILENAME.to_owned()
    } else {
        trimmed.to_owned()
    }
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
        #[serde(default)]
        api_url: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    Gitee {
        #[serde(default)]
        gist_id: String,
        #[serde(default)]
        filename: String,
        #[serde(default)]
        api_url: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    Gitea {
        #[serde(default)]
        server_url: String,
        repo: String,
        #[serde(default)]
        file_path: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    Gitlab {
        #[serde(default)]
        server_url: String,
        repo: String,
        #[serde(default)]
        file_path: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    Cnb {
        #[serde(default)]
        server_url: String,
        repo: String,
        #[serde(default)]
        file_path: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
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
            Self::GithubGist { api_url, .. } => format!(
                "github-gist:{}",
                normalized_base_url(api_url, DEFAULT_GITHUB_API_URL)
            ),
            Self::Gitee { api_url, .. } => format!(
                "gitee:{}",
                normalized_base_url(api_url, DEFAULT_GITEE_API_URL)
            ),
            Self::Gitea { server_url, .. } => format!(
                "gitea:{}",
                normalized_base_url(server_url, DEFAULT_GITEA_SERVER_URL)
            ),
            Self::Gitlab { server_url, .. } => format!(
                "gitlab:{}",
                normalized_base_url(server_url, DEFAULT_GITLAB_SERVER_URL)
            ),
            Self::Cnb { server_url, .. } => format!(
                "cnb:{}",
                normalized_base_url(server_url, DEFAULT_CNB_SERVER_URL)
            ),
        }
    }

    /// Full remote vault location identity used to detect when the user points
    /// sync at a different remote vault (different gist ID, filename, path,
    /// repo, prefix, bucket, or server) so stale vault IDs, DEKs, ETags, blob
    /// caches, and tracking rows are cleanly reset.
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
            Self::GithubGist {
                gist_id,
                filename,
                api_url,
                ..
            } => format!(
                "github-gist:{}:{}:{}",
                normalized_base_url(api_url, DEFAULT_GITHUB_API_URL),
                gist_id.trim(),
                normalized_gist_filename(filename)
            ),
            Self::Gitee {
                gist_id,
                filename,
                api_url,
                ..
            } => format!(
                "gitee:{}:{}:{}",
                normalized_base_url(api_url, DEFAULT_GITEE_API_URL),
                gist_id.trim(),
                normalized_gist_filename(filename)
            ),
            Self::Gitea {
                server_url,
                repo,
                file_path,
                ..
            } => format!(
                "gitea:{}:{}:{}",
                normalized_base_url(server_url, DEFAULT_GITEA_SERVER_URL),
                repo.trim().trim_matches('/'),
                normalized_repo_file_path(file_path)
            ),
            Self::Gitlab {
                server_url,
                repo,
                file_path,
                ..
            } => format!(
                "gitlab:{}:{}:{}",
                normalized_base_url(server_url, DEFAULT_GITLAB_SERVER_URL),
                repo.trim().trim_matches('/'),
                normalized_repo_file_path(file_path)
            ),
            Self::Cnb {
                server_url,
                repo,
                file_path,
                ..
            } => format!(
                "cnb:{}:{}:{}",
                normalized_base_url(server_url, DEFAULT_CNB_SERVER_URL),
                repo.trim().trim_matches('/'),
                normalized_repo_file_path(file_path)
            ),
        }
    }

    /// Credential boundary identity used to ensure `SecretUpdate::Keep` NEVER
    /// reuses a stored password/token across a different provider, host, repo,
    /// bucket, or username/access-key.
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
            Self::GithubGist { api_url, .. } => format!(
                "github-gist:{}",
                normalized_base_url(api_url, DEFAULT_GITHUB_API_URL)
            ),
            Self::Gitee { api_url, .. } => format!(
                "gitee:{}",
                normalized_base_url(api_url, DEFAULT_GITEE_API_URL)
            ),
            Self::Gitea {
                server_url, repo, ..
            } => format!(
                "gitea:{}:{}",
                normalized_base_url(server_url, DEFAULT_GITEA_SERVER_URL),
                repo.trim().trim_matches('/')
            ),
            Self::Gitlab {
                server_url, repo, ..
            } => format!(
                "gitlab:{}:{}",
                normalized_base_url(server_url, DEFAULT_GITLAB_SERVER_URL),
                repo.trim().trim_matches('/')
            ),
            Self::Cnb {
                server_url, repo, ..
            } => format!(
                "cnb:{}:{}",
                normalized_base_url(server_url, DEFAULT_CNB_SERVER_URL),
                repo.trim().trim_matches('/')
            ),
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
    /// Cloud account IDs omitted when projecting the last received profiles
    /// onto this device. Keep them across edits until the profile can show them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profiles_projection: Option<StoredProfilesProjection>,
    /// Cloud account IDs omitted when projecting the last received account
    /// groups onto this device. Keep them across edits until synced locally.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_groups_projection: Option<StoredAccountGroupsProjection>,
    /// Unknown JSON fields received from newer MailX builds on `pref_*` singleton
    /// records, keyed by `record_key` (e.g. `"pref_now:singleton"`), preserved
    /// across local re-collection so older clients neither erase newer settings
    /// nor enter HLC ping-pong loops. Replaced wholesale per key on each apply.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pref_opaque_fields: BTreeMap<String, serde_json::Value>,
    /// Unknown-protocol `AiConnection` entries (and any `defaultModel` /
    /// `translationModel` referencing them) received from newer MailX builds on
    /// `pref_ai:singleton`, preserved losslessly across local edits so older
    /// clients neither tombstone `secret_ai:<id>` credentials nor drop future
    /// connections on write-back. Replaced wholesale on each `pref_ai` apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_opaque: Option<StoredAiOpaqueProjection>,
    /// Vault account IDs rebound from a previously-tombstoned alias (`V1 -> V2`)
    /// whose live remote `V2` record has not yet been applied locally. Suppresses
    /// stale local re-collection of `V2` without inserting phantom tombstones.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub pending_rebound_accounts: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredAiOpaqueProjection {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation_model: Option<serde_json::Value>,
}

impl StoredAiOpaqueProjection {
    pub(crate) fn is_empty(&self) -> bool {
        self.connections.is_empty()
            && self.default_model.is_none()
            && self.translation_model.is_none()
    }

    pub(crate) fn connection_ids(&self) -> impl Iterator<Item = &str> {
        self.connections
            .iter()
            .filter_map(|v| v.as_object()?.get("id")?.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredProfilesProjection {
    pub vault_id: String,
    pub unavailable_accounts: BTreeSet<Uuid>,
    #[serde(default)]
    pub retired_accounts: BTreeSet<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredAccountGroupsProjection {
    pub vault_id: String,
    pub unavailable_accounts: BTreeSet<Uuid>,
    #[serde(default)]
    pub retired_accounts: BTreeSet<Uuid>,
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
        #[serde(default)]
        api_url: String,
        #[serde(default = "default_secret_update")]
        token: SecretUpdate,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    Gitee {
        #[serde(default)]
        gist_id: String,
        #[serde(default)]
        filename: String,
        #[serde(default)]
        api_url: String,
        #[serde(default = "default_secret_update")]
        token: SecretUpdate,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    Gitea {
        #[serde(default)]
        server_url: String,
        repo: String,
        #[serde(default)]
        file_path: String,
        #[serde(default = "default_secret_update")]
        token: SecretUpdate,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    Gitlab {
        #[serde(default)]
        server_url: String,
        repo: String,
        #[serde(default)]
        file_path: String,
        #[serde(default = "default_secret_update")]
        token: SecretUpdate,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
    },
    Cnb {
        #[serde(default)]
        server_url: String,
        repo: String,
        #[serde(default)]
        file_path: String,
        #[serde(default = "default_secret_update")]
        token: SecretUpdate,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default)]
        trusted_certificate: Option<String>,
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
        api_url: String,
        credential_configured: bool,
        allow_insecure_http: bool,
        trusted_certificate: Option<String>,
    },
    Gitee {
        gist_id: String,
        filename: String,
        api_url: String,
        credential_configured: bool,
        allow_insecure_http: bool,
        trusted_certificate: Option<String>,
    },
    Gitea {
        server_url: String,
        repo: String,
        file_path: String,
        credential_configured: bool,
        allow_insecure_http: bool,
        trusted_certificate: Option<String>,
    },
    Gitlab {
        server_url: String,
        repo: String,
        file_path: String,
        credential_configured: bool,
        allow_insecure_http: bool,
        trusted_certificate: Option<String>,
    },
    Cnb {
        server_url: String,
        repo: String,
        file_path: String,
        credential_configured: bool,
        allow_insecure_http: bool,
        trusted_certificate: Option<String>,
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
    /// Account UUIDs corresponding to `accounts_needing_oauth` for unambiguous client matching.
    #[serde(default)]
    pub accounts_needing_oauth_ids: Vec<String>,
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
    #[ts(type = "number")]
    pub remote_contact_count: u32,
    #[ts(type = "number")]
    pub remote_openpgp_key_count: u32,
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
    #[ts(optional, type = "string")]
    pub recovery_key: Option<SecretValue>,
    #[serde(default)]
    pub confirm_merge: Option<E2eeMergeStrategy>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum E2eeSetupOrUnlockOutcome {
    Ready {
        status: Box<E2eeSyncStatus>,
        #[serde(default)]
        created_new_vault: bool,
        #[ts(optional)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery_key: Option<E2eeRecoveryKey>,
    },
    NeedsMergeConfirmation {
        preview: E2eeMergePreview,
    },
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

/// Asks for the vault's recovery phrase after checking the sync passphrase.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct E2eeRecoveryKeyRequest {
    #[ts(type = "string")]
    pub passphrase: SecretValue,
}

/// The recovery phrase, split into words so the UI can number or wrap them.
/// It is the vault key in readable form: show it, copy it or save it, never log it.
#[derive(Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct E2eeRecoveryKey {
    pub words: Vec<String>,
}

impl std::fmt::Debug for E2eeRecoveryKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("E2eeRecoveryKey([REDACTED])")
    }
}

/// Resets the sync passphrase with the recovery phrase instead of the old one.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct E2eeResetPassphraseRequest {
    #[ts(type = "string")]
    pub recovery_key: SecretValue,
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
    /// The sync passphrase of the archive, when the user still has it.
    #[serde(default)]
    #[ts(optional, type = "string")]
    pub passphrase: Option<SecretValue>,
    /// The archive's recovery phrase; exactly one of the two unlocks it.
    #[serde(default)]
    #[ts(optional, type = "string")]
    pub recovery_key: Option<SecretValue>,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct E2eeBackupImportRequest {
    pub backup_token: String,
    #[serde(default)]
    #[ts(optional, type = "string")]
    pub passphrase: Option<SecretValue>,
    #[serde(default)]
    #[ts(optional, type = "string")]
    pub recovery_key: Option<SecretValue>,
    #[serde(default)]
    pub strategy: E2eeMergeStrategy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct E2eeBackupImportOutcome {
    #[ts(type = "number")]
    pub applied_records: u32,
    pub accounts_needing_oauth: Vec<String>,
    /// Account UUIDs corresponding to `accounts_needing_oauth` for unambiguous client matching.
    #[serde(default)]
    pub accounts_needing_oauth_ids: Vec<String>,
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
    pub const ACCOUNT_ORDER: &str = "pref_account_order";
    pub const SENDER_IDENTITY: &str = "sender_identity";
    pub const IDENTITY_DISMISSAL: &str = "identity_dismissal";
    pub const SENT_FOLDER_TARGET: &str = "sent_folder_target";
    pub const FOLDER_ROLE_OVERRIDE: &str = "folder_role_override";
    pub const FOLDER_PREF: &str = "folder_pref";
    pub const SIGNATURE: &str = "signature";
    pub const SIGNATURE_BINDING: &str = "signature_binding";
    pub const SIGNATURE_REPLY_BINDING: &str = "signature_reply_binding";
    pub const TEMPLATE: &str = "template";
    pub const TEMPLATE_BINDING: &str = "template_binding";
    pub const MAIL_CATEGORY: &str = "mail_category";
    pub const MAIL_TAG: &str = "mail_tag";
    pub const MESSAGE_TAG: &str = "message_tag";
    pub const SENDER_RULE: &str = "sender_rule";
    pub const MAIL_RULE: &str = "mail_rule";
    pub const CONTACT_GROUP: &str = "contact_group";
    pub const CONTACT: &str = "contact";
    pub const CONTACT_AGGREGATION: &str = "contact_aggregation";
    pub const CONTACT_SUPPRESSION: &str = "contact_suppression";
    pub const OPENPGP_KEY: &str = "openpgp_key";
    pub const OPENPGP_SENDER_KEY: &str = "openpgp_sender_key";
    pub const PREF_GENERAL: &str = "pref_general";
    pub const PREF_APPEARANCE: &str = "pref_appearance";
    pub const PREF_MAIL: &str = "pref_mail";
    pub const PREF_SECURITY: &str = "pref_security";
    pub const PREF_COMPOSE: &str = "pref_compose";
    pub const PREF_TRANSLATION: &str = "pref_translation";
    pub const PREF_ASSISTANT: &str = "pref_assistant";
    pub const PREF_NOW: &str = "pref_now";
    pub const PREF_PROFILES: &str = "pref_profiles";
    pub const PROFILES_KEY: &str = "pref_profiles:singleton";
    pub const ACCOUNT_GROUPS: &str = "pref_account_groups";
    pub const ACCOUNT_GROUPS_KEY: &str = "pref_account_groups:singleton";
    pub const PREF_SIDEBAR: &str = "pref_sidebar";
    pub const PREF_ALERT_RULES: &str = "pref_alert_rules";
    pub const PREF_AI: &str = "pref_ai";
    pub const PREF_NETWORK: &str = "pref_network";
    pub const PREF_OFFLINE: &str = "pref_offline";
    pub const ACCOUNT_OFFLINE: &str = "account_offline";
    pub const SECRET_ACCOUNT: &str = "secret_account";
    pub const SECRET_IDENTITY_SMTP: &str = "secret_identity_smtp";
    pub const SECRET_AI: &str = "secret_ai";
    pub const SECRET_TRANSLATION: &str = "secret_translation";
    pub const SECRET_NETWORK: &str = "secret_network";
    pub const SECRET_OPENPGP: &str = "secret_openpgp";

    pub fn is_known(kind: &str) -> bool {
        matches!(
            kind,
            ACCOUNT
                | ACCOUNT_ORDER
                | SENDER_IDENTITY
                | IDENTITY_DISMISSAL
                | SENT_FOLDER_TARGET
                | FOLDER_ROLE_OVERRIDE
                | FOLDER_PREF
                | SIGNATURE
                | SIGNATURE_BINDING
                | SIGNATURE_REPLY_BINDING
                | TEMPLATE
                | TEMPLATE_BINDING
                | MAIL_CATEGORY
                | MAIL_TAG
                | MESSAGE_TAG
                | SENDER_RULE
                | MAIL_RULE
                | CONTACT_GROUP
                | CONTACT
                | CONTACT_AGGREGATION
                | CONTACT_SUPPRESSION
                | OPENPGP_KEY
                | OPENPGP_SENDER_KEY
                | PREF_GENERAL
                | PREF_APPEARANCE
                | PREF_MAIL
                | PREF_SECURITY
                | PREF_COMPOSE
                | PREF_TRANSLATION
                | PREF_ASSISTANT
                | PREF_NOW
                | PREF_PROFILES
                | ACCOUNT_GROUPS
                | PREF_SIDEBAR
                | PREF_ALERT_RULES
                | PREF_AI
                | PREF_NETWORK
                | PREF_OFFLINE
                | ACCOUNT_OFFLINE
                | SECRET_ACCOUNT
                | SECRET_IDENTITY_SMTP
                | SECRET_AI
                | SECRET_TRANSLATION
                | SECRET_NETWORK
                | SECRET_OPENPGP
        )
    }

    pub fn is_secret(kind: &str) -> bool {
        matches!(
            kind,
            SECRET_ACCOUNT
                | SECRET_IDENTITY_SMTP
                | SECRET_AI
                | SECRET_TRANSLATION
                | SECRET_NETWORK
                | SECRET_OPENPGP
        )
    }

    pub fn enabled_by(kind: &str, categories: &super::E2eeSyncCategories) -> bool {
        match kind {
            ACCOUNT | ACCOUNT_ORDER | SENDER_IDENTITY | IDENTITY_DISMISSAL | SENT_FOLDER_TARGET
            | FOLDER_ROLE_OVERRIDE | FOLDER_PREF => categories.accounts,
            CONTACT_GROUP | CONTACT | CONTACT_AGGREGATION | CONTACT_SUPPRESSION => {
                categories.contacts
            }
            OPENPGP_KEY | OPENPGP_SENDER_KEY => categories.openpgp,
            SECRET_ACCOUNT | SECRET_IDENTITY_SMTP | SECRET_AI | SECRET_TRANSLATION => {
                categories.secrets
            }
            SECRET_OPENPGP => categories.openpgp && categories.secrets,
            SECRET_NETWORK => categories.network_routes && categories.secrets,
            SIGNATURE
            | SIGNATURE_BINDING
            | SIGNATURE_REPLY_BINDING
            | TEMPLATE
            | TEMPLATE_BINDING => categories.compose_assets,
            MAIL_CATEGORY | MAIL_TAG | MESSAGE_TAG | SENDER_RULE | MAIL_RULE => categories.organize,
            PREF_GENERAL | PREF_APPEARANCE | PREF_MAIL | PREF_SECURITY | PREF_COMPOSE
            | PREF_TRANSLATION | PREF_ASSISTANT | PREF_NOW | PREF_PROFILES | ACCOUNT_GROUPS
            | PREF_SIDEBAR | PREF_ALERT_RULES | PREF_AI => categories.preferences,
            PREF_NETWORK => categories.network_routes,
            PREF_OFFLINE | ACCOUNT_OFFLINE => categories.offline_cache,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{E2eeBackendKind, is_official_provider_url};

    #[test]
    fn official_provider_url_handles_trailing_dots_and_subdomains() {
        assert!(is_official_provider_url(
            E2eeBackendKind::GithubGist,
            "http://api.github.com."
        ));
        assert!(is_official_provider_url(
            E2eeBackendKind::Gitlab,
            "https://GITLAB.COM.:443/"
        ));
        assert!(is_official_provider_url(
            E2eeBackendKind::Gitee,
            "http://gitee.com.."
        ));
        assert!(is_official_provider_url(
            E2eeBackendKind::Cnb,
            "https://api.cnb.cool."
        ));
        assert!(!is_official_provider_url(
            E2eeBackendKind::Gitlab,
            "https://gitlab.example.com."
        ));
        assert!(!is_official_provider_url(
            E2eeBackendKind::Webdav,
            "https://github.com"
        ));
    }
}
