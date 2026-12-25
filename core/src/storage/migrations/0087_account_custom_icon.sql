-- Optional per-account custom icon (preset vector icon, emoji, or normalized BlobStore image).
ALTER TABLE accounts ADD COLUMN custom_icon TEXT;
ALTER TABLE accounts ADD COLUMN icon_blob_hash TEXT;
ALTER TABLE accounts ADD COLUMN icon_blob_mime TEXT;
ALTER TABLE accounts ADD COLUMN icon_blob_size INTEGER;
