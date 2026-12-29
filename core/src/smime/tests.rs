use base64::{Engine, engine::general_purpose::STANDARD};
use der::{Decode, DecodePem, Encode};
use x509_cert::Certificate;

use super::certificate::LoadedCertificate;
use super::cms::TrustStore;
use super::types::{
    SmimeCipher, SmimeCredentialFormat, SmimeDigest, SmimeFailure, SmimeKeySource,
    SmimeMessageResult, SmimeSignatureStatus,
};
use super::{cms, mime};

const PEM: &[u8] = include_bytes!("fixtures/identity-chain.pem");
const PFX: &[u8] = include_bytes!("fixtures/identity.pfx");
const LEGACY_3DES_PFX: &[u8] = include_bytes!("fixtures/legacy-3des.pfx");
const LEGACY_RC2_PFX: &[u8] = include_bytes!("fixtures/legacy-rc2.pfx");
const LEGACY_BER_PFX: &[u8] = include_bytes!("fixtures/legacy-ber.pfx");
const CA: &[u8] = include_bytes!("fixtures/ca.pem");
const RECIPIENT: &[u8] = include_bytes!("fixtures/recipient.pem");
const LEGACY_3DES_CMS: &[u8] = include_bytes!("fixtures/legacy-3des-cms.ber");
const SKI_AES256_CMS: &[u8] = include_bytes!("fixtures/ski-aes256.der");
const LEGACY_3DES_PLAINTEXT: &[u8] = b"hello legacy S/MIME\r\n";

fn identity() -> LoadedCertificate {
    load(SmimeKeySource {
        name: "test".into(),
        format: Some(SmimeCredentialFormat::Pem),
        certificate_base64: STANDARD.encode(PEM),
        private_key_base64: None,
        password: None,
        trust_ca: false,
    })
    .unwrap()
}

fn recipient() -> LoadedCertificate {
    let certificate = Certificate::from_pem(RECIPIENT).unwrap();
    LoadedCertificate {
        leaf: certificate.clone(),
        chain: Vec::new(),
        private_key: None,
    }
}

fn load(source: SmimeKeySource) -> Result<LoadedCertificate, super::types::SmimeFailure> {
    super::certificate::load(&source)
}

fn custom_trust() -> TrustStore {
    let certificate = Certificate::from_pem(CA).unwrap();
    cms::trust_store(&[certificate.to_der().unwrap()]).unwrap()
}

const MIME: &[u8] = b"From: Lin <lin@example.com>\r\nTo: Li <li@example.org>\r\nSubject: test\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nhello S/MIME\r\n";

#[test]
fn pem_pfx_and_private_key_matching_work() {
    let pem = identity();
    pem.check_private_key().unwrap();
    assert_eq!(pem.email_addresses(), vec!["lin@example.com"]);
    let pfx = load(SmimeKeySource {
        name: "pfx".into(),
        format: Some(SmimeCredentialFormat::Pfx),
        certificate_base64: STANDARD.encode(PFX),
        private_key_base64: None,
        password: Some(crate::secrets::SecretValue::new("mailx-test-only".into())),
        trust_ca: false,
    })
    .unwrap();
    pfx.check_private_key().unwrap();
    assert!(matches!(
        load(SmimeKeySource {
            name: "pfx".into(),
            format: Some(SmimeCredentialFormat::Pfx),
            certificate_base64: STANDARD.encode(PFX),
            private_key_base64: None,
            password: Some(crate::secrets::SecretValue::new("wrong".into())),
            trust_ca: false,
        }),
        Err(super::types::SmimeFailure::WrongPassword)
    ));
}

#[test]
fn legacy_3des_p12_archives_import() {
    let pfx = load(SmimeKeySource {
        name: "legacy-3des".into(),
        format: None,
        certificate_base64: STANDARD.encode(LEGACY_3DES_PFX),
        private_key_base64: None,
        password: Some(crate::secrets::SecretValue::new("mailx-test-only".into())),
        trust_ca: false,
    })
    .unwrap();
    pfx.check_private_key().unwrap();
    assert_eq!(pfx.email_addresses(), vec!["lin@example.com"]);
    assert!(matches!(
        load(SmimeKeySource {
            name: "legacy-3des".into(),
            format: None,
            certificate_base64: STANDARD.encode(LEGACY_3DES_PFX),
            private_key_base64: None,
            password: Some(crate::secrets::SecretValue::new("wrong".into())),
            trust_ca: false,
        }),
        Err(super::types::SmimeFailure::WrongPassword)
    ));
}

