//! Cryptographic primitives for MailX E2EE sync & `.mailxbak` archives.
//!
//! Two-tier key hierarchy:
//!   Sync Passphrase + salt --(Argon2id)--> Slot KEK --(XChaCha20-Poly1305)--> Vault DEK (32B)
//!   Vault DEK --(HKDF-SHA256)--> Per-Record Key / Per-Blob Key / Metadata MAC Key

use std::collections::BTreeMap;

use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::model::{E2eeDocumentSource, SyncRecordEnvelope};

pub const FORMAT_NAME: &str = "mailx-sync";
pub const SUPPORTED_FORMAT_VERSION: u16 = 1;
pub const BLOB_MAGIC: &[u8; 4] = b"MXB1";
pub const NONCE_LEN: usize = 24;
pub const KEY_LEN: usize = 32;
pub const SALT_LEN: usize = 16;

const DEFAULT_M_KIB: u32 = 65_536;
const DEFAULT_T_COST: u32 = 3;
const DEFAULT_P_COST: u32 = 1;

const MIN_M_KIB: u32 = 4_096;
const MAX_M_KIB: u32 = 262_144;
const MIN_T_COST: u32 = 1;
const MAX_T_COST: u32 = 10;
const MIN_P_COST: u32 = 1;
const MAX_P_COST: u32 = 8;

