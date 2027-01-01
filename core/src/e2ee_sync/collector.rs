//! Layer 1 entity collection, encryption, preview, and topological `RemoteApply`.
//!
//! Enforces:
//! - Separation of non-sensitive config records and `secret_*` records.
//! - OAuth `refresh_token` / `access_token` are NEVER collected or applied.
//! - `MailBackend::Local` accounts are NEVER collected or applied.
//! - Duplicate-account reconciliation on first merge (`email + backend + host`).
//! - Topological application order with `e2ee_sync_pending` fallback for missing parents.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::accounts::AccountService;
use crate::accounts::types::{MailConnection, RouteConfig};
use crate::ai::AiSettings;
use crate::error::{AppError, ErrorCode};
use crate::secrets::{SecretStore, SecretValue};
use crate::settings::{
    AppearanceSettings, AssistantSettings, CloseBehavior, ComposeSettings, GeneralSettings,
    MailProfile, MailSettings, NETWORK_PROXY_PASSWORD_SECRET, NetworkSettings, NotificationScope,
    NowSettings, OfflineWindow, ProfilesSettings, QuoteFoldMode, SecuritySettings, ServiceRoute,
    SettingsStore, SidebarSettings, TranslationProviderId, TranslationSettings, UpdateSource,
};
use crate::storage::bodies::StoredBlob;
use crate::storage::e2ee_sync::{
    E2eeSyncRecordRow, SyncedAccountPayload, SyncedContactAggregationPayload,
    SyncedContactGroupPayload, SyncedContactPayload, SyncedContactSuppressionPayload,
    SyncedFolderPrefPayload, SyncedFolderRoleOverridePayload, SyncedIdentityDismissalPayload,
    SyncedIdentityPayload, SyncedMailRulePayload, SyncedMailTagPayload, SyncedMessageTagPayload,
    SyncedOpenPgpKeyPayload, SyncedOpenPgpSecretPayload, SyncedOpenPgpSenderKeyPayload,
    SyncedSenderRulePayload, SyncedSentFolderTargetPayload, SyncedSignatureBindingPayload,
    SyncedSignaturePayload, SyncedTemplateBindingPayload, SyncedTemplatePayload, account_dedup_key,
    account_secret_refs_from_snapshot,
};

