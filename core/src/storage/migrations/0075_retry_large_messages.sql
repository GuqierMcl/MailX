-- The raw message ceiling used to be 100 MiB, so a message carrying a larger
-- attachment was stored as a header-only placeholder marked `tooLarge` and
-- never fetched again. The ceiling is now 1 GiB: drop the POP3 placeholders
-- and retry on-demand bodies so existing mail becomes readable without needing
-- a fresh account.

-- POP3 ledger rows that skipped a body only because of the old ceiling can be
-- forgotten; the next sync lists the message again as new. Header-only
-- placeholders point at those rows, so match them before deleting the rows.
-- Ledger-only rows have no message to inspect; a size above the old ceiling is
-- the only record that the skip was the size limit.
DELETE FROM pop3_uidl_state
WHERE state = 'body_skipped'
  AND (
    message_id IN (
      SELECT id FROM messages
      WHERE body_failure = 'tooLarge' AND body_retention = 'authoritative'
    )
    OR (
      message_id IS NULL
      AND size IS NOT NULL
      AND size > 104857600
    )
  );

-- Remove the header-only POP3 placeholder messages themselves so the retry
-- does not leave a duplicate next to the fetched copy.
DELETE FROM messages
WHERE body_failure = 'tooLarge'
  AND sync_link_state = 'linked'
  AND body_retention = 'authoritative'
  AND EXISTS (
    SELECT 1 FROM pop3_connections
    WHERE pop3_connections.account_id = messages.account_id
  );

-- On-demand (IMAP / EWS) bodies were marked permanently failed. Return them to
-- `missing` so opening the message downloads it again under the new ceiling.
UPDATE messages
SET body_state = 'missing', body_failure = NULL
WHERE body_state = 'failed'
  AND body_failure = 'tooLarge'
  AND sync_link_state = 'linked'
  AND body_retention <> 'authoritative';
