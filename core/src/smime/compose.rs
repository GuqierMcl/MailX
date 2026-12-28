//! Applying sign/encrypt to the final frozen MIME bytes.
use crate::AppError;

use super::certificate::LoadedCertificate;
use super::types::{MAX_SMIME_PLAINTEXT_BYTES, SmimeFailure, SmimeSendMode, SmimeSendOptions};
use super::{cms, mime};

/// An already unlocked identity (private key in memory only for this send).
pub(crate) struct SignerMaterial {
    pub identity: LoadedCertificate,
    pub chain: Vec<Vec<u8>>,
}

pub(crate) struct RecipientMaterial {
    pub certificate: LoadedCertificate,
}

pub(crate) fn protect(
    mime: &[u8],
    options: &SmimeSendOptions,
    signer: &SignerMaterial,
    recipients: &[RecipientMaterial],
) -> Result<Vec<u8>, AppError> {
    if mime.len() > MAX_SMIME_PLAINTEXT_BYTES * 2 {
        return Err(failure(SmimeFailure::DecryptFailed));
    }
    let identity = &signer.identity;
    identity.check_private_key().map_err(failure)?;
    let signing = matches!(
        options.mode,
        SmimeSendMode::Sign | SmimeSendMode::SignAndEncrypt
    );
    let encrypting = matches!(
        options.mode,
        SmimeSendMode::Encrypt | SmimeSendMode::SignAndEncrypt
    );
    let result = (|| {
        // Sign-only emits a complete multipart/signed message. When encrypting,
        // the CMS payload is a MIME entity (never full RFC 5322 headers): with
        // signing it is the multipart/signed entity whose signed part carries
        // protected headers; without signing it is the content entity itself.
        let signed = if signing {
            let entity = if encrypting {
                mime::protected_entity(mime)?
            } else {
                mime::signed_entity(mime)?
            };
            let signature = cms::sign_detached(&entity, identity, &signer.chain, options.digest)?;
            if encrypting {
                mime::signed_part(&entity, &signature, options.digest)
            } else {
                mime::sign(mime, &entity, &signature, options.digest)?
            }
        } else {
            Vec::new()
        };
        if encrypting {
            if recipients.is_empty() {
                return Err(SmimeFailure::RecipientCertificateMissing {
                    address: String::new(),
                });
            }
            // Encrypt to every addressed recipient and to the sender so the
            // Sent copy remains readable. Only the public certificate of the
            // sender is embedded; its private key stays in the signer.
            let sender_certificate = LoadedCertificate {
                leaf: identity.leaf.clone(),
                chain: identity.chain.clone(),
                private_key: None,
            };
            let certificates = recipients
                .iter()
                .map(|recipient| recipient.certificate.clone())
                .chain(std::iter::once(sender_certificate))
                .collect::<Vec<_>>();
            let payload = if signing {
                signed
            } else {
                mime::protected_entity(mime)?
            };
            let encrypted = cms::encrypt(&payload, &certificates, &signer.chain, options.cipher)?;
            Ok(mime::encrypt(mime, &encrypted, options.cipher)?)
        } else {
            Ok(signed)
        }
    })();
    result.map_err(failure)
}

/// Maps failures of the outgoing protection path. Unlike the read path, a
/// missing identity key here means the selected signing identity is unusable,
/// so it stays an invalid-certificate error rather than "no decryption key".
pub(crate) fn failure(error: SmimeFailure) -> AppError {
    let code = match error {
        SmimeFailure::WrongPassword => crate::ErrorCode::SmimeWrongPassword,
        SmimeFailure::NoPublicCertificate => crate::ErrorCode::SmimeNoPublicCertificate,
        SmimeFailure::CertificateMissing
        | SmimeFailure::PrivateKeyMissing
        | SmimeFailure::PrivateKeyMismatch
        | SmimeFailure::CertificateExpired
        | SmimeFailure::CertificateUntrusted
        | SmimeFailure::CertificateInvalid => crate::ErrorCode::SmimeCertificateInvalid,
        SmimeFailure::RecipientCertificateMissing { .. } => {
            crate::ErrorCode::SmimeRecipientCertificateMissing
        }
        _ => crate::ErrorCode::SmimeFailed,
    };
    AppError::new(code)
}
