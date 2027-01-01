//! OpenPGP key handling for the key manager (docs/architecture/openpgp.md):
//! reading key files, keeping only verified self-signatures, merging updates
//! into stored keys, and re-protecting imported secret keys with a passphrase
//! MailX generates and keeps in the system secret store.
//!
//! Nothing here touches storage or the secret store; `app/openpgp.rs` does.
pub(crate) mod compose;
pub(crate) mod lookup;
pub(crate) mod manage;
pub(crate) mod message;
mod types;

#[cfg(test)]
mod compose_tests;
#[cfg(test)]
mod manage_tests;
#[cfg(test)]
mod message_tests;
#[cfg(test)]
pub(crate) mod tests;

pub use types::*;

use std::io::Cursor;

use base64::Engine as _;
use chrono::{SecondsFormat, TimeZone, Utc};
use pgp::composed::{
    ArmorOptions, Deserializable, PublicOrSecret, SignedKeyDetails, SignedPublicKey,
    SignedPublicSubKey, SignedSecretKey,
};
use pgp::crypto::ecc_curve::ECCCurve;
use pgp::packet::{KeyFlags, PublicKey as PrimaryPublicKey, Signature, SignatureType};
use pgp::ser::Serialize as _;
use pgp::types::{
    KeyDetails, Password, PublicParams, SignedUser, SignedUserAttribute, Tag, Timestamp,
};
use rand::RngCore as _;
use zeroize::Zeroizing;

use crate::secrets::SecretValue;
use crate::{AppError, ErrorCode};

/// Armored blocks start with this; anything else is read as binary packets.
const ARMOR_BEGIN: &[u8] = b"-----BEGIN PGP ";
const ARMOR_END: &[u8] = b"-----END PGP ";
/// Upper bound on parse results walked per block, so damaged input that keeps
/// yielding errors cannot spin.
const MAX_PARSE_RESULTS: usize = MAX_OPENPGP_IMPORT_KEYS * 4;

/// One key read from import data, after cleaning.
#[derive(Clone, Debug)]
pub(crate) struct ParsedKey {
    /// Only self-signatures that verify against the primary key.
    pub public: SignedPublicKey,
    /// The transferable secret key, still under the passphrase it came with.
    pub secret: Option<SignedSecretKey>,
}

impl ParsedKey {
    pub(crate) fn fingerprint(&self) -> String {
        fingerprint_hex(&self.public)
    }
}

/// The raw bytes of a key source, bounded by [`MAX_OPENPGP_IMPORT_BYTES`].
pub(crate) fn source_bytes(source: &OpenPgpKeySource) -> Result<Vec<u8>, AppError> {
    let bytes = match source {
        OpenPgpKeySource::Armored { text } => {
            if text.len() > MAX_OPENPGP_IMPORT_BYTES {
                return Err(AppError::new(ErrorCode::OpenPgpKeyTooLarge));
            }
            text.as_bytes().to_vec()
        }
        OpenPgpKeySource::File { base64 } => {
            // Four base64 characters carry three bytes.
            if base64.len() / 4 * 3 > MAX_OPENPGP_IMPORT_BYTES + 3 {
                return Err(AppError::new(ErrorCode::OpenPgpKeyTooLarge));
            }
            base64::engine::general_purpose::STANDARD
                .decode(base64.trim())
                .map_err(|_| AppError::validation("source"))?
        }
    };
    if bytes.len() > MAX_OPENPGP_IMPORT_BYTES {
        return Err(AppError::new(ErrorCode::OpenPgpKeyTooLarge));
    }
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Err(AppError::new(ErrorCode::OpenPgpNoKeys));
    }
    Ok(bytes)
}

