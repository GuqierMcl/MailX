ALTER TABLE accounts ADD COLUMN reply_to TEXT;
ALTER TABLE accounts ADD COLUMN bcc TEXT NOT NULL DEFAULT '[]';
ALTER TABLE sender_identities ADD COLUMN bcc TEXT NOT NULL DEFAULT '[]';

-- A phase-one address containing '*' cannot supply a concrete draft default.
UPDATE sender_identities SET is_default = 0 WHERE is_default = 1 AND instr(address, '*') > 0;

CREATE TABLE identity_suggestion_dismissals (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    address TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (account_id, address)
);
