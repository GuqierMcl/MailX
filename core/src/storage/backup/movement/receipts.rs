//! The absorbed id disappears at settlement. A confirmed IMAP receipt
//! ties the two coordinates together; only equal originals can share a
//! delivery reservation. A digest here never grants access to a file.
use crate::{
    AppError,
    storage::{
        bodies::{BodyIdentity, StoredBlob},
        moves::settlement::PositionChange,
    },
};
use rusqlite::{Connection, OptionalExtension, params};

pub(super) struct Original {
    pub digest: String,
    pub size: i64,
    pub target_content: i64,
    pub side: &'static str,
}

impl Original {
    pub(super) fn record(
        &self,
        db: &Connection,
        source: &str,
        change: &PositionChange,
        content: i64,
    ) -> Result<(), AppError> {
        let Some((other, version)) = &change.absorbed else {
            return Ok(());
        };
        let to = &change.to;
        db.prepare_cached("INSERT INTO mail_backup_move_originals(survivor_id,source_id,content_version,position_version,
            target_id,target_content,target_position,folder_id,folder_path,generation,uid,known_side,raw_sha256,raw_size)
            SELECT ?1,?2,?3,?4,?5,?6,?7,id,remote_name,?9,?10,?11,?12,?13 FROM folders WHERE id=?8")?
            .execute(params![change.message,source,content,to.version,other,self.target_content,version,to.folder,to.generation,to.uid,self.side,self.digest,self.size])?;
        Ok(())
    }
}

/// A target that was restored first owns only its old reservation. A
/// complete matching source can now claim it even if its cache was evicted.
pub(in crate::storage::backup) fn claim_target(
    db: &Connection,
    source: &str,
    id: &str,
    version: i64,
    digest: &str,
    size: i64,
) -> Result<(), AppError> {
    db.prepare_cached("INSERT INTO mail_backup_memberships(copy_id,source_id,original_id,folder_id,folder_path,generation,uid,position_version,content_version)
        SELECT c.id,x.source_id,x.survivor_id,x.folder_id,x.folder_path,x.generation,x.uid,x.position_version,x.content_version
        FROM mail_backup_move_originals x CROSS JOIN mail_backup_deliveries d ON d.source_id=x.source_id
          AND d.original_id=x.target_id AND d.content_version=x.target_content
        CROSS JOIN mail_backup_copies c ON c.id=d.copy_id AND c.trashed_at IS NULL AND c.conflict_key IS NULL AND c.is_current=1
          AND c.raw_sha256=x.raw_sha256 AND c.raw_size=x.raw_size
        WHERE x.survivor_id=?1 AND x.source_id=?2 AND x.content_version=?3 AND x.raw_sha256=?4 AND x.raw_size=?5
          AND NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts f WHERE f.message_id=?1 AND f.source_id=?2 AND f.content_version=?3)
          AND NOT EXISTS(SELECT 1 FROM mail_backup_deliveries l WHERE l.source_id=?2 AND l.original_id=?1 AND l.content_version=?3 AND l.copy_id<>c.id)
        ORDER BY x.position_version DESC LIMIT 1 ON CONFLICT DO NOTHING")?.execute(params![id,source,version,digest,size])?;
    Ok(())
}

/// Use the receipt even if cache refresh already withdrew a link or a
/// restoration consumed the trash snapshot. Keep both files as history.
pub(in crate::storage::backup) fn check_late_original(
    db: &Connection,
    id: &str,
) -> Result<(), AppError> {
    let row = db.prepare_cached(
        "SELECT x.source_id,x.content_version,b.raw_sha256,b.raw_size,
            x.known_side FROM mail_backup_move_originals x
         CROSS JOIN mail_backup_sources s ON s.id=x.source_id AND s.detached_at IS NULL
         CROSS JOIN message_versions v ON v.message_id=x.survivor_id AND v.content_version=x.content_version
         LEFT JOIN message_bodies b ON b.message_id=x.survivor_id AND b.is_partial=0
         LEFT JOIN mail_backup_links l ON l.message_id=x.survivor_id AND l.source_id=s.id AND l.content_version=x.content_version
         LEFT JOIN mail_backup_copies n ON n.id=l.copy_id
         WHERE x.survivor_id=?1 AND NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts f WHERE f.message_id=?1
             AND f.source_id=x.source_id AND f.content_version=x.content_version)
           AND ((b.raw_sha256,b.raw_size)<>(x.raw_sha256,x.raw_size) OR (n.raw_sha256,n.raw_size)<>(x.raw_sha256,x.raw_size))
         LIMIT 1",
    )?.query_row([id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<String>>(2)?,
        r.get::<_,Option<i64>>(3)?,r.get::<_,String>(4)?))).optional()?;
    let Some((source, version, digest, size, side)) = row else {
        return Ok(());
    };
    db.execute(
        "DELETE FROM mail_backup_restore_moves WHERE survivor_id=?1 AND content_version=?2",
        params![id, version],
    )?;
    db.execute("INSERT INTO mail_backup_move_conflicts(message_id,source_id,content_version,prior_sha256,prior_size)
        VALUES(?1,?2,?3,?4,?5) ON CONFLICT(message_id) DO UPDATE SET source_id=excluded.source_id,
            content_version=excluded.content_version,prior_sha256=excluded.prior_sha256,prior_size=excluded.prior_size",
            params![id,source,version,digest.filter(|_|side!="both"),size.filter(|_|side!="both")])?;
    db.execute("UPDATE mail_backup_blob_holds SET disputed=1 WHERE owner_kind='item' AND source_id=?1 AND owner_id IN
        (SELECT id FROM mail_backup_items WHERE current_id=?2 AND content_version=?3 AND state IN ('queued','working','waiting'))",
        params![source,id,version])?;
    let copies=db.prepare_cached("SELECT copy_id FROM mail_backup_deliveries WHERE source_id=?1 AND original_id=?2 AND content_version=?3
        UNION ALL SELECT d.copy_id FROM mail_backup_move_originals x CROSS JOIN mail_backup_deliveries d ON d.source_id=x.source_id
          AND d.original_id=x.target_id AND d.content_version=x.target_content
          WHERE x.survivor_id=?2 AND x.source_id=?1 AND x.content_version=?3
        UNION ALL SELECT copy_id FROM mail_backup_links WHERE source_id=?1 AND message_id=?2 AND content_version=?3")?
        .query_map(params![source,id,version],|r|r.get(0))?.collect::<rusqlite::Result<std::collections::BTreeSet<String>>>()?;
    for copy in copies {
        super::super::save::disputed(db, copy)?;
    }
    if side == "target" {
        // A transferred cache may have been saved before the independent
        // source arrived. Return its paths to the proven target only.
        db.prepare_cached("DELETE FROM mail_backup_inherited_claims WHERE survivor_id=?1 AND source_id=?2 AND content_version=?3")?
            .execute(params![id,source,version])?;
    }
    Ok(())
}

