ALTER TABLE outbox ADD COLUMN copy_remote_name TEXT;
ALTER TABLE outbox ADD COLUMN copy_target_uid_validity INTEGER CHECK (copy_target_uid_validity > 0);

-- v50 did not retain the generation at enqueue time. Use any confirmed
-- APPENDUID, then the earliest available observation of the chosen folder.
UPDATE outbox SET (copy_remote_name, copy_target_uid_validity) = (
    SELECT f.remote_name, COALESCE(outbox.copy_uid_validity, NULLIF(f.uid_validity, 0), NULLIF(c.uid_validity, 0))
    FROM folders f LEFT JOIN folder_sync_cursors c ON c.folder_id = f.id
    WHERE f.id = outbox.copy_folder_id AND f.account_id = outbox.account_id
      AND f.mailbox_source_id = outbox.copy_source_id
) WHERE copy_folder_id IS NOT NULL AND copy_status <> 'notNeeded';