/// Reads every key in `bytes`, armored (any number of blocks, with text around
/// them) or binary. Returns the usable keys, one per fingerprint, and how many
/// keys were dropped. Fails when nothing usable is found.
pub(crate) fn parse_keys(bytes: &[u8]) -> Result<(Vec<ParsedKey>, u32), AppError> {
    let mut keys: Vec<ParsedKey> = Vec::new();
    let mut skipped = 0u32;
    let mut read = |items: &mut dyn Iterator<Item = pgp::errors::Result<PublicOrSecret>>| {
        for item in items.take(MAX_PARSE_RESULTS) {
            let (public, secret) = match item {
                Ok(PublicOrSecret::Public(key)) => (key, None),
                Ok(PublicOrSecret::Secret(key)) => (key.to_public_key(), Some(key)),
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            let Some(public) = clean(public) else {
                skipped += 1;
                continue;
            };
            let incoming = ParsedKey { public, secret };
            let fingerprint = incoming.fingerprint();
            match keys.iter_mut().find(|key| key.fingerprint() == fingerprint) {
                Some(known) => {
                    known.public = merge(known.public.clone(), incoming.public);
                    if known.secret.is_none() {
                        known.secret = incoming.secret;
                    }
                }
                None => keys.push(incoming),
            }
            if keys.len() > MAX_OPENPGP_IMPORT_KEYS {
                return Err(AppError::new(ErrorCode::OpenPgpKeyTooLarge));
            }
        }
        Ok(())
    };

    let blocks = armored_blocks(bytes);
    if blocks.is_empty() {
        // Not armored: binary packets. Parse errors here mean "not a key file".
        if let Ok(mut items) = PublicOrSecret::from_bytes_many(Cursor::new(bytes)) {
            read(&mut items)?;
        }
    } else {
        for block in blocks {
            // Messages, signatures and other block kinds are not keys: skip them.
            if let Ok((mut items, _headers)) = PublicOrSecret::from_armor_many(Cursor::new(block)) {
                read(&mut items)?;
            }
        }
    }
    if keys.is_empty() {
        return Err(AppError::new(ErrorCode::OpenPgpNoKeys));
    }
    Ok((keys, skipped))
}

/// Byte ranges of each `-----BEGIN PGP …` to `-----END PGP …` line.
fn armored_blocks(bytes: &[u8]) -> Vec<&[u8]> {
    let mut blocks = Vec::new();
    let mut rest = bytes;
    while let Some(start) = find(rest, ARMOR_BEGIN) {
        let from_begin = &rest[start..];
        let Some(end) = find(&from_begin[ARMOR_BEGIN.len()..], ARMOR_END) else {
            break;
        };
        let end_line = start + ARMOR_BEGIN.len() + end;
        let line_end = rest[end_line..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(rest.len(), |offset| end_line + offset + 1);
        blocks.push(&rest[start..line_end]);
        rest = &rest[line_end..];
    }
    blocks
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Keeps only what the primary key itself verifiably signed: User IDs and
/// attributes with a valid self-certification, subkeys with a valid binding
/// (and back-signature for signing subkeys), and the key's own direct and
/// revocation signatures. Third-party certifications are dropped, as on
/// keys.openpgp.org. Returns `None` when no User ID survives.
pub(crate) fn clean(key: SignedPublicKey) -> Option<SignedPublicKey> {
    let SignedPublicKey {
        primary_key,
        details,
        public_subkeys,
    } = key;
    let primary = &primary_key;
    let SignedKeyDetails {
        revocation_signatures,
        direct_signatures,
        users,
        user_attributes,
    } = details;

    let revocations = revocation_signatures
        .into_iter()
        .filter(|sig| {
            sig.typ() == Some(SignatureType::KeyRevocation)
                && maybe_self_signed(sig, primary)
                && sig.verify_key(primary).is_ok()
        })
        .collect();
    let direct = direct_signatures
        .into_iter()
        .filter(|sig| {
            sig.typ() == Some(SignatureType::Key)
                && maybe_self_signed(sig, primary)
                && sig.verify_key(primary).is_ok()
        })
        .collect();
    let users: Vec<SignedUser> = users
        .into_iter()
        .filter_map(|SignedUser { id, signatures }| {
            let signatures: Vec<Signature> = signatures
                .into_iter()
                .filter(|sig| {
                    maybe_self_signed(sig, primary)
                        && sig.verify_certification(primary, Tag::UserId, &id).is_ok()
                })
                .collect();
            signatures
                .iter()
                .any(is_positive_certification)
                .then(|| SignedUser::new(id, signatures))
        })
        .collect();
    if users.is_empty() {
        return None;
    }
    let attributes = user_attributes
        .into_iter()
        .filter_map(|SignedUserAttribute { attr, signatures }| {
            let signatures: Vec<Signature> = signatures
                .into_iter()
                .filter(|sig| {
                    maybe_self_signed(sig, primary)
                        && sig
                            .verify_certification(primary, Tag::UserAttribute, &attr)
                            .is_ok()
                })
                .collect();
            signatures
                .iter()
                .any(is_positive_certification)
                .then(|| SignedUserAttribute::new(attr, signatures))
        })
        .collect();
    let subkeys = public_subkeys
        .into_iter()
        .filter_map(|SignedPublicSubKey { key, signatures }| {
            let signatures: Vec<Signature> = signatures
                .into_iter()
                .filter(|sig| {
                    maybe_self_signed(sig, primary) && valid_subkey_signature(sig, primary, &key)
                })
                .collect();
            signatures
                .iter()
                .any(|sig| sig.typ() == Some(SignatureType::SubkeyBinding))
                .then(|| SignedPublicSubKey::new(key, signatures))
        })
        .collect();

    Some(SignedPublicKey {
        primary_key,
        details: SignedKeyDetails::new(revocations, direct, users, attributes),
        public_subkeys: subkeys,
    })
}

/// Cheap pre-filter: a signature naming another issuer is never a self-signature,
/// so flooded third-party certifications are dropped without verifying them.
fn maybe_self_signed(sig: &Signature, primary: &PrimaryPublicKey) -> bool {
    let fingerprints = sig.issuer_fingerprint();
    if !fingerprints.is_empty() {
        let own = primary.fingerprint();
        return fingerprints.iter().any(|fingerprint| **fingerprint == own);
    }
    let ids = sig.issuer_key_id();
    let own = primary.legacy_key_id();
    ids.is_empty() || ids.iter().any(|id| **id == own)
}

fn is_positive_certification(sig: &Signature) -> bool {
    matches!(
        sig.typ(),
        Some(
            SignatureType::CertGeneric
                | SignatureType::CertPersona
                | SignatureType::CertCasual
                | SignatureType::CertPositive
        )
    )
}

fn valid_subkey_signature(
    sig: &Signature,
    primary: &PrimaryPublicKey,
    subkey: &pgp::packet::PublicSubkey,
) -> bool {
    match sig.typ() {
        Some(SignatureType::SubkeyBinding) => {
            if sig.verify_subkey_binding(primary, subkey).is_err() {
                return false;
            }
            // A signing subkey must sign the primary back (RFC 9580 section 5.2.1).
            !sig.key_flags().sign()
                || sig
                    .embedded_signature()
                    .is_some_and(|back| back.verify_primary_key_binding(subkey, primary).is_ok())
        }
        Some(SignatureType::SubkeyRevocation) => sig.verify_subkey_binding(primary, subkey).is_ok(),
        _ => false,
    }
}

/// Adds everything `incoming` carries that `existing` lacks. Both must be the
/// same, already cleaned key.
pub(crate) fn merge(existing: SignedPublicKey, incoming: SignedPublicKey) -> SignedPublicKey {
    let SignedPublicKey {
        primary_key,
        mut details,
        mut public_subkeys,
    } = existing;
    let SignedPublicKey {
        details: incoming_details,
        public_subkeys: incoming_subkeys,
        ..
    } = incoming;
    extend_unique(
        &mut details.revocation_signatures,
        incoming_details.revocation_signatures,
    );
    extend_unique(
        &mut details.direct_signatures,
        incoming_details.direct_signatures,
    );
    for user in incoming_details.users {
        match details.users.iter_mut().find(|known| known.id == user.id) {
            Some(known) => extend_unique(&mut known.signatures, user.signatures),
            None => details.users.push(user),
        }
    }
    for attribute in incoming_details.user_attributes {
        match details
            .user_attributes
            .iter_mut()
            .find(|known| known.attr == attribute.attr)
        {
            Some(known) => extend_unique(&mut known.signatures, attribute.signatures),
            None => details.user_attributes.push(attribute),
        }
    }
    for subkey in incoming_subkeys {
        let fingerprint = subkey.key.fingerprint();
        match public_subkeys
            .iter_mut()
            .find(|known| known.key.fingerprint() == fingerprint)
        {
            Some(known) => extend_unique(&mut known.signatures, subkey.signatures),
            None => public_subkeys.push(subkey),
        }
    }
    SignedPublicKey {
        primary_key,
        details,
        public_subkeys,
    }
}

fn extend_unique(into: &mut Vec<Signature>, from: Vec<Signature>) {
    for sig in from {
        if !into.contains(&sig) {
            into.push(sig);
        }
    }
}

pub(crate) fn fingerprint_hex(key: &impl KeyDetails) -> String {
    format!("{:X}", key.fingerprint())
}

fn key_id_hex(id: &pgp::types::KeyId) -> String {
    id.as_ref()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

/// Uppercase hex of a fingerprint the caller supplied, or a validation error.
pub(crate) fn normalize_fingerprint(input: &str, field: &str) -> Result<String, AppError> {
    let value: String = input
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    let valid_length = value.len() == 40 || value.len() == 64;
    if valid_length && value.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(value)
    } else {
        Err(AppError::validation(field))
    }
}

pub(crate) fn public_to_bytes(key: &SignedPublicKey) -> Result<Vec<u8>, AppError> {
    key.to_bytes()
        .map_err(|_| AppError::new(ErrorCode::Internal))
}

pub(crate) fn secret_to_bytes(key: &SignedSecretKey) -> Result<Vec<u8>, AppError> {
    key.to_bytes()
        .map_err(|_| AppError::new(ErrorCode::Internal))
}

pub(crate) fn public_from_bytes(bytes: &[u8]) -> Result<SignedPublicKey, AppError> {
    SignedPublicKey::from_bytes(Cursor::new(bytes))
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))
}

pub(crate) fn secret_from_bytes(bytes: &[u8]) -> Result<SignedSecretKey, AppError> {
    SignedSecretKey::from_bytes(Cursor::new(bytes))
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))
}

