//! Decrypted HTML served to the isolated reader (docs/architecture/openpgp.md).
use pgp::types::Password;

use super::decrypt_tests::Fixture;
use crate::mail::BodySource;
use crate::mail::render::EmbeddedImage;
use crate::openpgp::compose::{self, Protection, Recipients};
use crate::openpgp::tests::armored_secret;
use crate::openpgp::{
    self, DeleteOpenPgpKeyRequest, OpenPgpKeyAlgorithm, OpenPgpMessageResult, manage,
};
use crate::{ErrorCode, MailxCore, SupportedLocale};

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

/// An HTML message with an inline image and a link, as the MIME builder
/// would produce it, before protection.
fn html_message() -> Vec<u8> {
    format!(
        "From: fixture@example.invalid\r\nTo: lin@example.com\r\nSubject: Plans\r\n\
         Message-ID: <html@example.invalid>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/related; boundary=\"rel\"\r\n\r\n\
         --rel\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <p>Secret <b>plan</b> <a href=\"https://example.org/plan\">details</a></p>\
         <img src=\"cid:chart@x\" alt=\"chart\">\r\n\
         --rel\r\nContent-Type: image/png\r\nContent-ID: <chart@x>\r\n\
         Content-Disposition: inline; filename=\"chart.png\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--rel--\r\n"
    )
    .into_bytes()
}

/// One stored, encrypted and signed HTML message with its key imported, and
/// the key's fingerprint.
fn fixture() -> (Fixture, String) {
    fixture_of(&html_message())
}

fn fixture_of(message: &[u8]) -> (Fixture, String) {
    let key = manage::generate(
        "Lin <lin@example.com>",
        OpenPgpKeyAlgorithm::Curve25519,
        None,
        chrono::Utc::now().timestamp(),
    )
    .unwrap();
    let public = openpgp::clean(key.to_public_key()).unwrap();
    let raw = compose::protect(
        message,
        &Protection {
            signer: Some((&key, Password::empty())),
            encrypt: Some(Recipients {
                visible: vec![&public],
                hidden: Vec::new(),
            }),
            now: chrono::Utc::now().timestamp(),
        },
    )
    .unwrap();
    let fx = super::decrypt_tests::fixture(&[&raw]);
    fx.import(&armored_secret(&key), None);
    (fx, openpgp::fingerprint_hex(&public))
}

#[test]
fn decrypted_html_and_its_images_reach_the_isolated_reader() {
    let (fx, fingerprint) = fixture();
    let OpenPgpMessageResult::Decrypted { message } = fx
        ._runtime
        .block_on(fx.core.openpgp_decrypt_message(fx.ids[0].clone()))
        .unwrap()
    else {
        panic!("decrypted message expected");
    };
    assert!(message.has_html);
    assert!(message.text.contains("Secret plan"));

    let binding = fx
        ._runtime
        .block_on(fx.core.prepare_openpgp_body(fx.ids[0].clone()))
        .unwrap();
    assert_eq!(binding.email_id(), fx.ids[0]);
    let html = fx
        ._runtime
        .block_on(fx.core.openpgp_body_document(binding.clone()))
        .unwrap();
    assert!(html.contains("<b>plan</b>"));
    // Links and images are slots the host binds.
    assert!(html.contains("data-mailx-link"), "{html}");
    assert!(html.contains("data-mailx-cid"), "{html}");
    let links = fx
        ._runtime
        .block_on(fx.core.openpgp_body_links(binding.clone()))
        .unwrap();
    assert_eq!(links, vec!["https://example.org/plan".to_owned()]);
    let image = fx
        ._runtime
        .block_on(
            fx.core
                .openpgp_body_part(binding.clone(), "chart@x".to_owned()),
        )
        .unwrap();
    assert_eq!(image.mime_type, "image/png");
    assert!(
        fx._runtime
            .block_on(
                fx.core
                    .openpgp_body_part(binding.clone(), "other@x".to_owned())
            )
            .is_err()
    );

    // Deleting the key closes the open document.
    fx.core
        .openpgp_delete_key(DeleteOpenPgpKeyRequest {
            fingerprint: fingerprint.clone(),
            confirm_secret: true,
        })
        .unwrap();
    let error = fx
        ._runtime
        .block_on(fx.core.openpgp_body_document(binding))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
}

#[test]
fn a_decrypted_picture_too_large_to_show_is_explained_and_can_be_saved() {
    let picture = MailxCore::body_test_png(6000, 6100);
    let (fx, _) = fixture_of(
        &[
            b"From: fixture@example.invalid\r\nTo: lin@example.com\r\n".as_slice(),
            &MailxCore::body_test_picture(&picture),
        ]
        .concat(),
    );
    fx._runtime.block_on(async {
        let binding = fx
            .core
            .prepare_openpgp_body(fx.ids[0].clone())
            .await
            .unwrap();
        let source = BodySource::from(binding);
        let html = source.document(&fx.core).await.unwrap();
        let shown = source
            .explain_oversized_images(&fx.core, html, SupportedLocale::En, true)
            .await;
        assert!(shown.contains("Picture below"), "{shown}");
        assert!(
            shown.contains("Image resolution is too high to preview"),
            "{shown}"
        );
        let original = source
            .oversized_image(
                &fx.core,
                EmbeddedImage::ContentId("picture@example.invalid".into()),
            )
            .await
            .unwrap();
        assert_eq!(original.bytes, picture);
    });
}

#[test]
fn messages_that_are_not_pgp_mime_have_no_isolated_body() {
    let (fx, fingerprint) = fixture();
    fx.core
        .openpgp_delete_key(DeleteOpenPgpKeyRequest {
            fingerprint: fingerprint.clone(),
            confirm_secret: true,
        })
        .unwrap();
    // Without the key there is nothing to show.
    let error = fx
        ._runtime
        .block_on(fx.core.prepare_openpgp_body(fx.ids[0].clone()))
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::NotFound);
}
