use std::sync::Arc;

use pgp::types::{KeyDetails, Password};
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use super::*;
use crate::accounts::sync_plan::tests::config;
use crate::openpgp::tests::{armored_public, armored_secret, generate, lock};
use crate::openpgp::{OpenPgpImportChange, OpenPgpKeyStatus};
use crate::secrets::test_support::MemorySecrets;
use crate::secrets::{SecretStore, SecretValue};
use crate::{CreateAccountRequest, ErrorCode};

pub(super) struct Fixture {
    _directory: TempDir,
    pub(super) _runtime: tokio::runtime::Runtime,
    pub(super) core: MailxCore,
    pub(super) secrets: Arc<MemorySecrets>,
}

/// A core with one account, `lin@example.com`, whose server is unreachable.
pub(super) fn fixture() -> Fixture {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let directory = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let core = MailxCore::open(
        directory.path(),
        secrets.clone(),
        runtime.handle().clone(),
        Arc::new(|_: &crate::events::CoreEvent| {}),
    )
    .unwrap();
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut value = config(json!({"kind":"direct"}));
    value["imap"]["host"] = json!("127.0.0.1");
    value["imap"]["port"] = json!(closed);
    let request: CreateAccountRequest =
        serde_json::from_value(json!({"requestId": Uuid::new_v4().to_string(), "config": value}))
            .unwrap();
    core.create_account(request).unwrap();
    Fixture {
        _directory: directory,
        _runtime: runtime,
        core,
        secrets,
    }
}

fn armored(text: String) -> OpenPgpKeySource {
    OpenPgpKeySource::Armored { text }
}

fn import(
    core: &MailxCore,
    text: String,
    fingerprints: &[&str],
    passphrase: Option<&str>,
) -> Result<OpenPgpImportResult, AppError> {
    core.openpgp_import(ImportOpenPgpKeysRequest {
        source: armored(text),
        fingerprints: fingerprints
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        passphrase: passphrase.map(|value| SecretValue::new(value.to_owned())),
    })
}

fn fingerprint_of(key: &pgp::composed::SignedSecretKey) -> String {
    format!("{:X}", key.fingerprint())
}

#[test]
fn previewing_stores_nothing_and_reports_what_is_known() {
    let fx = fixture();
    let alice = generate(&["Alice <alice@example.com>"]);
    let fingerprint = fingerprint_of(&alice);

    let preview = fx
        .core
        .openpgp_preview_import(armored(armored_secret(&lock(alice.clone(), "pw"))))
        .unwrap();
    assert_eq!(preview.skipped, 0);
    assert_eq!(preview.candidates.len(), 1);
    let candidate = &preview.candidates[0];
    assert_eq!(candidate.key.fingerprint, fingerprint);
    assert!(candidate.key.has_secret && candidate.secret_locked);
    assert_eq!(candidate.existing, OpenPgpExisting::None);
    assert!(fx.core.openpgp_state().unwrap().keys.is_empty());

    import(&fx.core, armored_public(&alice), &[&fingerprint], None).unwrap();
    let preview = fx
        .core
        .openpgp_preview_import(armored(armored_secret(&alice)))
        .unwrap();
    assert_eq!(preview.candidates[0].existing, OpenPgpExisting::Public);
    assert!(!preview.candidates[0].secret_locked);
}

