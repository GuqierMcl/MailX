//! S/MIME application service: import, selection, verification and in-memory
//! decryption. No RPC returns private key bytes or its protection password.
use der::{Decode, Encode, EncodePem};

use crate::secrets::SecretValue;
use crate::smime::{
    self, ImportSmimeCertificateRequest, SmimeCertificate, SmimeCertificateInfo,
    SmimeComposeStatus, SmimeFailure, SmimeMessageResult,
};
use crate::storage::smime::SmimeCertificateRow;
use crate::{AppError, ErrorCode, MailxCore};

fn error(failure: SmimeFailure) -> AppError {
    let code = match failure {
        SmimeFailure::WrongPassword => ErrorCode::SmimeWrongPassword,
        SmimeFailure::NoPublicCertificate => ErrorCode::SmimeNoPublicCertificate,
        // Reading a message has no usable private key for any recipient: the
        // caller needs to import the matching identity, not fix a file format.
        SmimeFailure::PrivateKeyMissing => ErrorCode::SmimePrivateKeyMissing,
        SmimeFailure::CertificateMissing
        | SmimeFailure::PrivateKeyMismatch
        | SmimeFailure::CertificateExpired
        | SmimeFailure::CertificateUntrusted
        | SmimeFailure::CertificateInvalid => ErrorCode::SmimeCertificateInvalid,
        SmimeFailure::RecipientCertificateMissing { .. } => {
            ErrorCode::SmimeRecipientCertificateMissing
        }
        _ => ErrorCode::SmimeFailed,
    };
    AppError::new(code)
}

impl MailxCore {
    pub fn smime_state(&self) -> Result<Vec<SmimeCertificateInfo>, AppError> {
        self.accounts()?.smime_state()
    }

    pub fn smime_import_certificate(
        &self,
        request: ImportSmimeCertificateRequest,
    ) -> Result<SmimeCertificateInfo, AppError> {
        let source = request.source;
        let name = source.name.trim().chars().take(120).collect::<String>();
        if name.is_empty() || name.contains(['\r', '\n', '\0']) {
            return Err(AppError::validation("source.name"));
        }
        let certificate = smime::load(&source).map_err(error)?;
        if source.trust_ca {
            smime::cms::validate_trust_anchor(&certificate.leaf).map_err(error)?;
        }
        // Expired certificates are importable so historical signed mail can
        // still be verified and old encodings remain visible. `info()` marks
        // them as `can_sign = false` / `can_encrypt = false`, and compose status
        // therefore never selects them for new mail.
        let leaf_der = certificate
            .leaf
            .to_der()
            .map_err(|_| error(SmimeFailure::CertificateInvalid))?;
        let chain_der = certificate
            .chain
            .iter()
            .map(|entry| entry.to_der())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| error(SmimeFailure::CertificateInvalid))?;
        let emails = certificate.email_addresses();
        if !source.trust_ca && emails.is_empty() {
            return Err(error(SmimeFailure::CertificateInvalid));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let created_at = chrono::Utc::now().to_rfc3339();
        let info = certificate.info(&id, &name, source.trust_ca, &created_at);
        let (encrypted_private_key, private_key_ref, protection) =
            if source.trust_ca || certificate.private_key.is_none() {
                (None, None, None)
            } else {
                let (encrypted, password) =
                    smime::certificate::seal_private_key(&certificate).map_err(error)?;
                (Some(encrypted), Some(format!("smime:{id}")), Some(password))
            };
        let row = SmimeCertificateRow {
            id: id.clone(),
            name,
            leaf_der,
            chain_der,
            encrypted_private_key,
            private_key_ref,
            email_addresses: emails,
            trust_ca: source.trust_ca,
            created_at,
        };
        let mut service = self.accounts()?;
        if let Some(password) = protection {
            service.smime_store(row, info.clone(), SecretValue::new(password.to_string()))
        } else {
            service.smime_store(row, info.clone(), SecretValue::new(String::new()))
        }
    }

    pub fn smime_delete_certificate(
        &self,
        id: &str,
        confirm_private_key: bool,
    ) -> Result<(), AppError> {
        let has_private_key = self
            .accounts()?
            .storage()
            .smime_get(id)?
            .is_some_and(|row| row.private_key_ref.is_some());
        if has_private_key && !confirm_private_key {
            return Err(AppError::new(ErrorCode::ConfirmationRequired));
        }
        self.accounts()?.smime_delete(id)
    }

