//! The move receipt and the work that follows it must commit together. A
//! destination may have been synchronized before the receipt was processed.
mod receipts;
use crate::{AppError, storage::moves::settlement::PositionChange};
pub(super) use receipts::{check_late_original, claim_held_target, claim_target, disputed_target};
use rusqlite::{Connection, OptionalExtension, params};

pub(in crate::storage) struct Landing {
    source: String,
    linked: Option<String>,
    absorption: Absorption,
}

#[derive(Default)]
struct Absorption {
    matching_trash: Vec<String>,
    original: Option<receipts::Original>,
}

/// A reversible delete hides the complete cache from new reservations.
/// Transfer it to any already accepted, unvisited coordinate first.
pub(in crate::storage) fn freeze(
    db: &Connection,
    id: &str,
    version: Option<i64>,
) -> Result<(), AppError> {
    db.prepare_cached("INSERT INTO mail_backup_items(id,run_id,original_id,folder_id,generation,uid,position_version,
                content_version,original_at,time_basis,current_id,state)
            SELECT lower(hex(randomblob(16))),run_id,original_id,folder_id,generation,uid,position_version,
                content_version,original_at,basis,original_id,initial_state
            FROM mail_backup_before_change WHERE original_id=?1 AND (?2 IS NULL OR position_version=?2) ON CONFLICT DO NOTHING")?.execute(params![id,version])?;
    Ok(())
}

