CREATE TABLE contact_aggregations_new (
    address TEXT NOT NULL,
    sender_name_key TEXT NOT NULL DEFAULT '',
    sender_name TEXT,
    custom_name TEXT,
    created_at TEXT NOT NULL,
    PRIMARY KEY (address, sender_name_key),
    CHECK (
        (sender_name_key = '' AND sender_name IS NULL)
        OR (sender_name_key <> '' AND sender_name IS NOT NULL AND length(sender_name) > 0)
    ),
    CHECK (custom_name IS NULL OR length(custom_name) > 0)
) STRICT;

INSERT INTO contact_aggregations_new (address, sender_name_key, sender_name, custom_name, created_at)
SELECT address, '', NULL, NULL, created_at FROM contact_aggregations;

DROP TABLE contact_aggregations;
ALTER TABLE contact_aggregations_new RENAME TO contact_aggregations;

CREATE INDEX messages_by_sender_scope ON messages (
    lower(from_address),
    lower(trim(COALESCE(from_name, ''), ' ' || char(9, 10, 13))),
    received_at DESC,
    id DESC
);
