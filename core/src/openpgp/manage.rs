//! Changing the user's own keys: generating one, moving its expiry, revoking
//! it and writing a passphrase-protected backup (docs/architecture/openpgp.md).
//! Pure functions over keys; `app/openpgp/manage.rs` reads and writes storage
//! and the secret store.
use pgp::composed::{
    EncryptionCaps, KeyType, SecretKeyParamsBuilder, SignedPublicKey, SignedSecretKey,
    SubkeyParamsBuilder,
};
use pgp::crypto::ecc_curve::ECCCurve;
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::packet::{
    RevocationCode, Signature, SignatureConfig, SignatureType, Subpacket, SubpacketData,
};
use pgp::types::{CompressionAlgorithm, Duration, KeyDetails, Password, Tag, Timestamp};

use super::{OpenPgpKeyAlgorithm, OpenPgpRevocationReason, reprotect};
use crate::secrets::SecretValue;
use crate::{AppError, ErrorCode};

/// Shortest passphrase accepted for a secret key backup.
pub(crate) const MIN_BACKUP_PASSPHRASE_CHARS: usize = 8;

fn internal<E>(_: E) -> AppError {
    AppError::new(ErrorCode::Internal)
}

fn timestamp(secs: i64) -> Timestamp {
    Timestamp::from_secs(u32::try_from(secs.max(0)).unwrap_or(u32::MAX))
}

/// A new key for `user_id` (`Name <address>`), with a signing primary key and
/// an encryption subkey, unlocked. `expires_at` is Unix seconds or `None`.
pub(crate) fn generate(
    user_id: &str,
    algorithm: OpenPgpKeyAlgorithm,
    expires_at: Option<i64>,
    now: i64,
) -> Result<SignedSecretKey, AppError> {
    let (primary, encryption) = match algorithm {
        OpenPgpKeyAlgorithm::Curve25519 => (
            KeyType::Ed25519Legacy,
            KeyType::ECDH(ECCCurve::Curve25519Legacy),
        ),
        OpenPgpKeyAlgorithm::Rsa3072 => (KeyType::Rsa(3072), KeyType::Rsa(3072)),
        OpenPgpKeyAlgorithm::Rsa4096 => (KeyType::Rsa(4096), KeyType::Rsa(4096)),
    };
    let created = timestamp(now);
    let mut subkey = SubkeyParamsBuilder::default();
    subkey
        .key_type(encryption)
        .can_encrypt(EncryptionCaps::All)
        .created_at(created);
    let mut params = SecretKeyParamsBuilder::default();
    params
        .key_type(primary)
        .can_certify(true)
        .can_sign(true)
        .created_at(created)
        .primary_user_id(user_id.to_owned())
        .preferred_symmetric_algorithms(
            vec![
                SymmetricKeyAlgorithm::AES256,
                SymmetricKeyAlgorithm::AES192,
                SymmetricKeyAlgorithm::AES128,
            ]
            .into(),
        )
        .preferred_hash_algorithms(
            vec![
                HashAlgorithm::Sha512,
                HashAlgorithm::Sha384,
                HashAlgorithm::Sha256,
            ]
            .into(),
        )
        .preferred_compression_algorithms(
            vec![
                CompressionAlgorithm::ZLIB,
                CompressionAlgorithm::ZIP,
                CompressionAlgorithm::Uncompressed,
            ]
            .into(),
        )
        .subkeys(vec![subkey.build().map_err(internal)?]);
    let key = params
        .build()
        .map_err(internal)?
        .generate(rand::rngs::OsRng)
        .map_err(internal)?;
    // The builder cannot set an expiry; re-sign in place of its signatures.
    resign(key, &Password::empty(), expires_at, now, true)
}

/// Re-issues the self-signatures of every User ID and secret subkey with a new
/// expiry (`None` never expires). The newest signature wins, so the old ones
/// stay. `password` unlocks the secret key.
pub(crate) fn set_expiration(
    key: SignedSecretKey,
    password: &Password,
    expires_at: Option<i64>,
    now: i64,
) -> Result<SignedSecretKey, AppError> {
    resign(key, password, expires_at, now, false)
}

