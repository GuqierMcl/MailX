-- Separate default signature overrides for replies and forwards (global,
-- per-account, and per-alias). New-mail defaults stay in `signatures.is_default`,
-- `account_signatures`, and `identity_signatures`, so deleting a reply signature
-- never cascades into a new-mail override.

CREATE TABLE signature_reply_default (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    mode TEXT NOT NULL CHECK (mode IN ('none', 'specific')),
    signature_id TEXT REFERENCES signatures(id) ON DELETE CASCADE,
    CHECK (
        (mode = 'none' AND signature_id IS NULL) OR
        (mode = 'specific' AND signature_id IS NOT NULL)
    )
) STRICT;

CREATE TABLE account_reply_signatures (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    mode TEXT NOT NULL CHECK (mode IN ('followGlobal', 'sameAsNew', 'none', 'specific')),
    signature_id TEXT REFERENCES signatures(id) ON DELETE CASCADE,
    CHECK (
        (mode IN ('followGlobal', 'sameAsNew', 'none') AND signature_id IS NULL) OR
        (mode = 'specific' AND signature_id IS NOT NULL)
    )
) STRICT;

CREATE INDEX account_reply_signatures_by_signature ON account_reply_signatures (signature_id);

CREATE TABLE identity_reply_signatures (
    identity_id TEXT PRIMARY KEY REFERENCES sender_identities(id) ON DELETE CASCADE,
    mode TEXT NOT NULL CHECK (mode IN ('followAccount', 'sameAsNew', 'none', 'specific')),
    signature_id TEXT REFERENCES signatures(id) ON DELETE CASCADE,
    CHECK (
        (mode IN ('followAccount', 'sameAsNew', 'none') AND signature_id IS NULL) OR
        (mode = 'specific' AND signature_id IS NOT NULL)
    )
) STRICT;

CREATE INDEX identity_reply_signatures_by_signature ON identity_reply_signatures (signature_id);
