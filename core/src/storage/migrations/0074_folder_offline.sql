-- Per-folder offline body download preference (local only, never E2EE synced)
-- and a permanent-skip marker for partial bodies that cannot be upgraded to the
-- complete RFC 5322 payload without discarding the readable partial cache.
ALTER TABLE folder_preferences ADD COLUMN keep_offline INTEGER NOT NULL DEFAULT 0
  CHECK (keep_offline IN (0, 1));

ALTER TABLE messages ADD COLUMN offline_failure TEXT
  CHECK (offline_failure IS NULL OR offline_failure IN ('tooLarge', 'corrupt', 'stale'));
