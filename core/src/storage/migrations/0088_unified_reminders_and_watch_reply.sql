-- Unified reminder delivery tracking for snoozed inbox messages and local
-- outgoing "Watch for Reply" follow-up tracking keyed like `message_archives`
-- / `message_tags` ('m:' + Message-ID, 'o:' + outbox id, or 'i:' + local id).
ALTER TABLE message_snoozes ADD COLUMN notified_at TEXT;

-- Pre-existing awakened snoozes from prior launches are already surfaced in Inbox;
-- mark them notified so upgrading does not emit duplicate catch-up OS notifications.
UPDATE message_snoozes
SET notified_at = awakened_at
WHERE snoozed_until IS NULL AND awakened_at IS NOT NULL;

CREATE INDEX message_snoozes_pending_reminder
    ON message_snoozes (account_id, mailbox_source_id, awakened_at DESC)
    WHERE snoozed_until IS NULL AND awakened_at IS NOT NULL AND reminder_dismissed = 0;

CREATE TABLE message_reply_watches (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    archive_key TEXT NOT NULL,
    watched_at TEXT NOT NULL,
    due_at TEXT,
    overdue_at TEXT,
    notified_at TEXT,
    reminder_dismissed INTEGER NOT NULL DEFAULT 0 CHECK (reminder_dismissed IN (0, 1)),
    CHECK (due_at IS NOT NULL OR overdue_at IS NOT NULL),
    PRIMARY KEY (account_id, mailbox_source_id, archive_key)
) STRICT, WITHOUT ROWID;

CREATE INDEX message_reply_watches_due
    ON message_reply_watches (due_at)
    WHERE due_at IS NOT NULL;

CREATE INDEX message_reply_watches_overdue
    ON message_reply_watches (account_id, mailbox_source_id, overdue_at DESC)
    WHERE due_at IS NULL AND overdue_at IS NOT NULL AND reminder_dismissed = 0;
