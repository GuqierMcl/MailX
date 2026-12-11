//! OpenPGP key manager storage operations (docs/architecture/openpgp.md).
//! Parsing and passphrase work happen in `app/openpgp.rs` before the service
//! lock is taken; these methods only read, merge and write rows.
use std::collections::HashMap;
use std::sync::Arc;

use pgp::composed::SignedPublicKey;

use super::AccountService;
use crate::openpgp::{
    self, OpenPgpExisting, OpenPgpImportChange, OpenPgpKeyInfo, OpenPgpKeyStatus, OpenPgpState,
};
use crate::secrets::SecretStore;
use crate::storage::openpgp::OpenPgpKeyWrite;
use crate::{AppError, ErrorCode};

/// Stored secret keys with their secret store entries, and every public key.
pub(crate) type DecryptionMaterial = (Vec<(Vec<u8>, String)>, Vec<Vec<u8>>);

/// What saving one imported key changed.
pub(crate) struct StoredImport {
    pub change: OpenPgpImportChange,
    /// The secret key passed in was stored. When `false` the caller's secret
    /// store entry is unused and should be removed.
    pub secret_added: bool,
}

impl AccountService {
    pub(crate) fn secret_store(&self) -> Arc<dyn SecretStore> {
        self.secrets.clone()
    }

    pub(crate) fn openpgp_state(&self) -> Result<OpenPgpState, AppError> {
        let now = chrono::Utc::now().timestamp();
        let mut keys: Vec<OpenPgpKeyInfo> = self
            .storage
            .openpgp_keys()?
            .into_iter()
            .filter_map(|row| {
                // A row that no longer parses is left out rather than hiding
                // every other key.
                let public = openpgp::public_from_bytes(&row.public_key).ok()?;
                Some(openpgp::summarize(
                    &public,
                    row.secret_ref.is_some(),
                    Some(row.imported_at),
                    now,
                ))
            })
            .collect();
        keys.sort_by_cached_key(|key| {
            (
                !key.has_secret,
                key.user_ids
                    .first()
                    .map(|id| id.value.to_lowercase())
                    .unwrap_or_default(),
                key.fingerprint.clone(),
            )
        });
        let sender_keys = self.storage.openpgp_sender_keys()?;
        Ok(OpenPgpState {
            keys,
            own_addresses: self.storage.openpgp_own_addresses()?,
            sender_keys,
        })
    }

    /// How much of each fingerprint is already stored.
    pub(crate) fn openpgp_existing(
        &self,
        fingerprints: &[String],
    ) -> Result<HashMap<String, OpenPgpExisting>, AppError> {
        let mut existing = HashMap::new();
        for fingerprint in fingerprints {
            let state = match self.storage.openpgp_key(fingerprint)? {
                None => OpenPgpExisting::None,
                Some(row) if row.secret_ref.is_some() => OpenPgpExisting::Secret,
                Some(_) => OpenPgpExisting::Public,
            };
            existing.insert(fingerprint.clone(), state);
        }
        Ok(existing)
    }

    /// Merges an imported, cleaned public key (and optionally its already
    /// re-protected secret key) into the store.
    pub(crate) fn openpgp_store_import(
        &mut self,
        public: SignedPublicKey,
        secret: Option<(&[u8], &str)>,
    ) -> Result<StoredImport, AppError> {
        let fingerprint = openpgp::fingerprint_hex(&public);
        let existing = self.storage.openpgp_key(&fingerprint)?;
        let (merged, previous_bytes, had_secret) = match existing {
            Some(row) => {
                let known = openpgp::public_from_bytes(&row.public_key)?;
                (
                    openpgp::merge(known, public),
                    Some(row.public_key),
                    row.secret_ref.is_some(),
                )
            }
            None => (public, None, false),
        };
        let public_bytes = openpgp::public_to_bytes(&merged)?;
        let secret_added = secret.is_some() && !had_secret;
        let change = match &previous_bytes {
            None => OpenPgpImportChange::Added,
            Some(previous) if *previous != public_bytes || secret_added => {
                OpenPgpImportChange::Updated
            }
            Some(_) => OpenPgpImportChange::Unchanged,
        };
        if change != OpenPgpImportChange::Unchanged {
            let info = openpgp::summarize(&merged, false, None, chrono::Utc::now().timestamp());
            let mut addresses: Vec<String> = info
                .user_ids
                .iter()
                .filter(|id| !id.revoked)
                .filter_map(|id| id.email.clone())
                .collect();
            addresses.sort();
            addresses.dedup();
            self.storage.save_openpgp_key(OpenPgpKeyWrite {
                fingerprint: &fingerprint,
                public_key: &public_bytes,
                secret: if secret_added { secret } else { None },
                addresses: &addresses,
            })?;
        }
        Ok(StoredImport {
            change,
            secret_added,
        })
    }

