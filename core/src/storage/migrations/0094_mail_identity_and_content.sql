-- Rank only outstanding writes. A later claim or a move cannot give an
-- old selection priority over a user's first change after the upgrade.
ALTER TABLE flag_changes ADD COLUMN operation_version INTEGER NOT NULL DEFAULT 0;
WITH ranked AS MATERIALIZED (
    -- Older clients also refreshed updated_at on failed delivery. Only a
    -- fresh intent resets attempts. For retried rows the creation time is
    -- the surviving lower bound, never treat a retry as a later user edit.
    SELECT rowid AS queue_row, row_number() OVER (
        ORDER BY CASE WHEN attempts = 0 THEN updated_at ELSE created_at END, message_id, flag
    ) AS version
    FROM flag_changes WHERE state='pending'
)
UPDATE flag_changes SET operation_version = ranked.version
FROM ranked WHERE flag_changes.rowid = ranked.queue_row;

CREATE TABLE flag_operation_clock (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version INTEGER NOT NULL
) STRICT;
INSERT INTO flag_operation_clock SELECT 1, count(*) FROM flag_changes WHERE state='pending';

-- SQLite runs quick_check for every column added to a STRICT table, even
-- with constant defaults. Unchanged positions have no row and version zero.
CREATE TABLE message_versions (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    position_version INTEGER NOT NULL DEFAULT 0,
    content_version INTEGER NOT NULL DEFAULT 0
) STRICT, WITHOUT ROWID;

-- A round trip through another binding can end at the very same UID. Keep the
-- epoch on the surviving local row, including for POP3 / local moves.
CREATE TRIGGER message_position_changed
AFTER UPDATE OF folder_id, uid_validity, uid, mailbox_source_id, sync_link_state ON messages
WHEN NEW.folder_id <> OLD.folder_id OR NEW.uid_validity <> OLD.uid_validity
  OR NEW.uid <> OLD.uid OR NEW.mailbox_source_id <> OLD.mailbox_source_id
  OR NEW.sync_link_state <> OLD.sync_link_state
BEGIN
    INSERT INTO message_versions(message_id,position_version) VALUES(NEW.id,1)
    ON CONFLICT(message_id) DO UPDATE SET position_version=position_version+1;
END;

-- Start from the surviving queue only. A legacy claim says nothing about
-- whether a command reached the server. Never infer a receipt from started.
ALTER TABLE message_moves ADD COLUMN method TEXT;
ALTER TABLE message_moves ADD COLUMN step TEXT NOT NULL DEFAULT 'unsent';
ALTER TABLE message_moves ADD COLUMN attempt_id TEXT;
ALTER TABLE message_moves ADD COLUMN position_version INTEGER NOT NULL DEFAULT 0;
ALTER TABLE message_moves ADD COLUMN receipt_uid INTEGER;
ALTER TABLE message_moves ADD COLUMN receipt_remote_id TEXT;
ALTER TABLE message_moves ADD COLUMN receipt_change_key TEXT;
UPDATE message_moves SET step = CASE WHEN started = 1 THEN 'unknown' ELSE 'unsent' END;
CREATE INDEX message_moves_source ON message_moves(folder_id);
CREATE INDEX message_moves_due_order ON message_moves(account_id, due_at, folder_id, uid);
DROP INDEX message_moves_account_due;

CREATE TABLE message_move_batches (
    batch_id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    total INTEGER NOT NULL CHECK (total > 0),
    executing INTEGER NOT NULL CHECK (executing >= 0),
    pending INTEGER NOT NULL DEFAULT 0 CHECK (pending >= 0),
    unresolved INTEGER NOT NULL DEFAULT 0 CHECK (unresolved >= 0),
    confirmed INTEGER NOT NULL DEFAULT 0 CHECK (confirmed >= 0),
    returned INTEGER NOT NULL DEFAULT 0 CHECK (returned >= 0),
    cancelled INTEGER NOT NULL DEFAULT 0 CHECK (cancelled >= 0),
    unconfirmed INTEGER NOT NULL DEFAULT 0 CHECK (unconfirmed >= 0),
    result_version INTEGER NOT NULL DEFAULT 1,
    updated_at TEXT NOT NULL,
    notice_claimed INTEGER NOT NULL DEFAULT 0 CHECK (notice_claimed IN (0, 1)),
    CHECK (total = executing + pending + unresolved + confirmed + returned + cancelled + unconfirmed)
) STRICT;
CREATE INDEX move_batches_account ON message_move_batches(account_id, mailbox_source_id, updated_at DESC, batch_id DESC);
INSERT INTO message_move_batches(batch_id, account_id, mailbox_source_id, total, executing, updated_at)
SELECT batch_id, account_id, mailbox_source_id, count(*), count(*), max(created_at)
FROM message_moves GROUP BY batch_id;

