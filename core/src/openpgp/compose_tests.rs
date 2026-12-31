use pgp::composed::SignedSecretKey;
use pgp::types::Password;

use super::compose::{self, HIDDEN_SUBJECT, Protection, Recipients};
use super::message;
use super::*;

const MIME: &[u8] = b"From: Lin <lin@example.com>\r\n\
To: Mei <mei@example.com>\r\n\
Cc: Bo <bo@example.com>\r\n\
Subject: =?utf-8?b?5rWL6K+V?= release-plan\r\n\
Message-ID: <compose@example.com>\r\n\
Date: Tue, 08 Dec 2026 10:00:00 +0000\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/alternative;\r\n boundary=\"alt\"\r\n\
\r\n\
--alt\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
Content-Transfer-Encoding: 7bit\r\n\
\r\n\
The plan is ready.\r\n\
--alt\r\n\
Content-Type: text/html; charset=utf-8\r\n\
Content-Transfer-Encoding: 7bit\r\n\
\r\n\
<p>The plan is ready.</p>\r\n\
--alt--\r\n";

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn key(user_id: &str) -> SignedSecretKey {
    manage::generate(user_id, OpenPgpKeyAlgorithm::Curve25519, None, now()).unwrap()
}

fn public(key: &SignedSecretKey) -> SignedPublicKey {
    clean(key.to_public_key()).unwrap()
}

fn verified(status: &OpenPgpSignatureStatus, key: &SignedSecretKey) -> bool {
    matches!(status, OpenPgpSignatureStatus::Verified { fingerprint, .. }
        if *fingerprint == fingerprint_hex(&key.to_public_key()))
}

#[test]
fn signs_the_content_entity_as_multipart_signed() {
    let lin = key("Lin <lin@example.com>");
    let signed = compose::protect(
        MIME,
        &Protection {
            signer: Some((&lin, Password::empty())),
            encrypt: None,
            now: now(),
        },
    )
    .unwrap();
    let text = String::from_utf8(signed.clone()).unwrap();
    assert!(text.contains("Content-Type: multipart/signed; micalg=pgp-sha256;"));
    // Outer headers are kept; the subject is not hidden.
    assert!(text.contains("Subject: =?utf-8?b?5rWL6K+V?= release-plan\r\n"));
    assert!(text.starts_with("From: Lin <lin@example.com>\r\n"));
    assert_eq!(text.matches("MIME-Version: 1.0").count(), 1);

    let content = message::find_signed(&signed).unwrap();
    assert!(verified(
        &message::verify_signed(&content, &[public(&lin)], now()),
        &lin
    ));
    // The reader still renders the text.
    let rendered = crate::mail::render::render(&signed, "x").unwrap();
    assert!(rendered.plain_text.unwrap().contains("The plan is ready."));
    // Tampering is caught.
    let tampered = text.replace(
        "The plan is ready.\r\n--alt\r\nContent-Type: text/html",
        "The plan is ready!\r\n--alt\r\nContent-Type: text/html",
    );
    let content = message::find_signed(tampered.as_bytes()).unwrap();
    assert!(matches!(
        message::verify_signed(&content, &[public(&lin)], now()),
        OpenPgpSignatureStatus::Invalid { .. }
    ));
}

#[test]
fn encrypts_with_protected_headers_and_an_embedded_signature() {
    let lin = key("Lin <lin@example.com>");
    let mei = key("Mei <mei@example.com>");
    let bo = key("Bo <bo@example.com>");
    let (lin_public, mei_public, bo_public) = (public(&lin), public(&mei), public(&bo));
    let protection = new_protection_passphrase();
    let mei_stored = reprotect(mei.clone(), None, &protection).unwrap();
    let encrypted = compose::protect(
        MIME,
        &Protection {
            signer: Some((&lin, Password::empty())),
            encrypt: Some(Recipients {
                visible: vec![&mei_public, &lin_public],
                hidden: vec![&bo_public],
            }),
            now: now(),
        },
    )
    .unwrap();
    let text = String::from_utf8(encrypted.clone()).unwrap();
    assert!(text.contains(&format!("Subject: {HIDDEN_SUBJECT}\r\n")));
    // Hyphenated token cannot appear inside random Base64 PGP armor.
    assert!(!text.contains("release-plan"));
    assert!(!text.contains("plan is ready"));
    assert!(text.contains("Content-Type: multipart/encrypted;"));
    assert!(text.contains("Message-ID: <compose@example.com>\r\n"));

    let found = message::find_encrypted(&encrypted).unwrap();
    let recipients = message::recipients(&found.payload).unwrap();
    // Bcc is hidden; To and the sender are named.
    assert!(recipients.anonymous);
    assert!(recipients.includes(&mei));
    assert!(recipients.includes(&lin));
    assert_eq!(recipients.key_ids.len(), 2);

    let decrypted = message::decrypt(
        &found.payload,
        &[(mei_stored, protection)],
        std::slice::from_ref(&lin_public),
        now(),
    )
    .unwrap();
    assert!(verified(&decrypted.signature, &lin));
    assert_eq!(
        message::protected_subject(&decrypted.data).as_deref(),
        Some("测试 release-plan")
    );
    let entity = String::from_utf8(decrypted.data.clone()).unwrap();
    assert!(entity.contains("protected-headers=\"v1\""));
    assert!(entity.contains("To: Mei <mei@example.com>\r\n"));
    assert!(entity.contains("Cc: Bo <bo@example.com>\r\n"));
    let rendered = crate::mail::render::render(&decrypted.data, "x").unwrap();
    assert!(rendered.plain_text.unwrap().contains("The plan is ready."));

    // The hidden Bcc recipient can decrypt too, and so can the sender.
    for reader in [bo, lin] {
        let protection = new_protection_passphrase();
        let stored = reprotect(reader, None, &protection).unwrap();
        message::decrypt(&found.payload, &[(stored, protection)], &[], now()).unwrap();
    }
}

