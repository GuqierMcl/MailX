//! Layer 1 entity collection, encryption, preview, and topological `RemoteApply`.
//!
//! Enforces:
//! - Separation of non-sensitive config records and `secret_*` records.
//! - OAuth `refresh_token` / `access_token` are NEVER collected or applied.
//! - `MailBackend::Local` accounts are NEVER collected or applied.
//! - Duplicate-account reconciliation on first merge (`email + backend + host`).
//! - Topological application order with `e2ee_sync_pending` fallback for missing parents.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::accounts::AccountService;
use crate::ai::AiSettings;
use crate::error::{AppError, ErrorCode};
use crate::secrets::{SecretStore, SecretValue};
use crate::settings::{
    AppearanceSettings, AssistantSettings, ComposeSettings, GeneralSettings, MailSettings,
    NowSettings, SecuritySettings, SettingsStore, TranslationProviderId, TranslationSettings,
};
use crate::storage::bodies::StoredBlob;
use crate::storage::e2ee_sync::{
    E2eeSyncRecordRow, SyncedAccountPayload, SyncedIdentityDismissalPayload, SyncedIdentityPayload,
    SyncedMailTagPayload, SyncedSenderRulePayload, SyncedSignatureBindingPayload,
    SyncedSignaturePayload, SyncedTemplateBindingPayload, SyncedTemplatePayload, account_dedup_key,
};

use super::crypto::{
    VaultDek, decrypt_record, derive_meta_key, encrypt_record, hmac_record_id, sha256_hex,
};
use super::hlc::HlcTimestamp;
use super::model::{
    E2eeMergePreview, E2eeSyncCategories, SyncDocument, SyncRecordEnvelope, record_kinds,
};

