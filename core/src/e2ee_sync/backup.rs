//! Offline `.mailxbak` encrypted archive export, preview, import, and pre-merge
//! local safety snapshots (retaining the latest 3).

use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::Path;

use chrono::Utc;
use uuid::Uuid;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::accounts::AccountService;
use crate::error::{AppError, ErrorCode};
use crate::secrets::SecretStore;
use crate::settings::SettingsStore;

use super::collector::{apply_remote_winners, collect_local_records, preview_remote_document};
use super::crypto::{
    KdfParams, KeySlot, SUPPORTED_FORMAT_VERSION, VaultDek, decrypt_blob, encrypt_blob,
    unwrap_dek_with_passphrase, wrap_dek_with_passphrase,
};
use super::hlc::{HlcTimestamp, now_utc_ms};
use super::merge::{finalize_document, validate_remote_document};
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
        secrets: include_secrets,
        compose_assets: true,
        organize: true,
        preferences: true,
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
        false,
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

fn open_backup_archive(bytes: &[u8], passphrase: &str) -> Result<OpenedBackupArchive, AppError> {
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
    let dek = unwrap_dek_with_passphrase(
        &doc.vault_id,
        doc.format_version,
        &doc.key_slots,
        passphrase,
    )
    .map_err(|e| match e {
        super::crypto::CryptoError::InvalidPassphrase => {
            AppError::new(ErrorCode::SyncPassphraseInvalid)
        }
        _ => AppError::new(ErrorCode::SyncCorruptData),
    })?;
    validate_remote_document(&doc, &dek)?;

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
    passphrase: &str,
) -> Result<E2eeMergePreview, AppError> {
    let (doc, dek, _) = open_backup_archive(bytes, passphrase)?;
    preview_remote_document(service, &doc, &dek, false)
}

pub fn import_backup_bytes(
    service: &mut AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    data_dir: &Path,
    bytes: &[u8],
    passphrase: &str,
    strategy: E2eeMergeStrategy,
) -> Result<(E2eeBackupImportOutcome, Option<u64>, Vec<String>), AppError> {
    let (doc, dek, blobs) = open_backup_archive(bytes, passphrase)?;

    // Save a local pre-restore safety snapshot before mutating local data.
    let _ = write_local_safety_snapshot(service, settings, secrets, data_dir, passphrase);

    let categories = E2eeSyncCategories {
        accounts: true,
        secrets: true,
        compose_assets: true,
        organize: true,
        preferences: true,
    };

    let winners: Vec<_> = match strategy {
        E2eeMergeStrategy::PreferLocal => {
            // Only apply records that do not already exist locally.
            let local_keys: std::collections::HashSet<String> = service
                .storage()
                .list_e2ee_sync_records()?
                .into_iter()
                .map(|r| r.record_key)
                .collect();
            doc.records
                .into_iter()
                .filter(|(k, _)| !local_keys.contains(k))
                .collect()
        }
        E2eeMergeStrategy::Merge | E2eeMergeStrategy::PreferRemote => {
            doc.records.into_iter().collect()
        }
    };

    let no_aliases = BTreeMap::new();
    let report = apply_remote_winners(
        service,
        settings,
        secrets,
        &dek,
        &doc.vault_id,
        &winners,
        &blobs,
        &categories,
        &no_aliases,
        strategy == E2eeMergeStrategy::Merge,
    )?;

    let (accounts_needing_oauth, accounts_needing_security_confirmation) =
        service.storage().account_attention_lists(secrets)?;

    Ok((
        E2eeBackupImportOutcome {
            applied_records: report.applied_records,
            accounts_needing_oauth,
            accounts_needing_security_confirmation,
        },
        report.settings_revision,
        report.affected_account_ids,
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
    let ts = Utc::now().format("%Y%m%dT%H%M%SZ");
    let path = dir.join(format!("before-merge-{ts}.mailxbak"));
    fs::write(&path, bytes).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;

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
