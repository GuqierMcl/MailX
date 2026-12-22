//! Finding and decrypting OpenPGP-encrypted mail: PGP/MIME (RFC 3156
//! `multipart/encrypted`) and an armored `PGP MESSAGE` block in a text body.
//! Pure functions over bytes and keys; `app/openpgp.rs` supplies both.
//!
//! Decrypted content only ever lives in memory for the caller: nothing here
//! writes it anywhere, and the caller must not either (docs/architecture/openpgp.md).
use std::io::{Cursor, Read};

use mail_parser::{MessageParser, MessagePart, MimeHeaders, PartType};
use pgp::composed::{
    CleartextSignedMessage, Deserializable, DetachedSignature, Esk, Message, SignedPublicKey,
    SignedPublicSubKey, SignedSecretKey,
};
use pgp::packet::Signature;
use pgp::types::{Fingerprint, KeyDetails, KeyId, Password, VerifyingKey};

use super::{OpenPgpEncryptionKind, OpenPgpKeyStatus, OpenPgpSignatureStatus, fingerprint_hex};
use crate::secrets::SecretValue;
use crate::{AppError, ErrorCode};

/// Largest plaintext a message may decrypt to; also bounds decompression.
///
/// This is a safety budget of its own: widening the whole-message bound
/// (`render::MAX_MESSAGE_BYTES`) must never widen the decompression-bomb guard
/// of an untrusted encrypted payload.
pub(crate) const MAX_DECRYPTED_BYTES: usize = 100 * 1024 * 1024;
/// Nested compression layers followed before giving up.
const MAX_COMPRESSION_LAYERS: usize = 4;

const ARMOR_BEGIN: &str = "-----BEGIN PGP MESSAGE-----";
const ARMOR_END: &str = "-----END PGP MESSAGE-----";

/// The encrypted payload of a message, and the text around it for inline PGP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Encrypted {
    pub kind: OpenPgpEncryptionKind,
    /// Armored or binary OpenPGP message.
    pub payload: Vec<u8>,
    /// Inline only: body text before and after the armored block.
    pub before: String,
    pub after: String,
}

fn is_type(part: &MessagePart<'_>, ctype: &str, subtype: &str) -> bool {
    part.content_type().is_some_and(|ct| {
        ct.ctype().eq_ignore_ascii_case(ctype)
            && ct
                .subtype()
                .is_some_and(|sub| sub.eq_ignore_ascii_case(subtype))
    })
}

/// The contents of the first child of a multipart `root` with this type.
fn child_contents(
    message: &mail_parser::Message<'_>,
    root: &MessagePart<'_>,
    ctype: &str,
    subtype: &str,
) -> Option<Vec<u8>> {
    let PartType::Multipart(children) = &root.body else {
        return None;
    };
    children
        .iter()
        .filter_map(|id| message.parts.get(*id as usize))
        .find(|part| is_type(part, ctype, subtype))
        .map(|part| part.contents().to_vec())
}

/// The first text body of a message.
fn first_text<'m>(message: &'m mail_parser::Message<'_>) -> Option<&'m str> {
    message
        .text_body
        .iter()
        .find_map(|id| match &message.parts.get(*id as usize)?.body {
            PartType::Text(text) => Some(text.as_ref()),
            _ => None,
        })
}

/// Finds the encrypted part of a raw RFC 5322 message, if it has one.
pub(crate) fn find_encrypted(raw: &[u8]) -> Option<Encrypted> {
    let message = MessageParser::default().parse(raw)?;
    let root = message.parts.first()?;
    if is_type(root, "multipart", "encrypted") {
        // RFC 3156: a version part (application/pgp-encrypted) and the
        // encrypted data (application/octet-stream).
        let payload = child_contents(&message, root, "application", "octet-stream")?;
        return Some(Encrypted {
            kind: OpenPgpEncryptionKind::PgpMime,
            payload,
            before: String::new(),
            after: String::new(),
        });
    }
    let text = first_text(&message)?;
    let start = text.find(ARMOR_BEGIN)?;
    let end = start + text[start..].find(ARMOR_END)? + ARMOR_END.len();
    Some(Encrypted {
        kind: OpenPgpEncryptionKind::Inline,
        payload: text.as_bytes()[start..end].to_vec(),
        before: text[..start].trim().to_owned(),
        after: text[end..].trim().to_owned(),
    })
}