fn is_valid_hmac_hex(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_hmac_record_kind(kind: &str) -> bool {
    matches!(
        kind,
        record_kinds::SENDER_RULE
            | record_kinds::IDENTITY_DISMISSAL
            | record_kinds::MESSAGE_TAG
            | record_kinds::FOLDER_PREF
            | record_kinds::CONTACT_AGGREGATION
            | record_kinds::CONTACT_SUPPRESSION
            | record_kinds::OPENPGP_SENDER_KEY
    )
}

fn is_legacy_placeholder_key(key: &str) -> bool {
    matches!(
        key,
        "signature:batch"
            | "signature:default"
            | "template:batch"
            | "template_binding:default"
            | "template_binding:account"
    )
}

use super::crypto::{
    VaultDek, decrypt_record, derive_meta_key, encrypt_record, hmac_record_id, sha256_hex,
};
use super::hlc::HlcTimestamp;
use super::model::{
    E2eeMergePreview, E2eeSyncCategories, StoredProfilesProjection, SyncDocument,
    SyncRecordEnvelope, record_kinds,
};

pub const CURRENT_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncedPrefOfflinePayload {
    #[serde(default)]
    offline_window: OfflineWindow,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncedAccountOfflinePayload {
    #[serde(default)]
    offline_window: Option<OfflineWindow>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SyncedAccountOrderPayload {
    account_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum SyncedPinnedItem {
    Tag {
        id: String,
    },
    Folder {
        account_id: String,
        remote_name: String,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SyncedSidebarPayload {
    header: Vec<String>,
    main: Vec<String>,
    more: Vec<String>,
    hidden: Vec<String>,
    sections: Vec<String>,
    hide_tags_section: bool,
    pinned_tag_ids: Vec<String>,
    pinned_items: Vec<SyncedPinnedItem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SyncedAlertRulesPayload {
    muted_accounts: Vec<String>,
    muted_senders: Vec<String>,
    notification_scope: NotificationScope,
    badge_excluded_accounts: Vec<String>,
    badge_include_reminders: bool,
}

#[derive(Clone, Copy)]
pub(super) enum ProfileTransfer<'a> {
    Cloud(Option<&'a BTreeMap<String, SyncRecordEnvelope>>),
    Backup,
}

impl<'a> ProfileTransfer<'a> {
    fn manifest(self) -> Option<&'a BTreeMap<String, SyncRecordEnvelope>> {
        match self {
            Self::Cloud(records) => records,
            Self::Backup => None,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProfilePreferences<'a> {
    profiles: &'a [MailProfile],
    shortcut_slots: &'a [Option<Uuid>],
    #[serde(skip_serializing_if = "Option::is_none")]
    active_profile_id: Option<Uuid>,
}

fn profile_bytes(
    state: &ProfilesSettings,
    transfer: ProfileTransfer<'_>,
) -> Result<Vec<u8>, AppError> {
    serde_json::to_vec(&ProfilePreferences {
        profiles: &state.profiles,
        shortcut_slots: &state.shortcut_slots,
        active_profile_id: match transfer {
            ProfileTransfer::Cloud(_) => None,
            ProfileTransfer::Backup => state.active_profile_id,
        },
    })
    .map_err(|_| AppError::new(ErrorCode::Internal))
}

fn decode_profile_bytes(bytes: &[u8]) -> Result<ProfilesSettings, AppError> {
    serde_json::from_slice::<ProfilesSettings>(bytes)
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?
        .normalized()
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))
}

/// Serializes `AppearanceSettings` for sync/backup in a wire format older clients can read.
///
/// Clients up to `mobile-v0.1.0-beta.1` deserialize `foldQuotedReplies` as a boolean, so the
/// field stays boolean on the wire (`true` folds, `false` never folds) and the three-state
/// mode travels in the additive `quoteFoldMode` field, which older clients ignore.
fn encode_synced_appearance(appearance: &AppearanceSettings) -> Result<Vec<u8>, AppError> {
    let mode = match appearance.fold_quoted_replies {
        QuoteFoldMode::Invalid => QuoteFoldMode::default(),
        valid => valid,
    };
    let normalized = AppearanceSettings {
        fold_quoted_replies: mode,
        ..appearance.clone()
    };
    let mut value =
        serde_json::to_value(&normalized).map_err(|_| AppError::new(ErrorCode::Internal))?;
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "foldQuotedReplies".to_owned(),
            serde_json::Value::Bool(mode != QuoteFoldMode::Never),
        );
        if mode == QuoteFoldMode::ConversationOnly {
            object.insert(
                "quoteFoldMode".to_owned(),
                serde_json::to_value(mode).map_err(|_| AppError::new(ErrorCode::Internal))?,
            );
        } else {
            object.remove("quoteFoldMode");
        }
    }
    serde_json::to_vec(&value).map_err(|_| AppError::new(ErrorCode::Internal))
}

/// Decodes a synced `pref_appearance` payload.
///
/// Accepts legacy boolean payloads, new boolean + `quoteFoldMode` payloads and the
/// intermediate string-only payloads some desktop builds already wrote. The record
/// plaintext is AEAD-authenticated, so a decode failure means format incompatibility
/// with a newer writer rather than corruption or tampering.
fn decode_synced_appearance(plain: &[u8]) -> Result<AppearanceSettings, AppError> {
    let value = serde_json::from_slice::<serde_json::Value>(plain)
        .map_err(|_| AppError::new(ErrorCode::SyncVaultIncompatible))?;
    let wire_mode = value
        .get("quoteFoldMode")
        .cloned()
        .and_then(|raw| serde_json::from_value::<QuoteFoldMode>(raw).ok())
        .filter(|mode| *mode != QuoteFoldMode::Invalid);
    let mut appearance = serde_json::from_value::<AppearanceSettings>(value)
        .map_err(|_| AppError::new(ErrorCode::SyncVaultIncompatible))?;
    if let Some(mode) = wire_mode {
        appearance.fold_quoted_replies = mode;
    }
    Ok(appearance)
}

/// Whether two synced `pref_appearance` payloads decode to the same settings.
///
/// Clients of different versions encode the same settings to different bytes
/// (boolean vs string `foldQuotedReplies`, struct field order vs sorted JSON keys),
/// so unchanged appearance must be compared semantically instead of by hash.
fn appearance_wire_matches(local_plain: &[u8], remote_plain: &[u8]) -> bool {
    match (
        decode_synced_appearance(local_plain),
        decode_synced_appearance(remote_plain),
    ) {
        (Ok(local), Ok(remote)) => local == remote,
        _ => false,
    }
}

fn profile_mailboxes(service: &AccountService) -> Result<HashMap<Uuid, bool>, AppError> {
    Ok(service
        .list()?
        .into_iter()
        .filter(|account| !matches!(account.connection, MailConnection::Local { .. }))
        .filter_map(|account| Some((Uuid::parse_str(&account.id).ok()?, account.can_send())))
        .collect())
}

fn remap_profile_mailboxes(
    mut state: ProfilesSettings,
    mut resolve: impl FnMut(Uuid) -> Option<(Uuid, bool)>,
) -> ProfilesSettings {
    for profile in &mut state.profiles {
        profile.account_ids = profile
            .account_ids
            .iter()
            .filter_map(|id| resolve(*id).map(|(id, _)| id))
            .collect();
        profile.account_ids.sort_unstable();
        profile.account_ids.dedup();
        profile.default_sender_account_id = profile
            .default_sender_account_id
            .and_then(&mut resolve)
            .and_then(|(id, can_send)| {
                (can_send && profile.account_ids.contains(&id)).then_some(id)
            });
    }
    state
}

fn portable_profiles(
    state: ProfilesSettings,
    mailboxes: &HashMap<Uuid, bool>,
    account_aliases: &BTreeMap<String, String>,
    tombstoned_accounts: &HashSet<String>,
) -> ProfilesSettings {
    remap_profile_mailboxes(state, |id| {
        let can_send = *mailboxes.get(&id)?;
        let id_text = id.to_string();
        let vault_id = account_aliases.get(&id_text).unwrap_or(&id_text);
        if tombstoned_accounts.contains(vault_id) {
            return None;
        }
        Some((Uuid::parse_str(vault_id).ok()?, can_send))
    })
}

fn preserve_unavailable_memberships(
    portable: &mut ProfilesSettings,
    remote: ProfilesSettings,
    known_mailboxes: &HashSet<String>,
    tombstoned_accounts: &HashSet<String>,
    previous_projection: Option<&StoredProfilesProjection>,
) {
    let unavailable = |account_id: Uuid| {
        let id = account_id.to_string();
        !tombstoned_accounts.contains(&id)
            && (!known_mailboxes.contains(&id)
                || previous_projection.is_some_and(|projection| {
                    projection.unavailable_accounts.contains(&account_id)
                }))
    };
    let remote_by_id: HashMap<_, _> = remote.profiles.into_iter().map(|p| (p.id, p)).collect();
    for profile in &mut portable.profiles {
        let Some(remote) = remote_by_id.get(&profile.id) else {
            continue;
        };
        profile.account_ids.extend(
            remote
                .account_ids
                .iter()
                .copied()
                .filter(|id| unavailable(*id)),
        );
        profile.account_ids.sort_unstable();
        profile.account_ids.dedup();
        if profile.default_sender_account_id.is_none() {
            profile.default_sender_account_id = remote
                .default_sender_account_id
                .filter(|id| unavailable(*id) && profile.account_ids.contains(id));
        }
    }
}

fn apply_manifest_account_status(
    tombstones: &mut HashSet<String>,
    records: Option<&BTreeMap<String, SyncRecordEnvelope>>,
) {
    for env in records
        .into_iter()
        .flat_map(BTreeMap::values)
        .filter(|env| {
            env.kind == record_kinds::ACCOUNT && env.schema_version <= CURRENT_SCHEMA_VERSION
        })
    {
        if env.deleted {
            tombstones.insert(env.id.clone());
        } else {
            tombstones.remove(&env.id);
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountSecretPayload {
    /// Non-OAuth receive password (IMAP / EWS / POP3).
    pub receive_password: Option<String>,
    /// Separate SMTP password when not shared.
    pub submit_password: Option<String>,
    /// Custom account proxy password if configured.
    pub proxy_password: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentitySmtpSecretPayload {
    pub password: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AiSecretPayload {
    pub api_key: Option<String>,
    pub headers_json: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TranslationSecretPayload {
    pub api_key: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NetworkSecretPayload {
    pub password: String,
}

fn network_secret_key(record_id: &str) -> Option<&'static str> {
    match record_id {
        "default" => Some(NETWORK_PROXY_PASSWORD_SECRET),
        "translation" => Some("mailx/translation/proxy-password"),
        "ai" => Some("mailx/ai/proxy-password"),
        _ => None,
    }
}

/// Result of collecting all local Layer 1 records ready to merge/encrypt.
pub struct CollectedLocalState {
    pub records: BTreeMap<String, SyncRecordEnvelope>,
    /// Map of `blob_hash -> raw plaintext bytes` referenced by signatures/templates.
    pub blobs: BTreeMap<String, Vec<u8>>,
    /// Map of `record_key -> payload_hash` for net-change detection.
    pub payload_hashes: HashMap<String, String>,
    /// Record keys that did not yet have a tracking row in `e2ee_sync_records`.
    pub untracked_keys: HashSet<String>,
    pub updated_hlc: HlcTimestamp,
}

/// Result of applying winning remote records locally.
#[derive(Clone, Debug, Default)]
pub struct ApplyReport {
    pub applied_records: u32,
    pub accounts_changed: bool,
    pub settings_revision: Option<u64>,
    pub affected_account_ids: Vec<String>,
    /// Accounts whose per-account `offline_window` override changed without
    /// requiring full mail-sync/outbox worker restarts.
    pub offline_window_account_ids: Vec<String>,
    /// Record keys whose `e2ee_sync_records` tracking rows were persisted during apply.
    pub applied_keys: HashSet<String>,
    /// True when applying remote records merged duplicate local entities (e.g.
    /// contacts/groups reconciled by natural key), requiring re-collection so the
    /// merged state and retired-duplicate tombstones publish cleanly.
    pub recollect_needed: bool,
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn translation_key_providers() -> [TranslationProviderId; 3] {
    [
        TranslationProviderId::Deepl,
        TranslationProviderId::Microsoft,
        TranslationProviderId::Google,
    ]
}

fn translation_secret_name(provider: TranslationProviderId) -> String {
    format!("mailx/translation/{}", provider.as_str())
}

fn ai_key_secret_name(connection_id: &str) -> String {
    format!("mailx/ai/{connection_id}/api-key")
}

fn ai_headers_secret_name(connection_id: &str) -> String {
    format!("mailx/ai/{connection_id}/headers")
}

/// Collects all local Layer 1 entities matching `categories`, updates/reuses their
/// HLCs in `e2ee_sync_records`, and encrypts each into a `SyncRecordEnvelope`.
fn normalize_raw_hmac_dirty_rows(
    storage: &crate::storage::Storage,
    meta_key: &[u8; 32],
    account_aliases: &BTreeMap<String, String>,
    existing_rows: &mut HashMap<String, E2eeSyncRecordRow>,
) {
    let map_account_id = |local_id: &str| -> String {
        account_aliases
            .get(local_id)
            .cloned()
            .unwrap_or_else(|| local_id.to_owned())
    };
    let stale_keys: Vec<String> = existing_rows
        .iter()
        .filter(|(k, r)| {
            is_legacy_placeholder_key(k)
                || (is_hmac_record_kind(&r.kind) && !is_valid_hmac_hex(&r.record_id))
        })
        .map(|(k, _)| k.clone())
        .collect();
    for old_key in stale_keys {
        if let Some(raw_row) = existing_rows.remove(&old_key) {
            let _ = storage.delete_e2ee_sync_record(&old_key);
            if is_legacy_placeholder_key(&old_key) {
                continue;
            }
            let stripped = raw_row
                .record_id
                .strip_prefix("raw:")
                .unwrap_or(&raw_row.record_id);
            let natural = match raw_row.kind.as_str() {
                record_kinds::IDENTITY_DISMISSAL => {
                    if let Some((acct, addr)) = stripped.split_once(':') {
                        format!("{}:{}", map_account_id(acct), addr.to_ascii_lowercase())
                    } else {
                        stripped.to_ascii_lowercase()
                    }
                }
                record_kinds::MESSAGE_TAG | record_kinds::FOLDER_PREF => {
                    if let Some((acct, rest)) = stripped.split_once('\n') {
                        format!("{}\n{rest}", map_account_id(acct))
                    } else {
                        stripped.to_owned()
                    }
                }
                record_kinds::CONTACT_AGGREGATION => {
                    if let Some((addr, sn_key)) = stripped.split_once('\n') {
                        format!("{}\n{sn_key}", addr.to_ascii_lowercase())
                    } else {
                        format!("{}\n", stripped.to_ascii_lowercase())
                    }
                }
                _ => stripped.to_ascii_lowercase(),
            };
            let hashed_id = hmac_record_id(meta_key, &raw_row.kind, &natural);
            let hashed_key = format!("{}:{hashed_id}", raw_row.kind);
            let take_raw = existing_rows
                .get(&hashed_key)
                .is_none_or(|prev| raw_row.hlc > prev.hlc);
            if take_raw {
                let normalized = E2eeSyncRecordRow {
                    record_key: hashed_key.clone(),
                    kind: raw_row.kind,
                    record_id: hashed_id,
                    hlc: raw_row.hlc,
                    deleted: raw_row.deleted,
                    deleted_at_ms: raw_row.deleted_at_ms,
                    dirty: true,
                    payload_hash: None,
                };
                let _ = storage.upsert_e2ee_sync_record(&normalized);
                existing_rows.insert(hashed_key, normalized);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_local_records(
    service: &AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    dek: &VaultDek,
    vault_id: &str,
    categories: &E2eeSyncCategories,
    account_aliases: &BTreeMap<String, String>,
    now_ms: u64,
    transfer: ProfileTransfer<'_>,
) -> Result<CollectedLocalState, AppError> {
    let storage = service.storage();
    let state_row = storage.ensure_e2ee_sync_state()?;
    let device_id = state_row.device_id.clone();
    let mut clock = HlcTimestamp::parse(&state_row.last_hlc).unwrap_or_else(HlcTimestamp::zero);
    let meta_key =
        derive_meta_key(dek, vault_id).map_err(|_| AppError::new(ErrorCode::Internal))?;

    let mut existing_rows: HashMap<String, E2eeSyncRecordRow> = storage
        .list_e2ee_sync_records()?
        .into_iter()
        .map(|r| (r.record_key.clone(), r))
        .collect();
    for row in existing_rows.values() {
        if let Some(parsed) = HlcTimestamp::parse(&row.hlc)
            && parsed > clock
        {
            clock = parsed;
        }
    }

    let map_account_id = |local_id: &str| -> String {
        account_aliases
            .get(local_id)
            .cloned()
            .unwrap_or_else(|| local_id.to_owned())
    };

    // Normalize any local unhashed HMAC-keyed dirty markers (written while
    // locked without VaultDek) into their canonical HMAC keys, and purge legacy
    // placeholder keys so raw emails or bogus keys NEVER leave the device as tombstones.
    normalize_raw_hmac_dirty_rows(storage, &meta_key, account_aliases, &mut existing_rows);

    // Accounts remotely tombstoned on another device are kept in local SQLite
    // for cached-mail safety, so do not re-export them as live unless the user
    // explicitly mutated them locally (`row.dirty == true`).
    let remotely_tombstoned_accounts: HashSet<String> = existing_rows
        .values()
        .filter(|r| r.kind == record_kinds::ACCOUNT && r.deleted && !r.dirty)
        .map(|r| r.record_id.clone())
        .collect();
    // OpenPGP keys holding a local private key are likewise preserved locally
    // when another device deletes its copy, so do not re-export them as live
    // unless the user explicitly mutates/re-imports them locally.
    let remotely_tombstoned_openpgp_keys: HashSet<String> = existing_rows
        .values()
        .filter(|r| r.kind == record_kinds::OPENPGP_KEY && r.deleted && !r.dirty)
        .map(|r| r.record_id.clone())
        .collect();

    let pending_keys: HashSet<String> = storage
        .list_e2ee_pending()
        .unwrap_or_default()
        .into_iter()
        .map(|(k, _)| k)
        .collect();

    let mut plain_entries: Vec<(String, String, Vec<u8>)> = Vec::new();
    let mut prebuilt_envelopes: BTreeMap<String, (SyncRecordEnvelope, Option<String>)> =
        BTreeMap::new();
    // Record keys that still exist locally even if temporarily unreadable (e.g. locked OS keychain),
    // so the tombstone loop does not falsely emit a deletion tombstone for them.
    let mut preserved_live_keys: HashSet<String> = HashSet::new();
    let mut blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let remote_profiles = transfer
        .manifest()
        .and_then(|records| records.get(record_kinds::PROFILES_KEY))
        .filter(|env| {
            env.kind == record_kinds::PREF_PROFILES
                && env.schema_version <= CURRENT_SCHEMA_VERSION
                && !env.deleted
        });
    let mut profiles_for_publication = None;
    let previous_profile_projection = state_row
        .config
        .profiles_projection
        .as_ref()
        .filter(|projection| projection.vault_id == vault_id);

    // 1. Accounts & optional account secrets
    if categories.accounts || categories.secrets {
        let exported_accounts = storage.export_synced_accounts()?;
        for (mut acct, (recv_ref, submit_ref, proxy_ref)) in exported_accounts {
            let vault_acct_id = map_account_id(&acct.id);
            if remotely_tombstoned_accounts.contains(&vault_acct_id) {
                continue;
            }
            acct.id = vault_acct_id.clone();
            if !categories.network_routes {
                acct.route = RouteConfig::Inherit;
            }
            if categories.accounts {
                if let (Some(crate::accounts::types::AccountIcon::Custom { hash, .. }), Some(size)) =
                    (&acct.icon, acct.icon_blob_size)
                    && !blobs.contains_key(hash)
                    && let Ok(raw) = storage.blobs.read(&StoredBlob {
                        sha256: hash.clone(),
                        size,
                    })
                {
                    blobs.insert(hash.clone(), raw);
                }
                let bytes =
                    serde_json::to_vec(&acct).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((
                    record_kinds::ACCOUNT.to_owned(),
                    vault_acct_id.clone(),
                    bytes,
                ));
            }
            if categories.secrets {
                let receive_password = if acct.oauth_binding.is_none() {
                    recv_ref
                        .as_deref()
                        .and_then(|r| secrets.get(r).ok().flatten())
                        .map(|s| s.expose_secret().to_owned())
                } else {
                    None
                };
                let submit_password = if acct.oauth_binding.is_none() {
                    submit_ref
                        .as_deref()
                        .and_then(|r| secrets.get(r).ok().flatten())
                        .map(|s| s.expose_secret().to_owned())
                } else {
                    None
                };
                let proxy_password = if categories.network_routes {
                    proxy_ref
                        .as_deref()
                        .and_then(|r| secrets.get(r).ok().flatten())
                        .map(|s| s.expose_secret().to_owned())
                } else {
                    None
                };
                if receive_password.is_some()
                    || submit_password.is_some()
                    || proxy_password.is_some()
                {
                    let sec = AccountSecretPayload {
                        receive_password,
                        submit_password,
                        proxy_password,
                    };
                    let bytes =
                        serde_json::to_vec(&sec).map_err(|_| AppError::new(ErrorCode::Internal))?;
                    plain_entries.push((
                        record_kinds::SECRET_ACCOUNT.to_owned(),
                        vault_acct_id,
                        bytes,
                    ));
                }
            }
        }

        let exported_identities = storage.export_synced_identities()?;
        let mut live_exported_identities = HashSet::new();
        for (mut ident, smtp_secret_ref) in exported_identities {
            ident.account_id = map_account_id(&ident.account_id);
            if remotely_tombstoned_accounts.contains(&ident.account_id) {
                continue;
            }
            live_exported_identities.insert(ident.id.clone());
            if categories.accounts {
                let bytes =
                    serde_json::to_vec(&ident).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((
                    record_kinds::SENDER_IDENTITY.to_owned(),
                    ident.id.clone(),
                    bytes,
                ));
            }
            if categories.secrets
                && let Some(sref) = smtp_secret_ref
                && let Some(pw) = secrets.get(&sref).ok().flatten()
            {
                let sec = IdentitySmtpSecretPayload {
                    password: pw.expose_secret().to_owned(),
                };
                let bytes =
                    serde_json::to_vec(&sec).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((
                    record_kinds::SECRET_IDENTITY_SMTP.to_owned(),
                    ident.id.clone(),
                    bytes,
                ));
            }
        }

        if categories.accounts {
            for mut dismissal in storage.export_synced_identity_dismissals()? {
                dismissal.account_id = map_account_id(&dismissal.account_id);
                if remotely_tombstoned_accounts.contains(&dismissal.account_id) {
                    continue;
                }
                let natural = format!(
                    "{}:{}",
                    dismissal.account_id,
                    dismissal.address.to_ascii_lowercase()
                );
                let rec_id = hmac_record_id(&meta_key, record_kinds::IDENTITY_DISMISSAL, &natural);
                let bytes = serde_json::to_vec(&dismissal)
                    .map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((record_kinds::IDENTITY_DISMISSAL.to_owned(), rec_id, bytes));
            }
            for mut target in storage.export_synced_sent_folder_targets()? {
                if target.scope == "account" {
                    target.target_id = map_account_id(&target.target_id);
                    if remotely_tombstoned_accounts.contains(&target.target_id) {
                        continue;
                    }
                } else if target.scope == "identity"
                    && !live_exported_identities.contains(&target.target_id)
                {
                    continue;
                }
                let rec_id = format!("{}:{}", target.scope, target.target_id);
                let bytes =
                    serde_json::to_vec(&target).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((record_kinds::SENT_FOLDER_TARGET.to_owned(), rec_id, bytes));
            }
            for mut ov in storage.export_synced_folder_role_overrides()? {
                ov.account_id = map_account_id(&ov.account_id);
                if remotely_tombstoned_accounts.contains(&ov.account_id) {
                    continue;
                }
                let rec_id = format!("{}:{}", ov.account_id, ov.role);
                let bytes =
                    serde_json::to_vec(&ov).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((record_kinds::FOLDER_ROLE_OVERRIDE.to_owned(), rec_id, bytes));
            }
            for mut fp in storage.export_synced_folder_prefs()? {
                fp.account_id = map_account_id(&fp.account_id);
                if remotely_tombstoned_accounts.contains(&fp.account_id) {
                    continue;
                }
                let rec_id = hmac_record_id(
                    &meta_key,
                    record_kinds::FOLDER_PREF,
                    &format!("{}\n{}", fp.account_id, fp.remote_name),
                );
                let bytes =
                    serde_json::to_vec(&fp).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((record_kinds::FOLDER_PREF.to_owned(), rec_id, bytes));
            }
            let snap = settings.get()?;
            let mut mapped_order = Vec::new();
            let mut seen_order = HashSet::new();
            for id in &snap.settings.layout.account_order {
                if storage
                    .account_backend(id)
                    .ok()
                    .is_some_and(|b| b.backend == crate::accounts::backend::MailBackend::Local)
                {
                    continue;
                }
                let mapped = map_account_id(id);
                if remotely_tombstoned_accounts.contains(&mapped) {
                    continue;
                }
                if seen_order.insert(mapped.clone()) {
                    mapped_order.push(mapped);
                }
            }
            let order_key = format!("{}:singleton", record_kinds::ACCOUNT_ORDER);
            if matches!(transfer, ProfileTransfer::Backup)
                || !mapped_order.is_empty()
                || existing_rows.get(&order_key).is_some_and(|r| !r.deleted)
            {
                let bytes = serde_json::to_vec(&SyncedAccountOrderPayload {
                    account_ids: mapped_order,
                })
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((
                    record_kinds::ACCOUNT_ORDER.to_owned(),
                    "singleton".to_owned(),
                    bytes,
                ));
            }
        }
    }

    if categories.offline_cache {
        for (local_id, offline_window) in storage.export_account_offline_windows()? {
            let vault_acct_id = map_account_id(&local_id);
            if remotely_tombstoned_accounts.contains(&vault_acct_id) {
                continue;
            }
            let payload = SyncedAccountOfflinePayload {
                offline_window: offline_window.map(|w| match w {
                    OfflineWindow::Invalid => OfflineWindow::Off,
                    valid => valid,
                }),
            };
            let bytes =
                serde_json::to_vec(&payload).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::ACCOUNT_OFFLINE.to_owned(),
                vault_acct_id,
                bytes,
            ));
        }
    }

    // 2. Compose assets (Signatures, Templates & Blobs)
    if categories.compose_assets {
        for sig in storage.export_synced_signatures()? {
            for img in &sig.images {
                if !blobs.contains_key(&img.blob_hash)
                    && let Ok(raw) = storage.blobs.read(&StoredBlob {
                        sha256: img.blob_hash.clone(),
                        size: img.size,
                    })
                {
                    blobs.insert(img.blob_hash.clone(), raw);
                }
            }
            let bytes = serde_json::to_vec(&sig).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::SIGNATURE.to_owned(), sig.id.clone(), bytes));
        }
        for mut binding in storage.export_synced_signature_bindings()? {
            if binding.scope == "account" {
                binding.target_id = map_account_id(&binding.target_id);
                if remotely_tombstoned_accounts.contains(&binding.target_id) {
                    continue;
                }
            }
            let rec_id = format!("{}:{}", binding.scope, binding.target_id);
            let bytes =
                serde_json::to_vec(&binding).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::SIGNATURE_BINDING.to_owned(), rec_id, bytes));
        }
        for mut binding in storage.export_synced_reply_signature_bindings()? {
            if binding.scope == "account" {
                binding.target_id = map_account_id(&binding.target_id);
                if remotely_tombstoned_accounts.contains(&binding.target_id) {
                    continue;
                }
            }
            let rec_id = format!("{}:{}", binding.scope, binding.target_id);
            let bytes =
                serde_json::to_vec(&binding).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::SIGNATURE_REPLY_BINDING.to_owned(),
                rec_id,
                bytes,
            ));
        }
        for tmpl in storage.export_synced_templates()? {
            for file in &tmpl.files {
                if !blobs.contains_key(&file.blob_hash)
                    && let Ok(raw) = storage.blobs.read(&StoredBlob {
                        sha256: file.blob_hash.clone(),
                        size: file.size,
                    })
                {
                    blobs.insert(file.blob_hash.clone(), raw);
                }
            }
            let bytes =
                serde_json::to_vec(&tmpl).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::TEMPLATE.to_owned(), tmpl.id.clone(), bytes));
        }
        for mut binding in storage.export_synced_template_bindings()? {
            if binding.scope == "account"
                && let Some(tid) = binding.target_id.as_deref()
            {
                let mapped = map_account_id(tid);
                if remotely_tombstoned_accounts.contains(&mapped) {
                    continue;
                }
                binding.target_id = Some(mapped);
            }
            let rec_id = format!(
                "{}:{}:{}",
                binding.scope,
                binding.target_id.as_deref().unwrap_or("global"),
                binding.kind
            );
            let bytes =
                serde_json::to_vec(&binding).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::TEMPLATE_BINDING.to_owned(), rec_id, bytes));
        }
    }

    // 3. Organize (Mail categories, tags & sender rules)
    if categories.organize {
        for mut cat in storage.export_synced_mail_categories()? {
            if let Some(ref mut rule) = cat.auto_rule {
                rule.account_ids = rule
                    .account_ids
                    .iter()
                    .map(|acct| map_account_id(acct))
                    .filter(|mapped| !remotely_tombstoned_accounts.contains(mapped))
                    .collect();
            }
            let bytes = serde_json::to_vec(&cat).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::MAIL_CATEGORY.to_owned(),
                cat.id.clone(),
                bytes,
            ));
        }
        for tag in storage.export_synced_mail_tags()? {
            let bytes = serde_json::to_vec(&tag).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::MAIL_TAG.to_owned(), tag.id.clone(), bytes));
        }
        for mut msg_tag in storage.export_synced_message_tags()? {
            let mapped = map_account_id(&msg_tag.account_id);
            if remotely_tombstoned_accounts.contains(&mapped) {
                continue;
            }
            msg_tag.account_id = mapped.clone();
            let rec_id = hmac_record_id(
                &meta_key,
                record_kinds::MESSAGE_TAG,
                &format!("{mapped}\n{}", msg_tag.message_id),
            );
            let bytes =
                serde_json::to_vec(&msg_tag).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::MESSAGE_TAG.to_owned(), rec_id, bytes));
        }
        for rule in storage.export_synced_sender_rules()? {
            // Privacy: hash sender email address so raw addresses never appear in outer keys.
            let rec_id = hmac_record_id(
                &meta_key,
                record_kinds::SENDER_RULE,
                &rule.address.to_ascii_lowercase(),
            );
            let bytes =
                serde_json::to_vec(&rule).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::SENDER_RULE.to_owned(), rec_id, bytes));
        }
        for mut mail_rule in storage.export_synced_mail_rules()? {
            if let Some(ref acct) = mail_rule.account_id {
                let mapped = map_account_id(acct);
                if remotely_tombstoned_accounts.contains(&mapped) {
                    continue;
                }
                mail_rule.account_id = Some(mapped);
            }
            let bytes =
                serde_json::to_vec(&mail_rule).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::MAIL_RULE.to_owned(),
                mail_rule.id.clone(),
                bytes,
            ));
        }
    }

    // 3b. Contacts (saved contacts, groups, sender grouping rules, autocomplete suppressions)
    if categories.contacts {
        for group in storage.export_synced_contact_groups()? {
            let bytes =
                serde_json::to_vec(&group).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::CONTACT_GROUP.to_owned(),
                group.id.clone(),
                bytes,
            ));
        }
        for contact in storage.export_synced_contacts()? {
            let bytes =
                serde_json::to_vec(&contact).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::CONTACT.to_owned(), contact.id.clone(), bytes));
        }
        for agg in storage.export_synced_contact_aggregations()? {
            let natural = format!(
                "{}\n{}",
                agg.address.to_ascii_lowercase(),
                agg.sender_name_key
            );
            let rec_id = hmac_record_id(&meta_key, record_kinds::CONTACT_AGGREGATION, &natural);
            let bytes = serde_json::to_vec(&agg).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::CONTACT_AGGREGATION.to_owned(), rec_id, bytes));
        }
        for address in storage.export_synced_contact_suppressions()? {
            let rec_id = hmac_record_id(
                &meta_key,
                record_kinds::CONTACT_SUPPRESSION,
                &address.to_ascii_lowercase(),
            );
            let bytes = serde_json::to_vec(&SyncedContactSuppressionPayload { address })
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::CONTACT_SUPPRESSION.to_owned(), rec_id, bytes));
        }
    }

    // 3c. OpenPGP public keys, per-sender defaults, and opt-in secret keys
    if categories.openpgp {
        for (fingerprint, public_key, secret_opt) in storage.export_synced_openpgp_keys()? {
            if !(matches!(transfer, ProfileTransfer::Cloud(_))
                && remotely_tombstoned_openpgp_keys.contains(&fingerprint))
            {
                let payload = SyncedOpenPgpKeyPayload {
                    fingerprint: fingerprint.clone(),
                    public_key_b64: B64.encode(&public_key),
                };
                let bytes =
                    serde_json::to_vec(&payload).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((
                    record_kinds::OPENPGP_KEY.to_owned(),
                    fingerprint.clone(),
                    bytes,
                ));
            }
            if categories.secrets
                && let Some((sec_bytes, sec_ref)) = secret_opt
            {
                let record_key = format!("{}:{fingerprint}", record_kinds::SECRET_OPENPGP);
                // If cloud sync previously received a `secret_openpgp` tombstone (e.g. from
                // "Clear cloud secrets"), keep the local private key intact without
                // re-uploading it unless the user explicitly mutated/re-imported it locally.
                if matches!(transfer, ProfileTransfer::Cloud(_))
                    && existing_rows
                        .get(&record_key)
                        .is_some_and(|r| r.deleted && !r.dirty)
                {
                    continue;
                }
                let reused_remote = if matches!(transfer, ProfileTransfer::Cloud(_))
                    && let Some(remote_env) = transfer.manifest().and_then(|m| m.get(&record_key))
                    && !remote_env.deleted
                    && let Some(row) = existing_rows.get(&record_key)
                    && !row.deleted
                    && !row.dirty
                    && row.hlc == remote_env.hlc
                    && row.payload_hash.is_some()
                {
                    prebuilt_envelopes.insert(
                        record_key.clone(),
                        (remote_env.clone(), row.payload_hash.clone()),
                    );
                    true
                } else {
                    false
                };
                if !reused_remote {
                    if let Some(protection) = secrets.get(&sec_ref).ok().flatten()
                        && let Ok(unlocked) =
                            crate::openpgp::unlock_secret_bytes(&sec_bytes, &protection)
                    {
                        let payload = SyncedOpenPgpSecretPayload {
                            fingerprint: fingerprint.clone(),
                            secret_key_b64: B64.encode(unlocked.as_slice()),
                        };
                        let bytes = serde_json::to_vec(&payload)
                            .map_err(|_| AppError::new(ErrorCode::Internal))?;
                        plain_entries.push((
                            record_kinds::SECRET_OPENPGP.to_owned(),
                            fingerprint,
                            bytes,
                        ));
                    } else {
                        // Local secret key row exists, but OS keychain/unlock transiently failed:
                        // preserve any remote envelope and do not emit a false tombstone.
                        preserved_live_keys.insert(record_key.clone());
                        if let Some(remote_env) =
                            transfer.manifest().and_then(|m| m.get(&record_key))
                            && !remote_env.deleted
                        {
                            prebuilt_envelopes.insert(
                                record_key,
                                (
                                    remote_env.clone(),
                                    existing_rows
                                        .get(&format!(
                                            "{}:{fingerprint}",
                                            record_kinds::SECRET_OPENPGP
                                        ))
                                        .and_then(|r| r.payload_hash.clone()),
                                ),
                            );
                        }
                    }
                }
            }
        }
        for sender_key in storage.export_synced_openpgp_sender_keys()? {
            let rec_id = hmac_record_id(
                &meta_key,
                record_kinds::OPENPGP_SENDER_KEY,
                &sender_key.address.to_ascii_lowercase(),
            );
            let bytes =
                serde_json::to_vec(&sender_key).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::OPENPGP_SENDER_KEY.to_owned(), rec_id, bytes));
        }
    }

    // 4. Preferences, opt-in Network Routes / Offline Cache & AI/Translation/Proxy secrets
    if categories.preferences
        || categories.secrets
        || categories.network_routes
        || categories.offline_cache
    {
        let snap = settings.get()?;
        let s = &snap.settings;
        if categories.network_routes {
            let bytes =
                serde_json::to_vec(&s.network).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::PREF_NETWORK.to_owned(),
                "singleton".to_owned(),
                bytes,
            ));
        }
        if categories.offline_cache {
            let payload = SyncedPrefOfflinePayload {
                offline_window: match s.mail.offline_window {
                    OfflineWindow::Invalid => OfflineWindow::Off,
                    valid => valid,
                },
            };
            let bytes =
                serde_json::to_vec(&payload).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::PREF_OFFLINE.to_owned(),
                "singleton".to_owned(),
                bytes,
            ));
        }
        if categories.preferences {
            let mut general = s.general.clone();
            // Normalize strictly device-local desktop lifecycle fields so local
            // toggles never produce phantom `PREF_GENERAL` dirty diffs.
            general.download_directory = None;
            general.auto_update = true;
            general.update_source = UpdateSource::Github;
            general.close_behavior = CloseBehavior::Ask;
            general.release_ui_in_background = false;
            general.show_menu_bar_icon = true;
            general.show_menu_bar_unread_count = true;
            general.hide_dock_in_background = false;
            general.silent_start = false;
            let mut compose = s.compose.clone();
            if !compose.default_account_id.is_empty() {
                compose.default_account_id = map_account_id(&compose.default_account_id);
            }
            let mut assistant = s.assistant.clone();
            assistant.excluded_accounts = assistant
                .excluded_accounts
                .into_iter()
                .map(|id| map_account_id(&id))
                .collect();
            let mut translation = s.translation.clone();
            if !categories.network_routes {
                translation.route = ServiceRoute::Inherit;
            }
            let mut ai = s.ai.clone();
            if !categories.network_routes {
                ai.route = ServiceRoute::Inherit;
            }
            if matches!(transfer, ProfileTransfer::Backup)
                || !s.profiles.profiles.is_empty()
                || existing_rows
                    .get(record_kinds::PROFILES_KEY)
                    .is_some_and(|row| !row.deleted)
            {
                let mailboxes = profile_mailboxes(service)?;
                let portable = portable_profiles(
                    s.profiles.clone(),
                    &mailboxes,
                    account_aliases,
                    &remotely_tombstoned_accounts,
                );
                let projected_bytes = profile_bytes(&portable, transfer)?;
                if matches!(transfer, ProfileTransfer::Cloud(_))
                    && let Some(env) = remote_profiles
                    && let Some(row) = existing_rows.get(record_kinds::PROFILES_KEY)
                    && !row.deleted
                    && (row.dirty
                        || row.hlc != env.hlc
                        || row.payload_hash.as_deref()
                            != Some(sha256_hex(&projected_bytes).as_str()))
                {
                    let mut tombstones: HashSet<_> = existing_rows
                        .values()
                        .filter(|r| r.kind == record_kinds::ACCOUNT && r.deleted)
                        .map(|r| r.record_id.clone())
                        .collect();
                    if let Some(projection) = previous_profile_projection {
                        tombstones.extend(projection.retired_accounts.iter().map(Uuid::to_string));
                    }
                    apply_manifest_account_status(&mut tombstones, transfer.manifest());
                    tombstones.extend(
                        existing_rows
                            .values()
                            .filter(|r| r.kind == record_kinds::ACCOUNT && r.deleted && r.dirty)
                            .map(|r| r.record_id.clone()),
                    );
                    let known_mailboxes = mailboxes
                        .keys()
                        .map(|id| map_account_id(&id.to_string()))
                        .collect();
                    let incoming = decrypt_record(
                        dek,
                        vault_id,
                        record_kinds::PROFILES_KEY,
                        &env.kind,
                        &env.id,
                        &env.hlc,
                        false,
                        env.schema_version,
                        &env.nonce_b64,
                        &env.ciphertext_b64,
                    )
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let mut merged = portable.clone();
                    preserve_unavailable_memberships(
                        &mut merged,
                        decode_profile_bytes(&incoming)?,
                        &known_mailboxes,
                        &tombstones,
                        previous_profile_projection,
                    );
                    profiles_for_publication = Some(profile_bytes(&merged, transfer)?);
                }
                plain_entries.push((
                    record_kinds::PREF_PROFILES.to_owned(),
                    "singleton".to_owned(),
                    projected_bytes,
                ));
            }

            let mut mail_for_sync = s.mail.clone();
            // `offline_window` syncs exclusively via the opt-in `PREF_OFFLINE`
            // record when `categories.offline_cache` is enabled; normalizing it
            // in `PREF_MAIL` prevents leaking local choices when disabled and
            // avoids HLC ping-pong between devices with differing opt-in states.
            mail_for_sync.offline_window = OfflineWindow::Off;
            let pref_items: Vec<(&str, Vec<u8>)> = vec![
                (
                    record_kinds::PREF_GENERAL,
                    serde_json::to_vec(&general).map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_APPEARANCE,
                    encode_synced_appearance(&s.appearance)?,
                ),
                (
                    record_kinds::PREF_MAIL,
                    serde_json::to_vec(&mail_for_sync)
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_SECURITY,
                    serde_json::to_vec(&s.security)
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_COMPOSE,
                    serde_json::to_vec(&compose).map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_TRANSLATION,
                    serde_json::to_vec(&translation)
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_ASSISTANT,
                    serde_json::to_vec(&assistant)
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_NOW,
                    serde_json::to_vec(&s.now).map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_AI,
                    serde_json::to_vec(&ai).map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
            ];
            for (kind, bytes) in pref_items {
                plain_entries.push((kind.to_owned(), "singleton".to_owned(), bytes));
            }

            // Portable sidebar customization (excluding local collapsed section state
            // and resolving `folder:<id>` tokens to `(account_id, remote_name)`).
            let sidebar_key = format!("{}:singleton", record_kinds::PREF_SIDEBAR);
            let mut pinned_items = Vec::new();
            for token in &s.layout.sidebar.pinned_order {
                if let Some(tag_id) = token.strip_prefix("tag:") {
                    pinned_items.push(SyncedPinnedItem::Tag {
                        id: tag_id.to_owned(),
                    });
                } else if let Some(folder_id) = token.strip_prefix("folder:")
                    && let Ok(Some((acct_id, remote_name))) = storage.remote_folder_by_id(folder_id)
                {
                    let mapped = map_account_id(&acct_id);
                    if !remotely_tombstoned_accounts.contains(&mapped) {
                        pinned_items.push(SyncedPinnedItem::Folder {
                            account_id: mapped,
                            remote_name,
                        });
                    }
                }
            }
            let sidebar_payload = SyncedSidebarPayload {
                header: s.layout.sidebar.header.clone(),
                main: s.layout.sidebar.main.clone(),
                more: s.layout.sidebar.more.clone(),
                hidden: s.layout.sidebar.hidden.clone(),
                sections: s.layout.sidebar.sections.clone(),
                hide_tags_section: s.layout.sidebar.hide_tags_section,
                pinned_tag_ids: s.layout.sidebar.pinned_tag_ids.clone(),
                pinned_items,
            };
            let sidebar_non_default = !sidebar_payload.header.is_empty()
                || !sidebar_payload.main.is_empty()
                || !sidebar_payload.more.is_empty()
                || !sidebar_payload.hidden.is_empty()
                || !sidebar_payload.sections.is_empty()
                || sidebar_payload.hide_tags_section
                || !sidebar_payload.pinned_tag_ids.is_empty()
                || !sidebar_payload.pinned_items.is_empty();
            if matches!(transfer, ProfileTransfer::Backup)
                || (!pending_keys.contains(&sidebar_key)
                    && (sidebar_non_default
                        || existing_rows.get(&sidebar_key).is_some_and(|r| !r.deleted)))
            {
                let bytes = serde_json::to_vec(&sidebar_payload)
                    .map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((
                    record_kinds::PREF_SIDEBAR.to_owned(),
                    "singleton".to_owned(),
                    bytes,
                ));
            } else if pending_keys.contains(&sidebar_key)
                && let Some(remote_env) = transfer.manifest().and_then(|m| m.get(&sidebar_key))
            {
                // Keep canonical remote envelope untouched until pending folder tokens resolve.
                prebuilt_envelopes.insert(sidebar_key, (remote_env.clone(), None));
            }

            // Cross-device alert/mute rules (keeps OS notification toggles/sound/tray and
            // local-only MailBackend::Local accounts strictly device-local).
            let is_remote_account = |id: &str| {
                !storage
                    .account_backend(id)
                    .ok()
                    .is_some_and(|b| b.backend == crate::accounts::backend::MailBackend::Local)
            };
            let mut muted_accounts: Vec<String> = s
                .notifications
                .muted_accounts
                .iter()
                .filter(|id| is_remote_account(id))
                .map(|id| map_account_id(id))
                .filter(|id| !remotely_tombstoned_accounts.contains(id))
                .collect();
            muted_accounts.sort();
            muted_accounts.dedup();
            let mut badge_excluded_accounts: Vec<String> = s
                .badge
                .excluded_accounts
                .iter()
                .filter(|id| is_remote_account(id))
                .map(|id| map_account_id(id))
                .filter(|id| !remotely_tombstoned_accounts.contains(id))
                .collect();
            badge_excluded_accounts.sort();
            badge_excluded_accounts.dedup();
            let alert_rules = SyncedAlertRulesPayload {
                muted_accounts,
                muted_senders: s.notifications.muted_senders.clone(),
                notification_scope: s.notifications.effective_scope(),
                badge_excluded_accounts,
                badge_include_reminders: s.badge.include_reminders,
            };
            let bytes =
                serde_json::to_vec(&alert_rules).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::PREF_ALERT_RULES.to_owned(),
                "singleton".to_owned(),
                bytes,
            ));
        }
        if categories.secrets {
            for conn in &s.ai.connections {
                let api_key = secrets
                    .get(&ai_key_secret_name(&conn.id))
                    .ok()
                    .flatten()
                    .map(|v| v.expose_secret().to_owned());
                let headers_json = secrets
                    .get(&ai_headers_secret_name(&conn.id))
                    .ok()
                    .flatten()
                    .map(|v| v.expose_secret().to_owned());
                if api_key.is_some() || headers_json.is_some() {
                    let sec = AiSecretPayload {
                        api_key,
                        headers_json,
                    };
                    let bytes =
                        serde_json::to_vec(&sec).map_err(|_| AppError::new(ErrorCode::Internal))?;
                    plain_entries.push((
                        record_kinds::SECRET_AI.to_owned(),
                        conn.id.clone(),
                        bytes,
                    ));
                }
            }
            for provider in translation_key_providers() {
                if let Some(key) = secrets
                    .get(&translation_secret_name(provider))
                    .ok()
                    .flatten()
                {
                    let sec = TranslationSecretPayload {
                        api_key: key.expose_secret().to_owned(),
                    };
                    let bytes =
                        serde_json::to_vec(&sec).map_err(|_| AppError::new(ErrorCode::Internal))?;
                    plain_entries.push((
                        record_kinds::SECRET_TRANSLATION.to_owned(),
                        provider.as_str().to_owned(),
                        bytes,
                    ));
                }
            }
            if categories.network_routes {
                for rec_id in ["default", "translation", "ai"] {
                    if let Some(secret_name) = network_secret_key(rec_id)
                        && let Some(pw) = secrets.get(secret_name).ok().flatten()
                    {
                        let sec = NetworkSecretPayload {
                            password: pw.expose_secret().to_owned(),
                        };
                        let bytes = serde_json::to_vec(&sec)
                            .map_err(|_| AppError::new(ErrorCode::Internal))?;
                        plain_entries.push((
                            record_kinds::SECRET_NETWORK.to_owned(),
                            rec_id.to_owned(),
                            bytes,
                        ));
                    }
                }
            }
        }
    }

    let mut records = BTreeMap::new();
    let mut payload_hashes = HashMap::new();
    let mut untracked_keys = HashSet::new();
    let mut live_keys = preserved_live_keys;

    for (record_key, (env, hash_opt)) in prebuilt_envelopes {
        live_keys.insert(record_key.clone());
        if let Some(hash) = hash_opt {
            payload_hashes.insert(record_key.clone(), hash);
        }
        records.insert(record_key, env);
    }

    for (kind, id, plaintext) in plain_entries {
        let plaintext = Zeroizing::new(plaintext);
        let record_key = format!("{kind}:{id}");
        live_keys.insert(record_key.clone());
        let p_hash = sha256_hex(&plaintext);
        payload_hashes.insert(record_key.clone(), p_hash.clone());
        if !existing_rows.contains_key(&record_key) {
            untracked_keys.insert(record_key.clone());
        }

        // Preserve the canonical encrypted record when the local projection
        // is unchanged. Missing mailboxes may exist on another device, and a
        // lossy projection must not be mistaken for a local edit.
        if matches!(transfer, ProfileTransfer::Cloud(_))
            && kind == record_kinds::PREF_PROFILES
            && let Some(remote) = remote_profiles
            && let Some(row) = existing_rows.get(&record_key)
            && !row.deleted
            && !row.dirty
            && row.hlc == remote.hlc
            && row.payload_hash.as_deref() == Some(p_hash.as_str())
        {
            records.insert(record_key, remote.clone());
            continue;
        }

        // Preserve the remote `pref_appearance` envelope verbatim when both sides decode
        // to the same settings. A different wire encoding across client versions must not
        // look like a local edit, or mixed-version devices re-tick and re-push forever.
        if matches!(transfer, ProfileTransfer::Cloud(_))
            && kind == record_kinds::PREF_APPEARANCE
            && let Some(remote_env) = transfer.manifest().and_then(|m| m.get(&record_key))
            && !remote_env.deleted
            && let Ok(remote_plain) = decrypt_record(
                dek,
                vault_id,
                &record_key,
                &remote_env.kind,
                &remote_env.id,
                &remote_env.hlc,
                false,
                remote_env.schema_version,
                &remote_env.nonce_b64,
                &remote_env.ciphertext_b64,
            )
            && appearance_wire_matches(plaintext.as_slice(), remote_plain.as_slice())
        {
            payload_hashes.insert(record_key.clone(), sha256_hex(&remote_plain));
            records.insert(record_key, remote_env.clone());
            continue;
        }

        let hlc = match existing_rows.get(&record_key) {
            Some(row) if !row.deleted && row.payload_hash.as_deref() == Some(p_hash.as_str()) => {
                row.hlc.clone()
            }
            Some(row) if !row.deleted && !row.dirty && row.payload_hash.is_none() => {
                // First time hashing a pre-existing row: tick once.
                clock = HlcTimestamp::tick(&clock, now_ms, &device_id);
                clock.encode()
            }
            Some(row) if !row.deleted && row.dirty => row.hlc.clone(),
            _ => {
                clock = HlcTimestamp::tick(&clock, now_ms, &device_id);
                clock.encode()
            }
        };

        let outgoing = (kind == record_kinds::PREF_PROFILES)
            .then_some(profiles_for_publication.as_deref())
            .flatten()
            .unwrap_or(&plaintext);
        let (nonce_b64, ciphertext_b64) = encrypt_record(
            dek,
            vault_id,
            &record_key,
            &kind,
            &id,
            &hlc,
            false,
            CURRENT_SCHEMA_VERSION,
            outgoing,
        )
        .map_err(|_| AppError::new(ErrorCode::Internal))?;

        records.insert(
            record_key,
            SyncRecordEnvelope {
                kind,
                id,
                schema_version: CURRENT_SCHEMA_VERSION,
                hlc,
                deleted: false,
                deleted_at_ms: None,
                nonce_b64,
                ciphertext_b64,
            },
        );
    }

    // Carry forward tombstones from `e2ee_sync_records` (or records that existed
    // previously and were deleted locally) when syncing.
    if matches!(transfer, ProfileTransfer::Cloud(_)) {
        for (record_key, row) in &existing_rows {
            if live_keys.contains(record_key)
                || pending_keys.contains(record_key)
                || !record_kinds::enabled_by(&row.kind, categories)
            {
                continue;
            }
            // Defensive metadata-privacy guard: never emit an unhashed email,
            // folder path, or Message-ID key into the remote document for HMAC-keyed kinds.
            if is_hmac_record_kind(&row.kind) && !is_valid_hmac_hex(&row.record_id) {
                continue;
            }
            let (hlc, deleted_at_ms) = if row.deleted && !row.hlc.is_empty() {
                (row.hlc.clone(), row.deleted_at_ms.or(Some(now_ms)))
            } else {
                clock = HlcTimestamp::tick(&clock, now_ms, &device_id);
                (clock.encode(), Some(now_ms))
            };
            let (nonce_b64, ciphertext_b64) = encrypt_record(
                dek,
                vault_id,
                record_key,
                &row.kind,
                &row.record_id,
                &hlc,
                true,
                CURRENT_SCHEMA_VERSION,
                b"",
            )
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
            records.insert(
                record_key.clone(),
                SyncRecordEnvelope {
                    kind: row.kind.clone(),
                    id: row.record_id.clone(),
                    schema_version: CURRENT_SCHEMA_VERSION,
                    hlc,
                    deleted: true,
                    deleted_at_ms,
                    nonce_b64,
                    ciphertext_b64,
                },
            );
        }
    }

    Ok(CollectedLocalState {
        records,
        blobs,
        payload_hashes,
        untracked_keys,
        updated_hlc: clock,
    })
}

