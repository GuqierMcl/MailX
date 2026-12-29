//! Sending signed and encrypted mail end to end through the queue
//! (docs/architecture/openpgp.md).
use super::tests::{Fx, fixture, id};
use crate::openpgp::{
    self, GenerateOpenPgpKeyRequest, ImportOpenPgpKeysRequest, OpenPgpKeyAlgorithm,
    OpenPgpKeySource, OpenPgpSendOptions, OpenPgpSignatureStatus, SetOpenPgpSenderDefaultsRequest,
    manage, message,
};
use crate::secrets::SecretStore;
use crate::send::types::Caller;
use crate::{Draft, ErrorCode, QueueSendRequest};

fn request(draft: &Draft, options: OpenPgpSendOptions) -> QueueSendRequest {
    QueueSendRequest {
        draft_id: draft.id.clone(),
        expected_revision: draft.revision,
        client_mutation_id: id(),
        scheduled_at: None,
        watch_reply_until: None,
        openpgp: Some(options),
        smime: None,
    }
}

const BOTH: OpenPgpSendOptions = OpenPgpSendOptions {
    encrypt: true,
    sign: true,
};

/// A key for the draft's recipient `li@example.org`, imported as public only.
fn import_recipient(fx: &Fx) -> pgp::composed::SignedSecretKey {
    let key = manage::generate(
        "Li <li@example.org>",
        OpenPgpKeyAlgorithm::Curve25519,
        None,
        chrono::Utc::now().timestamp(),
    )
    .unwrap();
    let text = openpgp::tests::armored_public(&key);
    fx.core
        .openpgp_import(ImportOpenPgpKeysRequest {
            source: OpenPgpKeySource::Armored { text },
            fingerprints: vec![openpgp::fingerprint_hex(&key.to_public_key())],
            passphrase: None,
        })
        .unwrap();
    key
}

/// The list preview and attachment count stored with a queued item.
fn stored_preview(fx: &Fx, id: &str) -> (String, i64) {
    fx.core
        .with_accounts_for_test(|service| service.outbox_preview_for_test(id))
}

fn own_key(fx: &Fx) -> String {
    fx.core
        .openpgp_generate_key(GenerateOpenPgpKeyRequest {
            address: "lin@example.com".into(),
            name: "Lin".into(),
            algorithm: OpenPgpKeyAlgorithm::Curve25519,
            expires_in_days: None,
        })
        .unwrap()
        .fingerprint
}

