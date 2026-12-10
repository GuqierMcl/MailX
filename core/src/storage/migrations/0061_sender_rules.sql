CREATE TABLE sender_rules (
    address TEXT PRIMARY KEY NOT NULL,
    is_priority INTEGER NOT NULL DEFAULT 0 CHECK (is_priority IN (0, 1)),
    is_blocked INTEGER NOT NULL DEFAULT 0 CHECK (is_blocked IN (0, 1)),
    updated_at TEXT NOT NULL,
    CHECK (NOT (is_priority = 1 AND is_blocked = 1))
) STRICT;

CREATE INDEX idx_sender_rules_priority ON sender_rules(address) WHERE is_priority = 1;
CREATE INDEX idx_sender_rules_blocked ON sender_rules(address) WHERE is_blocked = 1;
