-- Moving to Trash on a server without MOVE is UID COPY, then \Deleted and
-- UID EXPUNGE. Record how far the copy got, so a retry never puts a second
-- copy into Trash: 0 = not sent, 1 = sent without an answer, 2 = confirmed.
ALTER TABLE message_deletions
    ADD COLUMN trash_copy INTEGER NOT NULL DEFAULT 0 CHECK (trash_copy IN (0, 1, 2));