fn sender_public(fx: &Fx, fingerprint: &str) -> pgp::composed::SignedPublicKey {
    let armored = fx.core.openpgp_export_public_key(fingerprint).unwrap();
    openpgp::parse_keys(armored.as_bytes())
        .unwrap()
        .0
        .remove(0)
        .public
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_message_is_frozen_encrypted_signed_and_without_a_preview() {
    let fx = fixture();
    let (port, _seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    let sender = own_key(&fx);
    let recipient = import_recipient(&fx);

    let item = fx
        .core
        .queue_send(Caller::Composer, request(&draft, BOTH), 30)
        .unwrap();
    assert_eq!(stored_preview(&fx, &item.id), ("".to_owned(), 0));
    let mime = fx.core.outbox_mime_for_tests(&item.id);
    let text = String::from_utf8_lossy(&mime);
    assert!(text.contains("Subject: ...\r\n"));
    assert!(!text.contains("hello"));

    let payload = message::find_encrypted(&mime).unwrap().payload;
    let protection = openpgp::new_protection_passphrase();
    let stored = openpgp::reprotect(recipient, None, &protection).unwrap();
    let decrypted = message::decrypt(
        &payload,
        &[(stored, protection)],
        &[sender_public(&fx, &sender)],
        chrono::Utc::now().timestamp(),
    )
    .unwrap();
    assert!(matches!(
        decrypted.signature,
        OpenPgpSignatureStatus::Verified { ref fingerprint, .. } if *fingerprint == sender
    ));
    assert_eq!(
        message::protected_subject(&decrypted.data).as_deref(),
        Some("hi")
    );
    assert!(String::from_utf8_lossy(&decrypted.data).contains("hello"));

    // The Sent copy (the same bytes) opens with the sender's own key.
    let recipients = message::recipients(&payload).unwrap();
    let (secret, secret_ref) = fx
        .core
        .with_accounts_for_test(|service| service.openpgp_secret_for_test(&sender))
        .unwrap();
    let own = openpgp::secret_from_bytes(&secret).unwrap();
    assert!(recipients.includes(&own));
    let passphrase = fx.secrets.get(&secret_ref).unwrap().unwrap();
    message::decrypt(
        &payload,
        &[(own, passphrase)],
        &[],
        chrono::Utc::now().timestamp(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_message_keeps_its_text_and_verifies() {
    let fx = fixture();
    let (port, _seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    let sender = own_key(&fx);
    let item = fx
        .core
        .queue_send(
            Caller::Composer,
            request(
                &draft,
                OpenPgpSendOptions {
                    encrypt: false,
                    sign: true,
                },
            ),
            30,
        )
        .unwrap();
    let (preview, attachments) = stored_preview(&fx, &item.id);
    assert!(preview.contains("hello"), "{preview}");
    // The signature is not counted as an attachment.
    assert_eq!(attachments, 0);
    let mime = fx.core.outbox_mime_for_tests(&item.id);
    let signed = message::find_signed(&mime).unwrap();
    assert!(matches!(
        message::verify_signed(
            &signed,
            &[sender_public(&fx, &sender)],
            chrono::Utc::now().timestamp()
        ),
        OpenPgpSignatureStatus::Verified { .. }
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_queued_when_a_key_is_missing() {
    let fx = fixture();
    let (port, _seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);

    // No personal key yet.
    let error = fx
        .core
        .queue_send(Caller::Composer, request(&draft, BOTH), 30)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::OpenPgpSenderKeyMissing);

    // A personal key, but the recipient has none: never sent in plain text.
    own_key(&fx);
    let error = fx
        .core
        .queue_send(Caller::Composer, request(&draft, BOTH), 30)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::OpenPgpRecipientKeyMissing);
    assert!(fx.core.list_outbox(None, true).unwrap().is_empty());

    // The draft is still editable and sendable once the key is there.
    import_recipient(&fx);
    fx.core
        .queue_send(Caller::Composer, request(&draft, BOTH), 30)
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replay_with_other_protection_is_a_conflict() {
    let fx = fixture();
    let (port, _seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let draft = fx.draft(&account);
    own_key(&fx);
    let signed = request(
        &draft,
        OpenPgpSendOptions {
            encrypt: false,
            sign: true,
        },
    );
    fx.core
        .queue_send(Caller::Composer, signed.clone(), 30)
        .unwrap();
    let mut plain = signed;
    plain.openpgp = None;
    assert_eq!(
        fx.core
            .queue_send(Caller::Composer, plain, 30)
            .unwrap_err()
            .code,
        ErrorCode::IdempotencyConflict
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_composer_learns_keys_and_defaults() {
    let fx = fixture();
    let (port, _seen) = fx.server(|_| {}).await;
    let account = fx.account("lin@example.com", port);
    let status = |recipients: &[&str]| {
        fx.core
            .openpgp_compose_status(crate::openpgp::OpenPgpComposeStatusRequest {
                account_id: account.id.clone(),
                sender_address: None,
                recipients: recipients.iter().map(|r| (*r).to_owned()).collect(),
            })
            .unwrap()
    };
    let before = status(&["Li@Example.org", "nobody@example.org"]);
    assert!(before.sender_key.is_none());
    assert!(before.recipients.iter().all(|r| r.fingerprint.is_none()));

    let sender = own_key(&fx);
    let recipient = import_recipient(&fx);
    fx.core
        .openpgp_set_sender_defaults(SetOpenPgpSenderDefaultsRequest {
            address: "lin@example.com".into(),
            encrypt_by_default: true,
            sign_by_default: true,
        })
        .unwrap();
    let after = status(&["Li@Example.org", "nobody@example.org", "li@example.org"]);
    assert_eq!(after.sender_key.as_deref(), Some(sender.as_str()));
    assert!(after.encrypt_by_default && after.sign_by_default);
    assert_eq!(after.recipients.len(), 2);
    assert_eq!(after.recipients[0].address, "li@example.org");
    assert_eq!(
        after.recipients[0].fingerprint.as_deref(),
        Some(openpgp::fingerprint_hex(&recipient.to_public_key()).as_str())
    );
    assert!(after.recipients[1].fingerprint.is_none());

    // Defaults need a personal key.
    let error = fx
        .core
        .openpgp_set_sender_defaults(SetOpenPgpSenderDefaultsRequest {
            address: "other@example.com".into(),
            encrypt_by_default: true,
            sign_by_default: false,
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Validation);
}
