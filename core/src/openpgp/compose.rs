//! Protecting an outgoing message with OpenPGP (RFC 3156 PGP/MIME), the way
//! Thunderbird sends it (docs/architecture/openpgp.md):
//!
//! - signed only: `multipart/signed` with a detached signature over the
//!   original content entity;
//! - encrypted (optionally signed inside): `multipart/encrypted` whose payload
//!   is the content entity with protected headers (`protected-headers="v1"`,
//!   the real Subject, From, To, Cc, Reply-To), while the outer Subject
//!   becomes `...`.
//!
//! Works on the bytes the MIME builder produced: its top-level `Content-*`
//! headers and body become the protected entity, every other header stays
//! outside.
use pgp::composed::{
    ArmorOptions, DetachedSignature, MessageBuilder, SignedPublicKey, SignedSecretKey,
};
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::types::{KeyDetails, Password, SigningKey};

use super::{OpenPgpKeyStatus, clean, summarize_with_usage};
use crate::{AppError, ErrorCode};

/// Subject shown outside an encrypted message, as Thunderbird does.
pub(crate) const HIDDEN_SUBJECT: &str = "...";
const HASH: HashAlgorithm = HashAlgorithm::Sha256;
const MICALG: &str = "pgp-sha256";
/// Headers repeated inside the encryption (protected headers).
const PROTECTED: [&str; 5] = ["subject", "from", "to", "cc", "reply-to"];

fn internal<E>(_: E) -> AppError {
    AppError::new(ErrorCode::Internal)
}

/// One header as it appears in the message, folded lines included.
struct Header<'a> {
    name: String,
    raw: &'a [u8],
}

/// Splits a message into its header lines (with folding) and body.
fn split(mime: &[u8]) -> Result<(Vec<Header<'_>>, &[u8]), AppError> {
    let end = mime
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| internal(()))?;
    let head = &mime[..end + 2];
    let body = &mime[end + 4..];
    let mut headers: Vec<Header<'_>> = Vec::new();
    let mut start = 0;
    while start < head.len() {
        // A header runs until a CRLF not followed by whitespace.
        let mut cursor = start;
        let stop = loop {
            let Some(offset) = head[cursor..].windows(2).position(|w| w == b"\r\n") else {
                break head.len();
            };
            let line_end = cursor + offset + 2;
            if line_end < head.len() && matches!(head[line_end], b' ' | b'\t') {
                cursor = line_end;
                continue;
            }
            break line_end;
        };
        let raw = &head[start..stop];
        let name = raw
            .iter()
            .position(|byte| *byte == b':')
            .map(|colon| {
                String::from_utf8_lossy(&raw[..colon])
                    .trim()
                    .to_ascii_lowercase()
            })
            .ok_or_else(|| internal(()))?;
        headers.push(Header { name, raw });
        start = stop;
    }
    Ok((headers, body))
}

/// A boundary that does not occur in `content`.
fn boundary(content: &[u8]) -> String {
    loop {
        let candidate = format!("------------{}", uuid::Uuid::new_v4().simple());
        if !content
            .windows(candidate.len())
            .any(|window| window == candidate.as_bytes())
        {
            return candidate;
        }
    }
}

/// The key component to sign with: the primary key when it may sign, else
/// the newest valid signing subkey.
fn signing_key(key: &SignedSecretKey, now: i64) -> Option<&dyn SigningKey> {
    // Only self-signatures count: third-party certifications carry no flags.
    let public = clean(key.to_public_key())?;
    let (info, usage) = summarize_with_usage(&public, true, None, now);
    if info.status != OpenPgpKeyStatus::Valid {
        return None;
    }
    if usage.sign {
        return Some(&key.primary_key);
    }
    let mut signing: Vec<_> = info
        .subkeys
        .iter()
        .filter(|sub| sub.status == OpenPgpKeyStatus::Valid && sub.can_sign)
        .collect();
    // RFC 3339 times in UTC compare correctly as text.
    signing.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    signing.into_iter().find_map(|sub| {
        key.secret_subkeys
            .iter()
            .find(|secret| format!("{:X}", secret.key.fingerprint()) == sub.fingerprint)
            .map(|secret| &secret.key as &dyn SigningKey)
    })
}