fn resign(
    mut key: SignedSecretKey,
    password: &Password,
    expires_at: Option<i64>,
    now: i64,
    replace: bool,
) -> Result<SignedSecretKey, AppError> {
    let primary_public = key.primary_key.public_key().clone();
    let lifetime = |created: Timestamp| -> Result<Option<Duration>, AppError> {
        expires_at
            .map(|at| {
                let secs = at - i64::from(created.as_secs());
                u32::try_from(secs)
                    .ok()
                    .filter(|secs| *secs > 0)
                    .map(Duration::from_secs)
                    .ok_or_else(|| AppError::validation("expiresAt"))
            })
            .transpose()
    };
    let primary_lifetime = lifetime(primary_public.created_at())?;
    let primary_fingerprint = primary_public.fingerprint();
    let issued_by_primary = |sig: &Signature| {
        sig.issuer_fingerprint()
            .iter()
            .any(|fp| **fp == primary_fingerprint)
            || sig
                .issuer_key_id()
                .iter()
                .any(|id| **id == primary_public.legacy_key_id())
    };

    // A key whose expiry lives on its direct-key signature (as v6 keys
    // usually do) gets that one re-issued too.
    if !replace
        && let Some(template) = key
            .details
            .direct_signatures
            .iter()
            .filter(|sig| issued_by_primary(sig) && sig.key_expiration_time().is_some())
            .max_by_key(|sig| sig.created().map(|t| t.as_secs()).unwrap_or(0))
            .cloned()
    {
        let signature = renewed(&template, &key.primary_key, now, primary_lifetime)?
            .sign_key(&key.primary_key, password, &primary_public)
            .map_err(|_| AppError::new(ErrorCode::OpenPgpWrongPassphrase))?;
        key.details.direct_signatures.push(signature);
    }

    for user in &mut key.details.users {
        let template = user
            .signatures
            .iter()
            .filter(|sig| issued_by_primary(sig) && sig.is_certification())
            .max_by_key(|sig| sig.created().map(|t| t.as_secs()).unwrap_or(0));
        let Some(template) = template.cloned() else {
            continue;
        };
        if template.typ() == Some(SignatureType::CertRevocation) {
            continue;
        }
        let config = renewed(&template, &key.primary_key, now, primary_lifetime)?;
        let signature = config
            .sign_certification(
                &key.primary_key,
                &primary_public,
                password,
                Tag::UserId,
                &user.id,
            )
            .map_err(|_| AppError::new(ErrorCode::OpenPgpWrongPassphrase))?;
        if replace {
            user.signatures.clear();
        }
        user.signatures.push(signature);
    }

    for subkey in &mut key.secret_subkeys {
        let template = subkey
            .signatures
            .iter()
            .max_by_key(|sig| sig.created().map(|t| t.as_secs()).unwrap_or(0))
            .cloned();
        let Some(template) = template else {
            continue;
        };
        if template.typ() != Some(SignatureType::SubkeyBinding) {
            // Revoked subkeys stay revoked.
            continue;
        }
        let subkey_public = subkey.key.public_key().clone();
        let config = renewed(
            &template,
            &key.primary_key,
            now,
            lifetime(subkey_public.created_at())?,
        )?;
        let signature = config
            .sign_subkey_binding(&key.primary_key, &primary_public, password, &subkey_public)
            .map_err(|_| AppError::new(ErrorCode::OpenPgpWrongPassphrase))?;
        if replace {
            subkey.signatures.clear();
        }
        subkey.signatures.push(signature);
    }
    Ok(key)
}

/// A signature config like `template` (same type, flags, preferences and
/// unhashed data such as an embedded back-signature) made at `now` with a new
/// key lifetime. It is always dated after the template, so it wins as the
/// newest signature even within the same second.
fn renewed(
    template: &Signature,
    signer: &pgp::packet::SecretKey,
    now: i64,
    lifetime: Option<Duration>,
) -> Result<SignatureConfig, AppError> {
    let old = template.config().ok_or_else(|| internal(()))?;
    let after_template = template
        .created()
        .map_or(0, |created| i64::from(created.as_secs()) + 1);
    let mut config =
        SignatureConfig::from_key(rand::rngs::OsRng, signer, old.typ).map_err(internal)?;
    config.hashed_subpackets = vec![
        Subpacket::regular(SubpacketData::SignatureCreationTime(timestamp(
            now.max(after_template),
        )))
        .map_err(internal)?,
    ];
    config.hashed_subpackets.extend(
        old.hashed_subpackets
            .iter()
            .filter(|packet| {
                !matches!(
                    packet.data,
                    SubpacketData::SignatureCreationTime(_) | SubpacketData::KeyExpirationTime(_)
                )
            })
            .cloned(),
    );
    if let Some(lifetime) = lifetime {
        config.hashed_subpackets.push(
            Subpacket::regular(SubpacketData::KeyExpirationTime(lifetime)).map_err(internal)?,
        );
    }
    config.unhashed_subpackets = old.unhashed_subpackets.clone();
    Ok(config)
}

