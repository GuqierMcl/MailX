//! A `.mailxbak` archive opens with its passphrase or with the recovery phrase of
//! the same vault key, so a forgotten passphrase never strands an offline backup.

use std::sync::Arc;

use tempfile::TempDir;
use uuid::Uuid;

use super::{export_backup_bytes, import_backup_bytes, open_backup_archive, preview_backup_bytes};
use crate::accounts::AccountService;
use crate::accounts::types::{
    AccountConfigInput, AuthenticationInput, ConnectionConfig, CreateAccountRequest,
    MailConnection, PasswordAuthenticationInput, RouteInput, SecretUpdate, TlsMode,
};
use crate::e2ee_sync::crypto::{KdfParams, VaultDek, VaultUnlock, encode_recovery_key};
use crate::e2ee_sync::model::{E2eeDocumentSource, E2eeMergeStrategy};
use crate::secrets::SecretValue;
use crate::secrets::test_support::MemorySecrets;
use crate::settings::SettingsStore;

const PASSPHRASE: &str = "offline-backup-passphrase";

fn mailbox_request(email: &str) -> CreateAccountRequest {
    let endpoint = |host: &str, port| ConnectionConfig {
        host: host.into(),
        port,
        tls: TlsMode::Implicit,
        username: email.into(),
        trusted_certificate: None,
    };
    CreateAccountRequest {
        request_id: Uuid::new_v4().to_string(),
        config: AccountConfigInput {
            display_name: "Backup mailbox".into(),
            color: None,
            sender_name: None,
            use_provider_icon: true,
            sync_window: None,
            sync_interval: None,
            offline_window: None,
            email_address: email.into(),
            provider_id: None,
            connection: MailConnection::ImapSmtp {
                imap: endpoint("imap.example.test", 993),
                smtp: endpoint("smtp.example.test", 465),
            },
            authentication: AuthenticationInput::Password {
                credentials: PasswordAuthenticationInput::Shared {
                    password: SecretUpdate::Replace {
                        value: SecretValue::new("fixture-password".into()),
                    },
                },
            },
            route: RouteInput::Direct,
        },
    }
}

/// Exports one archive and returns it with the recovery phrase of its vault key.
fn archive_with_recovery_phrase() -> (Vec<u8>, String) {
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();
    let settings = SettingsStore::open(dir.path()).unwrap();
    service
        .create(mailbox_request("work@example.test"))
        .unwrap();

    let bytes = export_backup_bytes(
        &service,
        &settings,
        &*secrets,
        PASSPHRASE,
        false,
        E2eeDocumentSource::ManualBackup,
        Some(KdfParams::generate_fast_for_test().unwrap()),
    )
    .unwrap();
    // The phrase is the archive's own key in readable form, derived the same way
    // the app derives it: unlock once with the passphrase, then encode.
    let (_, dek, _) = open_backup_archive(&bytes, VaultUnlock::Passphrase(PASSPHRASE)).unwrap();
    (bytes, encode_recovery_key(&dek))
}

fn fresh_reader() -> (TempDir, AccountService, SettingsStore, Arc<MemorySecrets>) {
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let service = AccountService::open(dir.path(), secrets.clone()).unwrap();
    let settings = SettingsStore::open(dir.path()).unwrap();
    (dir, service, settings, secrets)
}

#[test]
fn recovery_phrase_previews_and_imports_a_backup_without_its_passphrase() {
    let (bytes, phrase) = archive_with_recovery_phrase();
    assert_eq!(phrase.split_whitespace().count(), 24);

    let (_dir, mut service, settings, secrets) = fresh_reader();
    let preview =
        preview_backup_bytes(&service, &bytes, VaultUnlock::RecoveryKey(&phrase)).unwrap();
    assert_eq!(preview.remote_account_count, 1);

    let (outcome, _, _, _) = import_backup_bytes(
        &mut service,
        &settings,
        &*secrets,
        _dir.path(),
        &bytes,
        VaultUnlock::RecoveryKey(&phrase),
        &phrase,
        E2eeMergeStrategy::Merge,
    )
    .unwrap();
    assert!(outcome.applied_records >= 1);
    assert_eq!(service.list().unwrap().len(), 1);
}

#[test]
fn recovery_phrase_is_tolerated_in_any_case_or_spacing() {
    let (bytes, phrase) = archive_with_recovery_phrase();
    let messy = format!("  {}\n", phrase.to_uppercase().replace(' ', "   "));
    let (_dir, service, _, _) = fresh_reader();
    let preview = preview_backup_bytes(&service, &bytes, VaultUnlock::RecoveryKey(&messy)).unwrap();
    assert_eq!(preview.remote_account_count, 1);
}

#[test]
fn a_phrase_from_another_vault_is_rejected_rather_than_unlocking_nothing() {
    let (bytes, _) = archive_with_recovery_phrase();
    let foreign = encode_recovery_key(&VaultDek::generate().unwrap());
    let (_dir, service, _, _) = fresh_reader();

    let err =
        preview_backup_bytes(&service, &bytes, VaultUnlock::RecoveryKey(&foreign)).unwrap_err();
    assert_eq!(err.code, crate::error::ErrorCode::SyncRecoveryKeyInvalid);
}

#[test]
fn a_phrase_pasted_into_the_passphrase_field_still_opens_the_archive() {
    let (bytes, phrase) = archive_with_recovery_phrase();
    // Users paste the words they saved into whichever field the dialog shows
    // first; spacing and case must not matter there either.
    let messy = format!("  {}\n", phrase.to_uppercase().replace(' ', "  "));
    let (_dir, service, _, _) = fresh_reader();
    let preview = preview_backup_bytes(&service, &bytes, VaultUnlock::Passphrase(&messy)).unwrap();
    assert_eq!(preview.remote_account_count, 1);
}

#[test]
fn the_snapshot_written_during_a_recovery_key_import_reopens_with_the_same_words() {
    let (bytes, phrase) = archive_with_recovery_phrase();
    let (dir, mut service, settings, secrets) = fresh_reader();
    import_backup_bytes(
        &mut service,
        &settings,
        &*secrets,
        dir.path(),
        &bytes,
        VaultUnlock::RecoveryKey(&phrase),
        &phrase,
        E2eeMergeStrategy::Merge,
    )
    .unwrap();

    let snapshots: Vec<_> = std::fs::read_dir(dir.path().join("sync-backups"))
        .unwrap()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("before-merge-"))
        })
        .collect();
    assert_eq!(snapshots.len(), 1, "a pre-restore snapshot must be written");

    let snapshot = std::fs::read(&snapshots[0]).unwrap();
    let messy = format!("  {}\n", phrase.to_uppercase().replace(' ', "\t"));
    let preview =
        preview_backup_bytes(&service, &snapshot, VaultUnlock::Passphrase(&messy)).unwrap();
    assert_eq!(
        preview.source_kind,
        Some(crate::e2ee_sync::model::E2eeDocumentSource::SafetySnapshot)
    );
}

#[test]
fn a_malformed_phrase_names_the_recovery_key_not_the_passphrase() {
    let (bytes, _) = archive_with_recovery_phrase();
    let (_dir, service, _, _) = fresh_reader();

    for bad in ["", "abandon ability", "not a phrase at all"] {
        let err =
            preview_backup_bytes(&service, &bytes, VaultUnlock::RecoveryKey(bad)).unwrap_err();
        assert_eq!(
            err.code,
            crate::error::ErrorCode::SyncRecoveryKeyInvalid,
            "{bad:?}"
        );
    }
}