/// A receipt can join two rows after both reading caches were evicted.
/// Compare the independent originals while both local ids still exist.
/// Exchange receipts require a separate mapping revalidation instead.
fn check_absorption(
    db: &Connection,
    source: &str,
    change: &PositionChange,
    other: &str,
    version: i64,
) -> Result<Absorption, AppError> {
    let mut stmt = db.prepare_cached(
        "WITH positions AS MATERIALIZED (
            SELECT m.id,m.folder_id,m.uid_validity,m.uid,coalesce(v.content_version,0) AS content,coalesce(v.position_version,0) AS position,
                CASE WHEN m.id=?2 THEN ?3 ELSE ?5 END AS prior
            FROM messages m JOIN mail_backup_sources s ON s.id=?1 AND s.account_id=m.account_id
              AND s.mailbox_source_id=m.mailbox_source_id AND s.backend='imapSmtp'
            LEFT JOIN message_versions v ON v.message_id=m.id WHERE m.id IN (?2,?4))
         SELECT p.id,h.raw_sha256,h.raw_size,h.owner_id,NULL,NULL FROM positions p
           CROSS JOIN mail_backup_items i ON i.current_id=p.id AND i.state IN ('queued','waiting','working')
           CROSS JOIN mail_backup_blob_holds h ON h.owner_kind='item' AND h.owner_id=i.id AND h.source_id=?1
           WHERE coalesce(i.current_position,i.position_version) IN (p.prior,p.position)
             AND i.content_version=p.content AND coalesce(i.current_content,i.content_version)=p.content
         UNION ALL
         SELECT p.id,c.raw_sha256,c.raw_size,NULL,c.id,NULL FROM positions p
           CROSS JOIN mail_backup_links l ON l.message_id=p.id AND l.source_id=?1
           CROSS JOIN mail_backup_copies c ON c.id=l.copy_id
           WHERE l.position_version=p.prior AND l.content_version=p.content AND c.trashed_at IS NULL AND c.is_current=1
         UNION ALL
         SELECT p.id,c.raw_sha256,c.raw_size,NULL,c.id,NULL FROM positions p
           CROSS JOIN mail_backup_deliveries d ON d.source_id=?1 AND d.original_id=p.id AND d.content_version=p.content
           CROSS JOIN mail_backup_copies c ON c.id=d.copy_id AND c.trashed_at IS NULL
         UNION ALL
         SELECT p.id,c.raw_sha256,c.raw_size,NULL,NULL,c.id FROM positions p
           CROSS JOIN mail_backup_trash_links t ON t.message_id=p.id AND t.position_version=p.prior
             AND t.content_version=p.content AND t.folder_id=p.folder_id AND t.generation=p.uid_validity AND t.uid=p.uid
           CROSS JOIN mail_backup_copies c ON c.id=t.copy_id AND c.source_id=?1 AND c.trashed_at IS NOT NULL
         UNION ALL
         SELECT p.id,x.raw_sha256,x.raw_size,NULL,NULL,NULL FROM positions p
           CROSS JOIN mail_backup_move_originals x ON x.survivor_id=p.id AND x.source_id=?1 AND x.content_version=p.content
         UNION ALL
         SELECT p.id,NULL,NULL,NULL,NULL,NULL FROM positions p
           CROSS JOIN mail_backup_move_conflicts x ON x.message_id=p.id AND x.source_id=?1 AND x.content_version=p.content
         UNION ALL
         SELECT p.id,b.raw_sha256,b.raw_size,NULL,NULL,NULL FROM positions p
           CROSS JOIN message_bodies b ON b.message_id=p.id WHERE b.is_partial=0",
    )?;
    let mut rows = stmt.query(params![
        source,
        change.message,
        change.from.version,
        other,
        version
    ])?;
    let mut first = None;
    let mut mismatch = false;
    let mut holds = Vec::new();
    let mut copies = std::collections::BTreeSet::new();
    let mut prior = None;
    let mut ambiguous = false;
    let mut matching_trash = Vec::new();
    let mut target_known = false;
    let mut protected = false;
    while let Some(row) = rows.next()? {
        let own = row.get::<_, String>(0)? == change.message;
        let Some(digest) = row.get::<_, Option<String>>(1)? else {
            // Neither a second move nor a cache eviction clears a veto.
            mismatch = true;
            ambiguous |= own;
            continue;
        };
        let raw = (digest, row.get::<_, i64>(2)?);
        let trash = row.get::<_, Option<String>>(5)?;
        let hold = row.get::<_, Option<String>>(3)?;
        let copy = row.get::<_, Option<String>>(4)?;
        protected |= trash.is_some() || hold.is_some() || copy.is_some();
        if !own {
            target_known = true;
            matching_trash.extend(trash);
        } else {
            ambiguous |= prior.as_ref().is_some_and(|p| p != &raw);
            prior = Some(raw.clone());
        }
        if let Some(reference) = &first {
            mismatch |= reference != &raw;
        } else {
            first = Some(raw);
        }
        holds.extend(hold);
        copies.extend(copy);
    }
    if mismatch {
        // Only the surviving row's independent cache can identify its bytes
        // for later tasks. Never authorize a loan from a hold or from trash.
        db.prepare_cached(
            "INSERT INTO mail_backup_move_conflicts(message_id,source_id,content_version,prior_sha256,prior_size)
             SELECT m.id,?1,coalesce(v.content_version,0),b.raw_sha256,b.raw_size
             FROM messages m LEFT JOIN message_versions v ON v.message_id=m.id
             LEFT JOIN message_bodies b ON b.message_id=m.id AND b.is_partial=0 AND m.body_state='ready' AND NOT ?3
             WHERE m.id=?2 ON CONFLICT(message_id) DO UPDATE SET source_id=excluded.source_id,
                 content_version=excluded.content_version,prior_sha256=excluded.prior_sha256,prior_size=excluded.prior_size
             WHERE source_id<>excluded.source_id OR content_version<>excluded.content_version",
        )?.execute(params![source, change.message, ambiguous])?;
        for item in holds {
            db.prepare_cached("UPDATE mail_backup_blob_holds SET disputed=1 WHERE owner_kind='item' AND owner_id=?1")?.execute([item])?;
        }
        for copy in copies {
            super::save::disputed(db, copy)?;
        }
    }
    if mismatch || !protected {
        return Ok(Absorption::default());
    }
    let target_content = db
        .prepare_cached(
            "SELECT coalesce((SELECT content_version FROM message_versions WHERE message_id=?1),0)",
        )?
        .query_row([other], |r| r.get(0))?;
    let original = first.map(|(digest, size)| receipts::Original {
        digest,
        size,
        target_content,
        side: if prior.is_none() {
            "target"
        } else if target_known {
            "both"
        } else {
            "source"
        },
    });
    Ok(Absorption {
        matching_trash,
        original,
    })
}

