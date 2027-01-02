//! Manual requests freeze synchronized positions. Registration advances only
//! the selected folder's (generation, uid) cursor in the work-item transaction.
use super::{BackupBinding, BackupScope, scope};
use crate::{
    AppError, ErrorCode, MailxCore,
    storage::{encode, originals, with_durable_synchronous_mut},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use uuid::Uuid;

const BATCH: usize = 50;

pub(in crate::storage) const FAILURES_PAGE: &str = "SELECT i.id,f.folder_path,coalesce(i.reason,'unknownDate') FROM mail_backup_items i
            JOIN mail_backup_run_folders f ON f.run_id=i.run_id AND f.folder_id=i.folder_id
            WHERE i.run_id=?1 AND i.state IN ('failed','unknown','stopped','waiting') AND i.id>?2 ORDER BY i.id LIMIT 100";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupSelection {
    pub account_id: String,
    pub mailbox_source_id: String,
    pub binding: Option<BackupBinding>,
    pub folder_ids: Vec<String>,
    pub since: Option<String>,
    pub time_zone: Option<String>,
}

#[derive(Default, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BackupPreview {
    pub positions: u64,
    pub protected: u64,
    pub protected_copies: u64,
    pub expected_copies: u64,
    pub local: u64,
    pub fetch_positions: u64,
    pub network_requests: u64,
    pub estimated_bytes: u64,
    pub unknown_size_requests: u64,
    pub unavailable: u64,
    pub missing_membership: u64,
    pub reception_gaps: u64,
    pub unknown_date: u64,
    pub needs_choice: bool,
    pub waiting: u64,
    pub failed: u64,
    pub uncertain: u64,
    pub verified_at: Option<String>,
    pub incomplete_folders: u32,
    pub details: Vec<CoverageGap>,
    pub more: bool,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CoverageGap {
    folder_id: String,
    subject: String,
    reason: String,
}

impl BackupPreview {
    fn gap(&mut self, skip: &mut usize, folder: &str, subject: String, reason: &str) {
        if *skip != 0 {
            *skip -= 1;
        } else if self.details.len() < BATCH {
            self.details.push(CoverageGap {
                folder_id: folder.to_owned(),
                subject,
                reason: reason.to_owned(),
            });
        } else {
            self.more = true;
        }
    }
}