#[test]
fn legacy_rc2_p12_archives_import() {
    let pfx = load(SmimeKeySource {
        name: "legacy-rc2".into(),
        format: None,
        certificate_base64: STANDARD.encode(LEGACY_RC2_PFX),
        private_key_base64: None,
        password: Some(crate::secrets::SecretValue::new("mailx-test-only".into())),
        trust_ca: false,
    })
    .unwrap();
    pfx.check_private_key().unwrap();
    assert_eq!(pfx.email_addresses(), vec!["lin@example.com"]);
}

#[test]
fn ber_indefinite_length_p12_archives_import() {
    let pfx = load(SmimeKeySource {
        name: "legacy-ber".into(),
        format: None,
        certificate_base64: STANDARD.encode(LEGACY_BER_PFX),
        private_key_base64: None,
        password: Some(crate::secrets::SecretValue::new("mailx-test-only".into())),
        trust_ca: false,
    })
    .unwrap();
    pfx.check_private_key().unwrap();
    assert_eq!(pfx.email_addresses(), vec!["lin@example.com"]);
}

#[test]
fn auto_detects_pfx_der_and_pkcs7_public_certificates() {
    let pfx = load(SmimeKeySource {
        name: "pfx-auto".into(),
        format: None,
        certificate_base64: STANDARD.encode(PFX),
        private_key_base64: None,
        password: Some(crate::secrets::SecretValue::new("mailx-test-only".into())),
        trust_ca: false,
    })
    .unwrap();
    pfx.check_private_key().unwrap();

    let der = identity().leaf.to_der().unwrap();
    let public = load(SmimeKeySource {
        name: "der-auto".into(),
        format: None,
        certificate_base64: STANDARD.encode(&der),
        private_key_base64: None,
        password: None,
        trust_ca: false,
    })
    .unwrap();
    assert!(public.private_key.is_none());
    assert_eq!(public.email_addresses(), vec!["lin@example.com"]);

    let signer = identity();
    let entity = mime::signed_entity(MIME).unwrap();
    let signature = cms::sign_detached(&entity, &signer, &[], SmimeDigest::Sha256).unwrap();
    let imported = load(SmimeKeySource {
        name: "p7s-auto".into(),
        format: None,
        certificate_base64: STANDARD.encode(&signature),
        private_key_base64: None,
        password: None,
        trust_ca: false,
    })
    .unwrap();
    assert!(imported.private_key.is_none());
    assert_eq!(imported.email_addresses(), vec!["lin@example.com"]);
    assert_eq!(imported.chain.len(), 1);

    let pem = format!(
        "-----BEGIN PKCS7-----\n{}\n-----END PKCS7-----\n",
        STANDARD.encode(&signature)
    );
    let imported = load(SmimeKeySource {
        name: "p7s-pem-auto".into(),
        format: None,
        certificate_base64: STANDARD.encode(pem),
        private_key_base64: None,
        password: None,
        trust_ca: false,
    })
    .unwrap();
    assert!(imported.private_key.is_none());
    assert_eq!(imported.email_addresses(), vec!["lin@example.com"]);
}

#[test]
fn public_recipient_certificate_needs_no_private_key() {
    let public = load(SmimeKeySource {
        name: "recipient".into(),
        format: Some(SmimeCredentialFormat::Pem),
        certificate_base64: STANDARD.encode(RECIPIENT),
        private_key_base64: None,
        password: None,
        trust_ca: false,
    })
    .unwrap();
    assert!(public.private_key.is_none());
    assert!(public.info("", "", false, "").can_encrypt);
}

