-- Preserve a selection after its folder disappears. Clearing it would change
-- an explicit choice into permission to use the account's default folder.
ALTER TABLE accounts ADD COLUMN sent_folder TEXT;
ALTER TABLE sender_identities ADD COLUMN sent_folder TEXT;

ALTER TABLE outbox ADD COLUMN copy_folder_id TEXT;
ALTER TABLE outbox ADD COLUMN copy_source_id TEXT;
ALTER TABLE outbox ADD COLUMN copy_status TEXT NOT NULL DEFAULT 'notNeeded'
    CHECK (copy_status IN ('notNeeded', 'pending', 'written', 'failed'));
ALTER TABLE outbox ADD COLUMN copy_error TEXT;
ALTER TABLE outbox ADD COLUMN copy_attempts INTEGER NOT NULL DEFAULT 0 CHECK (copy_attempts >= 0);
ALTER TABLE outbox ADD COLUMN copy_next_attempt_at TEXT;
ALTER TABLE outbox ADD COLUMN copy_uid_validity INTEGER;
ALTER TABLE outbox ADD COLUMN copy_uid INTEGER;
CREATE INDEX outbox_pending_copies ON outbox(account_id, copy_next_attempt_at)
    WHERE state = 'accepted' AND copy_status = 'pending';