const HKDF_INFO_REC: &[u8] = b"mailx-e2ee-sync-rec-v1";
const HKDF_INFO_BLOB: &[u8] = b"mailx-e2ee-sync-blob-v1";
const HKDF_INFO_META: &[u8] = b"mailx-e2ee-sync-meta-v1";

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptoError {
    InvalidParams,
    InvalidPassphrase,
    /// The text is not a 24-word recovery phrase with a valid checksum.
    InvalidRecoveryKey,
    TamperedOrCorrupt,
    RngFailed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KdfParams {
    pub alg: String,
    pub m_ki_b: u32,
    pub t: u32,
    pub p: u32,
    pub salt_b64: String,
}

impl KdfParams {
    pub fn generate_default() -> Result<Self, CryptoError> {
        Self::generate_with(DEFAULT_M_KIB, DEFAULT_T_COST, DEFAULT_P_COST)
    }

    pub fn generate_with(m_kib: u32, t: u32, p: u32) -> Result<Self, CryptoError> {
        let mut salt = [0u8; SALT_LEN];
        getrandom::fill(&mut salt).map_err(|_| CryptoError::RngFailed)?;
        let params = Self {
            alg: "argon2id".to_owned(),
            m_ki_b: m_kib,
            t,
            p,
            salt_b64: B64.encode(salt),
        };
        params.validate()?;
        Ok(params)
    }

    #[cfg(test)]
    pub fn generate_fast_for_test() -> Result<Self, CryptoError> {
        Self::generate_with(MIN_M_KIB, 1, 1)
    }

    pub fn validate(&self) -> Result<Vec<u8>, CryptoError> {
        if self.alg != "argon2id"
            || !(MIN_M_KIB..=MAX_M_KIB).contains(&self.m_ki_b)
            || !(MIN_T_COST..=MAX_T_COST).contains(&self.t)
            || !(MIN_P_COST..=MAX_P_COST).contains(&self.p)
        {
            return Err(CryptoError::InvalidParams);
        }
        let salt = B64
            .decode(&self.salt_b64)
            .map_err(|_| CryptoError::InvalidParams)?;
        if salt.len() < SALT_LEN || salt.len() > 64 {
            return Err(CryptoError::InvalidParams);
        }
        Ok(salt)
    }

    fn derive_kek(&self, passphrase: &str) -> Result<Zeroizing<[u8; KEY_LEN]>, CryptoError> {
        let salt = self.validate()?;
        let params = Params::new(self.m_ki_b, self.t, self.p, Some(KEY_LEN))
            .map_err(|_| CryptoError::InvalidParams)?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let mut out = Zeroizing::new([0u8; KEY_LEN]);
        argon2
            .hash_password_into(passphrase.as_bytes(), &salt, &mut *out)
            .map_err(|_| CryptoError::InvalidParams)?;
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeySlot {
    pub id: String,
    pub kind: String,
    pub kdf: KdfParams,
    pub nonce_b64: String,
    pub wrapped_dek_b64: String,
}

#[derive(Clone)]
pub struct VaultDek(Zeroizing<[u8; KEY_LEN]>);

impl VaultDek {
    pub fn generate() -> Result<Self, CryptoError> {
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        getrandom::fill(&mut *key).map_err(|_| CryptoError::RngFailed)?;
        Ok(Self(key))
    }

    pub fn to_secret_string(&self) -> Zeroizing<String> {
        Zeroizing::new(B64.encode(*self.0))
    }

    pub fn from_secret_string(raw: &str) -> Result<Self, CryptoError> {
        let decoded = Zeroizing::new(
            B64.decode(raw.trim())
                .map_err(|_| CryptoError::TamperedOrCorrupt)?,
        );
        if decoded.len() != KEY_LEN {
            return Err(CryptoError::TamperedOrCorrupt);
        }
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        key.copy_from_slice(&decoded);
        Ok(Self(key))
    }

    pub(crate) fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl std::fmt::Debug for VaultDek {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VaultDek([REDACTED])")
    }
}

fn slot_aad(vault_id: &str, slot_id: &str, kind: &str, format_version: u16) -> Vec<u8> {
    format!("mailx-sync-slot-v1\0{vault_id}\0{slot_id}\0{kind}\0{format_version}").into_bytes()
}

pub fn wrap_dek_with_passphrase(
    vault_id: &str,
    format_version: u16,
    slot_id: &str,
    passphrase: &str,
    dek: &VaultDek,
    kdf: KdfParams,
) -> Result<KeySlot, CryptoError> {
    let kek = kdf.derive_kek(passphrase)?;
    let cipher = XChaCha20Poly1305::new(Key::from_slice(&*kek));
    let mut nonce_bytes = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce_bytes).map_err(|_| CryptoError::RngFailed)?;
    let kind = "passphrase";
    let aad = slot_aad(vault_id, slot_id, kind, format_version);
    let wrapped = cipher
        .encrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: dek.as_bytes(),
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::TamperedOrCorrupt)?;
    Ok(KeySlot {
        id: slot_id.to_owned(),
        kind: kind.to_owned(),
        kdf,
        nonce_b64: B64.encode(nonce_bytes),
        wrapped_dek_b64: B64.encode(wrapped),
    })
}

pub fn unwrap_dek_with_passphrase(
    vault_id: &str,
    format_version: u16,
    slots: &[KeySlot],
    passphrase: &str,
) -> Result<VaultDek, CryptoError> {
    let mut attempted = false;
    for slot in slots {
        if slot.kind != "passphrase" {
            continue;
        }
        attempted = true;
        let kek = slot.kdf.derive_kek(passphrase)?;
        let nonce_vec = B64
            .decode(&slot.nonce_b64)
            .map_err(|_| CryptoError::TamperedOrCorrupt)?;
        if nonce_vec.len() != NONCE_LEN {
            return Err(CryptoError::TamperedOrCorrupt);
        }
        let wrapped = B64
            .decode(&slot.wrapped_dek_b64)
            .map_err(|_| CryptoError::TamperedOrCorrupt)?;
        let aad = slot_aad(vault_id, &slot.id, &slot.kind, format_version);
        let cipher = XChaCha20Poly1305::new(Key::from_slice(&*kek));
        if let Ok(plaintext) = cipher.decrypt(
            XNonce::from_slice(&nonce_vec),
            Payload {
                msg: &wrapped,
                aad: &aad,
            },
        ) {
            let plaintext = Zeroizing::new(plaintext);
            if plaintext.len() != KEY_LEN {
                return Err(CryptoError::TamperedOrCorrupt);
            }
            let mut key = Zeroizing::new([0u8; KEY_LEN]);
            key.copy_from_slice(&plaintext);
            return Ok(VaultDek(key));
        }
    }
    if attempted {
        Err(CryptoError::InvalidPassphrase)
    } else {
        Err(CryptoError::TamperedOrCorrupt)
    }
}

fn hkdf_derive(
    dek: &VaultDek,
    salt: &[u8],
    info: &[u8],
) -> Result<Zeroizing<[u8; KEY_LEN]>, CryptoError> {
    let hk = Hkdf::<Sha256>::new(Some(salt), dek.as_bytes());
    let mut okm = Zeroizing::new([0u8; KEY_LEN]);
    hk.expand(info, &mut *okm)
        .map_err(|_| CryptoError::InvalidParams)?;
    Ok(okm)
}

pub fn derive_meta_key(
    dek: &VaultDek,
    vault_id: &str,
) -> Result<Zeroizing<[u8; KEY_LEN]>, CryptoError> {
    hkdf_derive(dek, vault_id.as_bytes(), HKDF_INFO_META)
}

/// Computes a privacy-preserving deterministic record ID for sensitive natural keys
/// (such as email addresses in `sender_rules`), so raw addresses never appear in
/// unencrypted outer JSON keys.
pub fn hmac_record_id(meta_key: &[u8; KEY_LEN], namespace: &str, natural_key: &str) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(meta_key).expect("HMAC accepts 32-byte key");
    mac.update(namespace.as_bytes());
    mac.update(&[0]);
    mac.update(natural_key.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

fn record_aad(
    vault_id: &str,
    kind: &str,
    id: &str,
    hlc: &str,
    deleted: bool,
    schema_version: u16,
) -> Vec<u8> {
    let deleted_str = if deleted { "1" } else { "0" };
    format!("mailx-sync-rec-v1\0{vault_id}\0{kind}\0{id}\0{hlc}\0{deleted_str}\0{schema_version}")
        .into_bytes()
}

#[allow(clippy::too_many_arguments)]
pub fn encrypt_record(
    dek: &VaultDek,
    vault_id: &str,
    record_key: &str,
    kind: &str,
    id: &str,
    hlc: &str,
    deleted: bool,
    schema_version: u16,
    plaintext: &[u8],
) -> Result<(String, String), CryptoError> {
    let rec_key = hkdf_derive(dek, record_key.as_bytes(), HKDF_INFO_REC)?;
    let cipher = XChaCha20Poly1305::new(Key::from_slice(&*rec_key));
    let mut nonce_bytes = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce_bytes).map_err(|_| CryptoError::RngFailed)?;
    let aad = record_aad(vault_id, kind, id, hlc, deleted, schema_version);
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::TamperedOrCorrupt)?;
    Ok((B64.encode(nonce_bytes), B64.encode(ciphertext)))
}