/// The subkeys (or primary) of `key` that may receive encrypted mail now.
fn encryption_targets(key: &SignedPublicKey, now: i64) -> Vec<EncryptionTarget<'_>> {
    let (info, usage) = summarize_with_usage(key, false, None, now);
    if info.status != OpenPgpKeyStatus::Valid {
        return Vec::new();
    }
    let subkeys: Vec<EncryptionTarget<'_>> = info
        .subkeys
        .iter()
        .filter(|sub| sub.status == OpenPgpKeyStatus::Valid && sub.can_encrypt)
        .filter_map(|sub| {
            key.public_subkeys
                .iter()
                .find(|public| format!("{:X}", public.key.fingerprint()) == sub.fingerprint)
                .map(|public| EncryptionTarget::Subkey(&public.key))
        })
        .collect();
    if !subkeys.is_empty() {
        return subkeys;
    }
    if usage.encrypt {
        // A primary key that encrypts itself (old RSA keys).
        return vec![EncryptionTarget::Primary(&key.primary_key)];
    }
    Vec::new()
}

enum EncryptionTarget<'k> {
    Primary(&'k pgp::packet::PublicKey),
    Subkey(&'k pgp::packet::PublicSubkey),
}

/// Whether `key` can receive encrypted mail now.
pub(crate) fn can_encrypt_to(key: &SignedPublicKey, now: i64) -> bool {
    !encryption_targets(key, now).is_empty()
}

/// Whether `key` (a stored secret key) can sign now.
#[cfg(test)]
pub(crate) fn can_sign_with(key: &SignedSecretKey, now: i64) -> bool {
    signing_key(key, now).is_some()
}

/// How to protect a message.
pub(crate) struct Protection<'a> {
    /// The sender's key and the passphrase unlocking it; required to sign.
    pub signer: Option<(&'a SignedSecretKey, Password)>,
    /// `None` signs only. Each recipient's key, plus the sender's own key so
    /// the Sent copy stays readable.
    pub encrypt: Option<Recipients<'a>>,
    pub now: i64,
}

pub(crate) struct Recipients<'a> {
    /// To, Cc and the sender: their key IDs appear in the message.
    pub visible: Vec<&'a SignedPublicKey>,
    /// Bcc: encrypted to with a hidden key ID so other recipients cannot see them.
    pub hidden: Vec<&'a SignedPublicKey>,
}

