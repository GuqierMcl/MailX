CREATE UNIQUE INDEX sender_identities_account_id_id ON sender_identities(account_id, id);

CREATE TABLE identity_smtp (
    identity_id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    host TEXT NOT NULL,
    port INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
    tls TEXT NOT NULL CHECK (tls IN ('implicit', 'startTls', 'none')),
    username TEXT NOT NULL,
    trusted_certificate TEXT CHECK (trusted_certificate IS NULL OR
        (tls <> 'none' AND length(trusted_certificate) = 64 AND trusted_certificate NOT GLOB '*[^0-9a-f]*')),
    auth_profile_id TEXT NOT NULL UNIQUE,
    FOREIGN KEY (account_id, identity_id) REFERENCES sender_identities(account_id, id) ON DELETE CASCADE,
    FOREIGN KEY (account_id, auth_profile_id) REFERENCES auth_profiles(account_id, id)
        DEFERRABLE INITIALLY DEFERRED
) STRICT;

-- A live account can also retire credentials when an alias is removed.
CREATE TABLE secret_gc_next (
    secret_ref TEXT NOT NULL,
    account_id TEXT NOT NULL,
    PRIMARY KEY (account_id, secret_ref)
) STRICT;
INSERT INTO secret_gc_next SELECT secret_ref, account_id FROM secret_gc;
DROP TABLE secret_gc;
ALTER TABLE secret_gc_next RENAME TO secret_gc;
