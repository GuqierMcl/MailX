-- A message above the whole-message bound is still readable on IMAP through a
-- BODYSTRUCTURE partial plan. Clear the failure marker older builds left on
-- those messages so the reader fetches them again on demand. Only the failure
-- marker is reset: no message row, flag, label or local state is touched, and
-- EWS / Graph keep their permanent `tooLarge` marker because they can only
-- download the complete MIME.
UPDATE messages
SET body_state = 'missing', body_failure = NULL
WHERE body_state = 'failed'
  AND body_failure = 'tooLarge'
  AND account_id IN (
    SELECT id FROM accounts
    WHERE COALESCE(protocol_kind, mail_backend) = 'imapSmtp'
  );
