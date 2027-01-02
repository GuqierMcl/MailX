//! Observe only work that normal mailbox sync was already going to perform.
//! A folder count, an old delta cursor, or a partial result supplies no proof.
use super::retention::{cutoff, settings};
use crate::{
    AppError,
    storage::{Storage, messages::SyncTarget},
};
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;

#[derive(Default)]
pub(crate) struct Observation {
    start: Option<Start>,
    imap: HashSet<u32>,
    rejected: HashSet<u32>,
}
struct Start {
    at: String,
    version: i64,
    until: String,
    source: String,
    binding: i64,
}

impl Observation {
    pub(crate) fn begin(
        storage: &Storage,
        target: &SyncTarget,
        at: String,
    ) -> Result<Self, AppError> {
        let mut result = Self::default();
        if !storage.managed_mail_storage {
            return Ok(result);
        }
        let db = &storage.db;
        let policy = settings(db)?;
        if policy.days == 0 || policy.effective_at >= at {
            return Ok(result);
        }
        let until = cutoff(&at, policy.days)?;
        let live = db
            .prepare_cached("SELECT s.id,s.version FROM mail_backup_sources s
            WHERE s.account_id=?1 AND s.mailbox_source_id=?2 AND s.detached_at IS NULL
              AND EXISTS(SELECT 1 FROM mail_backup_trash_links t CROSS JOIN mail_backup_copies c ON c.id=t.copy_id
              WHERE t.folder_id=?3 AND t.generation=?4 AND c.source_id=s.id AND c.trashed_at<=?5)")?
            .query_row(
                params![
                    target.account_id,
                    target.mailbox_source_id,
                    target.folder_id,
                    target.uid_validity,
                    until
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((source, binding)) = live {
            result.start = Some(Start {
                at,
                version: policy.version,
                until,
                source,
                binding,
            });
        }
        Ok(result)
    }
    pub(crate) fn flags(&mut self, requested: &[u32], returned: &[(u32, Vec<String>)]) {
        if self.start.is_none() {
            return;
        }
        let expected: HashSet<_> = requested.iter().copied().collect();
        for (uid, flags) in returned {
            if !expected.contains(uid) {
                continue;
            }
            if flags.iter().any(|f| f.eq_ignore_ascii_case("\\Deleted")) {
                self.rejected.insert(*uid);
                self.imap.remove(uid);
            } else if !self.rejected.contains(uid) {
                self.imap.insert(*uid);
            }
        }
    }
    pub(crate) fn finish_imap(
        self,
        storage: &Storage,
        target: &SyncTarget,
        capped: bool,
        window: &[u32],
    ) -> Result<(), AppError> {
        if capped || self.imap.is_empty() {
            return Ok(());
        }
        let hits = window
            .iter()
            .filter(|id| self.imap.contains(*id))
            .copied()
            .collect::<HashSet<_>>();
        if hits.is_empty() {
            return Ok(());
        }
        self.publish(storage, target, |uid, _, _| hits.contains(&uid))
    }
    pub(crate) fn finish_list<'a>(
        &self,
        storage: &Storage,
        target: &SyncTarget,
        hits: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Result<(), AppError> {
        if self.start.is_none() {
            return Ok(());
        }
        let hits = hits.collect::<HashSet<_>>();
        if hits.is_empty() {
            return Ok(());
        }
        self.publish(storage, target, |_, id, key| {
            !key.is_empty() && hits.contains(&(id, key))
        })
    }
    fn publish(
        &self,
        storage: &Storage,
        target: &SyncTarget,
        hit: impl Fn(u32, &str, &str) -> bool,
    ) -> Result<(), AppError> {
        let Some(start) = &self.start else {
            return Ok(());
        };
        // The account service serializes sync writes. Read candidates without
        // holding a SQLite writer and commit only bounded groups of hits.
        let db = &storage.db;
        if settings(db)?.version != start.version {
            return Ok(());
        }
        let mut candidates = db.prepare_cached("SELECT t.copy_id,t.message_id,t.uid,coalesce(e.item_id,g.item_id,''),coalesce(e.change_key,g.change_key,'')
            FROM mail_backup_trash_links t CROSS JOIN mail_backup_copies c ON c.id=t.copy_id
            JOIN mail_backup_sources s ON s.id=c.source_id AND s.detached_at IS NULL
            LEFT JOIN ews_items e ON s.backend='ews' AND e.folder_id=t.folder_id AND e.uid=t.uid AND e.account_id=s.account_id AND e.mailbox_source_id=s.mailbox_source_id
            LEFT JOIN graph_items g ON s.backend='graph' AND g.folder_id=t.folder_id AND g.uid=t.uid AND g.account_id=s.account_id AND g.mailbox_source_id=s.mailbox_source_id
            WHERE t.folder_id=?1 AND t.generation=?2 AND c.trashed_at<=?3 AND t.invalidated_at<?4 AND s.id=?5 AND s.version=?6
              AND NOT EXISTS(SELECT 1 FROM mail_backup_cleanups WHERE state='running' AND restoring=1 AND id=c.trash_batch_id)")?;
        let mut rows = candidates.query(params![
            target.folder_id,
            target.uid_validity,
            start.until,
            start.at,
            start.source,
            start.binding
        ])?;
        let mut matches = Vec::new();
        while let Some(r) = rows.next()? {
            let (id, key) = (r.get::<_, String>(3)?, r.get::<_, String>(4)?);
            if hit(r.get(2)?, &id, &key) {
                matches.push((r.get::<_, String>(0)?, r.get::<_, String>(1)?, id, key));
            }
        }
        drop(rows);
        for page in matches.chunks(128) {
            let tx = db.unchecked_transaction()?;
            let mut insert = tx.prepare_cached("INSERT INTO mail_backup_expiry_evidence
                SELECT c.id,t.message_id,c.trash_batch_id,s.id,c.version,s.version,?3,?4,t.position_version,t.content_version,?5,?6
                FROM mail_backup_trash_links t JOIN mail_backup_copies c ON c.id=t.copy_id JOIN mail_backup_sources s ON s.id=c.source_id
                WHERE t.copy_id=?1 AND t.message_id=?2
                  AND NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts x WHERE x.message_id=t.message_id
                      AND x.source_id=c.source_id AND x.content_version=t.content_version)
                ON CONFLICT(copy_id,message_id) DO UPDATE SET retention_version=excluded.retention_version,
                  started_at=excluded.started_at,binding_version=excluded.binding_version,copy_version=excluded.copy_version,
                  item_id=excluded.item_id,change_key=excluded.change_key
                  WHERE excluded.started_at>mail_backup_expiry_evidence.started_at")?;
            for (copy, message, id, key) in page {
                insert.execute(params![copy, message, start.version, start.at, id, key])?;
            }
            drop(insert);
            tx.commit()?;
            storage.backup_notify.notify_one();
        }
        Ok(())
    }
}