/// Inspects a decrypted remote/backup `SyncDocument` to build an `E2eeMergePreview`
/// including duplicate-account detection (`email + backend + host`).
pub fn preview_remote_document(
    service: &AccountService,
    doc: &SyncDocument,
    dek: &VaultDek,
    stale_device_warning: bool,
) -> Result<E2eeMergePreview, AppError> {
    let local_accounts = service.storage().export_synced_accounts()?;
    let local_by_dedup: HashMap<_, String> = local_accounts
        .iter()
        .map(|(a, _)| (account_dedup_key(a), a.id.clone()))
        .collect();

    let mut remote_account_count = 0u32;
    let mut remote_signature_count = 0u32;
    let mut remote_template_count = 0u32;
    let mut remote_tag_count = 0u32;
    let mut remote_rule_count = 0u32;
    let mut remote_contact_count = 0u32;
    let mut remote_openpgp_key_count = 0u32;
    let mut has_remote_preferences = false;
    let mut has_remote_secrets = false;
    let mut passthrough_record_count = 0u32;
    let mut duplicate_account_emails = Vec::new();

    for (key, env) in &doc.records {
        if env.deleted {
            continue;
        }
        if !record_kinds::is_known(&env.kind) || env.schema_version > CURRENT_SCHEMA_VERSION {
            passthrough_record_count = passthrough_record_count.saturating_add(1);
            continue;
        }
        match env.kind.as_str() {
            record_kinds::ACCOUNT => {
                remote_account_count += 1;
                if let Ok(plain) = decrypt_record(
                    dek,
                    &doc.vault_id,
                    key,
                    &env.kind,
                    &env.id,
                    &env.hlc,
                    env.deleted,
                    env.schema_version,
                    &env.nonce_b64,
                    &env.ciphertext_b64,
                ) && let Ok(acct) = serde_json::from_slice::<SyncedAccountPayload>(&plain)
                {
                    let dk = account_dedup_key(&acct);
                    if let Some(local_id) = local_by_dedup.get(&dk)
                        && local_id != &acct.id
                        && !duplicate_account_emails.contains(&acct.email_address)
                    {
                        duplicate_account_emails.push(acct.email_address);
                    }
                }
            }
            record_kinds::SIGNATURE => remote_signature_count += 1,
            record_kinds::TEMPLATE => remote_template_count += 1,
            record_kinds::MAIL_TAG => remote_tag_count += 1,
            record_kinds::SENDER_RULE | record_kinds::MAIL_RULE => remote_rule_count += 1,
            record_kinds::CONTACT => remote_contact_count += 1,
            record_kinds::OPENPGP_KEY => remote_openpgp_key_count += 1,
            k if k.starts_with("pref_") => has_remote_preferences = true,
            k if record_kinds::is_secret(k) => has_remote_secrets = true,
            _ => {}
        }
    }

    Ok(E2eeMergePreview {
        vault_id: doc.vault_id.clone(),
        format_version: doc.format_version,
        app_version: doc.app_version.clone(),
        source_kind: doc.source_kind,
        created_at_ms: doc.created_at_ms,
        updated_at_ms: doc.updated_at_ms,
        updated_by_device: doc.updated_by_device.clone(),
        remote_account_count,
        remote_signature_count,
        remote_template_count,
        remote_tag_count,
        remote_rule_count,
        remote_contact_count,
        remote_openpgp_key_count,
        has_remote_preferences,
        has_remote_secrets,
        passthrough_record_count,
        duplicate_account_emails,
        stale_device_warning,
    })
}

