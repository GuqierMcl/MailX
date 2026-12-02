ALTER TABLE accounts ADD COLUMN reply_to TEXT;
ALTER TABLE accounts ADD COLUMN bcc TEXT NOT NULL DEFAULT '[]';
ALTER TABLE sender_identities ADD COLUMN bcc TEXT NOT NULL DEFAULT '[]';

-- Existing rows are literal addresses, even when the local part is '*'.
ALTER TABLE sender_identities ADD COLUMN is_wildcard INTEGER NOT NULL DEFAULT 0 CHECK (is_wildcard IN (0, 1));

CREATE TABLE identity_suggestion_dismissals (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    address TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (account_id, address)
);
