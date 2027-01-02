//! Register the positions actually committed by the protocol writer. A
//! failed registration may be isolated only if its coverage gap is durable.
use crate::AppError;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

struct Selection {
    source: String,
    epoch: i64,
    since: Option<String>,
}

fn isolated(
    db: &Connection,
    selection: &Selection,
    folder: &str,
    generation: u32,
    write: impl FnOnce() -> Result<bool, AppError>,
) -> Result<bool, AppError> {
    debug_assert!(!db.is_autocommit());
    db.execute_batch("SAVEPOINT register_backup")?;
    match write() {
        Ok(changed) => {
            db.execute_batch("RELEASE register_backup")?;
            Ok(changed)
        }
        Err(_) => {
            db.execute_batch("ROLLBACK TO register_backup; RELEASE register_backup")?;
            db.execute("INSERT INTO mail_backup_gaps(source_id,epoch,folder_id,generation,reason,first_seen,last_seen)
                VALUES(?1,?2,?3,?4,'registration',CURRENT_TIMESTAMP,CURRENT_TIMESTAMP)
                ON CONFLICT DO UPDATE SET last_seen=excluded.last_seen,rechecked_at=NULL",
                params![selection.source,selection.epoch,folder,generation])?;
            Ok(true)
        }
    }
}

pub(in crate::storage) fn receive(
    db: &Connection,
    folder: &str,
    generation: u32,
    uids: &[u32],
) -> Result<bool, AppError> {
    if uids.is_empty() {
        return Ok(false);
    }
    let Some(policy)=db.prepare_cached("SELECT p.source_id,p.epoch,p.since FROM mail_backup_policy_folders f
        JOIN mail_backup_policies p USING(source_id) JOIN mail_backup_sources s ON s.id=p.source_id
        JOIN folders d ON d.id=f.folder_id AND d.account_id=s.account_id AND d.mailbox_source_id=s.mailbox_source_id
        WHERE f.folder_id=?1 AND p.state<>'off' AND s.detached_at IS NULL AND d.selectable=1 AND d.origin='remote' AND d.move_retention=0")?
        .query_row([folder],|r|Ok(Selection{source:r.get(0)?,epoch:r.get(1)?,since:r.get(2)?})).optional()? else{return Ok(false)};
    isolated(db, &policy, folder, generation, || {
        let mut changed = false;
        let mut stmt=db.prepare_cached("SELECT m.id,d.original_at,d.basis,coalesce(v.position_version,0),coalesce(v.content_version,0)
            FROM messages m LEFT JOIN message_original_dates d ON d.message_id=m.id LEFT JOIN message_versions v ON v.message_id=m.id
            WHERE m.folder_id=?1 AND m.uid_validity=?2 AND m.uid=?3 AND m.remote_state='present'
            AND NOT EXISTS(SELECT 1 FROM mail_backup_links l JOIN mail_backup_copies c ON c.id=l.copy_id
                JOIN mail_backup_memberships h ON h.copy_id=c.id AND h.original_id=m.id AND h.folder_id=m.folder_id AND h.generation=m.uid_validity AND h.uid=m.uid
                WHERE l.message_id=m.id AND l.source_id=?4 AND l.position_version=coalesce(v.position_version,0)
                AND l.content_version=coalesce(v.content_version,0) AND c.trashed_at IS NULL AND c.health='healthy'
                AND c.is_current=1 AND c.conflict_key IS NULL)")?;
        for uid in uids {
            let Some((id, at, basis, position, content)) = stmt
                .query_row(params![folder, generation, uid, policy.source], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                })
                .optional()?
            else {
                continue;
            };
            let unknown = policy.since.is_some() && at.is_none();
            let outside = matches!((&policy.since,&at),(Some(start),Some(time)) if time<start);
            if !unknown && policy.since.is_some() {
                // A date can become known after a partial run. Retain the
                // original receipt, but settle its outstanding uncertainty.
                changed|=db.prepare_cached("UPDATE mail_backup_items SET state='stopped',reason='dateResolved',lease=lease+1
                    WHERE current_id=?1 AND (state='unknown' OR (?4 AND state IN ('working','waiting','queued')))
                    AND run_id IN (SELECT id FROM mail_backup_runs WHERE source_id=?2 AND policy_epoch=?3)")?
                    .execute(params![id,policy.source,policy.epoch,outside])?>0;
            }
            if outside {
                continue;
            }
            if db.prepare_cached("SELECT EXISTS(SELECT 1 FROM mail_backup_items i JOIN mail_backup_runs r ON r.id=i.run_id
                WHERE i.current_id=?1 AND r.source_id=?2 AND r.policy_epoch=?3 AND i.state IN ('queued','working','waiting','unknown','failed')
                AND coalesce(i.current_position,i.position_version)=?4 AND coalesce(i.current_content,i.content_version)=?5
                AND i.folder_id=?6 AND i.generation=?7 AND i.uid=?8)")?
                .query_row(params![id,policy.source,policy.epoch,position,content,folder,generation,uid],|r|r.get::<_,bool>(0))? {continue}
            let run = accepting(db, &policy, folder, generation, *uid)?;
            db.prepare_cached(
                "INSERT INTO mail_backup_run_folders(run_id,folder_id,folder_path,done)
                SELECT ?1,id,remote_name,1 FROM folders WHERE id=?2 ON CONFLICT DO NOTHING",
            )?
            .execute(params![run, folder])?;
            db.prepare_cached("INSERT INTO mail_backup_items(id,run_id,original_id,folder_id,generation,uid,position_version,
                content_version,original_at,time_basis,current_id,state)
                VALUES(lower(hex(randomblob(16))),?1,?2,?3,?4,?5,?6,?7,?8,?9,?2,?10)")?
                .execute(params![run,id,folder,generation,uid,position,content,at,basis,if unknown{"unknown"}else{"queued"}])?;
            changed = true;
        }
        Ok(changed)
    })
}

fn accepting(
    db: &Connection,
    policy: &Selection,
    folder: &str,
    generation: u32,
    uid: u32,
) -> Result<String, AppError> {
    if let Some((id,full))=db.prepare_cached("SELECT r.id,
        EXISTS(SELECT 1 FROM mail_backup_items i WHERE i.run_id=r.id AND i.folder_id=?2 AND i.generation=?3 AND i.uid=?4)
        OR EXISTS(SELECT 1 FROM mail_backup_items i WHERE i.run_id=r.id LIMIT 1 OFFSET 49)
        FROM mail_backup_runs r WHERE r.source_id=?1 AND r.accepting=1")?
        .query_row(params![policy.source,folder,generation,uid],|r|Ok((r.get::<_,String>(0)?,r.get::<_,bool>(1)?))).optional()?{
        if !full {return Ok(id)}
        db.execute("UPDATE mail_backup_runs SET accepting=0 WHERE id=?1",[&id])?;
    }
    let id = Uuid::new_v4().to_string();
    db.prepare_cached("INSERT INTO mail_backup_runs(id,source_id,binding_version,request_id,request_hash,since,time_zone,created_at,state,policy_epoch,accepting)
        SELECT ?1,p.source_id,s.version,'auto:'||?1,'',p.since,p.time_zone,?3,'running',p.epoch,1
        FROM mail_backup_policies p JOIN mail_backup_sources s ON p.source_id=s.id WHERE p.source_id=?2")?
        .execute(params![id,policy.source,super::policy::now()])?;
    Ok(id)
}

pub(in crate::storage) fn skip(
    db: &Connection,
    account: &str,
    mailbox: &str,
    uidl: &str,
) -> Result<bool, AppError> {
    let Some((source,epoch))=db.prepare_cached("SELECT s.id,coalesce(p.epoch,0) FROM mail_backup_sources s LEFT JOIN mail_backup_policies p ON p.source_id=s.id
        WHERE s.account_id=?1 AND s.mailbox_source_id=?2 AND s.detached_at IS NULL AND (p.state IN ('enabled','paused') OR
        EXISTS(SELECT 1 FROM mail_backup_runs r WHERE r.source_id=s.id AND r.state='registering'))")?
        .query_row(params![account,mailbox],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))).optional()? else {return Ok(false)};
    let capture = || -> Result<bool, AppError> {
        let added=db.execute("INSERT INTO mail_backup_skips(source_id,ledger_id,observed_at,reason)
            SELECT ?1,d.ledger_id,CURRENT_TIMESTAMP,'tooLarge' FROM pop3_uidl_state l JOIN pop3_skipped_deliveries d ON d.ledger_id=l.id
            WHERE l.account_id=?2 AND l.mailbox_source_id=?3 AND l.uidl=?4 ON CONFLICT DO NOTHING",params![source,account,mailbox,uidl])?;
        if added > 0 {
            db.execute("UPDATE mail_backup_runs SET reception_gaps=reception_gaps+1 WHERE source_id=?1 AND state='registering'",[&source])?;
        }
        Ok(added > 0)
    };
    if epoch == 0 {
        return capture();
    }
    isolated(
        db,
        &Selection {
            source: source.clone(),
            epoch,
            since: None,
        },
        "",
        0,
        capture,
    )
}
