//! Decrypting a downloaded message for the reader (docs/architecture/openpgp.md).
//!
//! The plaintext exists only in the returned value: nothing is written to the
//! database, the search index, the body cache or any log. Each call decrypts
//! again from the stored raw message.
use super::super::MailxCore;
use crate::app::{AttachmentFile, AttachmentInfo};
use crate::mail::filename::safe_file_name;
use crate::mail::render;
use crate::openpgp::message::{self, Decrypted, Encrypted};
use crate::openpgp::{
    self, OpenPgpDecryptedAttachment, OpenPgpDecryptedMessage, OpenPgpEncryptionKind,
    OpenPgpMessageResult, OpenPgpSignatureStatus,
};
use crate::storage::bodies::{BodyIdentity, StoredBlob};
use crate::{AppError, ErrorCode};
use pgp::composed::SignedPublicKey;

/// A message opened as far as the stored keys allow. Built once per call and
/// consumed at once, so the large variant is not worth boxing.
#[allow(clippy::large_enum_variant)]
pub(super) enum Opened<T = (BodyIdentity, StoredBlob)> {
    NotEncrypted,
    /// Signed only; the status already compares the signer with the sender.
    Signed(OpenPgpSignatureStatus),
    NoSecretKey(OpenPgpMessageResult),
    Decrypted {
        encrypted: Encrypted,
        decrypted: Decrypted,
        fingerprint: String,
        sender: String,
        verifiers: Vec<SignedPublicKey>,
        /// The stored message this was decrypted from, to notice it changing.
        origin: T,
    },
}

fn missing() -> AppError {
    AppError::new(ErrorCode::NotFound)
}

