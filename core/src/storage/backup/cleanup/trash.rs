//! A batch remains owned by the instance. Closing the tab or ending the
//! initiating session cannot interrupt a committed policy or enlarge its list.
use super::{
    CleanupAction, CleanupDecision, CleanupScope, CleanupSelection, conflict, expiry, fence, now,
    restore, risk, tag,
};
use crate::{
    AppError, MailxCore,
    storage::{bodies::StoredBlob, decode},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use uuid::Uuid;

const PAGE: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreBatch {
    pub request_id: String,
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupBatch {
    pub id: String,
    pub version: i64,
    pub confirmed_at: String,
    pub selection: CleanupSelection,
    pub folder_paths: Vec<String>,
    pub adjusted: bool,
    pub running: bool,
    pub restoring: bool,
    pub selected: u32,
    pub retained: u32,
    pub moved: u32,
    pub deleted: u32,
    pub expired: u32,
    pub purged: u32,
    pub skipped: u32,
    pub restored: u32,
    pub existing: u32,
    pub conflicts: u32,
    pub remaining: u32,
    pub logical_bytes: i64,
    pub stored_bytes: i64,
    pub released_bytes: i64,
}

pub(in crate::storage) const BATCH_TOTALS: &str = "SELECT total,moved,skipped,restored,existing,conflicts,remaining,
    logical_bytes,stored_bytes,deleted,expired,purged FROM mail_backup_batch_stats WHERE batch_id=?1";
// Fall back to the item rows if a batch has no summary, even during restore.
const LEGACY_TOTALS: &str = "SELECT count(*),count(trash_version),count(*) FILTER(WHERE result='skipped'),
                count(*) FILTER(WHERE result='restored'),count(*) FILTER(WHERE result='existing'),count(*) FILTER(WHERE result='conflict'),
                count(*) FILTER(WHERE result IN ('trashed','conflict')),coalesce(sum(size) FILTER(WHERE trash_version IS NOT NULL OR result='deleted'),0),
                (SELECT coalesce(sum(bytes),0) FROM (SELECT max(raw_size) AS bytes FROM mail_backup_copies WHERE trash_batch_id=?1 GROUP BY raw_sha256)),
                count(*) FILTER(WHERE result='deleted'),count(*) FILTER(WHERE result='expired'),count(*) FILTER(WHERE result='purged')
                FROM mail_backup_cleanup_items WHERE batch_id=?1";

impl MailxCore {
    pub fn mail_backup_batches(&self, before: Option<&str>) -> Result<Vec<BackupBatch>, AppError> {
        self.read_backup_batches(before, None)
    }

    pub fn mail_backup_batch(&self, id: &str) -> Result<Vec<BackupBatch>, AppError> {
        self.read_backup_batches(None, Some(id))
    }

    fn read_backup_batches(
        &self,
        before: Option<&str>,
        id: Option<&str>,
    ) -> Result<Vec<BackupBatch>, AppError> {
        let reader = self.read_accounts()?;
        let db = &reader.storage().db;
        let columns = "SELECT id,version,confirmed_at,selection,decision,state='running',restoring,released_bytes,coalesce(json_extract(summary,'$.shared'),0)+coalesce(json_extract(summary,'$.undated'),0),coalesce(json_extract(summary,'$.folderPaths'),'[]'),
            EXISTS(SELECT 1 FROM mail_backup_batch_stats WHERE batch_id=mail_backup_cleanups.id)
            FROM mail_backup_cleanups WHERE confirmed_at IS NOT NULL";
        let filter = match (id, before) {
            (Some(_), _) => " AND id=?1",
            (_, Some(_)) => " AND (confirmed_at,id)<(SELECT confirmed_at,id FROM mail_backup_cleanups WHERE id=?1)
                ORDER BY confirmed_at DESC,id DESC LIMIT 20",
            _ => " ORDER BY confirmed_at DESC,id DESC LIMIT 20",
        };
        let mut stmt = db.prepare_cached(&format!("{columns}{filter}"))?;
        let mut rows = stmt.query(rusqlite::params_from_iter(id.or(before)))?;
        let mut list = Vec::new();
        while let Some(r) = rows.next()? {
            let id: String = r.get(0)?;
            let selection = decode(&r.get::<_, String>(3)?)?;
            let folder_paths = decode(&r.get::<_, String>(9)?)?;
            let d: CleanupDecision = decode(&r.get::<_, String>(4)?)?;
            let totals = if r.get::<_, bool>(10)? {
                BATCH_TOTALS
            } else {
                LEGACY_TOTALS
            };
            let mut batch = db.prepare_cached(totals)?.query_row([&id], |v| {
                Ok(BackupBatch {
                    id: id.clone(),
                    version: r.get(1)?,
                    confirmed_at: r.get(2)?,
                    selection,
                    folder_paths,
                    adjusted: d.adjust,
                    running: r.get(5)?,
                    restoring: r.get(6)?,
                    selected: d.count,
                    retained: v.get::<_, u32>(0)?.saturating_sub(d.count),
                    moved: v.get(1)?,
                    skipped: v.get(2)?,
                    restored: v.get(3)?,
                    existing: v.get(4)?,
                    conflicts: v.get(5)?,
                    remaining: v.get(6)?,
                    logical_bytes: v.get(7)?,
                    stored_bytes: v.get(8)?,
                    released_bytes: r.get(7)?,
                    deleted: v.get(9)?,
                    expired: v.get(10)?,
                    purged: v.get(11)?,
                })
            })?;
            batch.retained += batch.skipped + r.get::<_, u32>(8)?;
            list.push(batch);
        }
        Ok(list)
    }

    pub fn restore_mail_backup(
        &self,
        session: &str,
        request: RestoreBatch,
    ) -> Result<String, AppError> {
        let session = tag(session)?;
        let key = Uuid::parse_str(&request.request_id)
            .map_err(|_| AppError::validation("requestId"))?
            .to_string();
        self.cleanup_write(|db| {
            if let Some(same) = db
                .query_row(
                    "SELECT batch_id=?2 AND session_tag=?3 AND version=?4 FROM mail_backup_restore_requests WHERE request_id=?1",
                    params![key, request.id, session, request.version],
                    |r| r.get::<_, bool>(0),
                )
                .optional()?
            {
                return if same { Ok(()) } else { Err(conflict()) };
            }
            if db.execute("UPDATE mail_backup_cleanups SET state='running',version=version+1,restoring=1,restore_cursor=''
                WHERE id=?1 AND state='done' AND version=?2 AND NOT EXISTS(SELECT 1 FROM mail_backup_cleanups WHERE state='running')
                  AND EXISTS(SELECT 1 FROM mail_backup_copies WHERE trash_batch_id=?1)", params![request.id, request.version])? != 1 {
                return Err(conflict());
            }
            db.execute(
                "INSERT INTO mail_backup_restore_requests VALUES(?1,?2,?3,?4)",
                params![key, request.id, request.version, session],
            )?;
            Ok(())
        })?;
        self.backup_notify.notify_one();
        Ok(request.id)
    }

    pub(crate) fn step_backup_cleanup(
        &self,
        stop: &watch::Receiver<bool>,
    ) -> Result<bool, AppError> {
        let Ok(_slot) = self.backup_cleanup.try_lock() else {
            return Ok(false);
        };
        let reader = self.read_accounts()?;
        let storage = reader.storage();
        let db = &storage.db;
        let Some((batch, restoring, selected, cursor, selection)) = db
            .prepare_cached("SELECT id,restoring,selected,restore_cursor,selection FROM mail_backup_cleanups WHERE state='running'")?
            .query_row([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, u8>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .optional()?
        else {
            return self.expire_backups_at(storage, &now());
        };
        let selection: CleanupSelection = decode(&selection)?;
        let sql = if restoring {
            "SELECT copy_id FROM mail_backup_cleanup_items WHERE batch_id=?1 AND copy_id>?2 AND result IN ('trashed','conflict') AND (risk & ?3)<>0 ORDER BY copy_id LIMIT ?4"
        } else {
            "SELECT copy_id FROM mail_backup_cleanup_items WHERE batch_id=?1 AND copy_id>?2 AND result IS NULL AND (risk & ?3)<>0 ORDER BY copy_id LIMIT ?4"
        };
        let page = if selection.action == CleanupAction::Permanent {
            super::DELETE_PAGE
        } else {
            PAGE
        };
        let ids = db
            .prepare_cached(sql)?
            .query_map(params![batch, cursor, selected, page as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        let mut checks = Vec::with_capacity(ids.len());
        for id in &ids {
            if *stop.borrow() {
                return Ok(false);
            }
            let verified = if restoring {
                restore::verify(storage, &batch, id)?
            } else {
                risk::inspect(db, id, risk::Check::Read(&storage.blobs))?
                    .and_then(|e| e.verified)
                    .map(|blob| restore::Verified { blob, repair: None })
            };
            // Bound retained MIME data to one parsed document per transaction.
            let repaired = verified.as_ref().is_some_and(|v| v.repair.is_some());
            checks.push(verified);
            if repaired {
                break;
            }
        }
        let files = storage.blobs.clone();
        drop(reader);
        if *stop.borrow() {
            return Ok(false);
        }
        self.cleanup_write(|db| {
            for (id, blob) in ids.iter().zip(checks.iter()) {
                let live = blob.as_ref().filter(|v| files.require_live(&v.blob).is_ok());
                if restoring {
                    restore::one(db, &batch, id, live)?
                } else {
                    apply_one(db, &batch, id, live.map(|v| &v.blob), &selection)?
                }
            }
            if checks.len()==ids.len() && ids.len() < page {
                if restoring {
                    db.execute("UPDATE mail_backup_cleanups SET state='done',restoring=0,version=version+1 WHERE id=?1", [&batch])?;
                } else {
                    fence::finish(
                        db,
                        &batch,
                        !matches!(selection.scope, CleanupScope::TrashBatch { .. }),
                    )?;
                }
            } else {
                db.execute("UPDATE mail_backup_cleanups SET restore_cursor=?2,version=version+1 WHERE id=?1", params![batch, ids[checks.len()-1]])?;
            }
            Ok(true)
        })
    }
}

fn apply_one(
    db: &Connection,
    batch: &str,
    id: &str,
    verified: Option<&StoredBlob>,
    selection: &CleanupSelection,
) -> Result<(), AppError> {
    let origin = match &selection.scope {
        CleanupScope::TrashBatch { batch_id, .. } => Some(batch_id.as_str()),
        _ => None,
    };
    // No restore, expiry or other cleanup can start while this manifest runs.
    // Recheck the individual version and its original trash ownership on every page.
    let allowed = if let Some(old) = origin {
        fence::matches_selection(db, batch, id, verified)?
            && db
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM mail_backup_copies c
            JOIN mail_backup_cleanup_items i ON i.batch_id=c.trash_batch_id AND i.copy_id=c.id
            WHERE c.id=?1 AND c.trash_batch_id=?2 AND i.result IN ('trashed','conflict'))",
                )?
                .query_row([id, old], |r| r.get::<_, bool>(0))?
    } else {
        fence::withdraw(db, batch, id, verified)?
    };
    if !allowed {
        db.prepare_cached("UPDATE mail_backup_cleanup_items SET result='skipped' WHERE batch_id=?1 AND copy_id=?2 AND result IS NULL")?.execute([batch, id])?;
        return Ok(());
    }
    if selection.action == CleanupAction::Permanent {
        expiry::remove(db, id, batch)?;
        if let Some(old) = origin {
            db.prepare_cached("UPDATE mail_backup_cleanup_items SET result='purged' WHERE batch_id=?1 AND copy_id=?2")?.execute([old, id])?;
            db.prepare_cached("UPDATE mail_backup_cleanups SET version=version+1 WHERE id=?1")?
                .execute([old])?;
        }
        db.prepare_cached("UPDATE mail_backup_cleanup_items SET result='deleted' WHERE batch_id=?1 AND copy_id=?2")?.execute([batch, id])?;
        return Ok(());
    }
    db.prepare_cached("INSERT INTO mail_backup_trash_links(copy_id,message_id,position_version,content_version,folder_id,generation,uid) SELECT l.copy_id,l.message_id,l.position_version,l.content_version,m.folder_id,m.uid_validity,m.uid
        FROM mail_backup_links l JOIN messages m ON m.id=l.message_id WHERE l.copy_id=?1")?.execute([id])?;
    // The existing release trigger drops live links and delivery reservations.
    if db
        .prepare_cached("UPDATE mail_backup_copies SET trashed_at=?3,trash_batch_id=?1,version=version+1 WHERE id=?2 AND trashed_at IS NULL")?
        .execute(params![batch, id, now()])?
        != 1
    {
        return Err(conflict());
    }
    db.prepare_cached("UPDATE mail_backup_cleanup_items SET result='trashed',trash_version=version+1 WHERE batch_id=?1 AND copy_id=?2")?.execute([batch, id])?;
    Ok(())
}
