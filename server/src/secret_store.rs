//! Per-user AEAD encrypted file `SecretStore` (`vault.enc`).
//!
//! Derives a dedicated per-user key via `HKDF-SHA256(ikm=master_key, salt=user_id, info="mailx-server-vault-v1")`
//! and encrypts JSON `{ "version": 1, "secrets": { ... } }` with `XChaCha20-Poly1305` (24-byte random nonce,
//! `AAD = user_id`). Corrupt or tampered vaults fail closed (`SecretStoreError::Failed`) and are never overwritten.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use mailx_core::secrets::{SecretStore, SecretStoreError, SecretValue};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

const VAULT_FORMAT_BYTE: u8 = 1;
const VAULT_JSON_VERSION: u32 = 1;
const NONCE_LEN: usize = 24;
const HKDF_INFO: &[u8] = b"mailx-server-vault-v1";

#[derive(Serialize, Deserialize)]
struct VaultPlaintext {
    version: u32,
    secrets: BTreeMap<String, String>,
}

pub fn read_trimmed_first_line(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| format!("invalid UTF-8 in '{}': {e}", path.display()))?;
    Ok(text.lines().next().unwrap_or("").trim().to_owned())
}

struct VaultLockGuard<'a> {
    _mutex: MutexGuard<'a, ()>,
    #[cfg(unix)]
    _flock_file: fs::File,
}

#[cfg(unix)]
impl Drop for VaultLockGuard<'_> {
    fn drop(&mut self) {
        let _ = rustix::fs::flock(&self._flock_file, rustix::fs::FlockOperation::Unlock);
    }
}

pub struct EncryptedVaultStore {
    user_id: String,
    vault_path: PathBuf,
    #[cfg(unix)]
    lock_path: PathBuf,
    derived_key: Zeroizing<[u8; 32]>,
    lock: Mutex<()>,
}

impl EncryptedVaultStore {
    pub fn new(
        master_key: &[u8; 32],
        user_id: &str,
        user_dir: &Path,
    ) -> Result<Self, SecretStoreError> {
        if user_id.trim().is_empty() {
            return Err(SecretStoreError::Failed);
        }
        let hk = Hkdf::<Sha256>::new(Some(user_id.as_bytes()), master_key);
        let mut okm = Zeroizing::new([0_u8; 32]);
        hk.expand(HKDF_INFO, &mut *okm)
            .map_err(|_| SecretStoreError::Failed)?;

        Ok(Self {
            user_id: user_id.to_owned(),
            vault_path: user_dir.join("vault.enc"),
            #[cfg(unix)]
            lock_path: user_dir.join("vault.lock"),
            derived_key: okm,
            lock: Mutex::new(()),
        })
    }

    fn acquire_lock(&self) -> Result<VaultLockGuard<'_>, SecretStoreError> {
        let mutex_guard = self.lock.lock().map_err(|_| SecretStoreError::Failed)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            if let Some(parent) = self.lock_path.parent() {
                fs::create_dir_all(parent).map_err(|_| SecretStoreError::Unavailable)?;
            }
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(&self.lock_path)
                .map_err(|_| SecretStoreError::Unavailable)?;
            rustix::fs::flock(&file, rustix::fs::FlockOperation::LockExclusive)
                .map_err(|_| SecretStoreError::Unavailable)?;
            Ok(VaultLockGuard {
                _mutex: mutex_guard,
                _flock_file: file,
            })
        }
        #[cfg(not(unix))]
        {
            Ok(VaultLockGuard {
                _mutex: mutex_guard,
            })
        }
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(Key::from_slice(&*self.derived_key))
    }

    fn read_locked(&self) -> Result<BTreeMap<String, String>, SecretStoreError> {
        let raw = match fs::read(&self.vault_path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(_) => return Err(SecretStoreError::Unavailable),
        };
        // Fail-closed: even a 0-byte or truncated vault.enc is treated as corruption.
        if raw.len() < 1 + NONCE_LEN + 16 {
            return Err(SecretStoreError::Failed);
        }
        if raw[0] != VAULT_FORMAT_BYTE {
            return Err(SecretStoreError::Failed);
        }
        let nonce = XNonce::from_slice(&raw[1..1 + NONCE_LEN]);
        let ciphertext = &raw[1 + NONCE_LEN..];
        let plaintext = Zeroizing::new(
            self.cipher()
                .decrypt(
                    nonce,
                    Payload {
                        msg: ciphertext,
                        aad: self.user_id.as_bytes(),
                    },
                )
                .map_err(|_| SecretStoreError::Failed)?,
        );
        let parsed: VaultPlaintext =
            serde_json::from_slice(&plaintext).map_err(|_| SecretStoreError::Failed)?;
        if parsed.version != VAULT_JSON_VERSION {
            return Err(SecretStoreError::Failed);
        }
        Ok(parsed.secrets)
    }

    fn write_locked(&self, secrets: &BTreeMap<String, String>) -> Result<(), SecretStoreError> {
        let parent = self
            .vault_path
            .parent()
            .ok_or(SecretStoreError::Unavailable)?;
        fs::create_dir_all(parent).map_err(|_| SecretStoreError::Unavailable)?;

        let payload = VaultPlaintext {
            version: VAULT_JSON_VERSION,
            secrets: secrets.clone(),
        };
        let json_bytes =
            Zeroizing::new(serde_json::to_vec(&payload).map_err(|_| SecretStoreError::Failed)?);

        let mut nonce_bytes = [0_u8; NONCE_LEN];
        getrandom::fill(&mut nonce_bytes).map_err(|_| SecretStoreError::Failed)?;
        let nonce = XNonce::from_slice(&nonce_bytes);

        let ciphertext = self
            .cipher()
            .encrypt(
                nonce,
                Payload {
                    msg: &json_bytes,
                    aad: self.user_id.as_bytes(),
                },
            )
            .map_err(|_| SecretStoreError::Failed)?;

        let mut encoded = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
        encoded.push(VAULT_FORMAT_BYTE);
        encoded.extend_from_slice(&nonce_bytes);
        encoded.extend_from_slice(&ciphertext);

        let tmp_name = format!(".vault.enc.tmp.{}", uuid::Uuid::new_v4());
        let tmp_path = parent.join(tmp_name);

        let write_result = (|| -> std::io::Result<()> {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp_path)?;
            file.write_all(&encoded)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, &self.vault_path)?;
            #[cfg(unix)]
            if let Ok(dir_file) = fs::File::open(parent) {
                let _ = dir_file.sync_all();
            }
            Ok(())
        })();

        if write_result.is_err() {
            let _ = fs::remove_file(&tmp_path);
            return Err(SecretStoreError::Failed);
        }
        Ok(())
    }
}

