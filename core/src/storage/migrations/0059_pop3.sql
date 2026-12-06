-- POP3 accounts: their receive endpoint, server-delete policy and the UIDL
-- ledger that makes repeated fetches and two-phase DELE safe.
--
-- `pop3_connections` is a side table: `accounts.mail_backend` keeps its
-- historical CHECK, and the resolved backend comes from
-- `COALESCE(protocol_kind, mail_backend)` in Rust. SMTP, when configured,
-- still uses `mail_connections(protocol = 'smtp')`.
--
-- The user chooses what happens to the server's copy, including on a server
-- that cannot report stable UIDLs. That is a deliberate decision: the account
-- belongs to them, and the settings screen warns about the consequences of
-- deleting where identity relies on a fingerprint (possible duplicate fetches,
-- and a delete aimed at the wrong message). The table therefore only enforces
-- what is a fact rather than a choice: a days policy carries its days, and no
-- other policy does. `supports_uidl` records the probe and never rewrites the
-- policy.
CREATE TABLE pop3_connections (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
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
    supports_uidl INTEGER CHECK (supports_uidl IS NULL OR supports_uidl IN (0, 1)),
    supports_top INTEGER CHECK (supports_top IS NULL OR supports_top IN (0, 1)),
    leave_on_server_policy TEXT NOT NULL DEFAULT 'keepForever'
        CHECK (leave_on_server_policy IN ('keepForever', 'deleteAfterFetch', 'deleteAfterDays')),
    leave_on_server_days INTEGER CHECK (
        (leave_on_server_policy = 'deleteAfterDays'
            AND leave_on_server_days IS NOT NULL
            AND leave_on_server_days BETWEEN 1 AND 3650)
        OR (leave_on_server_policy <> 'deleteAfterDays' AND leave_on_server_days IS NULL)
    ),
    delete_on_server_when_deleted_locally INTEGER NOT NULL DEFAULT 0
        CHECK (delete_on_server_when_deleted_locally IN (0, 1)),
    FOREIGN KEY(account_id, auth_profile_id) REFERENCES auth_profiles(account_id, id)
        DEFERRABLE INITIALLY DEFERRED
) STRICT;

-- One row per server message identity, not per local message: a message the
-- user moved into a local folder keeps its UIDL record so `keepForever` never
-- fetches it back into Inbox. `message_id` may become NULL when the local row
-- is finally deleted.
CREATE TABLE pop3_uidl_state (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    uidl TEXT NOT NULL,
    uidl_kind TEXT NOT NULL CHECK (uidl_kind IN ('uidl', 'fingerprint')),
    size INTEGER,
    message_id_header TEXT,
    message_id TEXT REFERENCES messages(id) ON DELETE SET NULL,
    state TEXT NOT NULL CHECK (state IN (
        'seen', 'fetched', 'body_skipped',
        'delete_pending', 'delete_issued', 'deleted', 'gone'
    )),
    first_seen_at TEXT NOT NULL,
    last_seen_at TEXT NOT NULL,
    fetched_at TEXT,
    deleted_locally_at TEXT,
    server_delete_after TEXT,
    delete_issued_at TEXT,
    server_deleted_at TEXT,
    last_error TEXT,
    UNIQUE (account_id, mailbox_source_id, uidl)
) STRICT;

CREATE INDEX pop3_uidl_pending_delete
    ON pop3_uidl_state (account_id, mailbox_source_id, server_delete_after)
    WHERE state IN ('fetched', 'delete_pending') AND server_delete_after IS NOT NULL;

CREATE INDEX pop3_uidl_by_message
    ON pop3_uidl_state (message_id)
    WHERE message_id IS NOT NULL;
