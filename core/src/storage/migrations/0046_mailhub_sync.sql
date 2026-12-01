CREATE TABLE mailhub_sync_state (
    folder_id TEXT PRIMARY KEY REFERENCES folders(id) ON DELETE CASCADE,
    instance_id TEXT NOT NULL,
    mail_epoch TEXT NOT NULL,
    history_cursor TEXT,
    delta_cursor TEXT NOT NULL,
    next_uid INTEGER NOT NULL CHECK (next_uid BETWEEN 1 AND 4294967296)
) STRICT;

CREATE TABLE mailhub_messages (
    folder_id TEXT NOT NULL REFERENCES mailhub_sync_state(folder_id) ON DELETE CASCADE,
    remote_id TEXT NOT NULL,
    local_uid INTEGER NOT NULL,
    received_address TEXT NOT NULL,
    project_id TEXT,
    project_name TEXT,
    PRIMARY KEY (folder_id, remote_id),
    UNIQUE (folder_id, local_uid)
) STRICT;
