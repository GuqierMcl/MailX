-- Incoming mail automation rules, normalized tag links, idempotency ledger,
-- and per-message rule category override (O(1) DDL only; no messages scan).
ALTER TABLE messages
    ADD COLUMN rule_category TEXT
    CHECK (rule_category IS NULL OR rule_category IN ('personal', 'notifications', 'newsletters'));

CREATE TABLE mail_rules (
    id TEXT PRIMARY KEY NOT NULL CHECK (length(id) = 36),
    name TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 80),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    sort_order INTEGER NOT NULL,
    account_id TEXT REFERENCES accounts(id) ON DELETE CASCADE,
    match_mode TEXT NOT NULL CHECK (match_mode IN ('all', 'any')),
    conditions_json TEXT NOT NULL,
    skip_inbox INTEGER NOT NULL DEFAULT 0 CHECK (skip_inbox IN (0, 1)),
    move_to_folder_id TEXT REFERENCES folders(id) ON DELETE SET NULL,
    move_to_folder_remote_name TEXT,
    mark_read INTEGER NOT NULL DEFAULT 0 CHECK (mark_read IN (0, 1)),
    mark_starred INTEGER NOT NULL DEFAULT 0 CHECK (mark_starred IN (0, 1)),
    mute_notification INTEGER NOT NULL DEFAULT 0 CHECK (mute_notification IN (0, 1)),
    move_to_trash INTEGER NOT NULL DEFAULT 0 CHECK (move_to_trash IN (0, 1)),
    set_category TEXT CHECK (set_category IS NULL OR set_category IN ('personal', 'notifications', 'newsletters')),
    stop_processing INTEGER NOT NULL DEFAULT 0 CHECK (stop_processing IN (0, 1)),
    hit_count INTEGER NOT NULL DEFAULT 0 CHECK (hit_count >= 0),
    last_hit_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK (NOT (move_to_trash = 1 AND (move_to_folder_id IS NOT NULL OR move_to_folder_remote_name IS NOT NULL)))
) STRICT;

CREATE INDEX mail_rules_order ON mail_rules (sort_order ASC, created_at ASC, id ASC);

CREATE TABLE mail_rule_tags (
    rule_id TEXT NOT NULL REFERENCES mail_rules(id) ON DELETE CASCADE,
    tag_id TEXT NOT NULL REFERENCES mail_tags(id) ON DELETE CASCADE,
    PRIMARY KEY (rule_id, tag_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX mail_rule_tags_by_tag ON mail_rule_tags (tag_id, rule_id);

CREATE TABLE mail_rule_applied (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    archive_key TEXT NOT NULL,
    applied_at TEXT NOT NULL,
    PRIMARY KEY (account_id, mailbox_source_id, archive_key)
) STRICT, WITHOUT ROWID;