impl MailxCore {
    /// Decrypts a downloaded message with a stored secret key and checks any
    /// signature inside against the stored public keys. A message without
    /// OpenPGP encryption gives `notEncrypted`; one encrypted only to keys
    /// that are not stored gives `noSecretKey`.
    pub async fn openpgp_decrypt_message(
        &self,
        email_id: String,
    ) -> Result<OpenPgpMessageResult, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || core.openpgp_decrypt_blocking(&email_id))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// One attachment of a decrypted PGP/MIME message, for saving. `index` is
    /// an `OpenPgpDecryptedAttachment::index` from the decrypted message.
    pub async fn openpgp_decrypted_attachment(
        &self,
        email_id: String,
        index: u32,
    ) -> Result<AttachmentFile, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || core.openpgp_attachment_blocking(&email_id, index))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    pub(crate) fn openpgp_attachment_blocking(
        &self,
        email_id: &str,
        index: u32,
    ) -> Result<AttachmentFile, AppError> {
        let Opened::Decrypted {
            encrypted,
            decrypted,
            ..
        } = self.openpgp_open(email_id)?
        else {
            return Err(missing());
        };
        if encrypted.kind != OpenPgpEncryptionKind::PgpMime {
            return Err(missing());
        }
        let index = usize::try_from(index).map_err(|_| missing())?;
        let entity = decrypted.data;
        let rendered = render::render(&entity, email_id).map_err(|_| missing())?;
        let part = rendered
            .parts
            .iter()
            .find(|part| part.part_index == index && !part.is_inline)
            .ok_or_else(missing)?;
        let content = render::attachment_content(&entity, index).map_err(|_| missing())?;
        Ok(AttachmentFile {
            info: AttachmentInfo {
                file_name: safe_file_name(part.filename.as_deref(), &part.mime_type),
                mime_type: part.mime_type.clone(),
                size: content.bytes.len() as u64,
            },
            bytes: content.bytes,
        })
    }

    pub(crate) fn openpgp_decrypt_blocking(
        &self,
        email_id: &str,
    ) -> Result<OpenPgpMessageResult, AppError> {
        Ok(match self.openpgp_open(email_id)? {
            Opened::NotEncrypted => OpenPgpMessageResult::NotEncrypted,
            Opened::Signed(signature) => OpenPgpMessageResult::Signed { signature },
            Opened::NoSecretKey(result) => result,
            Opened::Decrypted {
                encrypted,
                decrypted,
                fingerprint,
                sender,
                verifiers,
                ..
            } => OpenPgpMessageResult::Decrypted {
                message: present(
                    email_id,
                    encrypted,
                    decrypted,
                    fingerprint,
                    &sender,
                    &verifiers,
                ),
            },
        })
    }

    /// Reads the stored raw message and decrypts it. Key parsing, unlocking and
    /// decryption run without the account service lock.
    pub(super) fn openpgp_open(&self, email_id: &str) -> Result<Opened, AppError> {
        let should_upgrade = {
            let service = self.read_accounts()?;
            let identity = service.body_identity(email_id)?;
            service.body_is_partial(&identity)? && service.body_can_fetch_remote(&identity)?
        };
        if should_upgrade {
            self.ensure_full_body_blocking(email_id)?;
        }
        let (identity, raw, blobs, sender) = {
            let service = self.read_accounts()?;
            let identity = service.body_identity(email_id)?;
            let (raw, _) = service
                .body_stamp(&identity)?
                .ok_or_else(|| AppError::new(ErrorCode::BodyNotCached))?;
            let sender = service.get_email(email_id)?.summary.from.address;
            (identity, raw, service.body_blobs(), sender)
        };
        let bytes = blobs.read(&raw).map_err(|_| missing())?;
        let raw_blob = raw.clone();
        let unchanged = self
            .read_accounts()?
            .body_stamp(&identity)?
            .is_some_and(|(current, _)| current == raw);
        if !unchanged {
            return Err(missing());
        }
        self.openpgp_open_bytes(&bytes, sender, (identity, raw_blob))
    }

    fn openpgp_open_bytes<T>(
        &self,
        bytes: &[u8],
        sender: String,
        origin: T,
    ) -> Result<Opened<T>, AppError> {
        // Finding the payload parses untrusted MIME: a panic there only means
        // "not encrypted", never a broken reader.
        let Some(encrypted) = crate::diagnostics::addon(|| message::find_encrypted(bytes), || None)
        else {
            return self.openpgp_check_signed(bytes, &sender);
        };
        // Parsing attacker-controlled PKESK data stays inside the add-on boundary
        // (docs/architecture/reading-first.md): a panic fails this message only.
        let recipients = crate::diagnostics::addon(
            || message::recipients(&encrypted.payload),
            || Err(AppError::new(ErrorCode::OpenPgpDecryptFailed)),
        )?;

        let (secret_rows, public_rows, secrets) = {
            let service = self.read_accounts()?;
            let (secret_rows, public_rows) = service.openpgp_decryption_material()?;
            (secret_rows, public_rows, service.secret_store())
        };
        let mut keys = Vec::new();
        for (secret, secret_ref) in secret_rows {
            let Ok(key) = openpgp::secret_from_bytes(&secret) else {
                continue;
            };
            if !recipients.includes(&key) {
                continue;
            }
            // A missing entry means the key can no longer be unlocked; a
            // locked or unavailable store is an error the user can act on.
            let Some(passphrase) = secrets.get(&secret_ref)? else {
                continue;
            };
            keys.push((key, passphrase));
        }
        if keys.is_empty() {
            return Ok(Opened::NoSecretKey(OpenPgpMessageResult::NoSecretKey {
                encryption: encrypted.kind,
                recipient_key_ids: recipients.display_ids(),
            }));
        }
        let verifiers = public_keys(&public_rows);
        let now = chrono::Utc::now().timestamp();
        let decrypted = crate::diagnostics::addon(
            || message::decrypt(&encrypted.payload, &keys, &verifiers, now),
            || Err(AppError::new(ErrorCode::OpenPgpDecryptFailed)),
        )?;
        let fingerprint =
            openpgp::fingerprint_hex(keys[decrypted.key_index].0.primary_key.public_key());
        Ok(Opened::Decrypted {
            encrypted,
            decrypted,
            fingerprint,
            sender,
            verifiers,
            origin,
        })
    }

    /// The caller provides authorized ciphertext and the frozen sender. No
    /// mailbox id, cache fill or fallback to a live message is possible here.
    pub(crate) fn open_backup_envelope(
        &self,
        bytes: &[u8],
        sender: String,
    ) -> Result<(Vec<u8>, String, bool), AppError> {
        let Opened::Decrypted {
            decrypted,
            fingerprint,
            encrypted,
            ..
        } = self.openpgp_open_bytes(bytes, sender, ())?
        else {
            return Err(AppError::new(ErrorCode::OpenPgpDecryptFailed));
        };
        Ok((
            decrypted.data,
            fingerprint,
            encrypted.kind == OpenPgpEncryptionKind::Inline,
        ))
    }

    /// A message that is not encrypted: checks a `multipart/signed` or
    /// cleartext signature, if it has one.
    fn openpgp_check_signed<T>(&self, bytes: &[u8], sender: &str) -> Result<Opened<T>, AppError> {
        let Some(signed) = crate::diagnostics::addon(|| message::find_signed(bytes), || None)
        else {
            return Ok(Opened::NotEncrypted);
        };
        let public_rows = self.read_accounts()?.openpgp_decryption_material()?.1;
        let verifiers = public_keys(&public_rows);
        let now = chrono::Utc::now().timestamp();
        let mut signature = crate::diagnostics::addon(
            || message::verify_signed(&signed, &verifiers, now),
            || OpenPgpSignatureStatus::Invalid { fingerprint: None },
        );
        compare_sender(&mut signature, sender);
        Ok(Opened::Signed(signature))
    }
}

