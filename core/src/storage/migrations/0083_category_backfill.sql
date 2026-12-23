-- Mail sent from a bulk sending subdomain (message.example.com,
-- notify.example.com, news.example.com, …) now classifies as notifications or
-- newsletters. Cached rows are re-derived in short background batches; this
-- single-row state tracks that one-time pass without a blocking messages scan.
CREATE TABLE category_backfill_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    done INTEGER NOT NULL DEFAULT 0 CHECK (done IN (0, 1)),
    cursor TEXT NOT NULL DEFAULT ''
) STRICT;
INSERT INTO category_backfill_state (id) VALUES (1);