impl SecretStore for EncryptedVaultStore {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
        let _guard = self.acquire_lock()?;
        let secrets = self.read_locked()?;
        Ok(secrets.get(key).cloned().map(SecretValue::new))
    }

    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
        let _guard = self.acquire_lock()?;
        // Read existing vault first so a corrupt vault.enc fails closed rather than being overwritten!
        let mut secrets = self.read_locked()?;
        secrets.insert(key.to_owned(), value.expose_secret().to_owned());
        self.write_locked(&secrets)
    }

    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        let _guard = self.acquire_lock()?;
        if !self.vault_path.exists() {
            return Ok(());
        }
        let mut secrets = self.read_locked()?;
        if secrets.remove(key).is_some() {
            self.write_locked(&secrets)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_user_vault_isolates_aad_and_fails_closed_on_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let master = [7_u8; 32];
        let user_a_dir = dir.path().join("user-a");
        let user_b_dir = dir.path().join("user-b");
        fs::create_dir_all(&user_a_dir).unwrap();
        fs::create_dir_all(&user_b_dir).unwrap();

        let store_a =
            EncryptedVaultStore::new(&master, "11111111-1111-4111-8111-111111111111", &user_a_dir)
                .unwrap();
        assert!(store_a.get("imap:pw").unwrap().is_none());

        store_a
            .set("imap:pw", &SecretValue::new("s3cr3t-pass".to_owned()))
            .unwrap();
        assert_eq!(
            store_a.get("imap:pw").unwrap().unwrap().expose_secret(),
            "s3cr3t-pass"
        );

        // Copying User A's vault.enc into User B's directory MUST fail closed due to HKDF salt + AAD mismatch!
        fs::copy(user_a_dir.join("vault.enc"), user_b_dir.join("vault.enc")).unwrap();
        let store_b =
            EncryptedVaultStore::new(&master, "22222222-2222-4222-8222-222222222222", &user_b_dir)
                .unwrap();
        assert_eq!(
            store_b.get("imap:pw").unwrap_err(),
            SecretStoreError::Failed
        );
        assert_eq!(
            store_b
                .set("other", &SecretValue::new("val".to_owned()))
                .unwrap_err(),
            SecretStoreError::Failed
        );

        // Corrupting a single byte in User A's vault.enc also fails closed and refuses overwrite.
        let mut bytes = fs::read(user_a_dir.join("vault.enc")).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        fs::write(user_a_dir.join("vault.enc"), bytes).unwrap();
        assert_eq!(
            store_a.get("imap:pw").unwrap_err(),
            SecretStoreError::Failed
        );
        assert_eq!(
            store_a
                .set("imap:pw", &SecretValue::new("overwrite".to_owned()))
                .unwrap_err(),
            SecretStoreError::Failed
        );
    }
}
