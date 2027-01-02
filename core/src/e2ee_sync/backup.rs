//! Offline `.mailxbak` encrypted archive export, preview, import, and pre-merge
//! local safety snapshots (retaining the latest 3).

use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::Path;

use chrono::Utc;
use uuid::Uuid;
use zeroize::Zeroizing;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::accounts::AccountService;
use crate::error::{AppError, ErrorCode};
use crate::secrets::SecretStore;
use crate::settings::SettingsStore;

use super::collector::{
    ProfileTransfer, apply_remote_winners, collect_local_records, preview_remote_document,
};
use super::crypto::{
    self, KdfParams, KeySlot, SUPPORTED_FORMAT_VERSION, VaultDek, VaultUnlock, decode_recovery_key,
    decrypt_blob, encrypt_blob, unwrap_dek_with_passphrase, wrap_dek_with_passphrase,
};
use super::hlc::{HlcTimestamp, now_utc_ms};
use super::merge::{MergeError, finalize_document, validate_remote_document};
use super::model::{
    E2eeBackupImportOutcome, E2eeDocumentSource, E2eeMergePreview, E2eeMergeStrategy,
    E2eeSyncCategories, SyncDocument,
};

pub const MAX_BACKUP_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LOCAL_SAFETY_BACKUPS: usize = 3;

/// Exports all Layer 1 data (and optionally non-OAuth secrets) into an encrypted
/// `.mailxbak` ZIP archive containing `sync.json` and `blobs/<hash>.enc`.
pub fn export_backup_bytes(
    service: &AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    passphrase: &str,
    include_secrets: bool,
    source_kind: E2eeDocumentSource,
    kdf_override: Option<KdfParams>,
) -> Result<Vec<u8>, AppError> {
    if passphrase.is_empty() {
        return Err(AppError::validation("passphrase"));
    }
    let vault_id = Uuid::new_v4().to_string();
    let dek = VaultDek::generate().map_err(|_| AppError::new(ErrorCode::Internal))?;
    let kdf = match kdf_override {
        Some(k) => k,
        None => KdfParams::generate_default().map_err(|_| AppError::new(ErrorCode::Internal))?,
    };
    let slot = wrap_dek_with_passphrase(
        &vault_id,
        SUPPORTED_FORMAT_VERSION,
        "slot_primary",
        passphrase,
        &dek,
        kdf,
    )
    .map_err(|_| AppError::new(ErrorCode::Internal))?;

    let bytes = export_backup_bytes_with_vault(
        service,
        settings,
        secrets,
        &vault_id,
        &dek,
        vec![slot],
        include_secrets,
        source_kind,
    )?;
    Ok(bytes)
}

#[allow(clippy::too_many_arguments)]
fn export_backup_bytes_with_vault(
    service: &AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    vault_id: &str,
    dek: &VaultDek,
    key_slots: Vec<KeySlot>,
    include_secrets: bool,
    source_kind: E2eeDocumentSource,
) -> Result<Vec<u8>, AppError> {
    let categories = E2eeSyncCategories {
        accounts: true,
        contacts: true,
        secrets: include_secrets,
        compose_assets: true,
        organize: true,
        preferences: true,
        openpgp: true,
        network_routes: false,
        offline_cache: true,
    };
    let now_ms = now_utc_ms();
    let no_aliases = BTreeMap::new();
    let collected = collect_local_records(
        service,
        settings,
        secrets,
        dek,
        vault_id,
        &categories,
        &no_aliases,
        now_ms,
        ProfileTransfer::Backup,
    )?;

    let device_id = service.storage().ensure_e2ee_sync_state()?.device_id;
    let doc = finalize_document(
        dek,
        vault_id.to_owned(),
        HlcTimestamp::zero().encode(),
        Some(now_ms),
        now_ms,
        device_id,
        source_kind,
        key_slots,
        collected.records,
        BTreeMap::new(),
    )?;
    let doc_json =
        serde_json::to_vec_pretty(&doc).map_err(|_| AppError::new(ErrorCode::Internal))?;

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer
            .start_file("sync.json", options)
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        writer
            .write_all(&doc_json)
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;

        for (blob_id, raw) in &collected.blobs {
            let encrypted = encrypt_blob(dek, vault_id, blob_id, raw)
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
            writer
                .start_file(format!("blobs/{blob_id}.enc"), options)
                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
            writer
                .write_all(&encrypted)
                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        }
        writer
            .finish()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    }
    Ok(cursor.into_inner())
}

