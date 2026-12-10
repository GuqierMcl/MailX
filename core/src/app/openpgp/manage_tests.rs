use pgp::types::Password;

use super::tests::fixture;
use crate::ErrorCode;
use crate::net::test_support::{MockReply, mock_http};
use crate::openpgp::{
    ExportOpenPgpSecretKeyRequest, GenerateOpenPgpKeyRequest, LookupOpenPgpKeyRequest,
    OpenPgpKeyAlgorithm, OpenPgpKeyStatus, OpenPgpLookupResult, OpenPgpLookupSource,
    OpenPgpRevocationReason, RevokeOpenPgpKeyRequest, SetOpenPgpExpiryRequest, manage,
};
use crate::secrets::{SecretStore, SecretValue};

fn generate_request(expires_in_days: Option<u32>) -> GenerateOpenPgpKeyRequest {
    GenerateOpenPgpKeyRequest {
        address: "Lin@Example.com".into(),
        name: "Lin Wei".into(),
        algorithm: OpenPgpKeyAlgorithm::Curve25519,
        expires_in_days,
    }
}

#[test]
fn a_generated_key_is_stored_protected_and_becomes_the_personal_key() {
    let fx = fixture();
    let result = fx
        .core
        .openpgp_generate_key(generate_request(Some(1095)))
        .unwrap();
    let key = result
        .state
        .keys
        .iter()
        .find(|key| key.fingerprint == result.fingerprint)
        .unwrap();
    assert!(key.has_secret && key.can_sign && key.can_encrypt);
    assert_eq!(key.user_ids[0].value, "Lin Wei <lin@example.com>");
    assert!(key.expires_at.is_some());
    assert_eq!(result.state.sender_keys.len(), 1);
    assert_eq!(result.state.sender_keys[0].address, "lin@example.com");
    assert_eq!(result.state.sender_keys[0].fingerprint, result.fingerprint);
    // Stored under a random passphrase kept in the secret store.
    let (secret, secret_ref) = fx
        .core
        .with_accounts_for_test(|service| service.openpgp_secret_for_test(&result.fingerprint))
        .unwrap();
    let secret = crate::openpgp::secret_from_bytes(&secret).unwrap();
    assert!(crate::openpgp::secret_is_locked(&secret));
    assert!(fx.secrets.get(&secret_ref).unwrap().is_some());

    // A second key does not replace the chosen personal key.
    let second = fx
        .core
        .openpgp_generate_key(generate_request(None))
        .unwrap();
    assert_eq!(second.state.sender_keys[0].fingerprint, result.fingerprint);
}