-- These coordinates are history. Neither folder is a parent of the evidence.
CREATE TABLE message_move_resolutions (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    batch_id TEXT NOT NULL REFERENCES message_move_batches(batch_id) ON DELETE CASCADE,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    folder_id TEXT NOT NULL,
    uid_validity INTEGER NOT NULL,
    uid INTEGER NOT NULL,
    target_folder_id TEXT NOT NULL,
    target_uid_validity INTEGER,
    target_uid_next INTEGER,
    method TEXT,
    step TEXT NOT NULL,
    attempt_id TEXT,
    position_version INTEGER NOT NULL,
    receipt_uid INTEGER,
    receipt_remote_id TEXT,
    receipt_change_key TEXT,
    state TEXT NOT NULL CHECK (state IN ('pending', 'unresolved')),
    reason TEXT NOT NULL,
    checks INTEGER NOT NULL DEFAULT 0,
    evidence_version INTEGER NOT NULL DEFAULT 1,
    checked_version INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    source_seen INTEGER NOT NULL DEFAULT 0,
    target_seen INTEGER NOT NULL DEFAULT 0,
    cursor_seen INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX move_resolutions_batch ON message_move_resolutions(batch_id, message_id);
CREATE INDEX move_resolutions_account ON message_move_resolutions(account_id, mailbox_source_id, state, message_id);
CREATE INDEX move_resolutions_target ON message_move_resolutions(target_folder_id, state, message_id);
CREATE INDEX move_resolutions_source ON message_move_resolutions(folder_id, uid_validity, uid);
ALTER TABLE folders ADD COLUMN move_retention INTEGER NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX move_retention_per_source ON folders(account_id, mailbox_source_id) WHERE move_retention = 1;

-- The last statement removing a row owns its transition. Unclassified
-- removals (including old cleanup paths) never count as a successful move.
CREATE TRIGGER move_execution_finished AFTER DELETE ON message_moves
BEGIN
    UPDATE message_move_batches SET
        executing = executing - 1,
        confirmed = confirmed + (OLD.step = 'confirmed'),
        returned = returned + (OLD.step = 'returned'),
        cancelled = cancelled + (OLD.step = 'cancelled'),
        pending = pending + (OLD.step = 'pending'),
        unresolved = unresolved + (OLD.step = 'unresolved'),
        unconfirmed = unconfirmed + (OLD.step NOT IN ('confirmed', 'returned', 'cancelled', 'pending', 'unresolved')),
        result_version = result_version + 1,
        updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    WHERE batch_id = OLD.batch_id AND account_id = OLD.account_id AND mailbox_source_id = OLD.mailbox_source_id;
END;

-- The non-null primary key of the resolution is the only isolation marker.
-- Ordinary reads probe that index directly, including after a restart.
CREATE TRIGGER move_recovery_taken AFTER INSERT ON message_move_resolutions
BEGIN
    SELECT RAISE(ABORT, 'stale move handoff') WHERE NOT EXISTS (
        SELECT 1 FROM message_moves v JOIN message_move_batches b ON b.batch_id = v.batch_id
        WHERE v.message_id = NEW.message_id AND v.batch_id = NEW.batch_id
          AND v.account_id = NEW.account_id AND v.mailbox_source_id = NEW.mailbox_source_id
          AND b.account_id = v.account_id AND b.mailbox_source_id = v.mailbox_source_id
          AND v.attempt_id IS NEW.attempt_id AND v.step = NEW.step AND v.position_version = NEW.position_version
          AND v.folder_id = NEW.folder_id AND v.uid_validity = NEW.uid_validity AND v.uid = NEW.uid
          AND v.target_folder_id = NEW.target_folder_id
    );
    UPDATE messages SET sync_link_state = 'detached' WHERE id = NEW.message_id;
    UPDATE message_moves SET step = NEW.state WHERE message_id = NEW.message_id AND batch_id = NEW.batch_id;
    DELETE FROM message_moves WHERE message_id = NEW.message_id AND batch_id = NEW.batch_id;
END;
CREATE TRIGGER move_recovery_exclusive BEFORE INSERT ON message_moves
WHEN EXISTS (SELECT 1 FROM message_move_resolutions WHERE message_id = NEW.message_id)
BEGIN
    SELECT RAISE(ABORT, 'move under verification');
END;

-- A lost reply may be retried after the batch, original or copy has gone.
-- Only source account removal/switch invalidates the request namespace.
CREATE TABLE move_recovery_copies (
    request_id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    batch_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    target_folder_id TEXT NOT NULL,
    copy_id TEXT NOT NULL
) STRICT;
CREATE INDEX move_copies_source ON move_recovery_copies(account_id, mailbox_source_id);

CREATE INDEX move_checks_due ON message_move_resolutions(account_id,mailbox_source_id,message_id)
    WHERE state='pending' OR checked_version<evidence_version;
CREATE INDEX move_checks_location ON message_move_resolutions(target_folder_id,target_uid_validity,receipt_uid);
CREATE INDEX move_checks_remote ON message_move_resolutions(target_folder_id,receipt_remote_id);
CREATE INDEX move_batch_expiry ON message_move_batches(account_id,mailbox_source_id,updated_at DESC,batch_id DESC)
    WHERE executing=0 AND pending=0 AND unresolved=0 AND (returned+unconfirmed=0 OR notice_claimed=1);

-- Merge the two active queues in message order without sorting.
CREATE INDEX move_executions_page ON message_moves(batch_id, message_id);
DROP INDEX message_moves_batch;

-- One optional observation per existing position. Do not rebuild messages.
CREATE TABLE message_provider_identities (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL,
    mailbox_source_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('gmail_message_id', 'imap_emailid')),
    value TEXT NOT NULL CHECK (length(value) BETWEEN 1 AND 255),
    conflicted INTEGER NOT NULL DEFAULT 0 CHECK (conflicted IN (0, 1))
) STRICT;
CREATE INDEX provider_identity_members ON message_provider_identities
    (account_id, mailbox_source_id, kind, value, message_id);

