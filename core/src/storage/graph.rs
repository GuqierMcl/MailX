//! Microsoft Graph message identifiers translated into the shared, folder-local
//! message identity (`uid` under `PROXY_GENERATION`). Mappings survive deletions
//! so a local uid is never reused for another message in the same folder.
use rusqlite::{OptionalExtension, params};

use super::{Storage, folder_seq, messages::SyncTarget};
use crate::{AppError, ErrorCode};

pub(crate) const UID_VALIDITY: u32 = crate::mail::PROXY_GENERATION.get();

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GraphItemRecord {
    pub item_id: String,
    pub change_key: Option<String>,
    pub uid: u32,
    pub version_changed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GraphFolderCursor {
    pub delta_link: Option<String>,
    pub next_link: Option<String>,
    pub backfill_cutoff: Option<String>,
}

fn current(db: &rusqlite::Connection, target: &SyncTarget) -> Result<bool, AppError> {
    if target.uid_validity != UID_VALIDITY {
        return Ok(false);
    }
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM folders f
         JOIN accounts a ON a.id=f.account_id
         JOIN folder_sync_cursors c ON c.folder_id=f.id
         WHERE f.id=?1 AND f.account_id=?2 AND f.mailbox_source_id=?3
           AND a.mailbox_source_id=?3 AND f.selectable=1 AND c.uid_validity=?4)",
        params![
            target.folder_id,
            target.account_id,
            target.mailbox_source_id,
            UID_VALIDITY
        ],
        |row| row.get(0),
    )?)
}

impl Storage {
    /// Allocates stable local uids for Microsoft Graph items in the account's
    /// current folder generation.
    pub(crate) fn graph_assign(
        &mut self,
        target: &SyncTarget,
        items: &[(String, Option<String>)],
    ) -> Result<Option<Vec<GraphItemRecord>>, AppError> {
        self.graph_observed(target, items.iter().map(|(id, key)| (id, key, None)))
    }