#[test]
fn keys_are_only_generated_for_own_addresses_with_sane_names() {
    let fx = fixture();
    let mut request = generate_request(None);
    request.address = "someone@else.example".into();
    assert_eq!(
        fx.core.openpgp_generate_key(request).unwrap_err().code,
        ErrorCode::Validation
    );
    let mut request = generate_request(None);
    request.name = "Evil <x@y>".into();
    assert_eq!(
        fx.core.openpgp_generate_key(request).unwrap_err().code,
        ErrorCode::Validation
    );
    assert_eq!(
        fx.core
            .openpgp_generate_key(generate_request(Some(0)))
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
}

#[test]
fn expiry_moves_and_the_key_still_unlocks() {
    let fx = fixture();
    let generated = fx
        .core
        .openpgp_generate_key(generate_request(Some(30)))
        .unwrap();
    let before = generated.state.keys[0].expires_at.clone().unwrap();
    let state = fx
        .core
        .openpgp_set_expiry(SetOpenPgpExpiryRequest {
            fingerprint: generated.fingerprint.clone(),
            expires_in_days: Some(730),
        })
        .unwrap();
    let after = state.keys[0].expires_at.clone().unwrap();
    assert!(after > before, "{after} > {before}");
    let state = fx
        .core
        .openpgp_set_expiry(SetOpenPgpExpiryRequest {
            fingerprint: generated.fingerprint.clone(),
            expires_in_days: None,
        })
        .unwrap();
    assert!(state.keys[0].expires_at.is_none());
    let (secret, secret_ref) = fx
        .core
        .with_accounts_for_test(|service| service.openpgp_secret_for_test(&generated.fingerprint))
        .unwrap();
    let protection = fx.secrets.get(&secret_ref).unwrap().unwrap();
    let mut secret = crate::openpgp::secret_from_bytes(&secret).unwrap();
    secret
        .primary_key
        .remove_password(&Password::from(protection.expose_secret()))
        .unwrap();
}

#[test]
fn revoking_needs_confirmation_and_stops_the_key_being_personal() {
    let fx = fixture();
    let generated = fx
        .core
        .openpgp_generate_key(generate_request(None))
        .unwrap();
    let request = |confirm| RevokeOpenPgpKeyRequest {
        fingerprint: generated.fingerprint.clone(),
        reason: OpenPgpRevocationReason::Retired,
        confirm,
    };
    assert_eq!(
        fx.core.openpgp_revoke_key(request(false)).unwrap_err().code,
        ErrorCode::ConfirmationRequired
    );
    let state = fx.core.openpgp_revoke_key(request(true)).unwrap();
    assert_eq!(state.keys[0].status, OpenPgpKeyStatus::Revoked);
    assert!(state.sender_keys.is_empty());
    // The shared public key tells correspondents.
    let shared = fx
        .core
        .openpgp_export_public_key(&generated.fingerprint)
        .unwrap();
    let (keys, _) = crate::openpgp::parse_keys(shared.as_bytes()).unwrap();
    assert_eq!(
        crate::openpgp::summarize(&keys[0].public, false, None, chrono::Utc::now().timestamp())
            .status,
        OpenPgpKeyStatus::Revoked
    );
    // A revoked key's expiry cannot be moved.
    assert_eq!(
        fx.core
            .openpgp_set_expiry(SetOpenPgpExpiryRequest {
                fingerprint: generated.fingerprint.clone(),
                expires_in_days: None,
            })
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
}

#[test]
fn a_backup_uses_the_chosen_passphrase_and_public_keys_have_none() {
    let fx = fixture();
    let generated = fx
        .core
        .openpgp_generate_key(generate_request(None))
        .unwrap();
    let phrase = || SecretValue::new("a long backup phrase".into());
    let file = fx
        .core
        .openpgp_export_secret_key(ExportOpenPgpSecretKeyRequest {
            fingerprint: generated.fingerprint.clone(),
            passphrase: phrase(),
        })
        .unwrap();
    assert!(file.info.file_name.ends_with("-secret-key.asc"));
    let (keys, _) = crate::openpgp::parse_keys(&file.bytes).unwrap();
    let secret = keys[0].secret.clone().unwrap();
    crate::openpgp::reprotect(
        secret,
        Some(&phrase()),
        &crate::openpgp::new_protection_passphrase(),
    )
    .unwrap();

    // Importing only a public key gives nothing to back up.
    let other = manage::generate(
        "other@example.com",
        OpenPgpKeyAlgorithm::Curve25519,
        None,
        chrono::Utc::now().timestamp(),
    )
    .unwrap();
    let fingerprint = crate::openpgp::fingerprint_hex(&other.to_public_key());
    super::tests::import_public(&fx.core, &other);
    assert_eq!(
        fx.core
            .openpgp_export_secret_key(ExportOpenPgpSecretKeyRequest {
                fingerprint,
                passphrase: phrase(),
            })
            .err()
            .unwrap()
            .code,
        ErrorCode::Validation
    );
}

#[test]
fn lookup_finds_a_key_and_previews_it_without_storing() {
    let fx = fixture();
    let wanted = manage::generate(
        "Found <found@example.invalid>",
        OpenPgpKeyAlgorithm::Curve25519,
        None,
        chrono::Utc::now().timestamp(),
    )
    .unwrap();
    let body = crate::openpgp::tests::armored_public(&wanted);
    let server = fx._runtime.block_on(mock_http(move |_| MockReply {
        status: 200,
        headers: Vec::new(),
        body: body.clone().into_bytes(),
    }));
    let account_id = fx.core.openpgp_test_account_id();
    let request = |account_id: String| LookupOpenPgpKeyRequest {
        account_id,
        address: "found@example.invalid".into(),
    };
    let result = fx
        ._runtime
        .block_on(
            fx.core
                .openpgp_lookup_key_at(request(account_id), &server.url()),
        )
        .unwrap();
    let OpenPgpLookupResult::Found {
        source, preview, ..
    } = result
    else {
        panic!("expected a key");
    };
    assert_eq!(source, OpenPgpLookupSource::KeysOpenpgpOrg);
    assert_eq!(preview.candidates.len(), 1);
    assert!(fx.core.openpgp_state().unwrap().keys.is_empty());

    let error = fx
        ._runtime
        .block_on(
            fx.core
                .openpgp_lookup_key_at(request(uuid::Uuid::new_v4().to_string()), &server.url()),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
}