-- Unverified bytes retain their file reference. A new observation replaces
-- the pending marker, invalidating even requests started during revalidation.
CREATE TABLE message_content_pending (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    rebound INTEGER NOT NULL CHECK (rebound IN (0,1))
) STRICT, WITHOUT ROWID;

CREATE TRIGGER message_content_invalidated AFTER INSERT ON message_content_pending
BEGIN
    INSERT INTO message_versions(message_id,position_version,content_version)
    VALUES(NEW.message_id, NEW.rebound, 1)
    ON CONFLICT(message_id) DO UPDATE SET position_version=position_version+excluded.position_version,
        content_version=content_version+1;
    UPDATE messages SET body_state='missing', body_failure=NULL, preview='',
        preview_state='missing', list_unsubscribe=NULL WHERE id=NEW.message_id;
    DELETE FROM body_inflight WHERE message_id=NEW.message_id;
    DELETE FROM message_parts WHERE message_id=NEW.message_id;
    DELETE FROM search_fts WHERE rowid IN (SELECT rowid FROM search_docs WHERE email_id=NEW.message_id);
    DELETE FROM search_docs WHERE email_id=NEW.message_id;
END;
CREATE TRIGGER graph_item_changed AFTER UPDATE OF item_id,change_key,uid,folder_id ON graph_items
WHEN OLD.item_id<>NEW.item_id OR OLD.uid<>NEW.uid OR OLD.folder_id<>NEW.folder_id
    OR (OLD.change_key IS NOT NEW.change_key
        AND EXISTS (SELECT 1 FROM folders f WHERE f.id=OLD.folder_id AND f.role='drafts'))
BEGIN
    INSERT OR REPLACE INTO message_content_pending(message_id,rebound)
    SELECT id,(OLD.item_id<>NEW.item_id OR OLD.uid<>NEW.uid OR OLD.folder_id<>NEW.folder_id) FROM messages
    WHERE folder_id=OLD.folder_id AND uid_validity=1 AND uid=OLD.uid
        AND account_id=OLD.account_id AND mailbox_source_id=OLD.mailbox_source_id
        AND sync_link_state='linked' AND body_retention<>'authoritative';
END;

CREATE TRIGGER graph_item_removed AFTER DELETE ON graph_items
BEGIN
    INSERT OR REPLACE INTO message_content_pending(message_id,rebound)
    SELECT id,1 FROM messages
    WHERE folder_id=OLD.folder_id AND uid_validity=1 AND uid=OLD.uid
        AND account_id=OLD.account_id AND mailbox_source_id=OLD.mailbox_source_id
        AND sync_link_state='linked' AND body_retention<>'authoritative';
END;

CREATE TRIGGER ews_item_changed AFTER UPDATE OF item_id,change_key,uid,folder_id ON ews_items
WHEN OLD.item_id<>NEW.item_id OR OLD.uid<>NEW.uid OR OLD.folder_id<>NEW.folder_id
    OR (OLD.change_key IS NOT NEW.change_key
        AND EXISTS (SELECT 1 FROM folders f WHERE f.id=OLD.folder_id AND f.role='drafts'))
BEGIN
    INSERT OR REPLACE INTO message_content_pending(message_id,rebound)
    SELECT id,(OLD.item_id<>NEW.item_id OR OLD.uid<>NEW.uid OR OLD.folder_id<>NEW.folder_id) FROM messages
    WHERE folder_id=OLD.folder_id AND uid_validity=1 AND uid=OLD.uid
        AND account_id=OLD.account_id AND mailbox_source_id=OLD.mailbox_source_id
        AND sync_link_state='linked' AND body_retention<>'authoritative';
END;

CREATE TRIGGER ews_item_removed AFTER DELETE ON ews_items
BEGIN
    INSERT OR REPLACE INTO message_content_pending(message_id,rebound)
    SELECT id,1 FROM messages
    WHERE folder_id=OLD.folder_id AND uid_validity=1 AND uid=OLD.uid
        AND account_id=OLD.account_id AND mailbox_source_id=OLD.mailbox_source_id
        AND sync_link_state='linked' AND body_retention<>'authoritative';
END;

-- Only the Gmail endpoint collector can produce an object number. Re-check
-- the binding on every use, including while offline and during move recovery.
CREATE VIEW live_object_positions AS
SELECT p.account_id,p.mailbox_source_id,p.kind,p.value,p.message_id,m.folder_id
FROM message_provider_identities p
CROSS JOIN messages m ON m.id=p.message_id AND m.account_id=p.account_id AND m.mailbox_source_id=p.mailbox_source_id
JOIN accounts a ON a.id=p.account_id AND a.mailbox_source_id=p.mailbox_source_id
JOIN folders f ON f.id=m.folder_id AND f.account_id=p.account_id AND f.mailbox_source_id=p.mailbox_source_id
JOIN folder_sync_cursors c ON c.folder_id=m.folder_id AND c.uid_validity=m.uid_validity
WHERE p.kind='gmail_message_id' AND p.conflicted=0 AND m.uid_validity>0
  AND f.origin='remote' AND f.selectable=1 AND m.sync_link_state='linked'
  AND m.remote_state='present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
  AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id=m.id);