fn public_keys(rows: &[Vec<u8>]) -> Vec<SignedPublicKey> {
    rows.iter()
        .filter_map(|bytes| openpgp::public_from_bytes(bytes).ok())
        .collect()
}

/// Sets `matches_sender` on a verified signature.
fn compare_sender(signature: &mut OpenPgpSignatureStatus, sender: &str) {
    if let OpenPgpSignatureStatus::Verified {
        signer_addresses,
        matches_sender,
        ..
    } = signature
    {
        let sender = sender.trim().to_lowercase();
        *matches_sender = signer_addresses.contains(&sender);
    }
}

/// Turns decrypted bytes into what the reader shows.
fn present(
    email_id: &str,
    encrypted: Encrypted,
    decrypted: Decrypted,
    fingerprint: String,
    sender: &str,
    verifiers: &[SignedPublicKey],
) -> OpenPgpDecryptedMessage {
    let mut signature = decrypted.signature;
    // Thunderbird and others may sign first (`multipart/signed`) and encrypt
    // the result instead of embedding the signature.
    if signature == OpenPgpSignatureStatus::Unsigned
        && encrypted.kind == OpenPgpEncryptionKind::PgpMime
        && let Some(signed) =
            crate::diagnostics::addon(|| message::find_signed(&decrypted.data), || None)
    {
        let now = chrono::Utc::now().timestamp();
        signature = crate::diagnostics::addon(
            || message::verify_signed(&signed, verifiers, now),
            || OpenPgpSignatureStatus::Invalid { fingerprint: None },
        );
    }
    compare_sender(&mut signature, sender);
    match encrypted.kind {
        OpenPgpEncryptionKind::Inline => OpenPgpDecryptedMessage {
            encryption: OpenPgpEncryptionKind::Inline,
            decrypted_with: fingerprint,
            subject: None,
            // Only the encrypted block: text around it is unprotected and
            // must not appear under the "decrypted" / "signed" status.
            text: String::from_utf8_lossy(&decrypted.data).trim().to_owned(),
            has_html: false,
            has_unencrypted_text: !encrypted.before.is_empty() || !encrypted.after.is_empty(),
            truncated: false,
            attachments: Vec::new(),
            signature,
        },
        OpenPgpEncryptionKind::PgpMime => {
            let entity = decrypted.data;
            let subject =
                crate::diagnostics::addon(|| message::protected_subject(&entity), || None);
            let rendered =
                crate::diagnostics::addon(|| render::render(&entity, email_id).ok(), || None);
            let has_html = rendered
                .as_ref()
                .is_some_and(|rendered| rendered.sanitized_html.is_some());
            let (text, truncated, attachments) = match rendered {
                Some(rendered) => (
                    rendered.plain_text.unwrap_or_default(),
                    rendered.truncated,
                    rendered
                        .parts
                        .iter()
                        .filter(|part| !part.is_inline)
                        // The detached signature was checked above.
                        .filter(|part| {
                            !part
                                .mime_type
                                .eq_ignore_ascii_case("application/pgp-signature")
                        })
                        .filter_map(|part| {
                            Some(OpenPgpDecryptedAttachment {
                                index: u32::try_from(part.part_index).ok()?,
                                file_name: safe_file_name(
                                    part.filename.as_deref(),
                                    &part.mime_type,
                                ),
                                mime_type: part.mime_type.clone(),
                                size: part.size,
                            })
                        })
                        .collect(),
                ),
                // Not a MIME entity after all: show the bytes as text.
                None => (
                    String::from_utf8_lossy(&entity).into_owned(),
                    false,
                    Vec::new(),
                ),
            };
            OpenPgpDecryptedMessage {
                encryption: OpenPgpEncryptionKind::PgpMime,
                decrypted_with: fingerprint,
                subject,
                text,
                has_html,
                has_unencrypted_text: false,
                truncated,
                attachments,
                signature,
            }
        }
    }
}
