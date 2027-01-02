//! Automatic selections share the manual run's frozen positions and leases.
//! Only the server edits these instance-owned settings. They are never synced.
use super::{
    BackupBinding,
    runs::{self, BackupSelection, conflict},
    scope,
};
use crate::{
    AppError, MailxCore,
    storage::{encode, with_durable_synchronous_mut},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BackupPolicyAction {
    Enable,
    Pause,
    Resume,
    Disable,
    Recheck,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupPolicyUpdate {
    pub request_id: String,
    pub version: i64,
    pub action: BackupPolicyAction,
    pub selection: BackupSelection,
    #[serde(default)]
    pub from_now: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupPolicy {
    pub version: i64,
    pub state: String,
    pub folder_ids: Vec<String>,
    pub since: Option<String>,
    pub time_zone: Option<String>,
    pub coverage_gaps: u32,
    pub pending: u32,
    pub failed: u32,
    pub unknown_date: u32,
    pub latest_run: Option<String>,
}

pub(super) fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

// Each recheck has an independent history. Show a single outstanding
// demand per position and content epoch, preferring a live attempt.
pub(in crate::storage) const DEMANDS:&str=concat!("SELECT count(*) FILTER(WHERE i.state IN ('queued','working','waiting')),
            count(*) FILTER(WHERE i.state='failed'),count(*) FILTER(WHERE i.state='unknown')
            FROM mail_backup_policies p JOIN mail_backup_runs r ON r.source_id=p.source_id AND r.policy_epoch=p.epoch
            JOIN mail_backup_items i ON i.run_id=r.id WHERE p.source_id=?1 AND r.state IN ('registering','running','partial')
            AND i.state IN ('queued','working','waiting','failed','unknown')
            AND (i.state='unknown' OR ",matches_selection!(),")
            AND NOT EXISTS(SELECT 1 FROM mail_backup_items j INDEXED BY mail_backup_item_current
                CROSS JOIN mail_backup_runs newer ON newer.id=j.run_id
                WHERE j.current_id=i.current_id AND j.state IN ('queued','working','waiting','failed','unknown')
                AND newer.source_id=r.source_id AND newer.policy_epoch=r.policy_epoch
                AND newer.state IN ('registering','running','partial')
                AND (j.original_id,j.folder_id,j.generation,j.uid,coalesce(j.current_content,j.content_version))=
                    (i.original_id,i.folder_id,i.generation,i.uid,coalesce(i.current_content,i.content_version))
                AND (j.state IN ('queued','working','waiting'),newer.created_at,j.id)>
                    (i.state IN ('queued','working','waiting'),r.created_at,i.id))
            AND NOT EXISTS(SELECT 1 FROM mail_backup_readable l JOIN mail_backup_memberships h ON h.copy_id=l.copy_id
                WHERE l.message_id=i.current_id AND h.folder_id=i.folder_id AND h.original_id=i.original_id AND h.generation=i.generation AND h.uid=i.uid)");

impl MailxCore {
    pub fn mail_backup_policy(&self, account_id: &str) -> Result<BackupPolicy, AppError> {
        let reader = self.read_accounts()?;
        let db = &reader.storage().db;
        let binding = scope(db, account_id)?.binding;
        let source = binding.as_ref().map(|b| &b.source_id);
        let (version, state, since, time_zone) = db
            .query_row(
                "SELECT version,state,since,time_zone FROM mail_backup_policies WHERE source_id=?1",
                [source],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .unwrap_or((0, "off".into(), None, None));
        let folder_ids=db.prepare_cached("SELECT folder_id FROM mail_backup_policy_folders WHERE source_id=?1 ORDER BY folder_id")?
            .query_map([source],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
        let coverage_gaps = db.query_row(
            "SELECT count(*) FROM mail_backup_gaps WHERE source_id=?1",
            [source],
            |r| r.get(0),
        )?;
        let latest_run=db.query_row("SELECT id FROM mail_backup_runs WHERE source_id=?1 AND policy_epoch IS NOT NULL ORDER BY created_at DESC,id DESC LIMIT 1",[source],|r|r.get(0)).optional()?;
        let (pending, failed, unknown_date) =
            db.query_row(DEMANDS, [source], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(BackupPolicy {
            version,
            state,
            folder_ids,
            since,
            time_zone,
            coverage_gaps,
            pending,
            failed,
            unknown_date,
            latest_run,
        })
    }

    pub fn update_mail_backup_policy(
        &self,
        mut update: BackupPolicyUpdate,
    ) -> Result<Option<String>, AppError> {
        update.request_id = Uuid::parse_str(&update.request_id)
            .map_err(|_| AppError::validation("requestId"))?
            .to_string();
        if update.from_now {
            if update.action != BackupPolicyAction::Enable || update.selection.since.is_some() {
                return Err(AppError::validation("fromNow"));
            }
            // Validate the time zone and hash the intent, never the time of a replay.
            update.selection.since = Some("1970-01-01T00:00:00Z".into());
        }
        update.selection.normalize()?;
        let hash = format!("{:x}", Sha256::digest(encode(&update)?.as_bytes()));
        let mut service = self.accounts()?;
        let result = with_durable_synchronous_mut(&mut service.storage_mut().db, |db| {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if let Some((old,id))=tx.query_row("SELECT q.request_hash,q.run_id FROM mail_backup_policy_requests q
                JOIN mail_backup_sources s ON s.id=q.source_id WHERE q.request_id=?1 AND s.detached_at IS NULL",
                [&update.request_id],|r|Ok((r.get::<_,String>(0)?,r.get(1)?))).optional()?{
                return if old==hash {Ok(id)}else{Err(conflict())};
            }
            let now = now();
            if update.from_now {
                update.selection.since = Some(now.clone());
            }
            let (source, id) = apply(&tx, &update, &now)?;
            tx.execute(
                "INSERT INTO mail_backup_policy_requests VALUES(?1,?2,?3,?4)",
                params![update.request_id, source, hash, id],
            )?;
            tx.commit()?;
            Ok(id)
        })?;
        self.backup_notify.notify_one();
        Ok(result)
    }
}

// New selections rescan all visible rows. A disappeared delivery or an
// evicted original can have its only remaining bytes in a previous lease.
// Preserve that work only after matching the new folder and date filters.
fn retain_unavailable(db: &Connection, source: &str, epoch: i64) -> Result<(), AppError> {
    db.execute("UPDATE mail_backup_run_folders SET done=1 WHERE done=0 AND run_id IN
        (SELECT id FROM mail_backup_runs WHERE source_id=?1 AND policy_epoch=?2 AND state='registering')",params![source,epoch])?;
    // Keep the original failure reason in history, but revoke its retry right.
    db.execute(concat!("UPDATE mail_backup_items AS i SET state='stopped',
        reason=CASE WHEN state='failed' THEN reason ELSE 'policyChanged' END,lease=lease+1
        WHERE i.run_id IN (SELECT id FROM mail_backup_runs WHERE source_id=?1 AND policy_epoch=?2 AND state IN ('running','registering'))
        AND i.state IN ('working','waiting','queued','unknown','failed') AND (i.state='unknown'
            OR NOT EXISTS(SELECT 1 FROM mail_backup_policies p WHERE p.source_id=?1 AND ",matches_selection!(),")
            OR (i.state<>'failed' AND EXISTS(SELECT 1 FROM messages m WHERE m.id=i.current_id AND m.remote_state='present')
                AND NOT EXISTS(SELECT 1 FROM mail_backup_blob_holds h WHERE h.owner_id=i.id AND h.owner_kind='item')))") ,params![source,epoch])?;
    db.execute("UPDATE mail_backup_items SET lease=lease+1,state='queued' WHERE state='working' AND run_id IN
        (SELECT id FROM mail_backup_runs WHERE source_id=?1 AND policy_epoch=?2 AND state='running')",params![source,epoch])?;
    db.execute(
        "UPDATE mail_backup_runs SET policy_epoch=policy_epoch+1,accepting=0,version=version+1
        WHERE source_id=?1 AND policy_epoch=?2 AND state IN ('registering','running')",
        params![source, epoch],
    )?;
    Ok(())
}

fn scan(db: &Connection, binding: &BackupBinding, now: &str) -> Result<String, AppError> {
    let id = Uuid::new_v4().to_string();
    let source = &binding.source_id;
    capture_skips(db, source)?;
    db.execute("INSERT INTO mail_backup_runs(id,source_id,binding_version,request_id,request_hash,since,time_zone,created_at,state,reception_gaps,policy_epoch)
        SELECT ?1,source_id,?3,'auto:'||?1,'',since,time_zone,?4,'registering',
        (SELECT count(*) FROM mail_backup_skips WHERE source_id=?2),epoch FROM mail_backup_policies WHERE source_id=?2",
        params![id,source,binding.version,now])?;
    db.execute("INSERT INTO mail_backup_run_folders(run_id,folder_id,folder_path)
        SELECT ?1,f.id,f.remote_name FROM mail_backup_policy_folders p JOIN folders f ON p.folder_id=f.id
        JOIN mail_backup_sources s ON s.id=p.source_id AND s.account_id=f.account_id AND s.mailbox_source_id=f.mailbox_source_id
        WHERE p.source_id=?2 AND f.selectable=1 AND f.origin='remote' AND f.move_retention=0",params![id,source])?;
    Ok(id)
}

pub(super) fn capture_skips(db: &Connection, source: &str) -> Result<(), AppError> {
    db.execute("INSERT INTO mail_backup_skips(source_id,ledger_id,observed_at,reason)
        SELECT s.id,d.ledger_id,CURRENT_TIMESTAMP,'tooLarge' FROM mail_backup_sources s JOIN pop3_skipped_deliveries d
        ON d.account_id=s.account_id AND d.mailbox_source_id=s.mailbox_source_id WHERE s.id=?1 AND s.backend='pop3'
        ON CONFLICT DO NOTHING",[source])?;
    Ok(())
}
/// Scheduling a local scan never clears the original warning. A position
/// could already have vanished before the next successful transaction.
pub(super) fn recheck_gap(db: &Connection) -> Result<bool, AppError> {
    let Some(binding)=db.prepare_cached("SELECT s.collection_id,s.id,s.version FROM mail_backup_gaps g
        JOIN mail_backup_sources s ON g.source_id=s.id JOIN mail_backup_policies p ON p.source_id=s.id
        WHERE g.rechecked_at IS NULL AND g.reason='registration' AND p.epoch=g.epoch AND p.state='enabled'
        AND s.detached_at IS NULL LIMIT 1")?.query_row([],|r|Ok(BackupBinding{collection_id:r.get(0)?,source_id:r.get(1)?,version:r.get(2)?})).optional()? else {return Ok(false)};
    let stamp = now();
    let run = scan(db, &binding, &stamp)?;
    db.execute(
        "UPDATE mail_backup_gaps SET rechecked_at=?2 WHERE source_id=?1 AND rechecked_at IS NULL
        AND epoch=(SELECT policy_epoch FROM mail_backup_runs WHERE id=?3)",
        params![binding.source_id, stamp, run],
    )?;
    Ok(true)
}

/// Also used by a confirmed cleanup, inside the manifest transaction.
pub(super) fn apply(
    tx: &Connection,
    update: &BackupPolicyUpdate,
    now: &str,
) -> Result<(String, Option<String>), AppError> {
    let request = &update.selection;
    let current = scope(tx, &request.account_id)?;
    if current.mailbox_source_id != request.mailbox_source_id || current.binding != request.binding
    {
        return Err(conflict());
    }
    if update.action == BackupPolicyAction::Enable {
        current.check_selection(
            &request.mailbox_source_id,
            request.binding.as_ref(),
            &request.folder_ids,
        )?;
    } else if current.binding.is_none() {
        return Err(conflict());
    }
    let binding = runs::bind(tx, current, now)?;
    let source = &binding.source_id;
    let (version, epoch, state) = tx
        .query_row(
            "SELECT version,epoch,state FROM mail_backup_policies WHERE source_id=?1",
            [source],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?
        .unwrap_or((0, 0, "off".into()));
    if version != update.version {
        return Err(conflict());
    }
    use BackupPolicyAction::*;
    let id = match update.action {
        Enable | Disable if update.action == Enable || state != "off" => {
            let enable = update.action == Enable;
            if !enable {
                tx.execute("UPDATE mail_backup_runs SET state='cancelled',version=version+1,reason='policyChanged'
                            WHERE source_id=?1 AND policy_epoch IS NOT NULL AND state IN ('registering','running')",[source])?;
            }
            let next_state = match (enable, state.as_str()) {
                (false, _) => "off",
                (true, "paused") => "paused",
                _ => "enabled",
            };
            tx.execute("INSERT INTO mail_backup_policies(source_id,version,epoch,state,since,time_zone,changed_at)
                        VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(source_id) DO UPDATE SET version=excluded.version,
                        epoch=excluded.epoch,state=excluded.state,since=excluded.since,time_zone=excluded.time_zone,changed_at=excluded.changed_at",
                        params![source,version+1,epoch+1,next_state,request.since,request.time_zone,now])?;
            tx.execute(
                "DELETE FROM mail_backup_policy_folders WHERE source_id=?1",
                [source],
            )?;
            if enable {
                for folder in &request.folder_ids {
                    tx.execute(
                        "INSERT INTO mail_backup_policy_folders(folder_id,source_id) VALUES(?1,?2)",
                        params![folder, source],
                    )?;
                }
                if state != "off" {
                    retain_unavailable(tx, source, epoch)?;
                }
                Some(scan(tx, &binding, now)?)
            } else {
                None
            }
        }
        Pause if state == "enabled" => {
            tx.execute("UPDATE mail_backup_policies SET version=version+1,state='paused',changed_at=?2 WHERE source_id=?1",params![source,now])?;
            tx.execute("UPDATE mail_backup_items SET lease=lease+1,state='queued' WHERE state='working'
                        AND run_id IN (SELECT id FROM mail_backup_runs WHERE source_id=?1 AND policy_epoch=?2)",params![source,epoch])?;
            None
        }
        Resume if state == "paused" => {
            tx.execute("UPDATE mail_backup_policies SET version=version+1,state='enabled',changed_at=?2 WHERE source_id=?1",params![source,now])?;
            None
        }
        Recheck if state == "enabled" => Some(scan(tx, &binding, now)?),
        _ => return Err(conflict()),
    };
    Ok((binding.source_id, id))
}