    /// Deletes a key. One with a stored secret key needs `confirm_secret`.
    /// Returns the secret store entry that protected its secret key.
    pub(crate) fn openpgp_delete(
        &mut self,
        fingerprint: &str,
        confirm_secret: bool,
    ) -> Result<Option<String>, AppError> {
        let row = self
            .storage
            .openpgp_key(fingerprint)?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        if row.secret_ref.is_some() && !confirm_secret {
            return Err(AppError::new(ErrorCode::ConfirmationRequired));
        }
        self.storage
            .delete_openpgp_key(fingerprint)?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))
    }

    pub(crate) fn openpgp_public_key(
        &self,
        fingerprint: &str,
    ) -> Result<SignedPublicKey, AppError> {
        let row = self
            .storage
            .openpgp_key(fingerprint)?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        openpgp::public_from_bytes(&row.public_key)
    }

    /// Stored secret keys (still locked, with their secret store entry) and
    /// public keys, for decrypting and checking a message. Parsing and
    /// unlocking happen after the service lock is released.
    pub(crate) fn openpgp_decryption_material(&self) -> Result<DecryptionMaterial, AppError> {
        Ok((
            self.storage.openpgp_secret_keys()?,
            self.storage.openpgp_public_keys()?,
        ))
    }

    /// Chooses the personal key of one of the user's own addresses. The key
    /// must have its secret key stored and must not be revoked.
    pub(crate) fn openpgp_set_sender_key(
        &mut self,
        address: &str,
        fingerprint: Option<&str>,
    ) -> Result<(), AppError> {
        let address = address.trim().to_lowercase();
        if !self.storage.openpgp_own_addresses()?.contains(&address) {
            return Err(AppError::validation("address"));
        }
        if let Some(fingerprint) = fingerprint {
            let row = self
                .storage
                .openpgp_key(fingerprint)?
                .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
            if row.secret_ref.is_none() {
                return Err(AppError::validation("fingerprint"));
            }
            let public = openpgp::public_from_bytes(&row.public_key)?;
            let info = openpgp::summarize(&public, true, None, chrono::Utc::now().timestamp());
            if info.status == OpenPgpKeyStatus::Revoked {
                return Err(AppError::validation("fingerprint"));
            }
        }
        self.storage.set_openpgp_sender_key(&address, fingerprint)
    }

    /// A stored key with its secret key, for changing it: the public key, the
    /// MailX-protected secret key and its secret store entry.
    pub(crate) fn openpgp_own_key(
        &self,
        fingerprint: &str,
    ) -> Result<(Vec<u8>, Vec<u8>, String), AppError> {
        let row = self
            .storage
            .openpgp_key(fingerprint)?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let (secret, secret_ref) = self
            .storage
            .openpgp_secret_entry(fingerprint)?
            .ok_or_else(|| AppError::validation("fingerprint"))?;
        Ok((row.public_key, secret, secret_ref))
    }

    /// Writes back a key whose self-signatures changed: the public key merges
    /// into the stored one and the secret key is replaced. A revoked key stops
    /// being anyone's personal key.
    pub(crate) fn openpgp_store_changed(
        &mut self,
        public: SignedPublicKey,
        secret: &[u8],
    ) -> Result<(), AppError> {
        let fingerprint = openpgp::fingerprint_hex(&public);
        if self.storage.openpgp_key(&fingerprint)?.is_none() {
            // Deleted meanwhile: do not bring it back.
            return Err(AppError::new(ErrorCode::NotFound));
        }
        self.openpgp_store_import(public, None)?;
        if !self
            .storage
            .replace_openpgp_secret_key(&fingerprint, secret)?
        {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let stored = self.openpgp_public_key(&fingerprint)?;
        let info = openpgp::summarize(&stored, true, None, chrono::Utc::now().timestamp());
        if info.status == OpenPgpKeyStatus::Revoked {
            self.storage.clear_openpgp_sender_key(&fingerprint)?;
        }
        Ok(())
    }

    /// The personal key of one of the user's addresses, if one is chosen.
    pub(crate) fn openpgp_sender_key_for(&self, address: &str) -> Result<Option<String>, AppError> {
        let address = address.trim().to_lowercase();
        Ok(self
            .storage
            .openpgp_sender_keys()?
            .into_iter()
            .find(|bound| bound.address == address)
            .map(|bound| bound.fingerprint))
    }

    /// The stored secret key bytes and the secret store entry protecting them.
    #[cfg(test)]
    pub(crate) fn openpgp_secret_for_test(&self, fingerprint: &str) -> Option<(Vec<u8>, String)> {
        let secret_ref = self.storage.openpgp_key(fingerprint).ok()??.secret_ref?;
        let bytes = self.storage.openpgp_secret_key(fingerprint).ok()??;
        Some((bytes, secret_ref))
    }
}