/// Who a message is encrypted to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Recipients {
    pub key_ids: Vec<KeyId>,
    pub fingerprints: Vec<Fingerprint>,
    /// A recipient is hidden ("wildcard" key ID): any secret key may fit.
    pub anonymous: bool,
}

impl Recipients {
    /// Whether `key` (its primary or any subkey) is one of the recipients.
    pub(crate) fn includes(&self, key: &SignedSecretKey) -> bool {
        if self.anonymous {
            return true;
        }
        let ids = std::iter::once((
            key.primary_key.legacy_key_id(),
            key.primary_key.fingerprint(),
        ))
        .chain(
            key.secret_subkeys
                .iter()
                .map(|sub| (sub.key.legacy_key_id(), sub.key.fingerprint())),
        );
        ids.into_iter().any(|(id, fingerprint)| {
            self.key_ids.contains(&id) || self.fingerprints.contains(&fingerprint)
        })
    }

    /// Key IDs as uppercase hex, for telling the user which key is missing.
    pub(crate) fn display_ids(&self) -> Vec<String> {
        self.key_ids
            .iter()
            .filter(|id| !id.is_wildcard())
            .map(super::key_id_hex)
            .chain(self.fingerprints.iter().map(|fp| format!("{fp:X}")))
            .collect()
    }
}

fn parse(payload: &[u8]) -> Result<Message<'_>, AppError> {
    Message::from_reader(Cursor::new(payload))
        .map(|(message, _headers)| message)
        .map_err(|_| failed())
}

fn failed() -> AppError {
    AppError::new(ErrorCode::OpenPgpDecryptFailed)
}

/// The public-key recipients of an encrypted payload.
pub(crate) fn recipients(payload: &[u8]) -> Result<Recipients, AppError> {
    let message = parse(payload)?;
    let Message::Encrypted { esk, .. } = &message else {
        return Err(failed());
    };
    let mut recipients = Recipients::default();
    for esk in esk {
        let Esk::PublicKeyEncryptedSessionKey(pkesk) = esk else {
            continue;
        };
        if let Ok(id) = pkesk.id() {
            if id.is_wildcard() {
                recipients.anonymous = true;
            } else {
                recipients.key_ids.push(*id);
            }
        } else if let Ok(fingerprint) = pkesk.fingerprint() {
            match fingerprint {
                Some(fingerprint) => recipients.fingerprints.push(fingerprint.clone()),
                None => recipients.anonymous = true,
            }
        }
    }
    Ok(recipients)
}

/// Plaintext of a payload with the key that opened it and its signature check.
pub(crate) struct Decrypted {
    pub data: Vec<u8>,
    /// Index into the `keys` passed to [`decrypt`].
    pub key_index: usize,
    pub signature: OpenPgpSignatureStatus,
}

/// Decrypts `payload` with the first of `keys` (each with the passphrase that
/// unlocks it) that works, then checks any embedded signature against
/// `verifiers`. Refuses messages without integrity protection (no MDC/AEAD)
/// and plaintext over [`MAX_DECRYPTED_BYTES`].
pub(crate) fn decrypt(
    payload: &[u8],
    keys: &[(SignedSecretKey, SecretValue)],
    verifiers: &[SignedPublicKey],
    now: i64,
) -> Result<Decrypted, AppError> {
    decrypt_limited(payload, keys, verifiers, now, MAX_DECRYPTED_BYTES)
}

/// [`decrypt`] with an explicit plaintext limit.
pub(crate) fn decrypt_limited(
    payload: &[u8],
    keys: &[(SignedSecretKey, SecretValue)],
    verifiers: &[SignedPublicKey],
    now: i64,
    limit: usize,
) -> Result<Decrypted, AppError> {
    for (key_index, (key, passphrase)) in keys.iter().enumerate() {
        let password = Password::from(passphrase.expose_secret());
        // `decrypt` refuses unprotected (SED) data; only `decrypt_legacy` reads it.
        let Ok(message) = parse(payload)?.decrypt(&password, key) else {
            continue;
        };
        let (data, signature) = read_verified(message, verifiers, now, limit)?;
        return Ok(Decrypted {
            data,
            key_index,
            signature,
        });
    }
    Err(AppError::new(ErrorCode::OpenPgpNoSecretKey))
}