#[allow(clippy::too_many_arguments)]
pub fn decrypt_record(
    dek: &VaultDek,
    vault_id: &str,
    record_key: &str,
    kind: &str,
    id: &str,
    hlc: &str,
    deleted: bool,
    schema_version: u16,
    nonce_b64: &str,
    ciphertext_b64: &str,
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    let rec_key = hkdf_derive(dek, record_key.as_bytes(), HKDF_INFO_REC)?;
    let nonce_vec = B64
        .decode(nonce_b64)
        .map_err(|_| CryptoError::TamperedOrCorrupt)?;
    if nonce_vec.len() != NONCE_LEN {
        return Err(CryptoError::TamperedOrCorrupt);
    }
    let ciphertext = B64
        .decode(ciphertext_b64)
        .map_err(|_| CryptoError::TamperedOrCorrupt)?;
    let aad = record_aad(vault_id, kind, id, hlc, deleted, schema_version);
    let cipher = XChaCha20Poly1305::new(Key::from_slice(&*rec_key));
    let plaintext = cipher
        .decrypt(
            XNonce::from_slice(&nonce_vec),
            Payload {
                msg: &ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::TamperedOrCorrupt)?;
    Ok(Zeroizing::new(plaintext))
}

fn blob_aad(vault_id: &str, blob_id: &str) -> Vec<u8> {
    format!("mailx-sync-blob-v1\0{vault_id}\0{blob_id}").into_bytes()
}

pub fn encrypt_blob(
    dek: &VaultDek,
    vault_id: &str,
    blob_id: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let blob_key = hkdf_derive(dek, blob_id.as_bytes(), HKDF_INFO_BLOB)?;
    let cipher = XChaCha20Poly1305::new(Key::from_slice(&*blob_key));
    let mut nonce_bytes = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce_bytes).map_err(|_| CryptoError::RngFailed)?;
    let aad = blob_aad(vault_id, blob_id);
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::TamperedOrCorrupt)?;
    let mut out = Vec::with_capacity(BLOB_MAGIC.len() + NONCE_LEN + ciphertext.len());
    out.extend_from_slice(BLOB_MAGIC);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub fn decrypt_blob(
    dek: &VaultDek,
    vault_id: &str,
    blob_id: &str,
    encoded: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    if encoded.len() < BLOB_MAGIC.len() + NONCE_LEN + 16 || &encoded[..4] != BLOB_MAGIC {
        return Err(CryptoError::TamperedOrCorrupt);
    }
    let nonce = &encoded[4..4 + NONCE_LEN];
    let ciphertext = &encoded[4 + NONCE_LEN..];
    let blob_key = hkdf_derive(dek, blob_id.as_bytes(), HKDF_INFO_BLOB)?;
    let cipher = XChaCha20Poly1305::new(Key::from_slice(&*blob_key));
    let aad = blob_aad(vault_id, blob_id);
    cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::TamperedOrCorrupt)
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Informational envelope header fields authenticated by `document_mac_b64`.
#[derive(Clone, Debug, Default)]
pub struct DocumentEnvelopeMeta<'a> {
    pub app_version: Option<&'a str>,
    pub created_at_ms: Option<u64>,
    pub source_kind: Option<E2eeDocumentSource>,
}