pub(crate) fn armored_public(key: &SignedPublicKey) -> Result<String, AppError> {
    key.to_armored_string(ArmorOptions::default())
        .map_err(|_| AppError::new(ErrorCode::Internal))
}

/// The secret key (primary or any subkey) is passphrase protected.
pub(crate) fn secret_is_locked(key: &SignedSecretKey) -> bool {
    key.primary_key.secret_params().is_encrypted()
        || key
            .secret_subkeys
            .iter()
            .any(|subkey| subkey.key.secret_params().is_encrypted())
}

/// A fresh 256-bit passphrase for protecting one stored secret key.
pub(crate) fn new_protection_passphrase() -> SecretValue {
    let mut bytes = Zeroizing::new([0u8; 32]);
    rand::rngs::OsRng.fill_bytes(bytes.as_mut());
    SecretValue::new(base64::engine::general_purpose::STANDARD_NO_PAD.encode(bytes.as_ref()))
}

/// Unlocks every secret packet with the user's `passphrase` (when protected)
/// and locks them again with MailX's `protection` passphrase.
pub(crate) fn reprotect(
    mut key: SignedSecretKey,
    passphrase: Option<&SecretValue>,
    protection: &SecretValue,
) -> Result<SignedSecretKey, AppError> {
    let locked = secret_is_locked(&key);
    let current = match passphrase {
        Some(value) => Password::from(value.expose_secret()),
        None if locked => return Err(AppError::new(ErrorCode::OpenPgpPassphraseRequired)),
        None => Password::empty(),
    };
    let wrong = |_| AppError::new(ErrorCode::OpenPgpWrongPassphrase);
    key.primary_key.remove_password(&current).map_err(wrong)?;
    for subkey in &mut key.secret_subkeys {
        subkey.key.remove_password(&current).map_err(wrong)?;
    }
    let protection = Password::from(protection.expose_secret());
    let failed = |_| AppError::new(ErrorCode::Internal);
    key.primary_key
        .set_password(rand::rngs::OsRng, &protection)
        .map_err(failed)?;
    for subkey in &mut key.secret_subkeys {
        subkey
            .key
            .set_password(rand::rngs::OsRng, &protection)
            .map_err(failed)?;
    }
    Ok(key)
}

