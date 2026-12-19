//! Local S/MIME certificate selection and persistence. Cryptographic parsing
//! happens in `app/smime.rs`; these methods only select and commit rows.
use std::collections::HashSet;
use std::sync::Arc;

use super::AccountService;
use crate::identities::ResolvedSender;
use crate::secrets::{SecretStore, SecretValue};
use crate::smime::{
    LoadedCertificate, SmimeCertificateInfo, SmimeComposeStatus, SmimeRecipientStatus,
    SmimeSendOptions,
};
use crate::storage::smime::{SmimeCertificateRow, insert};
use crate::{AppError, Draft, ErrorCode};

pub(crate) struct SmimeSendMaterial {
    pub options: SmimeSendOptions,
    pub identity: SmimeCertificateRow,
    pub identity_certificate: LoadedCertificate,
    pub recipients: Vec<(String, LoadedCertificate)>,
    pub secrets: Arc<dyn SecretStore>,
}

pub(crate) struct SmimeReadMaterial {
    pub identities: Vec<SmimeCertificateRow>,
    pub anchors: Vec<Vec<u8>>,
    pub secrets: Arc<dyn SecretStore>,
}

fn normalized(address: &str) -> String {
    address.trim().to_ascii_lowercase()
}

impl AccountService {
    pub(crate) fn smime_state(&self) -> Result<Vec<SmimeCertificateInfo>, AppError> {
        self.storage
            .smime_list()?
            .into_iter()
            .map(|row| {
                let certificate = row.public()?;
                let mut info = certificate.info(&row.id, &row.name, row.trust_ca, &row.created_at);
                info.has_private_key = row.private_key_ref.is_some();
                Ok(info)
            })
            .collect()
    }

    pub(crate) fn smime_store(
        &mut self,
        row: SmimeCertificateRow,
        info: SmimeCertificateInfo,
        protection: SecretValue,
    ) -> Result<SmimeCertificateInfo, AppError> {
        if info.trust_ca {
            insert(&self.storage.db, &row)?;
        } else if let Some(reference) = row.private_key_ref.clone() {
            self.secrets.set(&reference, &protection)?;
            if let Err(error) = insert(&self.storage.db, &row) {
                let _ = self.secrets.delete(&reference);
                return Err(error);
            }
        } else {
            insert(&self.storage.db, &row)?;
        }
        Ok(info)
    }

    pub(crate) fn smime_delete(&mut self, id: &str) -> Result<(), AppError> {
        let reference = self
            .storage
            .smime_delete(id)?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        if !reference.is_empty() {
            self.secrets.delete(&reference)?;
        }
        Ok(())
    }

    pub(crate) fn smime_send_material(
        &self,
        sender: &ResolvedSender,
        draft: &Draft,
        options: SmimeSendOptions,
    ) -> Result<SmimeSendMaterial, AppError> {
        let row = self
            .storage
            .smime_get(&options.identity_id)?
            .ok_or_else(|| AppError::new(ErrorCode::SmimeCertificateInvalid))?;
        if row.trust_ca || row.private_key_ref.is_none() {
            return Err(AppError::new(ErrorCode::SmimeCertificateInvalid));
        }
        let certificate = row.public()?;
        let address = normalized(&sender.address);
        if !certificate
            .email_addresses()
            .iter()
            .any(|known| known == &address)
        {
            return Err(AppError::new(ErrorCode::SmimeCertificateInvalid));
        }
        let now = openssl::asn1::Asn1Time::days_from_now(0).unwrap();
        if !certificate.is_valid_at(&now) {
            return Err(AppError::new(ErrorCode::SmimeCertificateInvalid));
        }
        let mut recipients = Vec::new();
        if matches!(
            options.mode,
            crate::smime::SmimeSendMode::Encrypt | crate::smime::SmimeSendMode::SignAndEncrypt
        ) {
            let mut wanted = HashSet::new();
            let addresses = draft
                .to
                .iter()
                .map(|entry| entry.address.clone())
                .chain(draft.cc.iter().map(|entry| entry.address.clone()))
                .chain(draft.bcc.iter().map(|entry| entry.address.clone()))
                .chain(sender.bcc.iter().map(|entry| entry.to_string()));
            for address in addresses {
                let address = normalized(&address);
                if !wanted.insert(address.clone()) {
                    continue;
                }
                let mut matches = self
                    .storage
                    .smime_public_for_addresses(std::slice::from_ref(&address))?;
                matches.sort_by_key(|row| std::cmp::Reverse(row.created_at.clone()));
                let recipient = matches
                    .into_iter()
                    .next()
                    .ok_or_else(|| AppError::new(ErrorCode::SmimeRecipientCertificateMissing))?;
                let recipient = recipient.public()?;
                if !recipient.is_valid_at(&now) || !recipient.info("", "", false, "").can_encrypt {
                    return Err(AppError::new(ErrorCode::SmimeRecipientCertificateMissing));
                }
                recipients.push((address, recipient));
            }
        }
        Ok(SmimeSendMaterial {
            options,
            identity: row,
            identity_certificate: certificate,
            recipients,
            secrets: self.secrets.clone(),
        })
    }

