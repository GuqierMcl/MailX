-- Store tri-state RFC 8058 One-Click indicator in a compact WITHOUT ROWID side table
-- so upgrading never executes ALTER TABLE on the STRICT `messages` table (which would
-- trigger SQLite's O(N) PRAGMA quick_check('messages') scan at startup).
-- Absent row = unchecked historical/header-only message; 0 = checked, no valid RFC 8058 One-Click;
-- 1 = confirmed List-Unsubscribe-Post: List-Unsubscribe=One-Click paired with https://:443 URL.
CREATE TABLE message_unsubscribe_post (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    one_click INTEGER NOT NULL CHECK (one_click IN (0, 1))
) STRICT, WITHOUT ROWID;

-- Keep content-invalidation trigger in sync so invalidated Graph/EWS rows clear both stores.
DROP TRIGGER message_content_invalidated;
CREATE TRIGGER message_content_invalidated AFTER INSERT ON message_content_pending
BEGIN
    INSERT INTO message_versions(message_id,position_version,content_version)
    VALUES(NEW.message_id, NEW.rebound, 1)
    ON CONFLICT(message_id) DO UPDATE SET position_version=position_version+excluded.position_version,
        content_version=content_version+1;
    UPDATE messages SET body_state='missing', body_failure=NULL, preview='',
        preview_state='missing', list_unsubscribe=NULL
    WHERE id=NEW.message_id;
    DELETE FROM message_unsubscribe_post WHERE message_id=NEW.message_id;
    DELETE FROM body_inflight WHERE message_id=NEW.message_id;
    DELETE FROM message_parts WHERE message_id=NEW.message_id;
    DELETE FROM search_fts WHERE rowid IN (SELECT rowid FROM search_docs WHERE email_id=NEW.message_id);
    DELETE FROM search_docs WHERE email_id=NEW.message_id;
END;

-- Local-only per-(account, sender) unsubscribe state (not synced to e2ee_sync in Phase 1).
CREATE TABLE sender_unsubscribe_states (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    sender_address TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('unsubscribed')),
    method TEXT NOT NULL CHECK (method IN ('one_click_post', 'mailto_draft', 'manual_marked')),
    unsubscribed_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (account_id, sender_address)
) STRICT, WITHOUT ROWID;

-- Track PK-cursor progress for zero-network post-StartupReady lazy blob header backfill.
ALTER TABLE storage_perf_state
    ADD COLUMN unsubscribe_post_backfill_done INTEGER NOT NULL DEFAULT 0
    CHECK (unsubscribe_post_backfill_done IN (0, 1));
ALTER TABLE storage_perf_state
    ADD COLUMN unsubscribe_post_cursor_id TEXT NOT NULL DEFAULT '';
