use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::STANDARD};
use openssl::{
    asn1::Asn1Time,
    pkey::PKey,
    rsa::Rsa,
    x509::{
        X509, X509NameBuilder,
        extension::SubjectAlternativeName,
        store::{X509Store, X509StoreBuilder},
    },
};

use super::certificate::LoadedCertificate;
use super::types::{
    SmimeCipher, SmimeCredentialFormat, SmimeDigest, SmimeKeySource, SmimeSignatureStatus,
};
use super::{cms, mime};

const PEM: &[u8] = include_bytes!("fixtures/identity-chain.pem");
const PFX: &[u8] = include_bytes!("fixtures/identity.pfx");
const CA: &[u8] = include_bytes!("fixtures/ca.pem");
const RECIPIENT: &[u8] = include_bytes!("fixtures/recipient.pem");

fn identity() -> LoadedCertificate {
    load(SmimeKeySource {
        name: "test".into(),
        format: SmimeCredentialFormat::Pem,
        certificate_base64: STANDARD.encode(PEM),
        private_key_base64: None,
        password: None,
        trust_ca: false,
    })
    .unwrap()
}

fn recipient() -> LoadedCertificate {
    let certificate = X509::from_pem(RECIPIENT).unwrap();
    LoadedCertificate {
        leaf: certificate.clone(),
        chain: Vec::new(),
        private_key: None,
    }
}

fn load(source: SmimeKeySource) -> Result<LoadedCertificate, super::types::SmimeFailure> {
    super::certificate::load(&source)
}

fn custom_trust() -> X509Store {
    cms::trust_store(&[X509::from_pem(CA).unwrap().to_der().unwrap()]).unwrap()
}

const MIME: &[u8] = b"From: Lin <lin@example.com>\r\nTo: Li <li@example.org>\r\nSubject: test\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nhello S/MIME\r\n";

#[test]
fn pem_pfx_and_private_key_matching_work() {
    let pem = identity();
    pem.check_private_key().unwrap();
    assert_eq!(pem.email_addresses(), vec!["lin@example.com"]);
    let pfx = load(SmimeKeySource {
        name: "pfx".into(),
        format: SmimeCredentialFormat::Pfx,
        certificate_base64: STANDARD.encode(PFX),
        private_key_base64: None,
        password: Some(crate::secrets::SecretValue::new("mailx-test-only".into())),
        trust_ca: false,
    })
    .unwrap();
    pfx.check_private_key().unwrap();
    assert!(
        load(SmimeKeySource {
            name: "pfx".into(),
            format: SmimeCredentialFormat::Pfx,
            certificate_base64: STANDARD.encode(PFX),
            private_key_base64: None,
            password: Some(crate::secrets::SecretValue::new("wrong".into())),
            trust_ca: false,
        })
        .is_err()
    );
}

#[test]
fn public_recipient_certificate_needs_no_private_key() {
    let public = load(SmimeKeySource {
        name: "recipient".into(),
        format: SmimeCredentialFormat::Pem,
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
        Err(super::types::SmimeFailure::DecryptFailed)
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
fn untrusted_and_expired_are_distinguished_from_invalid_signatures() {
    let signer = identity();
    let entity = mime::signed_entity(MIME).unwrap();
    let signature = cms::sign_detached(&entity, &signer, &[], SmimeDigest::Sha256).unwrap();
    let system = cms::trust_store(&[]).unwrap();
    assert!(matches!(
        cms::verify_detached(&signature, &entity, &system, Some("lin@example.com")),
        SmimeSignatureStatus::Untrusted { .. }
    ));

    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "expired@example.com")
        .unwrap();
    let name = name.build();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut san = SubjectAlternativeName::new();
    san.email("expired@example.com");
    // SAN is required for the sender-identity check.
    let mut builder = X509::builder().unwrap();
    let context = builder.x509v3_context(None, None);
    let extension = san.build(&context).unwrap();
    builder.set_version(2).unwrap();
    builder.set_subject_name(&name).unwrap();
    builder.set_issuer_name(&name).unwrap();
    builder.set_pubkey(&key).unwrap();
    builder
        .set_not_before(&Asn1Time::from_unix(now - 7200).unwrap())
        .unwrap();
    builder
        .set_not_after(&Asn1Time::from_unix(now - 3600).unwrap())
        .unwrap();
    builder.append_extension(extension).unwrap();
    builder
        .sign(&key, openssl::hash::MessageDigest::sha256())
        .unwrap();
    let expired = LoadedCertificate {
        leaf: builder.build(),
        chain: Vec::new(),
        private_key: Some(key),
    };
    let mut trust_builder = X509StoreBuilder::new().unwrap();
    trust_builder.add_cert(expired.leaf.clone()).unwrap();
    let signature = cms::sign_detached(&entity, &expired, &[], SmimeDigest::Sha384).unwrap();
    assert!(matches!(
        cms::verify_detached(
            &signature,
            &entity,
            &trust_builder.build(),
            Some("expired@example.com")
        ),
        SmimeSignatureStatus::Expired { .. }
    ));
}
