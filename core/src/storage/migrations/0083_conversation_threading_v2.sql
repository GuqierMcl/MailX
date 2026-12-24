-- Outbox conversation link & reply headers for instant local-sent echo and rethread survival,
-- explicit draft reply-detach metadata, and resumable threading_state cursor (O(1) DDL; no messages scan).
ALTER TABLE outbox ADD COLUMN conversation_id TEXT;
ALTER TABLE outbox ADD COLUMN in_reply_to TEXT;
ALTER TABLE outbox ADD COLUMN references_header TEXT;

CREATE INDEX outbox_by_conversation ON outbox (account_id, conversation_id)
    WHERE conversation_id IS NOT NULL
      AND state = 'accepted'
      AND server_copy_message_id IS NULL
      AND deleted_locally_at IS NULL;

ALTER TABLE drafts ADD COLUMN source_subject TEXT;
ALTER TABLE drafts ADD COLUMN reply_in_reply_to TEXT;
ALTER TABLE drafts ADD COLUMN reply_references TEXT;
ALTER TABLE drafts ADD COLUMN thread_detached INTEGER NOT NULL DEFAULT 0 CHECK (thread_detached IN (0, 1));

CREATE TABLE threading_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    generation INTEGER NOT NULL,
    rule_version INTEGER NOT NULL,
    policy TEXT NOT NULL CHECK (policy IN ('keep', 'split')),
    rebuild_done INTEGER NOT NULL CHECK (rebuild_done IN (0, 1)),
    cursor_account_id TEXT NOT NULL,
    cursor_received_at TEXT NOT NULL,
    cursor_id TEXT NOT NULL
) STRICT;

INSERT INTO threading_state (
    id, generation, rule_version, policy, rebuild_done, cursor_account_id, cursor_received_at, cursor_id
) VALUES (1, 2, 2, 'keep', 0, '', '', '');
