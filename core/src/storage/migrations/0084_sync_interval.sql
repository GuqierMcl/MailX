ALTER TABLE accounts ADD COLUMN sync_interval TEXT
    CHECK (sync_interval IS NULL OR sync_interval IN ('seconds30', 'minute1', 'minutes3', 'minutes5', 'minutes15', 'manual'));
