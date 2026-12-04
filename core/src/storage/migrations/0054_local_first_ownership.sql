-- Local-first ownership, folder origin, unified local sequence allocator,
-- and blob retirement journal (Phase 2).
ALTER TABLE accounts ADD COLUMN protocol_kind TEXT
    CHECK (protocol_kind IS NULL OR length(protocol_kind) > 0);

UPDATE accounts SET protocol_kind = mail_backend WHERE protocol_kind IS NULL;

ALTER TABLE folders ADD COLUMN origin TEXT NOT NULL DEFAULT 'remote'
    CHECK (origin IN ('remote', 'local'));

CREATE TABLE folder_seq (
    folder_id TEXT PRIMARY KEY REFERENCES folders(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL CHECK (generation >= 0),
    highest_uid INTEGER NOT NULL DEFAULT 0 CHECK (highest_uid BETWEEN 0 AND 4294967295)
) STRICT;

-- Migrate EWS local UID watermarks into `folder_seq` (proxy generation 1).
-- Keep `ews_folder_state` as an empty retired table so migration 34's
-- `verify_required_tables` check continues to pass on subsequent startups.
INSERT INTO folder_seq (folder_id, generation, highest_uid)
SELECT folder_id, 1, highest_uid FROM ews_folder_state;

DELETE FROM ews_folder_state;

ALTER TABLE messages ADD COLUMN sync_link_state TEXT NOT NULL DEFAULT 'linked'
    CHECK (sync_link_state IN ('linked', 'detached', 'local_only'));

ALTER TABLE messages ADD COLUMN body_retention TEXT NOT NULL DEFAULT 'cache'
    CHECK (body_retention IN ('cache', 'pinned', 'authoritative'));

CREATE INDEX message_bodies_raw_sha256 ON message_bodies (raw_sha256);

CREATE TABLE blob_retirements (
    raw_sha256 TEXT NOT NULL,
    reason TEXT NOT NULL,
    retired_at TEXT NOT NULL,
    PRIMARY KEY (raw_sha256, reason, retired_at)
) WITHOUT ROWID, STRICT;
