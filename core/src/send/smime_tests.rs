//! S/MIME protection through the durable sending queue.
use super::tests::{Fx, fixture, id};
use crate::openpgp::OpenPgpSendOptions;
use crate::send::types::Caller;
use crate::smime::{
    ImportSmimeCertificateRequest, SmimeCredentialFormat, SmimeDigest, SmimeKeySource,
    SmimeSendMode, SmimeSendOptions,
};
use crate::{Draft, ErrorCode, QueueSendRequest};
use base64::{Engine, engine::general_purpose::STANDARD};

const IDENTITY: &[u8] = include_bytes!("../smime/fixtures/identity-chain.pem");
const RECIPIENT: &[u8] = include_bytes!("../smime/fixtures/recipient.pem");
const CA: &[u8] = include_bytes!("../smime/fixtures/ca.pem");

fn source(bytes: &[u8], name: &str, trust_ca: bool) -> SmimeKeySource {
    SmimeKeySource {
        name: name.into(),
        format: Some(SmimeCredentialFormat::Pem),
        certificate_base64: STANDARD.encode(bytes),
        private_key_base64: None,
        password: None,
        trust_ca,
    }
}

fn import_identity(fx: &Fx) {
    fx.core
        .smime_import_certificate(ImportSmimeCertificateRequest {
            source: source(IDENTITY, "Lin", false),
        })
        .unwrap();
}

fn import_recipient(fx: &Fx) {
    fx.core
        .smime_import_certificate(ImportSmimeCertificateRequest {
            source: source(RECIPIENT, "Li", false),
        })
        .unwrap();
    fx.core
        .smime_import_certificate(ImportSmimeCertificateRequest {
            source: source(CA, "Test CA", true),
        })
        .unwrap();
}

/// A recipient certificate for li@example.org whose validity window is over.
fn expired_recipient_pem() -> Vec<u8> {
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "Old Li");
    params.subject_alt_names = vec![rcgen::SanType::Rfc822Name(
        "li@example.org".try_into().expect("valid IA5String"),
    )];
    params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    params.not_after = rcgen::date_time_ymd(2021, 1, 1);
    let key = rcgen::KeyPair::generate().unwrap();
    params.self_signed(&key).unwrap().pem().into_bytes()
}

fn request(draft: &Draft, mode: SmimeSendMode, digest: SmimeDigest) -> QueueSendRequest {
    QueueSendRequest {
        draft_id: draft.id.clone(),
        expected_revision: draft.revision,
        client_mutation_id: id(),
        scheduled_at: None,
        watch_reply_until: None,
        openpgp: None,
        smime: Some(SmimeSendOptions {
            mode,
            identity_id: String::new(),
            digest,
            cipher: crate::smime::SmimeCipher::Aes256Cbc,
        }),
    }
}

