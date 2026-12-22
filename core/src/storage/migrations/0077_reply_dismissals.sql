-- Local-only dismissals for the Now page "Awaiting reply" module.
-- Keyed like `message_archives` and `message_snoozes` ('m:' + Message-ID
-- header, or 'i:' + local id) so dismissals survive UIDVALIDITY resets.
CREATE TABLE message_reply_dismissals (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    archive_key TEXT NOT NULL,
    dismissed_at TEXT NOT NULL,
    PRIMARY KEY (account_id, mailbox_source_id, archive_key)
) STRICT, WITHOUT ROWID;
