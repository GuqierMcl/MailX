ALTER TABLE message_bodies ADD COLUMN is_partial INTEGER NOT NULL DEFAULT 0 CHECK (is_partial IN (0, 1));
ALTER TABLE message_bodies ADD COLUMN upgraded_from_sha256 TEXT;
ALTER TABLE message_bodies ADD COLUMN upgraded_from_size INTEGER;
