ALTER TABLE contact_aggregations
    ADD COLUMN group_by_subject INTEGER NOT NULL DEFAULT 0 CHECK (group_by_subject IN (0, 1));
