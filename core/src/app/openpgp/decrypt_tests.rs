use std::sync::Arc;

use pgp::composed::{ArmorOptions, MessageBuilder};
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::types::Password;
use tempfile::TempDir;

use super::super::MailxCore;
use crate::openpgp::tests::{armored_secret, generate};
use crate::openpgp::{
    ImportOpenPgpKeysRequest, OpenPgpEncryptionKind, OpenPgpKeySource, OpenPgpMessageResult,
    OpenPgpSignatureStatus,
};
use crate::secrets::SecretValue;
use crate::secrets::test_support::MemorySecrets;
use crate::{AppError, ErrorCode};

const GNUPG_SECRET: &str = include_str!("../../openpgp/fixtures/gnupg-rsa-secret.asc");
const GNUPG_FINGERPRINT: &str = include_str!("../../openpgp/fixtures/gnupg-rsa-fingerprint.txt");
const PGP_MIME_SIGNED: &[u8] = include_bytes!("../../openpgp/fixtures/pgp-mime-signed.eml");
const PGP_MIME_OTHER: &[u8] = include_bytes!("../../openpgp/fixtures/pgp-mime-other-recipient.eml");
const OTHER_KEY_ID: &str = include_str!("../../openpgp/fixtures/other-recipient-key-id.txt");
const INLINE: &[u8] = include_bytes!("../../openpgp/fixtures/inline-encrypted.eml");
const PLAIN: &[u8] =
    b"From: a@example.com\r\nSubject: hi\r\nContent-Type: text/plain\r\n\r\nNothing secret here.\r\n";
/// Every fixture message is seeded as sent from this address.
const FIXTURE_SENDER: &str = "fixture@example.invalid";

pub(super) struct Fixture {
    _directory: TempDir,
    pub(super) _runtime: tokio::runtime::Runtime,
    pub(super) core: MailxCore,
    pub(super) ids: Vec<String>,
}

/// A core whose stored messages are `raws`, with an in-memory secret store.
pub(super) fn fixture(raws: &[&[u8]]) -> Fixture {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let directory = TempDir::new().unwrap();
    let (core, ids) = MailxCore::body_test_fixture_with_secrets(
        &directory.path().join("profile"),
        runtime.handle().clone(),
        raws,
        Arc::new(MemorySecrets::default()),
    )
    .unwrap();
    Fixture {
        _directory: directory,
        _runtime: runtime,
        core,
        ids,
    }
}

impl Fixture {
    pub(super) fn import(&self, text: &str, passphrase: Option<&str>) {
        let source = || OpenPgpKeySource::Armored {
            text: text.to_owned(),
        };
        let preview = self.core.openpgp_preview_import(source()).unwrap();
        self.core
            .openpgp_import(ImportOpenPgpKeysRequest {
                source: source(),
                fingerprints: preview
                    .candidates
                    .iter()
                    .map(|candidate| candidate.key.fingerprint.clone())
                    .collect(),
                passphrase: passphrase.map(|value| SecretValue::new(value.to_owned())),
            })
            .unwrap();
    }

    fn decrypt(&self, index: usize) -> Result<OpenPgpMessageResult, AppError> {
        self._runtime
            .block_on(self.core.openpgp_decrypt_message(self.ids[index].clone()))
    }

    fn import_gnupg_key(&self) {
        self.import(GNUPG_SECRET, Some("gpg test passphrase"));
    }
}

fn decrypted(result: OpenPgpMessageResult) -> crate::openpgp::OpenPgpDecryptedMessage {
    match result {
        OpenPgpMessageResult::Decrypted { message } => message,
        other => panic!("expected a decrypted message, got {other:?}"),
    }
}

#[test]
fn messages_without_openpgp_are_not_encrypted() {
    let fx = fixture(&[PLAIN]);
    assert_eq!(fx.decrypt(0).unwrap(), OpenPgpMessageResult::NotEncrypted);
}

#[test]
fn without_the_secret_key_the_reader_learns_which_key_is_missing() {
    let fx = fixture(&[PGP_MIME_SIGNED, PGP_MIME_OTHER]);
    // Nothing imported yet.
    assert!(matches!(
        fx.decrypt(0).unwrap(),
        OpenPgpMessageResult::NoSecretKey {
            encryption: OpenPgpEncryptionKind::PgpMime,
            ..
        }
    ));
    fx.import_gnupg_key();
    assert_eq!(
        fx.decrypt(1).unwrap(),
        OpenPgpMessageResult::NoSecretKey {
            encryption: OpenPgpEncryptionKind::PgpMime,
            recipient_key_ids: vec![OTHER_KEY_ID.trim().to_owned()],
        }
    );
}

#[test]
fn decrypts_a_thunderbird_style_pgp_mime_message() {
    let fx = fixture(&[PGP_MIME_SIGNED]);
    fx.import_gnupg_key();
    let message = decrypted(fx.decrypt(0).unwrap());
    assert_eq!(message.encryption, OpenPgpEncryptionKind::PgpMime);
    assert_eq!(message.decrypted_with, GNUPG_FINGERPRINT.trim());
    assert_eq!(message.subject.as_deref(), Some("Quarterly numbers"));
    assert!(
        message
            .text
            .contains("The secret plan is ready. Café at noon.")
    );
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(message.attachments[0].file_name, "notes.txt");
    match &message.signature {
        OpenPgpSignatureStatus::Verified {
            fingerprint,
            matches_sender,
            ..
        } => {
            assert_eq!(fingerprint, GNUPG_FINGERPRINT.trim());
            // Signed by gnupg-test@example.com, seeded as from fixture@….
            assert!(!matches_sender);
        }
        other => panic!("expected a verified signature, got {other:?}"),
    }

    let attachment = fx
        ._runtime
        .block_on(
            fx.core
                .openpgp_decrypted_attachment(fx.ids[0].clone(), message.attachments[0].index),
        )
        .unwrap();
    assert_eq!(attachment.info.file_name, "notes.txt");
    assert_eq!(
        String::from_utf8_lossy(&attachment.bytes).trim(),
        "attached notes"
    );
    // The body part is not an attachment.
    let body_index = message.attachments[0].index - 1;
    let error = fx
        ._runtime
        .block_on(
            fx.core
                .openpgp_decrypted_attachment(fx.ids[0].clone(), body_index),
        )
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::NotFound);
}

