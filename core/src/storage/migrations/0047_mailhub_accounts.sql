-- Presence in this table selects MailHub instead of the legacy mail_backend.
CREATE TABLE mailhub_connections (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    origin TEXT NOT NULL,
    instance_id TEXT NOT NULL,
    mail_epoch TEXT NOT NULL,
    name TEXT NOT NULL,
    auth_profile_id TEXT NOT NULL,
    UNIQUE (origin, instance_id),
    FOREIGN KEY (account_id, auth_profile_id) REFERENCES auth_profiles(account_id, id) ON DELETE CASCADE
);
