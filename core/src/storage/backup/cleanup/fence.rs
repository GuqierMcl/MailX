//! Keep the receipt order for unvisited coordinates, including delayed
//! incremental batches and interrupted manual scans. Called inside the same
//! transaction that withdraws the normal copy.
use super::{
    conflict,
    risk::{self, Check},
};
use crate::{AppError, storage::bodies::StoredBlob};
use rusqlite::{Connection, params};

pub(super) fn matches_selection(
    db: &Connection,
    batch: &str,
    id: &str,
    verified: Option<&StoredBlob>,
) -> Result<bool, AppError> {
    let Some(item) = risk::inspect(db, id, Check::Recheck(verified))? else {
        return Ok(false);
    };
    if !db.prepare_cached("SELECT EXISTS(SELECT 1 FROM mail_backup_cleanup_items i JOIN mail_backup_cleanups b ON b.id=i.batch_id
        WHERE i.batch_id=?1 AND i.copy_id=?2 AND i.version=?3 AND i.risk=?4 AND i.proof=?5 AND i.result IS NULL
         AND b.state='running' AND (b.selected & i.risk)<>0)")?.query_row(params![batch,id,item.version,item.risk,item.proof],|r|r.get::<_,bool>(0))?{return Ok(false)}
    Ok(true)
}

pub(crate) fn withdraw(
    db: &Connection,
    batch: &str,
    id: &str,
    verified: Option<&StoredBlob>,
) -> Result<bool, AppError> {
    if !matches_selection(db, batch, id, verified)?
        || !db
            .prepare_cached("SELECT trashed_at IS NULL FROM mail_backup_copies WHERE id=?1")?
            .query_row([id], |r| r.get::<_, bool>(0))?
    {
        return Ok(false);
    }
    db.prepare_cached("INSERT INTO mail_backup_fences SELECT h.source_id,'delivery',h.original_id,h.content_version,o.epoch
        FROM mail_backup_memberships h CROSS JOIN mail_backup_cleanup_order o WHERE h.copy_id=?1
        ON CONFLICT DO UPDATE SET epoch=excluded.epoch")?.execute([id])?;
    db.prepare_cached("INSERT INTO mail_backup_fences SELECT c.source_id,'object',c.object_key,0,o.epoch
        FROM mail_backup_copies c CROSS JOIN mail_backup_cleanup_order o WHERE c.id=?1 AND c.object_key IS NOT NULL
        ON CONFLICT DO UPDATE SET epoch=excluded.epoch")?.execute([id])?;
    db.prepare_cached("UPDATE mail_backup_items SET state='stopped',lease=lease+1,reason='cleaned'
        WHERE id IN (
            SELECT i.id FROM mail_backup_memberships h CROSS JOIN mail_backup_items i
              ON i.current_id=h.original_id WHERE h.copy_id=?1 AND i.state IN ('queued','waiting','working','unknown','failed')
            UNION ALL SELECT i.id FROM mail_backup_memberships h CROSS JOIN mail_backup_items i
              ON i.original_id=h.original_id AND i.content_version=h.content_version WHERE h.copy_id=?1
              AND i.state IN ('queued','waiting','working','unknown','failed')
            UNION ALL SELECT a.owner_id FROM mail_backup_memberships h CROSS JOIN mail_backup_held_moves a
              ON a.target_id=h.original_id AND a.target_content=h.content_version WHERE h.copy_id=?1
            UNION ALL SELECT p.owner_id FROM mail_backup_memberships h CROSS JOIN mail_backup_held_positions p
              ON p.target_id=h.original_id AND p.target_content=h.content_version WHERE h.copy_id=?1
            UNION ALL SELECT i.id FROM mail_backup_memberships h CROSS JOIN mail_backup_move_originals x
              ON x.target_id=h.original_id AND x.target_content=h.content_version AND x.source_id=h.source_id
              CROSS JOIN mail_backup_items i ON i.current_id=x.survivor_id
              WHERE h.copy_id=?1 AND i.state IN ('queued','waiting','working','unknown','failed')
            UNION ALL SELECT id FROM mail_backup_items WHERE state='working')
        AND EXISTS(SELECT 1 FROM mail_backup_blocked b WHERE b.id=mail_backup_items.id)")?.execute([id])?;
    Ok(true)
}

pub(crate) fn finish(db: &Connection, batch: &str, normal: bool) -> Result<(), AppError> {
    if db.execute(
        "UPDATE mail_backup_cleanups SET state='done',version=version+1,completed_at=?2
        WHERE id=?1 AND state='running' AND NOT EXISTS(SELECT 1 FROM mail_backup_cleanup_items
            WHERE batch_id=?1 AND result IS NULL AND (risk & mail_backup_cleanups.selected)<>0)",
        params![batch, super::now()],
    )? != 1
    {
        return Err(conflict());
    }
    if !normal {
        return Ok(());
    }
    db.execute(
        "UPDATE mail_backup_runs SET accepting=0 WHERE accepting=1",
        [],
    )?;
    db.execute("UPDATE mail_backup_cleanup_order SET epoch=epoch+1", [])?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn check_only(core: &crate::MailxCore, id: &str) -> Result<bool, AppError> {
    let reader = core.read_accounts()?;
    let storage = reader.storage();
    let Some(e) = risk::inspect(&storage.db, id, Check::Read(&storage.blobs))? else {
        return Ok(false);
    };
    core.cleanup_write(|db|{
        let batch:String=db.query_row("SELECT id FROM mail_backup_cleanups WHERE state='running'",[],|r|r.get(0))?;
        let withdrawn=withdraw(db,&batch,id,e.verified.as_ref())?;
        db.execute("UPDATE mail_backup_cleanup_items SET result='checked' WHERE batch_id=?1 AND copy_id=?2",params![batch,id])?;
        Ok(withdrawn)
    })
}
