use std::io::{Cursor, Write};
use std::sync::Arc;

use tempfile::TempDir;
use uuid::Uuid;
use zip::{ZipWriter, write::SimpleFileOptions};

use super::{export_backup_bytes, import_backup_bytes, open_backup_archive, preview_backup_bytes};
use crate::accounts::AccountService;
use crate::accounts::types::{
    AccountConfigInput, AuthenticationInput, ConnectionConfig, CreateAccountRequest,
    MailConnection, PasswordAuthenticationInput, RouteInput, SecretUpdate, TlsMode,
};
use crate::e2ee_sync::crypto::{KdfParams, VaultUnlock, decrypt_record, encrypt_record};
use crate::e2ee_sync::merge::finalize_document;
use crate::e2ee_sync::model::{E2eeDocumentSource, E2eeMergeStrategy, record_kinds::PROFILES_KEY};
use crate::secrets::SecretValue;
use crate::secrets::test_support::MemorySecrets;
use crate::{
    AccountGroup, LayoutSettingsPatch, MailProfile, ProfilesSettingsPatch, SettingsPatch,
    SettingsStore,
};

const EMAIL: &str = "work@example.test";
const PASSPHRASE: &str = "synthetic-backup-test-passphrase";

fn create_mailbox(service: &mut AccountService) -> Uuid {
    let endpoint = |host: &str, port| ConnectionConfig {
        host: host.into(),
        port,
        tls: TlsMode::Implicit,
        username: EMAIL.into(),
        trusted_certificate: None,
    };
    let account = service
        .create(CreateAccountRequest {
            request_id: Uuid::new_v4().to_string(),
            config: AccountConfigInput {
                display_name: "Work mailbox".into(),
                color: None,
                sender_name: None,
                use_provider_icon: true,
                sync_window: None,
                sync_interval: None,
                offline_window: None,
                email_address: EMAIL.into(),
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
        })
        .unwrap();
    Uuid::parse_str(&account.id).unwrap()
}

fn archive_with_dangling_selection(bytes: &[u8]) -> Vec<u8> {
    // Normal settings saves repair a dangling selection before export. Make an
    // authenticated archive with the older or invalid data a restore might see.
    let (mut doc, dek, blobs) =
        open_backup_archive(bytes, VaultUnlock::Passphrase(PASSPHRASE)).unwrap();
    assert!(blobs.is_empty());
    let record = doc.records.get_mut(PROFILES_KEY).unwrap();
    let plain = decrypt_record(
        &dek,
        &doc.vault_id,
        PROFILES_KEY,
        &record.kind,
        &record.id,
        &record.hlc,
        record.deleted,
        record.schema_version,
        &record.nonce_b64,
        &record.ciphertext_b64,
    )
    .unwrap();
    let mut payload: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    assert!(payload["activeProfileId"].is_string());
    payload["activeProfileId"] = serde_json::json!(Uuid::new_v4());
    (record.nonce_b64, record.ciphertext_b64) = encrypt_record(
        &dek,
        &doc.vault_id,
        PROFILES_KEY,
        &record.kind,
        &record.id,
        &record.hlc,
        record.deleted,
        record.schema_version,
        &serde_json::to_vec(&payload).unwrap(),
    )
    .unwrap();
    let doc = finalize_document(
        &dek,
        doc.vault_id,
        doc.tombstone_gc_watermark_hlc,
        doc.created_at_ms,
        doc.updated_at_ms,
        doc.updated_by_device,
        doc.source_kind.unwrap(),
        doc.key_slots,
        doc.records,
        doc.inline_blobs,
    )
    .unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("sync.json", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&serde_json::to_vec(&doc).unwrap()).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn encrypted_backup_restores_profiles_with_local_mailbox_ids_and_saved_selection() {
    let src_dir = TempDir::new().unwrap();
    let src_secrets = Arc::new(MemorySecrets::default());
    let mut src = AccountService::open(src_dir.path(), src_secrets.clone()).unwrap();
    let src_settings = SettingsStore::open(src_dir.path()).unwrap();
    let src_mailbox = create_mailbox(&mut src);

    let dst_dir = TempDir::new().unwrap();
    let dst_secrets = Arc::new(MemorySecrets::default());
    let mut dst = AccountService::open(dst_dir.path(), dst_secrets.clone()).unwrap();
    let dst_settings = SettingsStore::open(dst_dir.path()).unwrap();
    let dst_mailbox = create_mailbox(&mut dst);
    assert_ne!(src_mailbox, dst_mailbox);

    let profile = MailProfile {
        id: Uuid::new_v4(),
        name: "Private profile name".into(),
        color: "#2563eb".into(),
        account_ids: vec![src_mailbox, Uuid::new_v4()],
        default_sender_account_id: Some(src_mailbox),
    };
    let slots = vec![None, Some(profile.id), None];

    src_settings
        .patch(SettingsPatch {
            profiles: Some(ProfilesSettingsPatch {
                profiles: Some(vec![profile.clone()]),
                active_profile_id: Some(Some(profile.id)),
                shortcut_slots: Some(slots.clone()),
            }),
            ..Default::default()
        })
        .unwrap();
    let bytes = export_backup_bytes(
        &src,
        &src_settings,
        &*src_secrets,
        PASSPHRASE,
        false,
        E2eeDocumentSource::ManualBackup,
        Some(KdfParams::generate_fast_for_test().unwrap()),
    )
    .unwrap();
    let dangling_archive = archive_with_dangling_selection(&bytes);
    assert!(!dst_settings.get().unwrap().stored);
    for (bytes, strategy, active_profile_id) in [
        (&bytes, E2eeMergeStrategy::PreferLocal, Some(profile.id)),
        (&dangling_archive, E2eeMergeStrategy::Merge, None),
    ] {
        assert!(
            !bytes
                .windows(profile.name.len())
                .any(|part| part == profile.name.as_bytes())
        );
        let preview =
            preview_backup_bytes(&dst, bytes, VaultUnlock::Passphrase(PASSPHRASE)).unwrap();
        assert_eq!(preview.remote_account_count, 1);
        assert!(preview.has_remote_preferences);
        assert_eq!(preview.duplicate_account_emails, [EMAIL]);

        import_backup_bytes(
            &mut dst,
            &dst_settings,
            &*dst_secrets,
            dst_dir.path(),
            bytes,
            VaultUnlock::Passphrase(PASSPHRASE),
            PASSPHRASE,
            strategy,
        )
        .unwrap();

        assert_eq!(dst.list().unwrap().len(), 1);
        let restored = dst_settings.get().unwrap().settings.profiles;
        assert_eq!(restored.active_profile_id, active_profile_id);
        assert_eq!(restored.shortcut_slots, slots);
        assert_eq!(
            restored.profiles,
            vec![MailProfile {
                account_ids: vec![dst_mailbox],
                default_sender_account_id: Some(dst_mailbox),
                ..profile.clone()
            }]
        );
    }
}

#[test]
fn encrypted_backup_restores_account_groups_and_tree_order_with_local_mailbox_ids() {
    let src_dir = TempDir::new().unwrap();
    let src_secrets = Arc::new(MemorySecrets::default());
    let mut src = AccountService::open(src_dir.path(), src_secrets.clone()).unwrap();
    let src_settings = SettingsStore::open(src_dir.path()).unwrap();
    let src_mailbox = create_mailbox(&mut src);

    let dst_dir = TempDir::new().unwrap();
    let dst_secrets = Arc::new(MemorySecrets::default());
    let mut dst = AccountService::open(dst_dir.path(), dst_secrets.clone()).unwrap();
    let dst_settings = SettingsStore::open(dst_dir.path()).unwrap();
    let dst_mailbox = create_mailbox(&mut dst);
    assert_ne!(src_mailbox, dst_mailbox);

    let group_id = Uuid::new_v4();
    let group = AccountGroup {
        id: group_id,
        name: "Work Cluster".into(),
        color: Some("#2563eb".into()),
        account_ids: vec![src_mailbox, Uuid::new_v4()],
    };
    src_settings
        .patch(SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                account_groups: Some(vec![group.clone()]),
                account_tree_order: Some(vec![format!("group:{group_id}")]),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();

    let bytes = export_backup_bytes(
        &src,
        &src_settings,
        &*src_secrets,
        PASSPHRASE,
        false,
        E2eeDocumentSource::ManualBackup,
        Some(KdfParams::generate_fast_for_test().unwrap()),
    )
    .unwrap();
    assert!(
        !bytes
            .windows(group.name.len())
            .any(|part| part == group.name.as_bytes())
    );

    import_backup_bytes(
        &mut dst,
        &dst_settings,
        &*dst_secrets,
        dst_dir.path(),
        &bytes,
        VaultUnlock::Passphrase(PASSPHRASE),
        PASSPHRASE,
        E2eeMergeStrategy::Merge,
    )
    .unwrap();

    let restored = dst_settings.get().unwrap().settings.layout;
    assert_eq!(
        restored.account_groups,
        vec![AccountGroup {
            account_ids: vec![dst_mailbox],
            ..group
        }]
    );
    assert_eq!(
        restored.account_tree_order,
        vec![format!("group:{group_id}")]
    );
}
