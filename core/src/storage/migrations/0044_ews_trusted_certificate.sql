-- A self-hosted Exchange endpoint may trust one server certificate by its
-- SHA-256 fingerprint, over HTTPS only. Existing rows keep NULL.
ALTER TABLE ews_connections ADD COLUMN trusted_certificate TEXT CHECK (
    trusted_certificate IS NULL OR (
        url LIKE 'https://%'
        AND length(trusted_certificate) = 64
        AND trusted_certificate NOT GLOB '*[^0-9a-f]*'
    )
);