    pub(crate) fn graph_observed<'a>(
        &mut self,
        target: &SyncTarget,
        items: impl ExactSizeIterator<
            Item = (
                &'a String,
                &'a Option<String>,
                Option<super::exchange::Observation<'a>>,
            ),
        >,
    ) -> Result<Option<Vec<GraphItemRecord>>, AppError> {
        let tx = self.db.transaction()?;
        if !current(&tx, target)? {
            return Ok(None);
        }
        let stored =
            folder_seq::read_highest(&tx, &target.folder_id, crate::mail::PROXY_GENERATION)?;
        let mut highest = stored;
        let mut assigned = Vec::with_capacity(items.len());
        let mut changed = Vec::new();
        {
            let mut lookup = tx.prepare(
                "SELECT uid, change_key FROM graph_items
                 WHERE folder_id=?1 AND item_id=?2 AND account_id=?3 AND mailbox_source_id=?4",
            )?;
            let mut update = tx.prepare(
                "UPDATE graph_items SET change_key=?3 WHERE folder_id=?1 AND item_id=?2",
            )?;
            let mut insert = tx.prepare(
                "INSERT INTO graph_items(account_id, mailbox_source_id, folder_id, item_id, change_key, uid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (item_id, change_key, observation) in items {
                let known: Option<(u32, Option<String>)> = lookup
                    .query_row(
                        params![
                            target.folder_id,
                            item_id,
                            target.account_id,
                            target.mailbox_source_id
                        ],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                let mut version_changed = false;
                let existing = known.is_some();
                let uid = if let Some((uid, stored_key)) = known {
                    if stored_key != *change_key {
                        version_changed = true;
                        update.execute(params![target.folder_id, item_id, change_key])?;
                    }
                    uid
                } else {
                    highest = highest
                        .checked_add(1)
                        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                    insert.execute(params![
                        target.account_id,
                        target.mailbox_source_id,
                        target.folder_id,
                        item_id,
                        change_key,
                        highest
                    ])?;
                    highest
                };
                let mut date_changed = false;
                if let Some(content) = observation {
                    version_changed |= content.save(&tx, target, uid, existing, version_changed)?;
                    if existing && self.managed_mail_storage {
                        date_changed = content.remember_date(&tx, target, uid)?;
                    }
                }
                if date_changed || version_changed {
                    changed.push(uid);
                }
                if version_changed {
                    super::search_index::refresh_by_uid(
                        &tx,
                        &target.folder_id,
                        target.uid_validity,
                        uid,
                    )?;
                }
                assigned.push(GraphItemRecord {
                    item_id: item_id.clone(),
                    change_key: change_key.clone(),
                    version_changed,
                    uid,
                });
            }
        }
        if highest != stored {
            folder_seq::write_highest(
                &tx,
                &target.folder_id,
                crate::mail::PROXY_GENERATION,
                highest,
            )?;
        }
        let registered = super::backup::increment::receive(
            &tx,
            &target.folder_id,
            target.uid_validity,
            &changed,
        )?;
        tx.commit()?;
        if registered {
            self.backup_notify.notify_one();
        }
        Ok(Some(assigned))
    }

    pub(crate) fn graph_item(
        &self,
        target: &SyncTarget,
        uid: u32,
    ) -> Result<Option<GraphItemRecord>, AppError> {
        if !current(&self.db, target)? {
            return Ok(None);
        }
        Ok(self
            .db
            .query_row(
                "SELECT item_id, change_key, uid FROM graph_items
                 WHERE account_id=?1 AND mailbox_source_id=?2 AND folder_id=?3 AND uid=?4",
                params![
                    target.account_id,
                    target.mailbox_source_id,
                    target.folder_id,
                    uid
                ],
                |row| {
                    Ok(GraphItemRecord {
                        item_id: row.get(0)?,
                        version_changed: false,
                        change_key: row.get(1)?,
                        uid: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Resolves known Graph message IDs in this folder to their local UIDs
    /// (used to translate delta `@removed` tombstones into local deletions).
    pub(crate) fn graph_uids_for_remote_ids(
        &self,
        target: &SyncTarget,
        remote_ids: &[String],
    ) -> Result<Vec<u32>, AppError> {
        if remote_ids.is_empty() || !current(&self.db, target)? {
            return Ok(Vec::new());
        }
        let mut stmt = self.db.prepare(
            "SELECT uid FROM graph_items
             WHERE folder_id=?1 AND item_id=?2 AND account_id=?3 AND mailbox_source_id=?4",
        )?;
        let mut uids = Vec::new();
        for item_id in remote_ids {
            if let Some(uid) = stmt
                .query_row(
                    params![
                        target.folder_id,
                        item_id,
                        target.account_id,
                        target.mailbox_source_id
                    ],
                    |row| row.get::<_, u32>(0),
                )
                .optional()?
            {
                uids.push(uid);
            }
        }
        Ok(uids)
    }

    pub(crate) fn graph_message_id(
        &self,
        target: &SyncTarget,
        uid: u32,
    ) -> Result<Option<String>, AppError> {
        if !current(&self.db, target)? {
            return Ok(None);
        }
        Ok(self
            .db
            .query_row(
                "SELECT id FROM messages WHERE account_id=?1 AND mailbox_source_id=?2
                 AND folder_id=?3 AND uid_validity=?4 AND uid=?5 AND remote_state='present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)",
                params![
                    target.account_id,
                    target.mailbox_source_id,
                    target.folder_id,
                    UID_VALIDITY,
                    uid
                ],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn graph_folder_cursor(
        &self,
        target: &SyncTarget,
    ) -> Result<Option<GraphFolderCursor>, AppError> {
        if !current(&self.db, target)? {
            return Ok(None);
        }
        Ok(self
            .db
            .query_row(
                "SELECT delta_link, next_link, backfill_cutoff FROM graph_folder_cursors
                 WHERE folder_id=?1 AND account_id=?2 AND mailbox_source_id=?3",
                params![
                    target.folder_id,
                    target.account_id,
                    target.mailbox_source_id
                ],
                |row| {
                    Ok(GraphFolderCursor {
                        delta_link: row.get(0)?,
                        next_link: row.get(1)?,
                        backfill_cutoff: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    pub(crate) fn set_graph_folder_cursor(
        &mut self,
        target: &SyncTarget,
        cursor: &GraphFolderCursor,
        updated_at: &str,
    ) -> Result<bool, AppError> {
        if !current(&self.db, target)? {
            return Ok(false);
        }
        self.db.execute(
            "INSERT INTO graph_folder_cursors(folder_id, account_id, mailbox_source_id, delta_link, next_link, backfill_cutoff, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(folder_id) DO UPDATE SET
               account_id = excluded.account_id,
               mailbox_source_id = excluded.mailbox_source_id,
               delta_link = excluded.delta_link,
               next_link = excluded.next_link,
               backfill_cutoff = excluded.backfill_cutoff,
               updated_at = excluded.updated_at",
            params![
                target.folder_id,
                target.account_id,
                target.mailbox_source_id,
                cursor.delta_link,
                cursor.next_link,
                cursor.backfill_cutoff,
                updated_at,
            ],
        )?;
        Ok(true)
    }

    pub(crate) fn clear_graph_folder_delta(
        &mut self,
        target: &SyncTarget,
        updated_at: &str,
    ) -> Result<bool, AppError> {
        if !current(&self.db, target)? {
            return Ok(false);
        }
        self.db.execute(
            "UPDATE graph_folder_cursors SET delta_link = NULL, next_link = NULL, updated_at = ?4
             WHERE folder_id=?1 AND account_id=?2 AND mailbox_source_id=?3",
            params![
                target.folder_id,
                target.account_id,
                target.mailbox_source_id,
                updated_at
            ],
        )?;
        Ok(true)
    }
}