    pub fn smime_export_certificate(&self, id: &str) -> Result<SmimeCertificate, AppError> {
        let row = self
            .accounts()?
            .storage()
            .smime_get(id)?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let chain = std::iter::once(&row.leaf_der)
            .chain(row.chain_der.iter())
            .map(|der| {
                x509_cert::Certificate::from_der(der)
                    .and_then(|certificate| certificate.to_pem(der::pem::LineEnding::LF))
                    .map_err(|_| error(SmimeFailure::CertificateInvalid))
            })
            .collect::<Result<Vec<_>, _>>()?
            .concat();
        let pem_chain = chain;
        let mut info = row
            .public()?
            .info(&row.id, &row.name, row.trust_ca, &row.created_at);
        info.has_private_key = row.private_key_ref.is_some();
        Ok(SmimeCertificate {
            certificate: info,
            pem_chain,
        })
    }

    pub fn smime_compose_status(
        &self,
        account_id: &str,
        sender_address: Option<&str>,
        recipients: &[String],
    ) -> Result<SmimeComposeStatus, AppError> {
        let service = self.accounts()?;
        let sender = service.resolve_sender(account_id, sender_address)?;
        service.smime_compose_status(&sender.address, recipients)
    }

    /// Verifies a signed message or decrypts it in memory. On failure the
    /// caller can continue showing the original cached message unchanged.
    pub async fn smime_process_message(
        &self,
        email_id: String,
    ) -> Result<SmimeMessageResult, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || core.smime_process_blocking(&email_id))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    fn smime_process_blocking(&self, email_id: &str) -> Result<SmimeMessageResult, AppError> {
        let should_upgrade = {
            let service = self.read_accounts()?;
            let identity = service.body_identity(email_id)?;
            service.body_is_partial(&identity)? && service.body_can_fetch_remote(&identity)?
        };
        if should_upgrade {
            self.ensure_full_body_blocking(email_id)?;
        }
        let raw = {
            let service = self.read_accounts()?;
            let identity = service.body_identity(email_id)?;
            let (stamp, _) = service
                .body_stamp(&identity)?
                .ok_or_else(|| AppError::new(ErrorCode::BodyNotCached))?;
            service
                .body_blobs()
                .read(&stamp)
                .map_err(|_| AppError::new(ErrorCode::NotFound))?
        };
        let material = self.accounts()?.smime_read_material()?;
        let trust = smime::trust_store(&material.anchors)
            .map_err(error)?
            .with_trusted_certificates(&material.trusted_certificates);
        let identities = material
            .identities
            .into_iter()
            .filter_map(|row| {
                let reference = row.private_key_ref.as_ref()?;
                let encrypted = row.encrypted_private_key.as_ref()?;
                let password = material.secrets.get(reference).ok()??;
                let key =
                    smime::certificate::unseal_private_key(encrypted, password.expose_secret())
                        .ok()?;
                let mut certificate = row.public().ok()?;
                certificate.private_key = Some(key.clone());
                certificate.check_private_key().ok()?;
                Some((certificate, key))
            })
            .collect::<Vec<_>>();
        // Untrusted CMS/MIME parsing is addon-boundary protected: a parser
        // failure or panic affects only this message, never the application.
        let result = crate::diagnostics::addon(
            || smime::decrypt_message(&raw, &identities, &trust),
            || Err(SmimeFailure::DecryptFailed),
        )
        .map_err(error)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypt_failures_keep_their_specific_error_codes() {
        assert_eq!(
            error(SmimeFailure::PrivateKeyMissing).code,
            ErrorCode::SmimePrivateKeyMissing
        );
        assert_eq!(
            error(SmimeFailure::DecryptFailed).code,
            ErrorCode::SmimeFailed
        );
        // Outgoing protection keeps a missing identity key as an invalid
        // certificate: the composer must pick a usable identity.
        assert_eq!(
            crate::smime::compose::failure(SmimeFailure::PrivateKeyMissing).code,
            ErrorCode::SmimeCertificateInvalid
        );
    }
}
