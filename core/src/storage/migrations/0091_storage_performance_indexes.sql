-- Strictly O(1) storage performance indexes and lightweight tracking tables.
-- Never creates indexes on or scans large tables (`messages`, `message_bodies`,
-- `message_parts`, `search_docs`, `search_fts`, `ews_items`, `pop3_uidl_state`).

-- Cover ON DELETE SET NULL on `drafts.source_email_id` and per-account draft lookups.
CREATE INDEX drafts_by_source_email
    ON drafts (source_email_id)
    WHERE source_email_id IS NOT NULL;

CREATE INDEX drafts_by_account_source_email
    ON drafts (account_id, source_email_id)
    WHERE source_email_id IS NOT NULL;

-- Fast pending gate & scan for unreconciled accepted local Sent copies.
CREATE INDEX outbox_unreconciled_sent
    ON outbox (account_id)
    WHERE state = 'accepted'
      AND server_copy_message_id IS NULL
      AND copy_status IN ('notNeeded', 'written');

-- Broaden `outbox_by_conversation` so conversation adoption and lookups on
-- non-accepted or reconciled rows can still use `(account_id, conversation_id)`.
DROP INDEX IF EXISTS outbox_by_conversation;
CREATE INDEX outbox_by_conversation
    ON outbox (account_id, conversation_id)
    WHERE conversation_id IS NOT NULL;

-- Small-table index on active folder backfill cursors and durable sent-identity
-- policy completion stamp to avoid repeated full Sent folder scans.
CREATE INDEX folder_sync_cursors_active_history
    ON folder_sync_cursors (folder_id)
    WHERE history_state IN ('running', 'paused', 'failed', 'completed');

ALTER TABLE folder_sync_cursors
    ADD COLUMN sent_identity_policy_done TEXT;

-- Ordered index on retirement timestamps for bounded blob pruning.
CREATE INDEX blob_retirements_by_time
    ON blob_retirements (retired_at, raw_sha256);

-- Tracks live in-flight body downloads so startup recovery is O(1) instead of
-- scanning `messages` for `body_state = 'fetching'`.
CREATE TABLE body_inflight (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

-- Tracks one-time deferred post-StartupReady maintenance sweeps.
CREATE TABLE storage_perf_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    legacy_fetching_swept INTEGER NOT NULL DEFAULT 0 CHECK (legacy_fetching_swept IN (0, 1))
) STRICT;

INSERT INTO storage_perf_state (id, legacy_fetching_swept) VALUES (1, 0);

-- Inverted reference lookup table for conversation threading (`In-Reply-To` /
-- `References`), populated incrementally on writes and by a background pass.
CREATE TABLE message_thread_refs (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    ref_message_id TEXT NOT NULL,
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    PRIMARY KEY (account_id, ref_message_id, message_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX message_thread_refs_by_message
    ON message_thread_refs (message_id);

ALTER TABLE threading_state
    ADD COLUMN refs_version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE threading_state
    ADD COLUMN refs_backfill_done INTEGER NOT NULL DEFAULT 0 CHECK (refs_backfill_done IN (0, 1));
ALTER TABLE threading_state
    ADD COLUMN refs_cursor_id TEXT NOT NULL DEFAULT '';
