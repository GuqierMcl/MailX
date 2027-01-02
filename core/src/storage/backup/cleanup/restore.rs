//! Restore by delivery reservations, never by a digest alone. The original
//! may have disappeared. Rebuilding a live link is an optional last step.
use crate::{
    AppError,
    storage::{
        Storage,
        backup::{identity, policy, reading, save::Document},
        bodies::StoredBlob,
    },
};
use rusqlite::{Connection, OptionalExtension, params};

pub(super) struct Verified {
    pub blob: StoredBlob,
    pub repair: Option<Document>,
}

pub(super) fn verify(
    storage: &Storage,
    batch: &str,
    id: &str,
) -> Result<Option<Verified>, AppError> {
    let blob = storage
        .db
        .prepare_cached(
            "SELECT raw_sha256,raw_size,health IN ('missing','unavailable','corrupt') FROM mail_backup_copies WHERE id=?1 AND trash_batch_id=?2",
        )?
        .query_row([id, batch], |r| {
            Ok((StoredBlob {
                sha256: r.get(0)?,
                size: r.get::<_, u32>(1)?.into(),
            },r.get::<_,bool>(2)?))
        })
        .optional()?;
    let Some((blob, damaged)) = blob else {
        return Ok(None);
    };
    let Some(raw) = storage.blobs.read_for_reuse(&blob).ok().flatten() else {
        return Ok(None);
    };
    let repair = if damaged {
        let Some(document) = Document::repair(&raw, id) else {
            return Ok(None);
        };
        Some(document)
    } else {
        None
    };
    Ok(Some(Verified { blob, repair }))
}

pub(super) fn one(
    db: &Connection,
    batch: &str,
    id: &str,
    verified: Option<&Verified>,
) -> Result<(), AppError> {
    let result = if let Some(verified) = verified {
        recover(db, batch, id, verified)?
    } else {
        "conflict"
    };
    db.prepare_cached("UPDATE mail_backup_cleanup_items SET result=?3 WHERE batch_id=?1 AND copy_id=?2 AND result IN ('trashed','conflict')")?
        .execute(params![batch,id,result])?;
    Ok(())
}

fn recover(
    db: &Connection,
    batch: &str,
    id: &str,
    verified: &Verified,
) -> Result<&'static str, AppError> {
    let blob = &verified.blob;
    if !db.prepare_cached("SELECT EXISTS(SELECT 1 FROM mail_backup_copies c JOIN mail_backup_cleanup_items i ON i.batch_id=c.trash_batch_id AND i.copy_id=c.id
        WHERE c.id=?1 AND c.trash_batch_id=?2 AND c.version=i.trash_version AND c.raw_sha256=?3 AND c.raw_size=?4
        AND i.result IN ('trashed','conflict'))")?.query_row(params![id,batch,blob.sha256,blob.size as i64],|r|r.get::<_,bool>(0))?{return Ok("conflict")}
    // Version validation precedes all repairs. Roll the repair back too if a
    // competing delivery prevents us from consuming the trash snapshot.
    let Some(document) = &verified.repair else {
        return recover_checked(db, id);
    };
    db.execute_batch("SAVEPOINT repair_copy")?;
    document.reindex(db, id)?;
    let result = recover_checked(db, id)?;
    if result == "conflict" {
        db.execute_batch("ROLLBACK TO repair_copy")?;
    } else {
        reading::restore_verified(db, blob, &policy::now())?;
    }
    db.execute_batch("RELEASE repair_copy")?;
    Ok(result)
}

fn recover_checked(db: &Connection, id: &str) -> Result<&'static str, AppError> {
    // The receipt may already prove both originals equal, even when
    // neither is active. Otherwise require an independently saved match
    // or defer the reservation until the next verified save.
    let mapped = db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM mail_backup_restore_moves WHERE copy_id=?1)")?
        .query_row([id], |r| r.get::<_, bool>(0))?;
    if !mapped {
        return by_delivery(db, id);
    }
    db.execute_batch("SAVEPOINT restore_move")?;
    db.prepare_cached(
        "INSERT INTO mail_backup_memberships(copy_id,source_id,original_id,folder_id,folder_path,generation,uid,position_version,content_version)
         SELECT x.copy_id,c.source_id,x.survivor_id,t.folder_id,x.folder_path,t.generation,t.uid,x.position_version,x.content_version
         FROM mail_backup_restore_moves x JOIN mail_backup_trash_links t USING(copy_id,message_id)
         JOIN mail_backup_copies c ON c.id=x.copy_id AND c.conflict_key IS NULL AND c.trashed_at IS NOT NULL
         WHERE x.copy_id=?1 AND (x.source_confirmed=1 OR EXISTS(
            SELECT 1 FROM mail_backup_deliveries d JOIN mail_backup_copies n ON n.id=d.copy_id
            WHERE d.source_id=c.source_id AND d.original_id=x.survivor_id AND d.content_version=x.content_version
              AND n.raw_sha256=c.raw_sha256 AND n.raw_size=c.raw_size))
         AND NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts f WHERE f.message_id=x.survivor_id
            AND f.source_id=c.source_id AND f.content_version=x.content_version) ON CONFLICT DO NOTHING",
    )?.execute([id])?;
    let result = by_delivery(db, id)?;
    if result == "conflict" {
        db.execute_batch("ROLLBACK TO restore_move")?;
    }
    db.execute_batch("RELEASE restore_move")?;
    Ok(result)
}