type OpenedBackupArchive = (SyncDocument, VaultDek, BTreeMap<String, Vec<u8>>);

/// Unwraps the archive's vault key and proves it belongs to this archive.
///
/// A recovery phrase also works in the passphrase field: the safety snapshot
/// written before a recovery-key import is protected by that same phrase, and
/// users retype it from the file they saved, spacing and case included. So a
/// passphrase that is really a phrase is retried normalized, and then as a
/// recovery key (for archives whose key slot is wrapped by the phrase itself).
fn unlock_archive_key(doc: &SyncDocument, unlock: VaultUnlock<'_>) -> Result<VaultDek, AppError> {
    let failure = match unlock.unwrap_key(&doc.vault_id, doc.format_version, &doc.key_slots) {
        Ok(dek) => match validate_remote_document(doc, &dek) {
            Ok(()) => return Ok(dek),
            Err(err) => archive_key_error(unlock, ArchiveKeyFailure::Merge(err)),
        },
        Err(err) => archive_key_error(unlock, ArchiveKeyFailure::Crypto(err)),
    };
    if let VaultUnlock::Passphrase(text) = unlock {
        let lowered = Zeroizing::new(text.to_lowercase());
        let normalized = Zeroizing::new(lowered.split_whitespace().collect::<Vec<_>>().join(" "));
        for candidate in [normalized.as_str(), text] {
            if let Ok(dek) = unwrap_dek_with_passphrase(
                &doc.vault_id,
                doc.format_version,
                &doc.key_slots,
                candidate,
            ) && validate_remote_document(doc, &dek).is_ok()
            {
                return Ok(dek);
            }
            if let Ok(dek) = decode_recovery_key(candidate)
                && validate_remote_document(doc, &dek).is_ok()
            {
                return Ok(dek);
            }
        }
    }
    Err(failure)
}

enum ArchiveKeyFailure {
    Crypto(crypto::CryptoError),
    Merge(MergeError),
}

/// Maps a failed unlock to the error the user should see. Only a wrong key is
/// blamed on the field they typed in; a damaged archive keeps its own message,
/// because telling someone to recheck 24 correct words they copied verbatim
/// hides the real problem.
fn archive_key_error(unlock: VaultUnlock<'_>, failure: ArchiveKeyFailure) -> AppError {
    match failure {
        ArchiveKeyFailure::Crypto(crypto::CryptoError::InvalidPassphrase) => {
            AppError::new(ErrorCode::SyncPassphraseInvalid)
        }
        ArchiveKeyFailure::Crypto(crypto::CryptoError::InvalidRecoveryKey) => match unlock {
            VaultUnlock::RecoveryKey(_) => AppError::new(ErrorCode::SyncRecoveryKeyInvalid),
            VaultUnlock::Passphrase(_) => AppError::new(ErrorCode::SyncPassphraseInvalid),
        },
        ArchiveKeyFailure::Merge(MergeError::IntegrityCheckFailed) => match unlock {
            VaultUnlock::RecoveryKey(_) => AppError::new(ErrorCode::SyncRecoveryKeyInvalid),
            VaultUnlock::Passphrase(_) => AppError::new(ErrorCode::SyncPassphraseInvalid),
        },
        ArchiveKeyFailure::Crypto(_) => AppError::new(ErrorCode::SyncCorruptData),
        ArchiveKeyFailure::Merge(err) => err.into(),
    }
}

fn open_backup_archive(
    bytes: &[u8],
    unlock: VaultUnlock<'_>,
) -> Result<OpenedBackupArchive, AppError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;

    let mut doc_bytes = Vec::new();
    {
        let mut entry = archive
            .by_name("sync.json")
            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
        entry
            .read_to_end(&mut doc_bytes)
            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    }

    let doc: SyncDocument = serde_json::from_slice(&doc_bytes)
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    if doc.format_version > SUPPORTED_FORMAT_VERSION {
        return Err(AppError::new(ErrorCode::SyncVaultIncompatible));
    }
    let dek = unlock_archive_key(&doc, unlock)?;

    let mut blobs = BTreeMap::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
        let name = entry
            .name()
            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?
            .into_owned();
        if let Some(rest) = name.strip_prefix("blobs/")
            && let Some(blob_id) = rest.strip_suffix(".enc")
        {
            let mut enc = Vec::new();
            entry
                .read_to_end(&mut enc)
                .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            let plain = decrypt_blob(&dek, &doc.vault_id, blob_id, &enc)
                .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            blobs.insert(blob_id.to_owned(), plain);
        }
    }

    Ok((doc, dek, blobs))
}