/// Computes the top-level document MAC covering `formatVersion`, `vaultId`,
/// `tombstoneGcWatermarkHlc`, diagnostic envelope metadata (`appVersion`,
/// `createdAtMs`, `sourceKind`), and every record's `(recordKey, kind, id,
/// hlc, deleted, schemaVersion, nonceB64, sha256(ciphertextB64))` in sorted key order.
pub fn compute_document_mac(
    dek: &VaultDek,
    format_version: u16,
    vault_id: &str,
    tombstone_gc_watermark_hlc: &str,
    meta: &DocumentEnvelopeMeta<'_>,
    records: &BTreeMap<String, SyncRecordEnvelope>,
) -> Result<String, CryptoError> {
    let meta_key = derive_meta_key(dek, vault_id)?;
    let mut mac =
        <HmacSha256 as Mac>::new_from_slice(&*meta_key).expect("HMAC accepts 32-byte key");
    mac.update(b"mailx-sync-doc-v1\0");
    mac.update(&format_version.to_be_bytes());
    mac.update(&[0]);
    mac.update(vault_id.as_bytes());
    mac.update(&[0]);
    mac.update(tombstone_gc_watermark_hlc.as_bytes());
    mac.update(&[0]);
    mac.update(meta.app_version.unwrap_or("").as_bytes());
    mac.update(&[0]);
    match meta.created_at_ms {
        Some(ts) => {
            mac.update(&[1]);
            mac.update(&ts.to_be_bytes());
        }
        None => mac.update(&[0]),
    }
    mac.update(&[0]);
    mac.update(
        meta.source_kind
            .map(E2eeDocumentSource::as_tag)
            .unwrap_or("")
            .as_bytes(),
    );
    mac.update(&[0]);
    for (record_key, env) in records {
        mac.update(record_key.as_bytes());
        mac.update(&[0]);
        mac.update(env.kind.as_bytes());
        mac.update(&[0]);
        mac.update(env.id.as_bytes());
        mac.update(&[0]);
        mac.update(&env.schema_version.to_be_bytes());
        mac.update(&[0]);
        mac.update(env.hlc.as_bytes());
        mac.update(&[0]);
        mac.update(if env.deleted { b"1" } else { b"0" });
        mac.update(&[0]);
        mac.update(env.nonce_b64.as_bytes());
        mac.update(&[0]);
        let ct_hash = Sha256::digest(env.ciphertext_b64.as_bytes());
        mac.update(&ct_hash);
        mac.update(&[0xff]);
    }
    Ok(B64.encode(mac.finalize().into_bytes()))
}

