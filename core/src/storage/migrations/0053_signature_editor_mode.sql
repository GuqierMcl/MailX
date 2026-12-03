-- Signatures remember which editor produced their HTML: the visual editor's
-- restricted rich text, or the HTML source editor whose content keeps tables
-- and inline styles. Existing signatures are visual, so they keep being
-- normalized by the composer whitelist.
ALTER TABLE signatures
    ADD COLUMN editor_mode TEXT NOT NULL DEFAULT 'visual'
        CHECK (editor_mode IN ('visual', 'source'));
