//! Decentralized record-level HLC merge engine, 90-day tombstones,
//! forward-compatible passthrough, and stale-device protection.

use std::collections::{BTreeMap, HashSet};

use super::crypto::{
    DocumentEnvelopeMeta, FORMAT_NAME, SUPPORTED_FORMAT_VERSION, VaultDek, compute_document_mac,
    verify_document_mac,
};
use super::hlc::HlcTimestamp;
use super::model::{
    CURRENT_APP_VERSION, E2eeDocumentSource, E2eeMergeStrategy, E2eeSyncCategories, SyncDocument,
    SyncRecordEnvelope, TOMBSTONE_TTL_MS, record_kinds,
};
use crate::error::{AppError, ErrorCode};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeError {
    IncompatibleFormatVersion { found: u16 },
    InvalidDocument,
    IntegrityCheckFailed,
}

impl From<MergeError> for AppError {
    fn from(value: MergeError) -> Self {
        match value {
            MergeError::IncompatibleFormatVersion { .. } => {
                AppError::new(ErrorCode::SyncVaultIncompatible)
            }
            MergeError::InvalidDocument | MergeError::IntegrityCheckFailed => {
                AppError::new(ErrorCode::SyncCorruptData)
            }
        }
    }
}

/// Validates a parsed remote `SyncDocument` (format, version, and top-level MAC).
pub fn validate_remote_document(doc: &SyncDocument, dek: &VaultDek) -> Result<(), MergeError> {
    if doc.format != FORMAT_NAME {
        return Err(MergeError::InvalidDocument);
    }
    if doc.format_version > SUPPORTED_FORMAT_VERSION {
        return Err(MergeError::IncompatibleFormatVersion {
            found: doc.format_version,
        });
    }
    if doc.format_version == 0 || doc.vault_id.trim().is_empty() {
        return Err(MergeError::InvalidDocument);
    }
    let meta = DocumentEnvelopeMeta {
        app_version: doc.app_version.as_deref(),
        created_at_ms: doc.created_at_ms,
        source_kind: doc.source_kind,
    };
    verify_document_mac(
        dek,
        doc.format_version,
        &doc.vault_id,
        &doc.tombstone_gc_watermark_hlc,
        &meta,
        &doc.records,
        &doc.document_mac_b64,
    )
    .map_err(|_| MergeError::IntegrityCheckFailed)?;
    Ok(())
}

/// Returns `true` if `last_synced_hlc` is strictly older than the remote
/// `tombstone_gc_watermark_hlc`, meaning this device may have missed tombstones
/// that were already garbage-collected after 90 days.
pub fn is_stale_device(last_synced_hlc: Option<&str>, remote_gc_watermark: &str) -> bool {
    let Some(watermark) = HlcTimestamp::parse(remote_gc_watermark) else {
        return false;
    };
    if watermark == HlcTimestamp::zero() {
        return false;
    }
    let Some(last) = last_synced_hlc.and_then(HlcTimestamp::parse) else {
        return false;
    };
    last < watermark
}

/// Result of merging local encrypted envelopes with an optional remote document.
#[derive(Clone, Debug)]
pub struct MergeOutcome {
    /// Merged records ready to be placed into the next remote `SyncDocument`.
    pub merged_records: BTreeMap<String, SyncRecordEnvelope>,
    /// Records won by the remote document that should be decrypted and applied locally.
    pub remote_winners: Vec<(String, SyncRecordEnvelope)>,
    /// Unknown record kinds or higher `schemaVersion` records kept verbatim for passthrough.
    pub passthrough_records: Vec<(String, SyncRecordEnvelope)>,
    /// Updated `tombstoneGcWatermarkHlc` after purging tombstones older than 90 days.
    pub next_gc_watermark_hlc: String,
    /// Whether the merged document differs from the remote document and needs a push.
    pub needs_push: bool,
    /// True if any remote timestamp exceeded the 24-hour future drift guard.
    pub clock_drift_warning: bool,
}

pub(crate) fn compare_hlc(a: &str, b: &str) -> std::cmp::Ordering {
    match (HlcTimestamp::parse(a), HlcTimestamp::parse(b)) {
        (Some(ha), Some(hb)) => ha.cmp(&hb),
        _ => a.cmp(b),
    }
}