/// The accepted hold owns its frozen coordinate until settlement. Never
/// recover this from the current folder after a second move or deletion.
pub(in crate::storage::backup) fn disputed_target(
    db: &Connection,
    item: &str,
    m: &BodyIdentity,
    blob: &StoredBlob,
) -> Result<Option<BodyIdentity>, AppError> {
    Ok(db.prepare_cached("SELECT target_id,target_content,target_position,folder_id,folder_path,generation,uid
        FROM mail_backup_held_positions WHERE owner_kind='item' AND owner_id=?1 AND raw_sha256=?2 AND raw_size=?3")?
        .query_row(params![item,blob.sha256,blob.size as i64],|r|Ok(BodyIdentity{
            message_id:r.get(0)?,content_version:r.get(1)?,position_version:r.get(2)?,folder_id:r.get(3)?,remote_name:r.get(4)?,uid_validity:r.get(5)?,uid:r.get(6)?,..m.clone()
        })).optional()?)
}

/// The ordinary item coordinates remain valid historical paths. Add that
/// path to the already saved side only if no other copy owns it.
pub(in crate::storage::backup) fn claim_held_target(
    db: &Connection,
    item: &str,
    source: &str,
    m: &BodyIdentity,
    blob: &StoredBlob,
) -> Result<(), AppError> {
    // Either side may have been saved first. Use the exact receipt tied
    // to this item, live for a tombstone or frozen on physical deletion.
    db.prepare_cached("WITH aliases AS MATERIALIZED (
            SELECT a.target_id,a.target_content FROM mail_backup_held_moves a
            WHERE a.owner_kind='item' AND a.owner_id=?1
            UNION ALL
            SELECT x.target_id,x.target_content FROM mail_backup_items i
            CROSS JOIN mail_backup_move_originals x ON x.survivor_id=i.current_id AND x.source_id=?2
              AND x.content_version=coalesce(i.current_content,i.content_version)
            WHERE i.id=?1 AND x.known_side IN ('both','target') AND (x.raw_sha256,x.raw_size)=(?5,?6)
              AND NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts f WHERE f.message_id=x.survivor_id
                  AND f.source_id=x.source_id AND f.content_version=x.content_version)),
        deliveries AS (
            SELECT target_id AS id,target_content AS version FROM aliases
            UNION ALL
            SELECT i.current_id,coalesce(i.current_content,i.content_version) FROM mail_backup_items i
            WHERE i.id=?1 AND EXISTS(SELECT 1 FROM aliases WHERE target_id=?3 AND target_content=?4))
        INSERT INTO mail_backup_memberships(copy_id,source_id,original_id,folder_id,folder_path,generation,uid,position_version,content_version)
        SELECT c.id,c.source_id,?3,?7,?8,?9,?10,?11,?4 FROM deliveries a
        CROSS JOIN mail_backup_deliveries d ON d.source_id=?2 AND d.original_id=a.id AND d.content_version=a.version
        CROSS JOIN mail_backup_copies c ON c.id=d.copy_id AND c.trashed_at IS NULL AND c.is_current=1 AND c.conflict_key IS NULL
        WHERE (c.raw_sha256,c.raw_size)=(?5,?6)
          AND NOT EXISTS(SELECT 1 FROM mail_backup_deliveries p WHERE p.source_id=?2 AND p.original_id=?3 AND p.content_version=?4)
        LIMIT 1 ON CONFLICT DO NOTHING")?
        .execute(params![item,source,m.message_id,m.content_version,blob.sha256,blob.size as i64,
            m.folder_id,m.remote_name,m.uid_validity,m.uid,m.position_version])?;
    Ok(())
}
