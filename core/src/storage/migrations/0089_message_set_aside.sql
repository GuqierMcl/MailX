-- Local-only "Set aside" state of inbox messages for timeless reference parking.
-- Keyed like `message_archives` and `message_snoozes` ('m:' + Message-ID header,
-- or 'i:' + local id) so set-aside items survive UIDVALIDITY resets.
CREATE TABLE message_set_aside (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    archive_key TEXT NOT NULL,
    set_aside_at TEXT NOT NULL,
    PRIMARY KEY (account_id, mailbox_source_id, archive_key)
) STRICT, WITHOUT ROWID;

CREATE INDEX message_set_aside_ordered
    ON message_set_aside (account_id, mailbox_source_id, set_aside_at DESC);
