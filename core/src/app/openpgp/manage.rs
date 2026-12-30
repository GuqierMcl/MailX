//! Generating, extending, revoking, backing up and looking up keys
//! (docs/architecture/openpgp.md). Key generation, signing and S2K run before
//! the account service lock is taken; only row reads and writes happen under it.
use pgp::types::Password;

use super::super::{AttachmentFile, AttachmentInfo, MailxCore};
use super::protection_secret_ref;
use crate::openpgp::lookup::{self, KEYS_OPENPGP_ORG};
use crate::openpgp::{
    self, ExportOpenPgpSecretKeyRequest, GenerateOpenPgpKeyRequest, LookupOpenPgpKeyRequest,
    OpenPgpGenerateResult, OpenPgpKeySource, OpenPgpLookupResult, OpenPgpState,
    RevokeOpenPgpKeyRequest, SetOpenPgpExpiryRequest, manage,
};
use crate::{AppError, ErrorCode};

const DAY: i64 = 86_400;
/// Longest expiry offered: a key valid for decades defeats the point.
const MAX_EXPIRY_DAYS: u32 = 100 * 365;

fn expires_at(days: Option<u32>, now: i64) -> Result<Option<i64>, AppError> {
    match days {
        None => Ok(None),
        Some(days) if (1..=MAX_EXPIRY_DAYS).contains(&days) => {
            Ok(Some(now + i64::from(days) * DAY))
        }
        Some(_) => Err(AppError::validation("expiresInDays")),
    }
}

/// A User ID like `Name <address>`; names that would break the brackets are refused.
fn user_id(name: &str, address: &str) -> Result<String, AppError> {
    let name = name.trim();
    if name.contains(['<', '>', '\r', '\n']) || name.chars().count() > 200 {
        return Err(AppError::validation("name"));
    }
    Ok(if name.is_empty() {
        format!("<{address}>")
    } else {
        format!("{name} <{address}>")
    })
}

