//! The local container: an account with no server, credentials or proxy.
//!
//! Created on demand when the user first adds a local folder, not at startup,
//! so a fresh install never grows an empty account. Its structural Trash folder
//! is always present so deleting a local folder can keep mail recoverable.

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use uuid::Uuid;

use super::bodies::{BlobStore, BodyIdentity, StoredBlob};
use super::folders::role_from_text;
use super::{Storage, folder_seq};
use crate::error::{AppError, ErrorCode};
use crate::mail::{
    BodyFailureCode, DeleteFolderStrategy, Folder, FolderDeletion, FolderEmptyOutcome,
    FolderOrigin, FolderRole, PROXY_GENERATION,
};

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// The most characters a local folder name may have.
const MAX_FOLDER_NAME_CHARS: usize = 255;

/// The deepest nesting the tree walk follows before giving up. Creating a
/// folder can only point at an existing folder, so a cycle cannot be built;
/// the bound keeps a corrupted row from looping for ever.
const MAX_FOLDER_DEPTH: i64 = 32;

/// What deleting a local folder left behind: its mail is recoverable from the
/// container's Trash until the user empties it.
pub(crate) type LocalFolderDeletion = crate::mail::LocalFolderDeletion;

fn clean_folder_name(name: &str) -> Result<String, AppError> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_FOLDER_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(AppError::validation("folder.name"));
    }
    Ok(name.to_owned())
}

fn folder_from_row(row: &rusqlite::Row<'_>, account_id: &str) -> rusqlite::Result<Folder> {
    let role = role_from_text(&row.get::<_, String>(3)?);
    let selectable: bool = row.get(4)?;
    let raw_pinned_pos: Option<u32> = row.get(8)?;
    let raw_pinned_alias: Option<String> = row.get(9)?;
    let raw_hidden: bool = row.get(10)?;
    let sort_order: Option<u32> = row.get(11)?;
    let raw_keep_offline: bool = row.get(12)?;
    let pinned_position = if selectable { raw_pinned_pos } else { None };
    let pinned_alias = if pinned_position.is_some() {
        raw_pinned_alias
    } else {
        None
    };
    let hidden = role != FolderRole::Inbox && raw_hidden;
    let keep_offline = selectable && raw_keep_offline;
    Ok(Folder {
        id: row.get(0)?,
        account_id: account_id.to_owned(),
        parent_id: row.get(1)?,
        name: row.get(2)?,
        role,
        origin: FolderOrigin::Local,
        selectable,
        counts_known: true,
        unread_count: row.get(5)?,
        total_count: row.get(6)?,
        archived_count: 0,
        archived_unread_count: 0,
        snoozed_count: None,
        snoozed_unread_count: None,
        set_aside_count: None,
        set_aside_unread_count: None,
        no_inferiors: role == FolderRole::Trash,
        system_protected: false,
        virtual_summary: false,
        all_mail: false,
        server_archive_target: false,
        on_demand_sync: false,
        role_overridden: false,
        pinned_position,
        pinned_alias,
        hidden,
        sync_paused: false,
        keep_offline,
        sort_order,
    })
}

impl Storage {
    /// Returns the local container id, creating the account and its structural
    /// Trash folder when missing.
    pub(crate) fn ensure_local_account(&mut self) -> Result<String, AppError> {
        let tx = self.db.transaction()?;
        let account_id = match Storage::local_container_account(&tx)? {
            Some(id) => id,
            None => {
                let id = Uuid::new_v4().to_string();
                Storage::insert_local_container_account(&tx, &id, &now())?;
                id
            }
        };
        ensure_local_trash(&tx, &account_id)?;
        tx.commit()?;
        Ok(account_id)
    }

