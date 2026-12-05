-- Explicit scheduled send time chosen by the caller, distinct from the
-- short undo-send window in `not_before`.
ALTER TABLE outbox ADD COLUMN scheduled_at TEXT;