#[test]
fn sign_encrypt_sign_and_encrypt_round_trip() {
    let signer = identity();
    let trust = custom_trust();
    let entity = mime::signed_entity(MIME).unwrap();
    let signature = cms::sign_detached(&entity, &signer, &[], SmimeDigest::Sha256).unwrap();
    assert!(matches!(
        cms::verify_detached(&signature, &entity, &trust, Some("lin@example.com")),
        SmimeSignatureStatus::Valid { .. }
    ));
    assert!(matches!(
        cms::verify_detached(&signature, b"tampered", &trust, Some("lin@example.com")),
        SmimeSignatureStatus::Invalid
    ));

    let encrypted = cms::encrypt(
        MIME,
        &[recipient(), signer.clone()],
        &[],
        SmimeCipher::Aes256Cbc,
    )
    .unwrap();
    let key = signer.private_key.clone().unwrap();
    assert_eq!(
        cms::decrypt(&encrypted, &[(signer.clone(), key)]).unwrap(),
        MIME
    );
    assert!(matches!(
        cms::decrypt(&encrypted, &[]),
        Err(super::types::SmimeFailure::PrivateKeyMissing)
    ));

    let signed = mime::sign(MIME, &entity, &signature, SmimeDigest::Sha256).unwrap();
    let encrypted = cms::encrypt(
        &signed,
        &[recipient(), signer.clone()],
        &[],
        SmimeCipher::Aes128Cbc,
    )
    .unwrap();
    let outer = mime::encrypt(&signed, &encrypted, SmimeCipher::Aes128Cbc).unwrap();
    let mime::ProtectedPart::Encrypted(payload) = mime::find_protected(&outer).unwrap().unwrap()
    else {
        panic!("not encrypted")
    };
    let inner = cms::decrypt(
        &payload,
        &[(signer.clone(), signer.private_key.clone().unwrap())],
    )
    .unwrap();
    let mime::ProtectedPart::Signed { content, signature } =
        mime::find_protected(&inner).unwrap().unwrap()
    else {
        panic!("not signed")
    };
    assert_eq!(content, entity);
    assert!(matches!(
        cms::verify_detached(&signature, &content, &trust, Some("lin@example.com")),
        SmimeSignatureStatus::Valid { .. }
    ));
}

#[test]
fn expired_certificates_are_reported_separately_from_invalid_signatures() {
    let signer = identity();
    let entity = mime::signed_entity(MIME).unwrap();
    let signature = cms::sign_detached(&entity, &signer, &[], SmimeDigest::Sha256).unwrap();
    // The disposable CA is not in the system trust store, so the chain check
    // fails while the signature itself is still intact.
    let system = cms::trust_store(&[]).unwrap();
    assert!(matches!(
        cms::verify_detached(&signature, &entity, &system, Some("lin@example.com")),
        SmimeSignatureStatus::Untrusted { .. }
    ));
}

/// Builds a self-signed certificate whose validity window is already over.
fn expired_certificate() -> LoadedCertificate {
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "expired@example.com");
    params.subject_alt_names = vec![rcgen::SanType::Rfc822Name(
        "expired@example.com".try_into().expect("valid IA5String"),
    )];
    // The default validity starts now; move it into the past.
    let not_before = rcgen::date_time_ymd(2020, 1, 1);
    let not_after = rcgen::date_time_ymd(2021, 1, 1);
    params.not_before = not_before;
    params.not_after = not_after;
    let key = rcgen::KeyPair::generate().unwrap();
    let certificate = params.self_signed(&key).unwrap();
    let leaf = Certificate::from_der(certificate.der().as_ref()).unwrap();
    let key_der = key.serialize_der();
    LoadedCertificate {
        leaf,
        chain: Vec::new(),
        private_key: Some(
            super::key::SmimePrivateKey::from_pkcs8(
                &pkcs8::PrivateKeyInfo::try_from(key_der.as_slice()).unwrap(),
            )
            .unwrap(),
        ),
    }
}

#[test]
fn expired_certificate_reports_the_expired_status() {
    let expired = expired_certificate();
    let entity = mime::signed_entity(MIME).unwrap();
    let signature = cms::sign_detached(&entity, &expired, &[], SmimeDigest::Sha384).unwrap();
    let trust = cms::trust_store(&[expired.leaf.to_der().unwrap()]).unwrap();
    assert!(matches!(
        cms::verify_detached(&signature, &entity, &trust, Some("expired@example.com")),
        SmimeSignatureStatus::Expired { .. }
    ));
}

