-- Moves to another server folder the user requested but MailX has not yet
-- finished on the server. While a row exists the message shows in the target
-- folder; the messages row keeps its server location in the source folder.
-- Undo is possible while started = 0. On success the messages row is rewritten
-- to the target location (same local id) and this row removed; on final
-- failure this row is removed and the message shows in its source again.
CREATE TABLE message_moves (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    batch_id TEXT NOT NULL,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    uid_validity INTEGER NOT NULL CHECK (uid_validity >= 0),
    uid INTEGER NOT NULL CHECK (uid > 0),
    target_folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    -- The target's UIDVALIDITY and UIDNEXT read before the first server
    -- attempt; retries reuse them to find the moved message again.
    target_uid_validity INTEGER CHECK (target_uid_validity IS NULL OR target_uid_validity >= 0),
    target_uid_next INTEGER CHECK (target_uid_next IS NULL OR target_uid_next > 0),
    due_at TEXT NOT NULL,
    started INTEGER NOT NULL DEFAULT 0 CHECK (started IN (0, 1)),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    created_at TEXT NOT NULL
) STRICT;

CREATE INDEX message_moves_account_due ON message_moves(account_id, due_at);
CREATE INDEX message_moves_batch ON message_moves(batch_id);
CREATE INDEX message_moves_target ON message_moves(target_folder_id);
