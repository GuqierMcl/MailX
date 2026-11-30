-- IMAP and SMTP may be unencrypted ('none') by explicit choice, and may trust
-- one server certificate by its SHA-256 fingerprint. SQLite cannot change a
-- CHECK constraint in place, so the table is rebuilt with every row kept.
CREATE TABLE mail_connections_next (
    account_id TEXT NOT NULL REFERENCES accounts(id),
    protocol TEXT NOT NULL CHECK (protocol IN ('imap', 'smtp')),
    host TEXT NOT NULL,
    port INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
    tls TEXT NOT NULL CHECK (tls IN ('implicit', 'startTls', 'none')),
    username TEXT NOT NULL,
    auth_profile_id TEXT NOT NULL,
    trusted_certificate TEXT CHECK (
        trusted_certificate IS NULL OR (
            tls <> 'none'
            AND length(trusted_certificate) = 64
            AND trusted_certificate NOT GLOB '*[^0-9a-f]*'
        )
    ),
    PRIMARY KEY(account_id, protocol),
    FOREIGN KEY(account_id, auth_profile_id) REFERENCES auth_profiles(account_id, id)
        DEFERRABLE INITIALLY DEFERRED
) STRICT;

INSERT INTO mail_connections_next (account_id, protocol, host, port, tls, username, auth_profile_id)
SELECT account_id, protocol, host, port, tls, username, auth_profile_id FROM mail_connections;

DROP TABLE mail_connections;
ALTER TABLE mail_connections_next RENAME TO mail_connections;