#[test]
fn imports_public_keys_and_exports_them_again() {
    let fx = fixture();
    let alice = generate(&["Alice <alice@example.com>"]);
    let fingerprint = fingerprint_of(&alice);

    let result = import(
        &fx.core,
        armored_public(&alice),
        &[&fingerprint.to_lowercase()],
        None,
    )
    .unwrap();
    assert_eq!(result.outcomes.len(), 1);
    assert_eq!(result.outcomes[0].change, OpenPgpImportChange::Added);
    assert!(!result.outcomes[0].secret_added);
    assert_eq!(result.state.keys.len(), 1);
    let key = &result.state.keys[0];
    assert_eq!(key.fingerprint, fingerprint);
    assert!(!key.has_secret && key.imported_at.is_some());
    assert_eq!(
        result.state.own_addresses,
        vec!["lin@example.com".to_owned()]
    );

    let again = import(&fx.core, armored_public(&alice), &[&fingerprint], None).unwrap();
    assert_eq!(again.outcomes[0].change, OpenPgpImportChange::Unchanged);

    let exported = fx.core.openpgp_export_public_key(&fingerprint).unwrap();
    assert!(exported.starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----"));
    let preview = fx.core.openpgp_preview_import(armored(exported)).unwrap();
    assert_eq!(preview.candidates[0].key.fingerprint, fingerprint);
    assert!(!preview.candidates[0].key.has_secret);
}

#[test]
fn only_chosen_keys_are_imported() {
    let fx = fixture();
    let alice = generate(&["alice@example.com"]);
    let bob = generate(&["bob@example.com"]);
    let text = format!("{}{}", armored_public(&alice), armored_public(&bob));

    let result = import(&fx.core, text.clone(), &[&fingerprint_of(&bob)], None).unwrap();
    assert_eq!(result.state.keys.len(), 1);
    assert_eq!(result.state.keys[0].fingerprint, fingerprint_of(&bob));

    // A fingerprint that is not in the data, or none at all, is refused.
    let missing = generate(&["carol@example.com"]);
    for chosen in [vec![fingerprint_of(&missing)], Vec::new()] {
        let error = fx
            .core
            .openpgp_import(ImportOpenPgpKeysRequest {
                source: armored(text.clone()),
                fingerprints: chosen,
                passphrase: None,
            })
            .unwrap_err();
        assert_eq!(error.field.as_deref(), Some("fingerprints"));
    }
}

#[test]
fn a_wrong_passphrase_imports_nothing() {
    let fx = fixture();
    let alice = generate(&["alice@example.com"]);
    let bob = lock(generate(&["bob@example.com"]), "bob's passphrase");
    let text = format!("{}{}", armored_public(&alice), armored_secret(&bob));
    let both = [fingerprint_of(&alice), fingerprint_of(&bob)];
    let both: Vec<&str> = both.iter().map(String::as_str).collect();

    let error = import(&fx.core, text.clone(), &both, None).unwrap_err();
    assert_eq!(error.code, ErrorCode::OpenPgpPassphraseRequired);
    let error = import(&fx.core, text.clone(), &both, Some("guess")).unwrap_err();
    assert_eq!(error.code, ErrorCode::OpenPgpWrongPassphrase);
    assert!(fx.core.openpgp_state().unwrap().keys.is_empty());

    let result = import(&fx.core, text, &both, Some("bob's passphrase")).unwrap();
    assert_eq!(result.state.keys.len(), 2);
    // Keys with a secret key sort first.
    assert_eq!(result.state.keys[0].fingerprint, fingerprint_of(&bob));
    assert!(result.state.keys[0].has_secret);
}

#[test]
fn secret_keys_are_kept_under_a_passphrase_in_the_secret_store() {
    let fx = fixture();
    let alice = lock(generate(&["alice@example.com"]), "user passphrase");
    let fingerprint = fingerprint_of(&alice);
    let result = import(
        &fx.core,
        armored_secret(&alice),
        &[&fingerprint],
        Some("user passphrase"),
    )
    .unwrap();
    assert!(result.outcomes[0].secret_added);

    let (bytes, secret_ref) = fx
        .core
        .with_accounts_for_test(|service| service.openpgp_secret_for_test(&fingerprint))
        .unwrap();
    assert!(secret_ref.starts_with("mailx/openpgp/"));
    let protection = fx.secrets.get(&secret_ref).unwrap().unwrap();
    let stored = crate::openpgp::secret_from_bytes(&bytes).unwrap();
    assert!(crate::openpgp::secret_is_locked(&stored));
    let unlock = |passphrase: &str| {
        matches!(
            stored
                .primary_key
                .unlock(&Password::from(passphrase), |_, _| Ok(())),
            Ok(Ok(()))
        )
    };
    assert!(unlock(protection.expose_secret()));
    assert!(!unlock("user passphrase"));

    // Importing the same secret key again keeps the stored one and its entry.
    let again = import(
        &fx.core,
        armored_secret(&alice),
        &[&fingerprint],
        Some("user passphrase"),
    )
    .unwrap();
    assert_eq!(again.outcomes[0].change, OpenPgpImportChange::Unchanged);
    assert!(!again.outcomes[0].secret_added);
    let (_, same_ref) = fx
        .core
        .with_accounts_for_test(|service| service.openpgp_secret_for_test(&fingerprint))
        .unwrap();
    assert_eq!(same_ref, secret_ref);
}

#[test]
fn a_secret_key_imported_after_its_public_key_updates_it() {
    let fx = fixture();
    let alice = generate(&["alice@example.com"]);
    let fingerprint = fingerprint_of(&alice);
    import(&fx.core, armored_public(&alice), &[&fingerprint], None).unwrap();
    let result = import(&fx.core, armored_secret(&alice), &[&fingerprint], None).unwrap();
    assert_eq!(result.outcomes[0].change, OpenPgpImportChange::Updated);
    assert!(result.outcomes[0].secret_added);
    assert!(result.state.keys[0].has_secret);
}

#[test]
fn personal_keys_need_an_own_address_and_a_secret_key() {
    let fx = fixture();
    let alice = generate(&["Lin <lin@example.com>"]);
    let bob = generate(&["bob@example.com"]);
    let text = format!("{}{}", armored_secret(&alice), armored_public(&bob));
    let chosen = [fingerprint_of(&alice), fingerprint_of(&bob)];
    import(
        &fx.core,
        text,
        &chosen.iter().map(String::as_str).collect::<Vec<_>>(),
        None,
    )
    .unwrap();

    let set = |address: &str, fingerprint: Option<&str>| {
        fx.core.openpgp_set_sender_key(SetOpenPgpSenderKeyRequest {
            address: address.to_owned(),
            fingerprint: fingerprint.map(str::to_owned),
        })
    };
    let not_own = set("someone@else.example", Some(&chosen[0])).unwrap_err();
    assert_eq!(not_own.field.as_deref(), Some("address"));
    let public_only = set("lin@example.com", Some(&chosen[1])).unwrap_err();
    assert_eq!(public_only.field.as_deref(), Some("fingerprint"));
    let unknown = set("lin@example.com", Some(&"A".repeat(40))).unwrap_err();
    assert_eq!(unknown.code, ErrorCode::NotFound);

    let state = set(" LIN@example.com ", Some(&chosen[0])).unwrap();
    assert_eq!(state.sender_keys.len(), 1);
    assert_eq!(state.sender_keys[0].address, "lin@example.com");
    assert_eq!(state.sender_keys[0].fingerprint, chosen[0]);
    assert_eq!(state.keys[0].status, OpenPgpKeyStatus::Valid);

    let cleared = set("lin@example.com", None).unwrap();
    assert!(cleared.sender_keys.is_empty());
}

#[test]
fn deleting_a_secret_key_needs_confirmation_and_removes_its_passphrase() {
    let fx = fixture();
    let alice = generate(&["lin@example.com"]);
    let fingerprint = fingerprint_of(&alice);
    import(&fx.core, armored_secret(&alice), &[&fingerprint], None).unwrap();
    fx.core
        .openpgp_set_sender_key(SetOpenPgpSenderKeyRequest {
            address: "lin@example.com".into(),
            fingerprint: Some(fingerprint.clone()),
        })
        .unwrap();
    let (_, secret_ref) = fx
        .core
        .with_accounts_for_test(|service| service.openpgp_secret_for_test(&fingerprint))
        .unwrap();

    let delete = |confirm_secret| {
        fx.core.openpgp_delete_key(DeleteOpenPgpKeyRequest {
            fingerprint: fingerprint.clone(),
            confirm_secret,
        })
    };
    assert_eq!(
        delete(false).unwrap_err().code,
        ErrorCode::ConfirmationRequired
    );
    assert_eq!(fx.core.openpgp_state().unwrap().keys.len(), 1);

    let state = delete(true).unwrap();
    assert!(state.keys.is_empty());
    assert!(state.sender_keys.is_empty());
    assert!(fx.secrets.get(&secret_ref).unwrap().is_none());
    assert_eq!(delete(true).unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn public_keys_delete_without_confirmation() {
    let fx = fixture();
    let bob = generate(&["bob@example.com"]);
    let fingerprint = fingerprint_of(&bob);
    import(&fx.core, armored_public(&bob), &[&fingerprint], None).unwrap();
    let state = fx
        .core
        .openpgp_delete_key(DeleteOpenPgpKeyRequest {
            fingerprint,
            confirm_secret: false,
        })
        .unwrap();
    assert!(state.keys.is_empty());
}

/// Imports the public half of `key`.
pub(super) fn import_public(core: &MailxCore, key: &pgp::composed::SignedSecretKey) {
    import(core, armored_public(key), &[&fingerprint_of(key)], None).unwrap();
}

impl MailxCore {
    /// The id of the only account in the test fixture.
    pub(super) fn openpgp_test_account_id(&self) -> String {
        self.with_accounts_for_test(|service| service.list().unwrap()[0].id.clone())
    }
}
