//! The instance's encrypted mailbox credentials. The server holds the instance lock;
//! the mutex serializes read-modify-write operations within that process.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use mailx_core::secrets::{SecretStore, SecretStoreError, SecretValue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

const VAULT_FORMAT_BYTE: u8 = 1;
const VAULT_JSON_VERSION: u32 = 1;
const NONCE_LEN: usize = 24;

#[derive(Serialize, Deserialize)]
struct VaultPlaintext {
    version: u32,
    secrets: BTreeMap<String, String>,
}

/// Read only the first UTF-8 line. Preserve padding for callers that need to
/// distinguish a path from a different directory with the same trimmed name.
pub(crate) fn read_first_line(path: &Path) -> Result<Zeroizing<String>, String> {
    let mut line = Zeroizing::new(String::new());
    if cfg!(unix) && path == Path::new("/dev/stdin") {
        // After dropping container privileges the inherited pipe is still
        // readable, but the target user may not be allowed to reopen its inode.
        std::io::stdin().read_line(&mut line)
    } else {
        fs::File::open(path).and_then(|file| BufReader::new(file).read_line(&mut line))
    }
    .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
    Ok(line)
}

pub struct EncryptedVaultStore {
    instance_id: Uuid,
    vault_path: PathBuf,
    derived_key: Zeroizing<[u8; 32]>,
    lock: Mutex<()>,
}

impl EncryptedVaultStore {
    pub(crate) fn open(
        mail_dir: &Path,
        instance_id: Uuid,
        derived_key: Zeroizing<[u8; 32]>,
        create: bool,
    ) -> Result<Self, SecretStoreError> {
        let store = Self {
            instance_id,
            vault_path: mail_dir.join("vault.enc"),
            derived_key,
            lock: Mutex::new(()),
        };
        if create {
            // Even an empty mailbox has authenticated storage tied to this instance.
            store.write_locked(&BTreeMap::new(), true)?;
        } else {
            store.read_locked()?;
        }
        Ok(store)
    }

    pub(crate) fn validate(
        &self,
        mail_dir: &Path,
        instance_id: Uuid,
    ) -> Result<(), SecretStoreError> {
        if self.instance_id != instance_id || self.vault_path.parent() != Some(mail_dir) {
            return Err(SecretStoreError::Failed);
        }
        let _guard = self.lock.lock().map_err(|_| SecretStoreError::Failed)?;
        self.read_locked().map(|_| ())
    }

    /// An unregistered instance may contain only its original empty vault.
    pub(crate) fn validate_unused(&self) -> Result<(), String> {
        let mail = self.vault_path.parent().ok_or("Missing mail directory")?;
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Cannot lock the mailbox vault")?;
        for entry in fs::read_dir(mail).map_err(|e| e.to_string())? {
            if entry.map_err(|e| e.to_string())?.path() != self.vault_path {
                return Err("Unregistered instance contains mail data. Restore the matching instance backup.".into());
            }
        }
        let entries = self
            .read_locked()
            .map_err(|_| "Cannot authenticate mail/vault.enc")?;
        if !entries.is_empty() {
            return Err("Unregistered instance contains mailbox credentials. Restore the matching instance backup.".into());
        }
        Ok(())
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(Key::from_slice(&*self.derived_key))
    }

    fn read_locked(&self) -> Result<BTreeMap<String, String>, SecretStoreError> {
        let raw = crate::instance::read_private_file(&self.vault_path)
            .map_err(|_| SecretStoreError::Unavailable)?;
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
                        aad: self.instance_id.as_bytes(),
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

    fn write_locked(
        &self,
        secrets: &BTreeMap<String, String>,
        create: bool,
    ) -> Result<(), SecretStoreError> {
        let parent = self
            .vault_path
            .parent()
            .ok_or(SecretStoreError::Unavailable)?;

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
                    aad: self.instance_id.as_bytes(),
                },
            )
            .map_err(|_| SecretStoreError::Failed)?;

        let mut encoded = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
        encoded.push(VAULT_FORMAT_BYTE);
        encoded.extend_from_slice(&nonce_bytes);
        encoded.extend_from_slice(&ciphertext);

        if create {
            return crate::instance::write_new_file(&self.vault_path, &encoded)
                .map_err(|_| SecretStoreError::Unavailable);
        }
        let tmp_path = parent.join(format!(".vault.enc.tmp.{}", Uuid::new_v4()));
        crate::instance::write_new_file(&tmp_path, &encoded)
            .map_err(|_| SecretStoreError::Failed)?;
        if fs::rename(&tmp_path, &self.vault_path).is_err() {
            let _ = fs::remove_file(&tmp_path);
            return Err(SecretStoreError::Failed);
        }
        #[cfg(unix)]
        if let Ok(dir_file) = fs::File::open(parent) {
            let _ = dir_file.sync_all();
        }
        Ok(())
    }
}

impl SecretStore for EncryptedVaultStore {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
        let _guard = self.lock.lock().map_err(|_| SecretStoreError::Failed)?;
        let secrets = self.read_locked()?;
        Ok(secrets.get(key).cloned().map(SecretValue::new))
    }

    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
        let _guard = self.lock.lock().map_err(|_| SecretStoreError::Failed)?;
        // Read existing vault first so a corrupt vault.enc fails closed rather than being overwritten!
        let mut secrets = self.read_locked()?;
        secrets.insert(key.to_owned(), value.expose_secret().to_owned());
        self.write_locked(&secrets, false)
    }

    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        let _guard = self.lock.lock().map_err(|_| SecretStoreError::Failed)?;
        let mut secrets = self.read_locked()?;
        if secrets.remove(key).is_some() {
            self.write_locked(&secrets, false)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_vault_rejects_swapped_missing_and_tampered_ciphertext() {
        let dir = tempfile::tempdir().unwrap();
        let key = Zeroizing::new([7; 32]);
        let instance = Uuid::new_v4();
        let store_a = EncryptedVaultStore::open(dir.path(), instance, key.clone(), true).unwrap();
        assert!(store_a.get("imap:pw").unwrap().is_none());

        store_a
            .set("imap:pw", &SecretValue::new("s3cr3t-pass".to_owned()))
            .unwrap();
        assert_eq!(
            store_a.get("imap:pw").unwrap().unwrap().expose_secret(),
            "s3cr3t-pass"
        );

        let path = dir.path().join("vault.enc");
        assert!(EncryptedVaultStore::open(dir.path(), Uuid::new_v4(), key.clone(), false).is_err());
        assert!(
            EncryptedVaultStore::open(dir.path(), instance, Zeroizing::new([8; 32]), false)
                .is_err()
        );
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        fs::write(&path, &bytes).unwrap();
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
        assert_eq!(fs::read(&path).unwrap(), bytes);
        fs::remove_file(&path).unwrap();
        assert!(
            store_a
                .set("other", &SecretValue::new("value".into()))
                .is_err()
        );
        assert!(!path.exists());
    }
}