pub fn verify_document_mac(
    dek: &VaultDek,
    format_version: u16,
    vault_id: &str,
    tombstone_gc_watermark_hlc: &str,
    meta: &DocumentEnvelopeMeta<'_>,
    records: &BTreeMap<String, SyncRecordEnvelope>,
    expected_mac_b64: &str,
) -> Result<(), CryptoError> {
    let computed_b64 = compute_document_mac(
        dek,
        format_version,
        vault_id,
        tombstone_gc_watermark_hlc,
        meta,
        records,
    )?;
    let computed = B64
        .decode(computed_b64)
        .map_err(|_| CryptoError::TamperedOrCorrupt)?;
    let expected = B64
        .decode(expected_mac_b64)
        .map_err(|_| CryptoError::TamperedOrCorrupt)?;
    if computed.len() == expected.len() && bool::from(computed.ct_eq(&expected)) {
        Ok(())
    } else {
        Err(CryptoError::TamperedOrCorrupt)
    }
}

/// What the user typed to unlock a vault: the sync passphrase, or the recovery
/// phrase that stands in for it when the passphrase is gone.
#[derive(Clone, Copy, Debug)]
pub enum VaultUnlock<'a> {
    Passphrase(&'a str),
    RecoveryKey(&'a str),
}

impl VaultUnlock<'_> {
    /// Unwraps the vault key. A recovery phrase is checked against the document
    /// MAC by the caller, so a phrase from a different vault lands there as
    /// `TamperedOrCorrupt` rather than silently producing a broken document.
    pub fn unwrap_key(
        self,
        vault_id: &str,
        format_version: u16,
        slots: &[KeySlot],
    ) -> Result<VaultDek, CryptoError> {
        match self {
            VaultUnlock::Passphrase(passphrase) => {
                unwrap_dek_with_passphrase(vault_id, format_version, slots, passphrase)
            }
            VaultUnlock::RecoveryKey(phrase) => decode_recovery_key(phrase),
        }
    }
}

/// How many words a sync recovery key holds: 256-bit entropy plus its BIP39 checksum.
pub const RECOVERY_WORD_COUNT: usize = 24;

/// Writes the vault key as a recovery phrase.
///
/// The phrase is the key itself, not a separate secret: it is derived whenever
/// the user asks to see it and is never stored, so the same vault always yields
/// the same words and a forgotten passphrase can be reset from them.
pub fn encode_recovery_key(dek: &VaultDek) -> String {
    bip39::Mnemonic::from_entropy(dek.as_bytes())
        .expect("a 32-byte vault key is a valid BIP39 entropy length")
        .to_string()
}