/// Unlocks a locally stored OpenPGP secret key into a deterministic, zeroized
/// binary packet sequence for immediate AEAD encryption into an E2EE sync
/// `secret_openpgp` record (never persisted to disk unencrypted).
pub(crate) fn unlock_secret_bytes(
    bytes: &[u8],
    protection: &SecretValue,
) -> Result<Zeroizing<Vec<u8>>, AppError> {
    let mut key = secret_from_bytes(bytes)?;
    let current = Password::from(protection.expose_secret());
    let wrong = |_| AppError::new(ErrorCode::OpenPgpWrongPassphrase);
    key.primary_key.remove_password(&current).map_err(wrong)?;
    for subkey in &mut key.secret_subkeys {
        subkey.key.remove_password(&current).map_err(wrong)?;
    }
    Ok(Zeroizing::new(secret_to_bytes(&key)?))
}

/// Validates an unlocked OpenPGP secret key from an E2EE sync `secret_openpgp`
/// record without re-protecting or writing any state, checking parsing, public
/// key cleaning, and exact fingerprint match.
pub(crate) fn validate_synced_secret(
    unlocked_bytes: &[u8],
    expected_fingerprint: &str,
) -> Result<(), AppError> {
    let key =
        secret_from_bytes(unlocked_bytes).map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    let public =
        clean(key.to_public_key()).ok_or_else(|| AppError::new(ErrorCode::SyncCorruptData))?;
    if fingerprint_hex(&public) != expected_fingerprint {
        return Err(AppError::new(ErrorCode::SyncCorruptData));
    }
    Ok(())
}

