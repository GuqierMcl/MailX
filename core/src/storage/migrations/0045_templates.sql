CREATE TABLE templates (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    subject TEXT NOT NULL DEFAULT '',
    body_html TEXT NOT NULL,
    body_text TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- Inline images now; regular attachments later share the table (inline = 0,
-- content_id NULL).
CREATE TABLE template_files (
    template_id TEXT NOT NULL REFERENCES templates(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    file_name TEXT NOT NULL,
    media_type TEXT NOT NULL,
    size INTEGER NOT NULL CHECK (size >= 0),
    blob_hash TEXT NOT NULL,
    inline INTEGER NOT NULL CHECK (inline IN (0, 1)),
    content_id TEXT,
    created_at TEXT NOT NULL,
    PRIMARY KEY (template_id, id),
    CHECK ((inline = 1) = (content_id IS NOT NULL))
);

CREATE INDEX template_files_by_blob ON template_files (blob_hash);
CREATE UNIQUE INDEX template_files_content_id
    ON template_files (template_id, content_id) WHERE content_id IS NOT NULL;

-- Global default per kind; reply-all follows reply and has no row of its own.
CREATE TABLE template_defaults (
    kind TEXT PRIMARY KEY CHECK (kind IN ('new', 'reply', 'forward')),
    template_id TEXT NOT NULL REFERENCES templates(id) ON DELETE CASCADE
);

CREATE INDEX template_defaults_by_template ON template_defaults (template_id);

-- Only overrides are stored; a missing row follows the default.
CREATE TABLE account_templates (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('new', 'reply', 'replyAll', 'forward')),
    mode TEXT NOT NULL CHECK (mode IN ('none', 'specific')),
    template_id TEXT REFERENCES templates(id) ON DELETE CASCADE,
    PRIMARY KEY (account_id, kind),
    CHECK (
        (mode = 'none' AND template_id IS NULL) OR
        (mode = 'specific' AND template_id IS NOT NULL)
    )
);

CREATE INDEX account_templates_by_template ON account_templates (template_id);

-- The template last applied to a draft, and a fingerprint of the content the
-- app produced for it (created or template applied). While the draft still
-- matches it, the user has not written anything yet.
ALTER TABLE drafts ADD COLUMN template_id TEXT REFERENCES templates(id) ON DELETE SET NULL;
ALTER TABLE drafts ADD COLUMN untouched_fingerprint TEXT;