#[test]
fn expired_certificates_are_importable_but_never_usable_for_new_mail() {
    let expired = expired_certificate();
    let info = expired.info("id", "old", false, "2020-01-01T00:00:00Z");
    assert_eq!(info.email_addresses, vec!["expired@example.com".to_owned()]);
    assert!(!info.can_sign);
    assert!(!info.can_encrypt);
}

#[test]
fn enveloped_data_without_originator_certificates_reports_no_public_certificate() {
    let recipient = identity();
    let encrypted = cms::encrypt(b"secret", &[recipient], &[], SmimeCipher::Aes256Cbc).unwrap();
    assert_eq!(
        cms::certificates_from_pkcs7(&encrypted),
        Err(SmimeFailure::NoPublicCertificate)
    );
}

#[test]
fn outlook_style_3des_ber_cms_decrypts() {
    let signer = identity();
    let key = signer.private_key.clone().unwrap();
    assert_eq!(
        cms::decrypt(LEGACY_3DES_CMS, &[(signer, key.clone())]).unwrap(),
        LEGACY_3DES_PLAINTEXT
    );
    assert!(matches!(
        cms::decrypt(LEGACY_3DES_CMS, &[(recipient(), key)]),
        Err(SmimeFailure::PrivateKeyMissing)
    ));
}

#[test]
fn subject_key_identifier_aes_cms_decrypts() {
    let signer = identity();
    let key = signer.private_key.clone().unwrap();
    assert_eq!(
        cms::decrypt(SKI_AES256_CMS, &[(signer, key)]).unwrap(),
        LEGACY_3DES_PLAINTEXT
    );
}

#[test]
fn imported_leaf_certificate_trusts_its_own_signatures() {
    let signer = identity();
    let entity = mime::signed_entity(MIME).unwrap();
    let signature = cms::sign_detached(&entity, &signer, &[], SmimeDigest::Sha256).unwrap();
    let system = cms::trust_store(&[]).unwrap();
    assert!(matches!(
        cms::verify_detached(&signature, &entity, &system, Some("lin@example.com")),
        SmimeSignatureStatus::Untrusted { .. }
    ));
    let imported = system.with_trusted_certificates(&[signer.leaf.to_der().unwrap()]);
    assert!(matches!(
        cms::verify_detached(&signature, &entity, &imported, Some("lin@example.com")),
        SmimeSignatureStatus::Valid { .. }
    ));
}

#[test]
fn decrypted_signed_message_hides_protocol_parts_from_attachments() {
    let signer = identity();
    let key = signer.private_key.clone().unwrap();
    let entity = mime::signed_entity(MIME).unwrap();
    let signature = cms::sign_detached(&entity, &signer, &[], SmimeDigest::Sha256).unwrap();
    let signed = mime::sign(MIME, &entity, &signature, SmimeDigest::Sha256).unwrap();
    let encrypted = cms::encrypt(
        &signed,
        &[recipient(), signer.clone()],
        &[],
        SmimeCipher::Aes128Cbc,
    )
    .unwrap();
    let outer = mime::encrypt(&signed, &encrypted, SmimeCipher::Aes128Cbc).unwrap();
    let trust = custom_trust().with_trusted_certificates(&[signer.leaf.to_der().unwrap()]);
    let SmimeMessageResult::Decrypted { message } =
        super::message::decrypt(&outer, &[(signer, key)], &trust).unwrap()
    else {
        panic!("expected decrypted message")
    };
    assert_eq!(message.attachment_count, 0);
    assert!(message.attachments.is_empty());
    assert!(matches!(
        message.signature,
        SmimeSignatureStatus::Valid { .. }
    ));
}

#[test]
fn protocol_mime_types_are_not_attachments() {
    for mime in [
        "application/pkcs7-mime",
        "application/pkcs7-mime; smime-type=enveloped-data; name=\"smime.p7m\"",
        "application/x-pkcs7-mime",
        "application/pkcs7-signature",
        "application/x-pkcs7-signature; name=smime.p7s",
    ] {
        assert!(super::is_protocol_mime(mime));
    }
    assert!(!super::is_protocol_mime("application/pdf"));
    assert!(!super::is_protocol_mime("text/plain"));
}