pub fn preview_backup_bytes(
    service: &AccountService,
    bytes: &[u8],
    unlock: VaultUnlock<'_>,
) -> Result<E2eeMergePreview, AppError> {
    let (doc, dek, _) = open_backup_archive(bytes, unlock)?;
    preview_remote_document(service, &doc, &dek, false)
}

pub type BackupImportResult = (
    E2eeBackupImportOutcome,
    Option<u64>,
    Vec<String>,
    Vec<String>,
);

#[allow(clippy::too_many_arguments)]
pub fn import_backup_bytes(
    service: &mut AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    data_dir: &Path,
    bytes: &[u8],
    unlock: VaultUnlock<'_>,
    passphrase_for_snapshot: &str,
    strategy: E2eeMergeStrategy,
) -> Result<BackupImportResult, AppError> {
    let (doc, dek, blobs) = open_backup_archive(bytes, unlock)?;
    let remote_has_pref_offline = doc
        .records
        .get("pref_offline:singleton")
        .is_some_and(|env| !env.deleted);

    // Save a local pre-restore safety snapshot before mutating local data.
    let _ = write_local_safety_snapshot(
        service,
        settings,
        secrets,
        data_dir,
        passphrase_for_snapshot,
    );

    let categories = E2eeSyncCategories {
        accounts: true,
        contacts: true,
        secrets: true,
        compose_assets: true,
        organize: true,
        preferences: true,
        openpgp: true,
        network_routes: false,
        offline_cache: true,
    };

    // Snapshot existing Cloud Sync tracking rows so importing an offline backup
    // (which uses an ephemeral vault_id/DEK) never pollutes Cloud Sync's
    // `e2ee_sync_records` or `e2ee_sync_pending` tables with ephemeral HMACs.
    let prior_records = service.storage().list_e2ee_sync_records()?;
    let prior_pending = service.storage().list_e2ee_pending()?;

    let mut account_aliases = BTreeMap::new();
    let winners: Vec<_> = match strategy {
        E2eeMergeStrategy::PreferLocal => {
            // Check actual live local entities rather than `e2ee_sync_records`
            // (which is empty on offline-only devices and keyed to a different
            // vault_id on cloud-synced devices).
            let local_accounts = service.storage().export_synced_accounts()?;
            let local_account_ids: std::collections::HashSet<String> =
                local_accounts.iter().map(|(a, _)| a.id.clone()).collect();
            let local_account_dedups: std::collections::HashMap<_, _> = local_accounts
                .iter()
                .map(|(a, _)| (crate::storage::e2ee_sync::account_dedup_key(a), &a.id))
                .collect();
            let local_identities = service.storage().export_synced_identities()?;
            let local_identity_ids: std::collections::HashSet<String> =
                local_identities.iter().map(|(i, _)| i.id.clone()).collect();
            let local_identity_addrs: std::collections::HashSet<(String, String)> =
                local_identities
                    .iter()
                    .map(|(i, _)| (i.account_id.clone(), i.address.to_ascii_lowercase()))
                    .collect();
            let local_sig_ids: std::collections::HashSet<String> = service
                .storage()
                .export_synced_signatures()?
                .into_iter()
                .map(|s| s.id)
                .collect();
            let local_tmpl_ids: std::collections::HashSet<String> = service
                .storage()
                .export_synced_templates()?
                .into_iter()
                .map(|t| t.id)
                .collect();
            let local_tags = service.storage().export_synced_mail_tags()?;
            let local_tag_ids: std::collections::HashSet<String> =
                local_tags.iter().map(|t| t.id.clone()).collect();
            let local_tag_names: std::collections::HashSet<String> = local_tags
                .iter()
                .map(|t| t.name.trim().to_lowercase())
                .collect();
            let local_msg_tag_keys: std::collections::HashSet<(String, String)> = service
                .storage()
                .export_synced_message_tags()?
                .into_iter()
                .map(|b| (b.account_id, b.message_id))
                .collect();
            let local_cat_ids: std::collections::HashSet<String> = service
                .storage()
                .export_synced_mail_categories()?
                .into_iter()
                .map(|c| c.id)
                .collect();
            let local_rule_addrs: std::collections::HashSet<String> = service
                .storage()
                .export_synced_sender_rules()?
                .into_iter()
                .map(|r| r.address.to_ascii_lowercase())
                .collect();
            let local_mail_rule_ids: std::collections::HashSet<String> = service
                .storage()
                .export_synced_mail_rules()?
                .into_iter()
                .map(|r| r.id)
                .collect();
            let local_contact_groups = service.storage().export_synced_contact_groups()?;
            let local_contact_group_ids: std::collections::HashSet<String> =
                local_contact_groups.iter().map(|g| g.id.clone()).collect();
            let local_contact_group_names: std::collections::HashSet<String> = local_contact_groups
                .iter()
                .map(|g| g.name.trim().to_lowercase())
                .collect();
            let local_contacts = service.storage().export_synced_contacts()?;
            let local_contact_ids: std::collections::HashSet<String> =
                local_contacts.iter().map(|c| c.id.clone()).collect();
            let local_contact_emails: std::collections::HashSet<String> = local_contacts
                .iter()
                .flat_map(|c| c.emails.iter().map(|e| e.address.to_ascii_lowercase()))
                .collect();
            let local_sig_bindings: std::collections::HashSet<String> = service
                .storage()
                .export_synced_signature_bindings()?
                .into_iter()
                .map(|b| format!("{}:{}", b.scope, b.target_id))
                .collect();
            let local_reply_sig_bindings: std::collections::HashSet<String> = service
                .storage()
                .export_synced_reply_signature_bindings()?
                .into_iter()
                .map(|b| format!("{}:{}", b.scope, b.target_id))
                .collect();
            let local_tmpl_bindings: std::collections::HashSet<String> = service
                .storage()
                .export_synced_template_bindings()?
                .into_iter()
                .map(|b| {
                    format!(
                        "{}:{}:{}",
                        b.scope,
                        b.target_id.as_deref().unwrap_or("global"),
                        b.kind
                    )
                })
                .collect();
            let local_sent_folder_targets: std::collections::HashSet<(String, String)> = service
                .storage()
                .export_synced_sent_folder_targets()?
                .into_iter()
                .map(|t| (t.scope, t.target_id))
                .collect();
            let local_folder_role_overrides: std::collections::HashSet<(String, String)> = service
                .storage()
                .export_synced_folder_role_overrides()?
                .into_iter()
                .map(|o| (o.account_id, o.role))
                .collect();
            let local_folder_prefs: std::collections::HashSet<(String, String)> = service
                .storage()
                .export_synced_folder_prefs()?
                .into_iter()
                .map(|p| (p.account_id, p.remote_name))
                .collect();
            let local_contact_aggregations: std::collections::HashSet<(String, String)> = service
                .storage()
                .export_synced_contact_aggregations()?
                .into_iter()
                .map(|a| (a.address.to_ascii_lowercase(), a.sender_name_key))
                .collect();
            let local_contact_suppressions: std::collections::HashSet<String> = service
                .storage()
                .export_synced_contact_suppressions()?
                .into_iter()
                .map(|addr| addr.to_ascii_lowercase())
                .collect();
            let local_openpgp_rows = service.storage().export_synced_openpgp_keys()?;
            let local_openpgp_fps: std::collections::HashSet<String> = local_openpgp_rows
                .iter()
                .map(|(fp, _, _)| fp.clone())
                .collect();
            let local_openpgp_secret_fps: std::collections::HashSet<String> = local_openpgp_rows
                .iter()
                .filter(|(_, _, sec)| sec.is_some())
                .map(|(fp, _, _)| fp.clone())
                .collect();
            let local_openpgp_sender_addrs: std::collections::HashSet<String> = service
                .storage()
                .export_synced_openpgp_sender_keys()?
                .into_iter()
                .map(|b| b.address.to_ascii_lowercase())
                .collect();
            let has_local_settings = settings.get().is_ok_and(|snap| snap.stored);

            let mut skipped_account_ids = std::collections::HashSet::new();
            let mut portable_to_local_accounts = std::collections::HashMap::<String, String>::new();
            let mut filtered = Vec::new();
            for (k, env) in doc.records {
                if env.deleted {
                    continue;
                }
                let plain = super::crypto::decrypt_record(
                    &dek,
                    &doc.vault_id,
                    &k,
                    &env.kind,
                    &env.id,
                    &env.hlc,
                    env.deleted,
                    env.schema_version,
                    &env.nonce_b64,
                    &env.ciphertext_b64,
                )
                .ok();
                let exists_locally = match env.kind.as_str() {
                    super::model::record_kinds::ACCOUNT => {
                        let local_id = plain
                            .as_deref()
                            .and_then(|p| {
                                serde_json::from_slice::<
                                    crate::storage::e2ee_sync::SyncedAccountPayload,
                                >(p)
                                .ok()
                            })
                            .and_then(|a| {
                                if local_account_ids.contains(&a.id) {
                                    Some(a.id)
                                } else {
                                    local_account_dedups
                                        .get(&crate::storage::e2ee_sync::account_dedup_key(&a))
                                        .map(|id| (*id).clone())
                                }
                            });
                        if let Some(local_id) = local_id {
                            skipped_account_ids.insert(env.id.clone());
                            portable_to_local_accounts.insert(env.id.clone(), local_id.clone());
                            account_aliases.insert(local_id, env.id.clone());
                            true
                        } else {
                            false
                        }
                    }
                    super::model::record_kinds::SECRET_ACCOUNT
                    | super::model::record_kinds::ACCOUNT_OFFLINE => {
                        local_account_ids.contains(&env.id) || skipped_account_ids.contains(&env.id)
                    }
                    super::model::record_kinds::SENDER_IDENTITY => {
                        local_identity_ids.contains(&env.id)
                            || plain
                                .as_deref()
                                .and_then(|p| {
                                    serde_json::from_slice::<
                                        crate::storage::e2ee_sync::SyncedIdentityPayload,
                                    >(p)
                                    .ok()
                                })
                                .is_some_and(|i| {
                                    local_identity_addrs
                                        .contains(&(i.account_id, i.address.to_ascii_lowercase()))
                                })
                    }
                    super::model::record_kinds::SECRET_IDENTITY_SMTP => {
                        local_identity_ids.contains(&env.id)
                    }
                    super::model::record_kinds::SIGNATURE => local_sig_ids.contains(&env.id),
                    super::model::record_kinds::TEMPLATE => local_tmpl_ids.contains(&env.id),
                    super::model::record_kinds::MAIL_CATEGORY => local_cat_ids.contains(&env.id),
                    super::model::record_kinds::MAIL_TAG => {
                        local_tag_ids.contains(&env.id)
                            || plain
                                .as_deref()
                                .and_then(|p| {
                                    serde_json::from_slice::<
                                        crate::storage::e2ee_sync::SyncedMailTagPayload,
                                    >(p)
                                    .ok()
                                })
                                .is_some_and(|t| {
                                    local_tag_names.contains(&t.name.trim().to_lowercase())
                                })
                    }
                    super::model::record_kinds::MESSAGE_TAG => plain
                        .as_deref()
                        .and_then(|p| {
                            serde_json::from_slice::<
                                crate::storage::e2ee_sync::SyncedMessageTagPayload,
                            >(p)
                            .ok()
                        })
                        .is_some_and(|b| {
                            let local_acct = portable_to_local_accounts
                                .get(&b.account_id)
                                .unwrap_or(&b.account_id);
                            local_msg_tag_keys.contains(&(local_acct.clone(), b.message_id))
                        }),
                    super::model::record_kinds::SENDER_RULE => plain
                        .as_deref()
                        .and_then(|p| {
                            serde_json::from_slice::<
                                crate::storage::e2ee_sync::SyncedSenderRulePayload,
                            >(p)
                            .ok()
                        })
                        .is_some_and(|r| {
                            local_rule_addrs.contains(&r.address.to_ascii_lowercase())
                        }),
                    super::model::record_kinds::MAIL_RULE => local_mail_rule_ids.contains(&env.id),
                    super::model::record_kinds::CONTACT_GROUP => {
                        local_contact_group_ids.contains(&env.id)
                            || plain
                                .as_deref()
                                .and_then(|p| {
                                    serde_json::from_slice::<
                                        crate::storage::e2ee_sync::SyncedContactGroupPayload,
                                    >(p)
                                    .ok()
                                })
                                .is_some_and(|g| {
                                    local_contact_group_names
                                        .contains(&g.name.trim().to_lowercase())
                                })
                    }
                    super::model::record_kinds::CONTACT => {
                        local_contact_ids.contains(&env.id)
                            || plain
                                .as_deref()
                                .and_then(|p| {
                                    serde_json::from_slice::<
                                        crate::storage::e2ee_sync::SyncedContactPayload,
                                    >(p)
                                    .ok()
                                })
                                .is_some_and(|c| {
                                    c.emails.iter().any(|e| {
                                        local_contact_emails
                                            .contains(&e.address.to_ascii_lowercase())
                                    })
                                })
                    }
                    super::model::record_kinds::SIGNATURE_BINDING => {
                        local_sig_bindings.contains(&env.id)
                    }
                    super::model::record_kinds::SIGNATURE_REPLY_BINDING => {
                        local_reply_sig_bindings.contains(&env.id)
                    }
                    super::model::record_kinds::TEMPLATE_BINDING => {
                        local_tmpl_bindings.contains(&env.id)
                    }
                    super::model::record_kinds::SENT_FOLDER_TARGET => plain
                        .as_deref()
                        .and_then(|p| {
                            serde_json::from_slice::<
                                crate::storage::e2ee_sync::SyncedSentFolderTargetPayload,
                            >(p)
                            .ok()
                        })
                        .is_some_and(|t| {
                            let target_id = if t.scope == "account" {
                                portable_to_local_accounts
                                    .get(&t.target_id)
                                    .cloned()
                                    .unwrap_or(t.target_id)
                            } else {
                                t.target_id
                            };
                            local_sent_folder_targets.contains(&(t.scope, target_id))
                        }),
                    super::model::record_kinds::FOLDER_ROLE_OVERRIDE => plain
                        .as_deref()
                        .and_then(|p| {
                            serde_json::from_slice::<
                                crate::storage::e2ee_sync::SyncedFolderRoleOverridePayload,
                            >(p)
                            .ok()
                        })
                        .is_some_and(|o| {
                            let local_acct = portable_to_local_accounts
                                .get(&o.account_id)
                                .unwrap_or(&o.account_id);
                            local_folder_role_overrides.contains(&(local_acct.clone(), o.role))
                        }),
                    super::model::record_kinds::FOLDER_PREF => plain
                        .as_deref()
                        .and_then(|p| {
                            serde_json::from_slice::<
                                crate::storage::e2ee_sync::SyncedFolderPrefPayload,
                            >(p)
                            .ok()
                        })
                        .is_some_and(|fp| {
                            let local_acct = portable_to_local_accounts
                                .get(&fp.account_id)
                                .unwrap_or(&fp.account_id);
                            local_folder_prefs.contains(&(local_acct.clone(), fp.remote_name))
                        }),
                    super::model::record_kinds::CONTACT_AGGREGATION => plain
                        .as_deref()
                        .and_then(|p| {
                            serde_json::from_slice::<
                                crate::storage::e2ee_sync::SyncedContactAggregationPayload,
                            >(p)
                            .ok()
                        })
                        .is_some_and(|a| {
                            local_contact_aggregations
                                .contains(&(a.address.to_ascii_lowercase(), a.sender_name_key))
                        }),
                    super::model::record_kinds::CONTACT_SUPPRESSION => plain
                        .as_deref()
                        .and_then(|p| {
                            serde_json::from_slice::<
                                crate::storage::e2ee_sync::SyncedContactSuppressionPayload,
                            >(p)
                            .ok()
                        })
                        .is_some_and(|s| {
                            let addr = s.address.to_ascii_lowercase();
                            local_contact_suppressions.contains(&addr)
                                || local_contact_emails.contains(&addr)
                        }),
                    super::model::record_kinds::OPENPGP_KEY => local_openpgp_fps.contains(&env.id),
                    super::model::record_kinds::SECRET_OPENPGP => {
                        local_openpgp_secret_fps.contains(&env.id)
                    }
                    super::model::record_kinds::OPENPGP_SENDER_KEY => plain
                        .as_deref()
                        .and_then(|p| {
                            serde_json::from_slice::<
                                crate::storage::e2ee_sync::SyncedOpenPgpSenderKeyPayload,
                            >(p)
                            .ok()
                        })
                        .is_some_and(|b| {
                            local_openpgp_sender_addrs.contains(&b.address.to_ascii_lowercase())
                        }),
                    super::model::record_kinds::ACCOUNT_ORDER => has_local_settings,
                    kind if kind.starts_with("pref_") => has_local_settings,
                    _ => false,
                };
                if !exists_locally {
                    filtered.push((k, env));
                }
            }
            filtered
        }
        E2eeMergeStrategy::Merge | E2eeMergeStrategy::PreferRemote => {
            doc.records.into_iter().collect()
        }
    };

    let report = apply_remote_winners(
        service,
        settings,
        secrets,
        &dek,
        &doc.vault_id,
        &winners,
        &blobs,
        &categories,
        &account_aliases,
        ProfileTransfer::Backup,
        remote_has_pref_offline,
    )?;

    // Restore Cloud Sync's tracking tables so backup-archive ephemeral keys never
    // pollute an active Cloud Sync vault; Cloud Sync will naturally hash and push
    // newly imported entities on its next run.
    service
        .storage()
        .db
        .execute("DELETE FROM e2ee_sync_records", [])?;
    service
        .storage()
        .db
        .execute("DELETE FROM e2ee_sync_pending", [])?;
    for row in &prior_records {
        service.storage().upsert_e2ee_sync_record(row)?;
    }
    for (k, env) in &prior_pending {
        service
            .storage()
            .upsert_e2ee_pending(k, &env.kind, &env.hlc, env)?;
    }

    let (
        accounts_needing_oauth,
        accounts_needing_oauth_ids,
        accounts_needing_security_confirmation,
    ) = service.storage().account_attention_lists(secrets, false)?;

    Ok((
        E2eeBackupImportOutcome {
            applied_records: report.applied_records,
            accounts_needing_oauth,
            accounts_needing_oauth_ids,
            accounts_needing_security_confirmation,
        },
        report.settings_revision,
        report.affected_account_ids,
        report.offline_window_account_ids,
    ))
}

