CREATE TABLE mailhub_directory (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    addresses_json TEXT NOT NULL
) STRICT;
