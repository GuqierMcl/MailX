//! Gathering keys for an outgoing OpenPGP message (docs/architecture/openpgp.md).
//! Runs under the account service lock and only reads rows; unlocking and
//! encrypting happen in `SendBuild::freeze` without the lock.
use std::collections::HashSet;
use std::sync::Arc;

use pgp::composed::{SignedPublicKey, SignedSecretKey};
use pgp::types::{KeyDetails, Password};

use super::AccountService;
use crate::Draft;
use crate::identities::ResolvedSender;
use crate::openpgp::compose::{self, Protection, Recipients};
use crate::openpgp::{self, OpenPgpComposeStatus, OpenPgpRecipientKey, OpenPgpSendOptions};
use crate::secrets::SecretStore;
use crate::{AppError, ErrorCode};

/// Keys and the passphrase reference for protecting one message.
pub(crate) struct OpenPgpSendMaterial {
    pub options: OpenPgpSendOptions,
    /// The sender's stored public key: newer self-signatures (a renewed
    /// expiry, a revoked subkey) than the copy kept with the secret key.
    public: Vec<u8>,
    secret: Vec<u8>,
    secret_ref: String,
    secrets: Arc<dyn SecretStore>,
    /// The sender's key first, then To and Cc.
    visible: Vec<Vec<u8>>,
    /// Bcc, including the identity's automatic Bcc.
    hidden: Vec<Vec<u8>>,
}

/// A personal key that can be used now.
struct UsableSenderKey {
    fingerprint: String,
    public: Vec<u8>,
    secret: Vec<u8>,
    secret_ref: String,
}

fn normalized(address: &str) -> String {
    address.trim().to_lowercase()
}

impl AccountService {
    /// The usable public key mail to `address` would be encrypted to: of the
    /// stored keys naming the address, the newest that can encrypt now.
    pub(crate) fn openpgp_recipient_key(
        &self,
        address: &str,
        now: i64,
    ) -> Result<Option<(String, Vec<u8>)>, AppError> {
        let mut best: Option<(u32, String, Vec<u8>)> = None;
        for bytes in self.storage.openpgp_public_keys_for(&normalized(address))? {
            let Ok(key) = openpgp::public_from_bytes(&bytes) else {
                continue;
            };
            if !compose::can_encrypt_to(&key, now) {
                continue;
            }
            let created = key.created_at().as_secs();
            if best.as_ref().is_none_or(|(newest, ..)| created > *newest) {
                best = Some((created, openpgp::fingerprint_hex(&key), bytes));
            }
        }
        Ok(best.map(|(_, fingerprint, bytes)| (fingerprint, bytes)))
    }

    /// The personal key of `address` when it is valid now.
    fn openpgp_usable_sender_key(
        &self,
        address: &str,
        now: i64,
    ) -> Result<Option<UsableSenderKey>, AppError> {
        let Some(fingerprint) = self.openpgp_sender_key_for(address)? else {
            return Ok(None);
        };
        let Ok((public, secret, secret_ref)) = self.openpgp_own_key(&fingerprint) else {
            return Ok(None);
        };
        let Ok(parsed) = openpgp::public_from_bytes(&public) else {
            return Ok(None);
        };
        if openpgp::summarize(&parsed, true, None, now).status != openpgp::OpenPgpKeyStatus::Valid {
            return Ok(None);
        }
        Ok(Some(UsableSenderKey {
            fingerprint,
            public,
            secret,
            secret_ref,
        }))
    }

    /// What the composer shows: the sender's key, its defaults, and which
    /// recipients can receive encrypted mail.
    pub(crate) fn openpgp_compose_status(
        &self,
        account_id: &str,
        sender_address: Option<&str>,
        recipients: &[String],
    ) -> Result<OpenPgpComposeStatus, AppError> {
        let sender = self.resolve_sender(account_id, sender_address)?;
        let now = chrono::Utc::now().timestamp();
        let address = normalized(&sender.address);
        let defaults = self
            .storage
            .openpgp_sender_keys()?
            .into_iter()
            .find(|bound| bound.address == address);
        let sender_key = self
            .openpgp_usable_sender_key(&address, now)?
            .map(|key| key.fingerprint);
        let mut seen = HashSet::new();
        let mut keys = Vec::new();
        for recipient in recipients {
            let address = normalized(recipient);
            if address.is_empty() || !seen.insert(address.clone()) {
                continue;
            }
            let fingerprint = self
                .openpgp_recipient_key(&address, now)?
                .map(|(fingerprint, _)| fingerprint);
            keys.push(OpenPgpRecipientKey {
                address,
                fingerprint,
            });
        }
        Ok(OpenPgpComposeStatus {
            sender_key,
            encrypt_by_default: defaults.as_ref().is_some_and(|d| d.encrypt_by_default),
            sign_by_default: defaults.as_ref().is_some_and(|d| d.sign_by_default),
            recipients: keys,
        })
    }

