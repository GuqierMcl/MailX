-- Optional preset recipients on email templates, and the lowercased addresses
-- the last applied template added into each recipient row of a draft.
ALTER TABLE templates ADD COLUMN to_addresses TEXT NOT NULL DEFAULT '[]';
ALTER TABLE templates ADD COLUMN cc_addresses TEXT NOT NULL DEFAULT '[]';
ALTER TABLE templates ADD COLUMN bcc_addresses TEXT NOT NULL DEFAULT '[]';

ALTER TABLE drafts ADD COLUMN template_recipients TEXT NOT NULL DEFAULT '{}';