#[test]
fn plaintext_is_never_written_to_the_body_cache() {
    let fx = fixture(&[PGP_MIME_SIGNED]);
    fx.import_gnupg_key();
    decrypted(fx.decrypt(0).unwrap());
    let cached = fx.core.with_accounts_for_test(|service| {
        let identity = service.body_identity(&fx.ids[0]).unwrap();
        service.body_cache(&identity).unwrap().unwrap()
    });
    let text = cached.rendered.plain_text.unwrap_or_default();
    let html = cached.rendered.sanitized_html.unwrap_or_default();
    for stored in [text, html] {
        assert!(!stored.contains("secret plan"));
        assert!(!stored.contains("Quarterly numbers"));
    }
}

#[test]
fn decrypts_inline_blocks_without_the_unprotected_text_around_them() {
    let fx = fixture(&[INLINE]);
    fx.import_gnupg_key();
    let message = decrypted(fx.decrypt(0).unwrap());
    assert_eq!(message.encryption, OpenPgpEncryptionKind::Inline);
    assert_eq!(message.text, "Hello inline world");
    assert!(message.has_unencrypted_text);
    assert_eq!(message.signature, OpenPgpSignatureStatus::Unsigned);
    // Inline messages carry no decrypted attachments.
    let error = fx
        ._runtime
        .block_on(fx.core.openpgp_decrypted_attachment(fx.ids[0].clone(), 0))
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::NotFound);
}

/// A PGP/MIME message signed by and encrypted to a new key for `address`.
fn pgp_mime_from(address: &str) -> (pgp::composed::SignedSecretKey, Vec<u8>) {
    let key = generate(&[address]);
    let entity =
        b"Content-Type: text/plain; charset=utf-8\r\n\r\nSigned by the sender.\r\n".to_vec();
    let mut rng = rand::thread_rng();
    let mut builder =
        MessageBuilder::from_bytes("", entity).seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    builder
        .encrypt_to_key(&mut rng, &key.secret_subkeys[0].key.public_key())
        .unwrap();
    builder.sign(&key.primary_key, Password::empty(), HashAlgorithm::Sha256);
    let armored = builder
        .to_armored_string(&mut rng, ArmorOptions::default())
        .unwrap();
    let raw = format!(
        "From: {address}\r\nSubject: ...\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n\r\n\
         --b\r\nContent-Type: application/octet-stream; name=\"encrypted.asc\"\r\n\r\n{armored}\r\n--b--\r\n"
    );
    (key, raw.into_bytes())
}

#[test]
fn a_signature_from_the_senders_own_key_matches_the_sender() {
    let (key, raw) = pgp_mime_from(FIXTURE_SENDER);
    let fx = fixture(&[&raw]);
    fx.import(&armored_secret(&key), None);
    let message = decrypted(fx.decrypt(0).unwrap());
    assert!(message.text.contains("Signed by the sender."));
    assert!(matches!(
        message.signature,
        OpenPgpSignatureStatus::Verified {
            matches_sender: true,
            ..
        }
    ));
}

const GNUPG_PUBLIC: &str = include_str!("../../openpgp/fixtures/gnupg-rsa-public.asc");
const SIGNED_MIME: &[u8] = include_bytes!("../../openpgp/fixtures/signed-mime.eml");
const CLEARTEXT_SIGNED: &[u8] = include_bytes!("../../openpgp/fixtures/cleartext-signed.eml");
const PGP_MIME_SIGNED_INNER: &[u8] =
    include_bytes!("../../openpgp/fixtures/pgp-mime-signed-inner.eml");

#[test]
fn signed_only_mail_reports_its_signature() {
    let fx = fixture(&[SIGNED_MIME, CLEARTEXT_SIGNED]);
    for index in 0..2 {
        assert!(matches!(
            fx.decrypt(index).unwrap(),
            OpenPgpMessageResult::Signed {
                signature: OpenPgpSignatureStatus::UnknownKey { key_id: Some(_) }
            }
        ));
    }
    fx.import(GNUPG_PUBLIC, None);
    for index in 0..2 {
        match fx.decrypt(index).unwrap() {
            OpenPgpMessageResult::Signed {
                signature:
                    OpenPgpSignatureStatus::Verified {
                        fingerprint,
                        matches_sender,
                        ..
                    },
            } => {
                assert_eq!(fingerprint, GNUPG_FINGERPRINT.trim());
                assert!(!matches_sender);
            }
            other => panic!("expected a verified signature, got {other:?}"),
        }
    }
}

#[test]
fn checks_a_detached_signature_inside_the_encryption() {
    let fx = fixture(&[PGP_MIME_SIGNED_INNER]);
    fx.import_gnupg_key();
    let message = decrypted(fx.decrypt(0).unwrap());
    assert!(message.text.contains("Signed hello from GnuPG."));
    assert!(matches!(
        message.signature,
        OpenPgpSignatureStatus::Verified { .. }
    ));
    // The signature part is not offered as an attachment.
    assert!(message.attachments.is_empty());
}