fn read_verified(
    mut message: Message<'_>,
    verifiers: &[SignedPublicKey],
    now: i64,
    limit: usize,
) -> Result<(Vec<u8>, OpenPgpSignatureStatus), AppError> {
    for _ in 0..MAX_COMPRESSION_LAYERS {
        if !message.is_compressed() {
            break;
        }
        message = message.decompress().map_err(|_| failed())?;
    }
    if message.is_compressed() {
        return Err(failed());
    }
    let mut data = Vec::new();
    (&mut message)
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        // A failed integrity check (MDC/AEAD) surfaces here, at the end of the data.
        .map_err(|_| failed())?;
    if data.len() > limit {
        return Err(AppError::new(ErrorCode::OpenPgpDecryptFailed));
    }
    Ok((data, check_signatures(&message, verifiers, now)))
}

/// The best outcome over all signatures embedded in a decrypted message.
fn check_signatures(
    message: &Message<'_>,
    verifiers: &[SignedPublicKey],
    now: i64,
) -> OpenPgpSignatureStatus {
    let Message::Signed { reader, .. } = message else {
        return OpenPgpSignatureStatus::Unsigned;
    };
    let signatures = (0..reader.num_signatures())
        .filter_map(|index| reader.signature(index).map(|signature| (index, signature)));
    evaluate(signatures, verifiers, now, |index, _, component| {
        message
            .verify_nested_explicit(index, component.as_dyn())
            .is_ok()
    })
}

/// The best outcome over `signatures`: verified, else invalid (a known key
/// that does not match), else made by a key that is not imported.
/// `verify` checks one signature against the key component that issued it.
fn evaluate<'s>(
    signatures: impl IntoIterator<Item = (usize, &'s Signature)>,
    verifiers: &[SignedPublicKey],
    now: i64,
    verify: impl Fn(usize, &Signature, Component<'_>) -> bool,
) -> OpenPgpSignatureStatus {
    let mut unknown = None;
    let mut invalid = None;
    for (index, signature) in signatures {
        let Some(found) = signer(signature, verifiers, now) else {
            unknown.get_or_insert_with(|| issuer_display(signature));
            continue;
        };
        let fingerprint = fingerprint_hex(found.key);
        // A key part that may not sign (an encryption subkey, say) never
        // vouches for content, even if the mathematics check out.
        if found.may_sign && verify(index, signature, found.component) {
            return verified(found.key, fingerprint, found.status, now);
        }
        invalid.get_or_insert(fingerprint);
    }
    match (unknown, invalid) {
        (_, Some(fingerprint)) => OpenPgpSignatureStatus::Invalid {
            fingerprint: Some(fingerprint),
        },
        (Some(key_id), None) => OpenPgpSignatureStatus::UnknownKey { key_id },
        (None, None) => OpenPgpSignatureStatus::Unsigned,
    }
}

fn verified(
    key: &SignedPublicKey,
    fingerprint: String,
    key_status: OpenPgpKeyStatus,
    now: i64,
) -> OpenPgpSignatureStatus {
    let info = super::summarize(key, false, None, now);
    OpenPgpSignatureStatus::Verified {
        fingerprint,
        signer: info.user_ids.first().map(|id| id.value.clone()),
        key_status,
        signer_addresses: info
            .user_ids
            .iter()
            .filter(|id| !id.revoked)
            .filter_map(|id| id.email.clone())
            .collect(),
        matches_sender: false,
    }
}

/// The primary key or subkey that made a signature.
#[derive(Clone, Copy)]
pub(crate) enum Component<'k> {
    Primary(&'k SignedPublicKey),
    Subkey(&'k SignedPublicSubKey),
}

impl Component<'_> {
    fn as_dyn(&self) -> &dyn VerifyingKey {
        match self {
            Component::Primary(key) => *key,
            Component::Subkey(sub) => *sub,
        }
    }

    /// Checks a signature made directly over `data` (detached or cleartext).
    fn verifies(&self, signature: &Signature, data: &[u8]) -> bool {
        match self {
            Component::Primary(key) => signature.verify(*key, data).is_ok(),
            Component::Subkey(sub) => signature.verify(*sub, data).is_ok(),
        }
    }
}

/// The imported key part that issued a signature.
struct Signer<'k> {
    key: &'k SignedPublicKey,
    component: Component<'k>,
    /// The part's key flags allow signing.
    may_sign: bool,
    /// The weaker of the key's and the part's status.
    status: OpenPgpKeyStatus,
}

