-- Sender rules now also recognise bill-related bulk subdomains (ebill.,
-- bill., statement., invoice., receipt., …). Re-run the one-time
-- sender-address pass over cached rows: this only resets the single-row
-- state, the migration itself never scans `messages`.
UPDATE category_backfill_state SET done = 0, cursor = '' WHERE id = 1;