/// Parses an unlocked OpenPGP secret key from an E2EE sync `secret_openpgp`
/// record, verifies its fingerprint matches `expected_fingerprint`, cleans its
/// public component, and re-locks the secret key under a fresh device-local
/// `protection` passphrase.
pub(crate) fn reprotect_synced_secret(
    unlocked_bytes: &[u8],
    expected_fingerprint: &str,
    protection: &SecretValue,
) -> Result<(SignedPublicKey, Vec<u8>), AppError> {
    let key =
        secret_from_bytes(unlocked_bytes).map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    let public =
        clean(key.to_public_key()).ok_or_else(|| AppError::new(ErrorCode::SyncCorruptData))?;
    if fingerprint_hex(&public) != expected_fingerprint {
        return Err(AppError::new(ErrorCode::SyncCorruptData));
    }
    let locked = reprotect(key, None, protection)?;
    let locked_bytes = secret_to_bytes(&locked)?;
    Ok((public, locked_bytes))
}

/// Display facts for a cleaned key at time `now` (Unix seconds).
pub(crate) fn summarize(
    key: &SignedPublicKey,
    has_secret: bool,
    imported_at: Option<String>,
    now: i64,
) -> OpenPgpKeyInfo {
    summarize_with_usage(key, has_secret, imported_at, now).0
}

/// What the primary key itself may do, apart from its subkeys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PrimaryUsage {
    pub encrypt: bool,
    pub sign: bool,
}