fn by_delivery(db: &Connection, id: &str) -> Result<&'static str, AppError> {
    // Conflicting destinations (including two labels already split by A2)
    // must remain separate until an independent identity check resolves them.
    // Exchange can advance the change key while a delivery is in trash.
    // Consider the current version of that delivery too, then require the
    // same verified bytes before transferring any historical membership.
    let targets=db.prepare_cached("SELECT d.copy_id FROM mail_backup_memberships h JOIN mail_backup_deliveries d
        ON d.source_id=h.source_id AND d.original_id=h.original_id
        JOIN mail_backup_copies n ON n.id=d.copy_id JOIN mail_backup_sources s ON s.id=h.source_id
        JOIN mail_backup_copies old ON old.id=h.copy_id
        WHERE h.copy_id=?1 AND (d.content_version=h.content_version OR
            (s.backend IN ('ews','graph') AND old.is_current=1 AND n.is_current=1))
        UNION SELECT n.id FROM mail_backup_copies c JOIN mail_backup_copies n ON n.source_id=c.source_id AND n.object_key=c.object_key
            WHERE c.id=?1 AND c.is_current=1 AND n.trashed_at IS NULL AND n.is_current=1 AND n.object_key IS NOT NULL LIMIT 2")?
        .query_map([id],|r|r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    match targets.as_slice() {
        [] => restore_unclaimed(db, id, false),
        [winner] => {
            let shared=db.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM mail_backup_memberships h JOIN mail_backup_deliveries d ON d.source_id=h.source_id
                    AND d.original_id=h.original_id WHERE h.copy_id=c.id AND d.copy_id=n.id AND (d.content_version=h.content_version OR
                    (c.is_current=1 AND n.is_current=1 AND EXISTS(SELECT 1 FROM mail_backup_sources s WHERE s.id=c.source_id AND s.backend IN ('ews','graph')))))
                 FROM mail_backup_copies c JOIN mail_backup_copies n ON n.source_id=c.source_id
                 WHERE c.id=?1 AND n.id=?2 AND n.trashed_at IS NULL AND n.health='healthy' AND n.raw_sha256=c.raw_sha256 AND n.raw_size=c.raw_size
                 AND c.conflict_key IS NULL AND n.conflict_key IS NULL AND (c.object_key IS NULL OR n.object_key IS NULL OR n.object_key=c.object_key)")?
                .query_row([id,winner],|r|r.get::<_,bool>(0)).optional()?;
            match shared {
                None => return Ok("conflict"),
                Some(false) => return restore_unclaimed(db, id, true),
                Some(true) => {}
            }
            db.prepare_cached("INSERT INTO mail_backup_memberships SELECT ?2,source_id,original_id,folder_id,folder_path,generation,uid,position_version,content_version
                FROM mail_backup_memberships WHERE copy_id=?1 ON CONFLICT(copy_id,original_id,folder_id,generation,uid,content_version) DO NOTHING")?.execute([id,winner])?;
            relink(db, id, winner)?;
            identity::merge_results(db, winner, id)?;
            reconcile_labels(db, winner)?;
            Ok("existing")
        }
        _ => Ok("conflict"),
    }
}

// If only the old object number matches, a distinct delivery may already
// hold that key. Drop the frozen key provisionally and keep the changes
// only if ordinary A2 reconciliation proves the live labels can merge.
fn restore_unclaimed(db: &Connection, id: &str, key_taken: bool) -> Result<&'static str, AppError> {
    if key_taken {
        db.execute_batch("SAVEPOINT restore_label")?;
    }
    db.prepare_cached("UPDATE mail_backup_copies SET trashed_at=NULL,trash_batch_id=NULL,version=version+1,verified_at=?2,
        object_key=CASE WHEN ?3 THEN NULL ELSE object_key END WHERE id=?1")?
        .execute(params![id,super::now(),key_taken])?;
    relink(db, id, id)?;
    db.prepare_cached("DELETE FROM mail_backup_trash_links WHERE copy_id=?1")?
        .execute([id])?;
    let merged = reconcile_labels(db, id)?;
    if key_taken {
        if !merged {
            db.execute_batch("ROLLBACK TO restore_label; RELEASE restore_label")?;
            return Ok("conflict");
        }
        db.execute_batch("RELEASE restore_label")?;
    }
    Ok(if merged { "existing" } else { "restored" })
}

// Return true if a verified sibling already held the delivery. A2 still
// decides which current positions are eligible. Never group by digest alone.
fn reconcile_labels(db: &Connection, id: &str) -> Result<bool, AppError> {
    let labels = db.prepare_cached(
        "SELECT l.message_id,p.account_id,p.mailbox_source_id,m.folder_id,m.uid_validity
        FROM mail_backup_links l CROSS JOIN message_provider_identities p ON p.message_id=l.message_id
        CROSS JOIN messages m ON m.id=l.message_id
        WHERE l.copy_id=?1 AND p.kind='gmail_message_id' AND p.conflicted=0",
    )?
    .query_map([id], |r| {
        let target = crate::storage::messages::SyncTarget {
            account_id: r.get(1)?,
            mailbox_source_id: r.get(2)?,
            folder_id: r.get(3)?,
            uid_validity: r.get(4)?,
        };
        Ok((r.get::<_, String>(0)?, target))
    })?
    .collect::<rusqlite::Result<Vec<_>>>()?;
    if labels.is_empty() {
        return Ok(false);
    }
    for (message, target) in labels {
        identity::observe(db, &target, &message)?;
    }
    Ok(!db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM mail_backup_copies WHERE id=?1)")?
        .query_row([id], |r| r.get::<_, bool>(0))?)
}

