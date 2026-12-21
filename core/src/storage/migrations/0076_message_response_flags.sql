-- Persisted replied and forwarded flags on cached messages, plus server
-- write-back support for `\Answered` and `$Forwarded` in `flag_changes`.
ALTER TABLE messages ADD COLUMN is_replied INTEGER NOT NULL DEFAULT 0 CHECK (is_replied IN (0, 1));
ALTER TABLE messages ADD COLUMN is_forwarded INTEGER NOT NULL DEFAULT 0 CHECK (is_forwarded IN (0, 1));

-- Backfill from already-cached raw server flags (`\Answered`, `$Forwarded`, `Forwarded`).
UPDATE messages
SET is_replied = 1
WHERE is_replied = 0
  AND json_valid(flags)
  AND json_type(flags) = 'array'
  AND EXISTS (
    SELECT 1 FROM json_each(messages.flags)
    WHERE lower(CAST(value AS TEXT)) = '\answered'
  );

UPDATE messages
SET is_forwarded = 1
WHERE is_forwarded = 0
  AND json_valid(flags)
  AND json_type(flags) = 'array'
  AND EXISTS (
    SELECT 1 FROM json_each(messages.flags)
    WHERE lower(CAST(value AS TEXT)) IN ('$forwarded', 'forwarded')
  );

-- Backfill historical replies where a same-account Sent message references this
-- message via In-Reply-To (covers POP3, Graph delta, and SMTP sends made before
-- `\Answered` write-back existed).
UPDATE messages
SET is_replied = 1
WHERE is_replied = 0
  AND COALESCE(message_id_header, '') <> ''
  AND EXISTS (
    SELECT 1 FROM messages sent
    JOIN folders sf ON sf.id = sent.folder_id
      AND sf.account_id = sent.account_id
      AND sf.mailbox_source_id = sent.mailbox_source_id
    WHERE sent.account_id = messages.account_id
      AND sent.remote_state = 'present'
      AND sf.role = 'sent'
      AND sent.in_reply_to = messages.message_id_header
  );

-- Rebuild `flag_changes` to admit `'answered'` and `'forwarded'` alongside
-- `'seen'` and `'flagged'`.
CREATE TABLE flag_changes_next (
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    flag TEXT NOT NULL CHECK (flag IN ('seen', 'flagged', 'answered', 'forwarded')),
    wanted INTEGER NOT NULL CHECK (wanted IN (0, 1)),
    state TEXT NOT NULL CHECK (state IN ('pending', 'local')) DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (message_id, flag)
) STRICT;

INSERT INTO flag_changes_next
    (message_id, flag, wanted, state, attempts, created_at, updated_at)
SELECT message_id, flag, wanted, state, attempts, created_at, updated_at
FROM flag_changes;

DROP TABLE flag_changes;
ALTER TABLE flag_changes_next RENAME TO flag_changes;

CREATE INDEX flag_changes_pending ON flag_changes(state, message_id);