-- Even two different UIDs in a single folder make the whole object ambiguous.
CREATE VIEW message_object_members AS
SELECT p.* FROM live_object_positions p WHERE NOT EXISTS (
    SELECT 1 FROM live_object_positions x
    WHERE x.account_id=p.account_id AND x.mailbox_source_id=p.mailbox_source_id
      AND x.kind=p.kind AND x.value=p.value
      AND EXISTS (SELECT 1 FROM live_object_positions y
                  WHERE y.account_id=x.account_id AND y.mailbox_source_id=x.mailbox_source_id
                    AND y.kind=x.kind AND y.value=x.value AND y.folder_id=x.folder_id
                    AND y.message_id<>x.message_id)
);

CREATE VIEW message_object_links AS
SELECT p.message_id, s.message_id AS sibling_id, s.folder_id AS sibling_folder_id
-- Check the selected group before expanding its siblings. Reversing the
-- join repeats the whole ambiguity check once for each label.
FROM message_object_members p
CROSS JOIN live_object_positions s ON s.account_id=p.account_id AND s.mailbox_source_id=p.mailbox_source_id
  AND s.kind=p.kind AND s.value=p.value AND s.message_id<>p.message_id;

-- A linked row only hides its own label during undo. Only the selected
-- position can ever be claimed by the write-back worker.
ALTER TABLE message_deletions ADD COLUMN selected_id TEXT REFERENCES message_deletions(message_id) ON DELETE CASCADE;
CREATE INDEX deletion_selection ON message_deletions(selected_id);
CREATE TRIGGER release_deletion_label AFTER DELETE ON message_deletions
WHEN OLD.selected_id IS NOT NULL
BEGIN
    UPDATE folders SET unread_count=unread_count+1
    WHERE id=OLD.folder_id AND synced_at<>'' AND EXISTS (
        SELECT 1 FROM messages WHERE id=OLD.message_id AND folder_id=OLD.folder_id AND is_read=0
          AND remote_state='present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)
    );
END;

-- Preserve record decisions made before object evidence arrived. Never assign
-- a content identifier or a sender-supplied header to an object key.
CREATE TABLE organization_local (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE
) STRICT;
CREATE TABLE organization_decisions (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    archive_key TEXT NOT NULL,
    item TEXT NOT NULL,
    version INTEGER NOT NULL,
    local_only INTEGER NOT NULL DEFAULT 0 CHECK(local_only IN (0,1)),
    removed INTEGER NOT NULL CHECK (removed IN (0,1)),
    PRIMARY KEY(account_id,mailbox_source_id,archive_key,item)
) STRICT, WITHOUT ROWID;
CREATE VIEW organization_objects AS
SELECT p.account_id,p.mailbox_source_id,p.message_id,p.kind,p.value,
       'p:'||p.kind||':'||p.value AS archive_key
FROM message_object_members p
WHERE NOT EXISTS(SELECT 1 FROM organization_local x WHERE x.message_id=p.message_id);
CREATE VIEW organization_keys AS
SELECT m.id AS message_id,coalesce((SELECT o.archive_key FROM organization_objects o
    WHERE o.message_id=m.id),'i:'||m.id) AS archive_key FROM messages m;

-- Resume short indexed batches over old bindings, never over the mailbox.
CREATE TABLE organization_repair (
    id INTEGER PRIMARY KEY CHECK(id=1),
    table_index INTEGER NOT NULL,
    account_id TEXT NOT NULL, mailbox_source_id TEXT NOT NULL, archive_key TEXT NOT NULL
) STRICT;
INSERT INTO organization_repair VALUES(1,0,'','','');

-- A pending command or a matching RFC header does not prove a delivery.
CREATE VIEW confirmed_move_targets AS
SELECT account_id,mailbox_source_id,target_folder_id AS folder_id,
       target_uid_validity AS uid_validity,receipt_uid AS uid
FROM message_moves WHERE started=1 AND attempt_id IS NOT NULL AND receipt_uid IS NOT NULL
    AND step IN ('copied','marking','marked','expunging','moved');

-- The legacy wire record has no source id. Remember the ambiguity even if
-- a former source is selected again or its old folders have been cleaned.
CREATE TABLE organization_source_changes (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE
) STRICT;
CREATE TRIGGER organization_source_changed AFTER UPDATE OF mailbox_source_id ON accounts
WHEN OLD.mailbox_source_id<>NEW.mailbox_source_id BEGIN
    INSERT OR IGNORE INTO organization_source_changes VALUES(NEW.id);
END;

-- Recheck just the unresolved legacy headers touched by a later sync batch.
CREATE TABLE organization_unresolved (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    header TEXT NOT NULL,
    table_index INTEGER NOT NULL,
    PRIMARY KEY(account_id,mailbox_source_id,header,table_index)
) STRICT, WITHOUT ROWID;

CREATE TABLE label_group_versions (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_source_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    PRIMARY KEY (account_id,mailbox_source_id)
) STRICT, WITHOUT ROWID;

-- Attachment and context groups use object evidence only, independent of
-- record-specific organization choices. Never expose the internal key.
CREATE VIEW delivery_groups AS
SELECT m.id AS message_id,coalesce((SELECT 'g:'||p.value FROM message_object_members p
    WHERE p.message_id=m.id),'i:'||m.id) AS delivery_key FROM messages m;