/// The imported key, and its primary or subkey, that issued `signature`.
fn signer<'k>(
    signature: &Signature,
    verifiers: &'k [SignedPublicKey],
    now: i64,
) -> Option<Signer<'k>> {
    let fingerprints = signature.issuer_fingerprint();
    let ids = signature.issuer_key_id();
    let issued = |fingerprint: Fingerprint, id: KeyId| {
        fingerprints.iter().any(|fp| **fp == fingerprint) || ids.iter().any(|known| **known == id)
    };
    verifiers.iter().find_map(|key| {
        let primary = issued(key.fingerprint(), key.legacy_key_id());
        let sub = (!primary)
            .then(|| {
                key.public_subkeys
                    .iter()
                    .find(|sub| issued(sub.key.fingerprint(), sub.key.legacy_key_id()))
            })
            .flatten();
        if !primary && sub.is_none() {
            return None;
        }
        let (info, usage) = super::summarize_with_usage(key, false, None, now);
        Some(match sub {
            None => Signer {
                key,
                component: Component::Primary(key),
                may_sign: usage.sign,
                status: info.status,
            },
            Some(sub) => {
                let part = info
                    .subkeys
                    .iter()
                    .find(|part| part.fingerprint == fingerprint_hex(&sub.key));
                Signer {
                    key,
                    component: Component::Subkey(sub),
                    may_sign: part.is_some_and(|part| part.can_sign),
                    status: part.map_or(info.status, |part| {
                        super::worst_status(info.status, part.status)
                    }),
                }
            }
        })
    })
}

/// A signature carried next to the content it signs: RFC 3156
/// `multipart/signed`, or a cleartext-signed (`BEGIN PGP SIGNED MESSAGE`)
/// block in a text body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SignedContent {
    /// The signed MIME entity, canonicalized to CRLF, and the armored
    /// `application/pgp-signature` part.
    Mime { signed: Vec<u8>, signature: Vec<u8> },
    /// The whole cleartext-signed block, armor included.
    Cleartext { block: String },
}

const CLEARTEXT_BEGIN: &str = "-----BEGIN PGP SIGNED MESSAGE-----";
const SIGNATURE_END: &str = "-----END PGP SIGNATURE-----";

/// Finds the signature of a raw RFC 5322 message or a decrypted PGP/MIME
/// entity: a root `multipart/signed`, else a cleartext-signed block that is
/// the whole of a plain-text message. A block next to other text or an HTML
/// alternative does not count: the reader would show unsigned content under
/// the signature. Signatures nested deeper (forwarded mail) are not checked.
pub(crate) fn find_signed(raw: &[u8]) -> Option<SignedContent> {
    let message = MessageParser::default().parse(raw)?;
    let root = message.parts.first()?;
    if is_type(root, "multipart", "signed") {
        let boundary = root.content_type()?.attribute("boundary")?;
        let signature = child_contents(&message, root, "application", "pgp-signature")?;
        let body = raw.get(root.offset_body as usize..root.offset_end as usize)?;
        let signed = canonical_crlf(first_part(body, boundary)?);
        return Some(SignedContent::Mime { signed, signature });
    }
    if !(root.content_type().is_none() || is_type(root, "text", "plain")) {
        return None;
    }
    let text = first_text(&message)?.trim();
    (text.starts_with(CLEARTEXT_BEGIN) && text.ends_with(SIGNATURE_END)).then(|| {
        SignedContent::Cleartext {
            block: text.to_owned(),
        }
    })
}