/// Turns the builder's message into a signed and/or encrypted PGP/MIME message.
pub(crate) fn protect(mime: &[u8], protection: &Protection<'_>) -> Result<Vec<u8>, AppError> {
    let (headers, body) = split(mime)?;
    let is_content = |header: &Header<'_>| header.name.starts_with("content-");
    let mut entity = Vec::with_capacity(mime.len() + 512);
    let signer = match &protection.signer {
        Some((key, password)) => Some((
            signing_key(key, protection.now)
                .ok_or_else(|| AppError::new(ErrorCode::OpenPgpSenderKeyMissing))?,
            // `Password` is not `Clone`; copy its bytes (zeroized on drop).
            Password::from(&password.read()[..]),
        )),
        None => None,
    };

    match &protection.encrypt {
        None => {
            let signer = signer.ok_or_else(|| internal(()))?;
            for header in headers.iter().filter(|header| is_content(header)) {
                entity.extend_from_slice(header.raw);
            }
            entity.extend_from_slice(b"\r\n");
            entity.extend_from_slice(body);
            let signature = DetachedSignature::sign_binary_data(
                rand::rngs::OsRng,
                &Box::new(signer.0),
                &signer.1,
                HASH,
                &entity[..],
            )
            .map_err(|_| AppError::new(ErrorCode::OpenPgpWrongPassphrase))?
            .to_armored_string(ArmorOptions::default())
            .map_err(internal)?;
            let boundary = boundary(&entity);
            let mut out = outer(&headers, false);
            out.extend_from_slice(
                format!(
                    "Content-Type: multipart/signed; micalg={MICALG};\r\n protocol=\"application/pgp-signature\";\r\n boundary=\"{boundary}\"\r\n\r\n\
                     This is an OpenPGP/MIME signed message (RFC 4880 and 3156)\r\n--{boundary}\r\n"
                )
                .as_bytes(),
            );
            out.extend_from_slice(&entity);
            out.extend_from_slice(
                format!(
                    "\r\n--{boundary}\r\nContent-Type: application/pgp-signature; name=\"OpenPGP_signature.asc\"\r\n\
                     Content-Description: OpenPGP digital signature\r\n\
                     Content-Disposition: attachment; filename=\"OpenPGP_signature.asc\"\r\n\r\n"
                )
                .as_bytes(),
            );
            out.extend_from_slice(crlf(&signature).as_bytes());
            out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            Ok(out)
        }
        Some(recipients) => {
            for header in headers.iter().filter(|header| is_content(header)) {
                if header.name == "content-type" {
                    let trimmed = header.raw.strip_suffix(b"\r\n").unwrap_or(header.raw);
                    entity.extend_from_slice(trimmed);
                    entity.extend_from_slice(b"; protected-headers=\"v1\"\r\n");
                } else {
                    entity.extend_from_slice(header.raw);
                }
            }
            for name in PROTECTED {
                for header in headers.iter().filter(|header| header.name == name) {
                    entity.extend_from_slice(header.raw);
                }
            }
            entity.extend_from_slice(b"\r\n");
            entity.extend_from_slice(body);

            let mut rng = rand::rngs::OsRng;
            let mut builder = MessageBuilder::from_bytes("", entity)
                .seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
            let mut targets = 0;
            for (keys, hidden) in [(&recipients.visible, false), (&recipients.hidden, true)] {
                for key in keys.iter() {
                    let found = encryption_targets(key, protection.now);
                    if found.is_empty() {
                        return Err(AppError::new(ErrorCode::OpenPgpRecipientKeyMissing));
                    }
                    for target in found {
                        let added = match (target, hidden) {
                            (EncryptionTarget::Primary(k), false) => {
                                builder.encrypt_to_key(&mut rng, k).map(|_| ())
                            }
                            (EncryptionTarget::Primary(k), true) => {
                                builder.encrypt_to_key_anonymous(&mut rng, k).map(|_| ())
                            }
                            (EncryptionTarget::Subkey(k), false) => {
                                builder.encrypt_to_key(&mut rng, k).map(|_| ())
                            }
                            (EncryptionTarget::Subkey(k), true) => {
                                builder.encrypt_to_key_anonymous(&mut rng, k).map(|_| ())
                            }
                        };
                        added.map_err(internal)?;
                        targets += 1;
                    }
                }
            }
            if targets == 0 {
                return Err(AppError::new(ErrorCode::OpenPgpRecipientKeyMissing));
            }
            let signing = signer.is_some();
            if let Some((key, password)) = signer {
                builder.sign(key, password, HASH);
            }
            // Only unlocking the signing key can fail on the passphrase.
            let armored = builder
                .to_armored_string(rng, ArmorOptions::default())
                .map_err(|_| {
                    AppError::new(if signing {
                        ErrorCode::OpenPgpWrongPassphrase
                    } else {
                        ErrorCode::Internal
                    })
                })?;
            let boundary = boundary(armored.as_bytes());
            let mut out = outer(&headers, true);
            out.extend_from_slice(
                format!(
                    "Content-Type: multipart/encrypted;\r\n protocol=\"application/pgp-encrypted\";\r\n boundary=\"{boundary}\"\r\n\r\n\
                     This is an OpenPGP/MIME encrypted message (RFC 4880 and 3156)\r\n\
                     --{boundary}\r\nContent-Type: application/pgp-encrypted\r\n\
                     Content-Description: PGP/MIME version identification\r\n\r\nVersion: 1\r\n\r\n\
                     --{boundary}\r\nContent-Type: application/octet-stream; name=\"encrypted.asc\"\r\n\
                     Content-Description: OpenPGP encrypted message\r\n\
                     Content-Disposition: inline; filename=\"encrypted.asc\"\r\n\r\n"
                )
                .as_bytes(),
            );
            out.extend_from_slice(crlf(&armored).as_bytes());
            out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            Ok(out)
        }
    }
}

/// The non-content headers, with the Subject hidden when encrypting, and a
/// `MIME-Version`.
fn outer(headers: &[Header<'_>], hide_subject: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut has_version = false;
    for header in headers {
        if header.name.starts_with("content-") {
            continue;
        }
        if header.name == "mime-version" {
            has_version = true;
        }
        if hide_subject && header.name == "subject" {
            out.extend_from_slice(format!("Subject: {HIDDEN_SUBJECT}\r\n").as_bytes());
            continue;
        }
        out.extend_from_slice(header.raw);
    }
    if !has_version {
        out.extend_from_slice(b"MIME-Version: 1.0\r\n");
    }
    out
}

/// Armored text with CRLF line endings and no trailing line break.
fn crlf(text: &str) -> String {
    text.trim_end().replace("\r\n", "\n").replace('\n', "\r\n")
}
