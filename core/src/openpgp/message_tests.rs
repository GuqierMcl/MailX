use pgp::composed::{MessageBuilder, SignedSecretKey};
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::types::{CompressionAlgorithm, Password};

use super::message::{self, MAX_DECRYPTED_BYTES, SignedContent};
use super::tests::generate;
use super::*;

const GNUPG_SECRET: &str = include_str!("fixtures/gnupg-rsa-secret.asc");
const GNUPG_PUBLIC: &str = include_str!("fixtures/gnupg-rsa-public.asc");
const GNUPG_FINGERPRINT: &str = include_str!("fixtures/gnupg-rsa-fingerprint.txt");
/// GnuPG 2.4 output: a Thunderbird-style PGP/MIME message (protected subject,
/// text part and `notes.txt`), signed and encrypted to the fixture key.
pub(crate) const PGP_MIME_SIGNED: &[u8] = include_bytes!("fixtures/pgp-mime-signed.eml");
/// The same entity encrypted only to a key MailX does not hold.
pub(crate) const PGP_MIME_OTHER: &[u8] = include_bytes!("fixtures/pgp-mime-other-recipient.eml");
const OTHER_KEY_ID: &str = include_str!("fixtures/other-recipient-key-id.txt");
/// A plain text body with an encrypted, unsigned armored block.
pub(crate) const INLINE: &[u8] = include_bytes!("fixtures/inline-encrypted.eml");

/// The fixture secret key, re-protected the way the importer stores it.
pub(crate) fn gnupg_key() -> (SignedSecretKey, SecretValue) {
    let (keys, _) = parse_keys(GNUPG_SECRET.as_bytes()).unwrap();
    let protection = new_protection_passphrase();
    let key = reprotect(
        keys[0].secret.clone().unwrap(),
        Some(&SecretValue::new("gpg test passphrase".into())),
        &protection,
    )
    .unwrap();
    (key, protection)
}