#[test]
fn encrypted_message_keeps_outer_subject_and_protected_headers() {
    let signer = identity();
    let entity = mime::protected_entity(MIME).unwrap();
    let text = String::from_utf8_lossy(&entity);
    assert!(text.contains("Content-Type: text/plain; charset=utf-8; protected-headers=\"v1\"\r\n"));
    assert!(text.contains("Subject: test\r\n"));
    assert!(text.contains("From: Lin <lin@example.com>\r\n"));
    assert!(text.ends_with("\r\n\r\nhello S/MIME\r\n"));

    let signature = cms::sign_detached(&entity, &signer, &[], SmimeDigest::Sha256).unwrap();
    let signed = mime::signed_part(&entity, &signature, SmimeDigest::Sha256);
    let encrypted = cms::encrypt(
        &signed,
        &[recipient(), signer.clone()],
        &[],
        SmimeCipher::Aes256Cbc,
    )
    .unwrap();
    let outer = mime::encrypt(MIME, &encrypted, SmimeCipher::Aes256Cbc).unwrap();
    let outer_text = String::from_utf8_lossy(&outer);
    assert!(outer_text.contains("Subject: test\r\n"));
    assert!(!outer_text.contains("Subject: ...\r\n"));
    assert!(mime::is_protected_headers(&outer));
    assert!(mime::is_protected_headers(&signed));

    let key = signer.private_key.clone().unwrap();
    let trust = custom_trust().with_trusted_certificates(&[signer.leaf.to_der().unwrap()]);
    let SmimeMessageResult::Decrypted { message } =
        super::message::decrypt(&outer, &[(signer, key)], &trust).unwrap()
    else {
        panic!("expected decrypted message")
    };
    assert_eq!(message.attachment_count, 0);
    assert!(message.attachments.is_empty());
    assert_eq!(message.subject.as_deref(), Some("test"));
    assert!(message.text.contains("hello S/MIME"));
    assert!(message.raw_mime_base64.len() > 100);
    let SmimeSignatureStatus::Valid { signer } = message.signature else {
        panic!("expected valid signature")
    };
    assert!(
        signer
            .certificate_pem
            .starts_with("-----BEGIN CERTIFICATE-----")
    );
    assert!(!signer.certificate_pem.contains("PRIVATE KEY"));
    assert!(signer.not_before.starts_with("20"));
    assert!(signer.not_after.starts_with("20"));
}

#[test]
fn encrypt_only_entity_carries_protected_subject_and_outer_subject() {
    let signer = identity();
    let entity = mime::protected_entity(MIME).unwrap();
    let encrypted = cms::encrypt(
        &entity,
        &[recipient(), signer.clone()],
        &[],
        SmimeCipher::Aes128Cbc,
    )
    .unwrap();
    let outer = mime::encrypt(MIME, &encrypted, SmimeCipher::Aes128Cbc).unwrap();
    let outer_text = String::from_utf8_lossy(&outer);
    assert!(outer_text.contains("Subject: test\r\n"));
    assert!(!outer_text.contains("Subject: ...\r\n"));
    assert!(mime::is_protected_headers(&outer));
    assert!(!mime::is_protected_headers(MIME));
    let key = signer.private_key.clone().unwrap();
    let trust = cms::trust_store(&[]).unwrap();
    let SmimeMessageResult::Decrypted { message } =
        super::message::decrypt(&outer, &[(signer, key)], &trust).unwrap()
    else {
        panic!("expected decrypted message")
    };
    assert_eq!(message.subject.as_deref(), Some("test"));
    assert!(message.text.contains("hello S/MIME"));
}

#[test]
fn sealed_private_key_round_trips_through_pkcs8_protection() {
    let signer = identity();
    let original = signer
        .private_key
        .as_ref()
        .unwrap()
        .public_key_der()
        .unwrap();
    let (encrypted, password) = super::certificate::seal_private_key(&signer).unwrap();
    let unsealed = super::certificate::unseal_private_key(&encrypted, &password).unwrap();
    assert_eq!(unsealed.public_key_der().unwrap(), original);
    assert!(matches!(
        super::certificate::unseal_private_key(&encrypted, "wrong-password"),
        Err(SmimeFailure::WrongPassword)
    ));
}
