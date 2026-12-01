-- Extra sending addresses (aliases) of an account. The primary address stays
-- `accounts.email_address` and has no row here.
CREATE TABLE sender_identities (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    address TEXT NOT NULL,
    sender_name TEXT,
    reply_to TEXT,
    hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1)),
    is_default INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE UNIQUE INDEX sender_identities_address
    ON sender_identities (account_id, lower(address));
CREATE UNIQUE INDEX sender_identities_single_default
    ON sender_identities (account_id) WHERE is_default = 1;

-- Only overrides are stored; a missing row follows the account's signature.
CREATE TABLE identity_signatures (
    identity_id TEXT PRIMARY KEY REFERENCES sender_identities(id) ON DELETE CASCADE,
    mode TEXT NOT NULL CHECK (mode IN ('none', 'specific')),
    signature_id TEXT REFERENCES signatures(id) ON DELETE CASCADE,
    CHECK (
        (mode = 'none' AND signature_id IS NULL) OR
        (mode = 'specific' AND signature_id IS NOT NULL)
    )
);

CREATE INDEX identity_signatures_by_signature ON identity_signatures (signature_id);

-- The sending address a draft uses; NULL is the account's primary address.
ALTER TABLE drafts ADD COLUMN sender_address TEXT;
