//! A sync receipt only nominates a position. Re-read the current batch,
//! policy and original under the writer before withdrawing any reference.
use super::{
    conflict,
    retention::{self, BackupRetention},
    risk::{self, Check},
};
use crate::{
    AppError, MailxCore,
    storage::{
        Storage,
        bodies::{StoredBlob, reclamation},
    },
};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use std::time::SystemTime;

pub(super) fn remove(db: &Connection, id: &str, batch: &str) -> Result<(), AppError> {
    let hash = db
        .prepare_cached("DELETE FROM mail_backup_copies WHERE id=?1 RETURNING raw_sha256")?
        .query_row([id], |r| r.get::<_, String>(0))?;
    reclamation::track_release(db, hash, batch)
}

struct Candidate {
    id: String,
    batch: String,
    time: String,
    version: i64,
    blob: StoredBlob,
    modified: Option<SystemTime>,
    local: bool,
}

pub(super) const ELIGIBLE_COPY:&str="SELECT c.trash_batch_id,c.trashed_at,c.version,c.raw_sha256,c.raw_size,s.backend='pop3'
            FROM mail_backup_copies c JOIN mail_backup_sources s ON s.id=c.source_id JOIN mail_backup_cleanup_items i ON i.batch_id=c.trash_batch_id AND i.copy_id=c.id
            WHERE c.id=?1 AND s.detached_at IS NULL AND c.version=i.trash_version AND c.health='healthy' AND c.conflict_key IS NULL AND i.result='trashed'";

impl Candidate {
    fn load(storage: &Storage, id: &str) -> Result<Option<Self>, AppError> {
        let candidate = storage
            .db
            .prepare_cached(ELIGIBLE_COPY)?
            .query_row([id], |r| {
                Ok(Self {
                    id: id.to_owned(),
                    batch: r.get(0)?,
                    time: r.get(1)?,
                    version: r.get(2)?,
                    blob: StoredBlob {
                        sha256: r.get(3)?,
                        size: r.get::<_, u32>(4)?.into(),
                    },
                    local: r.get(5)?,
                    modified: None,
                })
            })
            .optional()?;
        let Some(mut candidate) = candidate else {
            return Ok(None);
        };
        candidate.modified = storage.blobs.live_modified(&candidate.blob).ok();
        if candidate.modified.is_none()
            || !storage
                .blobs
                .verify_for_use(&candidate.blob)
                .unwrap_or(false)
        {
            return Ok(None);
        }
        Ok(Some(candidate))
    }