fn with_identity(mut request: QueueSendRequest, identity: &str) -> QueueSendRequest {
    request.smime.as_mut().unwrap().identity_id = identity.into();
    request
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_encrypt_and_sign_then_encrypt_are_frozen_into_the_queue() {
    for mode in [
        SmimeSendMode::Sign,
        SmimeSendMode::Encrypt,
        SmimeSendMode::SignAndEncrypt,
    ] {
        let fx = fixture();
        let (port, _seen) = fx.server(|_| {}).await;
        let account = fx.account("lin@example.com", port);
        let draft = fx.draft(&account);
        import_identity(&fx);
        import_recipient(&fx);
        let identity = fx
            .core
            .smime_state()
            .unwrap()
            .into_iter()
            .find(|row| row.has_private_key)
            .unwrap()
            .id;
        let item = fx
            .core
            .queue_send(
                Caller::Composer,
                with_identity(request(&draft, mode, SmimeDigest::Sha384), &identity),
                30,
            )
            .unwrap();
        let mime = fx.core.outbox_mime_for_tests(&item.id);
        let text = String::from_utf8_lossy(&mime);
        match mode {
            SmimeSendMode::Sign => {
                assert!(text.contains("multipart/signed"));
                assert!(text.contains("micalg=sha-384"));
                assert!(text.contains("hello"));
            }
            SmimeSendMode::Encrypt | SmimeSendMode::SignAndEncrypt => {
                assert!(text.contains("application/pkcs7-mime"));
                assert!(text.contains("smime-type=\"enveloped-data\""));
                assert!(!text.contains("hello"));
                assert_eq!(fx.core.with_accounts_for_test(|service| service.outbox_preview_for_test(&item.id)), ("".into(), 0));
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_certificates_and_mixed_protection_never_queue_plaintext() {
    let fx = fixture();
    let (port, _seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    let request = request(&draft, SmimeSendMode::Encrypt, SmimeDigest::Sha256);
    assert_eq!(
        fx.core
            .queue_send(Caller::Composer, request.clone(), 30)
            .unwrap_err()
            .code,
        ErrorCode::SmimeCertificateInvalid
    );
    import_identity(&fx);
    let identity = fx
        .core
        .smime_state()
        .unwrap()
        .into_iter()
        .find(|row| row.has_private_key)
        .unwrap()
        .id;
    let request = with_identity(request, &identity);
    assert_eq!(
        fx.core
            .queue_send(Caller::Composer, request.clone(), 30)
            .unwrap_err()
            .code,
        ErrorCode::SmimeRecipientCertificateMissing
    );
    let mut mixed = request.clone();
    mixed.openpgp = Some(OpenPgpSendOptions {
        encrypt: true,
        sign: true,
    });
    assert_eq!(
        fx.core
            .queue_send(Caller::Composer, mixed, 30)
            .unwrap_err()
            .code,
        ErrorCode::Validation
    );
    assert!(fx.core.list_outbox(None, true).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_protection_on_idempotent_replay_is_a_conflict() {
    let fx = fixture();
    let (port, _seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    import_identity(&fx);
    let identity = fx
        .core
        .smime_state()
        .unwrap()
        .into_iter()
        .find(|row| row.has_private_key)
        .unwrap()
        .id;
    let signed = with_identity(
        request(&draft, SmimeSendMode::Sign, SmimeDigest::Sha256),
        &identity,
    );
    fx.core
        .queue_send(Caller::Composer, signed.clone(), 30)
        .unwrap();
    let mut changed = signed;
    changed.smime.as_mut().unwrap().digest = SmimeDigest::Sha512;
    assert_eq!(
        fx.core
            .queue_send(Caller::Composer, changed, 30)
            .unwrap_err()
            .code,
        ErrorCode::IdempotencyConflict
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_expired_recipient_certificate_does_not_shadow_a_valid_one() {
    for expired_last in [false, true] {
        let fx = fixture();
        let (port, _seen) = fx.server(|_| {}).await;
        let account = fx.account("lin@example.com", port);
        let draft = fx.draft(&account);
        import_identity(&fx);
        let identity = fx
            .core
            .smime_state()
            .unwrap()
            .into_iter()
            .find(|row| row.has_private_key)
            .unwrap()
            .id;

        let import_expired = |name: &str| {
            fx.core
                .smime_import_certificate(ImportSmimeCertificateRequest {
                    source: source(&expired_recipient_pem(), name, false),
                })
                .unwrap()
        };
        let import_valid = || {
            fx.core
                .smime_import_certificate(ImportSmimeCertificateRequest {
                    source: source(RECIPIENT, "Li", false),
                })
                .unwrap()
        };
        // Import order controls which certificate has the newest created_at;
        // created_at resolution is coarse enough to need a small gap.
        let (valid, expired) = if expired_last {
            let valid = import_valid();
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            let expired = import_expired("Old Li newest");
            (valid, expired)
        } else {
            let expired = import_expired("Old Li");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            let valid = import_valid();
            (valid, expired)
        };
        assert_eq!(valid.email_addresses, vec!["li@example.org".to_owned()]);
        assert_eq!(expired.email_addresses, vec!["li@example.org".to_owned()]);
        assert!(!expired.can_encrypt);

        let status = fx
            .core
            .smime_compose_status(&account.id, None, &["li@example.org".into()])
            .unwrap();
        assert_eq!(status.recipients.len(), 1);
        assert!(status.recipients[0].can_encrypt);
        assert_eq!(
            status.recipients[0].certificate_id.as_deref(),
            Some(valid.id.as_str())
        );
        fx.core
            .queue_send(
                Caller::Composer,
                with_identity(
                    request(&draft, SmimeSendMode::Encrypt, SmimeDigest::Sha256),
                    &identity,
                ),
                30,
            )
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_recipient_certificate_alone_is_not_encryptable() {
    let fx = fixture();
    let (port, _seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    import_identity(&fx);
    let identity = fx
        .core
        .smime_state()
        .unwrap()
        .into_iter()
        .find(|row| row.has_private_key)
        .unwrap()
        .id;
    fx.core
        .smime_import_certificate(ImportSmimeCertificateRequest {
            source: source(&expired_recipient_pem(), "Old Li", false),
        })
        .unwrap();
    let status = fx
        .core
        .smime_compose_status(&account.id, None, &["li@example.org".into()])
        .unwrap();
    assert!(!status.recipients[0].can_encrypt);
    assert_eq!(status.recipients[0].certificate_id, None);
    assert_eq!(
        fx.core
            .queue_send(
                Caller::Composer,
                with_identity(
                    request(&draft, SmimeSendMode::Encrypt, SmimeDigest::Sha256),
                    &identity,
                ),
                30,
            )
            .unwrap_err()
            .code,
        ErrorCode::SmimeRecipientCertificateMissing
    );
}