/// [`summarize`] plus the primary key's own usage, for choosing which key
/// component may sign or receive mail.
pub(crate) fn summarize_with_usage(
    key: &SignedPublicKey,
    has_secret: bool,
    imported_at: Option<String>,
    now: i64,
) -> (OpenPgpKeyInfo, PrimaryUsage) {
    let primary = &key.primary_key;
    let created = i64::from(primary.created_at().as_secs());

    let mut user_ids: Vec<(OpenPgpUserId, Option<&Signature>)> = key
        .details
        .users
        .iter()
        .map(|user| {
            let binding = newest(
                user.signatures
                    .iter()
                    .filter(|sig| is_positive_certification(sig)),
            );
            let revoked = user.signatures.iter().any(|sig| {
                sig.typ() == Some(SignatureType::CertRevocation)
                    && created_secs(sig) >= binding.map_or(0, created_secs)
            });
            let value = String::from_utf8_lossy(user.id.id()).into_owned();
            let (name, email) = split_user_id(&value);
            let id = OpenPgpUserId {
                value,
                name,
                email,
                primary: false,
                revoked,
            };
            (id, binding)
        })
        .collect();
    let primary_index = user_ids
        .iter()
        .position(|(id, binding)| !id.revoked && binding.is_some_and(Signature::is_primary))
        .or_else(|| user_ids.iter().position(|(id, _)| !id.revoked))
        .unwrap_or(0);
    if let Some((id, _)) = user_ids.get_mut(primary_index) {
        id.primary = true;
    }
    let primary_binding = user_ids
        .get(primary_index)
        .and_then(|(_, binding)| *binding);
    let direct = newest(key.details.direct_signatures.iter());
    if primary_index < user_ids.len() {
        let primary_entry = user_ids.remove(primary_index);
        user_ids.insert(0, primary_entry);
    }

    let expiry = primary_binding
        .and_then(Signature::key_expiration_time)
        .or_else(|| direct.and_then(Signature::key_expiration_time));
    let expires = expiry
        .map(|duration| i64::from(duration.as_secs()))
        .filter(|secs| *secs > 0)
        .map(|secs| created + secs);
    let revoked = !key.details.revocation_signatures.is_empty();
    let status = status(revoked, expires, now);
    let flags = primary_binding
        .map(Signature::key_flags)
        .filter(|flags| !flags_empty(flags))
        .or_else(|| {
            direct
                .map(Signature::key_flags)
                .filter(|flags| !flags_empty(flags))
        });
    let (primary_encrypt, primary_sign, _) = usage(flags.as_ref(), primary.public_params());

    let subkeys: Vec<OpenPgpSubkey> = key
        .public_subkeys
        .iter()
        .map(|subkey| {
            let binding = newest(
                subkey
                    .signatures
                    .iter()
                    .filter(|sig| sig.typ() == Some(SignatureType::SubkeyBinding)),
            );
            let sub_created = i64::from(subkey.key.created_at().as_secs());
            let sub_expires = binding
                .and_then(Signature::key_expiration_time)
                .map(|duration| i64::from(duration.as_secs()))
                .filter(|secs| *secs > 0)
                .map(|secs| sub_created + secs);
            let sub_revoked = subkey
                .signatures
                .iter()
                .any(|sig| sig.typ() == Some(SignatureType::SubkeyRevocation));
            let flags = binding
                .map(Signature::key_flags)
                .filter(|flags| !flags_empty(flags));
            let (can_encrypt, can_sign, can_authenticate) =
                usage(flags.as_ref(), subkey.key.public_params());
            OpenPgpSubkey {
                fingerprint: fingerprint_hex(&subkey.key),
                key_id: key_id_hex(&subkey.key.legacy_key_id()),
                algorithm: algorithm_label(subkey.key.public_params()),
                created_at: rfc3339(sub_created),
                expires_at: sub_expires.map(rfc3339),
                status: self::status(sub_revoked, sub_expires, now),
                can_encrypt,
                can_sign,
                can_authenticate,
            }
        })
        .collect();

    let usable = status == OpenPgpKeyStatus::Valid;
    let can_encrypt = usable
        && (primary_encrypt
            || subkeys
                .iter()
                .any(|sub| sub.can_encrypt && sub.status == OpenPgpKeyStatus::Valid));
    let can_sign = usable
        && (primary_sign
            || subkeys
                .iter()
                .any(|sub| sub.can_sign && sub.status == OpenPgpKeyStatus::Valid));

    let info = OpenPgpKeyInfo {
        fingerprint: fingerprint_hex(key),
        key_id: key_id_hex(&key.legacy_key_id()),
        version: u8::from(primary.version()),
        algorithm: algorithm_label(primary.public_params()),
        created_at: rfc3339(created),
        expires_at: expires.map(rfc3339),
        status,
        user_ids: user_ids.into_iter().map(|(id, _)| id).collect(),
        subkeys,
        can_encrypt,
        can_sign,
        has_secret,
        imported_at,
    };
    let usage = PrimaryUsage {
        encrypt: primary_encrypt,
        sign: primary_sign,
    };
    (info, usage)
}

/// The weaker of two statuses: revoked, then expired, then valid.
pub(crate) fn worst_status(a: OpenPgpKeyStatus, b: OpenPgpKeyStatus) -> OpenPgpKeyStatus {
    use OpenPgpKeyStatus::{Expired, Revoked, Valid};
    match (a, b) {
        (Revoked, _) | (_, Revoked) => Revoked,
        (Expired, _) | (_, Expired) => Expired,
        (Valid, Valid) => Valid,
    }
}

fn status(revoked: bool, expires: Option<i64>, now: i64) -> OpenPgpKeyStatus {
    if revoked {
        OpenPgpKeyStatus::Revoked
    } else if expires.is_some_and(|at| at <= now) {
        OpenPgpKeyStatus::Expired
    } else {
        OpenPgpKeyStatus::Valid
    }
}

fn newest<'a>(signatures: impl Iterator<Item = &'a Signature>) -> Option<&'a Signature> {
    signatures.max_by_key(|sig| created_secs(sig))
}

fn created_secs(sig: &Signature) -> u32 {
    sig.created().map_or(0, Timestamp::as_secs)
}

