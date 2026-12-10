use base64::Engine as _;
use pgp::composed::{
    ArmorOptions, EncryptionCaps, KeyType, SecretKeyParamsBuilder, SignedPublicKey,
    SignedSecretKey, SubkeyParamsBuilder,
};
use pgp::crypto::ecc_curve::ECCCurve;
use pgp::ser::Serialize as _;
use pgp::types::{KeyDetails, Password};

use super::*;

/// An Ed25519 certify/sign primary with a Curve25519 encryption subkey.
pub(crate) fn generate(user_ids: &[&str]) -> SignedSecretKey {
    let mut encryption = SubkeyParamsBuilder::default();
    encryption
        .key_type(KeyType::ECDH(ECCCurve::Curve25519Legacy))
        .can_encrypt(EncryptionCaps::All);
    let mut params = SecretKeyParamsBuilder::default();
    params
        .key_type(KeyType::Ed25519Legacy)
        .can_certify(true)
        .can_sign(true)
        .primary_user_id(user_ids[0].to_owned())
        .user_ids(user_ids[1..].iter().map(|id| (*id).to_owned()).collect())
        .subkeys(vec![encryption.build().unwrap()]);
    params
        .build()
        .unwrap()
        .generate(rand::thread_rng())
        .unwrap()
}

pub(crate) fn lock(mut key: SignedSecretKey, passphrase: &str) -> SignedSecretKey {
    let password = Password::from(passphrase);
    key.primary_key
        .set_password(rand::thread_rng(), &password)
        .unwrap();
    for subkey in &mut key.secret_subkeys {
        subkey
            .key
            .set_password(rand::thread_rng(), &password)
            .unwrap();
    }
    key
}

pub(crate) fn armored_secret(key: &SignedSecretKey) -> String {
    key.to_armored_string(ArmorOptions::default()).unwrap()
}

pub(crate) fn armored_public(key: &SignedSecretKey) -> String {
    key.to_public_key()
        .to_armored_string(ArmorOptions::default())
        .unwrap()
}

