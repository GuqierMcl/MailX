-- Local .eml / mbox imports (Phase 3, migration B).
-- One row records what a batch did so the user can undo it; messages carry
-- the batch that created them and keep their originals untouched elsewhere.
CREATE TABLE import_batches (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    finished_at TEXT,
    undone_at TEXT,
    total_count INTEGER NOT NULL DEFAULT 0 CHECK (total_count >= 0),
    imported_count INTEGER NOT NULL DEFAULT 0 CHECK (imported_count >= 0),
    duplicate_count INTEGER NOT NULL DEFAULT 0 CHECK (duplicate_count >= 0),
    failed_count INTEGER NOT NULL DEFAULT 0 CHECK (failed_count >= 0)
) STRICT;

ALTER TABLE messages ADD COLUMN import_batch_id TEXT
    REFERENCES import_batches(id) ON DELETE SET NULL;

CREATE INDEX messages_by_import_batch ON messages (import_batch_id)
    WHERE import_batch_id IS NOT NULL;
