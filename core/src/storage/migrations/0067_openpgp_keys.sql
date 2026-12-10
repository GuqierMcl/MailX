-- OpenPGP key manager (docs/architecture/openpgp.md). `public_key` holds the
-- binary transferable public key with only verified self-signatures.
-- `secret_key` is the binary transferable secret key, locked with a random
-- passphrase MailX keeps in the system secret store under `secret_ref`.
CREATE TABLE openpgp_keys (
    fingerprint TEXT PRIMARY KEY NOT NULL,
    public_key BLOB NOT NULL,
    secret_key BLOB,
    secret_ref TEXT,
    imported_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK ((secret_key IS NULL) = (secret_ref IS NULL))
) STRICT;

-- Lowercased addresses from each key's valid User IDs, for finding the keys
-- of a recipient or sender.
CREATE TABLE openpgp_key_addresses (
    address TEXT NOT NULL,
    fingerprint TEXT NOT NULL REFERENCES openpgp_keys(fingerprint) ON DELETE CASCADE,
    PRIMARY KEY (address, fingerprint)
) STRICT;

CREATE INDEX idx_openpgp_key_addresses_fingerprint ON openpgp_key_addresses(fingerprint);

-- The personal key (with secret key) each of the user's sending addresses
-- uses, and whether new messages from it are encrypted / signed by default.
CREATE TABLE openpgp_sender_keys (
    address TEXT PRIMARY KEY NOT NULL,
    fingerprint TEXT NOT NULL REFERENCES openpgp_keys(fingerprint) ON DELETE CASCADE,
    encrypt_by_default INTEGER NOT NULL DEFAULT 0 CHECK (encrypt_by_default IN (0, 1)),
    sign_by_default INTEGER NOT NULL DEFAULT 0 CHECK (sign_by_default IN (0, 1)),
    updated_at TEXT NOT NULL
) STRICT;

CREATE INDEX idx_openpgp_sender_keys_fingerprint ON openpgp_sender_keys(fingerprint);