fn unlocks(key: &SignedSecretKey, passphrase: &str) -> bool {
    let password = Password::from(passphrase);
    let primary = matches!(key.primary_key.unlock(&password, |_, _| Ok(())), Ok(Ok(())));
    primary
        && key
            .secret_subkeys
            .iter()
            .all(|subkey| matches!(subkey.key.unlock(&password, |_, _| Ok(())), Ok(Ok(()))))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

#[test]
fn reads_an_armored_public_key_and_summarizes_it() {
    let secret = generate(&["Lin Chen <Lin@Example.com>"]);
    let (keys, skipped) = parse_keys(armored_public(&secret).as_bytes()).unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(keys.len(), 1);
    assert!(keys[0].secret.is_none());

    let info = summarize(&keys[0].public, false, None, now());
    assert_eq!(info.fingerprint, format!("{:X}", secret.fingerprint()));
    assert_eq!(info.fingerprint.len(), 40);
    assert_eq!(info.key_id, info.fingerprint[24..]);
    assert_eq!(info.version, 4);
    assert_eq!(info.algorithm, "EdDSA Ed25519");
    assert_eq!(info.status, OpenPgpKeyStatus::Valid);
    assert!(info.expires_at.is_none());
    assert!(info.can_sign && info.can_encrypt && !info.has_secret);
    assert_eq!(info.user_ids.len(), 1);
    let user = &info.user_ids[0];
    assert!(user.primary && !user.revoked);
    assert_eq!(user.name.as_deref(), Some("Lin Chen"));
    assert_eq!(user.email.as_deref(), Some("lin@example.com"));
    assert_eq!(info.subkeys.len(), 1);
    assert_eq!(info.subkeys[0].algorithm, "ECDH Curve25519");
    assert!(info.subkeys[0].can_encrypt && !info.subkeys[0].can_sign);
}

#[test]
fn reads_several_blocks_with_text_around_them_and_joins_a_split_key() {
    let alice = generate(&["Alice <alice@example.com>"]);
    let bob = generate(&["Bob <bob@example.com>"]);
    let text = format!(
        "Here are our keys.\n\n{}\nand the secret one:\n{}\n{}\nThanks!",
        armored_public(&alice),
        armored_secret(&alice),
        armored_public(&bob),
    );
    let (keys, skipped) = parse_keys(text.as_bytes()).unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(keys.len(), 2);
    let alice_key = keys
        .iter()
        .find(|key| key.fingerprint() == format!("{:X}", alice.fingerprint()))
        .unwrap();
    assert!(alice_key.secret.is_some());
    let bob_key = keys
        .iter()
        .find(|key| key.fingerprint() == format!("{:X}", bob.fingerprint()))
        .unwrap();
    assert!(bob_key.secret.is_none());
}

#[test]
fn reads_binary_keyrings() {
    let alice = generate(&["alice@example.com"]);
    let bob = generate(&["bob@example.com"]);
    let mut bytes = alice.to_public_key().to_bytes().unwrap();
    bytes.extend(bob.to_bytes().unwrap());
    let (keys, _) = parse_keys(&bytes).unwrap();
    assert_eq!(keys.len(), 2);
    assert!(keys[0].secret.is_none());
    assert!(keys[1].secret.is_some());
    // A bare address is a User ID too.
    let info = summarize(&keys[0].public, false, None, now());
    assert_eq!(info.user_ids[0].email.as_deref(), Some("alice@example.com"));
    assert_eq!(info.user_ids[0].name, None);
}

#[test]
fn file_sources_decode_base64_of_armored_or_binary_data() {
    let alice = generate(&["alice@example.com"]);
    for data in [
        armored_public(&alice).into_bytes(),
        alice.to_public_key().to_bytes().unwrap(),
    ] {
        let source = OpenPgpKeySource::File {
            base64: base64::engine::general_purpose::STANDARD.encode(&data),
        };
        let (keys, _) = parse_keys(&source_bytes(&source).unwrap()).unwrap();
        assert_eq!(keys.len(), 1);
    }
}

#[test]
fn rejects_data_without_keys_and_oversized_or_malformed_sources() {
    let code = |result: Result<(Vec<ParsedKey>, u32), AppError>| result.unwrap_err().code;
    assert_eq!(code(parse_keys(b"hello world")), ErrorCode::OpenPgpNoKeys);
    assert_eq!(
        code(parse_keys(
            b"-----BEGIN PGP MESSAGE-----\n\nhGwDAAAAAAAAAAA=\n-----END PGP MESSAGE-----\n"
        )),
        ErrorCode::OpenPgpNoKeys
    );
    assert_eq!(
        source_bytes(&OpenPgpKeySource::Armored {
            text: "  \n".into()
        })
        .unwrap_err()
        .code,
        ErrorCode::OpenPgpNoKeys
    );
    assert_eq!(
        source_bytes(&OpenPgpKeySource::Armored {
            text: "x".repeat(MAX_OPENPGP_IMPORT_BYTES + 1)
        })
        .unwrap_err()
        .code,
        ErrorCode::OpenPgpKeyTooLarge
    );
    assert_eq!(
        source_bytes(&OpenPgpKeySource::File {
            base64: "not base64!".into()
        })
        .unwrap_err()
        .field
        .as_deref(),
        Some("source")
    );
}

#[test]
fn cleaning_drops_signatures_the_primary_key_did_not_make() {
    // Both keys carry the same User ID; graft Bob's certification onto Alice's.
    let alice = generate(&["Shared <shared@example.com>"]).to_public_key();
    let bob = generate(&["Shared <shared@example.com>"]).to_public_key();
    let foreign = bob.details.users[0].signatures[0].clone();

    let mut with_foreign = alice.clone();
    with_foreign.details.users[0]
        .signatures
        .push(foreign.clone());
    let cleaned = clean(with_foreign).unwrap();
    assert_eq!(cleaned.details.users[0].signatures.len(), 1);
    assert_eq!(cleaned, clean(alice.clone()).unwrap());

    // With only the foreign certification no User ID is left: not usable.
    let mut only_foreign = alice;
    only_foreign.details.users[0].signatures = vec![foreign];
    assert!(clean(only_foreign).is_none());
}

#[test]
fn cleaning_drops_subkeys_without_a_valid_binding() {
    let alice = generate(&["alice@example.com"]).to_public_key();
    let bob = generate(&["bob@example.com"]).to_public_key();
    let mut grafted = alice.clone();
    grafted.public_subkeys.push(bob.public_subkeys[0].clone());
    let cleaned = clean(grafted).unwrap();
    assert_eq!(cleaned.public_subkeys.len(), 1);
    assert_eq!(
        cleaned.public_subkeys[0].key.fingerprint(),
        alice.public_subkeys[0].key.fingerprint()
    );
}

#[test]
fn merging_adds_user_ids_and_subkeys_without_duplicates() {
    let full = generate(&["Work <lin@work.example>", "Home <lin@home.example>"]).to_public_key();
    let mut first = full.clone();
    first.details.users.truncate(1);
    first.public_subkeys.clear();
    let mut second = full.clone();
    second.details.users.remove(0);

    let merged = merge(first.clone(), second);
    assert_eq!(merged.details.users.len(), 2);
    assert_eq!(merged.public_subkeys.len(), 1);
    let info = summarize(&merged, false, None, now());
    assert!(info.user_ids[0].primary);
    assert_eq!(info.user_ids[0].email.as_deref(), Some("lin@work.example"));

    // Merging what is already there changes nothing.
    let again = merge(merged.clone(), full);
    assert_eq!(again.to_bytes().unwrap(), merged.to_bytes().unwrap());
    assert_eq!(merge(first.clone(), first.clone()), first);
}

#[test]
fn reprotecting_needs_the_right_passphrase_and_swaps_it_for_ours() {
    let locked = lock(generate(&["alice@example.com"]), "correct horse");
    assert!(secret_is_locked(&locked));
    let protection = new_protection_passphrase();
    assert!(protection.expose_secret().len() >= 43);
    assert_ne!(
        protection.expose_secret(),
        new_protection_passphrase().expose_secret()
    );

    let missing = reprotect(locked.clone(), None, &protection).unwrap_err();
    assert_eq!(missing.code, ErrorCode::OpenPgpPassphraseRequired);
    let wrong = reprotect(
        locked.clone(),
        Some(&SecretValue::new("battery staple".into())),
        &protection,
    )
    .unwrap_err();
    assert_eq!(wrong.code, ErrorCode::OpenPgpWrongPassphrase);

    let ours = reprotect(
        locked,
        Some(&SecretValue::new("correct horse".into())),
        &protection,
    )
    .unwrap();
    assert!(secret_is_locked(&ours));
    assert!(unlocks(&ours, protection.expose_secret()));
    assert!(!unlocks(&ours, "correct horse"));

    // The stored form round-trips.
    let restored = secret_from_bytes(&secret_to_bytes(&ours).unwrap()).unwrap();
    assert!(unlocks(&restored, protection.expose_secret()));
}

#[test]
fn unprotected_secret_keys_need_no_passphrase() {
    let plain = generate(&["alice@example.com"]);
    assert!(!secret_is_locked(&plain));
    let protection = new_protection_passphrase();
    let ours = reprotect(plain, None, &protection).unwrap();
    assert!(secret_is_locked(&ours));
    assert!(unlocks(&ours, protection.expose_secret()));
}

#[test]
fn status_prefers_revoked_then_expired() {
    assert_eq!(status(false, None, 100), OpenPgpKeyStatus::Valid);
    assert_eq!(status(false, Some(101), 100), OpenPgpKeyStatus::Valid);
    assert_eq!(status(false, Some(100), 100), OpenPgpKeyStatus::Expired);
    assert_eq!(status(true, Some(50), 100), OpenPgpKeyStatus::Revoked);
    assert_eq!(status(true, None, 100), OpenPgpKeyStatus::Revoked);
}

#[test]
fn user_ids_split_into_name_and_lowercase_address() {
    let split = |value| split_user_id(value);
    assert_eq!(
        split("Lin Chen (work) <Lin@Example.COM>"),
        (
            Some("Lin Chen (work)".into()),
            Some("lin@example.com".into())
        )
    );
    assert_eq!(
        split("<lin@example.com>"),
        (None, Some("lin@example.com".into()))
    );
    assert_eq!(
        split("lin@example.com"),
        (None, Some("lin@example.com".into()))
    );
    assert_eq!(split("Lin Chen"), (Some("Lin Chen".into()), None));
    assert_eq!(split("Lin <not an address>"), (Some("Lin".into()), None));
    assert_eq!(split(""), (None, None));
}

#[test]
fn fingerprints_are_normalized_and_validated() {
    let fingerprint = "ab12 cd34 ef56 ab12 cd34  ef56 ab12 cd34 ef56 ab12";
    assert_eq!(
        normalize_fingerprint(fingerprint, "fingerprint").unwrap(),
        "AB12CD34EF56AB12CD34EF56AB12CD34EF56AB12"
    );
    assert!(normalize_fingerprint(&"A".repeat(64), "fingerprint").is_ok());
    for bad in ["", "AB12", &"G".repeat(40), &"A".repeat(41)] {
        assert_eq!(
            normalize_fingerprint(bad, "fingerprint")
                .unwrap_err()
                .field
                .as_deref(),
            Some("fingerprint")
        );
    }
}

#[test]
fn exported_public_keys_parse_back_to_the_same_key() {
    let alice = generate(&["alice@example.com"]);
    let public = clean(alice.to_public_key()).unwrap();
    let armored = super::armored_public(&public).unwrap();
    assert!(armored.starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----"));
    assert!(!armored.contains("PRIVATE"));
    let (keys, _) = parse_keys(armored.as_bytes()).unwrap();
    assert_eq!(keys[0].public, public);
    let _: &SignedPublicKey = &keys[0].public;
}

/// Keys exported by GnuPG 2.4 (throwaway test keys): an RSA-3072 sign/certify
/// primary with an RSA encryption subkey, both expiring two years after
/// creation, whose User ID also carries a certification from another key.
/// The secret export is protected with `gpg test passphrase`.
const GNUPG_PUBLIC: &str = include_str!("fixtures/gnupg-rsa-public.asc");
const GNUPG_SECRET: &str = include_str!("fixtures/gnupg-rsa-secret.asc");
const GNUPG_FINGERPRINT: &str = include_str!("fixtures/gnupg-rsa-fingerprint.txt");

#[test]
fn reads_gnupg_keys_and_drops_third_party_certifications() {
    let (keys, skipped) = parse_keys(GNUPG_PUBLIC.as_bytes()).unwrap();
    assert_eq!(skipped, 0);
    let key = &keys[0];
    assert_eq!(key.fingerprint(), GNUPG_FINGERPRINT.trim());
    // GnuPG exported the self-signature and the other key's certification.
    assert_eq!(key.public.details.users[0].signatures.len(), 1);

    let info = summarize(&key.public, false, None, now());
    assert_eq!(info.algorithm, "RSA 3072");
    assert_eq!(info.status, OpenPgpKeyStatus::Valid);
    assert!(info.can_sign && info.can_encrypt);
    assert_eq!(info.user_ids[0].name.as_deref(), Some("GnuPG Test"));
    assert_eq!(
        info.user_ids[0].email.as_deref(),
        Some("gnupg-test@example.com")
    );
    let expires = chrono::DateTime::parse_from_rfc3339(info.expires_at.as_deref().unwrap())
        .unwrap()
        .timestamp();
    let created = chrono::DateTime::parse_from_rfc3339(&info.created_at)
        .unwrap()
        .timestamp();
    assert!((expires - created - 2 * 365 * 86_400).abs() <= 2 * 86_400);
    assert_eq!(
        summarize(&key.public, false, None, expires + 1).status,
        OpenPgpKeyStatus::Expired
    );
    let subkey = &info.subkeys[0];
    assert_eq!(subkey.algorithm, "RSA 3072");
    assert!(subkey.can_encrypt && !subkey.can_sign);
    assert!(subkey.expires_at.is_some());
}

#[test]
fn reprotects_gnupg_secret_keys() {
    let (keys, _) = parse_keys(GNUPG_SECRET.as_bytes()).unwrap();
    let secret = keys[0].secret.clone().unwrap();
    assert!(secret_is_locked(&secret));
    let protection = new_protection_passphrase();
    let wrong = reprotect(
        secret.clone(),
        Some(&SecretValue::new("nope".into())),
        &protection,
    )
    .unwrap_err();
    assert_eq!(wrong.code, ErrorCode::OpenPgpWrongPassphrase);
    let ours = reprotect(
        secret,
        Some(&SecretValue::new("gpg test passphrase".into())),
        &protection,
    )
    .unwrap();
    assert!(unlocks(&ours, protection.expose_secret()));
    // The secret export's own public part matches the public export.
    let (public, _) = parse_keys(GNUPG_PUBLIC.as_bytes()).unwrap();
    assert_eq!(keys[0].fingerprint(), public[0].fingerprint());
}