    fn eligible(
        &self,
        db: &Connection,
        policy: &BackupRetention,
        at: &str,
    ) -> Result<bool, AppError> {
        let Some(e) = risk::inspect(
            db,
            &self.id,
            Check::Recheck(self.local.then_some(&self.blob)),
        )?
        else {
            return Ok(false);
        };
        if e.risk != risk::PRESENT || e.version != self.version {
            return Ok(false);
        }
        if !db.prepare_cached("SELECT EXISTS(SELECT 1 FROM mail_backup_copies c JOIN mail_backup_cleanup_items i ON i.batch_id=c.trash_batch_id AND i.copy_id=c.id
            WHERE c.id=?1 AND c.trash_batch_id=?2 AND c.trashed_at=?3 AND c.version=i.trash_version AND i.result='trashed' AND c.health='healthy'
            AND c.raw_sha256=?4 AND c.raw_size=?5)")?.query_row(
            params![
                self.id,
                self.batch,
                self.time,
                self.blob.sha256,
                self.blob.size as i64
            ],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(false);
        }
        if self.local {
            return Ok(self.time <= retention::cutoff(at, policy.days)?
                && at > policy.effective_at.as_str());
        }
        for message in e.available {
            let start = db
                .prepare_cached("SELECT p.started_at FROM mail_backup_expiry_evidence p
                JOIN mail_backup_trash_links t ON t.copy_id=p.copy_id AND t.message_id=p.message_id
                JOIN mail_backup_copies c ON c.id=p.copy_id AND c.version=p.copy_version AND c.source_id=p.source_id AND c.trash_batch_id=p.batch_id
                JOIN mail_backup_sources s ON s.id=p.source_id AND s.version=p.binding_version AND s.detached_at IS NULL
                WHERE p.copy_id=?1 AND p.message_id=?2 AND p.retention_version=?3 AND p.started_at>?4 AND p.started_at>t.invalidated_at
                AND p.position_version=t.position_version AND p.content_version=t.content_version
                AND NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts x WHERE x.message_id=t.message_id
                    AND x.source_id=c.source_id AND x.content_version=t.content_version)
                AND CASE s.backend WHEN 'imapSmtp' THEN 1
                    WHEN 'ews' THEN EXISTS(SELECT 1 FROM ews_items WHERE folder_id=t.folder_id AND uid=t.uid AND item_id=p.item_id AND change_key=p.change_key)
                    WHEN 'graph' THEN EXISTS(SELECT 1 FROM graph_items WHERE folder_id=t.folder_id AND uid=t.uid AND item_id=p.item_id AND change_key=p.change_key)
                    ELSE 0 END")?
                .query_row(
                    params![self.id, message, policy.version, policy.effective_at],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            if let Some(start) = start
                && start.as_str() <= at
                && self.time <= retention::cutoff(&start, policy.days)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

pub(in crate::storage) const EVIDENCE_PAGE: &str = "SELECT copy_id FROM mail_backup_expiry_evidence
    WHERE started_at<=?1 ORDER BY started_at,copy_id LIMIT ?2";

pub(in crate::storage) const LOCAL_PAGE: &str = "SELECT c.trashed_at,c.id
    FROM mail_backup_copies c INDEXED BY mail_backup_by_trash CROSS JOIN mail_backup_sources s ON s.id=c.source_id
    WHERE c.trashed_at IS NOT NULL AND (c.trashed_at,c.id)>(?1,?2) AND c.trashed_at<=?3
      AND s.backend='pop3' AND s.detached_at IS NULL
    ORDER BY c.trashed_at,c.id LIMIT ?4";

// Older receipts may outlive a policy update. They are consumed in pages, but
// never applied without rechecking both the policy and the current position.
impl MailxCore {
    pub(crate) fn expire_backups_at(&self, storage: &Storage, at: &str) -> Result<bool, AppError> {
        if !storage.managed_mail_storage {
            return Ok(false);
        }
        let db = &storage.db;
        let policy = retention::settings(db)?;
        if policy.days == 0 {
            return Ok(false);
        }
        let mut ids = db
            .prepare_cached(EVIDENCE_PAGE)?
            .query_map(params![at, super::DELETE_PAGE as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        let local = ids.is_empty();
        let mut cursor = None;
        if local {
            let position = db
                .prepare_cached("SELECT local_time,local_id FROM mail_backup_retention WHERE next_local_check<=?1")?
                .query_row([at], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .optional()?;
            let Some((time, id)) = position else {
                return Ok(false);
            };
            let page = db
                .prepare_cached(LOCAL_PAGE)?
                .query_map(
                    params![
                        time,
                        id,
                        retention::cutoff(at, policy.days)?,
                        super::DELETE_PAGE as i64
                    ],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if page.len() == super::DELETE_PAGE {
                cursor = page.last().cloned()
            }
            ids.extend(page.into_iter().map(|p| p.1));
        }
        ids.sort_unstable();
        ids.dedup();
        let prepared = ids
            .iter()
            .map(|id| Candidate::load(storage, id))
            .collect::<Result<Vec<_>, _>>()?;
        self.cleanup_write(|tx| {
            let busy = tx.query_row("SELECT EXISTS(SELECT 1 FROM mail_backup_cleanups WHERE state='running')", [], |r| r.get::<_, bool>(0))?;
            if busy || retention::settings(tx)? != policy {
                return Ok(false);
            }
            for (id, candidate) in ids.iter().zip(prepared) {
                if let Some(c) = candidate
                    && c.eligible(tx, &policy, at)?
                    && storage.blobs.live_modified(&c.blob).ok() == c.modified
                {
                    remove(tx, id, &c.batch)?;
                    tx.prepare_cached("UPDATE mail_backup_cleanup_items SET result='expired' WHERE batch_id=?1 AND copy_id=?2")?.execute([&c.batch, id])?;
                    tx.prepare_cached("UPDATE mail_backup_cleanups SET version=version+1 WHERE id=?1")?.execute([&c.batch])?;
                }
                if !local {
                    tx.prepare_cached("DELETE FROM mail_backup_expiry_evidence WHERE copy_id=?1 AND started_at<=?2")?
                        .execute([id.as_str(), at])?;
                }
            }
            if local {
                let next = if cursor.is_none() {
                    (at.parse::<DateTime<Utc>>().map_err(|_| conflict())? + Duration::minutes(15))
                        .to_rfc3339_opts(SecondsFormat::Millis, true)
                } else {
                    String::new()
                };
                let (stamp, id) = cursor.unwrap_or_default();
                tx.execute("UPDATE mail_backup_retention SET local_time=?1,local_id=?2,next_local_check=?3", params![stamp, id, next])?;
            }
            Ok(!ids.is_empty())
        })
    }
}
