-- Per-account manual overrides for special folder roles (Archive, Sent, Drafts, Junk, Trash).
ALTER TABLE folders ADD COLUMN detected_role TEXT
  CHECK (detected_role IS NULL OR detected_role IN ('inbox', 'sent', 'drafts', 'archive', 'junk', 'trash', 'other'));
UPDATE folders SET detected_role = role WHERE origin = 'remote';

CREATE TABLE account_folder_role_overrides (
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  mailbox_source_id TEXT NOT NULL,
  role TEXT NOT NULL CHECK (role IN ('sent', 'drafts', 'archive', 'junk', 'trash')),
  folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (account_id, mailbox_source_id, role),
  UNIQUE (account_id, mailbox_source_id, folder_id)
) STRICT;