    /// Gathers the keys for sending `draft` from `sender` with `options`.
    /// Fails before anything is queued when the sender has no usable
    /// personal key or (when encrypting) a recipient has no usable key.
    pub(crate) fn openpgp_send_material(
        &self,
        sender: &ResolvedSender,
        draft: &Draft,
        options: OpenPgpSendOptions,
    ) -> Result<OpenPgpSendMaterial, AppError> {
        let now = chrono::Utc::now().timestamp();
        let UsableSenderKey {
            public,
            secret,
            secret_ref,
            ..
        } = self
            .openpgp_usable_sender_key(&sender.address, now)?
            .ok_or_else(|| AppError::new(ErrorCode::OpenPgpSenderKeyMissing))?;
        let mut visible = Vec::new();
        let mut hidden = Vec::new();
        if options.encrypt {
            let own = openpgp::public_from_bytes(&public)?;
            if !compose::can_encrypt_to(&own, now) {
                return Err(AppError::new(ErrorCode::OpenPgpSenderKeyMissing));
            }
            visible.push(public.clone());
            let mut seen = HashSet::new();
            let addressed = draft
                .to
                .iter()
                .chain(&draft.cc)
                .map(|a| (a.address.clone(), false));
            let blind = draft
                .bcc
                .iter()
                .map(|a| (a.address.clone(), true))
                .chain(sender.bcc.iter().map(|a| (a.to_string(), true)));
            for (address, is_hidden) in addressed.chain(blind) {
                let address = normalized(&address);
                if !seen.insert(address.clone()) {
                    continue;
                }
                let (_, key) = self
                    .openpgp_recipient_key(&address, now)?
                    .ok_or_else(|| AppError::new(ErrorCode::OpenPgpRecipientKeyMissing))?;
                if is_hidden {
                    hidden.push(key);
                } else {
                    visible.push(key);
                }
            }
        }
        Ok(OpenPgpSendMaterial {
            options,
            public,
            secret,
            secret_ref,
            secrets: self.secret_store(),
            visible,
            hidden,
        })
    }

    pub(crate) fn openpgp_set_sender_defaults(
        &mut self,
        address: &str,
        encrypt_by_default: bool,
        sign_by_default: bool,
    ) -> Result<(), AppError> {
        let address = normalized(address);
        if !self.storage.openpgp_own_addresses()?.contains(&address) {
            return Err(AppError::validation("address"));
        }
        if !self.storage.set_openpgp_sender_defaults(
            &address,
            encrypt_by_default,
            sign_by_default,
        )? {
            // Defaults need a personal key to act on.
            return Err(AppError::validation("address"));
        }
        Ok(())
    }
}

impl OpenPgpSendMaterial {
    /// Signs and / or encrypts the built message. Unlocks the sender's
    /// secret key with the passphrase from the secret store.
    pub(crate) fn protect(&self, mime: &[u8]) -> Result<Vec<u8>, AppError> {
        let protection = self
            .secrets
            .get(&self.secret_ref)?
            .ok_or_else(|| AppError::new(ErrorCode::SecretMissing))?;
        let secret: SignedSecretKey = openpgp::manage::with_public_details(
            openpgp::secret_from_bytes(&self.secret)?,
            &openpgp::public_from_bytes(&self.public)?,
        );
        let parse = |rows: &[Vec<u8>]| -> Result<Vec<SignedPublicKey>, AppError> {
            rows.iter()
                .map(|bytes| openpgp::public_from_bytes(bytes))
                .collect()
        };
        let mut visible = parse(&self.visible)?;
        let mut hidden = parse(&self.hidden)?;
        // A key named both openly and in Bcc is encrypted to once, openly.
        let mut fingerprints = HashSet::new();
        visible.retain(|key| fingerprints.insert(key.fingerprint()));
        hidden.retain(|key| fingerprints.insert(key.fingerprint()));
        let now = chrono::Utc::now().timestamp();
        let signer = self
            .options
            .sign
            .then(|| (&secret, Password::from(protection.expose_secret())));
        let encrypt = self.options.encrypt.then(|| Recipients {
            visible: visible.iter().collect(),
            hidden: hidden.iter().collect(),
        });
        compose::protect(
            mime,
            &Protection {
                signer,
                encrypt,
                now,
            },
        )
    }
}