-- Used only for display by overlapping-label accounts. Do not use the
-- header fallback for mutations, attachment access, or content recovery.
CREATE VIEW label_display_links AS
SELECT message_id,sibling_id FROM message_object_links
UNION ALL
SELECT m.id,x.id FROM messages m
CROSS JOIN messages x INDEXED BY messages_by_message_id
  ON x.account_id=m.account_id AND x.message_id_header=m.message_id_header
 AND x.mailbox_source_id=m.mailbox_source_id AND x.folder_id<>m.folder_id
WHERE m.message_id_header<>'' AND m.sync_link_state='linked' AND x.sync_link_state='linked'
  AND m.remote_state='present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND x.remote_state='present' AND x.id NOT IN (SELECT message_id FROM message_move_resolutions)
  AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id)
  AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=x.id)
  AND NOT EXISTS(SELECT 1 FROM messages h INDEXED BY messages_by_message_id
      CROSS JOIN message_provider_identities p ON p.message_id=h.id
      WHERE h.account_id=m.account_id AND h.mailbox_source_id=m.mailbox_source_id
        AND h.message_id_header=m.message_id_header AND h.remote_state='present');

-- Legacy mailboxes may already contain a group before their first repair.
-- Insert the first stamp on demand. Do not recreate an account during cascade.
CREATE VIEW grouped_label_positions AS
SELECT m.id,m.account_id,m.mailbox_source_id FROM messages m
JOIN accounts a ON a.id=m.account_id AND a.mailbox_source_id=m.mailbox_source_id
WHERE m.remote_state='present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.sync_link_state='linked'
 AND EXISTS(SELECT 1 FROM label_display_links WHERE message_id=m.id);

CREATE TRIGGER label_position_moving AFTER INSERT ON message_moves
BEGIN
    INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
    SELECT account_id,mailbox_source_id,1 FROM grouped_label_positions WHERE id=NEW.message_id
    ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1;
END;

CREATE TRIGGER label_position_settled AFTER DELETE ON message_moves
BEGIN
    INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
    SELECT account_id,mailbox_source_id,1 FROM grouped_label_positions WHERE id=OLD.message_id
    ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1;
END;

-- Evidence belongs to one recovery attempt. Historical attempts have no row
-- and must revalidate on return. A key that changes and changes back still
-- invalidates an observation in flight.
CREATE TABLE move_content_evidence (
    message_id TEXT PRIMARY KEY REFERENCES message_move_resolutions(message_id) ON DELETE CASCADE,
    backend TEXT NOT NULL,
    item_id TEXT NOT NULL,
    change_key TEXT,
    content_version INTEGER NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    rebound INTEGER NOT NULL DEFAULT 0
) STRICT, WITHOUT ROWID;

CREATE TRIGGER move_content_capture AFTER INSERT ON message_move_resolutions
WHEN NEW.uid_validity=1 BEGIN
    INSERT INTO move_content_evidence(message_id,backend,item_id,change_key,content_version)
    SELECT NEW.message_id,'graph',i.item_id,i.change_key,
           coalesce((SELECT content_version FROM message_versions WHERE message_id=NEW.message_id),0)
    FROM graph_items i WHERE i.folder_id=NEW.folder_id AND i.uid=NEW.uid
        AND i.account_id=NEW.account_id AND i.mailbox_source_id=NEW.mailbox_source_id
    UNION ALL
    SELECT NEW.message_id,'ews',i.item_id,i.change_key,
           coalesce((SELECT content_version FROM message_versions WHERE message_id=NEW.message_id),0)
    FROM ews_items i WHERE i.folder_id=NEW.folder_id AND i.uid=NEW.uid
        AND i.account_id=NEW.account_id AND i.mailbox_source_id=NEW.mailbox_source_id;
END;

CREATE TRIGGER move_content_graph_updated AFTER UPDATE ON graph_items
WHEN OLD.change_key IS NOT NEW.change_key OR OLD.item_id<>NEW.item_id OR OLD.uid<>NEW.uid OR OLD.folder_id<>NEW.folder_id
    OR OLD.account_id<>NEW.account_id OR OLD.mailbox_source_id<>NEW.mailbox_source_id
BEGIN
    UPDATE move_content_evidence SET revision=revision+1, rebound=rebound OR OLD.item_id<>NEW.item_id OR OLD.uid<>NEW.uid OR OLD.folder_id<>NEW.folder_id
    OR OLD.account_id<>NEW.account_id OR OLD.mailbox_source_id<>NEW.mailbox_source_id
    WHERE backend='graph' AND message_id IN (
        SELECT message_id FROM message_move_resolutions
        WHERE folder_id=OLD.folder_id AND uid_validity=1 AND uid=OLD.uid
        AND account_id=OLD.account_id AND mailbox_source_id=OLD.mailbox_source_id
    );
END;

CREATE TRIGGER move_content_graph_removed AFTER DELETE ON graph_items
BEGIN
    UPDATE move_content_evidence SET revision=revision+1, rebound=1
    WHERE backend='graph' AND message_id IN (
        SELECT message_id FROM message_move_resolutions
        WHERE folder_id=OLD.folder_id AND uid_validity=1 AND uid=OLD.uid
        AND account_id=OLD.account_id AND mailbox_source_id=OLD.mailbox_source_id
    );
END;

CREATE TRIGGER move_content_ews_updated AFTER UPDATE ON ews_items
WHEN OLD.change_key IS NOT NEW.change_key OR OLD.item_id<>NEW.item_id OR OLD.uid<>NEW.uid OR OLD.folder_id<>NEW.folder_id
    OR OLD.account_id<>NEW.account_id OR OLD.mailbox_source_id<>NEW.mailbox_source_id