/// Performs deterministic record-level HLC merge.
///
/// Key invariants:
/// - If `categories.secrets == false`, existing remote `secret_*` records are
///   preserved verbatim in `merged_records` (never deleted or overwritten by
///   this device) and never returned in `remote_winners`.
/// - Unknown `kind` or `schema_version > 1` records are preserved verbatim in
///   `merged_records` and returned in `passthrough_records`.
/// - Tombstones older than 90 days (`TOMBSTONE_TTL_MS`) are purged and advance
///   `next_gc_watermark_hlc`.
#[allow(clippy::too_many_arguments)]
pub fn merge_records(
    local_records: &BTreeMap<String, SyncRecordEnvelope>,
    local_passthrough: &BTreeMap<String, SyncRecordEnvelope>,
    remote_doc: Option<&SyncDocument>,
    categories: &E2eeSyncCategories,
    strategy: E2eeMergeStrategy,
    now_ms: u64,
    local_last_hlc: &HlcTimestamp,
    device_id: &str,
    untracked_local_keys: Option<&HashSet<String>>,
) -> (MergeOutcome, HlcTimestamp) {
    let mut merged = BTreeMap::new();
    let mut remote_winners = Vec::new();
    let mut passthrough = BTreeMap::new();
    let mut next_hlc = local_last_hlc.clone();
    let mut clock_drift_warning = false;

    let mut watermark = remote_doc
        .map(|d| d.tombstone_gc_watermark_hlc.clone())
        .unwrap_or_else(|| HlcTimestamp::zero().encode());

    // Start from local passthrough records so older clients preserve unknown kinds.
    for (key, env) in local_passthrough {
        passthrough.insert(key.clone(), env.clone());
        merged.insert(key.clone(), env.clone());
    }

    // Seed with local enabled records.
    for (key, env) in local_records {
        if !record_kinds::enabled_by(&env.kind, categories) {
            continue;
        }
        merged.insert(key.clone(), env.clone());
    }

    // Merge remote records.
    if let Some(remote) = remote_doc {
        for (key, remote_env) in &remote.records {
            if let Some(parsed_remote_hlc) = HlcTimestamp::parse(&remote_env.hlc) {
                match HlcTimestamp::receive(&next_hlc, &parsed_remote_hlc, now_ms, device_id) {
                    Ok(advanced) => next_hlc = advanced,
                    Err(_) => {
                        clock_drift_warning = true;
                    }
                }
            }

            let is_known_v1 =
                record_kinds::is_known(&remote_env.kind) && remote_env.schema_version <= 1;
            if !is_known_v1 {
                // Unknown record kind or newer schema: preserve verbatim via HLC.
                let take_remote = match passthrough.get(key) {
                    None => true,
                    Some(existing) => compare_hlc(&remote_env.hlc, &existing.hlc).is_gt(),
                };
                if take_remote {
                    passthrough.insert(key.clone(), remote_env.clone());
                    merged.insert(key.clone(), remote_env.clone());
                }
                continue;
            }

            // If this category is disabled on this device (especially `secrets == false`),
            // keep the remote record verbatim so we never wipe another device's data,
            // and do not apply it locally.
            if !record_kinds::enabled_by(&remote_env.kind, categories) {
                merged.insert(key.clone(), remote_env.clone());
                continue;
            }

            let local_env = merged.get(key);
            let remote_wins = match (strategy, local_env) {
                (E2eeMergeStrategy::PreferRemote, _) => true,
                (E2eeMergeStrategy::PreferLocal, Some(_)) => false,
                (E2eeMergeStrategy::PreferLocal, None) => false,
                (E2eeMergeStrategy::Merge, None) => true,
                (E2eeMergeStrategy::Merge, Some(local)) => {
                    if untracked_local_keys.is_some_and(|untracked| untracked.contains(key)) {
                        true
                    } else {
                        compare_hlc(&remote_env.hlc, &local.hlc).is_gt()
                    }
                }
            };

            if remote_wins {
                merged.insert(key.clone(), remote_env.clone());
                remote_winners.push((key.clone(), remote_env.clone()));
            }
        }
    }

    // Garbage-collect tombstones older than 90 days.
    let mut keys_to_purge = Vec::new();
    for (key, env) in &merged {
        if env.deleted
            && let Some(deleted_at) = env.deleted_at_ms
            && now_ms.saturating_sub(deleted_at) > TOMBSTONE_TTL_MS
        {
            keys_to_purge.push(key.clone());
            if compare_hlc(&env.hlc, &watermark).is_gt() {
                watermark = env.hlc.clone();
            }
        }
    }
    for key in keys_to_purge {
        merged.remove(&key);
    }

    let needs_push = match remote_doc {
        None => !merged.is_empty(),
        Some(remote) => remote.records != merged || remote.tombstone_gc_watermark_hlc != watermark,
    };

    let outcome = MergeOutcome {
        merged_records: merged,
        remote_winners,
        passthrough_records: passthrough.into_iter().collect(),
        next_gc_watermark_hlc: watermark,
        needs_push,
        clock_drift_warning,
    };
    (outcome, next_hlc)
}

