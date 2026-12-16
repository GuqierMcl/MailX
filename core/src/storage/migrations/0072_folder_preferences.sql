-- Per-folder local sidebar preferences: pinning, optional alias, hiding, background-sync pause, and sibling sort order.
CREATE TABLE folder_preferences (
  folder_id TEXT PRIMARY KEY REFERENCES folders(id) ON DELETE CASCADE,
  pinned_position INTEGER CHECK (pinned_position IS NULL OR pinned_position >= 0),
  pinned_alias TEXT CHECK (pinned_alias IS NULL OR (length(trim(pinned_alias)) > 0 AND length(pinned_alias) <= 120)),
  hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1)),
  sync_paused INTEGER NOT NULL DEFAULT 0 CHECK (sync_paused IN (0, 1)),
  sort_order INTEGER CHECK (sort_order IS NULL OR sort_order >= 0),
  updated_at TEXT NOT NULL
) STRICT;

CREATE INDEX idx_folder_preferences_pinned
  ON folder_preferences (pinned_position)
  WHERE pinned_position IS NOT NULL;