    pub(crate) fn smime_compose_status(
        &self,
        sender_address: &str,
        recipients: &[String],
    ) -> Result<SmimeComposeStatus, AppError> {
        let address = normalized(sender_address);
        let now = openssl::asn1::Asn1Time::days_from_now(0).unwrap();
        let rows = self.storage.smime_list()?;
        let sender_identity_id = rows
            .iter()
            .find(|row| {
                !row.trust_ca
                    && row.private_key_ref.is_some()
                    && row.email_addresses.iter().any(|known| known == &address)
                    && row.public().is_ok_and(|certificate| {
                        certificate.is_valid_at(&now)
                            && certificate.info("", "", false, "").can_sign
                    })
            })
            .map(|row| row.id.clone());
        let mut seen = HashSet::new();
        let mut statuses = Vec::new();
        for recipient in recipients {
            let address = normalized(recipient);
            if !seen.insert(address.clone()) {
                continue;
            }
            let row = self
                .storage
                .smime_public_for_addresses(std::slice::from_ref(&address))?
                .into_iter()
                .next();
            let certificate = row.as_ref().and_then(|row| row.public().ok());
            statuses.push(SmimeRecipientStatus {
                address,
                certificate_id: row.map(|row| row.id),
                can_encrypt: certificate.is_some_and(|certificate| {
                    certificate.is_valid_at(&now) && certificate.info("", "", false, "").can_encrypt
                }),
            });
        }
        Ok(SmimeComposeStatus {
            sender_identity_id,
            recipients: statuses,
        })
    }

    pub(crate) fn smime_read_material(&self) -> Result<SmimeReadMaterial, AppError> {
        Ok(SmimeReadMaterial {
            identities: self.storage.smime_identities()?,
            anchors: self.storage.smime_trust_anchors()?,
            secrets: self.secrets.clone(),
        })
    }
}

impl SmimeSendMaterial {
    pub(crate) fn protect(&self, mime: &[u8]) -> Result<Vec<u8>, AppError> {
        let reference = self
            .identity
            .private_key_ref
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::SmimePrivateKeyMissing))?;
        let encrypted = self
            .identity
            .encrypted_private_key
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::SmimePrivateKeyMissing))?;
        let password = self
            .secrets
            .get(&reference)?
            .ok_or_else(|| AppError::new(ErrorCode::SmimePrivateKeyMissing))?;
        let key =
            crate::smime::certificate::unseal_private_key(&encrypted, password.expose_secret())
                .map_err(|_| AppError::new(ErrorCode::SmimeWrongPassword))?;
        let mut identity = self.identity_certificate.clone();
        identity.private_key = Some(key);
        identity
            .check_private_key()
            .map_err(|_| AppError::new(ErrorCode::SmimeCertificateInvalid))?;
        let signer = crate::smime::compose::SignerMaterial {
            identity,
            encrypted_key: encrypted,
            protection_password: password,
            chain: self.identity.chain_der.clone(),
        };
        let recipients = self
            .recipients
            .iter()
            .map(
                |(_, certificate)| crate::smime::compose::RecipientMaterial {
                    certificate: certificate.clone(),
                },
            )
            .collect::<Vec<_>>();
        crate::smime::compose::protect(mime, &self.options, &signer, &recipients)
    }
}