pub(in crate::storage) fn before_landing(
    db: &Connection,
    change: &PositionChange,
) -> Result<Option<Landing>, AppError> {
    let Some(source)=db.prepare_cached(
        "SELECT id FROM mail_backup_sources WHERE account_id=?1 AND mailbox_source_id=?2 AND detached_at IS NULL"
    )?.query_row(params![change.account,change.source],|r|r.get::<_,String>(0)).optional()? else {return Ok(None)};
    freeze(db, &change.message, Some(change.from.version))?;
    let absorption = if let Some((other, version)) = &change.absorbed {
        freeze(db, other, Some(*version))?;
        check_absorption(db, &source, change, other, *version)?
    } else {
        Absorption::default()
    };
    let mut linked: Option<String> = None;
    for (id, version) in std::iter::once((&change.message, change.from.version))
        .chain(change.absorbed.as_ref().map(|(id, v)| (id, *v)))
    {
        let copy=db.query_row("SELECT l.copy_id FROM mail_backup_links l
            JOIN mail_backup_copies c ON c.id=l.copy_id LEFT JOIN message_versions v ON v.message_id=l.message_id
            WHERE l.message_id=?1 AND l.source_id=?2 AND l.position_version=?3 AND l.content_version=coalesce(v.content_version,0)
            AND c.health='healthy' AND c.is_current=1 AND c.trashed_at IS NULL AND c.conflict_key IS NULL",
            params![id,source,version],|r|r.get::<_,String>(0)).optional()?;
        let Some(copy) = copy else { continue };
        if let Some(first) = &linked {
            if first == &copy {
                continue;
            }
            let equal: bool = db.query_row(
                "SELECT a.raw_sha256=b.raw_sha256 AND a.raw_size=b.raw_size
                AND (a.object_key IS NULL OR b.object_key IS NULL OR a.object_key=b.object_key)
                FROM mail_backup_copies a JOIN mail_backup_copies b ON b.id=?2 WHERE a.id=?1",
                params![first, copy],
                |r| r.get(0),
            )?;
            if equal {
                super::identity::merge(db, first, &copy)?;
            } else {
                db.execute("UPDATE mail_backup_copies SET conflict_key=coalesce(object_key,id),object_key=NULL,
                    version=version+1 WHERE id IN (?1,?2)",params![first,copy])?;
                db.execute(
                    "DELETE FROM mail_backup_links WHERE copy_id IN (?1,?2)",
                    params![first, copy],
                )?;
                linked = None;
            }
        } else {
            linked = Some(copy)
        }
    }
    if let Some((other, _)) = &change.absorbed {
        db.execute("INSERT INTO message_original_dates(message_id,original_at,basis)
            SELECT ?1,original_at,basis FROM message_original_dates WHERE message_id=?2 ON CONFLICT DO NOTHING",
            params![change.message,other])?;
    }
    Ok(Some(Landing {
        source,
        linked,
        absorption,
    }))
}

/// Verification changes the row's position epoch on isolation and again
/// on return. A manual request can have registered on either side of the
/// handoff. Only resume items bound to one of those verified positions.
pub(in crate::storage) fn resolved(
    db: &Connection,
    id: &str,
    original: i64,
    isolated: i64,
) -> Result<(), AppError> {
    let resumed = db.prepare_cached(
        "UPDATE mail_backup_items SET
            (current_position,current_content)=(SELECT position_version,content_version
                FROM message_versions WHERE message_id=?1),
            lease=lease+1,
            state=CASE WHEN state='waiting' AND reason<>'pendingPosition' THEN state ELSE 'queued' END,
            reason=nullif(reason,'pendingPosition'),
            due_at=CASE WHEN reason='pendingPosition' THEN '' ELSE due_at END
         WHERE current_id=?1 AND coalesce(current_position,position_version) IN (?2,?3)
           AND state IN ('working','queued','waiting') AND EXISTS(
             SELECT 1 FROM mail_backup_runs r JOIN mail_backup_sources s ON s.id=r.source_id
             JOIN messages m ON m.account_id=s.account_id AND m.mailbox_source_id=s.mailbox_source_id
             WHERE r.id=mail_backup_items.run_id AND r.state IN ('registering','running')
               AND s.detached_at IS NULL AND m.id=?1 AND m.sync_link_state='linked')",
    )?.execute(params![id,original,isolated])?;
    if resumed != 0 {
        hold_verified_body(db, id)?;
    }
    Ok(())
}

/// Absorbing an already synchronized destination transfers its body *after*
/// the ready-state trigger ran. Recheck once the receipt and the task agree.
fn hold_verified_body(db: &Connection, id: &str) -> Result<(), AppError> {
    // Both direct receipts and items accepted during isolation pass here.
    // The two ids now share one cache. Never assign the other delivery's
    // bytes to a pre-existing item that has no protected original of its own.
    if let Some(source) = db.prepare_cached(
        "SELECT x.source_id FROM mail_backup_move_conflicts x JOIN message_versions v USING(message_id)
         JOIN mail_backup_sources s ON s.id=x.source_id AND s.detached_at IS NULL
         WHERE x.message_id=?1 AND x.content_version=v.content_version",
    )?.query_row([id], |r| r.get::<_, String>(0)).optional()? {
        db.prepare_cached(
            "UPDATE mail_backup_items AS i SET state='failed',reason='conflict',lease=lease+1
             WHERE current_id=?1 AND state IN ('queued','waiting')
               AND (current_position,current_content)=(SELECT position_version,content_version FROM message_versions WHERE message_id=?1)
               AND EXISTS(SELECT 1 FROM mail_backup_runs WHERE id=i.run_id AND source_id=?2 AND state IN ('registering','running'))
               AND NOT EXISTS(SELECT 1 FROM mail_backup_blob_holds h WHERE h.owner_kind='item'
                   AND h.owner_id=i.id AND h.source_id=?2 AND h.disputed=1)",
        )?.execute(params![id,source])?;
        return super::identity::invalidate_other_labels(db, id);
    }
    db.prepare_cached(
        "INSERT INTO mail_backup_blob_holds(owner_kind,owner_id,source_id,raw_sha256,raw_size,disputed)
         SELECT 'item',i.id,s.id,b.raw_sha256,b.raw_size,0
         FROM messages m JOIN message_versions v ON v.message_id=m.id
         JOIN message_bodies b ON b.message_id=m.id
         JOIN mail_backup_items i ON i.current_id=m.id AND i.current_position=v.position_version
         JOIN mail_backup_runs r ON r.id=i.run_id JOIN mail_backup_sources s ON s.id=r.source_id
         WHERE m.id=?1 AND m.body_state='ready' AND b.is_partial=0 AND i.state IN ('queued','waiting')
           AND i.current_content=v.content_version AND i.content_version=v.content_version
           AND s.account_id=m.account_id AND s.mailbox_source_id=m.mailbox_source_id AND s.detached_at IS NULL
           AND b.raw_size>0 AND length(b.raw_sha256)=64 AND b.raw_sha256 NOT GLOB '*[^0-9a-f]*'
           AND NOT EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=m.id)
           AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id)
         ON CONFLICT(owner_kind,owner_id) DO UPDATE SET disputed=1
         WHERE mail_backup_blob_holds.raw_sha256<>excluded.raw_sha256 OR mail_backup_blob_holds.raw_size<>excluded.raw_size",
    )?.execute([id])?;
    super::identity::invalidate_other_labels(db, id)
}