fn gnupg_public() -> SignedPublicKey {
    parse_keys(GNUPG_PUBLIC.as_bytes())
        .unwrap()
        .0
        .remove(0)
        .public
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

#[test]
fn finds_pgp_mime_and_inline_payloads() {
    let pgp_mime = message::find_encrypted(PGP_MIME_SIGNED).unwrap();
    assert_eq!(pgp_mime.kind, OpenPgpEncryptionKind::PgpMime);
    assert!(pgp_mime.payload.starts_with(b"-----BEGIN PGP MESSAGE-----"));

    let inline = message::find_encrypted(INLINE).unwrap();
    assert_eq!(inline.kind, OpenPgpEncryptionKind::Inline);
    assert_eq!(inline.before, "Before the block.");
    assert_eq!(inline.after, "After the block.");
    assert!(inline.payload.ends_with(b"-----END PGP MESSAGE-----"));

    let plain = b"From: a@example.com\r\nSubject: hi\r\nContent-Type: text/plain\r\n\r\nNothing secret.\r\n";
    assert!(message::find_encrypted(plain).is_none());
    assert!(message::find_encrypted(b"\xff\xfe not mail").is_none());
}

#[test]
fn recipients_name_the_encryption_subkey() {
    let (key, _) = gnupg_key();
    let mine =
        message::recipients(&message::find_encrypted(PGP_MIME_SIGNED).unwrap().payload).unwrap();
    assert!(mine.includes(&key));
    let other =
        message::recipients(&message::find_encrypted(PGP_MIME_OTHER).unwrap().payload).unwrap();
    assert!(!other.includes(&key));
    assert_eq!(other.display_ids(), vec![OTHER_KEY_ID.trim().to_owned()]);
}

#[test]
fn decrypts_gnupg_pgp_mime_and_verifies_its_signature() {
    let (key, protection) = gnupg_key();
    let payload = message::find_encrypted(PGP_MIME_SIGNED).unwrap().payload;
    let decrypted =
        message::decrypt(&payload, &[(key, protection)], &[gnupg_public()], now()).unwrap();
    assert_eq!(decrypted.key_index, 0);
    let entity = String::from_utf8(decrypted.data.clone()).unwrap();
    assert!(entity.contains("The secret plan is ready. Café at noon."));
    assert_eq!(
        message::protected_subject(&decrypted.data).as_deref(),
        Some("Quarterly numbers")
    );
    assert!(message::find_signed(&decrypted.data).is_none());
    match decrypted.signature {
        OpenPgpSignatureStatus::Verified {
            fingerprint,
            signer,
            key_status,
            signer_addresses,
            ..
        } => {
            assert_eq!(fingerprint, GNUPG_FINGERPRINT.trim());
            assert_eq!(
                signer.as_deref(),
                Some("GnuPG Test <GnuPG-Test@example.com>")
            );
            assert_eq!(key_status, OpenPgpKeyStatus::Valid);
            assert_eq!(signer_addresses, vec!["gnupg-test@example.com".to_owned()]);
        }
        other => panic!("expected a verified signature, got {other:?}"),
    }
}

#[test]
fn a_signer_that_is_not_imported_is_reported_by_key_id() {
    let (key, protection) = gnupg_key();
    let payload = message::find_encrypted(PGP_MIME_SIGNED).unwrap().payload;
    let decrypted = message::decrypt(&payload, &[(key, protection)], &[], now()).unwrap();
    let OpenPgpSignatureStatus::UnknownKey { key_id } = decrypted.signature else {
        panic!("expected an unknown signer");
    };
    let key_id = key_id.unwrap();
    assert!(GNUPG_FINGERPRINT.trim().ends_with(&key_id) || key_id == GNUPG_FINGERPRINT.trim());
}

#[test]
fn decrypts_inline_blocks() {
    let (key, protection) = gnupg_key();
    let payload = message::find_encrypted(INLINE).unwrap().payload;
    let decrypted = message::decrypt(&payload, &[(key, protection)], &[], now()).unwrap();
    assert_eq!(decrypted.data, b"Hello inline world\n");
    assert_eq!(decrypted.signature, OpenPgpSignatureStatus::Unsigned);
}

#[test]
fn the_wrong_key_or_a_damaged_message_does_not_decrypt() {
    let (_, protection) = gnupg_key();
    let stranger = generate(&["stranger@example.com"]);
    let payload = message::find_encrypted(PGP_MIME_SIGNED).unwrap().payload;
    let error = message::decrypt(&payload, &[(stranger, protection.clone())], &[], now())
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::OpenPgpNoSecretKey);

    // Flip one byte of the ciphertext, keeping the armor parseable.
    let (key, protection) = gnupg_key();
    let mut binary = Vec::new();
    let text = std::str::from_utf8(&payload).unwrap();
    let body: String = text
        .lines()
        .skip_while(|line| !line.is_empty())
        .skip(1)
        .take_while(|line| !line.starts_with('=') && !line.starts_with("-----"))
        .collect();
    binary
        .extend(base64::Engine::decode(&base64::engine::general_purpose::STANDARD, body).unwrap());
    let last = binary.len() - 20;
    binary[last] ^= 0x01;
    assert!(message::decrypt(&binary, &[(key, protection)], &[], now()).is_err());
}

/// An Ed25519 key for `address`, a message signed by it and encrypted to it.
fn signed_message(
    address: &str,
    data: Vec<u8>,
    compression: Option<CompressionAlgorithm>,
) -> (SignedSecretKey, Vec<u8>) {
    let key = generate(&[address]);
    let mut rng = rand::thread_rng();
    let mut builder =
        MessageBuilder::from_bytes("", data).seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    builder
        .encrypt_to_key(&mut rng, &key.secret_subkeys[0].key.public_key())
        .unwrap();
    builder.sign(&key.primary_key, Password::empty(), HashAlgorithm::Sha256);
    if let Some(compression) = compression {
        builder.compression(compression);
    }
    let bytes = builder.to_vec(&mut rng).unwrap();
    (key, bytes)
}

#[test]
fn signatures_verify_only_against_the_signing_key() {
    let (key, bytes) = signed_message("lin@example.com", b"hello".to_vec(), None);
    let real_public = key.to_public_key();
    let protection = new_protection_passphrase();
    let key = reprotect(key, None, &protection).unwrap();
    let keys = [(key, protection)];

    let verified = message::decrypt(&bytes, &keys, &[real_public], now()).unwrap();
    assert_eq!(verified.data, b"hello");
    let OpenPgpSignatureStatus::Verified {
        signer_addresses, ..
    } = verified.signature
    else {
        panic!("expected a verified signature");
    };
    assert_eq!(signer_addresses, vec!["lin@example.com".to_owned()]);

    // Another key with the same User ID is not the signer.
    let lookalike = generate(&["lin@example.com"]).to_public_key();
    let unknown = message::decrypt(&bytes, &keys, &[lookalike], now()).unwrap();
    assert!(matches!(
        unknown.signature,
        OpenPgpSignatureStatus::UnknownKey { key_id: Some(_) }
    ));
}