fn flags_empty(flags: &KeyFlags) -> bool {
    !(flags.certify()
        || flags.sign()
        || flags.encrypt_comms()
        || flags.encrypt_storage()
        || flags.authentication())
}

/// (encrypt, sign, authenticate) from key flags, or from what the algorithm
/// can do when an old key carries no flags.
fn usage(flags: Option<&KeyFlags>, params: &PublicParams) -> (bool, bool, bool) {
    if let Some(flags) = flags {
        return (
            flags.encrypt_comms() || flags.encrypt_storage(),
            flags.sign(),
            flags.authentication(),
        );
    }
    match params {
        PublicParams::RSA(_) => (true, true, false),
        PublicParams::Elgamal(_)
        | PublicParams::ECDH(_)
        | PublicParams::X25519(_)
        | PublicParams::X448(_) => (true, false, false),
        PublicParams::DSA(_)
        | PublicParams::ECDSA(_)
        | PublicParams::EdDSALegacy(_)
        | PublicParams::Ed25519(_)
        | PublicParams::Ed448(_) => (false, true, false),
        _ => (false, false, false),
    }
}

/// A short label such as `RSA 4096`, `EdDSA Ed25519` or `ECDH Curve25519`.
pub(crate) fn algorithm_label(params: &PublicParams) -> String {
    let bits = || {
        // RSA, DSA and ElGamal parameters start with an MPI whose two-byte
        // prefix is its bit length.
        params
            .to_bytes()
            .ok()
            .and_then(|bytes| Some(u16::from_be_bytes([*bytes.first()?, *bytes.get(1)?])))
            .map_or_else(String::new, |bits| format!(" {bits}"))
    };
    match params {
        PublicParams::RSA(_) => format!("RSA{}", bits()),
        PublicParams::DSA(_) => format!("DSA{}", bits()),
        PublicParams::Elgamal(_) => format!("ElGamal{}", bits()),
        PublicParams::ECDSA(params) => format!("ECDSA {}", curve_label(&params.curve())),
        PublicParams::ECDH(params) => format!("ECDH {}", curve_label(&params.curve())),
        PublicParams::EdDSALegacy(_) => "EdDSA Ed25519".to_owned(),
        PublicParams::Ed25519(_) => "Ed25519".to_owned(),
        PublicParams::X25519(_) => "X25519".to_owned(),
        PublicParams::Ed448(_) => "Ed448".to_owned(),
        PublicParams::X448(_) => "X448".to_owned(),
        _ => "Unknown".to_owned(),
    }
}

fn curve_label(curve: &ECCCurve) -> String {
    match curve {
        ECCCurve::Curve25519Legacy => "Curve25519".to_owned(),
        ECCCurve::Ed25519Legacy => "Ed25519".to_owned(),
        ECCCurve::P256 => "NIST P-256".to_owned(),
        ECCCurve::P384 => "NIST P-384".to_owned(),
        ECCCurve::P521 => "NIST P-521".to_owned(),
        ECCCurve::BrainpoolP256r1 => "Brainpool P-256".to_owned(),
        ECCCurve::BrainpoolP384r1 => "Brainpool P-384".to_owned(),
        ECCCurve::BrainpoolP512r1 => "Brainpool P-512".to_owned(),
        other => other.name().to_owned(),
    }
}

/// Splits `Name (comment) <address>` into a display name and lowercased address.
pub(crate) fn split_user_id(value: &str) -> (Option<String>, Option<String>) {
    let trimmed = value.trim();
    if let (Some(start), Some(end)) = (trimmed.rfind('<'), trimmed.rfind('>'))
        && start < end
    {
        let name = trimmed[..start].trim();
        let email = plausible_email(&trimmed[start + 1..end]);
        return ((!name.is_empty()).then(|| name.to_owned()), email);
    }
    match plausible_email(trimmed) {
        Some(email) => (None, Some(email)),
        None => ((!trimmed.is_empty()).then(|| trimmed.to_owned()), None),
    }
}

fn plausible_email(value: &str) -> Option<String> {
    let value = value.trim();
    let (local, domain) = value.rsplit_once('@')?;
    let clean = !local.is_empty()
        && !domain.is_empty()
        && !value
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>'));
    clean.then(|| value.to_lowercase())
}

fn rfc3339(secs: i64) -> String {
    Utc.timestamp_opt(secs, 0)
        .single()
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Secs, true)
}
