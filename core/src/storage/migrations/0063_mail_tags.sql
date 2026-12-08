-- Local-only user mail tags and their message bindings.
CREATE TABLE mail_tags (
    id TEXT PRIMARY KEY NOT NULL CHECK (length(id) = 36),
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 64),
    color TEXT NOT NULL CHECK (
        length(color) = 7
        AND substr(color, 1, 1) = '#'
        AND NOT (substr(color, 2) GLOB '*[^0-9a-f]*')
    ),
    sort_order INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;

CREATE INDEX mail_tags_order ON mail_tags (sort_order ASC, created_at ASC, id ASC);

-- Keyed like `message_archives` / `message_snoozes` ('m:' + Message-ID without
-- angle brackets, 'i:' + local message id, or 'o:' + outbox id when an accepted
-- local Sent copy has an empty trimmed Message-ID) so tags survive UIDVALIDITY
-- resets, folder moves, local archiving, and Sent-copy reconciliation.
CREATE TABLE message_tags (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    archive_key TEXT NOT NULL,
    tag_id TEXT NOT NULL REFERENCES mail_tags(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    PRIMARY KEY (account_id, mailbox_source_id, archive_key, tag_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX message_tags_by_tag ON message_tags (tag_id, account_id, mailbox_source_id, archive_key);