impl BackupPreview {
    fn request(&mut self, size: Option<i64>) {
        self.network_requests += 1;
        if let Some(size) = size.filter(|n| *n > 0) {
            self.estimated_bytes += size as u64;
        } else {
            self.unknown_size_requests += 1;
        }
    }
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BackupRun {
    pub id: String,
    pub collection_id: String,
    pub state: String,
    pub reason: Option<String>,
    pub version: i64,
    pub reception_gaps: u64,
    pub registered: u64,
    pub saved: u64,
    pub copies: u64,
    pub added: u64,
    pub failed: u64,
    pub unknown_date: u64,
    pub stopped: u64,
    pub waiting: u32,
    pub retry_at: Option<String>,
    pub retryable: u32,
    pub retry_blocked_reason: Option<String>,
    pub automatic: bool,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BackupRunSummary {
    pub id: String,
    pub state: String,
    pub created_at: String,
    pub automatic: bool,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BackupFailure {
    pub id: String,
    pub folder: String,
    pub reason: String,
}

pub(super) fn conflict() -> AppError {
    AppError::new(ErrorCode::Conflict)
}

impl BackupSelection {
    pub(super) fn normalize(&mut self) -> Result<(), AppError> {
        self.folder_ids.sort();
        if let Some(date) = &self.since {
            let date = chrono::DateTime::parse_from_rfc3339(date)
                .map_err(|_| AppError::validation("since"))?;
            if self.time_zone.as_ref().is_none_or(|s| {
                s.trim().is_empty() || s.len() > 100 || s.chars().any(char::is_control)
            }) {
                return Err(AppError::validation("timeZone"));
            }
            self.since = Some(
                date.to_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            );
        } else {
            self.time_zone = None;
        }
        Ok(())
    }

    pub(super) fn checked(&self, db: &Connection) -> Result<BackupScope, AppError> {
        let current = scope(db, &self.account_id)?;
        current.check_selection(
            &self.mailbox_source_id,
            self.binding.as_ref(),
            &self.folder_ids,
        )?;
        Ok(current)
    }
}

pub(super) fn gaps(db: &Connection, scope: &BackupScope) -> Result<u64, AppError> {
    if crate::accounts::backend::MailBackend::from_db_str(scope.backend)
        != Some(crate::accounts::backend::MailBackend::Pop3)
    {
        return Ok(0);
    }
    let count: u32 = db.query_row(
        "SELECT count(*) FROM (SELECT ledger_id FROM pop3_skipped_deliveries
        WHERE account_id=?1 AND mailbox_source_id=?2 UNION SELECT x.ledger_id FROM mail_backup_sources s
        JOIN mail_backup_skips x ON x.source_id=s.id WHERE s.account_id=?1 AND s.mailbox_source_id=?2 AND s.detached_at IS NULL)",
        params![scope.account_id, scope.mailbox_source_id],
        |r| r.get(0),
    )?;
    Ok(count.into())
}

pub(super) fn bind(
    db: &Connection,
    scope: BackupScope,
    now: &str,
) -> Result<BackupBinding, AppError> {
    if let Some(binding) = scope.binding {
        return Ok(binding);
    }
    if scope.destinations.is_some() {
        return Err(conflict());
    }
    super::history::attach(db, &scope, None, now)
}

impl MailxCore {
    pub fn preview_mail_backup(&self, request: BackupSelection) -> Result<BackupPreview, AppError> {
        self.mail_backup_coverage(request, 0)
    }

    pub fn mail_backup_coverage(
        &self,
        mut request: BackupSelection,
        mut offset: usize,
    ) -> Result<BackupPreview, AppError> {
        request.normalize()?;
        let reader = self.read_accounts()?;
        let db = &reader.storage().db;
        let current = request.checked(db)?;
        let mut summary = BackupPreview {
            needs_choice: current.destinations.is_some(),
            ..Default::default()
        };
        summary.reception_gaps = gaps(db, &current)?;
        let mut grouped = HashMap::new();
        let mut objects = std::collections::HashSet::new();
        let mut protected = std::collections::HashSet::new();
        let source = current.binding.as_ref().map(|b| &b.source_id);
        let mut stmt=db.prepare_cached("SELECT m.id,m.size,d.original_at,
            EXISTS(SELECT 1 FROM mail_backup_readable x WHERE x.message_id=m.id AND x.copy_id=c.id),m.body_failure,
            EXISTS(SELECT 1 FROM mail_backup_memberships WHERE copy_id=c.id AND original_id=m.id
                AND folder_id=m.folder_id AND generation=m.uid_validity AND uid=m.uid),c.id,
            EXISTS(SELECT 1 FROM mail_backup_deliveries d JOIN mail_backup_copies prev ON prev.id=d.copy_id
                WHERE d.source_id=?4 AND d.original_id=m.id AND d.content_version=coalesce(v.content_version,0) AND prev.trashed_at IS NULL),
            coalesce(m.subject,''),c.verified_at,
            EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=m.id)
                OR EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id)
                OR EXISTS(SELECT 1 FROM message_moves WHERE message_id=m.id)
                OR EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=m.id)
                OR EXISTS(SELECT 1 FROM message_provider_identities WHERE message_id=m.id AND conflicted=1),
            (SELECT CASE WHEN i.state='failed' THEN coalesce(i.reason,'unavailable') END
             FROM mail_backup_items i JOIN mail_backup_runs r ON r.id=i.run_id
             WHERE i.current_id=m.id AND r.source_id=?4 AND r.state<>'cancelled'
             AND coalesce(i.current_position,i.position_version)=coalesce(v.position_version,0)
             AND coalesce(i.current_content,i.content_version)=coalesce(v.content_version,0)
             ORDER BY r.created_at DESC,r.id DESC LIMIT 1)
            FROM messages m LEFT JOIN message_original_dates d ON d.message_id=m.id
            LEFT JOIN message_versions v ON v.message_id=m.id
            LEFT JOIN mail_backup_links l ON l.message_id=m.id AND l.source_id=?4
            LEFT JOIN mail_backup_copies c ON c.id=l.copy_id
            WHERE m.folder_id=?1 AND m.account_id=?2 AND m.mailbox_source_id=?3 AND m.remote_state='present'
            ORDER BY m.received_at DESC,m.id DESC")?;
        for folder in &request.folder_ids {
            if current.can_fetch_original && !db.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM folder_sync_cursors WHERE folder_id=?1 AND history_complete=1 AND window_capped=0)"
            )?.query_row([folder], |r| r.get::<_, bool>(0))? {
                summary.incomplete_folders += 1;
            }
            let mut rows = stmt.query(params![
                folder,
                request.account_id,
                request.mailbox_source_id,
                source
            ])?;
            loop {
                let mut batch = Vec::with_capacity(BATCH);
                while batch.len() < BATCH
                    && let Some(r) = rows.next()?
                {
                    if let Some(since) = &request.since {
                        match r.get::<_, Option<String>>(2)? {
                            None => {
                                summary.unknown_date += 1;
                                summary.gap(&mut offset, folder, r.get(8)?, "unknownDate");
                                continue;
                            }
                            Some(t) if t < *since => continue,
                            _ => {}
                        }
                    }
                    summary.positions += 1;
                    if r.get::<_, bool>(10)? {
                        summary.unavailable += 1;
                        summary.uncertain += 1;
                        summary.gap(&mut offset, folder, r.get(8)?, "uncertain");
                        continue;
                    }
                    if r.get::<_, bool>(3)? {
                        if let Some(stamp) = r.get::<_, Option<String>>(9)?
                            && summary.verified_at.as_ref().is_none_or(|old| old > &stamp)
                        {
                            summary.verified_at = Some(stamp);
                        }
                        summary.protected += 1;
                        protected.insert(r.get::<_, String>(6)?);
                        if !r.get::<_, bool>(5)? {
                            summary.missing_membership += 1;
                        }
                        continue;
                    }
                    batch.push((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, bool>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, Option<String>>(11)?,
                    ));
                }
                if batch.is_empty() {
                    break;
                }
                let ids = batch.iter().map(|(id, ..)| id.as_str()).collect::<Vec<_>>();
                let mut plans =
                    originals::plans(db, &request.account_id, &request.mailbox_source_id, &ids)?;
                for (id, size, failure, reserved, subject, failed) in batch {
                    let Some(plan) = plans.remove(&id) else {
                        summary.uncertain += 1;
                        summary.gap(&mut offset, folder, subject, "uncertain");
                        summary.unavailable += 1;
                        continue;
                    };
                    if let Some(binding) = &current.binding
                        && plan.key.is_some()
                        && let Some(m) = crate::storage::bodies::read_identity(db, &id)?
                        && let Some(copy) = super::reuse::lookup(db, binding, &m)?
                    {
                        protected.insert(copy.id);
                        summary.missing_membership += 1;
                        summary.protected += 1;
                        continue;
                    }
                    // Only a proven delivery relation can collapse two positions.
                    // An EMAILID may reduce traffic but never the copy count.
                    let distinct = plan
                        .key
                        .as_ref()
                        .filter(|key| key.same_delivery())
                        .is_none_or(|key| objects.insert(key.clone()));
                    if plan.local.is_none()
                        && (plan.failure.is_some()
                            || matches!(failure.as_deref(), Some("tooLarge" | "parse"))
                            || size
                                .is_some_and(|n| n > crate::mail::render::MAX_MESSAGE_BYTES as i64))
                    {
                        summary.unavailable += 1;
                        if distinct {
                            summary.failed += 1;
                            let reason = plan
                                .failure
                                .map(|code| code.as_db_str())
                                .or(failure.as_deref())
                                .unwrap_or("tooLarge");
                            summary.gap(&mut offset, folder, subject, reason);
                        }
                        continue;
                    }
                    if distinct {
                        if let Some(reason) = failed {
                            summary.failed += 1;
                            summary.gap(&mut offset, folder, subject, &reason);
                        } else {
                            summary.waiting += 1;
                            summary.gap(&mut offset, folder, subject, "waiting");
                        }
                    }
                    if !reserved {
                        summary.expected_copies += u64::from(distinct);
                    }
                    if plan.local.is_some() {
                        summary.local += 1;
                        continue;
                    }
                    summary.fetch_positions += 1;
                    if let Some(key) = plan.key {
                        let n = grouped.entry(key).or_insert(None);
                        *n = (*n).max(size);
                    } else {
                        summary.request(size);
                    }
                }
            }
        }
        summary.protected_copies = protected.len() as u64;
        for size in grouped.into_values() {
            summary.request(size);
        }
        Ok(summary)
    }

    pub fn start_mail_backup(
        &self,
        request_id: &str,
        mut request: BackupSelection,
    ) -> Result<String, AppError> {
        let request_id = Uuid::parse_str(request_id)
            .map_err(|_| AppError::validation("requestId"))?
            .to_string();
        request.normalize()?;
        let hash = format!("{:x}", Sha256::digest(encode(&request)?.as_bytes()));
        let mut service = self.accounts()?;
        let run = with_durable_synchronous_mut(&mut service.storage_mut().db, |db| {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if let Some((id, old)) = tx
                .query_row(
                    "SELECT r.id,CASE WHEN s.detached_at IS NULL AND r.binding_version=s.version
                     THEN r.request_hash ELSE '' END FROM mail_backup_runs r JOIN mail_backup_sources s ON s.id=r.source_id WHERE r.request_id=?1",
                    [&request_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?
            {
                return if old == hash { Ok(id) } else { Err(conflict()) };
            }
            let current = request.checked(&tx)?;
            let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            let reception_gaps = gaps(&tx, &current)? as i64;
            let binding = bind(&tx, current, &now)?;
            super::policy::capture_skips(&tx, &binding.source_id)?;
            let id = Uuid::new_v4().to_string();
            tx.execute("INSERT INTO mail_backup_runs(id,source_id,binding_version,request_id,request_hash,since,time_zone,created_at,state,reception_gaps)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'registering',?9)",params![id,binding.source_id,binding.version,request_id,hash,request.since,request.time_zone,now,reception_gaps])?;
            for folder in &request.folder_ids {
                tx.execute(
                    "INSERT INTO mail_backup_run_folders(run_id,folder_id,folder_path)
                    SELECT ?1,id,remote_name FROM folders WHERE id=?2",
                    params![id, folder],
                )?;
            }
            tx.commit()?;
            Ok(id)
        })?;
        self.backup_notify.notify_one();
        Ok(run)
    }

    /// List lightweight receipts, including unfinished and older manual runs.
    /// A cursor never grants access to a different source or a new binding.
    pub fn mail_backup_runs(
        &self,
        binding: &BackupBinding,
        before: Option<&str>,
    ) -> Result<Vec<BackupRunSummary>, AppError> {
        let reader = self.read_accounts()?;
        let db = &reader.storage().db;
        if !db.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM mail_backup_sources WHERE id=?1 AND collection_id=?2 AND version=?3)")?
            .query_row(params![binding.source_id,binding.collection_id,binding.version],|r|r.get::<_,bool>(0))? {
            return Err(conflict());
        }
        // The descending index starts at the cursor even on a deep page.
        let (time, id) = match before {
            Some(id) => (
                db.prepare_cached(
                    "SELECT created_at FROM mail_backup_runs WHERE source_id=?1 AND id=?2",
                )?
                .query_row(params![binding.source_id, id], |r| r.get::<_, String>(0))
                .optional()?
                .ok_or_else(conflict)?,
                id,
            ),
            None => ("9999-12-31T23:59:59.999Z".to_owned(), ""),
        };
        let mut stmt = db.prepare_cached(
            "SELECT id,state,created_at,policy_epoch IS NOT NULL FROM mail_backup_runs
             WHERE source_id=?1 AND (created_at,id)<(?2,?3) ORDER BY created_at DESC,id DESC LIMIT 25")?;
        let rows = stmt.query_map(params![binding.source_id, time, id], |r| {
            Ok(BackupRunSummary {
                id: r.get(0)?,
                state: r.get(1)?,
                created_at: r.get(2)?,
                automatic: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn mail_backup_run(&self, id: &str) -> Result<BackupRun, AppError> {
        let reader = self.read_accounts()?;
        let db = &reader.storage().db;
        let mut result = db
            .query_row(
                "SELECT r.id,s.collection_id,r.state,r.reason,r.version,r.reception_gaps,r.policy_epoch IS NOT NULL FROM mail_backup_runs r
            JOIN mail_backup_sources s ON s.id=r.source_id WHERE r.id=?1",
                [id],
                |r| {
                    Ok(BackupRun {
                        id: r.get(0)?,
                        collection_id: r.get(1)?,
                        state: r.get(2)?,
                        reason: r.get(3)?,
                        version: r.get(4)?,
                        reception_gaps:r.get::<_,u32>(5)?.into(),
                        registered: 0,
                        saved: 0,
                        copies: 0,added:0,
                        failed: 0,
                        unknown_date: 0,
                        stopped: 0,
                        waiting:0,retryable:0,retry_blocked_reason:None,retry_at:None,automatic:r.get(6)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        if let Some((saved, copies, added)) = db
            .query_row(
                "SELECT saved,copies,added FROM mail_backup_summaries WHERE run_id=?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, u32>(1)?,
                        r.get::<_, u32>(2)?,
                    ))
                },
            )
            .optional()?
        {
            result.registered = saved.into();
            result.saved = saved.into();
            result.copies = copies.into();
            result.added = added.into();
            return Ok(result);
        }
        db.query_row(
            &format!("SELECT count(*),count(*) FILTER(WHERE state='saved'),count(*) FILTER(WHERE state='failed'),
                count(*) FILTER(WHERE state='unknown'),count(*) FILTER(WHERE state='stopped'),count(*) FILTER(WHERE state='waiting'),min(due_at) FILTER(WHERE state='waiting')
              ,count(*) FILTER(WHERE {}) FROM mail_backup_items AS i WHERE run_id=?1",super::scheduler::RETRYABLE),
            params![id,super::policy::now()], |r| {
                result.registered=r.get::<_,u32>(0)?.into();
                result.saved=r.get::<_,u32>(1)?.into();
                result.failed=r.get::<_,u32>(2)?.into();
                result.unknown_date=r.get::<_,u32>(3)?.into();
                result.stopped=r.get::<_,u32>(4)?.into();
                result.waiting=r.get(5)?;result.retry_at=r.get(6)?;result.retryable=r.get(7)?;
                Ok(())
            },
        )?;
        if (result.failed > 0 || result.waiting > 0)
            && matches!(result.state.as_str(), "running" | "partial")
        {
            result.retry_blocked_reason = super::scheduler::retry_block(db, id)?;
            if result.retry_blocked_reason.is_some() {
                result.retryable = 0;
            }
        }
        (result.copies,result.added) = db.query_row("SELECT count(*),count(*) FILTER(WHERE added=1) FROM mail_backup_receipts WHERE run_id=?1",[id],|r|Ok((r.get::<_,u32>(0)?.into(),r.get::<_,u32>(1)?.into())))?;
        Ok(result)
    }

    pub fn mail_backup_failures(
        &self,
        run: &str,
        after: &str,
    ) -> Result<Vec<BackupFailure>, AppError> {
        let reader = self.read_accounts()?;
        let mut stmt = reader.storage().db.prepare_cached(FAILURES_PAGE)?;
        Ok(stmt
            .query_map(params![run, after], |r| {
                Ok(BackupFailure {
                    id: r.get(0)?,
                    folder: r.get(1)?,
                    reason: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn cancel_mail_backup(&self, id: &str) -> Result<(), AppError> {
        let service = self.accounts()?;
        let db = &service.storage().db;
        if db.execute(
            "UPDATE mail_backup_runs SET state='cancelled',version=version+1,reason='cancelled'
            WHERE id=?1 AND policy_epoch IS NULL AND state IN ('registering','running')",
            [id],
        )? == 0
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM mail_backup_runs WHERE id=?1 AND policy_epoch IS NULL AND state='cancelled')",
                [id],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(conflict());
        }
        Ok(())
    }
}

pub(in crate::storage) const PAGE: &str = "SELECT uid_validity,uid FROM messages
    WHERE folder_id=?1 AND (uid_validity,uid)>(?2,?3) ORDER BY uid_validity,uid LIMIT ?4";
pub(in crate::storage) const REGISTER: &str = "INSERT INTO mail_backup_items(
    id,run_id,original_id,folder_id,generation,uid,position_version,content_version,original_at,time_basis,current_id,state)
    SELECT lower(hex(randomblob(16))),run_id,original_id,folder_id,generation,uid,position_version,content_version,
           original_at,basis,original_id,initial_state
    FROM mail_backup_before_change WHERE run_id=?1 AND folder_id=?2
      AND (generation,uid)>(?3,?4) AND (generation,uid)<=(?5,?6) ON CONFLICT DO NOTHING";

pub(crate) fn register(db: &mut Connection) -> Result<bool, AppError> {
    let tx = db.transaction()?;
    let Some(run)=tx.prepare_cached(
        "SELECT id FROM mail_backup_runs WHERE state='registering' ORDER BY created_at,id LIMIT 1"
    )?.query_row([],|r|r.get::<_,String>(0)).optional()? else {
        let scheduled=super::policy::recheck_gap(&tx)?;
        tx.commit()?;
        return Ok(scheduled)
    };
    let folder = tx
        .prepare_cached(
            "SELECT folder_id,generation,uid FROM mail_backup_run_folders
         WHERE run_id=?1 AND done=0 ORDER BY folder_id LIMIT 1",
        )?
        .query_row([&run], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .optional()?;
    if let Some((folder, generation, uid)) = folder {
        let page = tx
            .prepare_cached(PAGE)?
            .query_map(params![folder, generation, uid, BATCH as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if let Some((last_gen, last_uid)) = page.last() {
            tx.prepare_cached(REGISTER)?
                .execute(params![run, folder, generation, uid, last_gen, last_uid])?;
        }
        let (generation, uid) = page.last().copied().unwrap_or((generation, uid));
        tx.execute(
            "UPDATE mail_backup_run_folders SET generation=?3,uid=?4,done=?5 WHERE run_id=?1 AND folder_id=?2",
            params![run,folder,generation,uid,page.len()<BATCH],
        )?;
    } else {
        tx.execute(
            "DELETE FROM mail_backup_scan_changes WHERE run_id=?1 AND (folder_id,generation,uid) IN
             (SELECT folder_id,generation,uid FROM mail_backup_scan_changes WHERE run_id=?1 LIMIT ?2)",
            params![run,BATCH as i64],
        )?;
        tx.execute(
            "UPDATE mail_backup_runs SET state='running',version=version+1 WHERE id=?1
             AND NOT EXISTS(SELECT 1 FROM mail_backup_scan_changes WHERE run_id=?1)",
            [&run],
        )?;
    }
    tx.commit()?;
    Ok(true)
}

pub(in crate::storage) const CLAIM: &str = "SELECT i.id,i.lease,s.collection_id,s.id,s.version,s.account_id,s.mailbox_source_id,
        i.original_id,i.current_id,i.folder_id,f.folder_path,i.generation,i.uid,i.position_version,i.content_version,i.original_at,i.time_basis,
        coalesce(i.current_position,i.position_version),coalesce(i.current_content,i.content_version),i.attempt
        FROM mail_backup_items i INDEXED BY mail_backup_order CROSS JOIN mail_backup_runs r ON r.id=i.run_id
        JOIN mail_backup_sources s ON s.id=r.source_id JOIN mail_backup_run_folders f ON f.run_id=r.id AND f.folder_id=i.folder_id
        WHERE i.state='queued' AND i.recent=?1 AND r.state='running' AND s.detached_at IS NULL AND s.version=r.binding_version
        AND (r.policy_epoch IS NULL OR EXISTS(SELECT 1 FROM mail_backup_policies p
            WHERE p.source_id=s.id AND p.epoch=r.policy_epoch AND p.state='enabled'))
        AND NOT EXISTS(SELECT 1 FROM mail_backup_items busy INDEXED BY mail_backup_active_slot
            CROSS JOIN mail_backup_runs w ON w.id=busy.run_id WHERE busy.state='working' AND w.source_id=s.id)
        ORDER BY i.original_at DESC,i.id LIMIT 1";

#[derive(Clone)]
pub(crate) struct Claim {
    pub id: String,
    pub lease: i64,
    pub attempt: u32,
    pub binding: BackupBinding,
    pub account: String,
    pub mailbox: String,
    pub original: String,
    pub current: String,
    pub folder: String,
    pub path: String,
    pub generation: u32,
    pub uid: u32,
    pub position: i64,
    pub frozen_position: i64,
    pub frozen_content: i64,
    pub content: i64,
    pub time: Option<String>,
    pub basis: Option<String>,
}

#[cfg(test)]
pub(crate) fn claim(db: &mut Connection) -> Result<Option<Claim>, AppError> {
    Ok(claim_step(db)?.0)
}

/// A page of obsolete positions is progress even without a live lease.
pub(crate) fn claim_step(db: &mut Connection) -> Result<(Option<Claim>, bool), AppError> {
    let tx = db.transaction()?;
    // A move to a hidden retention folder can invalidate a running claim
    // without changing the policy epoch. Its worker can no longer settle it.
    // Reclaim only those automatic slots before testing the two-slot limit.
    let released = tx.prepare_cached(concat!("UPDATE mail_backup_items AS i INDEXED BY mail_backup_active_slot
        SET state='stopped',reason='outsideSelection',lease=lease+1 WHERE i.state='working'
        AND EXISTS(SELECT 1 FROM mail_backup_runs r JOIN mail_backup_policies p ON p.source_id=r.source_id
            WHERE r.id=i.run_id AND r.policy_epoch=p.epoch AND p.state='enabled' AND NOT ",matches_selection!(),")"))?
        .execute([])?;
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM mail_backup_runs WHERE state='running')
            AND NOT EXISTS(SELECT 1 FROM mail_backup_items WHERE state='working' LIMIT 1 OFFSET 1)",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        tx.commit()?;
        return Ok((None, released > 0));
    }
    super::scheduler::release_due(&tx, &super::policy::now())?;
    let streak: u32 = tx.query_row(
        "SELECT recent_streak FROM mail_backup_scheduler WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    let preferred = streak < 4;
    let take = |recent: bool| -> Result<Option<Claim>, AppError> {
        Ok(tx
            .prepare_cached(CLAIM)?
            .query_row([recent], Claim::from_row)
            .optional()?)
    };
    let mut item = None;
    let mut recent = preferred;
    let mut advanced = released > 0;
    // A manual scan may publish a frozen coordinate after the owner has
    // cleaned it. Settle a bounded number before taking a live lease.
    for _ in 0..BATCH {
        let (next, priority) = match take(preferred)? {
            Some(candidate) => (Some(candidate), preferred),
            None => (take(!preferred)?, !preferred),
        };
        let Some(candidate) = next else { break };
        // Drain stale queued items from older builds, including due retries.
        if tx.prepare_cached(concat!("UPDATE mail_backup_items AS i SET state='stopped',reason='outsideSelection',lease=lease+1
            WHERE i.id=?1 AND NOT EXISTS(SELECT 1 FROM mail_backup_runs r WHERE r.id=i.run_id AND ",active_selection!(),")"))?
            .execute([&candidate.id])? != 0 {
            advanced = true;
            continue;
        }
        if tx
            .prepare_cached(
                "UPDATE mail_backup_items SET state='stopped',reason='cleaned',lease=lease+1
            WHERE id=?1 AND EXISTS(SELECT 1 FROM mail_backup_blocked WHERE id=?1)",
            )?
            .execute([&candidate.id])?
            == 0
        {
            item = Some(candidate);
            recent = priority;
            break;
        }
        advanced = true;
    }
    if let Some(item) = &item {
        // Both labels may already have been numbered before the first
        // policy registered a hold. Check it before A3 can lend any bytes.
        super::identity::invalidate_other_labels(&tx, &item.current)?;
        tx.execute(
            "UPDATE mail_backup_scheduler SET recent_streak=?1 WHERE singleton=1",
            [if recent { (streak + 1).min(4) } else { 0 }],
        )?;
        tx.execute("UPDATE mail_backup_runs SET accepting=0 WHERE accepting=1 AND id=(SELECT run_id FROM mail_backup_items WHERE id=?1)", [&item.id])?;
        tx.execute(
            "UPDATE mail_backup_items SET state='working',lease=?2 WHERE id=?1",
            params![item.id, item.lease],
        )?;
    } else {
        complete_runs(&tx, None)?;
    }
    tx.commit()?;
    Ok((item, advanced))
}

// Finish the last item promptly, even if unrelated runs are never idle.
// The idle pass also picks up empty scans and externally stopped items.
fn complete_runs(db: &Connection, item: Option<&str>) -> Result<(), AppError> {
    const COMPLETE: &str = "UPDATE mail_backup_runs AS r SET state=CASE
            WHEN r.reception_gaps>0 OR EXISTS(SELECT 1 FROM mail_backup_items i WHERE i.run_id=r.id AND state IN ('unknown','failed','stopped')) THEN 'partial'
            WHEN EXISTS(SELECT 1 FROM mail_backup_items i WHERE i.run_id=r.id) THEN 'complete' ELSE 'empty' END, version=version+1
            WHERE state='running' AND NOT EXISTS(SELECT 1 FROM mail_backup_items i WHERE i.run_id=r.id AND state IN ('working','queued','waiting'))";
    match item {
        Some(id) => {
            db.prepare_cached(&format!(
                "{COMPLETE} AND id=(SELECT run_id FROM mail_backup_items WHERE id=?1)"
            ))?
            .execute([id])?;
        }
        None => {
            db.prepare_cached(COMPLETE)?.execute([])?;
        }
    }
    Ok(())
}

impl Claim {
    fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            lease: r.get::<_, i64>(1)? + 1,
            attempt: r.get(19)?,
            binding: BackupBinding {
                collection_id: r.get(2)?,
                source_id: r.get(3)?,
                version: r.get(4)?,
            },
            account: r.get(5)?,
            mailbox: r.get(6)?,
            original: r.get(7)?,
            current: r.get(8)?,
            folder: r.get(9)?,
            path: r.get(10)?,
            generation: r.get(11)?,
            uid: r.get(12)?,
            frozen_position: r.get(13)?,
            frozen_content: r.get(14)?,
            time: r.get(15)?,
            basis: r.get(16)?,
            position: r.get(17)?,
            content: r.get(18)?,
        })
    }

    pub(crate) fn valid(&self, db: &Connection) -> Result<bool, AppError> {
        Ok(db.query_row(concat!("SELECT EXISTS(SELECT 1 FROM mail_backup_items i JOIN mail_backup_runs r ON r.id=i.run_id
            JOIN mail_backup_sources s ON s.id=r.source_id WHERE i.id=?1 AND i.lease=?2 AND i.state='working'
            AND r.state='running' AND s.id=?3 AND s.version=?4 AND s.detached_at IS NULL
            AND NOT EXISTS(SELECT 1 FROM mail_backup_blocked WHERE id=i.id)
            AND ",active_selection!(),")"),
            params![self.id,self.lease,self.binding.source_id,self.binding.version],|r|r.get(0))?)
    }

    /// A cancelled waiter may still share a live A3 transfer. This never
    /// authorizes a commit for the cancelled item itself.
    pub(crate) fn needs_download(&self, db: &Connection) -> Result<bool, AppError> {
        if self.valid(db)? {
            return Ok(true);
        }
        Ok(db.prepare_cached(concat!("SELECT EXISTS(SELECT 1 FROM mail_backup_items i JOIN mail_backup_runs r ON r.id=i.run_id
            JOIN mail_backup_sources s ON s.id=r.source_id WHERE i.current_id=?1 AND s.id=?2 AND s.detached_at IS NULL
            AND i.state IN ('queued','working') AND r.state IN ('running','registering') AND r.binding_version=s.version
            AND coalesce(i.current_position,i.position_version)=?3 AND coalesce(i.current_content,i.content_version)=?4
            AND ",active_selection!(),")"))?
            .query_row(params![self.current,self.binding.source_id,self.position,self.content],|r|r.get(0))?)
    }

    pub(crate) fn settle(
        &self,
        db: &Connection,
        state: &str,
        reason: Option<&str>,
        copy: Option<&str>,
    ) -> Result<(), AppError> {
        if db.execute("UPDATE mail_backup_items SET state=?3,reason=?4,copy_id=?5 WHERE id=?1 AND lease=?2 AND state='working'",
            params![self.id,self.lease,state,reason,copy])? > 0 {
            complete_runs(db, Some(&self.id))?;
        }
        Ok(())
    }
}