/// Builds a signed `SyncDocument` with top-level `document_mac_b64`.
#[allow(clippy::too_many_arguments)]
pub fn finalize_document(
    dek: &VaultDek,
    vault_id: String,
    tombstone_gc_watermark_hlc: String,
    created_at_ms: Option<u64>,
    updated_at_ms: u64,
    updated_by_device: String,
    source_kind: E2eeDocumentSource,
    key_slots: Vec<super::crypto::KeySlot>,
    records: BTreeMap<String, SyncRecordEnvelope>,
    inline_blobs: BTreeMap<String, super::model::InlineBlob>,
) -> Result<SyncDocument, AppError> {
    let app_version = Some(CURRENT_APP_VERSION.to_owned());
    let created_at_ms = created_at_ms.or(Some(updated_at_ms));
    let meta = DocumentEnvelopeMeta {
        app_version: app_version.as_deref(),
        created_at_ms,
        source_kind: Some(source_kind),
    };
    let document_mac_b64 = compute_document_mac(
        dek,
        SUPPORTED_FORMAT_VERSION,
        &vault_id,
        &tombstone_gc_watermark_hlc,
        &meta,
        &records,
    )
    .map_err(|_| AppError::new(ErrorCode::Internal))?;

    Ok(SyncDocument {
        format: FORMAT_NAME.to_owned(),
        format_version: SUPPORTED_FORMAT_VERSION,
        vault_id,
        app_version,
        created_at_ms,
        source_kind: Some(source_kind),
        tombstone_gc_watermark_hlc,
        updated_at_ms,
        updated_by_device,
        document_mac_b64,
        key_slots,
        records,
        inline_blobs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee_sync::crypto::{KdfParams, encrypt_record, wrap_dek_with_passphrase};

    #[allow(clippy::too_many_arguments)]
    fn make_env(
        dek: &VaultDek,
        vault_id: &str,
        kind: &str,
        id: &str,
        hlc: &str,
        deleted: bool,
        deleted_at_ms: Option<u64>,
        schema_version: u16,
    ) -> (String, SyncRecordEnvelope) {
        let key = format!("{kind}:{id}");
        let (nonce_b64, ciphertext_b64) = encrypt_record(
            dek,
            vault_id,
            &key,
            kind,
            id,
            hlc,
            deleted,
            schema_version,
            if deleted { b"" } else { br#"{"v":1}"# },
        )
        .unwrap();
        (
            key,
            SyncRecordEnvelope {
                kind: kind.to_owned(),
                id: id.to_owned(),
                schema_version,
                hlc: hlc.to_owned(),
                deleted,
                deleted_at_ms,
                nonce_b64,
                ciphertext_b64,
            },
        )
    }

    #[test]
    fn secrets_disabled_preserves_remote_secret_records_without_applying() {
        let dek = VaultDek::generate().unwrap();
        let vault_id = "v-1";
        let slot = wrap_dek_with_passphrase(
            vault_id,
            1,
            "s1",
            "pw",
            &dek,
            KdfParams::generate_fast_for_test().unwrap(),
        )
        .unwrap();
        let (sk, se) = make_env(
            &dek,
            vault_id,
            record_kinds::SECRET_ACCOUNT,
            "acc-1",
            "1700000000100-0000-dev_a",
            false,
            None,
            1,
        );
        let mut remote_records = BTreeMap::new();
        remote_records.insert(sk.clone(), se.clone());
        let remote_doc = finalize_document(
            &dek,
            vault_id.to_owned(),
            HlcTimestamp::zero().encode(),
            Some(1_700_000_000_000),
            1_700_000_000_100,
            "dev_a".to_owned(),
            E2eeDocumentSource::CloudSync,
            vec![slot],
            remote_records,
            BTreeMap::new(),
        )
        .unwrap();

        let categories = E2eeSyncCategories {
            secrets: false,
            ..Default::default()
        };
        let (outcome, _) = merge_records(
            &BTreeMap::new(),
            &BTreeMap::new(),
            Some(&remote_doc),
            &categories,
            E2eeMergeStrategy::Merge,
            1_700_000_000_200,
            &HlcTimestamp::zero(),
            "dev_b",
            None,
        );

        assert!(outcome.remote_winners.is_empty());
        assert_eq!(outcome.merged_records.get(&sk), Some(&se));
        assert!(!outcome.needs_push);
    }

    #[test]
    fn tombstones_expire_after_90_days_and_advance_watermark() {
        let dek = VaultDek::generate().unwrap();
        let vault_id = "v-2";
        let old_ms = 1_700_000_000_000u64;
        let now_ms = old_ms + TOMBSTONE_TTL_MS + 1000;
        let old_hlc = HlcTimestamp::new(old_ms, 0, "dev_a").encode();
        let (k, env) = make_env(
            &dek,
            vault_id,
            record_kinds::MAIL_TAG,
            "tag-1",
            &old_hlc,
            true,
            Some(old_ms),
            1,
        );
        let mut local = BTreeMap::new();
        local.insert(k.clone(), env);

        let (outcome, _) = merge_records(
            &local,
            &BTreeMap::new(),
            None,
            &E2eeSyncCategories::default(),
            E2eeMergeStrategy::Merge,
            now_ms,
            &HlcTimestamp::new(old_ms, 0, "dev_a"),
            "dev_a",
            None,
        );

        assert!(!outcome.merged_records.contains_key(&k));
        assert_eq!(outcome.next_gc_watermark_hlc, old_hlc);
        assert!(is_stale_device(
            Some("1699000000000-0000-dev_c"),
            &outcome.next_gc_watermark_hlc
        ));
    }

    #[test]
    fn unknown_record_kinds_and_newer_schema_are_passed_through_verbatim() {
        let dek = VaultDek::generate().unwrap();
        let vault_id = "v-3";
        let slot = wrap_dek_with_passphrase(
            vault_id,
            1,
            "s1",
            "pw",
            &dek,
            KdfParams::generate_fast_for_test().unwrap(),
        )
        .unwrap();
        let (uk, ue) = make_env(
            &dek,
            vault_id,
            "future_feature_v2",
            "item-9",
            "1700000000500-0000-dev_future",
            false,
            None,
            1,
        );
        let mut remote_records = BTreeMap::new();
        remote_records.insert(uk.clone(), ue.clone());
        let remote_doc = finalize_document(
            &dek,
            vault_id.to_owned(),
            HlcTimestamp::zero().encode(),
            Some(1_700_000_000_000),
            1_700_000_000_500,
            "dev_future".to_owned(),
            E2eeDocumentSource::CloudSync,
            vec![slot],
            remote_records,
            BTreeMap::new(),
        )
        .unwrap();

        let (outcome, _) = merge_records(
            &BTreeMap::new(),
            &BTreeMap::new(),
            Some(&remote_doc),
            &E2eeSyncCategories::default(),
            E2eeMergeStrategy::Merge,
            1_700_000_000_600,
            &HlcTimestamp::zero(),
            "dev_old",
            None,
        );

        assert!(outcome.remote_winners.is_empty());
        assert_eq!(outcome.passthrough_records.len(), 1);
        assert_eq!(outcome.merged_records.get(&uk), Some(&ue));
    }

    #[test]
    fn higher_format_version_fails_closed() {
        let dek = VaultDek::generate().unwrap();
        let doc = SyncDocument {
            format: FORMAT_NAME.to_owned(),
            format_version: SUPPORTED_FORMAT_VERSION + 1,
            vault_id: "v-4".to_owned(),
            app_version: Some("9.9.9".to_owned()),
            created_at_ms: Some(1),
            source_kind: Some(E2eeDocumentSource::CloudSync),
            tombstone_gc_watermark_hlc: HlcTimestamp::zero().encode(),
            updated_at_ms: 1,
            updated_by_device: "dev".to_owned(),
            document_mac_b64: String::new(),
            key_slots: Vec::new(),
            records: BTreeMap::new(),
            inline_blobs: BTreeMap::new(),
        };
        assert_eq!(
            validate_remote_document(&doc, &dek).unwrap_err(),
            MergeError::IncompatibleFormatVersion {
                found: SUPPORTED_FORMAT_VERSION + 1
            }
        );
    }
}
