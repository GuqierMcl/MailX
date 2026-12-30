//! OpenPGP key manager commands (docs/architecture/openpgp.md).
//!
//! Signature checks and passphrase work (S2K) are CPU-bound and can take a
//! noticeable moment for large keys, so they run before the account service
//! lock is taken; only the row reads and writes happen under it.
use std::collections::HashSet;

use super::MailxCore;
use crate::AppError;
use crate::openpgp::{
    self, DeleteOpenPgpKeyRequest, ImportOpenPgpKeysRequest, OpenPgpComposeStatus,
    OpenPgpComposeStatusRequest, OpenPgpExisting, OpenPgpImportCandidate, OpenPgpImportOutcome,
    OpenPgpImportPreview, OpenPgpImportResult, OpenPgpKeySource, OpenPgpState,
    SetOpenPgpSenderDefaultsRequest, SetOpenPgpSenderKeyRequest,
};

/// Secret store entry names for the passphrases protecting stored secret keys.
fn protection_secret_ref() -> String {
    format!("mailx/openpgp/{}", uuid::Uuid::new_v4())
}

impl MailxCore {
    /// Every stored key, the user's own addresses and their personal keys.
    pub fn openpgp_state(&self) -> Result<OpenPgpState, AppError> {
        self.read_accounts()?.openpgp_state()
    }

    /// Reads key data without storing anything, for the import confirmation.
    pub fn openpgp_preview_import(
        &self,
        source: OpenPgpKeySource,
    ) -> Result<OpenPgpImportPreview, AppError> {
        let bytes = openpgp::source_bytes(&source)?;
        let (keys, skipped) = openpgp::parse_keys(&bytes)?;
        let fingerprints: Vec<String> = keys.iter().map(openpgp::ParsedKey::fingerprint).collect();
        let existing = self.read_accounts()?.openpgp_existing(&fingerprints)?;
        let now = chrono::Utc::now().timestamp();
        let candidates = keys
            .iter()
            .map(|key| OpenPgpImportCandidate {
                key: openpgp::summarize(&key.public, key.secret.is_some(), None, now),
                secret_locked: key.secret.as_ref().is_some_and(openpgp::secret_is_locked),
                existing: existing
                    .get(&key.fingerprint())
                    .copied()
                    .unwrap_or(OpenPgpExisting::None),
            })
            .collect();
        Ok(OpenPgpImportPreview {
            candidates,
            skipped,
        })
    }

    /// Imports the chosen keys from `request.source`. Secret keys are
    /// unlocked with the given passphrase and locked again with a random
    /// passphrase kept in the system secret store. Either every chosen secret
    /// key unlocks or nothing is written.
    pub fn openpgp_import(
        &self,
        request: ImportOpenPgpKeysRequest,
    ) -> Result<OpenPgpImportResult, AppError> {
        let mut chosen = HashSet::new();
        for fingerprint in &request.fingerprints {
            chosen.insert(openpgp::normalize_fingerprint(fingerprint, "fingerprints")?);
        }
        if chosen.is_empty() {
            return Err(AppError::validation("fingerprints"));
        }
        let bytes = openpgp::source_bytes(&request.source)?;
        let (keys, _) = openpgp::parse_keys(&bytes)?;
        let keys: Vec<openpgp::ParsedKey> = keys
            .into_iter()
            .filter(|key| chosen.contains(&key.fingerprint()))
            .collect();
        if keys.len() != chosen.len() {
            return Err(AppError::validation("fingerprints"));
        }

        let (secrets, existing) = {
            let service = self.accounts()?;
            let fingerprints: Vec<String> =
                keys.iter().map(openpgp::ParsedKey::fingerprint).collect();
            (
                service.secret_store(),
                service.openpgp_existing(&fingerprints)?,
            )
        };

        // Unlock and re-protect every new secret key first, so a wrong
        // passphrase leaves the store untouched.
        let mut prepared = Vec::with_capacity(keys.len());
        for key in keys {
            let has_secret = existing.get(&key.fingerprint()) == Some(&OpenPgpExisting::Secret);
            let secret = match key.secret {
                Some(secret) if !has_secret => {
                    let protection = openpgp::new_protection_passphrase();
                    let locked =
                        openpgp::reprotect(secret, request.passphrase.as_ref(), &protection)?;
                    Some((openpgp::secret_to_bytes(&locked)?, protection))
                }
                _ => None,
            };
            prepared.push((key.public, secret));
        }

        // Write passphrases before the rows that need them: an interrupted
        // import leaves at most an unused secret store entry.
        let mut entries: Vec<Option<(Vec<u8>, String)>> = Vec::with_capacity(prepared.len());
        let mut publics = Vec::with_capacity(prepared.len());
        for (public, secret) in prepared {
            let entry = match secret {
                Some((bytes, protection)) => {
                    let secret_ref = protection_secret_ref();
                    if let Err(error) = secrets.set(&secret_ref, &protection) {
                        remove_entries(secrets.as_ref(), &entries);
                        return Err(error.into());
                    }
                    Some((bytes, secret_ref))
                }
                None => None,
            };
            entries.push(entry);
            publics.push(public);
        }

        let mut outcomes = Vec::with_capacity(publics.len());
        let stored = {
            let mut service = self.accounts()?;
            let mut result = Ok(());
            for (index, public) in publics.into_iter().enumerate() {
                let fingerprint = openpgp::fingerprint_hex(&public);
                let secret = entries[index]
                    .as_ref()
                    .map(|(bytes, secret_ref)| (bytes.as_slice(), secret_ref.as_str()));
                match service.openpgp_store_import(public, secret) {
                    Ok(stored) => {
                        if !stored.secret_added {
                            // Another import stored this secret key first.
                            if let Some((_, secret_ref)) = entries[index].take() {
                                let _ = secrets.delete(&secret_ref);
                            }
                        }
                        outcomes.push(OpenPgpImportOutcome {
                            fingerprint,
                            change: stored.change,
                            secret_added: stored.secret_added,
                        });
                    }
                    Err(error) => {
                        // Entries for keys not yet written are unused.
                        remove_entries(secrets.as_ref(), &entries[index..]);
                        result = Err(error);
                        break;
                    }
                }
            }
            result.and_then(|()| service.openpgp_state())
        };
        let mut state = stored?;
        for outcome in &outcomes {
            if outcome.change != crate::openpgp::OpenPgpImportChange::Unchanged {
                self.notify_e2ee_dirty(
                    crate::e2ee_sync::model::record_kinds::OPENPGP_KEY,
                    &outcome.fingerprint,
                    false,
                );
            }
            if outcome.secret_added {
                self.notify_e2ee_dirty(
                    crate::e2ee_sync::model::record_kinds::SECRET_OPENPGP,
                    &outcome.fingerprint,
                    false,
                );
            }
        }
        if outcomes.iter().any(|o| o.secret_added)
            && self.e2ee_sync.replay_pending_if_unlocked() > 0
        {
            state = self.accounts()?.openpgp_state()?;
        }
        Ok(OpenPgpImportResult { outcomes, state })
    }

