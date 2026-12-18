//! Applying sign/encrypt to the final frozen MIME bytes.
use crate::AppError;

use super::certificate::LoadedCertificate;
use super::types::{MAX_SMIME_PLAINTEXT_BYTES, SmimeFailure, SmimeSendOptions};
use super::{cms, mime};

pub(crate) struct SignerMaterial {
    pub identity: LoadedCertificate,
    pub encrypted_key: Vec<u8>,
    pub protection_password: crate::secrets::SecretValue,
    pub chain: Vec<Vec<u8>>,
}

impl SignerMaterial {
    pub fn unlocked(&self) -> Result<PKeyAlias, SmimeFailure> {
        let key = super::certificate::unseal_private_key(
            &self.encrypted_key,
            self.protection_password.expose_secret(),
        )?;
        let mut identity = self.identity.clone();
        identity.private_key = Some(key);
        identity.check_private_key()?;
        Ok(PKeyAlias(identity))
    }
}

pub(crate) struct PKeyAlias(pub(crate) LoadedCertificate);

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
    let identity = signer.unlocked().map_err(failure)?;
    let result = (|| {
        let mut output = mime.to_vec();
        if matches!(
            options.mode,
            super::types::SmimeSendMode::Sign | super::types::SmimeSendMode::SignAndEncrypt
        ) {
            let entity = mime::signed_entity(mime)?;
            let signature =
                cms::sign_detached(&entity, &identity.0, &signer.chain, options.digest)?;
            output = mime::sign(mime, &entity, &signature, options.digest)?;
        }
        if matches!(
            options.mode,
            super::types::SmimeSendMode::Encrypt | super::types::SmimeSendMode::SignAndEncrypt
        ) {
            if recipients.is_empty() {
                return Err(SmimeFailure::RecipientCertificateMissing {
                    address: String::new(),
                });
            }
            // Encrypt to every addressed recipient and to the sender so the
            // Sent copy remains readable. Duplicates are harmless to CMS.
            let certificates = recipients
                .iter()
                .map(|recipient| recipient.certificate.clone())
                .chain(std::iter::once(identity.0.clone()))
                .collect::<Vec<_>>();
            let encrypted = cms::encrypt(&output, &certificates, &signer.chain, options.cipher)?;
            output = mime::encrypt(&output, &encrypted, options.cipher)?;
        }
        Ok(output)
    })();
    result.map_err(failure)
}

pub(crate) fn failure(error: SmimeFailure) -> AppError {
    let code = match error {
        SmimeFailure::WrongPassword => crate::ErrorCode::SmimeWrongPassword,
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
