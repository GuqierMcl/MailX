-- Only the live link depends on a message row. A collection belongs to the
-- instance and keeps its source snapshots even when the account goes away.
CREATE TABLE mail_backup_collections (
    id TEXT PRIMARY KEY,
    created_at TEXT NOT NULL
) STRICT;

CREATE TABLE mail_backup_sources (
    id TEXT PRIMARY KEY,
    collection_id TEXT NOT NULL REFERENCES mail_backup_collections(id),
    account_id TEXT NOT NULL,
    mailbox_source_id TEXT NOT NULL,
    backend TEXT NOT NULL CHECK (backend IN ('imapSmtp','ews','graph','pop3')),
    display_name TEXT NOT NULL,
    address TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1 CHECK (version > 0),
    attached_at TEXT NOT NULL,
    detached_at TEXT
) STRICT;
CREATE UNIQUE INDEX mail_backup_active_account ON mail_backup_sources(account_id)
    WHERE detached_at IS NULL;
CREATE UNIQUE INDEX mail_backup_active_collection ON mail_backup_sources(collection_id)
    WHERE detached_at IS NULL;
CREATE INDEX mail_backup_history ON mail_backup_sources(collection_id, attached_at DESC, id);
CREATE INDEX mail_backup_previous_address ON mail_backup_sources(address COLLATE NOCASE, detached_at DESC, id)
    WHERE detached_at IS NOT NULL;

CREATE TRIGGER mail_backup_validate_source BEFORE INSERT ON mail_backup_sources
WHEN NEW.detached_at IS NULL AND NOT EXISTS (
    SELECT 1 FROM accounts WHERE id=NEW.account_id AND mailbox_source_id=NEW.mailbox_source_id
    AND coalesce(protocol_kind,mail_backend)=NEW.backend
) BEGIN
    SELECT RAISE(ABORT,'invalid backup source');
END;

CREATE TABLE mail_backup_copies (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES mail_backup_sources(id),
    original_id TEXT NOT NULL,
    content_version INTEGER NOT NULL CHECK (content_version >= 0),
    object_key TEXT,
    conflict_key TEXT CHECK(conflict_key IS NULL OR object_key IS NULL),
    is_current INTEGER NOT NULL DEFAULT 1 CHECK (is_current IN (0,1)),
    raw_sha256 TEXT NOT NULL CHECK (length(raw_sha256)=64 AND raw_sha256 NOT GLOB '*[^0-9a-f]*'),
    raw_size INTEGER NOT NULL CHECK (raw_size > 0),
    header_json TEXT NOT NULL CHECK (json_valid(header_json)),
    received_at TEXT NOT NULL,
    time_basis TEXT NOT NULL CHECK (time_basis IN ('received','sent','header','unknown')),
    saved_at TEXT NOT NULL,
    health TEXT NOT NULL DEFAULT 'healthy' CHECK (health IN ('healthy','missing','corrupt','unavailable','unverified')),
    verified_at TEXT,
    render_version INTEGER NOT NULL DEFAULT 0,
    version INTEGER NOT NULL DEFAULT 1 CHECK (version > 0),
    trashed_at TEXT,
    trash_batch_id TEXT,
    CHECK ((trashed_at IS NULL) = (trash_batch_id IS NULL)),
    UNIQUE (id, source_id)
) STRICT;
-- A damaged file still reserves its key. A new, verified content version
-- can supersede the previous one without destroying its historical bytes.
CREATE UNIQUE INDEX mail_backup_current_object ON mail_backup_copies(source_id, object_key)
    WHERE is_current=1 AND trashed_at IS NULL AND object_key IS NOT NULL;
CREATE UNIQUE INDEX mail_backup_original_version ON mail_backup_copies(source_id, original_id, content_version)
    WHERE trashed_at IS NULL;
CREATE INDEX mail_backup_conflicts ON mail_backup_copies(source_id,conflict_key)
    WHERE conflict_key IS NOT NULL;
CREATE INDEX mail_backup_by_digest ON mail_backup_copies(raw_sha256, id);
CREATE INDEX mail_backup_library ON mail_backup_copies(source_id, received_at DESC, id DESC)
    WHERE trashed_at IS NULL;
CREATE INDEX mail_backup_by_source ON mail_backup_copies(source_id, id);
CREATE INDEX mail_backup_by_trash ON mail_backup_copies(trashed_at, id) WHERE trashed_at IS NOT NULL;

