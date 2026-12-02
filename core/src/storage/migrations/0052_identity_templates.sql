-- Only overrides are stored; a missing row (or kind) follows the account's
-- template. Deleting a template drops its overrides, which then follow the
-- account again.
CREATE TABLE identity_templates (
    identity_id TEXT NOT NULL REFERENCES sender_identities(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('new', 'reply', 'replyAll', 'forward')),
    mode TEXT NOT NULL CHECK (mode IN ('none', 'specific')),
    template_id TEXT REFERENCES templates(id) ON DELETE CASCADE,
    PRIMARY KEY (identity_id, kind),
    CHECK (
        (mode = 'none' AND template_id IS NULL) OR
        (mode = 'specific' AND template_id IS NOT NULL)
    )
);

CREATE INDEX identity_templates_by_template ON identity_templates (template_id);
