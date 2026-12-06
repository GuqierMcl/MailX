-- Local-only snooze and reminder state of inbox messages. Keyed like
-- `message_archives` ('m:' + Message-ID header, or 'i:' + local id) so
-- snoozes survive UIDVALIDITY resets.
CREATE TABLE message_snoozes (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    archive_key TEXT NOT NULL,
    snoozed_at TEXT NOT NULL,
    snoozed_until TEXT,
    awakened_at TEXT,
    reminder_dismissed INTEGER NOT NULL DEFAULT 0 CHECK (reminder_dismissed IN (0, 1)),
    CHECK (snoozed_until IS NOT NULL OR awakened_at IS NOT NULL),
    PRIMARY KEY (account_id, mailbox_source_id, archive_key)
) STRICT, WITHOUT ROWID;

CREATE INDEX message_snoozes_due ON message_snoozes (snoozed_until)
    WHERE snoozed_until IS NOT NULL;

CREATE INDEX message_snoozes_awakened ON message_snoozes (awakened_at DESC)
    WHERE snoozed_until IS NULL AND awakened_at IS NOT NULL;