/// Reads a recovery phrase back into the vault key.
///
/// Spacing and letter case do not matter, so a phrase copied out of a text file
/// or retyped by hand still works. A wrong word, a missing one or a broken
/// checksum all give `InvalidRecoveryKey`; the caller then verifies the key
/// against the document MAC before trusting it.
pub fn decode_recovery_key(text: &str) -> Result<VaultDek, CryptoError> {
    // Retyped phrases arrive with stray whitespace and capitals; the copies made
    // for normalisation are as sensitive as the input, so they are zeroized too.
    let lowered = Zeroizing::new(text.to_lowercase());
    let words: Vec<&str> = lowered.split_whitespace().collect();
    if words.len() != RECOVERY_WORD_COUNT {
        return Err(CryptoError::InvalidRecoveryKey);
    }
    let joined = Zeroizing::new(words.join(" "));
    let mnemonic = bip39::Mnemonic::parse_in_normalized(bip39::Language::English, joined.as_str())
        .map_err(|_| CryptoError::InvalidRecoveryKey)?;
    let entropy = Zeroizing::new(mnemonic.to_entropy());
    if entropy.len() != KEY_LEN {
        return Err(CryptoError::InvalidRecoveryKey);
    }
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    key.copy_from_slice(&entropy);
    Ok(VaultDek(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_unwrap_and_change_passphrase_without_reencrypting_records() {
        let vault_id = "vault-1";
        let dek = VaultDek::generate().unwrap();
        let slot1 = wrap_dek_with_passphrase(
            vault_id,
            1,
            "slot_primary",
            "old-secret-pass",
            &dek,
            KdfParams::generate_fast_for_test().unwrap(),
        )
        .unwrap();

        assert_eq!(
            unwrap_dek_with_passphrase(vault_id, 1, std::slice::from_ref(&slot1), "wrong-pass")
                .unwrap_err(),
            CryptoError::InvalidPassphrase
        );
        let unlocked =
            unwrap_dek_with_passphrase(vault_id, 1, &[slot1], "old-secret-pass").unwrap();
        assert_eq!(unlocked.as_bytes(), dek.as_bytes());

        let (nonce, ct) = encrypt_record(
            &dek,
            vault_id,
            "mail_tag:123",
            "mail_tag",
            "123",
            "0000000000100-0000-dev_a",
            false,
            1,
            br#"{"name":"Urgent"}"#,
        )
        .unwrap();

        // Rotate passphrase by re-wrapping DEK only.
        let slot2 = wrap_dek_with_passphrase(
            vault_id,
            1,
            "slot_primary",
            "new-strong-pass",
            &unlocked,
            KdfParams::generate_fast_for_test().unwrap(),
        )
        .unwrap();
        let unlocked2 =
            unwrap_dek_with_passphrase(vault_id, 1, &[slot2], "new-strong-pass").unwrap();
        let plain = decrypt_record(
            &unlocked2,
            vault_id,
            "mail_tag:123",
            "mail_tag",
            "123",
            "0000000000100-0000-dev_a",
            false,
            1,
            &nonce,
            &ct,
        )
        .unwrap();
        assert_eq!(&*plain, br#"{"name":"Urgent"}"#);
    }

    #[test]
    fn record_aad_rejects_tamper_cross_record_and_cross_vault_replay() {
        let dek = VaultDek::generate().unwrap();
        let (nonce, ct) = encrypt_record(
            &dek,
            "vault-a",
            "account:1",
            "account",
            "1",
            "0000000000100-0000-dev_a",
            false,
            1,
            b"payload",
        )
        .unwrap();

        // Cross-vault replay rejected
        assert!(
            decrypt_record(
                &dek,
                "vault-b",
                "account:1",
                "account",
                "1",
                "0000000000100-0000-dev_a",
                false,
                1,
                &nonce,
                &ct,
            )
            .is_err()
        );
        // Tampered deleted flag rejected
        assert!(
            decrypt_record(
                &dek,
                "vault-a",
                "account:1",
                "account",
                "1",
                "0000000000100-0000-dev_a",
                true,
                1,
                &nonce,
                &ct,
            )
            .is_err()
        );
        // Cross-record graft rejected
        assert!(
            decrypt_record(
                &dek,
                "vault-a",
                "account:2",
                "account",
                "2",
                "0000000000100-0000-dev_a",
                false,
                1,
                &nonce,
                &ct,
            )
            .is_err()
        );
        // 1-bit ciphertext flip rejected
        let mut raw = B64.decode(&ct).unwrap();
        raw[0] ^= 0x01;
        assert!(
            decrypt_record(
                &dek,
                "vault-a",
                "account:1",
                "account",
                "1",
                "0000000000100-0000-dev_a",
                false,
                1,
                &nonce,
                &B64.encode(raw),
            )
            .is_err()
        );
    }

    #[test]
    fn document_mac_detects_truncation_and_watermark_tampering() {
        let dek = VaultDek::generate().unwrap();
        let mut records = BTreeMap::new();
        let (nonce, ct) = encrypt_record(
            &dek,
            "vault-1",
            "mail_tag:1",
            "mail_tag",
            "1",
            "0000000000100-0000-dev_a",
            false,
            1,
            b"{}",
        )
        .unwrap();
        records.insert(
            "mail_tag:1".to_owned(),
            SyncRecordEnvelope {
                kind: "mail_tag".to_owned(),
                id: "1".to_owned(),
                schema_version: 1,
                hlc: "0000000000100-0000-dev_a".to_owned(),
                deleted: false,
                deleted_at_ms: None,
                nonce_b64: nonce,
                ciphertext_b64: ct,
            },
        );
        let meta = DocumentEnvelopeMeta {
            app_version: Some("0.8.0"),
            created_at_ms: Some(1_700_000_000_000),
            source_kind: Some(E2eeDocumentSource::CloudSync),
        };
        let mac = compute_document_mac(
            &dek,
            1,
            "vault-1",
            "0000000000000-0000-00000000",
            &meta,
            &records,
        )
        .unwrap();
        verify_document_mac(
            &dek,
            1,
            "vault-1",
            "0000000000000-0000-00000000",
            &meta,
            &records,
            &mac,
        )
        .unwrap();

        // Tampering watermark fails
        assert!(
            verify_document_mac(
                &dek,
                1,
                "vault-1",
                "9999999999999-0000-evil",
                &meta,
                &records,
                &mac,
            )
            .is_err()
        );
        // Tampering appVersion or sourceKind fails
        let tampered_meta = DocumentEnvelopeMeta {
            app_version: Some("9.9.9"),
            ..meta.clone()
        };
        assert!(
            verify_document_mac(
                &dek,
                1,
                "vault-1",
                "0000000000000-0000-00000000",
                &tampered_meta,
                &records,
                &mac,
            )
            .is_err()
        );
        let tampered_source = DocumentEnvelopeMeta {
            source_kind: Some(E2eeDocumentSource::ManualBackup),
            ..meta.clone()
        };
        assert!(
            verify_document_mac(
                &dek,
                1,
                "vault-1",
                "0000000000000-0000-00000000",
                &tampered_source,
                &records,
                &mac,
            )
            .is_err()
        );
        // Deleting a record (truncation attack) fails
        let empty = BTreeMap::new();
        assert!(
            verify_document_mac(
                &dek,
                1,
                "vault-1",
                "0000000000000-0000-00000000",
                &meta,
                &empty,
                &mac,
            )
            .is_err()
        );
    }

    #[test]
    fn recovery_key_is_the_bip39_phrase_of_the_vault_key() {
        let dek = VaultDek(Zeroizing::new([0u8; KEY_LEN]));
        let words: Vec<String> = encode_recovery_key(&dek)
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        assert_eq!(words.len(), RECOVERY_WORD_COUNT);
        assert!(words[..23].iter().all(|word| word == "abandon"));
        assert_eq!(words[23], "art");

        let decoded = decode_recovery_key(&words.join(" ")).unwrap();
        assert_eq!(decoded.as_bytes(), &[0u8; KEY_LEN]);
    }

    #[test]
    fn recovery_key_round_trips_ignoring_case_and_spacing() {
        let dek = VaultDek::generate().unwrap();
        let phrase = encode_recovery_key(&dek);
        assert_eq!(
            decode_recovery_key(&phrase).unwrap().as_bytes(),
            dek.as_bytes()
        );

        let messy = format!("  {}\n", phrase.to_uppercase().replace(' ', "\n\t "));
        assert_eq!(
            decode_recovery_key(&messy).unwrap().as_bytes(),
            dek.as_bytes()
        );
    }

    #[test]
    fn recovery_key_rejects_bad_length_unknown_words_and_broken_checksum() {
        let dek = VaultDek::generate().unwrap();
        let phrase = encode_recovery_key(&dek);
        let words: Vec<String> = phrase.split_whitespace().map(str::to_owned).collect();

        assert_eq!(
            decode_recovery_key(&words[..12].join(" ")).unwrap_err(),
            CryptoError::InvalidRecoveryKey
        );
        assert_eq!(
            decode_recovery_key("   ").unwrap_err(),
            CryptoError::InvalidRecoveryKey
        );

        let mut unknown = words.clone();
        unknown[5] = "notaword".into();
        assert_eq!(
            decode_recovery_key(&unknown.join(" ")).unwrap_err(),
            CryptoError::InvalidRecoveryKey
        );

        // All-zero entropy pads with the checksum "art"; repeating "abandon" for
        // all 24 words instead breaks that checksum while every word stays valid.
        let bad_checksum = vec!["abandon".to_owned(); RECOVERY_WORD_COUNT];
        assert_eq!(
            decode_recovery_key(&bad_checksum.join(" ")).unwrap_err(),
            CryptoError::InvalidRecoveryKey
        );
    }

    #[test]
    fn blob_encrypt_decrypt_roundtrip_and_tamper_check() {
        let dek = VaultDek::generate().unwrap();
        let enc = encrypt_blob(&dek, "vault-1", "blob-abc", b"image-bytes").unwrap();
        assert_eq!(&enc[..4], BLOB_MAGIC);
        assert_eq!(
            decrypt_blob(&dek, "vault-1", "blob-abc", &enc).unwrap(),
            b"image-bytes"
        );
        assert!(decrypt_blob(&dek, "vault-1", "blob-other", &enc).is_err());
    }
}