/// Applies winning remote record envelopes in topological order (`RemoteApply`,
/// writing `dirty = 0` so it never feeds back into `DirtySignal`).
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_remote_winners(
    service: &mut AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    dek: &VaultDek,
    vault_id: &str,
    winners: &[(String, SyncRecordEnvelope)],
    decrypted_blobs: &BTreeMap<String, Vec<u8>>,
    categories: &E2eeSyncCategories,
    account_aliases: &BTreeMap<String, String>,
    transfer: ProfileTransfer<'_>,
    remote_has_pref_offline: bool,
) -> Result<ApplyReport, AppError> {
    let mut report = apply_remote_winners_inner(
        service,
        settings,
        secrets,
        dek,
        vault_id,
        winners,
        decrypted_blobs,
        categories,
        account_aliases,
        transfer,
        remote_has_pref_offline,
    )?;

    if matches!(transfer, ProfileTransfer::Backup) {
        // Existing pending records belong to the cloud vault and cannot be
        // decrypted with an offline backup's key.
        return Ok(report);
    }

    // Replay any deferred child envelopes from `e2ee_sync_pending` whose parent
    // may have just arrived, skipping keys already attempted in this batch or
    // superseded by a newer local dirty edit (normalizing any `raw:` HMAC dirty
    // markers first so HMAC-keyed pending records never clobber newer local edits).
    let attempted: HashSet<&str> = winners.iter().map(|(k, _)| k.as_str()).collect();
    let raw_pending = service.storage().list_e2ee_pending()?;
    let pending: Vec<(String, SyncRecordEnvelope)> = if raw_pending.is_empty() {
        Vec::new()
    } else {
        let meta_key =
            derive_meta_key(dek, vault_id).map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut existing_rows: HashMap<String, E2eeSyncRecordRow> = service
            .storage()
            .list_e2ee_sync_records()?
            .into_iter()
            .map(|r| (r.record_key.clone(), r))
            .collect();
        normalize_raw_hmac_dirty_rows(
            service.storage(),
            &meta_key,
            account_aliases,
            &mut existing_rows,
        );
        let mut eligible = Vec::new();
        for (k, env) in raw_pending {
            if attempted.contains(k.as_str()) {
                continue;
            }
            if existing_rows.get(&k).is_some_and(|row| {
                row.dirty && super::merge::compare_hlc(&row.hlc, &env.hlc).is_ge()
            }) {
                service.storage().delete_e2ee_pending(&k)?;
                continue;
            }
            eligible.push((k, env));
        }
        eligible
    };
    if !pending.is_empty() {
        let replay = apply_remote_winners_inner(
            service,
            settings,
            secrets,
            dek,
            vault_id,
            &pending,
            decrypted_blobs,
            categories,
            account_aliases,
            transfer,
            remote_has_pref_offline,
        )?;
        report.applied_records = report
            .applied_records
            .saturating_add(replay.applied_records);
        report.accounts_changed |= replay.accounts_changed;
        if replay.settings_revision.is_some() {
            report.settings_revision = replay.settings_revision;
        }
        report
            .affected_account_ids
            .extend(replay.affected_account_ids);
        report
            .offline_window_account_ids
            .extend(replay.offline_window_account_ids);
        report.applied_keys.extend(replay.applied_keys);
        report.recollect_needed |= replay.recollect_needed;
    }

    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn apply_remote_winners_inner(
    service: &mut AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    dek: &VaultDek,
    vault_id: &str,
    winners: &[(String, SyncRecordEnvelope)],
    decrypted_blobs: &BTreeMap<String, Vec<u8>>,
    categories: &E2eeSyncCategories,
    account_aliases: &BTreeMap<String, String>,
    transfer: ProfileTransfer<'_>,
    remote_has_pref_offline: bool,
) -> Result<ApplyReport, AppError> {
    if winners.is_empty() {
        return Ok(ApplyReport::default());
    }

    let now = now_rfc3339();
    let now_ms = Utc::now().timestamp_millis().max(0) as u64;
    let meta_key =
        derive_meta_key(dek, vault_id).map_err(|_| AppError::new(ErrorCode::Internal))?;

    // 1. Decrypt all winning envelopes up front so any tamper error fails closed BEFORE mutating blobs or DB!
    let mut decrypted: Vec<(String, SyncRecordEnvelope, Zeroizing<Vec<u8>>)> =
        Vec::with_capacity(winners.len());
    for (key, env) in winners {
        if !record_kinds::is_known(&env.kind)
            || env.schema_version > CURRENT_SCHEMA_VERSION
            || !record_kinds::enabled_by(&env.kind, categories)
        {
            continue;
        }
        let plain = decrypt_record(
            dek,
            vault_id,
            key,
            &env.kind,
            &env.id,
            &env.hlc,
            env.deleted,
            env.schema_version,
            &env.nonce_b64,
            &env.ciphertext_b64,
        )
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
        decrypted.push((key.clone(), env.clone(), plain));
    }

    // 2. Store any newly downloaded plaintext blobs into BlobStore after decryption succeeds.
    for raw in decrypted_blobs.values() {
        let _ = service.storage().blobs.put(raw)?;
    }

    // Topological priority order:
    // 0: accounts
    // 1: sender_identities
    // 2: signatures & templates
    // 3: bindings & dismissals
    // 4: mail_tags & sender_rules
    // 5: preference groups
    // 6: secrets (applied after accounts/identities exist so secret_refs are ready)
    fn topo_rank(kind: &str) -> u8 {
        match kind {
            record_kinds::ACCOUNT => 0,
            record_kinds::SENDER_IDENTITY | record_kinds::ACCOUNT_OFFLINE => 1,
            record_kinds::SENT_FOLDER_TARGET
            | record_kinds::FOLDER_ROLE_OVERRIDE
            | record_kinds::FOLDER_PREF
            | record_kinds::SIGNATURE
            | record_kinds::TEMPLATE => 2,
            record_kinds::SIGNATURE_BINDING
            | record_kinds::SIGNATURE_REPLY_BINDING
            | record_kinds::TEMPLATE_BINDING
            | record_kinds::IDENTITY_DISMISSAL => 3,
            record_kinds::MAIL_CATEGORY | record_kinds::MAIL_TAG | record_kinds::OPENPGP_KEY => 4,
            record_kinds::SENDER_RULE
            | record_kinds::CONTACT_GROUP
            | record_kinds::SECRET_OPENPGP => 5,
            record_kinds::CONTACT
            | record_kinds::CONTACT_AGGREGATION
            | record_kinds::CONTACT_SUPPRESSION
            | record_kinds::MAIL_RULE
            | record_kinds::MESSAGE_TAG
            | record_kinds::OPENPGP_SENDER_KEY => 6,
            k if k.starts_with("pref_") => 7,
            k if record_kinds::is_secret(k) => 8,
            _ => 9,
        }
    }
    decrypted.sort_by_key(|(_, env, _)| topo_rank(&env.kind));

    // Validate the preference before applying any of its account dependencies.
    let incoming_profiles = decrypted
        .iter()
        .find(|(key, env, _)| {
            key == record_kinds::PROFILES_KEY && env.kind == record_kinds::PREF_PROFILES
        })
        .map(|(key, env, plain)| {
            let state = if env.deleted {
                ProfilesSettings::default()
            } else {
                decode_profile_bytes(plain)?
            };
            Ok::<_, AppError>((key, env, state))
        })
        .transpose()?;

    // Build duplicate-account remap map (`remote_account_id -> local_account_id`).
    // Start with any persisted vault->local aliases, then scan by `(email, backend, host)`.
    let mut account_id_remap: HashMap<String, String> = HashMap::new();
    for (local_id, vault_acct_id) in account_aliases {
        account_id_remap.insert(vault_acct_id.clone(), local_id.clone());
    }
    if decrypted
        .iter()
        .any(|(_, env, _)| env.kind == record_kinds::ACCOUNT && !env.deleted)
    {
        let local_accounts = service.storage().export_synced_accounts()?;
        let local_by_dedup: HashMap<_, String> = local_accounts
            .iter()
            .map(|(a, _)| (account_dedup_key(a), a.id.clone()))
            .collect();
        for (_, env, plain) in &decrypted {
            if env.kind == record_kinds::ACCOUNT
                && !env.deleted
                && !account_id_remap.contains_key(&env.id)
                && let Ok(acct) = serde_json::from_slice::<SyncedAccountPayload>(plain)
                && let Some(local_id) = local_by_dedup.get(&account_dedup_key(&acct))
                && local_id != &acct.id
            {
                account_id_remap.insert(acct.id.clone(), local_id.clone());
            }
        }
    }

    let mut report = ApplyReport::default();
    let mut account_secret_refs: HashMap<String, crate::storage::e2ee_sync::AccountSecretRefs> =
        HashMap::new();
    let mut identity_smtp_refs: HashMap<String, String> = HashMap::new();
    let mut msg_tag_tombstone_index: Option<HashMap<String, Vec<(String, String)>>> = None;

    // Deferred preference mutations applied atomically in one SettingsStore write.
    let mut pref_general: Option<GeneralSettings> = None;
    let mut pref_appearance: Option<AppearanceSettings> = None;
    let mut pref_mail: Option<MailSettings> = None;
    let mut pref_security: Option<SecuritySettings> = None;
    let mut pref_compose: Option<ComposeSettings> = None;
    let mut pref_translation: Option<TranslationSettings> = None;
    let mut pref_assistant: Option<AssistantSettings> = None;
    let mut pref_now: Option<NowSettings> = None;
    let mut pref_ai: Option<AiSettings> = None;
    let mut pref_network: Option<NetworkSettings> = None;
    let mut pref_offline: Option<OfflineWindow> = None;
    let mut pref_account_order: Option<SyncedAccountOrderPayload> = None;
    let mut pref_sidebar: Option<SidebarSettings> = None;
    let mut pref_alert_rules: Option<SyncedAlertRulesPayload> = None;
    let mut default_network_secret_changed = false;

    for (key, env, plain) in &decrypted {
        let payload_hash = (!env.deleted).then(|| sha256_hex(plain));
        let mut applied_ok = true;

        match env.kind.as_str() {
            record_kinds::ACCOUNT => {
                if env.deleted {
                    // Do not silently destroy local cached mail if user deleted an account on
                    // another machine; keep local account safety unless absent.
                    report.applied_records += 1;
                } else {
                    let mut acct: SyncedAccountPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&acct.id) {
                        acct.id = mapped.clone();
                    }
                    if !categories.network_routes {
                        // Preserve this device's local per-account route when
                        // network route sync is disabled.
                        acct.route = service
                            .storage()
                            .load(&acct.id)
                            .map(|snap| snap.account.route)
                            .unwrap_or(RouteConfig::Inherit);
                    }
                    if let Some(crate::accounts::types::AccountIcon::Custom { hash, .. }) =
                        &acct.icon
                    {
                        if let Some(raw) = decrypted_blobs.get(hash) {
                            match service.storage().blobs.put(raw) {
                                Ok(stored) => acct.icon_blob_size = Some(stored.size),
                                Err(_) => {
                                    acct.icon = None;
                                    acct.icon_blob_size = None;
                                }
                            }
                        } else {
                            let local_present = acct.icon_blob_size.is_some_and(|size| {
                                service
                                    .storage()
                                    .blobs
                                    .read(&StoredBlob {
                                        sha256: hash.clone(),
                                        size,
                                    })
                                    .is_ok()
                            });
                            if !local_present {
                                acct.icon = None;
                                acct.icon_blob_size = None;
                            }
                        }
                    }
                    let refs = service.storage_mut().apply_synced_account(&acct, &now)?;
                    account_secret_refs.insert(acct.id.clone(), refs);
                    report.accounts_changed = true;
                    report.affected_account_ids.push(acct.id);
                    report.applied_records += 1;
                }
            }
            record_kinds::SENDER_IDENTITY => {
                if env.deleted {
                    service.storage_mut().delete_synced_identity(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let mut ident: SyncedIdentityPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&ident.account_id) {
                        ident.account_id = mapped.clone();
                    }
                    match service.storage_mut().apply_synced_identity(&ident, &now) {
                        Ok(sref) => {
                            if let Some(s) = sref {
                                identity_smtp_refs.insert(ident.id.clone(), s);
                            }
                            report.applied_records += 1;
                        }
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::IDENTITY_DISMISSAL => {
                if env.deleted {
                    for dismissal in service.storage().export_synced_identity_dismissals()? {
                        let vault_acct = account_aliases
                            .get(&dismissal.account_id)
                            .map(String::as_str)
                            .unwrap_or(&dismissal.account_id);
                        let natural =
                            format!("{vault_acct}:{}", dismissal.address.to_ascii_lowercase());
                        if hmac_record_id(&meta_key, record_kinds::IDENTITY_DISMISSAL, &natural)
                            == env.id
                        {
                            service.storage().delete_synced_identity_dismissal(
                                &dismissal.account_id,
                                &dismissal.address,
                            )?;
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let mut dismissal: SyncedIdentityDismissalPayload =
                        serde_json::from_slice(plain)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&dismissal.account_id) {
                        dismissal.account_id = mapped.clone();
                    }
                    match service
                        .storage()
                        .apply_synced_identity_dismissal(&dismissal, &now)
                    {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::SIGNATURE => {
                if env.deleted {
                    service.storage().delete_synced_signature(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let mut sig: SyncedSignaturePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    // Drop references to blobs that were skipped (e.g. Gist size budget)
                    // so draft sending never fails on a missing BlobStore file.
                    sig.images.retain(|img| {
                        service
                            .storage()
                            .blobs
                            .read(&StoredBlob {
                                sha256: img.blob_hash.clone(),
                                size: img.size,
                            })
                            .is_ok()
                    });
                    service.storage_mut().apply_synced_signature(&sig, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::SIGNATURE_BINDING => {
                if env.deleted {
                    if let Some((scope, raw_target)) = env.id.split_once(':') {
                        let target = if scope == "account" {
                            account_id_remap
                                .get(raw_target)
                                .map(String::as_str)
                                .unwrap_or(raw_target)
                        } else {
                            raw_target
                        };
                        service
                            .storage()
                            .delete_synced_signature_binding(scope, target)?;
                    }
                    report.applied_records += 1;
                } else {
                    let mut binding: SyncedSignatureBindingPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if binding.scope == "account"
                        && let Some(mapped) = account_id_remap.get(&binding.target_id)
                    {
                        binding.target_id = mapped.clone();
                    }
                    match service.storage().apply_synced_signature_binding(&binding) {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::SIGNATURE_REPLY_BINDING => {
                if env.deleted {
                    if let Some((scope, raw_target)) = env.id.split_once(':') {
                        let target = if scope == "account" {
                            account_id_remap
                                .get(raw_target)
                                .map(String::as_str)
                                .unwrap_or(raw_target)
                        } else {
                            raw_target
                        };
                        service
                            .storage()
                            .delete_synced_reply_signature_binding(scope, target)?;
                    }
                    report.applied_records += 1;
                } else {
                    let mut binding: SyncedSignatureBindingPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if binding.scope == "account"
                        && let Some(mapped) = account_id_remap.get(&binding.target_id)
                    {
                        binding.target_id = mapped.clone();
                    }
                    match service
                        .storage()
                        .apply_synced_reply_signature_binding(&binding)
                    {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::TEMPLATE => {
                if env.deleted {
                    service.storage().delete_synced_template(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let mut tmpl: SyncedTemplatePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    tmpl.files.retain(|f| {
                        service
                            .storage()
                            .blobs
                            .read(&StoredBlob {
                                sha256: f.blob_hash.clone(),
                                size: f.size,
                            })
                            .is_ok()
                    });
                    service.storage_mut().apply_synced_template(&tmpl, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::TEMPLATE_BINDING => {
                if env.deleted {
                    let parts: Vec<&str> = env.id.split(':').collect();
                    if parts.len() == 3 {
                        let scope = parts[0];
                        let raw_target = parts[1];
                        let kind = parts[2];
                        let target = if scope == "default" {
                            None
                        } else if scope == "account" {
                            Some(
                                account_id_remap
                                    .get(raw_target)
                                    .map(String::as_str)
                                    .unwrap_or(raw_target),
                            )
                        } else {
                            Some(raw_target)
                        };
                        service
                            .storage()
                            .delete_synced_template_binding(scope, target, kind)?;
                    }
                    report.applied_records += 1;
                } else {
                    let mut binding: SyncedTemplateBindingPayload =
                        serde_json::from_slice(plain)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if binding.scope == "account"
                        && let Some(tid) = binding.target_id.as_deref()
                        && let Some(mapped) = account_id_remap.get(tid)
                    {
                        binding.target_id = Some(mapped.clone());
                    }
                    match service.storage().apply_synced_template_binding(&binding) {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::MAIL_CATEGORY => {
                if env.deleted {
                    service.storage_mut().delete_synced_mail_category(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let mut cat: crate::storage::categories::SyncedMailCategoryPayload =
                        serde_json::from_slice(plain)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(ref mut rule) = cat.auto_rule {
                        rule.account_ids = rule
                            .account_ids
                            .iter()
                            .map(|id| {
                                account_id_remap
                                    .get(id)
                                    .cloned()
                                    .unwrap_or_else(|| id.clone())
                            })
                            .collect();
                    }
                    service
                        .storage_mut()
                        .apply_synced_mail_category(&cat, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::MAIL_TAG => {
                if env.deleted {
                    service.storage().delete_synced_mail_tag(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let tag: SyncedMailTagPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service.storage_mut().apply_synced_mail_tag(&tag, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::MESSAGE_TAG => {
                if env.deleted {
                    if msg_tag_tombstone_index.is_none() {
                        let mut index: HashMap<String, Vec<(String, String)>> = HashMap::new();
                        let mut local_to_portables: HashMap<&str, Vec<&str>> = HashMap::new();
                        for (portable, local) in &account_id_remap {
                            local_to_portables
                                .entry(local.as_str())
                                .or_default()
                                .push(portable.as_str());
                        }
                        for binding in service.storage().export_synced_message_tags()? {
                            let pair = (binding.account_id.clone(), binding.message_id.clone());
                            let direct_hmac = hmac_record_id(
                                &meta_key,
                                record_kinds::MESSAGE_TAG,
                                &format!("{}\n{}", binding.account_id, binding.message_id),
                            );
                            index.entry(direct_hmac).or_default().push(pair.clone());
                            if let Some(portables) =
                                local_to_portables.get(binding.account_id.as_str())
                            {
                                for portable in portables {
                                    let alias_hmac = hmac_record_id(
                                        &meta_key,
                                        record_kinds::MESSAGE_TAG,
                                        &format!("{portable}\n{}", binding.message_id),
                                    );
                                    index.entry(alias_hmac).or_default().push(pair.clone());
                                }
                            }
                        }
                        msg_tag_tombstone_index = Some(index);
                    }
                    if let Some(matches) = msg_tag_tombstone_index
                        .as_mut()
                        .and_then(|idx| idx.remove(&env.id))
                    {
                        for (account_id, message_id) in matches {
                            service
                                .storage()
                                .delete_synced_message_tag(&account_id, &message_id)?;
                            if !report.affected_account_ids.contains(&account_id) {
                                report.affected_account_ids.push(account_id);
                            }
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let mut binding: SyncedMessageTagPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&binding.account_id) {
                        binding.account_id = mapped.clone();
                    }
                    match service
                        .storage_mut()
                        .apply_synced_message_tag(&binding, &now)
                    {
                        Ok(()) => {
                            if !report.affected_account_ids.contains(&binding.account_id) {
                                report.affected_account_ids.push(binding.account_id);
                            }
                            report.applied_records += 1;
                        }
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::SENDER_RULE => {
                if env.deleted {
                    for rule in service.storage().export_synced_sender_rules()? {
                        let hashed = hmac_record_id(
                            &meta_key,
                            record_kinds::SENDER_RULE,
                            &rule.address.to_ascii_lowercase(),
                        );
                        if hashed == env.id {
                            service.storage().delete_synced_sender_rule(&rule.address)?;
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let rule: SyncedSenderRulePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service.storage().apply_synced_sender_rule(&rule, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::MAIL_RULE => {
                if env.deleted {
                    service.storage().delete_synced_mail_rule(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let mut rule: SyncedMailRulePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(acct_id) = rule.account_id.as_deref()
                        && let Some(mapped) = account_id_remap.get(acct_id)
                    {
                        rule.account_id = Some(mapped.clone());
                    }
                    match service.storage_mut().apply_synced_mail_rule(&rule) {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::CONTACT_GROUP => {
                if env.deleted {
                    service.storage().delete_synced_contact_group(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let group: SyncedContactGroupPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let merged = service
                        .storage_mut()
                        .apply_synced_contact_group(&group, &now, now_ms)?;
                    report.recollect_needed |= merged;
                    report.applied_records += 1;
                }
            }
            record_kinds::CONTACT => {
                if env.deleted {
                    service.storage().delete_synced_contact(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let contact: SyncedContactPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let merged = service
                        .storage_mut()
                        .apply_synced_contact(&contact, &now, now_ms)?;
                    report.recollect_needed |= merged;
                    report.applied_records += 1;
                }
            }
            record_kinds::SENT_FOLDER_TARGET => {
                if env.deleted {
                    if let Some((scope, raw_id)) = env.id.split_once(':') {
                        let target_id = if scope == "account" {
                            account_id_remap
                                .get(raw_id)
                                .map(String::as_str)
                                .unwrap_or(raw_id)
                        } else {
                            raw_id
                        };
                        service
                            .storage()
                            .delete_synced_sent_folder_target(scope, target_id)?;
                    }
                    report.applied_records += 1;
                } else {
                    let mut target: SyncedSentFolderTargetPayload =
                        serde_json::from_slice(plain)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if target.scope == "account"
                        && let Some(mapped) = account_id_remap.get(&target.target_id)
                    {
                        target.target_id = mapped.clone();
                    }
                    match service.storage().apply_synced_sent_folder_target(&target) {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::FOLDER_ROLE_OVERRIDE => {
                if env.deleted {
                    if let Some((raw_acct, role)) = env.id.split_once(':') {
                        let acct_id = account_id_remap
                            .get(raw_acct)
                            .map(String::as_str)
                            .unwrap_or(raw_acct);
                        service
                            .storage_mut()
                            .delete_synced_folder_role_override(acct_id, role)?;
                        if !report.affected_account_ids.contains(&acct_id.to_owned()) {
                            report.affected_account_ids.push(acct_id.to_owned());
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let mut ov: SyncedFolderRoleOverridePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&ov.account_id) {
                        ov.account_id = mapped.clone();
                    }
                    match service.storage_mut().apply_synced_folder_role_override(&ov) {
                        Ok(()) => {
                            if !report.affected_account_ids.contains(&ov.account_id) {
                                report.affected_account_ids.push(ov.account_id);
                            }
                            report.applied_records += 1;
                        }
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::FOLDER_PREF => {
                if env.deleted {
                    let mut local_to_portables: HashMap<&str, Vec<&str>> = HashMap::new();
                    for (portable, local) in &account_id_remap {
                        local_to_portables
                            .entry(local.as_str())
                            .or_default()
                            .push(portable.as_str());
                    }
                    for pref in service.storage().export_synced_folder_prefs()? {
                        let direct = hmac_record_id(
                            &meta_key,
                            record_kinds::FOLDER_PREF,
                            &format!("{}\n{}", pref.account_id, pref.remote_name),
                        );
                        let matched = direct == env.id
                            || local_to_portables
                                .get(pref.account_id.as_str())
                                .is_some_and(|portables| {
                                    portables.iter().any(|p| {
                                        hmac_record_id(
                                            &meta_key,
                                            record_kinds::FOLDER_PREF,
                                            &format!("{p}\n{}", pref.remote_name),
                                        ) == env.id
                                    })
                                });
                        if matched {
                            service.storage().delete_synced_folder_pref(
                                &pref.account_id,
                                &pref.remote_name,
                                &now,
                            )?;
                            if !report.affected_account_ids.contains(&pref.account_id) {
                                report.affected_account_ids.push(pref.account_id);
                            }
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let mut pref: SyncedFolderPrefPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&pref.account_id) {
                        pref.account_id = mapped.clone();
                    }
                    match service.storage().apply_synced_folder_pref(&pref, &now) {
                        Ok(()) => {
                            if !report.affected_account_ids.contains(&pref.account_id) {
                                report.affected_account_ids.push(pref.account_id);
                            }
                            report.applied_records += 1;
                        }
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::CONTACT_AGGREGATION => {
                if env.deleted {
                    for agg in service.storage().export_synced_contact_aggregations()? {
                        let natural = format!(
                            "{}\n{}",
                            agg.address.to_ascii_lowercase(),
                            agg.sender_name_key
                        );
                        if hmac_record_id(&meta_key, record_kinds::CONTACT_AGGREGATION, &natural)
                            == env.id
                        {
                            service.storage().delete_synced_contact_aggregation(
                                &agg.address,
                                &agg.sender_name_key,
                            )?;
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let agg: SyncedContactAggregationPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service
                        .storage()
                        .apply_synced_contact_aggregation(&agg, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::CONTACT_SUPPRESSION => {
                if env.deleted {
                    for addr in service.storage().export_synced_contact_suppressions()? {
                        if hmac_record_id(
                            &meta_key,
                            record_kinds::CONTACT_SUPPRESSION,
                            &addr.to_ascii_lowercase(),
                        ) == env.id
                        {
                            service.storage().delete_synced_contact_suppression(&addr)?;
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let sup: SyncedContactSuppressionPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service
                        .storage()
                        .apply_synced_contact_suppression(&sup.address, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::OPENPGP_KEY => {
                if env.deleted {
                    // Never silently destroy a locally held OpenPGP private key on a remote
                    // `OPENPGP_KEY` tombstone (e.g. deleted from a public-only peer where
                    // `confirm_secret` wasn't required). Only public-only keys are removed;
                    // local private keys remain safe and stay suppressed from re-export via
                    // the `deleted = true, dirty = false` tracking row.
                    let has_local_secret = service
                        .storage()
                        .openpgp_key(&env.id)?
                        .is_some_and(|row| row.secret_ref.is_some());
                    if !has_local_secret {
                        let _ = service.storage_mut().delete_openpgp_key(&env.id)?;
                    }
                    report.applied_records += 1;
                } else {
                    let payload: SyncedOpenPgpKeyPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if payload.fingerprint != env.id {
                        return Err(AppError::new(ErrorCode::SyncCorruptData));
                    }
                    let raw = B64
                        .decode(&payload.public_key_b64)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let parsed = crate::openpgp::public_from_bytes(&raw)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let cleaned = crate::openpgp::clean(parsed)
                        .ok_or_else(|| AppError::new(ErrorCode::SyncCorruptData))?;
                    if crate::openpgp::fingerprint_hex(&cleaned) != payload.fingerprint {
                        return Err(AppError::new(ErrorCode::SyncCorruptData));
                    }
                    service.openpgp_store_import(cleaned, None)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::SECRET_OPENPGP if categories.openpgp && categories.secrets => {
                if env.deleted {
                    // Never delete a locally stored OpenPGP secret key on a remote secret
                    // tombstone (e.g. from "Clear cloud secrets"): explicit key deletion
                    // propagates via `OPENPGP_KEY` tombstones instead.
                    report.applied_records += 1;
                } else {
                    let payload: SyncedOpenPgpSecretPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if payload.fingerprint != env.id {
                        return Err(AppError::new(ErrorCode::SyncCorruptData));
                    }
                    let unlocked = Zeroizing::new(
                        B64.decode(&payload.secret_key_b64)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                    );
                    let protection = crate::openpgp::new_protection_passphrase();
                    let (cleaned_public, protected_bytes) =
                        crate::openpgp::reprotect_synced_secret(
                            unlocked.as_slice(),
                            &payload.fingerprint,
                            &protection,
                        )?;
                    let secret_ref = format!("mailx/openpgp/{}", Uuid::new_v4());
                    secrets.set(&secret_ref, &protection)?;
                    let had_secret = service
                        .storage()
                        .openpgp_key(&payload.fingerprint)?
                        .is_some_and(|row| row.secret_ref.is_some());
                    if had_secret {
                        if let Err(err) = service.openpgp_store_import(cleaned_public, None) {
                            let _ = secrets.delete(&secret_ref);
                            return Err(err);
                        }
                        match service.storage_mut().replace_synced_openpgp_secret_key(
                            &payload.fingerprint,
                            &protected_bytes,
                            &secret_ref,
                            &now,
                        ) {
                            Ok(prev_ref) => {
                                if let Some(old_ref) = prev_ref {
                                    let _ = secrets.delete(&old_ref);
                                }
                            }
                            Err(err) => {
                                let _ = secrets.delete(&secret_ref);
                                return Err(err);
                            }
                        }
                    } else {
                        match service.openpgp_store_import(
                            cleaned_public,
                            Some((&protected_bytes, &secret_ref)),
                        ) {
                            Ok(stored) => {
                                if !stored.secret_added {
                                    let _ = secrets.delete(&secret_ref);
                                }
                            }
                            Err(err) => {
                                let _ = secrets.delete(&secret_ref);
                                return Err(err);
                            }
                        }
                    }
                    report.applied_records += 1;
                }
            }
            record_kinds::OPENPGP_SENDER_KEY => {
                if env.deleted {
                    for binding in service.storage().export_synced_openpgp_sender_keys()? {
                        if hmac_record_id(
                            &meta_key,
                            record_kinds::OPENPGP_SENDER_KEY,
                            &binding.address.to_ascii_lowercase(),
                        ) == env.id
                        {
                            service
                                .storage_mut()
                                .delete_synced_openpgp_sender_key(&binding.address)?;
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let binding: SyncedOpenPgpSenderKeyPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    match service
                        .storage_mut()
                        .apply_synced_openpgp_sender_key(&binding)
                    {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::ACCOUNT_ORDER if !env.deleted => {
                pref_account_order = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            record_kinds::PREF_SIDEBAR if !env.deleted => {
                let parsed: SyncedSidebarPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let mut pinned_order = Vec::new();
                let mut unresolved_folder = false;
                for item in &parsed.pinned_items {
                    match item {
                        SyncedPinnedItem::Tag { id } => pinned_order.push(format!("tag:{id}")),
                        SyncedPinnedItem::Folder {
                            account_id,
                            remote_name,
                        } => {
                            let local_acct = account_id_remap
                                .get(account_id)
                                .map(String::as_str)
                                .unwrap_or(account_id.as_str());
                            if let Some(folder_id) = service
                                .storage()
                                .local_remote_folder_id(local_acct, remote_name)?
                            {
                                pinned_order.push(format!("folder:{folder_id}"));
                            } else {
                                unresolved_folder = true;
                            }
                        }
                    }
                }
                // Preserve any device-local folder tokens (e.g. local-only folders) at the end,
                // and skip rewriting `settings.json` if the resolved portable sidebar already
                // matches the current local sidebar (avoids settings churn on pending replay).
                let current_sidebar = settings.get().ok().map(|snap| snap.settings.layout.sidebar);
                if let Some(existing) = current_sidebar.as_ref() {
                    for existing_token in &existing.pinned_order {
                        if let Some(fid) = existing_token.strip_prefix("folder:")
                            && service.storage().remote_folder_by_id(fid)?.is_none()
                            && !pinned_order.contains(existing_token)
                        {
                            pinned_order.push(existing_token.clone());
                        }
                    }
                }
                let next_sidebar = SidebarSettings {
                    header: parsed.header,
                    main: parsed.main,
                    more: parsed.more,
                    hidden: parsed.hidden,
                    sections: parsed.sections,
                    collapsed_sections: Vec::new(),
                    hide_tags_section: parsed.hide_tags_section,
                    pinned_tag_ids: parsed.pinned_tag_ids,
                    pinned_order,
                };
                let portable_changed = current_sidebar.as_ref().is_none_or(|cur| {
                    let mut cur_portable = cur.clone();
                    cur_portable.collapsed_sections.clear();
                    cur_portable != next_sidebar
                });
                if portable_changed {
                    pref_sidebar = Some(next_sidebar);
                }
                if unresolved_folder {
                    service
                        .storage()
                        .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                    applied_ok = false;
                } else {
                    report.applied_records += 1;
                }
            }
            record_kinds::PREF_ALERT_RULES if !env.deleted => {
                pref_alert_rules = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            record_kinds::PREF_GENERAL if !env.deleted => {
                pref_general = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            record_kinds::PREF_APPEARANCE if !env.deleted => {
                pref_appearance = Some(decode_synced_appearance(plain)?);
                report.applied_records += 1;
            }
            record_kinds::PREF_MAIL if !env.deleted => {
                pref_mail = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            record_kinds::PREF_SECURITY if !env.deleted => {
                pref_security = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            record_kinds::PREF_COMPOSE if !env.deleted => {
                pref_compose = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            record_kinds::PREF_TRANSLATION if !env.deleted => {
                pref_translation = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            record_kinds::PREF_ASSISTANT if !env.deleted => {
                pref_assistant = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            record_kinds::PREF_NOW if !env.deleted => {
                pref_now = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            // Persist this tracking row only after the settings write succeeds.
            record_kinds::PREF_PROFILES => continue,
            record_kinds::PREF_AI if !env.deleted => {
                pref_ai = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            record_kinds::PREF_NETWORK if !env.deleted && categories.network_routes => {
                pref_network = Some(
                    serde_json::from_slice::<NetworkSettings>(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?
                        .sanitized(),
                );
                report.applied_records += 1;
            }
            record_kinds::PREF_OFFLINE if !env.deleted && categories.offline_cache => {
                let parsed = serde_json::from_slice::<SyncedPrefOfflinePayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                pref_offline = Some(match parsed.offline_window {
                    OfflineWindow::Invalid => OfflineWindow::Off,
                    valid => valid,
                });
                report.applied_records += 1;
            }
            record_kinds::ACCOUNT_OFFLINE if categories.offline_cache => {
                let target_id = account_id_remap.get(&env.id).unwrap_or(&env.id);
                if env.deleted {
                    if service
                        .storage()
                        .set_account_offline_window(target_id, None, &now)?
                    {
                        report.accounts_changed = true;
                        report.offline_window_account_ids.push(target_id.clone());
                    }
                    report.applied_records += 1;
                } else {
                    let parsed = serde_json::from_slice::<SyncedAccountOfflinePayload>(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let sanitized = match parsed.offline_window {
                        Some(OfflineWindow::Invalid) => None,
                        other => other,
                    };
                    if service
                        .storage()
                        .set_account_offline_window(target_id, sanitized, &now)?
                    {
                        report.accounts_changed = true;
                        report.offline_window_account_ids.push(target_id.clone());
                        report.applied_records += 1;
                    } else {
                        service
                            .storage()
                            .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                        applied_ok = false;
                    }
                }
            }
            record_kinds::SECRET_ACCOUNT if categories.secrets => {
                let target_id = account_id_remap.get(&env.id).unwrap_or(&env.id);
                let refs = if let Some(cached) = account_secret_refs.get(target_id).cloned() {
                    Some(cached)
                } else if let Ok(snap) = service.storage().load(target_id) {
                    Some(account_secret_refs_from_snapshot(&snap))
                } else {
                    None
                };
                if env.deleted {
                    if let Some((recv_ref, submit_ref, proxy_ref)) = refs {
                        if let Some(r) = recv_ref {
                            let _ = secrets.delete(&r);
                        }
                        if let Some(s) = submit_ref {
                            let _ = secrets.delete(&s);
                        }
                        if let Some(p) = proxy_ref
                            && categories.network_routes
                        {
                            let _ = secrets.delete(&p);
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let sec: AccountSecretPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some((recv_ref, submit_ref, proxy_ref)) = refs {
                        if let (Some(r), Some(pw)) = (recv_ref, sec.receive_password) {
                            secrets.set(&r, &SecretValue::new(pw))?;
                        }
                        if let (Some(s), Some(pw)) = (submit_ref, sec.submit_password) {
                            secrets.set(&s, &SecretValue::new(pw))?;
                        }
                        if categories.network_routes
                            && let (Some(p), Some(pw)) = (proxy_ref, sec.proxy_password)
                        {
                            secrets.set(&p, &SecretValue::new(pw))?;
                        }
                        report.accounts_changed = true;
                        report.affected_account_ids.push(target_id.clone());
                        report.applied_records += 1;
                    } else {
                        service
                            .storage()
                            .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                        applied_ok = false;
                    }
                }
            }
            record_kinds::SECRET_IDENTITY_SMTP if categories.secrets => {
                let sref = identity_smtp_refs.get(&env.id).cloned().or_else(|| {
                    service
                        .storage()
                        .alias_smtp(&env.id)
                        .ok()
                        .flatten()
                        .map(|(_, profile)| profile.secret_ref)
                });
                if env.deleted {
                    if let Some(sref) = sref {
                        let _ = secrets.delete(&sref);
                    }
                    report.applied_records += 1;
                } else {
                    let sec: IdentitySmtpSecretPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(sref) = sref {
                        secrets.set(&sref, &SecretValue::new(sec.password))?;
                        report.applied_records += 1;
                    } else {
                        service
                            .storage()
                            .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                        applied_ok = false;
                    }
                }
            }
            record_kinds::SECRET_AI if categories.secrets => {
                if env.deleted {
                    let _ = secrets.delete(&ai_key_secret_name(&env.id));
                    let _ = secrets.delete(&ai_headers_secret_name(&env.id));
                    report.applied_records += 1;
                } else {
                    let sec: AiSecretPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    match sec.api_key {
                        Some(k) => {
                            secrets.set(&ai_key_secret_name(&env.id), &SecretValue::new(k))?
                        }
                        None => {
                            let _ = secrets.delete(&ai_key_secret_name(&env.id));
                        }
                    }
                    match sec.headers_json {
                        Some(h) => {
                            secrets.set(&ai_headers_secret_name(&env.id), &SecretValue::new(h))?
                        }
                        None => {
                            let _ = secrets.delete(&ai_headers_secret_name(&env.id));
                        }
                    }
                    report.applied_records += 1;
                }
            }
            record_kinds::SECRET_TRANSLATION if categories.secrets => {
                let key_name = format!("mailx/translation/{}", env.id);
                if env.deleted {
                    let _ = secrets.delete(&key_name);
                    report.applied_records += 1;
                } else {
                    let sec: TranslationSecretPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    secrets.set(&key_name, &SecretValue::new(sec.api_key))?;
                    report.applied_records += 1;
                }
            }
            record_kinds::SECRET_NETWORK if categories.network_routes && categories.secrets => {
                if let Some(secret_name) = network_secret_key(&env.id) {
                    if env.deleted {
                        let _ = secrets.delete(secret_name);
                    } else {
                        let sec: NetworkSecretPayload = serde_json::from_slice(plain)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                        secrets.set(secret_name, &SecretValue::new(sec.password))?;
                    }
                    if env.id == "default" {
                        default_network_secret_changed = true;
                    }
                    report.applied_records += 1;
                }
            }
            _ => {}
        }

        if applied_ok {
            service.storage().delete_e2ee_pending(key)?;
            service
                .storage()
                .upsert_e2ee_sync_record(&E2eeSyncRecordRow {
                    record_key: key.clone(),
                    kind: env.kind.clone(),
                    record_id: env.id.clone(),
                    hlc: env.hlc.clone(),
                    deleted: env.deleted,
                    deleted_at_ms: env.deleted_at_ms,
                    dirty: false,
                    payload_hash,
                })?;
            report.applied_keys.insert(key.clone());
        }
    }

    let mut profile_tracking = None;
    let mut pref_profiles = None;
    if let Some((key, env, incoming)) = incoming_profiles {
        let mailboxes = profile_mailboxes(service)?;
        let mut tombstones = HashSet::new();
        if matches!(transfer, ProfileTransfer::Cloud(_)) {
            let state = service.storage().ensure_e2ee_sync_state()?;
            tombstones.extend(
                service
                    .storage()
                    .list_e2ee_sync_records()?
                    .into_iter()
                    .filter(|row| row.kind == record_kinds::ACCOUNT && row.deleted && !row.dirty)
                    .map(|row| row.record_id),
            );
            if let Some(projection) = state
                .config
                .profiles_projection
                .filter(|p| p.vault_id == vault_id)
            {
                tombstones.extend(projection.retired_accounts.iter().map(Uuid::to_string));
            }
            // Account settings can be disabled while Profiles are enabled. In
            // that case account tombstones never enter the applied-record table.
            apply_manifest_account_status(&mut tombstones, transfer.manifest());
        }
        let mut unavailable_accounts = BTreeSet::new();
        let mut retired_accounts = BTreeSet::new();
        let mut profiles = remap_profile_mailboxes(incoming, |id| {
            let id_text = id.to_string();
            if tombstones.contains(&id_text) {
                retired_accounts.insert(id);
                return None;
            }
            let local_id = if let Some(local_id) = account_id_remap.get(&id_text) {
                Uuid::parse_str(local_id).ok()?
            } else {
                id
            };
            let Some(&can_send) = mailboxes.get(&local_id) else {
                unavailable_accounts.insert(id);
                return None;
            };
            Some((local_id, can_send))
        });
        let current = settings.get()?.settings.profiles;
        if matches!(transfer, ProfileTransfer::Cloud(_)) {
            profiles.active_profile_id = current.active_profile_id;
        }
        let profiles = profiles
            .normalized()
            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
        let payload_hash = sha256_hex(&profile_bytes(
            &portable_profiles(profiles.clone(), &mailboxes, account_aliases, &tombstones),
            transfer,
        )?);
        if profiles != current {
            pref_profiles = Some(profiles);
        }
        profile_tracking = Some((
            key,
            env,
            payload_hash,
            unavailable_accounts,
            retired_accounts,
        ));
    }

    // Apply all preference groups atomically to SettingsStore (preserves local-only fields).
    let applied_network = pref_network.clone();
    let profiles_changed = pref_profiles.is_some();
    let any_pref = pref_general.is_some()
        || pref_appearance.is_some()
        || pref_mail.is_some()
        || pref_security.is_some()
        || pref_compose.is_some()
        || pref_translation.is_some()
        || pref_assistant.is_some()
        || pref_now.is_some()
        || profiles_changed
        || pref_ai.is_some()
        || pref_network.is_some()
        || pref_offline.is_some()
        || pref_account_order.is_some()
        || pref_sidebar.is_some()
        || pref_alert_rules.is_some();
    if any_pref {
        let sync_routes = categories.network_routes;
        let mut migrated_legacy_offline = false;
        let synced_offline_window = if !categories.offline_cache {
            None
        } else if let Some(explicit) = pref_offline {
            Some(explicit)
        } else if let Some(mail) = pref_mail.as_ref() {
            if remote_has_pref_offline {
                None
            } else {
                let valid = match mail.offline_window {
                    OfflineWindow::Invalid => OfflineWindow::Off,
                    valid => valid,
                };
                if valid.is_enabled() {
                    migrated_legacy_offline = true;
                }
                Some(valid)
            }
        } else {
            None
        };
        let snap = settings.apply_synced_settings(sync_routes, synced_offline_window, |app| {
            if let Some(v) = pref_general {
                app.general = v;
            }
            if let Some(v) = pref_appearance {
                app.appearance = v;
            }
            if let Some(v) = pref_mail {
                app.mail = v;
            }
            if let Some(v) = pref_security {
                app.security = v;
            }
            if let Some(mut v) = pref_compose {
                if let Some(local_id) = account_id_remap.get(&v.default_account_id) {
                    v.default_account_id = local_id.clone();
                }
                app.compose = v;
            }
            if let Some(mut v) = pref_translation {
                if !sync_routes {
                    v.route = app.translation.route.clone();
                }
                app.translation = v;
            }
            if let Some(mut v) = pref_assistant {
                v.excluded_accounts = v
                    .excluded_accounts
                    .into_iter()
                    .map(|id| account_id_remap.get(&id).cloned().unwrap_or(id))
                    .collect();
                app.assistant = v;
            }
            if let Some(v) = pref_now {
                app.now = v;
            }
            if let Some(mut v) = pref_profiles {
                if matches!(transfer, ProfileTransfer::Cloud(_)) {
                    v.active_profile_id = app.profiles.active_profile_id;
                }
                app.profiles = v;
            }
            if let Some(mut v) = pref_ai {
                if !sync_routes {
                    v.route = app.ai.route.clone();
                }
                app.ai = v;
            }
            if let Some(v) = pref_network {
                app.network = v;
            }
            if let Some(order) = pref_account_order {
                let mut next_order = Vec::new();
                let mut seen = HashSet::new();
                for id in order.account_ids {
                    let local_id = account_id_remap.get(&id).cloned().unwrap_or(id);
                    if seen.insert(local_id.clone()) {
                        next_order.push(local_id);
                    }
                }
                for local_id in &app.layout.account_order {
                    if seen.insert(local_id.clone()) {
                        next_order.push(local_id.clone());
                    }
                }
                app.layout.account_order = next_order;
            }
            if let Some(sidebar) = pref_sidebar {
                app.layout.sidebar = sidebar;
            }
            if let Some(rules) = pref_alert_rules {
                let is_local_only =
                    |id: &str| {
                        service.storage().account_backend(id).ok().is_some_and(|b| {
                            b.backend == crate::accounts::backend::MailBackend::Local
                        })
                    };
                let mut next_muted: Vec<String> = rules
                    .muted_accounts
                    .into_iter()
                    .map(|id| account_id_remap.get(&id).cloned().unwrap_or(id))
                    .collect();
                for existing in &app.notifications.muted_accounts {
                    if is_local_only(existing) && !next_muted.contains(existing) {
                        next_muted.push(existing.clone());
                    }
                }
                app.notifications.muted_accounts = next_muted;
                app.notifications.muted_senders = rules.muted_senders;
                app.notifications.scope = rules.notification_scope;
                app.notifications.priority_only =
                    rules.notification_scope == NotificationScope::PriorityOnly;
                let mut next_excluded: Vec<String> = rules
                    .badge_excluded_accounts
                    .into_iter()
                    .map(|id| account_id_remap.get(&id).cloned().unwrap_or(id))
                    .collect();
                for existing in &app.badge.excluded_accounts {
                    if is_local_only(existing) && !next_excluded.contains(existing) {
                        next_excluded.push(existing.clone());
                    }
                }
                app.badge.excluded_accounts = next_excluded;
                app.badge.include_reminders = rules.badge_include_reminders;
            }
        })?;
        report.settings_revision = Some(snap.revision);
        if migrated_legacy_offline {
            report.recollect_needed = true;
        }
        let _ = service.set_subject_change_threading(snap.settings.mail.subject_change_threading);
    }
    let network_route_changed = applied_network
        .map(|network| service.set_default_route(network.route))
        .unwrap_or(false);
    if network_route_changed || default_network_secret_changed {
        crate::net::system_proxy::invalidate_cache();
        if default_network_secret_changed && !network_route_changed {
            service.bump_default_route_revision();
        }
        if let Ok(accounts) = service.list() {
            for account in accounts {
                if !matches!(account.connection, MailConnection::Local { .. })
                    && matches!(account.route, RouteConfig::Inherit)
                {
                    report.affected_account_ids.push(account.id);
                }
            }
        }
    }

    if let Some((key, env, payload_hash, unavailable_accounts, retired_accounts)) = profile_tracking
    {
        if matches!(transfer, ProfileTransfer::Cloud(_)) {
            let projection = (!unavailable_accounts.is_empty() || !retired_accounts.is_empty())
                .then(|| StoredProfilesProjection {
                    vault_id: vault_id.to_owned(),
                    unavailable_accounts,
                    retired_accounts,
                });
            let mut state = service.storage().ensure_e2ee_sync_state()?;
            if state.config.profiles_projection != projection {
                state.config.profiles_projection = projection;
                service.storage().save_e2ee_sync_state(&state)?;
            }
        }
        service.storage().delete_e2ee_pending(key)?;
        service
            .storage()
            .upsert_e2ee_sync_record(&E2eeSyncRecordRow {
                record_key: key.clone(),
                kind: env.kind.clone(),
                record_id: env.id.clone(),
                hlc: env.hlc.clone(),
                deleted: env.deleted,
                deleted_at_ms: env.deleted_at_ms,
                dirty: false,
                payload_hash: (!env.deleted).then_some(payload_hash),
            })?;
        report.applied_keys.insert(key.clone());
        report.applied_records += u32::from(profiles_changed);
    }

    Ok(report)
}

#[cfg(test)]
mod appearance_wire_tests {
    use super::{appearance_wire_matches, decode_synced_appearance, encode_synced_appearance};
    use crate::error::ErrorCode;
    use crate::settings::{AppearanceSettings, QuoteFoldMode};

    #[test]
    fn synced_appearance_keeps_boolean_fold_flag_for_legacy_clients() {
        let conversation_only = AppearanceSettings {
            fold_quoted_replies: QuoteFoldMode::ConversationOnly,
            ..AppearanceSettings::default()
        };
        let bytes = encode_synced_appearance(&conversation_only).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["foldQuotedReplies"], serde_json::Value::Bool(true));
        assert_eq!(value["quoteFoldMode"], "conversationOnly");
        assert_eq!(decode_synced_appearance(&bytes).unwrap(), conversation_only);

        let never = AppearanceSettings {
            fold_quoted_replies: QuoteFoldMode::Never,
            ..AppearanceSettings::default()
        };
        let bytes = encode_synced_appearance(&never).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["foldQuotedReplies"], serde_json::Value::Bool(false));
        assert!(value.get("quoteFoldMode").is_none());
        assert_eq!(decode_synced_appearance(&bytes).unwrap(), never);
    }

    #[test]
    fn synced_appearance_decodes_legacy_boolean_payloads() {
        let decode = |bytes: &[u8]| decode_synced_appearance(bytes).unwrap().fold_quoted_replies;
        assert_eq!(
            decode(br#"{"foldQuotedReplies":true}"#),
            QuoteFoldMode::Always
        );
        assert_eq!(
            decode(br#"{"foldQuotedReplies":false}"#),
            QuoteFoldMode::Never
        );
    }

    #[test]
    fn synced_appearance_decodes_intermediate_string_payloads() {
        let decode = |bytes: &[u8]| decode_synced_appearance(bytes).unwrap().fold_quoted_replies;
        assert_eq!(
            decode(br#"{"foldQuotedReplies":"always"}"#),
            QuoteFoldMode::Always
        );
        assert_eq!(
            decode(br#"{"foldQuotedReplies":"conversationOnly"}"#),
            QuoteFoldMode::ConversationOnly
        );
        assert_eq!(
            decode(br#"{"foldQuotedReplies":"never"}"#),
            QuoteFoldMode::Never
        );
        assert_eq!(
            decode(br#"{"foldQuotedReplies":false,"quoteFoldMode":"futureMode"}"#),
            QuoteFoldMode::Never
        );
    }

    #[test]
    fn synced_appearance_encode_normalizes_always_and_invalid() {
        let always = AppearanceSettings {
            fold_quoted_replies: QuoteFoldMode::Always,
            ..AppearanceSettings::default()
        };
        let value: serde_json::Value =
            serde_json::from_slice(&encode_synced_appearance(&always).unwrap()).unwrap();
        assert_eq!(value["foldQuotedReplies"], serde_json::Value::Bool(true));
        assert!(value.get("quoteFoldMode").is_none());

        let invalid = AppearanceSettings {
            fold_quoted_replies: QuoteFoldMode::Invalid,
            ..AppearanceSettings::default()
        };
        let bytes = encode_synced_appearance(&invalid).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["foldQuotedReplies"], serde_json::Value::Bool(true));
        assert!(value.get("quoteFoldMode").is_none());
        assert_eq!(
            decode_synced_appearance(&bytes)
                .unwrap()
                .fold_quoted_replies,
            QuoteFoldMode::Always
        );
    }

    #[test]
    fn synced_appearance_matches_semantically_across_wire_encodings() {
        let local_conversation_only = encode_synced_appearance(&AppearanceSettings {
            fold_quoted_replies: QuoteFoldMode::ConversationOnly,
            ..AppearanceSettings::default()
        })
        .unwrap();
        let local_always = encode_synced_appearance(&AppearanceSettings {
            fold_quoted_replies: QuoteFoldMode::Always,
            ..AppearanceSettings::default()
        })
        .unwrap();
        let local_never = encode_synced_appearance(&AppearanceSettings {
            fold_quoted_replies: QuoteFoldMode::Never,
            ..AppearanceSettings::default()
        })
        .unwrap();

        let legacy_true = br#"{"foldQuotedReplies":true}"#;
        let legacy_false = br#"{"foldQuotedReplies":false}"#;
        let legacy_conversation_only = br#"{"foldQuotedReplies":"conversationOnly"}"#;
        let legacy_string_never = br#"{"foldQuotedReplies":"never"}"#;
        let legacy_string_always = br#"{"foldQuotedReplies":"always"}"#;

        // Different bytes for the same settings must be treated as unchanged so the
        // remote envelope is preserved and no HLC tick/push happens.
        assert_ne!(
            local_conversation_only.as_slice(),
            legacy_conversation_only.as_slice()
        );
        assert!(appearance_wire_matches(
            &local_conversation_only,
            legacy_conversation_only
        ));
        assert!(appearance_wire_matches(&local_always, legacy_true));
        assert!(appearance_wire_matches(&local_never, legacy_false));

        // Different settings stay a real local edit.
        assert!(appearance_wire_matches(&local_never, legacy_string_never));
        assert!(!appearance_wire_matches(
            &local_always,
            legacy_conversation_only
        ));
        assert!(!appearance_wire_matches(
            &local_conversation_only,
            legacy_true
        ));
        assert!(!appearance_wire_matches(&local_never, legacy_string_always));
        assert!(!appearance_wire_matches(&local_never, legacy_true));
        assert!(!appearance_wire_matches(&local_always, b"not-json"));
    }

    #[test]
    fn synced_appearance_decode_failure_reports_format_incompatibility() {
        let err = decode_synced_appearance(b"not-json").unwrap_err();
        assert_eq!(err.code, ErrorCode::SyncVaultIncompatible);
    }
}
