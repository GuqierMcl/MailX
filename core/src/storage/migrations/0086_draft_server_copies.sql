-- Mirror local drafts into the account's server Drafts folder so other mail
-- clients can see and continue them (docs/architecture/sending.md section 7).
--
-- A row follows one local draft. The triggers below keep it pending whenever
-- the draft's revision, account or sending address changes, so every host and
-- tool that edits a draft needs no special hook. The background worker only
-- talks to IMAP while the user has turned the opt-in switch on, and only when
-- `desired_revision` differs from `synced_revision`. Existing drafts are not
-- queued by the migration: the switch starts off, and turning it on queues
-- whatever drafts exist at that moment.
CREATE TABLE draft_server_copies (
    draft_id TEXT PRIMARY KEY,
    -- Account the draft currently belongs to (updated by the triggers).
    account_id TEXT NOT NULL,
    -- Latest local revision that should exist on the server; NULL once the
    -- draft is gone (deleted, blank or sent).
    desired_revision INTEGER,
    -- Revision of the server copy currently present; NULL when none.
    synced_revision INTEGER,
    -- Message-ID of the current server copy, with angle brackets.
    message_id TEXT,
    uid_validity INTEGER,
    uid INTEGER,
    -- Where the current copy lives, so a later account, source or Drafts
    -- mapping change deletes it from the folder that actually holds it.
    copy_account_id TEXT,
    copy_mailbox_source_id TEXT,
    copy_remote_name TEXT,
    -- A superseded copy still waiting to be removed from the server, with the
    -- identity of the account, mailbox source and folder that hold it.
    pending_delete_message_id TEXT,
    pending_delete_uid_validity INTEGER,
    pending_delete_uid INTEGER,
    pending_delete_account_id TEXT,
    pending_delete_mailbox_source_id TEXT,
    pending_delete_remote_name TEXT,
    -- 'failed' retries with backoff; 'blocked' is a permanent failure that
    -- waits for the draft or the account to change.
    state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'synced', 'failed', 'blocked')),
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    next_attempt_at TEXT,
    updated_at TEXT NOT NULL
) STRICT;

CREATE INDEX draft_server_copies_due ON draft_server_copies (state, next_attempt_at);

CREATE TRIGGER drafts_mirror_insert AFTER INSERT ON drafts BEGIN
    INSERT INTO draft_server_copies (draft_id, account_id, desired_revision, state, updated_at)
    VALUES (NEW.id, NEW.account_id, NEW.revision, 'pending', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
    ON CONFLICT (draft_id) DO UPDATE SET
        account_id = excluded.account_id,
        desired_revision = excluded.desired_revision,
        state = 'pending', attempts = 0, last_error = NULL, next_attempt_at = NULL,
        updated_at = excluded.updated_at;
END;

CREATE TRIGGER drafts_mirror_update AFTER UPDATE ON drafts
WHEN NEW.revision <> OLD.revision OR NEW.account_id <> OLD.account_id
     OR NEW.sender_address IS NOT OLD.sender_address
BEGIN
    INSERT INTO draft_server_copies (draft_id, account_id, desired_revision, state, updated_at)
    VALUES (NEW.id, NEW.account_id, NEW.revision, 'pending', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
    ON CONFLICT (draft_id) DO UPDATE SET
        account_id = excluded.account_id,
        desired_revision = excluded.desired_revision,
        state = 'pending', attempts = 0, last_error = NULL, next_attempt_at = NULL,
        updated_at = excluded.updated_at;
END;

CREATE TRIGGER drafts_mirror_delete AFTER DELETE ON drafts BEGIN
    UPDATE draft_server_copies
    SET desired_revision = NULL, state = 'pending', attempts = 0, last_error = NULL,
        next_attempt_at = NULL, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    WHERE draft_id = OLD.id;
END;

-- Deleting an account drops its drafts; copy identities that pointed at the
-- deleted account can no longer be cleaned up on the server and are cleared.
CREATE TRIGGER accounts_mirror_delete AFTER DELETE ON accounts BEGIN
    DELETE FROM draft_server_copies WHERE account_id = OLD.id;
    UPDATE draft_server_copies
    SET copy_account_id = NULL, copy_mailbox_source_id = NULL, copy_remote_name = NULL,
        message_id = NULL, uid_validity = NULL, uid = NULL, synced_revision = NULL,
        state = 'pending', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    WHERE copy_account_id = OLD.id;
    UPDATE draft_server_copies
    SET pending_delete_message_id = NULL, pending_delete_uid_validity = NULL,
        pending_delete_uid = NULL, pending_delete_account_id = NULL,
        pending_delete_mailbox_source_id = NULL, pending_delete_remote_name = NULL,
        updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    WHERE pending_delete_account_id = OLD.id;
END;

-- Editing an account (credentials, server, mailbox source) unblocks rows that
-- stopped after an authentication or trust failure.
CREATE TRIGGER accounts_mirror_update AFTER UPDATE ON accounts
WHEN NEW.revision <> OLD.revision
BEGIN
    UPDATE draft_server_copies
    SET state = 'pending', attempts = 0, last_error = NULL, next_attempt_at = NULL,
        updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
    WHERE account_id = OLD.id AND state IN ('failed', 'blocked');
END;

-- A mirrored draft that the server later syncs back is bookkeeping, not mail:
-- hide it from every reader and search view while keeping its UID cached so
-- the folder does not fetch it again. Only rows in a Drafts folder (or
-- carrying the \Draft flag) whose Message-ID matches a recorded copy are
-- hidden, so a Message-ID reused elsewhere is still visible.
ALTER TABLE messages ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1));