#[test]
fn encrypting_without_signing_and_refusing_unusable_keys() {
    let mei = key("Mei <mei@example.com>");
    let mei_public = public(&mei);
    let unsigned = compose::protect(
        MIME,
        &Protection {
            signer: None,
            encrypt: Some(Recipients {
                visible: vec![&mei_public],
                hidden: Vec::new(),
            }),
            now: now(),
        },
    )
    .unwrap();
    let found = message::find_encrypted(&unsigned).unwrap();
    let protection = new_protection_passphrase();
    let stored = reprotect(mei.clone(), None, &protection).unwrap();
    let decrypted = message::decrypt(&found.payload, &[(stored, protection)], &[], now()).unwrap();
    assert_eq!(decrypted.signature, OpenPgpSignatureStatus::Unsigned);

    // A revoked recipient key cannot be used.
    let revoked = manage::revoke(
        mei,
        &Password::empty(),
        OpenPgpRevocationReason::Compromised,
        now(),
    )
    .unwrap();
    let revoked_public = public(&revoked);
    assert!(!compose::can_encrypt_to(&revoked_public, now()));
    let error = compose::protect(
        MIME,
        &Protection {
            signer: None,
            encrypt: Some(Recipients {
                visible: vec![&revoked_public],
                hidden: Vec::new(),
            }),
            now: now(),
        },
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::OpenPgpRecipientKeyMissing);
    assert!(!compose::can_sign_with(&revoked, now()));
}

#[test]
fn a_locked_signing_key_needs_its_passphrase() {
    let lin = key("Lin <lin@example.com>");
    let protection = new_protection_passphrase();
    let stored = reprotect(lin, None, &protection).unwrap();
    let wrong = compose::protect(
        MIME,
        &Protection {
            signer: Some((&stored, Password::from("nope"))),
            encrypt: None,
            now: now(),
        },
    )
    .unwrap_err();
    assert_eq!(wrong.code, ErrorCode::OpenPgpWrongPassphrase);
    compose::protect(
        MIME,
        &Protection {
            signer: Some((&stored, Password::from(protection.expose_secret()))),
            encrypt: None,
            now: now(),
        },
    )
    .unwrap();
}

/// Writes a signed and an encrypted message made with the GnuPG fixture key
/// to `$MAILX_GPG_INTEROP_DIR`, for checking by hand with `gpg` (see
/// fixtures/README.md). Does nothing without the variable.
#[test]
fn writes_gnupg_interop_samples_when_asked() {
    let Ok(dir) = std::env::var("MAILX_GPG_INTEROP_DIR") else {
        return;
    };
    let (keys, _) = parse_keys(include_bytes!("fixtures/gnupg-rsa-secret.asc")).unwrap();
    let protection = new_protection_passphrase();
    let stored = reprotect(
        keys[0].secret.clone().unwrap(),
        Some(&SecretValue::new("gpg test passphrase".into())),
        &protection,
    )
    .unwrap();
    let recipient = keys[0].public.clone();
    let password = || Password::from(protection.expose_secret());
    let signed = compose::protect(
        MIME,
        &Protection {
            signer: Some((&stored, password())),
            encrypt: None,
            now: now(),
        },
    )
    .unwrap();
    let encrypted = compose::protect(
        MIME,
        &Protection {
            signer: Some((&stored, password())),
            encrypt: Some(Recipients {
                visible: vec![&recipient],
                hidden: Vec::new(),
            }),
            now: now(),
        },
    )
    .unwrap();
    let dir = std::path::Path::new(&dir);
    std::fs::write(dir.join("signed.eml"), &signed).unwrap();
    let content = message::find_signed(&signed).unwrap();
    let message::SignedContent::Mime {
        signed: part,
        signature,
    } = content
    else {
        panic!("multipart/signed expected");
    };
    std::fs::write(dir.join("signed-part.txt"), part).unwrap();
    std::fs::write(dir.join("signed-part.asc"), signature).unwrap();
    std::fs::write(
        dir.join("encrypted.asc"),
        message::find_encrypted(&encrypted).unwrap().payload,
    )
    .unwrap();
}

#[test]
fn signing_follows_the_newest_public_key_details() {
    let lin = key("Lin <lin@example.com>");
    assert!(compose::can_sign_with(&lin, now()));
    // Revoked elsewhere: only the stored public key knows.
    let revoked = manage::revoke(
        lin.clone(),
        &Password::empty(),
        OpenPgpRevocationReason::Compromised,
        now(),
    )
    .unwrap();
    let combined = manage::with_public_details(lin, &public(&revoked));
    assert!(!compose::can_sign_with(&combined, now()));
}