    /// Creates a folder in the local container (and the container itself when
    /// this is the first one). Top-level folders live directly in the
    /// container; `parent_id` nests them under another local folder. Names are
    /// unique among siblings, compared without case.
    pub(crate) fn create_local_folder(
        &mut self,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<Folder, AppError> {
        let name = clean_folder_name(name)?;
        let account_id = self.ensure_local_account()?;
        let tx = self.db.transaction()?;
        let parent = match parent_id {
            Some(parent_id) => {
                let parent_row: Option<(String, bool, String)> = tx
                    .query_row(
                        "SELECT account_id, selectable, role FROM folders
                         WHERE id = ?1 AND move_retention=0 AND origin = 'local'",
                        [parent_id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                match parent_row {
                    Some((parent_account, true, role))
                        if parent_account == account_id && role != "trash" => {}
                    Some(_) => return Err(AppError::new(ErrorCode::Validation)),
                    None => return Err(AppError::new(ErrorCode::NotFound)),
                }
                Some(parent_id.to_owned())
            }
            None => None,
        };
        ensure_unique_sibling(&tx, &account_id, parent.as_deref(), &name, None)?;
        let folder_id = Uuid::new_v4().to_string();
        let timestamp = now();
        tx.execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at, origin)
             VALUES (?1, ?2, 'local', ?3, ?4, ?5, NULL, 'other', 1, '[]', 0, 0, NULL, ?6, ?7, 'local')",
            params![
                folder_id,
                account_id,
                format!("local:{folder_id}"),
                parent,
                name,
                PROXY_GENERATION.get(),
                timestamp,
            ],
        )?;
        tx.execute(
            "INSERT INTO folder_seq (folder_id, generation, highest_uid) VALUES (?1, ?2, 0)",
            params![folder_id, PROXY_GENERATION.get()],
        )?;
        tx.commit()?;
        read_local_folder(&self.db, &folder_id)
    }

    /// Creates a top-level folder in the local container for a folder backup.
    /// When the requested name already exists among top-level local folders
    /// (case-insensitive), appends ` (2)`, ` (3)`, ... atomically inside the
    /// same transaction.
    pub(crate) fn create_backup_local_folder(
        &mut self,
        desired_name: &str,
    ) -> Result<Folder, AppError> {
        let base = sanitize_backup_folder_name(desired_name);
        let account_id = self.ensure_local_account()?;
        let tx = self.db.transaction()?;
        let name = choose_unique_backup_name(&tx, &account_id, &base)?;
        let folder_id = Uuid::new_v4().to_string();
        let timestamp = now();
        tx.execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at, origin)
             VALUES (?1, ?2, 'local', ?3, NULL, ?4, NULL, 'other', 1, '[]', 0, 0, NULL, ?5, ?6, 'local')",
            params![
                folder_id,
                account_id,
                format!("local:{folder_id}"),
                name,
                PROXY_GENERATION.get(),
                timestamp,
            ],
        )?;
        tx.execute(
            "INSERT INTO folder_seq (folder_id, generation, highest_uid) VALUES (?1, ?2, 0)",
            params![folder_id, PROXY_GENERATION.get()],
        )?;
        tx.commit()?;
        read_local_folder(&self.db, &folder_id)
    }

    /// Renames a user-created local folder. The structural Trash keeps its
    /// name; names stay unique among siblings without regard to case.
    pub(crate) fn rename_local_folder(
        &mut self,
        folder_id: &str,
        name: &str,
    ) -> Result<Folder, AppError> {
        let name = clean_folder_name(name)?;
        let tx = self.db.transaction()?;
        let folder: Option<(String, Option<String>, String)> = tx
            .query_row(
                "SELECT account_id, parent_id, role FROM folders
                 WHERE id = ?1 AND move_retention=0 AND origin = 'local'",
                [folder_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((account_id, parent, role)) = folder else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if role != "other" {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        ensure_unique_sibling(&tx, &account_id, parent.as_deref(), &name, Some(folder_id))?;
        tx.execute(
            "UPDATE folders SET name = ?2 WHERE id = ?1",
            params![folder_id, name],
        )?;
        tx.commit()?;
        read_local_folder(&self.db, folder_id)
    }

    /// Deletes a local folder and its subtree after moving every present
    /// message into the container's Trash. Message ids and bodies are kept;
    /// only emptying Trash deletes them for good. Refused for the structural
    /// Trash, for remote folders, and while a deletion or move of a message
    /// inside is already being carried out.
    pub(crate) fn delete_local_folder(
        &mut self,
        folder_id: &str,
    ) -> Result<LocalFolderDeletion, AppError> {
        let tx = self.db.transaction()?;
        let folder: Option<(String, String)> = tx
            .query_row(
                "SELECT account_id, role FROM folders WHERE id = ?1 AND move_retention=0 AND origin = 'local'",
                [folder_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((account_id, role)) = folder else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if role != "other" {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let trash: Option<String> = tx
            .query_row(
                "SELECT id FROM folders
                 WHERE account_id = ?1 AND mailbox_source_id = 'local'
                   AND origin = 'local' AND role = 'trash' AND selectable = 1
                 LIMIT 1",
                [&account_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(trash) = trash else {
            // The confirmation UI disables the entry; never drop mail on the floor.
            return Err(AppError::new(ErrorCode::Unsupported));
        };

        let subtree: Vec<String> = {
            let mut statement = tx.prepare(
                "WITH RECURSIVE sub(id, depth) AS (
                    SELECT ?1, 0
                    UNION ALL
                    SELECT f.id, sub.depth + 1 FROM folders f JOIN sub ON f.parent_id = sub.id
                    WHERE sub.depth < ?2
                 )
                 SELECT id FROM sub",
            )?;
            statement
                .query_map(params![folder_id, MAX_FOLDER_DEPTH], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };

        // A message whose move or deletion is already running has a worker
        // holding it; deleting its folder underneath would race that work.
        ensure_no_active_folder_work(&tx, &subtree)?;

        let messages: Vec<(String, bool)> = {
            let mut statement = tx.prepare(
                "SELECT m.id, m.is_read = 0 FROM messages m
                 WHERE m.folder_id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)",
            )?;
            let mut messages = Vec::new();
            for id in &subtree {
                messages.extend(
                    statement
                        .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<Result<Vec<_>, _>>()?,
                );
            }
            messages
        };

        let timestamp = now();
        let mut moved = 0u32;
        let mut moved_unread = 0u32;
        for (message_id, unread) in messages {
            // A pending deletion or move belongs to the folder being deleted:
            // drop it so the message stays visible in Trash instead of later
            // vanishing or leaving the container behind the user's back.
            tx.execute(
                "DELETE FROM message_deletions WHERE message_id = ?1",
                [&message_id],
            )?;
            let move_target: Option<String> = tx
                .query_row(
                    "SELECT target_folder_id FROM message_moves WHERE message_id = ?1",
                    [&message_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(target) = move_target {
                if unread {
                    // Scheduling the move already counted the message as unread
                    // in the target; the folder deletion takes that back.
                    tx.execute(
                        "UPDATE folders SET unread_count = MAX(0, unread_count - 1)
                         WHERE id = ?1 AND synced_at <> ''",
                        [&target],
                    )?;
                }
                tx.execute(
                    "DELETE FROM message_moves WHERE message_id = ?1",
                    [&message_id],
                )?;
            }
            let uid = folder_seq::allocate_next(&tx, &trash, PROXY_GENERATION)?;
            tx.execute(
                "UPDATE messages
                 SET folder_id = ?2, uid_validity = ?3, uid = ?4,
                     sync_link_state = CASE WHEN sync_link_state = 'linked' THEN 'detached'
                                            ELSE sync_link_state END,
                     updated_at = ?5
                 WHERE id = ?1",
                params![message_id, trash, PROXY_GENERATION.get(), uid, timestamp,],
            )?;
            moved += 1;
            if unread {
                moved_unread += 1;
            }
        }
        if moved > 0 {
            tx.execute(
                "UPDATE folders
                 SET total_count = total_count + ?2, unread_count = unread_count + ?3,
                     synced_at = ?4
                 WHERE id = ?1",
                params![trash, moved, moved_unread, timestamp],
            )?;
        }
        for id in &subtree {
            tx.execute(
                "UPDATE mail_rules SET move_to_folder_id = NULL, move_to_folder_remote_name = NULL WHERE move_to_folder_id = ?1",
                [id],
            )?;
            tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(LocalFolderDeletion {
            folder_id: folder_id.to_owned(),
            moved_messages: moved,
            trash_folder_id: trash,
        })
    }

    /// Deletes a local folder and its subtree using `strategy`:
    /// - `MoveToTrash` moves present messages into the container's Trash first.
    /// - `Permanent` retires their blobs and permanently removes the subtree.
    pub(crate) fn delete_local_folder_with_strategy(
        &mut self,
        folder_id: &str,
        strategy: DeleteFolderStrategy,
    ) -> Result<FolderDeletion, AppError> {
        let timestamp = now();
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            let folder: Option<(String, String)> = tx
                .query_row(
                    "SELECT account_id, role FROM folders WHERE id = ?1 AND move_retention=0 AND origin = 'local'",
                    [folder_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((account_id, role)) = folder else {
                return Err(AppError::new(ErrorCode::NotFound));
            };
            if role != "other" {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            let trash: Option<String> = match strategy {
                DeleteFolderStrategy::MoveToTrash => {
                    let found: Option<String> = tx
                        .query_row(
                            "SELECT id FROM folders
                             WHERE account_id = ?1 AND mailbox_source_id = 'local'
                               AND origin = 'local' AND role = 'trash' AND selectable = 1
                             LIMIT 1",
                            [&account_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    let Some(trash) = found else {
                        return Err(AppError::new(ErrorCode::Unsupported));
                    };
                    Some(trash)
                }
                DeleteFolderStrategy::Permanent => None,
            };

            let subtree = local_subtree_ids(&tx, folder_id)?;
            ensure_no_active_folder_work(&tx, &subtree)?;

            let messages = present_messages_in_subtree(&tx, &subtree)?;
            let mut moved = 0u32;
            let mut moved_unread = 0u32;

            for (message_id, unread) in messages {
                cancel_unstarted_message_work(&tx, &message_id, unread)?;
                if let Some(trash_id) = trash.as_deref() {
                    let uid = folder_seq::allocate_next(&tx, trash_id, PROXY_GENERATION)?;
                    tx.execute(
                        "UPDATE messages
                         SET folder_id = ?2, uid_validity = ?3, uid = ?4,
                             sync_link_state = CASE WHEN sync_link_state = 'linked' THEN 'detached'
                                                    ELSE sync_link_state END,
                             updated_at = ?5
                         WHERE id = ?1",
                        params![message_id, trash_id, PROXY_GENERATION.get(), uid, timestamp,],
                    )?;
                    moved += 1;
                    if unread {
                        moved_unread += 1;
                    }
                } else {
                    if let Some(sha256) = tx
                        .query_row(
                            "SELECT raw_sha256 FROM message_bodies WHERE message_id = ?1",
                            [&message_id],
                            |row| row.get::<_, String>(0),
                        )
                        .optional()?
                    {
                        super::bodies::retire_blob_hashes(
                            &tx,
                            [sha256.as_str()],
                            "local_folder_permanent_delete",
                            &timestamp,
                        )?;
                    }
                    tx.execute(
                        "DELETE FROM message_bodies WHERE message_id = ?1",
                        [&message_id],
                    )?;
                    tx.execute(
                        "DELETE FROM message_parts WHERE message_id = ?1",
                        [&message_id],
                    )?;
                    tx.execute(
                        "UPDATE messages SET remote_state = 'deleted', updated_at = ?2 WHERE id = ?1",
                        params![message_id, timestamp],
                    )?;
                    super::search_index::refresh_message(&tx, &message_id)?;
                }
            }
            if let Some(trash_id) = trash.as_deref()
                && moved > 0
            {
                tx.execute(
                    "UPDATE folders
                     SET total_count = total_count + ?2, unread_count = unread_count + ?3,
                         synced_at = ?4
                     WHERE id = ?1",
                    params![trash_id, moved, moved_unread, timestamp],
                )?;
            }
            for id in &subtree {
                tx.execute(
                    "UPDATE mail_rules SET move_to_folder_id = NULL, move_to_folder_remote_name = NULL WHERE move_to_folder_id = ?1",
                    [id],
                )?;
                tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
            }
            tx.commit()?;
            Ok(FolderDeletion {
                folder_id: folder_id.to_owned(),
                deleted_folder_ids: subtree,
                moved_messages: moved,
                trash_folder_id: trash,
            })
        })
    }

    /// Permanently empties a local Trash or Junk folder (including the local
    /// container's Trash and POP3 accounts' local Trash). Works offline.
    pub(crate) fn empty_local_folder(
        &mut self,
        folder_id: &str,
    ) -> Result<(String, FolderEmptyOutcome), AppError> {
        let timestamp = now();
        let account_id: String = self
            .db
            .query_row(
                "SELECT account_id FROM folders WHERE id = ?1 AND move_retention=0 AND origin = 'local'",
                [folder_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let pop3 = self.account_backend(&account_id)?.backend
            == crate::accounts::backend::MailBackend::Pop3;
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            let folder: Option<(String, bool)> = tx
                .query_row(
                    "SELECT role, selectable FROM folders WHERE id = ?1 AND move_retention=0 AND origin = 'local'",
                    [folder_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((role, selectable)) = folder else {
                return Err(AppError::new(ErrorCode::NotFound));
            };
            if !selectable || !matches!(role.as_str(), "trash" | "junk") {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            let scope = vec![folder_id.to_owned()];
            ensure_no_active_folder_work(&tx, &scope)?;
            let messages = present_messages_in_subtree(&tx, &scope)?;
            let mut deleted_count = 0u32;
            for (message_id, unread) in messages {
                cancel_unstarted_message_work(&tx, &message_id, unread)?;
                if let Some(sha256) = tx
                    .query_row(
                        "SELECT raw_sha256 FROM message_bodies WHERE message_id = ?1",
                        [&message_id],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
                {
                    super::bodies::retire_blob_hashes(
                        &tx,
                        [sha256.as_str()],
                        "local_folder_empty",
                        &timestamp,
                    )?;
                }
                tx.execute(
                    "DELETE FROM message_bodies WHERE message_id = ?1",
                    [&message_id],
                )?;
                tx.execute(
                    "DELETE FROM message_parts WHERE message_id = ?1",
                    [&message_id],
                )?;
                tx.execute(
                    "UPDATE messages SET remote_state = 'deleted', updated_at = ?2
                     WHERE id = ?1 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)",
                    params![message_id, timestamp],
                )?;
                if pop3 {
                    tx.execute(
                        "UPDATE messages SET sync_link_state = 'detached'
                         WHERE id = ?1 AND sync_link_state = 'linked'",
                        [&message_id],
                    )?;
                }
                super::search_index::refresh_message(&tx, &message_id)?;
                tx.execute(
                    "DELETE FROM flag_changes WHERE message_id = ?1",
                    [&message_id],
                )?;
                super::moves::clear_archive(&tx, &message_id)?;
                super::snoozes::clear_orphaned_for_message(&tx, &message_id)?;
                super::set_aside::clear_orphaned_for_message(&tx, &message_id)?;
                deleted_count += 1;
            }
            tx.execute(
                "UPDATE folders SET total_count = 0, unread_count = 0, synced_at = ?2
                 WHERE id = ?1",
                params![folder_id, timestamp],
            )?;
            tx.commit()?;
            Ok((
                account_id,
                FolderEmptyOutcome {
                    folder_id: folder_id.to_owned(),
                    deleted_count,
                },
            ))
        })
    }

    /// Copies the complete original MIME of each message into a local folder,
    /// returning the new message ids in input order. The copies are
    /// `local_only` + `authoritative` and share the source's raw body blob;
    /// the originals are untouched. The app layer fetches missing bodies first.
    pub(crate) fn copy_messages_to_local(
        &mut self,
        message_ids: &[String],
        target_folder_id: &str,
    ) -> Result<Vec<String>, AppError> {
        let mut seen = std::collections::HashSet::new();
        let sources = message_ids
            .iter()
            .filter(|id| seen.insert(*id))
            .map(|id| self.prepare_local_source(self.body_identity(id)?))
            .collect::<Result<Vec<_>, _>>()?;
        self.commit_local_copies(target_folder_id, &sources, false, || false)
            .map(|batch| batch.ids)
    }

    /// Resolve on the read pool. Never hold the write transaction while
    /// hashing, flushing a file, or waiting for another download.
    pub(crate) fn prepare_local_source(
        &self,
        identity: BodyIdentity,
    ) -> Result<CopySource, AppError> {
        if !super::bodies::current(&self.db, &identity)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let blob = self.export_message_blob(&identity.message_id)?;
        self.blobs.verify_durable(&blob)?;
        Ok(CopySource { identity, blob })
    }

    /// Manual saves are atomic. Folder jobs can skip stale selections and
    /// cancel an entire uncommitted batch without undoing earlier batches.
    pub(crate) fn commit_local_copies(
        &mut self,
        target: &str,
        sources: &[CopySource],
        skip_stale: bool,
        cancelled: impl Fn() -> bool,
    ) -> Result<CopyBatch, AppError> {
        if sources.is_empty() || sources.len() > MAX_SAVE_BATCH {
            return Err(AppError::new(ErrorCode::Validation));
        }
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let account = resolve_local_copy_target(&tx, target)?;
            let timestamp = now();
            let mut batch = CopyBatch::default();
            let mut unread = 0u32;
            for source in sources {
                if cancelled() {
                    return Ok(CopyBatch::default());
                }
                let check = source.current(&tx, &self.blobs).and_then(|unread| {
                    if source.identity.account_id == account {
                        Err(AppError::new(ErrorCode::Unsupported))
                    } else {
                        Ok(unread)
                    }
                });
                match check {
                    Ok(is_unread) => unread += u32::from(is_unread),
                    Err(e)
                        if skip_stale
                            && matches!(e.code, ErrorCode::NotFound | ErrorCode::Unsupported) =>
                    {
                        batch.skipped.push(BodyFailureCode::Stale);
                        continue;
                    }
                    Err(e) if skip_stale && e.code == ErrorCode::BodyNotCached => {
                        batch.skipped.push(BodyFailureCode::Corrupt);
                        continue;
                    }
                    Err(e) => return Err(e),
                }
                let copy = publish_local_copy(
                    &tx,
                    &account,
                    target,
                    &source.identity.message_id,
                    &timestamp,
                )?;
                source.check_copy(&tx, target, &copy)?;
                batch.ids.push(copy);
            }
            if !batch.ids.is_empty() {
                tx.execute(
                    "UPDATE folders SET total_count=total_count+?2,unread_count=unread_count+?3,synced_at=?4 WHERE id=?1",
                    params![target, i64::try_from(batch.ids.len()).map_err(|_| AppError::new(ErrorCode::Internal))?, unread, timestamp],
                )?;
            }
            if cancelled() {
                return Ok(CopyBatch::default());
            }
            tx.commit()?;
            Ok(batch)
        })
    }

    /// The role of each message's folder, in input order. Used to refuse
    /// "delete the original" for mail already in Trash, where deleting for
    /// good needs its own confirmation.
    pub(crate) fn message_folder_roles(
        &self,
        message_ids: &[String],
    ) -> Result<Vec<String>, AppError> {
        let mut roles = Vec::with_capacity(message_ids.len());
        for id in message_ids {
            roles.push(self.db.query_row(
                "SELECT f.role FROM messages m JOIN folders f ON f.id = m.folder_id
                 WHERE m.id = ?1",
                [id],
                |row| row.get(0),
            )?);
        }
        Ok(roles)
    }
}

fn local_subtree_ids(tx: &Transaction<'_>, folder_id: &str) -> Result<Vec<String>, AppError> {
    let mut statement = tx.prepare(
        "WITH RECURSIVE sub(id, depth) AS (
            SELECT ?1, 0
            UNION ALL
            SELECT f.id, sub.depth + 1 FROM folders f JOIN sub ON f.parent_id = sub.id
            WHERE sub.depth < ?2
         )
         SELECT id FROM sub ORDER BY depth DESC",
    )?;
    let ids = statement
        .query_map(params![folder_id, MAX_FOLDER_DEPTH], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(ids)
}

pub(super) fn ensure_no_active_folder_work(
    tx: &Connection,
    subtree: &[String],
) -> Result<(), AppError> {
    let mut statement = tx.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM messages m JOIN message_deletions d ON d.message_id=m.id WHERE m.folder_id=?1 AND d.started=1),
                EXISTS(SELECT 1 FROM message_moves v JOIN folders f ON f.id=v.folder_id
                           WHERE v.folder_id=?1 AND (v.started=1 OR f.origin='remote'))
                OR EXISTS(SELECT 1 FROM message_moves v JOIN folders f ON f.id=v.target_folder_id
                           WHERE v.target_folder_id=?1 AND (v.started=1 OR f.origin='remote'))
                OR EXISTS(SELECT 1 FROM message_move_resolutions WHERE folder_id=?1)
                OR EXISTS(SELECT 1 FROM message_move_resolutions WHERE target_folder_id=?1)",
    )?;
    let mut deleting = false;
    let mut moving = false;
    for id in subtree {
        let (d, v): (bool, bool) =
            statement.query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        deleting |= d;
        moving |= v;
    }
    if deleting {
        return Err(AppError::new(ErrorCode::AlreadyDeleting));
    }
    if moving {
        return Err(AppError::new(ErrorCode::AlreadyMoving));
    }
    Ok(())
}

fn present_messages_in_subtree(
    tx: &Transaction<'_>,
    subtree: &[String],
) -> Result<Vec<(String, bool)>, AppError> {
    let mut statement = tx.prepare(
        "SELECT m.id, m.is_read = 0 FROM messages m
         WHERE m.folder_id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)",
    )?;
    let mut messages = Vec::new();
    for id in subtree {
        messages.extend(
            statement
                .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?,
        );
    }
    Ok(messages)
}

pub(super) fn cancel_unstarted_message_work(
    tx: &Transaction<'_>,
    message_id: &str,
    unread: bool,
) -> Result<(), AppError> {
    tx.execute(
        "DELETE FROM message_deletions WHERE message_id = ?1",
        [message_id],
    )?;
    let move_target: Option<String> = tx
        .query_row(
            "SELECT target_folder_id FROM message_moves WHERE message_id = ?1",
            [message_id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(target) = move_target {
        if unread {
            tx.execute(
                "UPDATE folders SET unread_count = MAX(0, unread_count - 1)
                 WHERE id = ?1 AND synced_at <> ''",
                [&target],
            )?;
        }
        tx.execute(
            "DELETE FROM message_moves WHERE message_id = ?1",
            [message_id],
        )?;
    }
    Ok(())
}

/// The most messages one save-to-local request may copy.
pub(crate) const MAX_SAVE_BATCH: usize = 500;

pub(super) fn read_local_folder(conn: &Connection, folder_id: &str) -> Result<Folder, AppError> {
    conn.query_row(
        "SELECT f.id, f.parent_id, f.name, f.role, f.selectable, f.unread_count, f.total_count,
                f.account_id, fp.pinned_position, fp.pinned_alias, COALESCE(fp.hidden, 0),
                fp.sort_order, COALESCE(fp.keep_offline, 0)
         FROM folders f
         LEFT JOIN folder_preferences fp ON fp.folder_id = f.id
         WHERE f.id = ?1 AND f.move_retention=0 AND f.origin = 'local'",
        [folder_id],
        |row| {
            let account_id: String = row.get(7)?;
            folder_from_row(row, &account_id)
        },
    )
    .optional()?
    .ok_or_else(|| AppError::new(ErrorCode::NotFound))
}

pub(super) fn resolve_local_copy_target(
    tx: &Transaction<'_>,
    target_folder_id: &str,
) -> Result<String, AppError> {
    let target: Option<(String, String, bool)> = tx
        .query_row(
            "SELECT f.account_id, f.role, f.selectable
             FROM folders f WHERE f.id = ?1 AND f.move_retention=0 AND f.origin = 'local'",
            [target_folder_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((account_id, role, selectable)) = target else {
        return Err(AppError::new(ErrorCode::NotFound));
    };
    if !selectable || role != "other" {
        return Err(AppError::new(ErrorCode::Validation));
    }
    Ok(account_id)
}

/// Never accept a bare message id across a file I/O boundary.
pub(crate) struct CopySource {
    pub(crate) identity: BodyIdentity,
    blob: StoredBlob,
}

#[derive(Default)]
pub(crate) struct CopyBatch {
    pub(crate) ids: Vec<String>,
    pub(crate) skipped: Vec<BodyFailureCode>,
}

impl CopySource {
    fn stored_size(&self) -> Result<i64, AppError> {
        i64::try_from(self.blob.size).map_err(|_| AppError::new(ErrorCode::StorageCorrupt))
    }

    fn current(&self, db: &Connection, files: &BlobStore) -> Result<bool, AppError> {
        if !super::bodies::current(db, &self.identity)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let unread: Option<bool> = db.prepare_cached(
            "SELECT m.is_read=0 FROM messages m JOIN message_bodies b ON b.message_id=m.id
            WHERE m.id=?1 AND m.body_state='ready' AND m.id NOT IN (SELECT message_id FROM message_content_pending) AND b.is_partial=0
            AND b.raw_sha256=?2 AND b.raw_size=?3 AND NOT EXISTS(SELECT 1 FROM message_moves WHERE message_id=m.id)",
        )?.query_row(
            params![self.identity.message_id, self.blob.sha256, self.stored_size()?],
            |row| row.get(0),
        ).optional()?;
        let unread = unread.ok_or_else(|| AppError::new(ErrorCode::BodyNotCached))?;
        files.require_live(&self.blob)?;
        Ok(unread)
    }

    fn check_copy(&self, db: &Connection, target: &str, copy: &str) -> Result<(), AppError> {
        let valid: bool = db.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM messages m
            JOIN message_bodies b ON b.message_id=m.id JOIN folders f ON f.id=m.folder_id AND f.account_id=m.account_id
            WHERE m.id=?1 AND m.folder_id=?2 AND f.origin='local' AND f.selectable=1 AND f.role='other'
              AND m.sync_link_state='local_only' AND m.body_retention='authoritative' AND m.remote_state='present'
              AND m.body_state='ready' AND m.id NOT IN (SELECT message_id FROM message_content_pending) AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND b.is_partial=0
              AND b.raw_sha256=?3 AND b.raw_size=?4 AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id))",
        )?.query_row(
            params![copy, target, self.blob.sha256, self.stored_size()?],
            |row| row.get(0),
        )?;
        if !valid {
            return Err(AppError::new(ErrorCode::StorageCorrupt));
        }
        Ok(())
    }

    pub(crate) fn verify_copy(
        &self,
        storage: &Storage,
        target: &str,
        copy: &str,
    ) -> Result<(), AppError> {
        self.current(&storage.db, &storage.blobs)?;
        self.check_copy(&storage.db, target, copy)?;
        if !storage.blobs.verify_for_use(&self.blob)? {
            return Err(AppError::new(ErrorCode::StorageCorrupt));
        }
        Ok(())
    }
}

pub(crate) struct SavedCopies<'a> {
    pub sources: &'a [CopySource],
    pub target: &'a str,
    pub copies: &'a [String],
    pub cancelled: &'a dyn Fn() -> bool,
}

impl SavedCopies<'_> {
    pub(super) fn bind(&self, tx: &Transaction<'_>, batch: &str) -> Result<(), AppError> {
        let mut insert = tx.prepare_cached(
            "INSERT INTO saved_copy_deletions
            SELECT d.message_id,?3,?4,?5,?6,?7,?8,?9 FROM message_deletions d
            WHERE d.message_id=?1 AND d.batch_id=?2 AND d.selected_id IS NULL",
        )?;
        for (source, copy) in self.sources.iter().zip(self.copies) {
            let identity = &source.identity;
            insert.execute(params![
                identity.message_id,
                batch,
                identity.position_version,
                identity.content_version,
                identity.account_revision,
                copy,
                self.target,
                source.blob.sha256,
                source.stored_size()?
            ])?;
        }
        Ok(())
    }

    pub(super) fn check(
        &self,
        db: &Connection,
        files: &BlobStore,
        ids: &[String],
    ) -> Result<(), AppError> {
        if (self.cancelled)() {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if self.sources.len() != self.copies.len() || self.sources.len() != ids.len() {
            return Err(AppError::new(ErrorCode::Validation));
        }
        for ((source, copy), id) in self.sources.iter().zip(self.copies).zip(ids) {
            if &source.identity.message_id != id {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            source.current(db, files)?;
            source.check_copy(db, self.target, copy)?;
        }
        Ok(())
    }
}

/// Only call after the ordinary or recovery-specific source check within this transaction.
pub(super) fn publish_local_copy(
    tx: &Transaction<'_>,
    account_id: &str,
    target_folder_id: &str,
    id: &str,
    timestamp: &str,
) -> Result<String, AppError> {
    let new_id = Uuid::new_v4().to_string();
    let uid = folder_seq::allocate_next(tx, target_folder_id, PROXY_GENERATION)?;
    tx.execute(
        "INSERT INTO messages (
            id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
            message_id_header, subject, from_name, from_address, to_addresses, cc_addresses,
            reply_to_addresses, received_at, sent_at, size, is_read, is_flagged, is_replied, is_forwarded, flags,
            has_attachment, remote_state, updated_at, original_message_id, sent_identity_policy,
            in_reply_to, references_header, conversation_id, threading_version,
            body_state, body_failure, preview_state, preview, sync_link_state, body_retention,
            detected_category, rule_category, is_code_candidate, list_unsubscribe)
         SELECT ?1, ?2, 'local', ?3, ?4, ?5,
            message_id_header, subject, from_name, from_address, to_addresses, cc_addresses,
            reply_to_addresses, received_at, sent_at, size, is_read, is_flagged, is_replied, is_forwarded, flags,
            has_attachment, 'present', ?6, original_message_id, sent_identity_policy,
            in_reply_to, references_header, conversation_id, threading_version,
            body_state, NULL, preview_state, preview, 'local_only', 'authoritative',
            detected_category, rule_category, is_code_candidate, list_unsubscribe
         FROM messages WHERE id = ?7",
        params![
            new_id,
            account_id,
            target_folder_id,
            PROXY_GENERATION.get(),
            uid,
            timestamp,
            id,
        ],
    )?;
    tx.execute(
        "INSERT INTO message_unsubscribe_post (message_id, one_click)
         SELECT ?1, one_click FROM message_unsubscribe_post WHERE message_id = ?2
         ON CONFLICT(message_id) DO UPDATE SET
             one_click = CASE
                 WHEN message_unsubscribe_post.one_click = 1 THEN 1
                 ELSE excluded.one_click
             END",
        params![new_id, id],
    )?;
    let body_rows = tx.execute(
        "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, plain_text,
            sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at, is_partial)
         SELECT ?1, b.raw_sha256, b.raw_size, b.plain_text, b.sanitized_html, b.sanitizer_version,
            b.links, b.remote_images_blocked, b.truncated, b.fetched_at, 0
         FROM message_bodies b WHERE b.message_id = ?2 AND b.is_partial = 0",
        params![new_id, id],
    )?;
    if body_rows != 1 {
        return Err(AppError::new(ErrorCode::BodyNotCached));
    }
    super::conversations::sync_message_thread_refs_by_id_in_tx(tx, &new_id)?;
    tx.execute(
        "INSERT INTO message_parts (message_id, part_index, content_id, filename, mime_type, size, is_inline)
         SELECT ?1, part_index, content_id, filename, mime_type, size, is_inline
         FROM message_parts WHERE message_id = ?2",
        params![new_id, id],
    )?;
    super::search_index::refresh_message(tx, &new_id)?;
    Ok(new_id)
}

fn sanitize_backup_folder_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_FOLDER_NAME_CHARS)
        .collect();
    if cleaned.is_empty() {
        "Backup".to_owned()
    } else {
        cleaned
    }
}

fn name_with_suffix(base: &str, suffix: &str) -> String {
    let suffix_chars = suffix.chars().count();
    let max_base = MAX_FOLDER_NAME_CHARS.saturating_sub(suffix_chars);
    let truncated: String = base.chars().take(max_base).collect();
    format!("{}{suffix}", truncated.trim_end())
}

fn choose_unique_backup_name(
    tx: &Transaction<'_>,
    account_id: &str,
    base: &str,
) -> Result<String, AppError> {
    match ensure_unique_sibling(tx, account_id, None, base, None) {
        Ok(()) => return Ok(base.to_owned()),
        Err(err) if err.code == ErrorCode::Validation => {}
        Err(err) => return Err(err),
    }
    for attempt in 2..=1000usize {
        let candidate = name_with_suffix(base, &format!(" ({attempt})"));
        match ensure_unique_sibling(tx, account_id, None, &candidate, None) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.code == ErrorCode::Validation => {}
            Err(err) => return Err(err),
        }
    }
    let short_id = &Uuid::new_v4().simple().to_string()[..8];
    Ok(name_with_suffix(base, &format!(" ({short_id})")))
}

/// Rejects a name another local folder under the same parent already uses,
/// ignoring case. `except` lets a rename keep its own name.
fn ensure_unique_sibling(
    tx: &Transaction<'_>,
    account_id: &str,
    parent: Option<&str>,
    name: &str,
    except: Option<&str>,
) -> Result<(), AppError> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM folders
            WHERE account_id = ?1 AND mailbox_source_id = 'local' AND origin = 'local'
              AND COALESCE(parent_id, '') = COALESCE(?2, '')
              AND name = ?3 COLLATE NOCASE
              AND (?4 IS NULL OR id <> ?4)
        )",
        params![account_id, parent, name, except],
        |row| row.get(0),
    )?;
    if exists {
        return Err(AppError::validation("folder.duplicate"));
    }
    Ok(())
}

/// Inserts the local container's structural Trash folder and its UID allocator
/// row when they are missing. The folder cannot be deleted by the user.
fn ensure_local_trash(tx: &Connection, account_id: &str) -> Result<(), AppError> {
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM folders
             WHERE account_id = ?1 AND mailbox_source_id = 'local'
               AND origin = 'local' AND role = 'trash'
             LIMIT 1",
            [account_id],
            |row| row.get(0),
        )
        .optional()?;
    if existing.is_some() {
        return Ok(());
    }
    let folder_id = Uuid::new_v4().to_string();
    let remote_name = format!("local:{folder_id}");
    tx.execute(
        "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at, origin)
         VALUES (?1,?2,'local',?3,NULL,'Trash',NULL,'trash',1,'[]',0,0,NULL,1,?4,'local')",
        params![folder_id, account_id, remote_name, now()],
    )?;
    tx.execute(
        "INSERT INTO folder_seq(folder_id,generation,highest_uid) VALUES (?1,1,0)",
        [&folder_id],
    )?;
    Ok(())
}
