ALTER TABLE accounts ADD COLUMN offline_window TEXT
    CHECK (offline_window IS NULL OR offline_window IN ('off', 'days7', 'days30', 'days90', 'year1', 'all'));