pub const CURRENT_SCHEMA_VERSION: u16 = 1;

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
    /// Record keys whose `e2ee_sync_records` tracking rows were persisted during apply.
    pub applied_keys: HashSet<String>,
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
#[allow(clippy::too_many_arguments)]
pub fn collect_local_records(
    service: &AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    dek: &VaultDek,
    vault_id: &str,
    categories: &E2eeSyncCategories,
    account_aliases: &BTreeMap<String, String>,
    now_ms: u64,
    include_tombstones: bool,
) -> Result<CollectedLocalState, AppError> {
    let storage = service.storage();
    let state_row = storage.ensure_e2ee_sync_state()?;
    let device_id = state_row.device_id.clone();
    let mut clock = HlcTimestamp::parse(&state_row.last_hlc).unwrap_or_else(HlcTimestamp::zero);
    let meta_key =
        derive_meta_key(dek, vault_id).map_err(|_| AppError::new(ErrorCode::Internal))?;

    let existing_rows: HashMap<String, E2eeSyncRecordRow> = storage
        .list_e2ee_sync_records()?
        .into_iter()
        .map(|r| (r.record_key.clone(), r))
        .collect();

    let map_account_id = |local_id: &str| -> String {
        account_aliases
            .get(local_id)
            .cloned()
            .unwrap_or_else(|| local_id.to_owned())
    };

    let mut plain_entries: Vec<(String, String, Vec<u8>)> = Vec::new();
    let mut blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();

    // 1. Accounts & optional account secrets
    if categories.accounts || categories.secrets {
        let exported_accounts = storage.export_synced_accounts()?;
        for (mut acct, profiles, proxy_secret) in exported_accounts {
            let vault_acct_id = map_account_id(&acct.id);
            acct.id = vault_acct_id.clone();
            if categories.accounts {
                let bytes =
                    serde_json::to_vec(&acct).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((
                    record_kinds::ACCOUNT.to_owned(),
                    vault_acct_id.clone(),
                    bytes,
                ));
            }
            if categories.secrets && acct.oauth_binding.is_none() {
                let non_oauth: Vec<_> = profiles.iter().filter(|p| p.oauth.is_none()).collect();
                let receive_password = non_oauth
                    .first()
                    .and_then(|p| secrets.get(&p.secret_ref).ok().flatten())
                    .map(|s| s.expose_secret().to_owned());
                let submit_password = non_oauth
                    .get(1)
                    .and_then(|p| secrets.get(&p.secret_ref).ok().flatten())
                    .map(|s| s.expose_secret().to_owned());
                let proxy_password = proxy_secret
                    .as_ref()
                    .and_then(|p| secrets.get(&p.secret_ref).ok().flatten())
                    .map(|s| s.expose_secret().to_owned());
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
        for (mut ident, smtp_secret_ref) in exported_identities {
            ident.account_id = map_account_id(&ident.account_id);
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
            }
            let rec_id = format!("{}:{}", binding.scope, binding.target_id);
            let bytes =
                serde_json::to_vec(&binding).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::SIGNATURE_BINDING.to_owned(), rec_id, bytes));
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
                binding.target_id = Some(map_account_id(tid));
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

    // 3. Organize (Mail tags & sender rules)
    if categories.organize {
        for tag in storage.export_synced_mail_tags()? {
            let bytes = serde_json::to_vec(&tag).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::MAIL_TAG.to_owned(), tag.id.clone(), bytes));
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
    }

    // 4. Preferences & AI/Translation API keys
    if categories.preferences || categories.secrets {
        let snap = settings.get()?;
        let s = &snap.settings;
        if categories.preferences {
            let mut general = s.general.clone();
            general.download_directory = None;
            let mut translation = s.translation.clone();
            translation.route = Default::default();
            let mut ai = s.ai.clone();
            ai.route = Default::default();

            let pref_items: Vec<(&str, Vec<u8>)> = vec![
                (
                    record_kinds::PREF_GENERAL,
                    serde_json::to_vec(&general).map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_APPEARANCE,
                    serde_json::to_vec(&s.appearance)
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_MAIL,
                    serde_json::to_vec(&s.mail).map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_SECURITY,
                    serde_json::to_vec(&s.security)
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_COMPOSE,
                    serde_json::to_vec(&s.compose)
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_TRANSLATION,
                    serde_json::to_vec(&translation)
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                ),
                (
                    record_kinds::PREF_ASSISTANT,
                    serde_json::to_vec(&s.assistant)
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
        }
    }

    let mut records = BTreeMap::new();
    let mut payload_hashes = HashMap::new();
    let mut untracked_keys = HashSet::new();
    let mut live_keys = HashSet::new();

    for (kind, id, plaintext) in plain_entries {
        let plaintext = Zeroizing::new(plaintext);
        let record_key = format!("{kind}:{id}");
        live_keys.insert(record_key.clone());
        let p_hash = sha256_hex(&plaintext);
        payload_hashes.insert(record_key.clone(), p_hash.clone());
        if !existing_rows.contains_key(&record_key) {
            untracked_keys.insert(record_key.clone());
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

        let (nonce_b64, ciphertext_b64) = encrypt_record(
            dek,
            vault_id,
            &record_key,
            &kind,
            &id,
            &hlc,
            false,
            CURRENT_SCHEMA_VERSION,
            &plaintext,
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
    if include_tombstones {
        for (record_key, row) in &existing_rows {
            if live_keys.contains(record_key) || !record_kinds::enabled_by(&row.kind, categories) {
                continue;
            }
            let (hlc, deleted_at_ms) = if row.deleted {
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
        .map(|(a, _, _)| (account_dedup_key(a), a.id.clone()))
        .collect();

    let mut remote_account_count = 0u32;
    let mut remote_signature_count = 0u32;
    let mut remote_template_count = 0u32;
    let mut remote_tag_count = 0u32;
    let mut remote_rule_count = 0u32;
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
            record_kinds::SENDER_RULE => remote_rule_count += 1,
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
pub fn apply_remote_winners(
    service: &mut AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    dek: &VaultDek,
    vault_id: &str,
    winners: &[(String, SyncRecordEnvelope)],
    decrypted_blobs: &BTreeMap<String, Vec<u8>>,
    categories: &E2eeSyncCategories,
    account_aliases: &BTreeMap<String, String>,
    dedup_accounts: bool,
) -> Result<ApplyReport, AppError> {
    if winners.is_empty() {
        return Ok(ApplyReport::default());
    }

    let now = now_rfc3339();
    // 1. Store any newly downloaded plaintext blobs into BlobStore first (before DB rows reference them).
    for raw in decrypted_blobs.values() {
        let _ = service.storage().blobs.put(raw)?;
    }

    // 2. Decrypt all winning envelopes up front so any tamper error fails closed BEFORE mutating DB!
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
            record_kinds::SENDER_IDENTITY => 1,
            record_kinds::SIGNATURE | record_kinds::TEMPLATE => 2,
            record_kinds::SIGNATURE_BINDING
            | record_kinds::TEMPLATE_BINDING
            | record_kinds::IDENTITY_DISMISSAL => 3,
            record_kinds::MAIL_TAG | record_kinds::SENDER_RULE => 4,
            k if k.starts_with("pref_") => 5,
            k if record_kinds::is_secret(k) => 6,
            _ => 7,
        }
    }
    decrypted.sort_by_key(|(_, env, _)| topo_rank(&env.kind));

    // Build duplicate-account remap map (`remote_account_id -> local_account_id`).
    // Start with any persisted vault->local aliases, then scan by `(email, backend, host)`.
    let mut account_id_remap: HashMap<String, String> = HashMap::new();
    for (local_id, vault_acct_id) in account_aliases {
        account_id_remap.insert(vault_acct_id.clone(), local_id.clone());
    }
    if dedup_accounts {
        let local_accounts = service.storage().export_synced_accounts()?;
        let local_by_dedup: HashMap<_, String> = local_accounts
            .iter()
            .map(|(a, _, _)| (account_dedup_key(a), a.id.clone()))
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
                    let refs = service.storage_mut().apply_synced_account(&acct, &now)?;
                    account_secret_refs.insert(acct.id.clone(), refs);
                    report.accounts_changed = true;
                    report.affected_account_ids.push(acct.id);
                    report.applied_records += 1;
                }
            }
            record_kinds::SENDER_IDENTITY => {
                if env.deleted {
                    service.storage().delete_synced_identity(&env.id)?;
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
                if !env.deleted {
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
                    let sig: SyncedSignaturePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service.storage_mut().apply_synced_signature(&sig, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::SIGNATURE_BINDING => {
                if !env.deleted {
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
            record_kinds::TEMPLATE => {
                if env.deleted {
                    service.storage().delete_synced_template(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let tmpl: SyncedTemplatePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service.storage_mut().apply_synced_template(&tmpl, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::TEMPLATE_BINDING => {
                if !env.deleted {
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
            record_kinds::MAIL_TAG => {
                if env.deleted {
                    service.storage().delete_synced_mail_tag(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let tag: SyncedMailTagPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service.storage().apply_synced_mail_tag(&tag, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::SENDER_RULE => {
                if env.deleted {
                    service.storage().delete_synced_sender_rule(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let rule: SyncedSenderRulePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service.storage().apply_synced_sender_rule(&rule, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::PREF_GENERAL if !env.deleted => {
                pref_general = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            record_kinds::PREF_APPEARANCE if !env.deleted => {
                pref_appearance = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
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
            record_kinds::PREF_AI if !env.deleted => {
                pref_ai = Some(
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                report.applied_records += 1;
            }
            record_kinds::SECRET_ACCOUNT if categories.secrets && !env.deleted => {
                let sec: AccountSecretPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let target_id = account_id_remap.get(&env.id).unwrap_or(&env.id);
                let refs = if let Some(cached) = account_secret_refs.get(target_id).cloned() {
                    Some(cached)
                } else if let Ok(snap) = service.storage().load(target_id) {
                    let non_oauth: Vec<_> =
                        snap.profiles.iter().filter(|p| p.oauth.is_none()).collect();
                    Some((
                        non_oauth.first().map(|p| p.secret_ref.clone()),
                        non_oauth.get(1).map(|p| p.secret_ref.clone()),
                        snap.proxy_secret.map(|p| p.secret_ref),
                    ))
                } else {
                    None
                };
                if let Some((recv_ref, submit_ref, proxy_ref)) = refs {
                    if let (Some(r), Some(pw)) = (recv_ref, sec.receive_password) {
                        secrets.set(&r, &SecretValue::new(pw))?;
                    }
                    if let (Some(s), Some(pw)) = (submit_ref, sec.submit_password) {
                        secrets.set(&s, &SecretValue::new(pw))?;
                    }
                    if let (Some(p), Some(pw)) = (proxy_ref, sec.proxy_password) {
                        secrets.set(&p, &SecretValue::new(pw))?;
                    }
                    report.accounts_changed = true;
                    report.affected_account_ids.push(target_id.clone());
                    report.applied_records += 1;
                }
            }
            record_kinds::SECRET_IDENTITY_SMTP if categories.secrets && !env.deleted => {
                let sec: IdentitySmtpSecretPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                if let Some(sref) = identity_smtp_refs.get(&env.id) {
                    secrets.set(sref, &SecretValue::new(sec.password))?;
                    report.applied_records += 1;
                }
            }
            record_kinds::SECRET_AI if categories.secrets && !env.deleted => {
                let sec: AiSecretPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                if let Some(k) = sec.api_key {
                    secrets.set(&ai_key_secret_name(&env.id), &SecretValue::new(k))?;
                }
                if let Some(h) = sec.headers_json {
                    secrets.set(&ai_headers_secret_name(&env.id), &SecretValue::new(h))?;
                }
                report.applied_records += 1;
            }
            record_kinds::SECRET_TRANSLATION if categories.secrets && !env.deleted => {
                let sec: TranslationSecretPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let key_name = format!("mailx/translation/{}", env.id);
                secrets.set(&key_name, &SecretValue::new(sec.api_key))?;
                report.applied_records += 1;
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

    // Apply all preference groups atomically to SettingsStore (preserves local-only fields).
    let any_pref = pref_general.is_some()
        || pref_appearance.is_some()
        || pref_mail.is_some()
        || pref_security.is_some()
        || pref_compose.is_some()
        || pref_translation.is_some()
        || pref_assistant.is_some()
        || pref_now.is_some()
        || pref_ai.is_some();
    if any_pref {
        let snap = settings.apply_synced_settings(|app| {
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
            if let Some(v) = pref_compose {
                app.compose = v;
            }
            if let Some(v) = pref_translation {
                app.translation = v;
            }
            if let Some(v) = pref_assistant {
                app.assistant = v;
            }
            if let Some(v) = pref_now {
                app.now = v;
            }
            if let Some(v) = pref_ai {
                app.ai = v;
            }
        })?;
        report.settings_revision = Some(snap.revision);
    }

    Ok(report)
}
