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
        format: SmimeCredentialFormat::Pem,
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

fn request(draft: &Draft, mode: SmimeSendMode, digest: SmimeDigest) -> QueueSendRequest {
    QueueSendRequest {
        draft_id: draft.id.clone(),
        expected_revision: draft.revision,
        client_mutation_id: id(),
        scheduled_at: None,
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
