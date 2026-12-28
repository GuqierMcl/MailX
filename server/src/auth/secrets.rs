//! Per-instance authenticated encryption. Each vault, TOTP and settings key
//! has a different HKDF purpose and the instance ID is authenticated as well.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::AuthError;

pub(super) struct InstanceCipher {
    key: Zeroizing<[u8; 32]>,
    instance_id: Uuid,
}

impl InstanceCipher {
    pub(super) fn new(key: Zeroizing<[u8; 32]>, instance_id: Uuid) -> Self {
        Self { key, instance_id }
    }

    pub(super) fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, AuthError> {
        let cipher = XChaCha20Poly1305::new(Key::from_slice(&*self.key));
        let mut nonce = [0_u8; 24];
        getrandom::fill(&mut nonce).map_err(|e| AuthError::Internal(format!("RNG error: {e}")))?;
        let encrypted = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: self.instance_id.as_bytes(),
                },
            )
            .map_err(|_| AuthError::Internal("Cannot encrypt instance secret".into()))?;
        let mut bytes = Vec::with_capacity(nonce.len() + encrypted.len());
        bytes.extend_from_slice(&nonce);
        bytes.extend_from_slice(&encrypted);
        Ok(bytes)
    }

    pub(super) fn open(&self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, AuthError> {
        let (nonce, ciphertext) = bytes
            .split_at_checked(24)
            .ok_or_else(|| AuthError::Internal("Truncated encrypted instance secret".into()))?;
        XChaCha20Poly1305::new(Key::from_slice(&*self.key))
            .decrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: self.instance_id.as_bytes(),
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| {
                AuthError::Internal("Cannot authenticate encrypted instance secret".into())
            })
    }
}
