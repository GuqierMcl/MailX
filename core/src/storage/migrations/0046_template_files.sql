-- Regular attachments a template brought into a draft; switching templates
-- replaces exactly these. Inline images keep using the body's references.
ALTER TABLE draft_attachments
    ADD COLUMN from_template INTEGER NOT NULL DEFAULT 0 CHECK (from_template IN (0, 1));