#[test]
fn compressed_plaintext_over_the_limit_is_refused() {
    let data = vec![0u8; 64 * 1024];
    let (key, bytes) = signed_message("lin@example.com", data, Some(CompressionAlgorithm::ZLIB));
    // The whole thing compresses to a few hundred bytes.
    assert!(bytes.len() < 4 * 1024);
    let protection = new_protection_passphrase();
    let key = reprotect(key, None, &protection).unwrap();
    let keys = [(key, protection)];
    assert_eq!(
        message::decrypt_limited(&bytes, &keys, &[], now(), 1024)
            .err()
            .unwrap()
            .code,
        ErrorCode::OpenPgpDecryptFailed
    );
    let decrypted = message::decrypt_limited(&bytes, &keys, &[], now(), 64 * 1024).unwrap();
    assert_eq!(decrypted.data.len(), 64 * 1024);
    const { assert!(MAX_DECRYPTED_BYTES >= 64 * 1024) };
}

/// GnuPG 2.4 output: RFC 3156 `multipart/signed`, not encrypted.
pub(crate) const SIGNED_MIME: &[u8] = include_bytes!("fixtures/signed-mime.eml");
/// GnuPG 2.4 output: a cleartext-signed block in a plain text body.
pub(crate) const CLEARTEXT_SIGNED: &[u8] = include_bytes!("fixtures/cleartext-signed.eml");
/// A `multipart/signed` entity encrypted without an embedded signature.
pub(crate) const PGP_MIME_SIGNED_INNER: &[u8] =
    include_bytes!("fixtures/pgp-mime-signed-inner.eml");

fn verified_by_gnupg(status: &OpenPgpSignatureStatus) -> bool {
    matches!(status, OpenPgpSignatureStatus::Verified { fingerprint, signer_addresses, .. }
        if fingerprint == GNUPG_FINGERPRINT.trim()
            && signer_addresses == &["gnupg-test@example.com".to_owned()])
}

#[test]
fn verifies_gnupg_multipart_signed_and_cleartext_signatures() {
    for raw in [SIGNED_MIME, CLEARTEXT_SIGNED] {
        assert!(message::find_encrypted(raw).is_none());
        let signed = message::find_signed(raw).unwrap();
        let status = message::verify_signed(&signed, &[gnupg_public()], now());
        assert!(verified_by_gnupg(&status), "{status:?}");
        // Without the public key the signer is named but unknown.
        assert_eq!(
            message::verify_signed(&signed, &[], now()),
            OpenPgpSignatureStatus::UnknownKey {
                key_id: Some(GNUPG_FINGERPRINT.trim().to_owned())
            }
        );
    }
    let SignedContent::Cleartext { block } = message::find_signed(CLEARTEXT_SIGNED).unwrap() else {
        panic!("cleartext expected");
    };
    assert_eq!(
        message::cleartext_text(&block).as_deref(),
        Some("Clear and signed.\n- dashed line")
    );
    assert!(message::find_signed(b"Subject: plain\r\n\r\nHello").is_none());
}

#[test]
fn verifies_the_signed_part_regardless_of_line_endings() {
    let crlf = String::from_utf8(SIGNED_MIME.to_vec())
        .unwrap()
        .replace('\n', "\r\n");
    let signed = message::find_signed(crlf.as_bytes()).unwrap();
    assert!(verified_by_gnupg(&message::verify_signed(
        &signed,
        &[gnupg_public()],
        now()
    )));
}