CREATE TABLE mail_backup_memberships (
    copy_id TEXT NOT NULL,
    source_id TEXT NOT NULL,
    original_id TEXT NOT NULL,
    folder_id TEXT NOT NULL,
    folder_path TEXT NOT NULL,
    generation INTEGER NOT NULL,
    uid INTEGER NOT NULL,
    position_version INTEGER NOT NULL,
    content_version INTEGER NOT NULL,
    PRIMARY KEY (copy_id, original_id, folder_id, generation, uid, content_version),
    FOREIGN KEY (copy_id, source_id) REFERENCES mail_backup_copies(id, source_id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_paths ON mail_backup_memberships(source_id, folder_id, copy_id);
CREATE INDEX mail_backup_delivery ON mail_backup_memberships(source_id, original_id, content_version, copy_id);
CREATE INDEX mail_backup_members_by_copy ON mail_backup_memberships(copy_id, source_id);

-- Multiple labels may be merged into one copy long after insertion. Reserve
-- each original delivery, including labels other than the first, even after
-- the live row is gone. Moving a copy to trash releases these reservations.
CREATE TABLE mail_backup_deliveries (
    source_id TEXT NOT NULL,
    original_id TEXT NOT NULL,
    content_version INTEGER NOT NULL,
    copy_id TEXT NOT NULL,
    PRIMARY KEY (source_id, original_id, content_version),
    FOREIGN KEY (copy_id, source_id) REFERENCES mail_backup_copies(id, source_id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_claims_by_copy ON mail_backup_deliveries(copy_id, source_id);
CREATE TRIGGER mail_backup_claim AFTER INSERT ON mail_backup_memberships
WHEN EXISTS (SELECT 1 FROM mail_backup_copies WHERE id=NEW.copy_id AND trashed_at IS NULL)
BEGIN
    INSERT INTO mail_backup_deliveries(source_id,original_id,content_version,copy_id)
    SELECT NEW.source_id,NEW.original_id,NEW.content_version,NEW.copy_id
    WHERE NOT EXISTS (SELECT 1 FROM mail_backup_deliveries WHERE source_id=NEW.source_id
        AND original_id=NEW.original_id AND content_version=NEW.content_version AND copy_id=NEW.copy_id);
END;
CREATE TRIGGER mail_backup_release_claims AFTER UPDATE OF trashed_at ON mail_backup_copies
WHEN OLD.trashed_at IS NULL AND NEW.trashed_at IS NOT NULL BEGIN
    DELETE FROM mail_backup_deliveries WHERE copy_id=NEW.id;
    DELETE FROM mail_backup_links WHERE copy_id=NEW.id;
END;
CREATE TRIGGER mail_backup_restore_claims AFTER UPDATE OF trashed_at ON mail_backup_copies
WHEN OLD.trashed_at IS NOT NULL AND NEW.trashed_at IS NULL BEGIN
    INSERT INTO mail_backup_deliveries(source_id,original_id,content_version,copy_id)
    SELECT DISTINCT source_id,original_id,content_version,copy_id
    FROM mail_backup_memberships WHERE copy_id=NEW.id;
END;

CREATE TABLE mail_backup_links (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    source_id TEXT NOT NULL,
    copy_id TEXT NOT NULL,
    position_version INTEGER NOT NULL,
    content_version INTEGER NOT NULL,
    FOREIGN KEY (copy_id, source_id) REFERENCES mail_backup_copies(id, source_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX mail_backup_links_by_copy ON mail_backup_links(copy_id, source_id);
CREATE INDEX mail_backup_links_by_source ON mail_backup_links(source_id, message_id);
CREATE TRIGGER mail_backup_validate_link BEFORE INSERT ON mail_backup_links
WHEN NOT EXISTS (
    SELECT 1 FROM messages m JOIN mail_backup_sources s ON s.account_id=m.account_id
        AND s.mailbox_source_id=m.mailbox_source_id
    JOIN mail_backup_copies c ON c.source_id=s.id AND c.id=NEW.copy_id
    WHERE m.id=NEW.message_id AND s.id=NEW.source_id AND s.detached_at IS NULL
        AND c.is_current=1 AND c.trashed_at IS NULL
) BEGIN
    SELECT RAISE(ABORT,'invalid backup link');
END;
CREATE TRIGGER mail_backup_link_identity BEFORE UPDATE OF source_id,message_id ON mail_backup_links
WHEN OLD.source_id<>NEW.source_id OR OLD.message_id<>NEW.message_id BEGIN
    SELECT RAISE(ABORT,'replace backup link');
END;

CREATE TABLE mail_backup_parts (
    copy_id TEXT NOT NULL REFERENCES mail_backup_copies(id) ON DELETE CASCADE,
    part_index INTEGER NOT NULL,
    content_id TEXT,
    filename TEXT,
    mime_type TEXT NOT NULL,
    size INTEGER NOT NULL CHECK (size >= 0),
    is_inline INTEGER NOT NULL CHECK (is_inline IN (0,1)),
    PRIMARY KEY (copy_id, part_index)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_cids ON mail_backup_parts(copy_id, content_id) WHERE content_id IS NOT NULL;

CREATE VIRTUAL TABLE mail_backup_search_fts USING fts5(
    subject, people, preview, body, attachments,
    tokenize = 'trigram case_sensitive 0 remove_diacritics 1'
);
CREATE TABLE mail_backup_search_docs (
    rowid INTEGER PRIMARY KEY,
    copy_id TEXT NOT NULL UNIQUE REFERENCES mail_backup_copies(id) ON DELETE CASCADE,
    version INTEGER NOT NULL
) STRICT;
CREATE TRIGGER mail_backup_unindex AFTER DELETE ON mail_backup_search_docs BEGIN
    DELETE FROM mail_backup_search_fts WHERE rowid=OLD.rowid;
END;

-- Source replacement runs before old folder cleanup. The old source can no
-- longer write or authorize reuse, even if its local folders are migrated.
CREATE TRIGGER mail_backup_detach_switch AFTER UPDATE OF mailbox_source_id ON accounts
WHEN OLD.mailbox_source_id<>NEW.mailbox_source_id BEGIN
    UPDATE mail_backup_sources SET detached_at=strftime('%Y-%m-%dT%H:%M:%fZ','now'),version=version+1
    WHERE account_id=OLD.id AND mailbox_source_id=OLD.mailbox_source_id AND detached_at IS NULL;
END;
CREATE TRIGGER mail_backup_detach_remove BEFORE DELETE ON accounts BEGIN
    UPDATE mail_backup_sources SET detached_at=strftime('%Y-%m-%dT%H:%M:%fZ','now'),version=version+1
    WHERE account_id=OLD.id AND mailbox_source_id=OLD.mailbox_source_id AND detached_at IS NULL;
END;
CREATE TRIGGER mail_backup_detach_links AFTER UPDATE OF detached_at ON mail_backup_sources
WHEN NEW.detached_at IS NOT NULL BEGIN
    DELETE FROM mail_backup_links WHERE source_id=NEW.id;
END;

-- A contradiction reported by A2 or by a byte comparison also revokes
-- already committed sharing. Preserve the number as conflict evidence.
CREATE TRIGGER mail_backup_conflicting_number AFTER UPDATE OF conflicted ON message_provider_identities
WHEN NEW.conflicted=1 AND OLD.conflicted=0 BEGIN
    UPDATE mail_backup_copies SET conflict_key=coalesce(object_key,OLD.kind || ':' || OLD.value),
        object_key=NULL,version=version+1
    WHERE id=(SELECT copy_id FROM mail_backup_links WHERE message_id=NEW.message_id);
    DELETE FROM mail_backup_links WHERE copy_id=(SELECT copy_id FROM mail_backup_links WHERE message_id=NEW.message_id);
END;

-- Backup section: blob ownership
-- A frozen position can lose its ordinary cache while still waiting to be
-- registered or processed. The owner transfers the hold in the same commit.
CREATE TABLE mail_backup_blob_holds (
    owner_kind TEXT NOT NULL CHECK(owner_kind IN ('scan','item')),
    owner_id TEXT NOT NULL,
    source_id TEXT NOT NULL REFERENCES mail_backup_sources(id),
    raw_sha256 TEXT NOT NULL CHECK(length(raw_sha256)=64 AND raw_sha256 NOT GLOB '*[^0-9a-f]*'),
    raw_size INTEGER NOT NULL CHECK(raw_size>0),
    disputed INTEGER,
    PRIMARY KEY(owner_kind,owner_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_holds_by_digest ON mail_backup_blob_holds(raw_sha256);
CREATE INDEX mail_backup_holds_by_source ON mail_backup_blob_holds(source_id);
CREATE INDEX accounts_by_icon_blob ON accounts(icon_blob_hash) WHERE icon_blob_hash IS NOT NULL;
CREATE TRIGGER mail_backup_release_hold AFTER DELETE ON mail_backup_blob_holds BEGIN
    INSERT OR IGNORE INTO blob_retirements(raw_sha256,reason,retired_at)
    VALUES(OLD.raw_sha256,'backup_hold',strftime('%Y-%m-%dT%H:%M:%fZ','now'));
END;
CREATE TRIGGER mail_backup_release_blob AFTER DELETE ON mail_backup_copies BEGIN
    INSERT OR IGNORE INTO blob_retirements(raw_sha256,reason,retired_at)
    VALUES(OLD.raw_sha256,'backup_copy',strftime('%Y-%m-%dT%H:%M:%fZ','now'));
END;
CREATE TRIGGER mail_backup_release_source AFTER UPDATE OF detached_at ON mail_backup_sources
WHEN NEW.detached_at IS NOT NULL BEGIN
    DELETE FROM mail_backup_blob_holds WHERE source_id=NEW.id;
END;

-- The existing retirement time index also contains the remaining primary-key
-- column (reason). Keep an exclusive lower bound so a referenced prefix cannot
-- starve later releases, including across restarts.
CREATE TABLE blob_retirement_cursor (
    id INTEGER PRIMARY KEY CHECK(id=1),
    retired_at TEXT NOT NULL,
    raw_sha256 TEXT NOT NULL,
    reason TEXT NOT NULL
) STRICT;

-- Backup section: runs
-- The display date can be a sync fallback. Only write this table when the
-- protocol or header supplied a time. Old rows stay unknown on upgrade.
CREATE TABLE message_original_dates (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE ON UPDATE CASCADE,
    original_at TEXT NOT NULL,
    basis TEXT NOT NULL CHECK(basis IN ('received','sent','header'))
) STRICT, WITHOUT ROWID;

-- A cleared ledger foreign key does not prove that reception was skipped.
-- Only the no-message write path records this evidence.
CREATE TABLE pop3_skipped_deliveries (
    ledger_id TEXT PRIMARY KEY REFERENCES pop3_uidl_state(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL,
    mailbox_source_id TEXT NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX pop3_skipped_by_source ON pop3_skipped_deliveries(account_id,mailbox_source_id);
CREATE TRIGGER pop3_received_after_skip AFTER UPDATE OF message_id ON pop3_uidl_state
WHEN NEW.message_id IS NOT NULL BEGIN
    DELETE FROM pop3_skipped_deliveries WHERE ledger_id=NEW.id;
END;

CREATE TABLE mail_backup_runs (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES mail_backup_sources(id),
    binding_version INTEGER NOT NULL,
    request_id TEXT NOT NULL UNIQUE,
    request_hash TEXT NOT NULL,
    reception_gaps INTEGER NOT NULL DEFAULT 0,
    since TEXT,
    time_zone TEXT,
    created_at TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('registering','running','complete','partial','cancelled','empty')),
    reason TEXT,
    version INTEGER NOT NULL DEFAULT 1,
    policy_epoch INTEGER,
    accepting INTEGER NOT NULL DEFAULT 0,
    compacted INTEGER NOT NULL DEFAULT 0,
    cleanup_epoch INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX mail_backup_runs_by_source ON mail_backup_runs(source_id,created_at DESC,id DESC);
CREATE INDEX mail_backup_run_queue ON mail_backup_runs(state,created_at,id);
CREATE TABLE mail_backup_run_folders (
    run_id TEXT NOT NULL REFERENCES mail_backup_runs(id) ON DELETE CASCADE,
    folder_id TEXT NOT NULL,
    folder_path TEXT NOT NULL,
    generation INTEGER NOT NULL DEFAULT -1,
    uid INTEGER NOT NULL DEFAULT -1,
    done INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(run_id,folder_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_scanning ON mail_backup_run_folders(folder_id,run_id) WHERE done=0;
CREATE INDEX mail_backup_pending_folders ON mail_backup_run_folders(run_id,folder_id) WHERE done=0;

CREATE TABLE mail_backup_items (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES mail_backup_runs(id) ON DELETE CASCADE,
    original_id TEXT NOT NULL,
    folder_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    uid INTEGER NOT NULL,
    position_version INTEGER NOT NULL,
    content_version INTEGER NOT NULL,
    original_at TEXT,
    time_basis TEXT,
    current_id TEXT NOT NULL,
    current_position INTEGER,
    current_content INTEGER,
    state TEXT NOT NULL CHECK(state IN ('queued','working','saved','failed','waiting','stopped','unknown')),
    lease INTEGER NOT NULL DEFAULT 0,
    attempt INTEGER NOT NULL DEFAULT 0,
    due_at TEXT NOT NULL DEFAULT '',
    reason TEXT,
    copy_id TEXT REFERENCES mail_backup_copies(id) ON DELETE SET NULL,
    recent INTEGER NOT NULL DEFAULT 0,
    UNIQUE(run_id,folder_id,generation,uid)
) STRICT;
CREATE INDEX mail_backup_item_queue ON mail_backup_items(state,due_at,id);
CREATE INDEX mail_backup_item_progress ON mail_backup_items(run_id,state,id);
CREATE INDEX mail_backup_item_current ON mail_backup_items(current_id,state);
CREATE INDEX mail_backup_item_result ON mail_backup_items(copy_id,run_id);
CREATE INDEX mail_backup_result_count ON mail_backup_items(run_id,copy_id) WHERE state='saved';

-- For each still-unvisited coordinate the first writer wins. A newly arrived
-- row leaves a tombstone. The old value of a removed position is itself a
-- complete work item so it never depends on the lifetime of the source row.
CREATE TABLE mail_backup_scan_changes (
    run_id TEXT NOT NULL REFERENCES mail_backup_runs(id) ON DELETE CASCADE,
    folder_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    uid INTEGER NOT NULL,
    PRIMARY KEY(run_id,folder_id,generation,uid)
) STRICT, WITHOUT ROWID;
CREATE VIEW mail_backup_unvisited AS
    SELECT f.run_id,f.folder_id,f.generation,f.uid,r.since,r.source_id,s.account_id,s.mailbox_source_id
    FROM mail_backup_run_folders f JOIN mail_backup_runs r ON r.id=f.run_id
    JOIN mail_backup_sources s ON s.id=r.source_id
    WHERE f.done=0 AND r.state='registering' AND s.detached_at IS NULL;

-- The only extra work on an unconfigured mailbox is an empty index probe.
CREATE TRIGGER mail_backup_new_position AFTER INSERT ON messages
WHEN EXISTS(SELECT 1 FROM mail_backup_run_folders WHERE folder_id=NEW.folder_id AND done=0)
BEGIN
    INSERT INTO mail_backup_scan_changes
    SELECT run_id,NEW.folder_id,NEW.uid_validity,NEW.uid FROM mail_backup_unvisited
    WHERE folder_id=NEW.folder_id AND account_id=NEW.account_id AND mailbox_source_id=NEW.mailbox_source_id
      AND (generation,uid)<(NEW.uid_validity,NEW.uid) ON CONFLICT DO NOTHING;
END;

-- This view captures existing positions before they leave the folder. A body
-- hold is created by the item trigger, before any cache cascade can run.
CREATE VIEW mail_backup_before_change AS
    SELECT f.run_id,m.id AS original_id,m.folder_id,m.uid_validity AS generation,m.uid,
           coalesce(v.position_version,0) AS position_version,coalesce(v.content_version,0) AS content_version,
           d.original_at,d.basis,
           CASE WHEN f.since IS NOT NULL AND d.original_at IS NULL THEN 'unknown' ELSE 'queued' END AS initial_state
    FROM messages m JOIN mail_backup_unvisited f ON f.folder_id=m.folder_id AND f.account_id=m.account_id
        AND f.mailbox_source_id=m.mailbox_source_id
    LEFT JOIN message_versions v ON v.message_id=m.id
    LEFT JOIN message_original_dates d ON d.message_id=m.id
    WHERE m.remote_state='present' AND (m.uid_validity,m.uid)>(f.generation,f.uid)
      AND (f.since IS NULL OR d.original_at IS NULL OR d.original_at>=f.since)
      AND NOT EXISTS(SELECT 1 FROM mail_backup_scan_changes z WHERE z.run_id=f.run_id AND z.folder_id=m.folder_id
          AND z.generation=m.uid_validity AND z.uid=m.uid);

CREATE TRIGGER mail_backup_freeze_delete BEFORE DELETE ON messages
WHEN EXISTS(SELECT 1 FROM mail_backup_run_folders WHERE folder_id=OLD.folder_id AND done=0)
BEGIN
    INSERT INTO mail_backup_items(id,run_id,original_id,folder_id,generation,uid,position_version,content_version,original_at,time_basis,current_id,state)
    SELECT lower(hex(randomblob(16))),run_id,original_id,folder_id,generation,uid,position_version,content_version,original_at,basis,original_id,initial_state FROM mail_backup_before_change
    WHERE original_id=OLD.id ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER mail_backup_freeze_move BEFORE UPDATE OF folder_id,uid_validity,uid,remote_state ON messages
WHEN (OLD.folder_id,OLD.uid_validity,OLD.uid,OLD.remote_state)<>(NEW.folder_id,NEW.uid_validity,NEW.uid,NEW.remote_state)
  AND EXISTS(SELECT 1 FROM mail_backup_run_folders WHERE folder_id IN (OLD.folder_id,NEW.folder_id) AND done=0)
BEGIN
    INSERT INTO mail_backup_items(id,run_id,original_id,folder_id,generation,uid,position_version,content_version,original_at,time_basis,current_id,state)
    SELECT lower(hex(randomblob(16))),run_id,original_id,folder_id,generation,uid,position_version,content_version,original_at,basis,original_id,initial_state
    FROM mail_backup_before_change WHERE original_id=OLD.id ON CONFLICT DO NOTHING;
    INSERT INTO mail_backup_scan_changes
    SELECT run_id,NEW.folder_id,NEW.uid_validity,NEW.uid FROM mail_backup_unvisited
    WHERE folder_id=NEW.folder_id AND account_id=NEW.account_id AND mailbox_source_id=NEW.mailbox_source_id
      AND (generation,uid)<(NEW.uid_validity,NEW.uid) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER mail_backup_finish_item AFTER UPDATE OF state ON mail_backup_items
WHEN NEW.state IN ('saved','failed','stopped') BEGIN
    DELETE FROM mail_backup_blob_holds WHERE owner_kind='item' AND owner_id=NEW.id;
END;
CREATE TRIGGER mail_backup_forget_item AFTER DELETE ON mail_backup_items BEGIN
    DELETE FROM mail_backup_blob_holds WHERE owner_kind='item' AND owner_id=OLD.id;
END;
CREATE TRIGGER mail_backup_stop_run AFTER UPDATE OF state ON mail_backup_runs WHEN NEW.state='cancelled' BEGIN
    UPDATE mail_backup_run_folders SET done=1 WHERE run_id=NEW.id AND done=0;
    DELETE FROM mail_backup_scan_changes WHERE run_id=NEW.id;
    UPDATE mail_backup_items SET state='stopped',reason=NEW.reason,lease=lease+1
    WHERE run_id=NEW.id AND state IN ('queued','working','waiting','unknown');
END;
CREATE TRIGGER mail_backup_stop_source AFTER UPDATE OF detached_at ON mail_backup_sources
WHEN NEW.detached_at IS NOT NULL BEGIN
    UPDATE mail_backup_runs SET state='cancelled',reason='sourceDetached',version=version+1
    WHERE source_id=NEW.id AND state IN ('registering','running');
END;
CREATE INDEX mail_backup_account_history ON mail_backup_sources(account_id, detached_at) WHERE detached_at IS NOT NULL;
CREATE INDEX mail_backup_failures ON mail_backup_items(run_id,id) WHERE state IN ('failed','unknown','stopped','waiting');
CREATE INDEX mail_backup_ready_in_run ON mail_backup_items(run_id,state,due_at,id);
CREATE INDEX mail_backup_item_source_position ON mail_backup_items(run_id,original_id,content_version);
CREATE TRIGGER mail_backup_link_version AFTER INSERT ON message_content_pending BEGIN
    DELETE FROM mail_backup_links WHERE message_id=NEW.message_id;
END;
CREATE TRIGGER mail_backup_freeze_eviction BEFORE DELETE ON message_bodies
WHEN OLD.is_partial=0 AND EXISTS(SELECT 1 FROM messages m JOIN mail_backup_run_folders f ON f.folder_id=m.folder_id
    WHERE m.id=OLD.message_id AND f.done=0)
BEGIN
    INSERT INTO mail_backup_items(id,run_id,original_id,folder_id,generation,uid,position_version,content_version,original_at,time_basis,current_id,state)
    SELECT lower(hex(randomblob(16))),run_id,original_id,folder_id,generation,uid,position_version,content_version,original_at,basis,original_id,initial_state
    FROM mail_backup_before_change WHERE original_id=OLD.message_id ON CONFLICT DO NOTHING;
END;

-- The mapping and its version can change before a downloaded result commits.
-- Revoke that lease even when there was no prior live backup link. Keep the
-- old hold as historical evidence if the replacement subsequently vanishes.
CREATE TRIGGER mail_backup_new_version AFTER INSERT ON message_versions
WHEN NEW.content_version>0 BEGIN
    UPDATE mail_backup_items SET current_position=NEW.position_version,current_content=NEW.content_version,
        lease=lease+1,state='queued' WHERE current_id=NEW.message_id AND state IN ('queued','working','waiting');
END;
CREATE TRIGGER mail_backup_changed_version AFTER UPDATE OF content_version ON message_versions
WHEN NEW.content_version<>OLD.content_version BEGIN
    UPDATE mail_backup_items SET current_position=NEW.position_version,current_content=NEW.content_version,
        lease=lease+1,state='queued' WHERE current_id=NEW.message_id AND state IN ('queued','working','waiting');
END;

-- Backup section: library
-- A receipt is a historical fact, not an ownership reference. Removing a
-- copy must not change the number of messages a run originally supplied.
CREATE TABLE mail_backup_receipts (
    run_id TEXT NOT NULL REFERENCES mail_backup_runs(id) ON DELETE CASCADE,
    copy_id TEXT NOT NULL,
    added INTEGER NOT NULL DEFAULT 0 CHECK(added IN (0,1)),
    PRIMARY KEY(run_id,copy_id)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER mail_backup_receipt AFTER UPDATE OF state ON mail_backup_items
WHEN NEW.state='saved' AND NEW.copy_id IS NOT NULL BEGIN
    INSERT INTO mail_backup_receipts(run_id,copy_id) VALUES (NEW.run_id,NEW.copy_id) ON CONFLICT DO NOTHING;
END;
CREATE TABLE mail_backup_index_cursor (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    last_id TEXT NOT NULL
) STRICT;
INSERT INTO mail_backup_index_cursor VALUES(1,'');

-- Backup section: lookup
-- A new Gmail number can merge an older copy into one already in this run.
CREATE INDEX mail_backup_receipt_copy ON mail_backup_receipts(copy_id);
CREATE INDEX mail_backup_source_paths ON mail_backup_memberships(source_id,folder_path,folder_id,copy_id);

-- Backup section: policy
-- Revision guards settings edits. Epoch changes only when the selection
-- changes. Pausing a selection must preserve its work and its scan cursors.
CREATE TABLE mail_backup_policies (
    source_id TEXT PRIMARY KEY REFERENCES mail_backup_sources(id),
    version INTEGER NOT NULL,
    epoch INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('enabled','paused','off')),
    since TEXT,
    time_zone TEXT,
    changed_at TEXT NOT NULL
) STRICT, WITHOUT ROWID;
CREATE TABLE mail_backup_policy_folders (
    folder_id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES mail_backup_policies(source_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_selected ON mail_backup_policy_folders(source_id,folder_id);
CREATE TABLE mail_backup_policy_requests (
    request_id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES mail_backup_policies(source_id),
    request_hash TEXT NOT NULL,
    run_id TEXT
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_actions ON mail_backup_policy_requests(source_id);
CREATE UNIQUE INDEX mail_backup_increment ON mail_backup_runs(source_id) WHERE accepting=1;
CREATE INDEX mail_backup_policy_runs ON mail_backup_runs(source_id,policy_epoch,state);
CREATE TRIGGER mail_backup_seal_run AFTER UPDATE OF state ON mail_backup_runs
WHEN NEW.state<>'running' AND NEW.accepting=1 BEGIN
    UPDATE mail_backup_runs SET accepting=0 WHERE id=NEW.id;
END;
CREATE TRIGGER mail_backup_disable_source AFTER UPDATE OF detached_at ON mail_backup_sources
WHEN NEW.detached_at IS NOT NULL BEGIN
    UPDATE mail_backup_policies SET state='off',version=version+1 WHERE source_id=NEW.id;
    DELETE FROM mail_backup_policy_folders WHERE source_id=NEW.id;
END;
CREATE TABLE mail_backup_gaps (
    source_id TEXT NOT NULL REFERENCES mail_backup_policies(source_id),
    epoch INTEGER NOT NULL,
    folder_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    reason TEXT NOT NULL,
    first_seen TEXT NOT NULL,
    last_seen TEXT NOT NULL,
    rechecked_at TEXT,
    PRIMARY KEY(source_id,epoch,folder_id,generation,reason)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_gaps_pending ON mail_backup_gaps(rechecked_at,source_id);
CREATE TABLE mail_backup_skips (
    source_id TEXT NOT NULL REFERENCES mail_backup_sources(id),
    ledger_id TEXT NOT NULL,
    observed_at TEXT NOT NULL,
    reason TEXT NOT NULL,
    original_at TEXT,
    PRIMARY KEY(source_id,ledger_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_skip_ledger ON mail_backup_skips(ledger_id);
CREATE TRIGGER mail_backup_skip_resolved AFTER UPDATE OF message_id ON pop3_uidl_state
WHEN NEW.message_id IS NOT NULL BEGIN
    DELETE FROM mail_backup_skips WHERE ledger_id=NEW.id;
END;
-- A policy refers to stable folder IDs only. Never adopt a new folder with
-- a matching name when its predecessor is removed or invalidated.
CREATE TRIGGER mail_backup_lost_folder BEFORE DELETE ON folders
WHEN EXISTS(SELECT 1 FROM mail_backup_policy_folders WHERE folder_id=OLD.id) BEGIN
    INSERT INTO mail_backup_gaps(source_id,epoch,folder_id,generation,reason,first_seen,last_seen)
    SELECT p.source_id,p.epoch,OLD.id,-1,'folderRemoved',CURRENT_TIMESTAMP,CURRENT_TIMESTAMP
    FROM mail_backup_policy_folders f JOIN mail_backup_policies p USING(source_id)
    WHERE f.folder_id=OLD.id AND p.state<>'off'
    ON CONFLICT DO UPDATE SET last_seen=excluded.last_seen,rechecked_at=NULL;
END;
CREATE TRIGGER mail_backup_new_generation BEFORE UPDATE OF uid_validity ON folder_sync_cursors
WHEN OLD.uid_validity<>NEW.uid_validity AND EXISTS(
    SELECT 1 FROM mail_backup_policy_folders WHERE folder_id=OLD.folder_id) BEGIN
    INSERT INTO mail_backup_gaps(source_id,epoch,folder_id,generation,reason,first_seen,last_seen)
    SELECT p.source_id,p.epoch,OLD.folder_id,OLD.uid_validity,'generationChanged',CURRENT_TIMESTAMP,CURRENT_TIMESTAMP
    FROM mail_backup_policy_folders f JOIN mail_backup_policies p USING(source_id)
    WHERE f.folder_id=OLD.folder_id AND p.state<>'off'
    ON CONFLICT DO UPDATE SET last_seen=excluded.last_seen,rechecked_at=NULL;
END;
-- POP3 moves to local folders do not pass through remote reconciliation.
CREATE TRIGGER mail_backup_leave_inbox AFTER UPDATE OF folder_id ON messages
WHEN NEW.folder_id<>OLD.folder_id AND EXISTS(
    SELECT 1 FROM mail_backup_policy_folders f JOIN mail_backup_sources s ON s.id=f.source_id
    WHERE f.folder_id=OLD.folder_id AND s.backend='pop3') BEGIN
    UPDATE mail_backup_items SET state='stopped',reason='outsideSelection',lease=lease+1
    WHERE current_id=NEW.id AND state IN ('queued','working','waiting','unknown')
      AND run_id IN (SELECT id FROM mail_backup_runs WHERE policy_epoch IS NOT NULL
          AND source_id=(SELECT source_id FROM mail_backup_policy_folders WHERE folder_id=OLD.folder_id));
END;

-- Backup section: scheduler
-- Recent arrivals share a bounded streak across worker slots. Backfilled
-- headers keep their original date and never acquire arrival priority.
CREATE INDEX mail_backup_order ON mail_backup_items(state,recent,original_at DESC,id);
CREATE INDEX mail_backup_active_slot ON mail_backup_items(state,run_id) WHERE state='working';
CREATE TRIGGER mail_backup_recent_arrival AFTER INSERT ON mail_backup_items
WHEN NEW.state='queued' AND NEW.original_at IS NOT NULL AND EXISTS(
    SELECT 1 FROM mail_backup_runs r WHERE r.id=NEW.run_id AND r.accepting=1
        AND julianday(NEW.original_at) BETWEEN julianday(r.created_at)-1 AND julianday(r.created_at)+1) BEGIN
    UPDATE mail_backup_items SET recent=1 WHERE id=NEW.id;
END;
CREATE TABLE mail_backup_scheduler (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    recent_streak INTEGER NOT NULL DEFAULT 0,
    write_retry_at TEXT NOT NULL DEFAULT ''
) STRICT;
INSERT INTO mail_backup_scheduler(singleton) VALUES(1);
CREATE TABLE mail_backup_limits (
    account_id TEXT NOT NULL,
    mailbox_source_id TEXT NOT NULL,
    retry_at TEXT NOT NULL,
    reason TEXT NOT NULL,
    PRIMARY KEY(account_id,mailbox_source_id,reason)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_limit_due ON mail_backup_limits(retry_at);
-- An authentication refusal blocks downloads for this mailbox only. A new
-- connection revision allows another attempt but cannot clear a rate limit.
CREATE TRIGGER mail_backup_credential_change AFTER UPDATE OF revision ON accounts
WHEN NEW.revision<>OLD.revision AND EXISTS(SELECT 1 FROM mail_backup_limits
    WHERE account_id=NEW.id AND mailbox_source_id=NEW.mailbox_source_id AND reason='authentication') BEGIN
    DELETE FROM mail_backup_limits WHERE account_id=NEW.id AND mailbox_source_id=NEW.mailbox_source_id AND reason='authentication';
    UPDATE mail_backup_items SET due_at='' WHERE state='waiting' AND reason='authentication' AND run_id IN
        (SELECT r.id FROM mail_backup_runs r JOIN mail_backup_sources s ON s.id=r.source_id
            WHERE s.account_id=NEW.id AND s.mailbox_source_id=NEW.mailbox_source_id AND s.detached_at IS NULL);
END;
CREATE TRIGGER mail_backup_detach_limits AFTER UPDATE OF detached_at ON mail_backup_sources
WHEN NEW.detached_at IS NOT NULL BEGIN
    DELETE FROM mail_backup_limits WHERE account_id=NEW.account_id AND mailbox_source_id=NEW.mailbox_source_id;
END;
CREATE TABLE mail_backup_summaries (
    run_id TEXT PRIMARY KEY REFERENCES mail_backup_runs(id) ON DELETE CASCADE,
    saved INTEGER NOT NULL,
    copies INTEGER NOT NULL,
    added INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_finished ON mail_backup_runs(source_id,created_at DESC,id DESC) WHERE state IN ('complete','empty') AND compacted=0;
CREATE TABLE mail_backup_review_cursor (
    folder_id TEXT PRIMARY KEY REFERENCES mail_backup_policy_folders(folder_id) ON DELETE CASCADE,
    generation INTEGER NOT NULL DEFAULT -1,
    uid INTEGER NOT NULL DEFAULT -1,
    due_at TEXT NOT NULL DEFAULT ''
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_review_due ON mail_backup_review_cursor(due_at,folder_id);
CREATE TRIGGER mail_backup_review_folder AFTER INSERT ON mail_backup_policy_folders BEGIN
    INSERT INTO mail_backup_review_cursor(folder_id) VALUES(NEW.folder_id);
END;

-- Backup section: reading
-- Shared eligibility for original-message reads, matching and window gaps.
-- No backup identifier crosses the original-message API.
CREATE VIEW mail_backup_readable AS
SELECT l.message_id,l.source_id,l.copy_id,c.version,c.raw_sha256,c.raw_size,s.version AS binding_version
FROM mail_backup_links l JOIN mail_backup_copies c ON c.id=l.copy_id AND c.source_id=l.source_id
JOIN mail_backup_sources s ON s.id=l.source_id AND s.detached_at IS NULL
JOIN messages m ON m.id=l.message_id AND m.account_id=s.account_id AND m.mailbox_source_id=s.mailbox_source_id
JOIN accounts a ON a.id=m.account_id AND a.mailbox_source_id=m.mailbox_source_id
JOIN folders f ON f.id=m.folder_id AND f.account_id=m.account_id AND f.mailbox_source_id=m.mailbox_source_id
LEFT JOIN message_versions v ON v.message_id=l.message_id
WHERE c.health='healthy' AND c.conflict_key IS NULL AND c.trashed_at IS NULL AND c.is_current=1
AND l.position_version=coalesce(v.position_version,0) AND l.content_version=coalesce(v.content_version,0)
AND m.remote_state='present' AND f.selectable=1 AND f.move_retention=0 AND f.origin='remote'
AND (m.sync_link_state='linked' OR s.backend='pop3')
AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=l.message_id)
AND NOT EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=l.message_id)
AND NOT EXISTS(SELECT 1 FROM message_moves WHERE message_id=l.message_id)
AND NOT EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=l.message_id)
AND NOT EXISTS(SELECT 1 FROM message_bodies b WHERE b.message_id=l.message_id AND b.is_partial=0
    AND (b.raw_sha256<>c.raw_sha256 OR b.raw_size<>c.raw_size));

-- Cursor invalidation for daily read-only hits. Independent from the
-- version used by account settings and from the owner's library bookmarks.
CREATE TABLE mail_backup_search_epoch (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    version INTEGER NOT NULL DEFAULT 1
) STRICT;
INSERT INTO mail_backup_search_epoch(singleton) VALUES(1);
CREATE TRIGGER mail_backup_search_link_insert AFTER INSERT ON mail_backup_links BEGIN
    UPDATE mail_backup_search_epoch SET version=version+1;
END;
CREATE TRIGGER mail_backup_search_link_delete AFTER DELETE ON mail_backup_links BEGIN
    UPDATE mail_backup_search_epoch SET version=version+1;
END;
CREATE TRIGGER mail_backup_search_link_update AFTER UPDATE ON mail_backup_links BEGIN
    UPDATE mail_backup_search_epoch SET version=version+1;
END;
CREATE TRIGGER mail_backup_search_visibility AFTER UPDATE OF health,trashed_at,is_current,conflict_key ON mail_backup_copies BEGIN
    UPDATE mail_backup_search_epoch SET version=version+1;
END;
CREATE TRIGGER mail_backup_search_removal AFTER UPDATE OF remote_state ON messages
WHEN OLD.remote_state<>NEW.remote_state AND EXISTS(SELECT 1 FROM mail_backup_links WHERE message_id=NEW.id) BEGIN
    UPDATE mail_backup_search_epoch SET version=version+1;
END;
CREATE TABLE mail_backup_damaged_caches (
    message_id TEXT PRIMARY KEY REFERENCES message_bodies(message_id) ON DELETE CASCADE,
    raw_sha256 TEXT NOT NULL,
    content_version INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_damage_by_digest ON mail_backup_damaged_caches(raw_sha256);

-- Backup section: destinations
-- Choosing a collection never transfers a delivery or an automatic policy.
CREATE TABLE mail_backup_choices (
    request_id TEXT PRIMARY KEY,
    request_hash TEXT NOT NULL,
    source_id TEXT NOT NULL UNIQUE REFERENCES mail_backup_sources(id)
) STRICT;

-- Backup section: cleanup
-- Preview ids are opaque and scoped to the owner's session. A confirmed
-- manifest outlives the session so the server can resume it after a crash.
CREATE TABLE mail_backup_cleanups (
    id TEXT PRIMARY KEY,
    session_tag TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    selection TEXT NOT NULL CHECK(json_valid(selection)),
    snapshot TEXT NOT NULL CHECK(json_valid(snapshot)),
    state TEXT NOT NULL CHECK(state IN ('building','ready','running','done')),
    decision TEXT,
    confirmed_at TEXT,
    completed_at TEXT,
    summary TEXT CHECK(json_valid(summary)),
    selected INTEGER NOT NULL DEFAULT 0,
    version INTEGER NOT NULL DEFAULT 1,
    restoring INTEGER NOT NULL DEFAULT 0,
    restore_cursor TEXT NOT NULL DEFAULT '',
    released_bytes INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE UNIQUE INDEX mail_backup_cleanup_active ON mail_backup_cleanups(state) WHERE state='running';
CREATE INDEX mail_backup_cleanup_expired ON mail_backup_cleanups(expires_at) WHERE state IN ('ready','building');
CREATE INDEX mail_backup_cleanup_history ON mail_backup_cleanups(confirmed_at DESC,id DESC) WHERE confirmed_at IS NOT NULL;

-- No FK to a copy. Removing, merging or restoring a copy must never
-- silently remove an entry from an already confirmed operation.
CREATE TABLE mail_backup_cleanup_items (
    batch_id TEXT NOT NULL REFERENCES mail_backup_cleanups(id) ON DELETE CASCADE,
    copy_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    risk INTEGER NOT NULL CHECK(risk IN (1,2,4)),
    proof TEXT NOT NULL,
    covered INTEGER NOT NULL,
    size INTEGER NOT NULL,
    result TEXT,
    trash_version INTEGER,
    PRIMARY KEY(batch_id,copy_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_cleanup_pending ON mail_backup_cleanup_items(batch_id,copy_id) WHERE result IS NULL;

-- The order changes only when a cleanup finishes. A registration scan can
-- encounter a previously unseen delivery long after the cleanup commits.
CREATE TABLE mail_backup_cleanup_order (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    epoch INTEGER NOT NULL DEFAULT 0
) STRICT;
INSERT INTO mail_backup_cleanup_order(singleton) VALUES(1);
CREATE TRIGGER mail_backup_accept_order AFTER INSERT ON mail_backup_runs BEGIN
    UPDATE mail_backup_runs SET cleanup_epoch=(SELECT epoch FROM mail_backup_cleanup_order WHERE singleton=1) WHERE id=NEW.id;
END;
CREATE TABLE mail_backup_fences (
    source_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('delivery','object')),
    identity TEXT NOT NULL,
    content_version INTEGER NOT NULL,
    epoch INTEGER NOT NULL,
    PRIMARY KEY(source_id,kind,identity,content_version)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_fence_expiry ON mail_backup_fences(epoch,source_id);
CREATE INDEX mail_backup_live_epochs ON mail_backup_runs(source_id,cleanup_epoch) WHERE state IN ('registering','running','partial');
CREATE INDEX mail_backup_original_work ON mail_backup_items(original_id,content_version) WHERE state IN ('queued','waiting','working','unknown','failed');

-- Backup section: trash
-- The link snapshot is historical evidence, never a live original-message
-- read capability. The original mailbox may already be gone at restore time.
CREATE TABLE mail_backup_trash_links (
    copy_id TEXT NOT NULL REFERENCES mail_backup_copies(id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    position_version INTEGER NOT NULL,
    content_version INTEGER NOT NULL,
    folder_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    uid INTEGER NOT NULL,
    invalidated_at TEXT NOT NULL DEFAULT '',
    PRIMARY KEY(copy_id,message_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_trash_message ON mail_backup_trash_links(message_id,copy_id);
CREATE INDEX mail_backup_batch ON mail_backup_copies(trash_batch_id,id) WHERE trash_batch_id IS NOT NULL;
CREATE TABLE mail_backup_restore_requests (
    request_id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL REFERENCES mail_backup_cleanups(id),
    version INTEGER NOT NULL,
    session_tag TEXT NOT NULL
) STRICT;
CREATE INDEX mail_backup_restore_batch ON mail_backup_restore_requests(batch_id);
CREATE INDEX mail_backup_restore_pending ON mail_backup_cleanup_items(batch_id,copy_id) WHERE result IN ('trashed','conflict');

-- Backup section: expiration
-- Never infer remote presence from age, a delta token or a folder count.
CREATE TABLE mail_backup_retention (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    version INTEGER NOT NULL DEFAULT 1,
    days INTEGER NOT NULL DEFAULT 0 CHECK(days IN (0,7,30,90)),
    effective_at TEXT NOT NULL,
    next_local_check TEXT NOT NULL DEFAULT '',
    local_time TEXT NOT NULL DEFAULT '',
    local_id TEXT NOT NULL DEFAULT ''
) STRICT;
INSERT INTO mail_backup_retention(singleton,effective_at) VALUES(1,strftime('%Y-%m-%dT%H:%M:%fZ','now'));
CREATE TABLE mail_backup_retention_previews (
    id TEXT PRIMARY KEY,
    session_tag TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    impact TEXT NOT NULL,
    result TEXT
) STRICT;
CREATE INDEX mail_backup_retention_deadline ON mail_backup_retention_previews(expires_at) WHERE result IS NULL;
CREATE TABLE mail_backup_reclaims (
    raw_sha256 TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL REFERENCES mail_backup_cleanups(id)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_reclaim_batch ON mail_backup_reclaims(batch_id);
CREATE INDEX mail_backup_trash_position ON mail_backup_trash_links(folder_id,generation,uid);
CREATE TABLE mail_backup_expiry_evidence (
    copy_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    batch_id TEXT NOT NULL,
    source_id TEXT NOT NULL,
    copy_version INTEGER NOT NULL,
    binding_version INTEGER NOT NULL,
    retention_version INTEGER NOT NULL,
    started_at TEXT NOT NULL,
    position_version INTEGER NOT NULL,
    content_version INTEGER NOT NULL,
    item_id TEXT NOT NULL,
    change_key TEXT NOT NULL,
    PRIMARY KEY(copy_id,message_id),
    FOREIGN KEY(copy_id,message_id) REFERENCES mail_backup_trash_links(copy_id,message_id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_proof_order ON mail_backup_expiry_evidence(started_at,copy_id);

-- A position which became unsafe and returned to normal requires a fresh
-- observation. This also revokes a request still waiting for the provider.
CREATE TRIGGER mail_backup_invalidate_position AFTER UPDATE OF remote_state,folder_id,uid_validity,uid,sync_link_state,flags ON messages
WHEN (OLD.remote_state,OLD.folder_id,OLD.uid_validity,OLD.uid,OLD.sync_link_state)<>(NEW.remote_state,NEW.folder_id,NEW.uid_validity,NEW.uid,NEW.sync_link_state)
    OR (OLD.flags<>NEW.flags AND (instr(lower(OLD.flags),'\deleted') OR instr(lower(NEW.flags),'\deleted')))
BEGIN
    UPDATE mail_backup_trash_links SET invalidated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE message_id=OLD.id;
END;
CREATE TRIGGER mail_backup_invalidate_role AFTER UPDATE OF role,selectable,move_retention ON folders
WHEN (OLD.role,OLD.selectable,OLD.move_retention)<>(NEW.role,NEW.selectable,NEW.move_retention) BEGIN
    UPDATE mail_backup_trash_links SET invalidated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE folder_id=OLD.id;
END;
CREATE TRIGGER mail_backup_invalidate_message_moves AFTER INSERT ON message_moves BEGIN
    UPDATE mail_backup_trash_links SET invalidated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE message_id=NEW.message_id;
END;
CREATE TRIGGER mail_backup_invalidate_message_deletions AFTER INSERT ON message_deletions BEGIN
    UPDATE mail_backup_trash_links SET invalidated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE message_id=NEW.message_id;
END;
CREATE TRIGGER mail_backup_invalidate_message_move_resolutions AFTER INSERT ON message_move_resolutions BEGIN
    UPDATE mail_backup_trash_links SET invalidated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE message_id=NEW.message_id;
END;
CREATE TRIGGER mail_backup_invalidate_message_content_pending AFTER INSERT ON message_content_pending BEGIN
    UPDATE mail_backup_trash_links SET invalidated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE message_id=NEW.message_id;
END;
CREATE TRIGGER mail_backup_invalidate_number AFTER UPDATE OF conflicted ON message_provider_identities WHEN NEW.conflicted=1 BEGIN
    UPDATE mail_backup_trash_links SET invalidated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE message_id=NEW.message_id;
END;
CREATE TRIGGER mail_backup_invalidate_generation_update AFTER UPDATE OF uid_validity ON folder_sync_cursors
WHEN OLD.uid_validity<>NEW.uid_validity BEGIN
    UPDATE mail_backup_trash_links SET invalidated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE folder_id=OLD.folder_id;
END;
CREATE TRIGGER mail_backup_invalidate_generation_delete AFTER DELETE ON folder_sync_cursors
BEGIN
    UPDATE mail_backup_trash_links SET invalidated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE folder_id=OLD.folder_id;
END;

-- A later retirement (including a newly acquired ordinary owner) supersedes
-- attribution to an earlier cleanup even if no sweep ran in between.
CREATE TRIGGER mail_backup_reclaim_superseded AFTER INSERT ON blob_retirements BEGIN
    DELETE FROM mail_backup_reclaims WHERE raw_sha256=NEW.raw_sha256;
END;

-- Backup section: held originals
-- A verified landing changes the position, not necessarily the content.
-- Preserve the first complete original and remember contradictory bytes
-- even after the reading cache disappears or the worker restarts.
CREATE TRIGGER mail_backup_hold_new_body AFTER UPDATE OF body_state ON messages
WHEN NEW.body_state='ready' AND EXISTS(SELECT 1 FROM mail_backup_items
    WHERE current_id=NEW.id AND state IN ('queued','waiting','working')) BEGIN
    INSERT INTO mail_backup_blob_holds(owner_kind,owner_id,source_id,raw_sha256,raw_size,disputed)
    SELECT 'item',i.id,r.source_id,b.raw_sha256,b.raw_size,0
    FROM mail_backup_items i JOIN mail_backup_runs r ON r.id=i.run_id
    JOIN mail_backup_sources s ON s.id=r.source_id
    JOIN message_bodies b ON b.message_id=i.current_id
    LEFT JOIN message_versions v ON v.message_id=i.current_id
    WHERE i.current_id=NEW.id AND i.state IN ('queued','waiting','working')
      AND i.content_version=coalesce(v.content_version,0)
      AND coalesce(i.current_content,i.content_version)=i.content_version
      AND coalesce(i.current_position,i.position_version)=coalesce(v.position_version,0)
      AND s.account_id=NEW.account_id AND s.mailbox_source_id=NEW.mailbox_source_id AND s.detached_at IS NULL
      AND b.is_partial=0 AND b.raw_size>0 AND length(b.raw_sha256)=64 AND b.raw_sha256 NOT GLOB '*[^0-9a-f]*'
      AND NOT EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=NEW.id)
      AND NOT EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=NEW.id)
      AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=NEW.id)
    ON CONFLICT(owner_kind,owner_id) DO UPDATE SET disputed=1
    WHERE mail_backup_blob_holds.raw_sha256<>excluded.raw_sha256 OR mail_backup_blob_holds.raw_size<>excluded.raw_size;
END;

-- Backup section: move conflicts
-- A confirmed move can fold two incompatible deliveries into one live
-- row. This is a veto, never a file reference or a read capability. A
-- later task may keep its own complete cache as disputed history only if
-- those bytes were independently observed on the surviving delivery.
CREATE TABLE mail_backup_move_conflicts (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE ON UPDATE CASCADE,
    source_id TEXT NOT NULL REFERENCES mail_backup_sources(id),
    content_version INTEGER NOT NULL,
    prior_sha256 TEXT,
    prior_size INTEGER,
    CHECK ((prior_sha256 IS NULL) = (prior_size IS NULL))
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_move_conflicts_by_source ON mail_backup_move_conflicts(source_id);

CREATE TRIGGER mail_backup_hold_item AFTER INSERT ON mail_backup_items WHEN NEW.state='queued'
BEGIN
    INSERT INTO mail_backup_blob_holds(owner_kind,owner_id,source_id,raw_sha256,raw_size,disputed)
    SELECT 'item',NEW.id,r.source_id,b.raw_sha256,b.raw_size,x.message_id IS NOT NULL
    FROM message_bodies b JOIN messages m ON m.id=b.message_id
    JOIN mail_backup_runs r ON r.id=NEW.run_id JOIN mail_backup_sources s ON s.id=r.source_id
    LEFT JOIN mail_backup_move_conflicts x ON x.message_id=m.id AND x.source_id=s.id AND x.content_version=NEW.content_version
    WHERE b.message_id=NEW.original_id AND b.is_partial=0 AND m.body_state='ready'
      AND (x.message_id IS NULL OR (x.prior_sha256=b.raw_sha256 AND x.prior_size=b.raw_size))
      AND m.account_id=s.account_id AND m.mailbox_source_id=s.mailbox_source_id
      AND m.id NOT IN (SELECT message_id FROM message_content_pending)
      AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
      AND m.id NOT IN (SELECT message_id FROM message_deletions)
      AND b.raw_size>0 AND length(b.raw_sha256)=64 AND b.raw_sha256 NOT GLOB '*[^0-9a-f]*';
    UPDATE mail_backup_items SET state='failed',reason='conflict'
    WHERE id=NEW.id AND EXISTS(SELECT 1 FROM mail_backup_move_conflicts x JOIN mail_backup_runs r ON r.source_id=x.source_id
        WHERE x.message_id=NEW.original_id AND x.content_version=NEW.content_version AND r.id=NEW.run_id)
      AND NOT EXISTS(SELECT 1 FROM mail_backup_blob_holds WHERE owner_kind='item' AND owner_id=NEW.id);
END;

-- Backup section: move receipts
-- A verified IMAP receipt may consume a destination whose backup is in
-- trash. Keep the historical delivery mapping until that snapshot is gone.
-- This cannot publish a live link, lend a file, or authorize expiration.
CREATE TABLE mail_backup_restore_moves (
    copy_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    survivor_id TEXT NOT NULL,
    content_version INTEGER NOT NULL,
    position_version INTEGER NOT NULL,
    folder_path TEXT NOT NULL,
    -- A receipt for both sides survives restoration in either order.
    source_confirmed INTEGER,
    PRIMARY KEY (copy_id,message_id),
    FOREIGN KEY (copy_id,message_id) REFERENCES mail_backup_trash_links(copy_id,message_id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

CREATE INDEX mail_backup_restore_destination ON mail_backup_restore_moves(survivor_id,content_version);

-- A failed item released its last hold. A retry does not run the insertion
-- trigger. Never let the surviving cache replace that original on retry.
CREATE TRIGGER mail_backup_disputed_retry AFTER UPDATE OF state ON mail_backup_items
WHEN OLD.state='failed' AND NEW.state='queued' AND EXISTS (
    SELECT 1 FROM mail_backup_move_conflicts x JOIN mail_backup_runs r ON r.source_id=x.source_id
    WHERE x.message_id=NEW.current_id AND x.content_version=coalesce(NEW.current_content,NEW.content_version)
      AND r.id=NEW.run_id
) BEGIN
    UPDATE mail_backup_items SET state='failed',reason='conflict' WHERE id=NEW.id;
END;

-- Backup section: move originals
-- A receipt can outlive a trash snapshot, a live link and both caches.
-- Keep a comparison value, not a file reference or a read/cleanup grant.
CREATE TABLE mail_backup_move_originals (
    survivor_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE ON UPDATE CASCADE,
    source_id TEXT NOT NULL REFERENCES mail_backup_sources(id),
    content_version INTEGER NOT NULL,
    position_version INTEGER NOT NULL,
    target_id TEXT NOT NULL,
    target_content INTEGER NOT NULL,
    target_position INTEGER NOT NULL,
    folder_id TEXT NOT NULL,
    folder_path TEXT NOT NULL,
    generation INTEGER NOT NULL,
    uid INTEGER NOT NULL,
    known_side TEXT NOT NULL CHECK (known_side IN ('source','target','both')),
    raw_sha256 TEXT NOT NULL,
    raw_size INTEGER NOT NULL,
    PRIMARY KEY (survivor_id,source_id,content_version,position_version)
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_move_originals_source ON mail_backup_move_originals(source_id);

-- Backup section: held positions
-- A move or deletion can remove the live evidence before the owner of a
-- disputed original finishes. Freeze the old coordinate for that hold only.
CREATE TABLE mail_backup_held_positions (
    owner_kind TEXT NOT NULL CHECK(owner_kind='item'),
    owner_id TEXT NOT NULL,
    target_id TEXT NOT NULL,
    target_content INTEGER NOT NULL,
    target_position INTEGER NOT NULL,
    folder_id TEXT NOT NULL,
    folder_path TEXT NOT NULL,
    generation INTEGER NOT NULL,
    uid INTEGER NOT NULL,
    raw_sha256 TEXT NOT NULL,
    raw_size INTEGER NOT NULL,
    PRIMARY KEY(owner_kind,owner_id),
    FOREIGN KEY(owner_kind,owner_id) REFERENCES mail_backup_blob_holds(owner_kind,owner_id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

-- Start at the exact item on insertion and at the sparse conflict set on
-- upgrade. An unrelated version or another delivery cannot issue a grant.
CREATE VIEW mail_backup_disputed_targets AS
    SELECT h.owner_kind,h.owner_id,x.target_id,x.target_content,x.target_position,x.folder_id,x.folder_path,
        x.generation,x.uid,h.raw_sha256,h.raw_size
    FROM mail_backup_move_conflicts f JOIN mail_backup_items i ON i.current_id=f.message_id
      AND coalesce(i.current_content,i.content_version)=f.content_version AND i.content_version=f.content_version
    JOIN mail_backup_blob_holds h ON h.owner_kind='item' AND h.owner_id=i.id AND h.source_id=f.source_id
      AND h.disputed=1
    JOIN mail_backup_move_originals x ON x.survivor_id=f.message_id AND x.source_id=f.source_id
      AND x.content_version=f.content_version AND (x.raw_sha256,x.raw_size)<>(f.prior_sha256,f.prior_size)
      AND ((x.known_side='source' AND (h.raw_sha256,h.raw_size)=(f.prior_sha256,f.prior_size))
        OR (x.known_side='target' AND (h.raw_sha256,h.raw_size)=(x.raw_sha256,x.raw_size)))
    WHERE i.state IN ('queued','working','waiting') AND x.position_version=(
        SELECT max(z.position_version) FROM mail_backup_move_originals z WHERE z.survivor_id=f.message_id
        AND z.source_id=f.source_id AND z.content_version=f.content_version
        AND z.position_version<=coalesce(i.current_position,i.position_version));

CREATE TRIGGER mail_backup_freeze_disputed_insert AFTER INSERT ON mail_backup_blob_holds
WHEN NEW.owner_kind='item' AND NEW.disputed=1 BEGIN
    INSERT INTO mail_backup_held_positions SELECT * FROM mail_backup_disputed_targets
        WHERE owner_id=NEW.owner_id ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER mail_backup_freeze_disputed_update AFTER UPDATE OF disputed ON mail_backup_blob_holds
WHEN NEW.owner_kind='item' AND NEW.disputed=1 BEGIN
    INSERT INTO mail_backup_held_positions SELECT * FROM mail_backup_disputed_targets
        WHERE owner_id=NEW.owner_id ON CONFLICT DO NOTHING;
END;

-- Backup section: delivery fences
-- A disputed hold can outlive its live row. Fence the coordinate that
-- will be published, not the ambiguous id left after absorbing a target.
CREATE INDEX mail_backup_held_target ON mail_backup_held_positions(target_id,target_content,owner_id);
CREATE INDEX mail_backup_absorbed_target ON mail_backup_move_originals(target_id,target_content,survivor_id);

-- Revoke a transferred claim only on proven target-side contradiction.
CREATE VIEW mail_backup_inherited_claims AS
    SELECT x.survivor_id,x.source_id,x.content_version,c.id AS copy_id,x.target_id,x.target_content,
        x.target_position,x.folder_id,x.generation,x.uid
    FROM mail_backup_move_conflicts f CROSS JOIN mail_backup_move_originals x ON f.message_id=x.survivor_id
        AND f.source_id=x.source_id AND f.content_version=x.content_version
    CROSS JOIN mail_backup_memberships h ON h.source_id=x.source_id AND h.original_id=x.survivor_id AND h.content_version=x.content_version
    CROSS JOIN mail_backup_copies c ON c.id=h.copy_id AND (c.raw_sha256,c.raw_size)=(x.raw_sha256,x.raw_size)
    WHERE x.known_side='target' AND (f.prior_sha256,f.prior_size)<>(x.raw_sha256,x.raw_size)
      AND (c.trashed_at IS NOT NULL OR NOT EXISTS(SELECT 1 FROM mail_backup_deliveries d
          WHERE d.source_id=x.source_id AND d.original_id=x.target_id AND d.content_version=x.target_content AND d.copy_id<>c.id))
      AND (h.folder_id,h.generation,h.uid)=(SELECT p.folder_id,p.generation,p.uid FROM mail_backup_memberships p
          WHERE p.copy_id=c.id AND p.original_id=x.survivor_id AND p.content_version=x.content_version LIMIT 1);
CREATE TRIGGER mail_backup_return_target INSTEAD OF DELETE ON mail_backup_inherited_claims BEGIN
    INSERT INTO mail_backup_memberships(copy_id,source_id,original_id,folder_id,folder_path,generation,uid,position_version,content_version)
        SELECT copy_id,source_id,OLD.target_id,folder_id,folder_path,generation,uid,
            CASE WHEN (folder_id,generation,uid)=(OLD.folder_id,OLD.generation,OLD.uid)
                THEN OLD.target_position ELSE position_version END,OLD.target_content
        FROM mail_backup_memberships WHERE copy_id=OLD.copy_id AND original_id=OLD.survivor_id
            AND content_version=OLD.content_version ON CONFLICT DO NOTHING;
    UPDATE mail_backup_copies SET original_id=OLD.target_id,content_version=OLD.target_content
        WHERE id=OLD.copy_id AND original_id=OLD.survivor_id AND content_version=OLD.content_version;
    DELETE FROM mail_backup_memberships WHERE copy_id=OLD.copy_id AND original_id=OLD.survivor_id AND content_version=OLD.content_version;
    DELETE FROM mail_backup_deliveries WHERE copy_id=OLD.copy_id AND original_id=OLD.survivor_id AND content_version=OLD.content_version;
END;

-- Backup section: held moves
-- Deleting a live message also deletes its move receipts. Retain just the
-- matching target ids for accepted work which independently holds the bytes.
-- These aliases do not grant access to the original and cannot survive the hold.
CREATE TABLE mail_backup_held_moves (
    owner_kind TEXT NOT NULL CHECK(owner_kind='item'),
    owner_id TEXT NOT NULL,
    target_id TEXT NOT NULL,
    target_content INTEGER NOT NULL,
    PRIMARY KEY(owner_kind,owner_id,target_id,target_content),
    FOREIGN KEY(owner_kind,owner_id) REFERENCES mail_backup_blob_holds(owner_kind,owner_id) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX mail_backup_held_moves_target ON mail_backup_held_moves(target_id,target_content,owner_id);

-- Runs after the BEFORE DELETE registration on messages. A missing receipt
-- in an older profile cannot be inferred from paths or identical bytes.
CREATE TRIGGER mail_backup_keep_held_move BEFORE DELETE ON mail_backup_move_originals
WHEN OLD.known_side IN ('target','both') BEGIN
    INSERT INTO mail_backup_held_moves(owner_kind,owner_id,target_id,target_content)
        SELECT h.owner_kind,h.owner_id,OLD.target_id,OLD.target_content
        FROM mail_backup_items i CROSS JOIN mail_backup_blob_holds h ON h.owner_kind='item' AND h.owner_id=i.id
        WHERE i.current_id=OLD.survivor_id AND i.state IN ('queued','waiting','working')
          AND coalesce(i.current_content,i.content_version)=OLD.content_version AND i.content_version=OLD.content_version
          AND h.source_id=OLD.source_id AND h.disputed=0 AND (h.raw_sha256,h.raw_size)=(OLD.raw_sha256,OLD.raw_size)
        ON CONFLICT DO NOTHING;
END;

-- An undisputed transferred original is still the same delivery. Either
-- id can fence the old task. A disputed coordinate remains independent.
CREATE VIEW mail_backup_blocked AS
    SELECT i.id FROM mail_backup_items i JOIN mail_backup_runs r ON r.id=i.run_id
    LEFT JOIN mail_backup_held_positions h ON h.owner_kind='item' AND h.owner_id=i.id
    WHERE CASE WHEN h.owner_id IS NOT NULL THEN EXISTS(
        SELECT 1 FROM mail_backup_fences f WHERE f.source_id=r.source_id AND f.kind='delivery'
        AND f.identity=h.target_id AND f.content_version=h.target_content AND f.epoch>=r.cleanup_epoch)
    ELSE
      EXISTS(SELECT 1 FROM mail_backup_fences f WHERE f.source_id=r.source_id AND f.kind='delivery'
        AND f.identity=i.original_id AND f.content_version=i.content_version AND f.epoch>=r.cleanup_epoch)
      OR EXISTS(SELECT 1 FROM mail_backup_held_moves a CROSS JOIN mail_backup_fences f
          ON f.source_id=r.source_id AND f.kind='delivery' AND f.identity=a.target_id
          AND f.content_version=a.target_content AND f.epoch>=r.cleanup_epoch
          WHERE a.owner_kind='item' AND a.owner_id=i.id)
      OR (NOT EXISTS(SELECT 1 FROM mail_backup_blob_holds b WHERE b.owner_kind='item' AND b.owner_id=i.id AND b.disputed=1)
      AND (EXISTS(SELECT 1 FROM mail_backup_fences f WHERE f.source_id=r.source_id AND f.kind='delivery'
        AND f.identity=i.current_id AND f.content_version=coalesce(i.current_content,i.content_version) AND f.epoch>=r.cleanup_epoch)
      OR EXISTS(SELECT 1 FROM message_provider_identities p JOIN mail_backup_fences f ON f.source_id=r.source_id
        AND f.kind='object' AND f.identity='gmail:'||p.value AND f.content_version=0 AND f.epoch>=r.cleanup_epoch
        WHERE p.message_id=i.current_id AND p.kind='gmail_message_id' AND p.conflicted=0)
      OR EXISTS(SELECT 1 FROM mail_backup_move_originals x CROSS JOIN mail_backup_fences f
          ON f.source_id=x.source_id AND f.kind='delivery' AND f.identity=x.target_id
          AND f.content_version=x.target_content AND f.epoch>=r.cleanup_epoch
        WHERE x.survivor_id=i.current_id AND x.source_id=r.source_id
          AND x.content_version=coalesce(i.current_content,i.content_version) AND x.known_side IN ('target','both')
          AND NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts k WHERE k.message_id=x.survivor_id
              AND k.source_id=x.source_id AND k.content_version=x.content_version)))) END;

-- Backup section: batch stats
-- Never enumerate old manifests or copies at startup. Only batches created
-- after upgrade have a summary, maintained in the same transaction as each page.
CREATE TABLE mail_backup_batch_stats (
    batch_id TEXT PRIMARY KEY REFERENCES mail_backup_cleanups(id) ON DELETE CASCADE,
    total INTEGER NOT NULL DEFAULT 0,
    moved INTEGER NOT NULL DEFAULT 0,
    skipped INTEGER NOT NULL DEFAULT 0,
    restored INTEGER NOT NULL DEFAULT 0,
    existing INTEGER NOT NULL DEFAULT 0,
    conflicts INTEGER NOT NULL DEFAULT 0,
    remaining INTEGER NOT NULL DEFAULT 0,
    logical_bytes INTEGER NOT NULL DEFAULT 0,
    stored_bytes INTEGER NOT NULL DEFAULT 0,
    deleted INTEGER NOT NULL DEFAULT 0,
    expired INTEGER NOT NULL DEFAULT 0,
    purged INTEGER NOT NULL DEFAULT 0
) STRICT, WITHOUT ROWID;
CREATE TABLE mail_backup_batch_blobs (
    batch_id TEXT NOT NULL REFERENCES mail_backup_batch_stats(batch_id) ON DELETE CASCADE,
    raw_sha256 TEXT NOT NULL,
    raw_size INTEGER NOT NULL,
    refs INTEGER NOT NULL,
    PRIMARY KEY(batch_id,raw_sha256)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER mail_backup_init_batch_stats AFTER INSERT ON mail_backup_cleanups BEGIN
    INSERT INTO mail_backup_batch_stats(batch_id) VALUES(NEW.id);
END;

-- Manifests are inserted pending and immutable after confirmation. Individual
-- rows are deleted only during bounded disposal of unconfirmed previews.
CREATE TRIGGER mail_backup_count_item AFTER INSERT ON mail_backup_cleanup_items BEGIN
    UPDATE mail_backup_batch_stats SET total=total+1 WHERE batch_id=NEW.batch_id;
END;
CREATE TRIGGER mail_backup_discard_item AFTER DELETE ON mail_backup_cleanup_items BEGIN
    UPDATE mail_backup_batch_stats SET total=total-1 WHERE batch_id=OLD.batch_id;
END;
CREATE TRIGGER mail_backup_count_result AFTER UPDATE OF result,trash_version ON mail_backup_cleanup_items BEGIN
    UPDATE mail_backup_batch_stats SET
        moved=moved+(NEW.trash_version IS NOT NULL)-(OLD.trash_version IS NOT NULL),
        skipped=skipped+(NEW.result IS 'skipped')-(OLD.result IS 'skipped'),
        restored=restored+(NEW.result IS 'restored')-(OLD.result IS 'restored'),
        existing=existing+(NEW.result IS 'existing')-(OLD.result IS 'existing'),
        conflicts=conflicts+(NEW.result IS 'conflict')-(OLD.result IS 'conflict'),
        remaining=remaining+(NEW.result IS 'trashed' OR NEW.result IS 'conflict')
                           -(OLD.result IS 'trashed' OR OLD.result IS 'conflict'),
        logical_bytes=logical_bytes+NEW.size*(NEW.trash_version IS NOT NULL OR NEW.result IS 'deleted')
                                   -OLD.size*(OLD.trash_version IS NOT NULL OR OLD.result IS 'deleted'),
        deleted=deleted+(NEW.result IS 'deleted')-(OLD.result IS 'deleted'),
        expired=expired+(NEW.result IS 'expired')-(OLD.result IS 'expired'),
        purged=purged+(NEW.result IS 'purged')-(OLD.result IS 'purged')
    WHERE batch_id=NEW.batch_id;
END;

-- Copies always enter trash from the live library. Only the first reference
-- to a digest and the last release change that batch's stored byte count.
CREATE TRIGGER mail_backup_batch_add AFTER UPDATE OF trash_batch_id ON mail_backup_copies
WHEN NEW.trash_batch_id IS NOT NULL AND NEW.trash_batch_id IS NOT OLD.trash_batch_id BEGIN
    INSERT INTO mail_backup_batch_blobs(batch_id,raw_sha256,raw_size,refs)
        SELECT batch_id,NEW.raw_sha256,NEW.raw_size,1 FROM mail_backup_batch_stats WHERE batch_id=NEW.trash_batch_id
        ON CONFLICT(batch_id,raw_sha256) DO UPDATE SET refs=refs+1;
END;
CREATE TRIGGER mail_backup_batch_restore AFTER UPDATE OF trash_batch_id ON mail_backup_copies
WHEN OLD.trash_batch_id IS NOT NULL AND NEW.trash_batch_id IS NOT OLD.trash_batch_id BEGIN
    UPDATE mail_backup_batch_blobs SET refs=refs-1 WHERE batch_id=OLD.trash_batch_id AND raw_sha256=OLD.raw_sha256;
END;
CREATE TRIGGER mail_backup_batch_remove AFTER DELETE ON mail_backup_copies
WHEN OLD.trash_batch_id IS NOT NULL BEGIN
    UPDATE mail_backup_batch_blobs SET refs=refs-1 WHERE batch_id=OLD.trash_batch_id AND raw_sha256=OLD.raw_sha256;
END;
CREATE TRIGGER mail_backup_batch_first AFTER INSERT ON mail_backup_batch_blobs BEGIN
    UPDATE mail_backup_batch_stats SET stored_bytes=stored_bytes+NEW.raw_size WHERE batch_id=NEW.batch_id;
END;
CREATE TRIGGER mail_backup_batch_last AFTER UPDATE OF refs ON mail_backup_batch_blobs WHEN NEW.refs=0 BEGIN
    UPDATE mail_backup_batch_stats SET stored_bytes=stored_bytes-NEW.raw_size WHERE batch_id=NEW.batch_id;
    DELETE FROM mail_backup_batch_blobs WHERE batch_id=NEW.batch_id AND raw_sha256=NEW.raw_sha256;
END;