/// A key revocation signature over the primary key, added to the key.
pub(crate) fn revoke(
    mut key: SignedSecretKey,
    password: &Password,
    reason: OpenPgpRevocationReason,
    now: i64,
) -> Result<SignedSecretKey, AppError> {
    let code = match reason {
        OpenPgpRevocationReason::NoReason => RevocationCode::NoReason,
        OpenPgpRevocationReason::Superseded => RevocationCode::KeySuperseded,
        OpenPgpRevocationReason::Compromised => RevocationCode::KeyCompromised,
        OpenPgpRevocationReason::Retired => RevocationCode::KeyRetired,
    };
    let primary_public = key.primary_key.public_key().clone();
    let mut config = SignatureConfig::from_key(
        rand::rngs::OsRng,
        &key.primary_key,
        SignatureType::KeyRevocation,
    )
    .map_err(internal)?;
    config.hashed_subpackets = vec![
        Subpacket::regular(SubpacketData::SignatureCreationTime(timestamp(now)))
            .map_err(internal)?,
        Subpacket::regular(SubpacketData::IssuerFingerprint(
            primary_public.fingerprint(),
        ))
        .map_err(internal)?,
        Subpacket::regular(SubpacketData::RevocationReason(code, Default::default()))
            .map_err(internal)?,
    ];
    if primary_public.version() == pgp::types::KeyVersion::V4 {
        config.unhashed_subpackets = vec![
            Subpacket::regular(SubpacketData::IssuerKeyId(primary_public.legacy_key_id()))
                .map_err(internal)?,
        ];
    }
    let signature = config
        .sign_key(&key.primary_key, password, &primary_public)
        .map_err(|_| AppError::new(ErrorCode::OpenPgpWrongPassphrase))?;
    key.details.revocation_signatures.push(signature);
    Ok(key)
}

/// The secret key with the stored public key's signatures, User IDs and
/// subkeys, which may be newer than the ones kept with the secret key (a
/// public key imported later merges into the public row only).
pub(crate) fn with_public_details(
    secret: SignedSecretKey,
    public: &SignedPublicKey,
) -> SignedSecretKey {
    let SignedSecretKey {
        primary_key,
        mut secret_subkeys,
        ..
    } = secret;
    for subkey in &mut secret_subkeys {
        let fingerprint = subkey.key.fingerprint();
        if let Some(known) = public
            .public_subkeys
            .iter()
            .find(|known| known.key.fingerprint() == fingerprint)
        {
            subkey.signatures = known.signatures.clone();
        }
    }
    let public_subkeys = public
        .public_subkeys
        .iter()
        .filter(|known| {
            !secret_subkeys
                .iter()
                .any(|subkey| subkey.key.fingerprint() == known.key.fingerprint())
        })
        .cloned()
        .collect();
    SignedSecretKey {
        primary_key,
        details: public.details.clone(),
        public_subkeys,
        secret_subkeys,
    }
}

/// An armored secret key protected with the user's `passphrase` instead of
/// MailX's own `protection` passphrase, for a backup file.
pub(crate) fn backup(
    secret: SignedSecretKey,
    public: &SignedPublicKey,
    protection: &SecretValue,
    passphrase: &SecretValue,
) -> Result<String, AppError> {
    if passphrase.expose_secret().chars().count() < MIN_BACKUP_PASSPHRASE_CHARS {
        return Err(AppError::validation("passphrase"));
    }
    let key = with_public_details(secret, public);
    let key = reprotect(key, Some(protection), passphrase)?;
    key.to_armored_string(pgp::composed::ArmorOptions::default())
        .map_err(internal)
}
