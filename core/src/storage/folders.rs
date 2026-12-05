//! Folder list cache. Rows are scoped to the account's current mailbox source,
//! so a server change never shows folders that belong to the old server.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use super::{Storage, encode};
use crate::error::AppError;
use crate::mail::{Folder, FolderOrigin, FolderRole};
use crate::sync::folders::FolderRecord;

fn role_text(role: FolderRole) -> &'static str {
    match role {
        FolderRole::Inbox => "inbox",
        FolderRole::Sent => "sent",
        FolderRole::Drafts => "drafts",
        FolderRole::Archive => "archive",
        FolderRole::Junk => "junk",
        FolderRole::Trash => "trash",
        FolderRole::Other => "other",
    }
}

pub(super) fn role_from_text(text: &str) -> FolderRole {
    match text {
        "inbox" => FolderRole::Inbox,
        "sent" => FolderRole::Sent,
        "drafts" => FolderRole::Drafts,
        "archive" => FolderRole::Archive,
        "junk" => FolderRole::Junk,
        "trash" => FolderRole::Trash,
        _ => FolderRole::Other,
    }
}

impl Storage {
    /// Replaces an account's folder list with a fresh server listing.
    ///
    /// Folders keep their local id across syncs when the server name is
    /// unchanged. Returns `false` and writes nothing when the account is gone
    /// or now points at a different server than the listing came from.
    pub fn replace_folders(
        &mut self,
        account_id: &str,
        mailbox_source_id: &str,
        records: &[FolderRecord],
        synced_at: &str,
    ) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        let current: Option<String> = tx
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [account_id],
                |row| row.get(0),
            )
            .optional()?;
        if current.as_deref() != Some(mailbox_source_id) {
            return Ok(false);
        }

        let mut ids: HashMap<String, String> = {
            let mut query = tx.prepare(
                "SELECT remote_name, id FROM folders
                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND origin = 'remote'",
            )?;
            query
                .query_map([account_id, mailbox_source_id], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<Result<_, _>>()?
        };
        for record in records {
            ids.entry(record.remote_name.clone())
                .or_insert_with(|| Uuid::new_v4().to_string());
        }

        super::bodies::retire_folder_blobs_where(
            &tx,
            "f.account_id = ?1 AND f.mailbox_source_id <> ?2 AND f.origin = 'remote'",
            params![account_id, mailbox_source_id],
            "replace_folders_source",
            synced_at,
        )?;
        tx.execute(
            "DELETE FROM folders WHERE account_id = ?1 AND mailbox_source_id <> ?2 AND origin = 'remote'",
            [account_id, mailbox_source_id],
        )?;
        {
            let mut existing = tx.prepare(
                "SELECT remote_name FROM folders
                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND origin = 'remote'",
            )?;
            let stale: Vec<String> = existing
                .query_map([account_id, mailbox_source_id], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?
                .into_iter()
                .filter(|name| !records.iter().any(|record| &record.remote_name == name))
                .collect();
            for name in stale {
                super::bodies::retire_folder_blobs_where(
                    &tx,
                    "f.account_id = ?1 AND f.mailbox_source_id = ?2 AND f.remote_name = ?3 AND f.origin = 'remote'",
                    params![account_id, mailbox_source_id, name],
                    "replace_folders_removed",
                    synced_at,
                )?;
                tx.execute(
                    "DELETE FROM folders WHERE account_id = ?1 AND mailbox_source_id = ?2 AND remote_name = ?3 AND origin = 'remote'",
                    params![account_id, mailbox_source_id, name],
                )?;
            }
        }

        let mut upsert = tx.prepare(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, 'remote')
             ON CONFLICT (account_id, mailbox_source_id, remote_name) DO UPDATE SET
               parent_id = excluded.parent_id, name = excluded.name, delimiter = excluded.delimiter, role = excluded.role,
               selectable = excluded.selectable, attributes = excluded.attributes,
               unread_count = CASE WHEN ?16 THEN excluded.unread_count ELSE folders.unread_count END,
               total_count = CASE WHEN ?16 THEN excluded.total_count ELSE folders.total_count END,
               uid_next = CASE WHEN ?16 THEN excluded.uid_next ELSE folders.uid_next END,
               uid_validity = CASE WHEN ?16 THEN excluded.uid_validity ELSE folders.uid_validity END,
               synced_at = CASE WHEN ?16 THEN excluded.synced_at ELSE folders.synced_at END
             WHERE folders.origin = 'remote'",
        )?;
        for record in records {
            let status = record.status.filter(|_| record.selectable);
            upsert.execute(params![
                ids[&record.remote_name],
                account_id,
                mailbox_source_id,
                record.remote_name,
                record
                    .parent_remote_name
                    .as_ref()
                    .map(|parent| &ids[parent]),
                record.name,
                record.delimiter,
                role_text(record.role),
                record.selectable,
                encode(&record.attributes)?,
                status.map_or(0, |status| status.unseen),
                status.map_or(0, |status| status.messages),
                status.and_then(|status| status.uid_next),
                status.and_then(|status| status.uid_validity),
                // `synced_at` is the last successful counts observation. An
                // empty value marks LIST-only discoveries whose zero storage
                // defaults are not verified server counts. Existing versions
                // only stored selectable folders after STATUS had succeeded.
                if status.is_some() { synced_at } else { "" },
                status.is_some(),
            ])?;
        }
        drop(upsert);
        tx.commit()?;
        Ok(true)
    }

    /// Folders cached for the account's current server, in no particular order.
    pub fn mail_folders(&self, account_id: &str) -> Result<Vec<Folder>, AppError> {
        let mut query = self.db.prepare(
            "SELECT f.id, f.parent_id, f.name, f.role, f.selectable, f.unread_count, f.total_count,
             (f.selectable = 1 AND (f.origin = 'local' OR f.synced_at <> '')),
             (SELECT COUNT(*) FROM messages m WHERE m.folder_id = f.id AND f.role = 'inbox'
                AND m.remote_state = 'present' AND {archived} {live}),
             (SELECT COUNT(*) FROM messages m WHERE m.folder_id = f.id AND f.role = 'inbox'
                AND m.remote_state = 'present' AND m.is_read = 0 AND {archived} {live}),
             f.origin
             FROM folders f JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             WHERE f.account_id = ?1"
                .replace("{archived}", super::messages::archived_sql!())
                .replace(
                    "{live}",
                    "AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)",
                )
                .as_str(),
        )?;
        let folders = query
            .query_map([account_id], |row| {
                let archived_unread: u32 = row.get(9)?;
                Ok(Folder {
                    id: row.get(0)?,
                    account_id: account_id.to_owned(),
                    parent_id: row.get(1)?,
                    name: row.get(2)?,
                    role: role_from_text(&row.get::<_, String>(3)?),
                    selectable: row.get(4)?,
                    // The server's unread number still counts mail archived here.
                    unread_count: row.get::<_, u32>(5)?.saturating_sub(archived_unread),
                    total_count: row.get(6)?,
                    counts_known: row.get(7)?,
                    archived_count: row.get(8)?,
                    archived_unread_count: archived_unread,
                    origin: FolderOrigin::from_db_str(&row.get::<_, String>(10)?)
                        .unwrap_or(FolderOrigin::Remote),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(folders)
    }
}