BEGIN
    UPDATE move_content_evidence SET revision=revision+1, rebound=rebound OR OLD.item_id<>NEW.item_id OR OLD.uid<>NEW.uid OR OLD.folder_id<>NEW.folder_id
    OR OLD.account_id<>NEW.account_id OR OLD.mailbox_source_id<>NEW.mailbox_source_id
    WHERE backend='ews' AND message_id IN (
        SELECT message_id FROM message_move_resolutions
        WHERE folder_id=OLD.folder_id AND uid_validity=1 AND uid=OLD.uid
        AND account_id=OLD.account_id AND mailbox_source_id=OLD.mailbox_source_id
    );
END;

CREATE TRIGGER move_content_ews_removed AFTER DELETE ON ews_items
BEGIN
    UPDATE move_content_evidence SET revision=revision+1, rebound=1
    WHERE backend='ews' AND message_id IN (
        SELECT message_id FROM message_move_resolutions
        WHERE folder_id=OLD.folder_id AND uid_validity=1 AND uid=OLD.uid
        AND account_id=OLD.account_id AND mailbox_source_id=OLD.mailbox_source_id
    );
END;

-- Only outstanding tasks have a row. A render rebuild still owns a local
-- MIME file, unlike an incomplete network download.
ALTER TABLE body_inflight ADD COLUMN rebuilding INTEGER NOT NULL DEFAULT 0;

-- Before body_inflight existed, a move could be claimed before background
-- recovery found a pinned message. Probe just the queue, never the mailbox.
INSERT OR IGNORE INTO body_inflight(message_id)
SELECT v.message_id FROM message_moves v CROSS JOIN messages m ON m.id=v.message_id
WHERE m.body_state='fetching' AND m.body_retention='pinned';

-- These are candidates only. Startup verifies the actual file before use.
UPDATE body_inflight SET rebuilding=1 WHERE EXISTS (
    SELECT 1 FROM messages m JOIN message_bodies b ON b.message_id=m.id
    WHERE m.id=body_inflight.message_id AND m.body_state='fetching'
      AND m.body_retention='pinned' AND b.is_partial=0 AND b.raw_size>0
);

-- Evaluate on the visible side of a transition. For a numbered position
-- walk only its indexed siblings. Two distinct remaining folders can form
-- a group even when this position currently makes the object ambiguous.
CREATE VIEW label_membership_changes AS
SELECT m.id,m.account_id,m.mailbox_source_id FROM messages m
JOIN accounts a ON a.id=m.account_id AND a.mailbox_source_id=m.mailbox_source_id
WHERE m.remote_state='present' AND m.sync_link_state='linked'
  AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
  AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id)
  AND CASE WHEN EXISTS(SELECT 1 FROM message_provider_identities WHERE message_id=m.id)
    THEN EXISTS(SELECT 1 FROM live_object_positions seed WHERE seed.message_id=m.id AND (
        SELECT count(*)=count(DISTINCT s.folder_id)
               AND (count(*)>=2 OR (count(*)=1 AND min(s.folder_id)<>seed.folder_id))
        FROM live_object_positions s
        WHERE s.account_id=seed.account_id AND s.mailbox_source_id=seed.mailbox_source_id
          AND s.kind=seed.kind AND s.value=seed.value AND s.message_id<>seed.message_id))
    ELSE EXISTS(SELECT 1 FROM label_display_links WHERE message_id=m.id) END;

-- A present numbered row, even when hidden, suppresses the legacy header
-- fallback. Only its arrival or departure can lift this last barrier.
CREATE VIEW label_header_barriers AS
SELECT m.id,m.account_id,m.mailbox_source_id FROM messages m
JOIN accounts a ON a.id=m.account_id AND a.mailbox_source_id=m.mailbox_source_id
WHERE m.remote_state='present' AND m.message_id_header<>''
  AND EXISTS(SELECT 1 FROM message_provider_identities WHERE message_id=m.id)
  AND NOT EXISTS(SELECT 1 FROM messages h INDEXED BY messages_by_message_id
      CROSS JOIN message_provider_identities p ON p.message_id=h.id
      WHERE h.account_id=m.account_id AND h.mailbox_source_id=m.mailbox_source_id
        AND h.message_id_header=m.message_id_header AND h.remote_state='present' AND h.id<>m.id)
  AND (SELECT min(x.folder_id)<>max(x.folder_id) FROM messages x INDEXED BY messages_by_message_id
      WHERE x.account_id=m.account_id AND x.mailbox_source_id=m.mailbox_source_id
        AND x.message_id_header=m.message_id_header AND x.id<>m.id
        AND x.remote_state='present' AND x.sync_link_state='linked'
        AND x.id NOT IN (SELECT message_id FROM message_move_resolutions)
        AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=x.id));

CREATE TRIGGER label_position_leaving BEFORE UPDATE OF folder_id,uid_validity,remote_state,sync_link_state ON messages
WHEN OLD.remote_state='present' AND (NEW.remote_state<>'present' OR NEW.folder_id<>OLD.folder_id
    OR NEW.uid_validity<>OLD.uid_validity OR (OLD.sync_link_state='linked' AND NEW.sync_link_state<>'linked'))