    /// Deletes a key; one with a stored secret key needs `confirm_secret`.
    pub fn openpgp_delete_key(
        &self,
        request: DeleteOpenPgpKeyRequest,
    ) -> Result<OpenPgpState, AppError> {
        let fingerprint = openpgp::normalize_fingerprint(&request.fingerprint, "fingerprint")?;
        let (secret_ref, secrets, unbound_addresses, state) = {
            let mut service = self.accounts()?;
            let unbound = service
                .storage()
                .openpgp_sender_addresses_for_fingerprint(&fingerprint)?;
            let secret_ref = service.openpgp_delete(&fingerprint, request.confirm_secret)?;
            (
                secret_ref,
                service.secret_store(),
                unbound,
                service.openpgp_state()?,
            )
        };
        let had_secret = secret_ref.is_some();
        if let Some(secret_ref) = secret_ref {
            // The row is gone, so the entry is unreachable either way; a failed
            // delete only leaves an unused secret store entry behind.
            let _ = secrets.delete(&secret_ref);
        }
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::OPENPGP_KEY,
            &fingerprint,
            true,
        );
        if had_secret {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::SECRET_OPENPGP,
                &fingerprint,
                true,
            );
        }
        for address in unbound_addresses {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::OPENPGP_SENDER_KEY,
                &address,
                true,
            );
        }
        Ok(state)
    }

    /// The public key, ASCII-armored, for sharing or saving to a file.
    /// Secret keys are never exported.
    pub fn openpgp_export_public_key(&self, fingerprint: &str) -> Result<String, AppError> {
        let fingerprint = openpgp::normalize_fingerprint(fingerprint, "fingerprint")?;
        let public = self.read_accounts()?.openpgp_public_key(&fingerprint)?;
        openpgp::armored_public(&public)
    }

    /// Sets or clears the personal key of one of the user's own addresses.
    pub fn openpgp_set_sender_key(
        &self,
        request: SetOpenPgpSenderKeyRequest,
    ) -> Result<OpenPgpState, AppError> {
        let fingerprint = request
            .fingerprint
            .as_deref()
            .map(|fingerprint| openpgp::normalize_fingerprint(fingerprint, "fingerprint"))
            .transpose()?;
        let state = {
            let mut service = self.accounts()?;
            service.openpgp_set_sender_key(&request.address, fingerprint.as_deref())?;
            service.openpgp_state()?
        };
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::OPENPGP_SENDER_KEY,
            request.address.trim(),
            fingerprint.is_none(),
        );
        Ok(state)
    }

    /// Whether new messages from an address start encrypted and / or signed.
    pub fn openpgp_set_sender_defaults(
        &self,
        request: SetOpenPgpSenderDefaultsRequest,
    ) -> Result<OpenPgpState, AppError> {
        let state = {
            let mut service = self.accounts()?;
            service.openpgp_set_sender_defaults(
                &request.address,
                request.encrypt_by_default,
                request.sign_by_default,
            )?;
            service.openpgp_state()?
        };
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::OPENPGP_SENDER_KEY,
            request.address.trim(),
            false,
        );
        Ok(state)
    }

    /// For the composer: the sending address's personal key and defaults,
    /// and which recipients have a usable public key.
    pub fn openpgp_compose_status(
        &self,
        request: OpenPgpComposeStatusRequest,
    ) -> Result<OpenPgpComposeStatus, AppError> {
        if request.recipients.len() > MAX_COMPOSE_STATUS_RECIPIENTS {
            return Err(AppError::validation("recipients"));
        }
        self.read_accounts()?.openpgp_compose_status(
            &request.account_id,
            request.sender_address.as_deref(),
            &request.recipients,
        )
    }
}

/// More recipients than one message can reasonably have.
const MAX_COMPOSE_STATUS_RECIPIENTS: usize = 1000;

fn remove_entries(
    secrets: &dyn crate::secrets::SecretStore,
    entries: &[Option<(Vec<u8>, String)>],
) {
    for (_, secret_ref) in entries.iter().flatten() {
        let _ = secrets.delete(secret_ref);
    }
}

mod body;
mod decrypt;
mod manage;

pub use body::{OpenPgpBodyBinding, OpenPgpLiveGuard};

#[cfg(test)]
mod body_tests;
#[cfg(test)]
mod decrypt_tests;
#[cfg(test)]
mod manage_tests;
#[cfg(test)]
mod tests;