fn relink(db: &Connection, old: &str, target: &str) -> Result<(), AppError> {
    // Resolve the handful of saved coordinates before opening messages.
    // Otherwise SQLite may scan the whole account for every restored copy.
    db.prepare_cached(RELINK)?.execute([old, target])?;
    super::super::refresh_copy_date(db, target)?;
    Ok(())
}

// The target id is gone and the old source has moved. For a restored
// pair require both original memberships, the exact receipt and verified
// bytes. Send that candidate through the same live-position checks.
const RELINK:&str="INSERT INTO mail_backup_links(message_id,source_id,copy_id,position_version,content_version)
        WITH positions AS MATERIALIZED (
            SELECT message_id,position_version,content_version,folder_id,generation,uid
            FROM mail_backup_trash_links WHERE copy_id=?1
            UNION ALL
            SELECT x.survivor_id,x.position_version,x.content_version,x.folder_id,x.generation,x.uid
            FROM mail_backup_memberships h CROSS JOIN mail_backup_move_originals x
              ON x.survivor_id=h.original_id AND x.source_id=h.source_id AND x.content_version=h.content_version
            CROSS JOIN mail_backup_copies n ON n.id=h.copy_id AND (n.raw_sha256,n.raw_size)=(x.raw_sha256,x.raw_size)
            WHERE h.copy_id=?2 AND x.known_side='both'
              AND EXISTS(SELECT 1 FROM mail_backup_memberships t WHERE t.copy_id=h.copy_id AND t.original_id=x.target_id
                AND t.content_version=x.target_content AND (t.folder_id,t.generation,t.uid)=(x.folder_id,x.generation,x.uid))
              AND EXISTS(SELECT 1 FROM mail_backup_memberships p WHERE p.copy_id=h.copy_id AND p.original_id=x.survivor_id
                AND p.content_version=x.content_version AND p.position_version<x.position_version))
        SELECT t.message_id,c.source_id,c.id,t.position_version,t.content_version FROM positions t
        JOIN mail_backup_copies c ON c.id=?2 AND c.trashed_at IS NULL AND c.is_current=1 AND c.health='healthy' AND c.conflict_key IS NULL
        JOIN mail_backup_sources s ON s.id=c.source_id AND s.detached_at IS NULL
        CROSS JOIN messages m ON m.id=t.message_id AND m.account_id=s.account_id AND m.mailbox_source_id=s.mailbox_source_id
          AND m.folder_id=t.folder_id AND m.uid=t.uid AND m.uid_validity=t.generation
        LEFT JOIN message_versions v ON v.message_id=m.id
        WHERE t.position_version=coalesce(v.position_version,0) AND t.content_version=coalesce(v.content_version,0)
          AND (m.sync_link_state='linked' OR s.backend='pop3') AND m.remote_state IN ('present','deleted')
          AND NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts x WHERE x.message_id=m.id AND x.source_id=c.source_id AND x.content_version=t.content_version)
          AND NOT EXISTS(SELECT 1 FROM message_moves WHERE message_id=m.id)
          AND NOT EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=m.id)
          AND NOT EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=m.id)
          AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id)
          AND NOT EXISTS(SELECT 1 FROM message_provider_identities WHERE message_id=m.id AND conflicted=1)
          AND NOT EXISTS(SELECT 1 FROM message_bodies b WHERE b.message_id=m.id AND b.is_partial=0 AND (b.raw_sha256<>c.raw_sha256 OR b.raw_size<>c.raw_size))
        ON CONFLICT(message_id) DO NOTHING";

#[cfg(test)]
#[test]
fn restoring_a_copy_does_not_scan_the_mailbox() {
    let dir = tempfile::TempDir::new().unwrap();
    let core = crate::accounts::AccountService::open(
        dir.path(),
        std::sync::Arc::new(crate::secrets::test_support::MemorySecrets::default()),
    )
    .unwrap();
    let plan = core
        .storage()
        .db
        .prepare(&format!("EXPLAIN QUERY PLAN {RELINK}"))
        .unwrap()
        .query_map(["old", "new"], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|s| s.starts_with("SEARCH m ") && s.contains("(id=?)")),
        "{plan:?}"
    );
}