BEGIN
    INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
    SELECT account_id,mailbox_source_id,1 FROM messages WHERE id=OLD.id
      AND (EXISTS(SELECT 1 FROM label_membership_changes WHERE id=OLD.id)
        OR (NEW.remote_state<>'present' AND EXISTS(SELECT 1 FROM label_header_barriers WHERE id=OLD.id)))
    ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1;
END;

CREATE TRIGGER label_position_entering AFTER UPDATE OF folder_id,uid_validity,remote_state,sync_link_state ON messages
WHEN NEW.remote_state='present' AND (OLD.remote_state<>'present' OR NEW.folder_id<>OLD.folder_id
    OR NEW.uid_validity<>OLD.uid_validity OR (NEW.sync_link_state='linked' AND OLD.sync_link_state<>'linked'))
BEGIN
    INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
    SELECT account_id,mailbox_source_id,1 FROM messages WHERE id=NEW.id
      AND (EXISTS(SELECT 1 FROM label_membership_changes WHERE id=NEW.id)
        OR (OLD.remote_state<>'present' AND EXISTS(SELECT 1 FROM label_header_barriers WHERE id=NEW.id)))
    ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1;
END;

CREATE TRIGGER label_position_removed BEFORE DELETE ON messages
WHEN OLD.remote_state='present'
BEGIN
    INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
    SELECT account_id,mailbox_source_id,1 FROM messages WHERE id=OLD.id
      AND (EXISTS(SELECT 1 FROM label_membership_changes WHERE id=OLD.id)
        OR (EXISTS(SELECT 1 FROM label_header_barriers WHERE id=OLD.id)))
    ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1;
END;

CREATE TRIGGER label_position_isolated BEFORE INSERT ON message_move_resolutions
BEGIN
    INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
    SELECT account_id,mailbox_source_id,1 FROM label_membership_changes WHERE id=NEW.message_id
    ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1;
END;

CREATE TRIGGER label_position_released AFTER DELETE ON message_move_resolutions
BEGIN
    INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
    SELECT account_id,mailbox_source_id,1 FROM label_membership_changes WHERE id=OLD.message_id
    ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1;
END;

CREATE TRIGGER label_position_hidden BEFORE INSERT ON message_deletions
BEGIN
    INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
    SELECT account_id,mailbox_source_id,1 FROM label_membership_changes WHERE id=NEW.message_id
    ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1;
END;

CREATE TRIGGER label_position_restored AFTER DELETE ON message_deletions
BEGIN
    INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
    SELECT account_id,mailbox_source_id,1 FROM label_membership_changes WHERE id=OLD.message_id
    ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1;
END;

-- A decision taken while a numbered group is ambiguous belongs only to
-- that delivery. Keep the record key before a sibling can disappear.
CREATE VIEW numbered_record_keys AS
SELECT message_id,account_id,mailbox_source_id FROM message_provider_identities
WHERE kind='gmail_message_id' AND conflicted=0;

CREATE TRIGGER pin_organization_decisions AFTER INSERT ON organization_decisions
WHEN NEW.archive_key GLOB 'i:*' BEGIN
    INSERT INTO organization_local SELECT message_id FROM numbered_record_keys
    WHERE message_id=substr(NEW.archive_key,3) AND account_id=NEW.account_id
        AND mailbox_source_id=NEW.mailbox_source_id ON CONFLICT DO NOTHING;
END;

CREATE TRIGGER pin_message_tags AFTER INSERT ON message_tags
WHEN NEW.archive_key GLOB 'i:*' BEGIN
    INSERT INTO organization_local SELECT message_id FROM numbered_record_keys
    WHERE message_id=substr(NEW.archive_key,3) AND account_id=NEW.account_id
        AND mailbox_source_id=NEW.mailbox_source_id ON CONFLICT DO NOTHING;
END;

CREATE TRIGGER pin_message_category_overrides AFTER INSERT ON message_category_overrides
WHEN NEW.archive_key GLOB 'i:*' BEGIN
    INSERT INTO organization_local SELECT message_id FROM numbered_record_keys
    WHERE message_id=substr(NEW.archive_key,3) AND account_id=NEW.account_id
        AND mailbox_source_id=NEW.mailbox_source_id ON CONFLICT DO NOTHING;
END;

CREATE TRIGGER pin_message_assigned_categories AFTER INSERT ON message_assigned_categories
WHEN NEW.archive_key GLOB 'i:*' BEGIN
    INSERT INTO organization_local SELECT message_id FROM numbered_record_keys
    WHERE message_id=substr(NEW.archive_key,3) AND account_id=NEW.account_id
        AND mailbox_source_id=NEW.mailbox_source_id ON CONFLICT DO NOTHING;
END;

CREATE TRIGGER pin_message_snoozes AFTER INSERT ON message_snoozes
WHEN NEW.archive_key GLOB 'i:*' BEGIN
    INSERT INTO organization_local SELECT message_id FROM numbered_record_keys
    WHERE message_id=substr(NEW.archive_key,3) AND account_id=NEW.account_id
        AND mailbox_source_id=NEW.mailbox_source_id ON CONFLICT DO NOTHING;
END;

CREATE TRIGGER pin_message_reply_dismissals AFTER INSERT ON message_reply_dismissals
WHEN NEW.archive_key GLOB 'i:*' BEGIN
    INSERT INTO organization_local SELECT message_id FROM numbered_record_keys
    WHERE message_id=substr(NEW.archive_key,3) AND account_id=NEW.account_id
        AND mailbox_source_id=NEW.mailbox_source_id ON CONFLICT DO NOTHING;
