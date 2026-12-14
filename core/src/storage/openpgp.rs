//! OpenPGP key manager rows (migration 0067, docs/architecture/openpgp.md).
use chrono::{SecondsFormat, Utc};
use rusqlite::{OptionalExtension, params};

use super::Storage;
use crate::AppError;
use crate::openpgp::OpenPgpSenderKey;

/// A stored key without its secret key material.
pub(crate) struct StoredOpenPgpKey {
    pub public_key: Vec<u8>,
    /// Secret store entry of the passphrase protecting the stored secret key.
    pub secret_ref: Option<String>,
    pub imported_at: String,
}

pub(crate) struct OpenPgpKeyWrite<'a> {
    pub fingerprint: &'a str,
    pub public_key: &'a [u8],
    /// The re-protected secret key and its secret store entry. `None` keeps
    /// whatever secret key is already stored.
    pub secret: Option<(&'a [u8], &'a str)>,
    /// Lowercased addresses from the key's User IDs.
    pub addresses: &'a [String],
}

fn timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl Storage {
    pub(crate) fn openpgp_keys(&self) -> Result<Vec<StoredOpenPgpKey>, AppError> {
        let mut statement = self.db.prepare(
            "SELECT public_key, secret_ref, imported_at
             FROM openpgp_keys ORDER BY imported_at, fingerprint",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(StoredOpenPgpKey {
                    public_key: row.get(0)?,
                    secret_ref: row.get(1)?,
                    imported_at: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub(crate) fn openpgp_key(
        &self,
        fingerprint: &str,
    ) -> Result<Option<StoredOpenPgpKey>, AppError> {
        Ok(self
            .db
            .query_row(
                "SELECT public_key, secret_ref, imported_at
                 FROM openpgp_keys WHERE fingerprint = ?1",
                [fingerprint],
                |row| {
                    Ok(StoredOpenPgpKey {
                        public_key: row.get(0)?,
                        secret_ref: row.get(1)?,
                        imported_at: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// The stored, MailX-protected secret key of `fingerprint`.
    #[cfg(test)]
    pub(crate) fn openpgp_secret_key(
        &self,
        fingerprint: &str,
    ) -> Result<Option<Vec<u8>>, AppError> {
        Ok(self
            .db
            .query_row(
                "SELECT secret_key FROM openpgp_keys WHERE fingerprint = ?1",
                [fingerprint],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// The stored secret key of `fingerprint` with its secret store entry.
    pub(crate) fn openpgp_secret_entry(
        &self,
        fingerprint: &str,
    ) -> Result<Option<(Vec<u8>, String)>, AppError> {
        Ok(self
            .db
            .query_row(
                "SELECT secret_key, secret_ref FROM openpgp_keys
                 WHERE fingerprint = ?1 AND secret_key IS NOT NULL AND secret_ref IS NOT NULL",
                [fingerprint],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Replaces a stored secret key (same secret store entry) after its
    /// self-signatures changed. Returns `false` when the key has no secret.
    pub(crate) fn replace_openpgp_secret_key(
        &mut self,
        fingerprint: &str,
        secret_key: &[u8],
    ) -> Result<bool, AppError> {
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let changed = db.execute(
                "UPDATE openpgp_keys SET secret_key = ?2, updated_at = ?3
                 WHERE fingerprint = ?1 AND secret_ref IS NOT NULL",
                params![fingerprint, secret_key, timestamp()],
            )?;
            Ok(changed == 1)
        })
    }

    /// Removes `fingerprint` as the personal key of every address.
    pub(crate) fn clear_openpgp_sender_key(&mut self, fingerprint: &str) -> Result<(), AppError> {
        self.db.execute(
            "DELETE FROM openpgp_sender_keys WHERE fingerprint = ?1",
            [fingerprint],
        )?;
        Ok(())
    }

    /// Every stored secret key with the secret store entry protecting it.
    pub(crate) fn openpgp_secret_keys(&self) -> Result<Vec<(Vec<u8>, String)>, AppError> {
        let mut statement = self.db.prepare(
            "SELECT secret_key, secret_ref FROM openpgp_keys
             WHERE secret_key IS NOT NULL AND secret_ref IS NOT NULL ORDER BY fingerprint",
        )?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every stored public key, for checking signatures.
    pub(crate) fn openpgp_public_keys(&self) -> Result<Vec<Vec<u8>>, AppError> {
        let mut statement = self
            .db
            .prepare("SELECT public_key FROM openpgp_keys ORDER BY fingerprint")?;
        let rows = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Inserts or updates one key and replaces its address index. An existing
    /// secret key is never overwritten.
    pub(crate) fn save_openpgp_key(&mut self, key: OpenPgpKeyWrite<'_>) -> Result<(), AppError> {
        let now = timestamp();
        let (secret_key, secret_ref) = key.secret.unzip();
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            tx.execute(
                "INSERT INTO openpgp_keys(fingerprint, public_key, secret_key, secret_ref, imported_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT(fingerprint) DO UPDATE SET
                    public_key = excluded.public_key,
                    secret_key = COALESCE(openpgp_keys.secret_key, excluded.secret_key),
                    secret_ref = COALESCE(openpgp_keys.secret_ref, excluded.secret_ref),
                    updated_at = excluded.updated_at",
                params![key.fingerprint, key.public_key, secret_key, secret_ref, now],
            )?;
            tx.execute(
                "DELETE FROM openpgp_key_addresses WHERE fingerprint = ?1",
                [key.fingerprint],
            )?;
            {
                let mut insert = tx.prepare(
                    "INSERT OR IGNORE INTO openpgp_key_addresses(address, fingerprint) VALUES (?1, ?2)",
                )?;
                for address in key.addresses {
                    insert.execute(params![address, key.fingerprint])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Deletes one key with its addresses and sender bindings. Returns `None`
    /// when no such key exists, else the secret store entry it used.
    pub(crate) fn delete_openpgp_key(
        &mut self,
        fingerprint: &str,
    ) -> Result<Option<Option<String>>, AppError> {
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            let secret_ref: Option<Option<String>> = tx
                .query_row(
                    "SELECT secret_ref FROM openpgp_keys WHERE fingerprint = ?1",
                    [fingerprint],
                    |row| row.get(0),
                )
                .optional()?;
            if secret_ref.is_some() {
                // Foreign keys cascade, but deleting explicitly keeps this correct
                // on a connection opened without them.
                tx.execute(
                    "DELETE FROM openpgp_sender_keys WHERE fingerprint = ?1",
                    [fingerprint],
                )?;
                tx.execute(
                    "DELETE FROM openpgp_key_addresses WHERE fingerprint = ?1",
                    [fingerprint],
                )?;
                tx.execute(
                    "DELETE FROM openpgp_keys WHERE fingerprint = ?1",
                    [fingerprint],
                )?;
            }
            tx.commit()?;
            Ok(secret_ref)
        })
    }

    /// Each sending address with a personal key, and its defaults.
    pub(crate) fn openpgp_sender_keys(&self) -> Result<Vec<OpenPgpSenderKey>, AppError> {
        let mut statement = self.db.prepare(
            "SELECT address, fingerprint, encrypt_by_default, sign_by_default
             FROM openpgp_sender_keys ORDER BY address",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(OpenPgpSenderKey {
                    address: row.get(0)?,
                    fingerprint: row.get(1)?,
                    encrypt_by_default: row.get::<_, i64>(2)? != 0,
                    sign_by_default: row.get::<_, i64>(3)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Sets the defaults of an address that has a personal key. Returns
    /// `false` when it has none.
    pub(crate) fn set_openpgp_sender_defaults(
        &mut self,
        address: &str,
        encrypt_by_default: bool,
        sign_by_default: bool,
    ) -> Result<bool, AppError> {
        let changed = self.db.execute(
            "UPDATE openpgp_sender_keys
             SET encrypt_by_default = ?2, sign_by_default = ?3, updated_at = ?4
             WHERE address = ?1",
            params![
                address,
                i64::from(encrypt_by_default),
                i64::from(sign_by_default),
                timestamp()
            ],
        )?;
        Ok(changed == 1)
    }

    /// Stored public keys whose valid User IDs name `address` (lowercased).
    pub(crate) fn openpgp_public_keys_for(&self, address: &str) -> Result<Vec<Vec<u8>>, AppError> {
        let mut statement = self.db.prepare(
            "SELECT k.public_key FROM openpgp_key_addresses a
             JOIN openpgp_keys k ON k.fingerprint = a.fingerprint
             WHERE a.address = ?1 ORDER BY k.fingerprint",
        )?;
        let rows = statement
            .query_map([address], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub(crate) fn set_openpgp_sender_key(
        &mut self,
        address: &str,
        fingerprint: Option<&str>,
    ) -> Result<(), AppError> {
        match fingerprint {
            Some(fingerprint) => {
                self.db.execute(
                    "INSERT INTO openpgp_sender_keys(address, fingerprint, updated_at)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(address) DO UPDATE SET
                        fingerprint = excluded.fingerprint,
                        updated_at = excluded.updated_at",
                    params![address, fingerprint, timestamp()],
                )?;
            }
            None => {
                self.db.execute(
                    "DELETE FROM openpgp_sender_keys WHERE address = ?1",
                    [address],
                )?;
            }
        }
        Ok(())
    }

    /// Every account address and non-wildcard alias, lowercased and sorted.
    pub(crate) fn openpgp_own_addresses(&self) -> Result<Vec<String>, AppError> {
        let mut statement = self.db.prepare(
            "SELECT lower(email_address) AS address FROM accounts
             UNION
             SELECT lower(address) FROM sender_identities WHERE is_wildcard = 0
             ORDER BY address",
        )?;
        let rows = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}
