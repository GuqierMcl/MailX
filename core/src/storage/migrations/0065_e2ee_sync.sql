-- End-to-end encrypted configuration sync metadata, dirty tracking, tombstones,
-- forward-compatible passthrough envelopes, pending parentless records, and blob tracking.
CREATE TABLE e2ee_sync_state (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    device_id TEXT NOT NULL,
    vault_id TEXT,
    config_json TEXT NOT NULL DEFAULT '{}',
    last_hlc TEXT NOT NULL,
    last_synced_hlc TEXT,
    last_remote_etag TEXT,
    last_remote_updated_at TEXT,
    last_sync_at TEXT,
    last_error_code TEXT,
    skipped_attachments_count INTEGER NOT NULL DEFAULT 0 CHECK (skipped_attachments_count >= 0)
) STRICT;

CREATE TABLE e2ee_sync_records (
    record_key TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL,
    record_id TEXT NOT NULL,
    hlc TEXT NOT NULL,
    deleted INTEGER NOT NULL CHECK (deleted IN (0, 1)),
    deleted_at_ms INTEGER,
    dirty INTEGER NOT NULL CHECK (dirty IN (0, 1)),
    payload_hash TEXT
) STRICT;

CREATE INDEX e2ee_sync_records_dirty ON e2ee_sync_records (dirty) WHERE dirty = 1;
CREATE INDEX e2ee_sync_records_kind ON e2ee_sync_records (kind, record_id);

CREATE TABLE e2ee_sync_passthrough (
    record_key TEXT PRIMARY KEY NOT NULL,
    hlc TEXT NOT NULL,
    envelope_json TEXT NOT NULL
) STRICT;

CREATE TABLE e2ee_sync_pending (
    record_key TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL,
    hlc TEXT NOT NULL,
    envelope_json TEXT NOT NULL
) STRICT;

CREATE TABLE e2ee_sync_blob_cache (
    blob_id TEXT PRIMARY KEY NOT NULL,
    plain_sha256 TEXT NOT NULL,
    remote_present INTEGER NOT NULL CHECK (remote_present IN (0, 1))
) STRICT;
