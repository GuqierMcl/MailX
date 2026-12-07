-- The one-time "mark the mail that was already on the server read" option and
-- the record that this account's first full sync has finished.
--
-- `mark_history_read_on_first_sync` is the user's setting and is rewritten
-- with the connection like any other policy. The completion stamp is not a
-- setting: it belongs to the account's sync history, survives every settings
-- save, and is what keeps the option one-time. A NULL stamp means the first
-- complete round has not happened yet; an empty mailbox that finished a round
-- still gets the stamp, so mail arriving afterwards never inherits the option.
ALTER TABLE pop3_connections
    ADD COLUMN mark_history_read_on_first_sync INTEGER NOT NULL DEFAULT 0
        CHECK (mark_history_read_on_first_sync IN (0, 1));

ALTER TABLE pop3_connections
    ADD COLUMN initial_sync_completed_at TEXT;

-- Accounts that already have a ledger have already completed a round on this
-- server. Stamping them keeps the new option from marking their whole mailbox
-- read retroactively; the stamp is their last recorded sighting of any
-- message, which is the closest the ledger comes to "when it last synced".
UPDATE pop3_connections
SET initial_sync_completed_at = COALESCE(
    (SELECT MAX(s.last_seen_at) FROM pop3_uidl_state s
     WHERE s.account_id = pop3_connections.account_id),
    strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
WHERE EXISTS (
    SELECT 1 FROM pop3_uidl_state s
    WHERE s.account_id = pop3_connections.account_id
);
