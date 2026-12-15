-- Microsoft Graph REST connections, per-folder message ID mappings, and delta cursors.
CREATE TABLE graph_connections (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
  base_url TEXT NOT NULL,
  auth_profile_id TEXT NOT NULL,
  FOREIGN KEY (account_id, auth_profile_id) REFERENCES auth_profiles(account_id, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE graph_items (
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  mailbox_source_id TEXT NOT NULL,
  folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
  item_id TEXT NOT NULL,
  change_key TEXT,
  uid INTEGER NOT NULL CHECK (uid > 0 AND uid <= 4294967295),
  PRIMARY KEY (folder_id, item_id),
  UNIQUE (folder_id, uid)
) STRICT;

CREATE INDEX idx_graph_items_account_folder_uid
  ON graph_items(account_id, mailbox_source_id, folder_id, uid);

CREATE TABLE graph_folder_cursors (
  folder_id TEXT PRIMARY KEY REFERENCES folders(id) ON DELETE CASCADE,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  mailbox_source_id TEXT NOT NULL,
  delta_link TEXT,
  next_link TEXT,
  backfill_cutoff TEXT,
  updated_at TEXT NOT NULL
) STRICT;