END;

CREATE TRIGGER pin_message_set_aside AFTER INSERT ON message_set_aside
WHEN NEW.archive_key GLOB 'i:*' BEGIN
    INSERT INTO organization_local SELECT message_id FROM numbered_record_keys
    WHERE message_id=substr(NEW.archive_key,3) AND account_id=NEW.account_id
        AND mailbox_source_id=NEW.mailbox_source_id ON CONFLICT DO NOTHING;
END;

CREATE TRIGGER pin_message_archives AFTER INSERT ON message_archives
WHEN NEW.archive_key GLOB 'i:*' BEGIN
    INSERT INTO organization_local SELECT message_id FROM numbered_record_keys
    WHERE message_id=substr(NEW.archive_key,3) AND account_id=NEW.account_id
        AND mailbox_source_id=NEW.mailbox_source_id ON CONFLICT DO NOTHING;
END;

CREATE TRIGGER pin_message_reply_watches AFTER INSERT ON message_reply_watches
WHEN NEW.archive_key GLOB 'i:*' BEGIN
    INSERT INTO organization_local SELECT message_id FROM numbered_record_keys
    WHERE message_id=substr(NEW.archive_key,3) AND account_id=NEW.account_id
        AND mailbox_source_id=NEW.mailbox_source_id ON CONFLICT DO NOTHING;
END;

CREATE TRIGGER pin_mail_rule_applied AFTER INSERT ON mail_rule_applied
WHEN NEW.archive_key GLOB 'i:*' BEGIN
    INSERT INTO organization_local SELECT message_id FROM numbered_record_keys
    WHERE message_id=substr(NEW.archive_key,3) AND account_id=NEW.account_id
        AND mailbox_source_id=NEW.mailbox_source_id ON CONFLICT DO NOTHING;
END;

-- Folder UIDs are never reused for another item. Do not store raw previews.
CREATE TABLE exchange_observations (
    folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    uid INTEGER NOT NULL,
    subject BLOB, header BLOB, preview BLOB, size INTEGER, attachments INTEGER,
    PRIMARY KEY(folder_id,uid)
) STRICT, WITHOUT ROWID;

-- Copy IDs deliberately have no cascading FK. A disappearing copy must
-- invalidate the authorization rather than become an ordinary deletion.
CREATE TABLE saved_copy_deletions (
    message_id TEXT PRIMARY KEY REFERENCES message_deletions(message_id) ON DELETE CASCADE,
    position_version INTEGER NOT NULL, content_version INTEGER NOT NULL, revision INTEGER NOT NULL,
    copy_id TEXT NOT NULL, target_id TEXT NOT NULL, sha256 TEXT NOT NULL, size INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- Older queues did not record which requests depended on a saved copy.
-- Do not manufacture a version for them. Release on claim via the normal
-- give-back path, preserving undo and any already sent COPY evidence.
CREATE TABLE unverified_deletions (
    message_id TEXT PRIMARY KEY REFERENCES message_deletions(message_id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
INSERT INTO unverified_deletions SELECT message_id FROM message_deletions WHERE selected_id IS NULL;

-- Evaluate only when a folder with local mail changes visibility or rank.
-- A duplicate can hide the very links that are about to reappear, so inspect
-- the other folders of that number on the newly visible side too.
CREATE VIEW label_folder_effects AS
SELECT m.folder_id FROM messages m
WHERE m.remote_state='present' AND m.sync_link_state='linked'
  AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
  AND m.id NOT IN (SELECT message_id FROM message_deletions)
  AND (EXISTS(SELECT 1 FROM label_display_links WHERE message_id=m.id)
       OR EXISTS(SELECT 1 FROM message_provider_identities p
           WHERE p.message_id=m.id AND p.kind='gmail_message_id' AND p.conflicted=0
           AND (SELECT min(s.folder_id)<>max(s.folder_id) FROM live_object_positions s
                WHERE s.account_id=p.account_id AND s.mailbox_source_id=p.mailbox_source_id
                  AND s.kind=p.kind AND s.value=p.value AND s.folder_id<>m.folder_id)));

CREATE TRIGGER label_folder_changed AFTER UPDATE OF selectable,role,attributes ON folders
WHEN NEW.origin='remote' AND (OLD.selectable<NEW.selectable OR ((OLD.role<>NEW.role OR
    EXISTS(SELECT 1 FROM json_each(OLD.attributes) WHERE lower(value) IN ('\all','\allmail')) <>
    EXISTS(SELECT 1 FROM json_each(NEW.attributes) WHERE lower(value) IN ('\all','\allmail')))
    AND NEW.selectable=1))
BEGIN
    INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
    SELECT NEW.account_id,NEW.mailbox_source_id,1
    WHERE EXISTS(SELECT 1 FROM label_folder_effects WHERE folder_id=NEW.id)
    ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1;
END;

-- An outgoing position may be one of only two remaining labels.
CREATE TRIGGER label_folder_hiding BEFORE UPDATE OF selectable ON folders
WHEN OLD.origin='remote' AND OLD.selectable=1 AND NEW.selectable=0
BEGIN
    INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
    SELECT OLD.account_id,OLD.mailbox_source_id,1
    WHERE EXISTS(SELECT 1 FROM label_folder_effects WHERE folder_id=OLD.id)
    ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1;
END;