/// The raw bytes of the first body part of a multipart body, exactly as
/// RFC 3156 signs them: from after the first delimiter line up to (not
/// including) the line break before the next delimiter.
fn first_part<'b>(body: &'b [u8], boundary: &str) -> Option<&'b [u8]> {
    let delimiter = format!("--{boundary}");
    let is_delimiter = |at: usize| {
        let rest = &body[at..];
        if !rest.starts_with(delimiter.as_bytes()) {
            return false;
        }
        let line_end = rest
            .iter()
            .position(|byte| *byte == b'\n')
            .unwrap_or(rest.len());
        rest[delimiter.len()..line_end]
            .iter()
            .all(|byte| matches!(byte, b'-' | b' ' | b'\t' | b'\r'))
    };
    let line_starts = std::iter::once(0).chain(
        body.iter()
            .enumerate()
            .filter(|(_, byte)| **byte == b'\n')
            .map(|(index, _)| index + 1)
            .filter(|index| *index < body.len()),
    );
    let mut delimiters = line_starts.filter(|at| is_delimiter(*at));
    let first = delimiters.next()?;
    let start = first + body[first..].iter().position(|byte| *byte == b'\n')? + 1;
    let next = delimiters.next()?;
    let mut end = next.checked_sub(1)?;
    if end > start && body[end - 1] == b'\r' {
        end -= 1;
    }
    body.get(start..end.max(start))
}

/// Converts bare LF line endings to CRLF, keeping existing CRLF.
fn canonical_crlf(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 32);
    for (index, byte) in data.iter().enumerate() {
        if *byte == b'\n' && (index == 0 || data[index - 1] != b'\r') {
            out.push(b'\r');
        }
        out.push(*byte);
    }
    out
}

/// Checks a signature found by [`find_signed`] against imported public keys.
/// Content that cannot be parsed as a signature counts as invalid.
pub(crate) fn verify_signed(
    content: &SignedContent,
    verifiers: &[SignedPublicKey],
    now: i64,
) -> OpenPgpSignatureStatus {
    let malformed = || OpenPgpSignatureStatus::Invalid { fingerprint: None };
    match content {
        SignedContent::Mime { signed, signature } => {
            let Ok(armored) = std::str::from_utf8(signature) else {
                return malformed();
            };
            let Ok((signatures, _)) = DetachedSignature::from_string_many(armored) else {
                return malformed();
            };
            let signatures: Vec<Signature> = signatures
                .filter_map(Result::ok)
                .map(|detached| detached.signature)
                .collect();
            if signatures.is_empty() {
                return malformed();
            }
            evaluate(
                signatures.iter().enumerate(),
                verifiers,
                now,
                |_, signature, component| component.verifies(signature, signed),
            )
        }
        SignedContent::Cleartext { block } => {
            let Ok((message, _)) = CleartextSignedMessage::from_string(block) else {
                return malformed();
            };
            let text = message.signed_text();
            evaluate(
                message.signatures().iter().enumerate(),
                verifiers,
                now,
                |_, signature, component| component.verifies(signature, text.as_bytes()),
            )
        }
    }
}

/// The readable text of a cleartext-signed block (dash-escaping removed).
#[cfg(test)]
pub(crate) fn cleartext_text(block: &str) -> Option<String> {
    CleartextSignedMessage::from_string(block)
        .ok()
        .map(|(message, _)| {
            message
                .signed_text()
                .replace("\r\n", "\n")
                .trim_end()
                .to_owned()
        })
}

fn issuer_display(signature: &Signature) -> Option<String> {
    signature
        .issuer_fingerprint()
        .first()
        .map(|fp| format!("{fp:X}"))
        .or_else(|| {
            signature
                .issuer_key_id()
                .first()
                .map(|id| super::key_id_hex(id))
        })
}

/// The protected `Subject` of a decrypted PGP/MIME entity (Thunderbird and
/// others hide the real subject inside the encryption).
pub(crate) fn protected_subject(entity: &[u8]) -> Option<String> {
    let message = MessageParser::default().parse(entity)?;
    message
        .subject()
        .map(str::trim)
        .filter(|subject| !subject.is_empty())
        .map(str::to_owned)
}
