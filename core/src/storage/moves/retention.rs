//! Preserve an unresolved message before the folder FK can cascade through it.
use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};
use uuid::Uuid;

use super::{MoveExit, give_back, journal, read_moves};
use crate::{
    AppError, ErrorCode, mail::PROXY_GENERATION, storage::folder_seq, sync::folders::FolderRecord,
};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct FolderMoveChanges {
    pub returned: usize,
    pub unresolved: usize,
}

pub(in crate::storage) fn protect_folders(
    tx: &Transaction<'_>,
    account: &str,
    source: &str,
    stale: &HashSet<&str>,
    listed: &HashMap<&str, &FolderRecord>,
    stamp: &str,
) -> Result<FolderMoveChanges, AppError> {
    let mut changes = FolderMoveChanges::default();
    for &id in stale {
        for row in read_moves(
            tx,
            account,
            "WHERE v.folder_id=?1 OR v.target_folder_id=?1",
            [id],
        )? {
            let m = row.pending;
            let usable = row.source_ok
                && listed.get(m.folder_remote_name.as_str()).is_some_and(|f| {
                    f.selectable
                        && f.status
                            .as_ref()
                            .and_then(|s| s.uid_validity)
                            .is_none_or(|v| v == m.uid_validity)
                });
            if usable && m.progress.step == journal::Step::Unsent {
                if give_back(tx, &m.message_id, MoveExit::Returned)? {
                    changes.returned += 1;
                }
            } else if journal::handoff(tx, &m, "folder_missing", false, false)? {
                changes.unresolved += 1;
            } else {
                // Losing ownership must abort cleanup, not cascade an old attempt.
                return Err(AppError::new(ErrorCode::Conflict));
            }
        }
        let affected: Vec<(String, String, String)> = tx
            .prepare_cached(
                "SELECT message_id,batch_id,state FROM message_move_resolutions
             WHERE folder_id=?1 OR target_folder_id=?1",
            )?
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        for (message, batch, state) in affected {
            if state == "pending" {
                stop_checking(tx, &message, &batch, stamp)?;
                changes.unresolved += 1;
            }
            let needs_folder: bool = tx
                .prepare_cached(
                    "SELECT folder_id=?2 AND id IN (SELECT message_id FROM message_move_resolutions) FROM messages WHERE id=?1",
                )?
                .query_row(params![message, id], |r| r.get(0))?;
            if needs_folder {
                let folder = retention_folder(tx, account, source)?;
                let uid = folder_seq::allocate_next(tx, &folder, PROXY_GENERATION)?;
                let moved = tx
                    .prepare_cached(
                        "UPDATE messages SET folder_id=?1, uid_validity=?2, uid=?3, updated_at=?4
                     WHERE id=?5 AND account_id=?6 AND mailbox_source_id=?7
                       AND folder_id=?8 AND id IN (SELECT message_id FROM message_move_resolutions)",
                    )?
                    .execute(params![
                        folder,
                        PROXY_GENERATION.get(),
                        uid,
                        stamp,
                        message,
                        account,
                        source,
                        id
                    ])?;
                if moved != 1 {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
            }
        }
    }
    Ok(changes)
}

fn stop_checking(
    tx: &Transaction<'_>,
    message: &str,
    batch: &str,
    stamp: &str,
) -> Result<(), AppError> {
    let stopped = tx
        .prepare_cached(
            "UPDATE message_move_resolutions SET state='unresolved', reason='folder_missing',
                updated_at=?3, checked_version=evidence_version
         WHERE message_id=?1 AND batch_id=?2 AND state='pending'",
        )?
        .execute(params![message, batch, stamp])?;
    if stopped != 1 {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    let counted = tx
        .prepare_cached(
            "UPDATE message_move_batches SET pending=pending-1, unresolved=unresolved+1,
            result_version=result_version+1, updated_at=?2 WHERE batch_id=?1 AND pending>0",
        )?
        .execute(params![batch, stamp])?;
    if counted != 1 {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    Ok(())
}

fn retention_folder(tx: &Transaction<'_>, account: &str, source: &str) -> Result<String, AppError> {
    let existing = tx.prepare_cached(
        "SELECT id FROM folders WHERE account_id=?1 AND mailbox_source_id=?2 AND move_retention=1",
    )?.query_row([account,source], |r|r.get(0)).optional()?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let id = Uuid::new_v4().to_string();
    tx.execute(
        "INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,
                             attributes,unread_count,total_count,synced_at,origin,move_retention)
         VALUES (?1,?2,?3,?1,?1,'other',0,'[]',0,0,'','local',1)",
        params![id, account, source],
    )?;
    Ok(id)
}
