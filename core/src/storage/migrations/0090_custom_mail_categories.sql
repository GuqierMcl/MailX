-- Custom mail categories, per-message manual category overrides, rule/auto
-- category assignment ledger, and relaxed category ID checks on small config
-- tables (`sender_rules`, `mail_rules`). Strictly O(1) — never touches `messages`.

CREATE TABLE mail_categories (
    id TEXT PRIMARY KEY NOT NULL CHECK (length(trim(id)) BETWEEN 1 AND 64),
    is_builtin INTEGER NOT NULL DEFAULT 0 CHECK (is_builtin IN (0, 1)),
    name TEXT NOT NULL CHECK (is_builtin = 1 OR length(trim(name)) BETWEEN 1 AND 48),
    icon TEXT NOT NULL CHECK (length(trim(icon)) BETWEEN 1 AND 32),
    color TEXT NOT NULL CHECK (
        length(color) = 7
        AND substr(color, 1, 1) = '#'
        AND NOT (substr(color, 2) GLOB '*[^0-9a-f]*')
    ),
    sort_order INTEGER NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (
        enabled IN (0, 1) AND (id <> 'personal' OR enabled = 1)
    ),
    fold_in_focused INTEGER NOT NULL DEFAULT 1 CHECK (
        fold_in_focused IN (0, 1) AND (id <> 'personal' OR fold_in_focused = 0)
    ),
    mute_notifications INTEGER NOT NULL DEFAULT 0 CHECK (
        mute_notifications IN (0, 1) AND (id <> 'personal' OR mute_notifications = 0)
    ),
    auto_rule_json TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
) STRICT;

CREATE INDEX mail_categories_order ON mail_categories (sort_order ASC, created_at ASC, id ASC);

INSERT INTO mail_categories (
    id, is_builtin, name, icon, color, sort_order,
    enabled, fold_in_focused, mute_notifications, auto_rule_json, created_at, updated_at
) VALUES
    ('personal',      1, '', 'user',         '#2563eb',  0, 1, 0, 0, NULL, '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z'),
    ('notifications', 1, '', 'notification', '#d97706', 10, 1, 1, 0, NULL, '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z'),
    ('newsletters',   1, '', 'news',         '#16a34a', 20, 1, 1, 0, NULL, '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z');

-- Per-message manual category overrides keyed like `message_tags` / `message_set_aside`
-- so overrides survive UIDVALIDITY resets and folder moves.
CREATE TABLE message_category_overrides (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    archive_key TEXT NOT NULL,
    category_id TEXT NOT NULL REFERENCES mail_categories(id) ON DELETE CASCADE,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (account_id, mailbox_source_id, archive_key)
) STRICT, WITHOUT ROWID;

CREATE INDEX message_category_overrides_by_cat
    ON message_category_overrides (category_id);

-- Rule-assigned (`source = 'rule'`) and lightweight category auto-rule (`source = 'auto'`)
-- assignments keyed like `message_category_overrides`.
CREATE TABLE message_assigned_categories (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    archive_key TEXT NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('rule', 'auto')),
    category_id TEXT NOT NULL REFERENCES mail_categories(id) ON DELETE CASCADE,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (account_id, mailbox_source_id, archive_key, source)
) STRICT, WITHOUT ROWID;

CREATE INDEX message_assigned_categories_by_cat
    ON message_assigned_categories (category_id, source);

-- Relax 3-value category CHECK on small config table `sender_rules`.
CREATE TABLE sender_rules_v2 (
    address TEXT PRIMARY KEY NOT NULL,
    is_priority INTEGER NOT NULL DEFAULT 0 CHECK (is_priority IN (0, 1)),
    is_blocked INTEGER NOT NULL DEFAULT 0 CHECK (is_blocked IN (0, 1)),
    updated_at TEXT NOT NULL,
    category_override TEXT CHECK (
        category_override IS NULL OR length(trim(category_override)) BETWEEN 1 AND 64
    ),
    show_in_main_list INTEGER NOT NULL DEFAULT 0 CHECK (show_in_main_list IN (0, 1)),
    CHECK (NOT (is_priority = 1 AND is_blocked = 1))
) STRICT;

INSERT INTO sender_rules_v2 (
    address, is_priority, is_blocked, updated_at, category_override, show_in_main_list
)
SELECT
    address, is_priority, is_blocked, updated_at, category_override, show_in_main_list
FROM sender_rules;

DROP TABLE sender_rules;
ALTER TABLE sender_rules_v2 RENAME TO sender_rules;

CREATE INDEX idx_sender_rules_priority ON sender_rules(address) WHERE is_priority = 1;
CREATE INDEX idx_sender_rules_blocked ON sender_rules(address) WHERE is_blocked = 1;
CREATE INDEX sender_rules_categories
    ON sender_rules (address)
    WHERE category_override IS NOT NULL OR show_in_main_list = 1;

-- Relax 3-value category CHECK on small config table `mail_rules` while preserving `mail_rule_tags`.
CREATE TABLE mail_rules_v2 (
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
    set_category TEXT CHECK (
        set_category IS NULL OR length(trim(set_category)) BETWEEN 1 AND 64
    ),
    stop_processing INTEGER NOT NULL DEFAULT 0 CHECK (stop_processing IN (0, 1)),
    hit_count INTEGER NOT NULL DEFAULT 0 CHECK (hit_count >= 0),
    last_hit_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK (NOT (move_to_trash = 1 AND (move_to_folder_id IS NOT NULL OR move_to_folder_remote_name IS NOT NULL)))
) STRICT;

INSERT INTO mail_rules_v2 (
    id, name, enabled, sort_order, account_id, match_mode, conditions_json,
    skip_inbox, move_to_folder_id, move_to_folder_remote_name,
    mark_read, mark_starred, mute_notification, move_to_trash,
    set_category, stop_processing, hit_count, last_hit_at, created_at, updated_at
)
SELECT
    id, name, enabled, sort_order, account_id, match_mode, conditions_json,
    skip_inbox, move_to_folder_id, move_to_folder_remote_name,
    mark_read, mark_starred, mute_notification, move_to_trash,
    set_category, stop_processing, hit_count, last_hit_at, created_at, updated_at
FROM mail_rules;

CREATE TABLE mail_rule_tags_v2 (
    rule_id TEXT NOT NULL REFERENCES mail_rules_v2(id) ON DELETE CASCADE,
    tag_id TEXT NOT NULL REFERENCES mail_tags(id) ON DELETE CASCADE,
    PRIMARY KEY (rule_id, tag_id)
) STRICT, WITHOUT ROWID;

INSERT INTO mail_rule_tags_v2 (rule_id, tag_id)
SELECT rule_id, tag_id FROM mail_rule_tags;

DROP TABLE mail_rule_tags;
DROP TABLE mail_rules;

ALTER TABLE mail_rules_v2 RENAME TO mail_rules;
ALTER TABLE mail_rule_tags_v2 RENAME TO mail_rule_tags;

CREATE INDEX mail_rules_order ON mail_rules (sort_order ASC, created_at ASC, id ASC);
CREATE INDEX mail_rule_tags_by_tag ON mail_rule_tags (tag_id, rule_id);