impl Landing {
    pub(in crate::storage) fn follow(
        mut self,
        db: &Connection,
        change: &PositionChange,
        revalidate: bool,
    ) -> Result<(), AppError> {
        let to = &change.to;
        let id = &change.message;
        let content: i64 = db.query_row(
            "SELECT coalesce((SELECT content_version FROM message_versions WHERE message_id=?1),0)",
            [id],
            |r| r.get(0),
        )?;
        // Revoke in-flight callbacks on both positions. Keep frozen coordinates
        // for the result even when the new position is outside the selection.
        for (old, version) in std::iter::once((id, change.from.version))
            .chain(change.absorbed.as_ref().map(|(id, v)| (id, *v)))
        {
            db.execute("UPDATE mail_backup_items SET current_id=?3,current_position=?4,current_content=?5,
                    lease=lease+1,state='queued'
                WHERE current_id=?1 AND coalesce(current_position,position_version)=?2
                    AND state IN ('working','queued','waiting') AND run_id IN
                    (SELECT id FROM mail_backup_runs WHERE source_id=?6 AND state IN ('registering','running'))",
                params![old,version,id,to.version,content,self.source])?;
        }
        db.execute("UPDATE mail_backup_items SET state='stopped',reason='outsideSelection',lease=lease+1
            WHERE current_id=?1 AND state IN ('queued','working','waiting','unknown') AND run_id IN
            (SELECT id FROM mail_backup_runs WHERE source_id=?2 AND policy_epoch IS NOT NULL)
            AND NOT EXISTS(SELECT 1 FROM mail_backup_policy_folders WHERE source_id=?2 AND folder_id=?3)",
            params![id,self.source,to.folder])?;
        super::increment::receive(db, &to.folder, to.generation, &[to.uid])?;
        let mut source_confirmed = false;
        if !revalidate && let Some(original) = self.absorption.original {
            original.record(db, &self.source, change, content)?;
            // A target-only receipt must not reserve a missing source's
            // delivery before its first independent full read.
            if original.side == "target" {
                self.linked = None;
            } else if original.side == "both" {
                source_confirmed = true;
                claim_target(
                    db,
                    &self.source,
                    id,
                    content,
                    &original.digest,
                    original.size,
                )?;
            }
        }
        if !revalidate && let Some(copy) = self.linked {
            db.execute("INSERT INTO mail_backup_links(message_id,source_id,copy_id,position_version,content_version)
                SELECT ?1,?2,?3,?4,?5 WHERE NOT EXISTS (SELECT 1 FROM message_bodies b
                    JOIN mail_backup_copies c ON c.id=?3 WHERE b.message_id=?1 AND b.is_partial=0
                    AND (b.raw_sha256<>c.raw_sha256 OR b.raw_size<>c.raw_size))
                ON CONFLICT(message_id) DO UPDATE SET position_version=excluded.position_version,
                    content_version=excluded.content_version,copy_id=excluded.copy_id",
                params![id,self.source,copy,to.version,content])?;
        }
        if !revalidate && let Some((other, _)) = &change.absorbed {
            for copy in self.absorption.matching_trash {
                db.prepare_cached(
                    "INSERT INTO mail_backup_restore_moves(copy_id,message_id,survivor_id,content_version,position_version,folder_path,source_confirmed)
                     SELECT ?1,?2,?3,?4,?5,remote_name,?7 FROM folders WHERE id=?6",
                )?.execute(params![copy,other,id,content,to.version,to.folder,source_confirmed])?;
            }
            hold_verified_body(db, id)?;
        }
        Ok(())
    }
}