impl MailxCore {
    /// Generates a key for one of the user's own addresses, protects it like
    /// an imported secret key and makes it the address's personal key when
    /// the address has none.
    pub fn openpgp_generate_key(
        &self,
        request: GenerateOpenPgpKeyRequest,
    ) -> Result<OpenPgpGenerateResult, AppError> {
        let address = request.address.trim().to_lowercase();
        let (secrets, own) = {
            let service = self.accounts()?;
            (
                service.secret_store(),
                service.openpgp_state()?.own_addresses,
            )
        };
        if !own.contains(&address) {
            return Err(AppError::validation("address"));
        }
        let user_id = user_id(&request.name, &address)?;
        let now = chrono::Utc::now().timestamp();
        let key = manage::generate(
            &user_id,
            request.algorithm,
            expires_at(request.expires_in_days, now)?,
            now,
        )?;
        let protection = openpgp::new_protection_passphrase();
        let key = openpgp::reprotect(key, None, &protection)?;
        let public = openpgp::clean(key.to_public_key())
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
        let fingerprint = openpgp::fingerprint_hex(&public);
        let secret = openpgp::secret_to_bytes(&key)?;

        let secret_ref = protection_secret_ref();
        secrets.set(&secret_ref, &protection)?;
        let (auto_bound, state) = {
            let mut service = self.accounts()?;
            if let Err(error) = service.openpgp_store_import(public, Some((&secret, &secret_ref))) {
                // No row refers to the entry: it is safe to remove.
                let _ = secrets.delete(&secret_ref);
                return Err(error);
            }
            // From here the stored key needs its entry. Choosing it as the
            // personal key is a convenience: if the address went away meanwhile,
            // the key simply stays unbound.
            let auto_bound = if service
                .openpgp_sender_key_for(&address)
                .is_ok_and(|bound| bound.is_none())
            {
                service
                    .openpgp_set_sender_key(&address, Some(&fingerprint))
                    .is_ok()
            } else {
                false
            };
            let state = service.openpgp_state()?;
            (auto_bound, state)
        };
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::OPENPGP_KEY,
            &fingerprint,
            false,
        );
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SECRET_OPENPGP,
            &fingerprint,
            false,
        );
        if auto_bound {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::OPENPGP_SENDER_KEY,
                &address,
                false,
            );
        }
        Ok(OpenPgpGenerateResult { fingerprint, state })
    }

    /// Unlocks a stored secret key for changing it, with the stored public
    /// key's latest signatures.
    fn openpgp_unlock_own(
        &self,
        fingerprint: &str,
    ) -> Result<
        (
            pgp::composed::SignedSecretKey,
            pgp::composed::SignedPublicKey,
            crate::secrets::SecretValue,
        ),
        AppError,
    > {
        let (public, secret, secret_ref, secrets) = {
            let service = self.accounts()?;
            let (public, secret, secret_ref) = service.openpgp_own_key(fingerprint)?;
            (public, secret, secret_ref, service.secret_store())
        };
        let protection = secrets
            .get(&secret_ref)?
            .ok_or_else(|| AppError::new(ErrorCode::SecretMissing))?;
        let public = openpgp::public_from_bytes(&public)?;
        let secret = manage::with_public_details(openpgp::secret_from_bytes(&secret)?, &public);
        Ok((secret, public, protection))
    }

    fn openpgp_store_own(
        &self,
        key: &pgp::composed::SignedSecretKey,
    ) -> Result<OpenPgpState, AppError> {
        let public = openpgp::clean(key.to_public_key())
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
        let fingerprint = openpgp::fingerprint_hex(&public);
        let secret = openpgp::secret_to_bytes(key)?;
        let (unbound_addresses, state) = {
            let mut service = self.accounts()?;
            let before_bound = service
                .storage()
                .openpgp_sender_addresses_for_fingerprint(&fingerprint)?;
            service.openpgp_store_changed(public, &secret)?;
            let after_bound = service
                .storage()
                .openpgp_sender_addresses_for_fingerprint(&fingerprint)?;
            let unbound: Vec<String> = before_bound
                .into_iter()
                .filter(|addr| !after_bound.contains(addr))
                .collect();
            (unbound, service.openpgp_state()?)
        };
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::OPENPGP_KEY,
            &fingerprint,
            false,
        );
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::SECRET_OPENPGP,
            &fingerprint,
            false,
        );
        for address in unbound_addresses {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::OPENPGP_SENDER_KEY,
                &address,
                true,
            );
        }
        Ok(state)
    }

    /// Moves the expiry of a key whose secret key is stored. Correspondents
    /// see the new date once they get the updated public key.
    pub fn openpgp_set_expiry(
        &self,
        request: SetOpenPgpExpiryRequest,
    ) -> Result<OpenPgpState, AppError> {
        let fingerprint = openpgp::normalize_fingerprint(&request.fingerprint, "fingerprint")?;
        let (secret, public, protection) = self.openpgp_unlock_own(&fingerprint)?;
        let now = chrono::Utc::now().timestamp();
        if openpgp::summarize(&public, true, None, now).status == openpgp::OpenPgpKeyStatus::Revoked
        {
            return Err(AppError::validation("fingerprint"));
        }
        let password = Password::from(protection.expose_secret());
        let key = manage::set_expiration(
            secret,
            &password,
            expires_at(request.expires_in_days, now)?,
            now,
        )?;
        self.openpgp_store_own(&key)
    }

    /// Revokes a key whose secret key is stored. Permanent; needs `confirm`.
    pub fn openpgp_revoke_key(
        &self,
        request: RevokeOpenPgpKeyRequest,
    ) -> Result<OpenPgpState, AppError> {
        if !request.confirm {
            return Err(AppError::new(ErrorCode::ConfirmationRequired));
        }
        let fingerprint = openpgp::normalize_fingerprint(&request.fingerprint, "fingerprint")?;
        let (secret, _, protection) = self.openpgp_unlock_own(&fingerprint)?;
        let password = Password::from(protection.expose_secret());
        let key = manage::revoke(
            secret,
            &password,
            request.reason,
            chrono::Utc::now().timestamp(),
        )?;
        self.openpgp_store_own(&key)
    }

    /// A backup file of a secret key, protected with the passphrase in the
    /// request. MailX's own protection passphrase never leaves the core; the
    /// hosts write the file where the user chooses.
    pub fn openpgp_export_secret_key(
        &self,
        request: ExportOpenPgpSecretKeyRequest,
    ) -> Result<AttachmentFile, AppError> {
        let fingerprint = openpgp::normalize_fingerprint(&request.fingerprint, "fingerprint")?;
        let (secret, public, protection) = self.openpgp_unlock_own(&fingerprint)?;
        let armored = manage::backup(secret, &public, &protection, &request.passphrase)?;
        let short = &fingerprint[fingerprint.len().saturating_sub(16)..];
        Ok(AttachmentFile {
            info: AttachmentInfo {
                file_name: format!("{short}-secret-key.asc"),
                mime_type: "application/pgp-keys".to_owned(),
                size: armored.len() as u64,
            },
            bytes: armored.into_bytes(),
        })
    }

    /// Looks up an address's public key online through `account_id`'s
    /// network route, for the user to confirm and import.
    pub async fn openpgp_lookup_key(
        &self,
        request: LookupOpenPgpKeyRequest,
    ) -> Result<OpenPgpLookupResult, AppError> {
        self.openpgp_lookup_key_at(request, KEYS_OPENPGP_ORG).await
    }

    pub(crate) async fn openpgp_lookup_key_at(
        &self,
        request: LookupOpenPgpKeyRequest,
        vks_base: &str,
    ) -> Result<OpenPgpLookupResult, AppError> {
        let route = {
            let core = self.clone();
            let account_id = request.account_id.clone();
            tokio::task::spawn_blocking(move || {
                let service = core.accounts()?;
                service.get(&account_id)?;
                service
                    .image_route(&account_id)
                    .map_err(|_| AppError::new(ErrorCode::OpenPgpLookupFailed))
            })
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??
        };
        let Some((source, armored)) = lookup::lookup(&route, &request.address, vks_base).await?
        else {
            return Ok(OpenPgpLookupResult::NotFound);
        };
        let core = self.clone();
        let text = armored.clone();
        let preview = tokio::task::spawn_blocking(move || {
            core.openpgp_preview_import(OpenPgpKeySource::Armored { text })
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(OpenPgpLookupResult::Found {
            source,
            armored,
            preview,
        })
    }
}