#[test]
fn tampered_signed_content_is_invalid() {
    let tampered = String::from_utf8(SIGNED_MIME.to_vec())
        .unwrap()
        .replace("Signed hello", "Signed hellO");
    let signed = message::find_signed(tampered.as_bytes()).unwrap();
    assert_eq!(
        message::verify_signed(&signed, &[gnupg_public()], now()),
        OpenPgpSignatureStatus::Invalid {
            fingerprint: Some(GNUPG_FINGERPRINT.trim().to_owned())
        }
    );
    let cleartext = String::from_utf8(CLEARTEXT_SIGNED.to_vec())
        .unwrap()
        .replace("Clear and", "Clean and");
    let signed = message::find_signed(cleartext.as_bytes()).unwrap();
    assert!(matches!(
        message::verify_signed(&signed, &[gnupg_public()], now()),
        OpenPgpSignatureStatus::Invalid { .. }
    ));
    // A signature part that is not a signature at all.
    let garbage = SignedContent::Mime {
        signed: b"x".to_vec(),
        signature: b"not a signature".to_vec(),
    };
    assert_eq!(
        message::verify_signed(&garbage, &[gnupg_public()], now()),
        OpenPgpSignatureStatus::Invalid { fingerprint: None }
    );
}

#[test]
fn finds_a_detached_signature_inside_the_encryption() {
    let (key, protection) = gnupg_key();
    let payload = message::find_encrypted(PGP_MIME_SIGNED_INNER)
        .unwrap()
        .payload;
    let decrypted =
        message::decrypt(&payload, &[(key, protection)], &[gnupg_public()], now()).unwrap();
    assert_eq!(decrypted.signature, OpenPgpSignatureStatus::Unsigned);
    let inner = message::find_signed(&decrypted.data).unwrap();
    assert!(verified_by_gnupg(&message::verify_signed(
        &inner,
        &[gnupg_public()],
        now()
    )));
}

#[test]
fn a_signed_block_next_to_unsigned_content_is_not_reported_as_signed() {
    let text = String::from_utf8(CLEARTEXT_SIGNED.to_vec()).unwrap();
    let (head, body) = text.split_once("\n\n").unwrap();
    // Unsigned text before the block.
    let prefixed = format!("{head}\n\nPay to account 123.\n\n{body}");
    assert!(message::find_signed(prefixed.as_bytes()).is_none());
    // An HTML alternative the reader would show instead of the signed text.
    let head = head.replace("Content-Type: text/plain; charset=us-ascii", "");
    let alternative = format!(
        "{head}Content-Type: multipart/alternative; boundary=\"alt\"\n\n\
         --alt\nContent-Type: text/plain; charset=us-ascii\n\n{body}\n\
         --alt\nContent-Type: text/html; charset=us-ascii\n\n<p>Pay to account 123.</p>\n--alt--\n"
    );
    assert!(message::find_signed(alternative.as_bytes()).is_none());
    // The block alone still counts.
    assert!(message::find_signed(CLEARTEXT_SIGNED).is_some());
}

#[test]
fn a_key_part_that_may_not_sign_never_vouches_for_content() {
    use pgp::composed::{
        ArmorOptions, DetachedSignature, EncryptionCaps, KeyType, SecretKeyParamsBuilder,
        SubkeyParamsBuilder,
    };
    // RSA can sign mathematically, but this subkey is bound for encryption only.
    let mut subkey = SubkeyParamsBuilder::default();
    subkey
        .key_type(KeyType::Rsa(2048))
        .can_encrypt(EncryptionCaps::All);
    let mut params = SecretKeyParamsBuilder::default();
    params
        .key_type(KeyType::Rsa(2048))
        .can_certify(true)
        .can_sign(true)
        .primary_user_id("Owner <owner@example.com>".into())
        .subkeys(vec![subkey.build().unwrap()]);
    let key = params
        .build()
        .unwrap()
        .generate(rand::thread_rng())
        .unwrap();
    let data = b"Content-Type: text/plain\r\n\r\nPay to account 123.".to_vec();
    let signature = DetachedSignature::sign_binary_data(
        rand::thread_rng(),
        &key.secret_subkeys[0].key,
        &Password::empty(),
        HashAlgorithm::Sha256,
        &data[..],
    )
    .unwrap()
    .to_armored_bytes(ArmorOptions::default())
    .unwrap();
    let content = SignedContent::Mime {
        signed: data,
        signature,
    };
    let public = clean(key.to_public_key()).unwrap();
    assert_eq!(
        message::verify_signed(&content, &[public], now()),
        OpenPgpSignatureStatus::Invalid {
            fingerprint: Some(fingerprint_hex(&key.to_public_key()))
        }
    );
}