/// Writes an automatic pre-merge/pre-restore safety snapshot to
/// `<data_dir>/sync-backups/before-merge-<timestamp>.mailxbak` and prunes older
/// files beyond `MAX_LOCAL_SAFETY_BACKUPS` (3).
pub fn write_local_safety_snapshot(
    service: &AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    data_dir: &Path,
    passphrase_or_key: &str,
) -> Result<(), AppError> {
    let bytes = export_backup_bytes(
        service,
        settings,
        secrets,
        passphrase_or_key,
        false,
        E2eeDocumentSource::SafetySnapshot,
        None,
    )?;
    write_safety_snapshot_file(data_dir, &bytes)
}

/// Writes a pre-restore safety snapshot encrypted using the unlocked vault's
/// existing DEK and passphrase-wrapped `key_slots`, so the file is immediately
/// restorable with the user's sync passphrase without re-running Argon2id.
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_local_safety_snapshot_with_vault_slots(
    service: &AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    data_dir: &Path,
    vault_id: &str,
    dek: &VaultDek,
    key_slots: Vec<KeySlot>,
) -> Result<(), AppError> {
    let bytes = export_backup_bytes_with_vault(
        service,
        settings,
        secrets,
        vault_id,
        dek,
        key_slots,
        false,
        E2eeDocumentSource::SafetySnapshot,
    )?;
    write_safety_snapshot_file(data_dir, &bytes)
}

fn write_safety_snapshot_file(data_dir: &Path, bytes: &[u8]) -> Result<(), AppError> {
    let dir = data_dir.join("sync-backups");
    fs::create_dir_all(&dir).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    let ts = Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let final_path = dir.join(format!("before-merge-{ts}-{suffix}.mailxbak"));
    let tmp_path = dir.join(format!(".before-merge-{ts}-{suffix}.tmp"));
    fs::write(&tmp_path, bytes).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    if fs::rename(&tmp_path, &final_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::new(ErrorCode::StorageUnavailable));
    }

    let mut entries: Vec<_> = fs::read_dir(&dir)
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("before-merge-") && n.ends_with(".mailxbak"))
        })
        .collect();
    entries.sort_by_key(|e| e.file_name());
    if entries.len() > MAX_LOCAL_SAFETY_BACKUPS {
        for stale in &entries[..entries.len() - MAX_LOCAL_SAFETY_BACKUPS] {
            let _ = fs::remove_file(stale.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod profiles_tests;
#[cfg(test)]
mod recovery_tests;
