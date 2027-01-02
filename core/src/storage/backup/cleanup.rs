//! Owner-scoped cleanup manifests. Previews use a read snapshot and publish
//! small pages. Confirmation only consumes the frozen ids and never repeats
//! the range query to discover more candidates.
// Permanent removal also cascades through FTS and attachment rows. Keep
// these transactions smaller than a reversible visibility change.
const DELETE_PAGE: usize = 4;
mod expiry;
#[cfg(test)]
pub(in crate::storage) use expiry::{EVIDENCE_PAGE, LOCAL_PAGE};
pub(crate) mod fence;
mod restore;
mod trash;
#[cfg(test)]
pub(in crate::storage) use trash::BATCH_TOTALS;
pub use trash::{BackupBatch, RestoreBatch};
pub(crate) mod evidence;
mod retention;
mod risk;
pub use retention::{
    BackupRetention, RetentionChoice, RetentionConfirmation, RetentionImpact, RetentionPreview,
};
mod selection;

use super::{
    policy::{self, now},
    runs::conflict,
};
use crate::{
    AppError, MailxCore,
    storage::{Storage, bodies::StoredBlob, decode, encode, with_durable_synchronous_mut},
};
use risk::{Check, DELETED, Evidence, PRESENT, UNKNOWN};
use rusqlite::{Connection, OptionalExtension, params};
pub use selection::{CleanupScope, CleanupSelection, PolicyImpact};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CleanupAction {
    #[default]
    Trash,
    Permanent,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupPreview {
    pub id: String,
    pub version: i64,
    pub expires_at: String,
    pub present: u32,
    pub deleted: u32,
    pub unknown: u32,
    #[serde(default)]
    pub undated: u32,
    #[serde(default)]
    pub shared: u32,
    #[serde(default)]
    pub other_folders: Vec<String>,
    #[serde(default)]
    pub folder_paths: Vec<String>,
    pub policies: Vec<PolicyImpact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CleanupDecision {
    pub id: String,
    pub version: i64,
    pub action: CleanupAction,
    pub present: bool,
    pub deleted: bool,
    pub unknown: bool,
    pub adjust: bool,
    pub count: u32,
}

impl CleanupDecision {
    fn mask(&self) -> u8 {
        (u8::from(self.present) * PRESENT)
            | (u8::from(self.deleted) * DELETED)
            | (u8::from(self.unknown) * UNKNOWN)
    }
    fn overlaps(&self, policy: &PolicyImpact) -> bool {
        (self.present && policy.count > policy.unknown) || (self.unknown && policy.unknown > 0)
    }
    fn validate(&self, p: &CleanupPreview) -> Result<(), AppError> {
        let count = u32::from(self.present) * p.present
            + u32::from(self.deleted) * p.deleted
            + u32::from(self.unknown) * p.unknown;
        if self.version != p.version
            || self.id != p.id
            || count == 0
            || count != self.count
            || (self.adjust
                && (!p.policies.iter().any(|v| self.overlaps(v))
                    || p.policies
                        .iter()
                        .any(|v| self.overlaps(v) && v.change.is_none())))
        {
            return Err(conflict());
        }
        Ok(())
    }
}

fn tag(session: &str) -> Result<String, AppError> {
    if session.is_empty() {
        return Err(conflict());
    }
    Ok(format!(
        "{:x}",
        Sha256::digest(format!("backup-cleanup/{session}"))
    ))
}

impl MailxCore {
    fn cleanup_write<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let mut service = self.accounts()?;
        with_durable_synchronous_mut(&mut service.storage_mut().db, |db| {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let value = f(&tx)?;
            tx.commit()?;
            Ok(value)
        })
    }

    // Maintenance can commit between the last read and BEGIN IMMEDIATE. In
    // that case release the writer before rechecking the frozen evidence once
    // more. Never retry a rejected check or an attempted mutation.
    fn checked_cleanup_write<T>(
        &self,
        storage: &Storage,
        mut generation: i64,
        check: impl Fn() -> Result<(), AppError>,
        write: impl Fn(&Connection) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        for _ in 0..2 {
            generation = refresh_if_changed(storage, generation, &check)?;
            let result = self.cleanup_write(|tx| {
                if generation != revision(&storage.db)? {
                    return Ok(None);
                }
                write(tx).map(Some)
            })?;
            if let Some(value) = result {
                return Ok(value);
            }
        }
        Err(conflict())
    }

    pub fn preview_backup_cleanup(
        &self,
        session: &str,
        mut selection: CleanupSelection,
    ) -> Result<CleanupPreview, AppError> {
        selection.normalize()?;
        let session = tag(session)?;
        let reader = self.read_accounts()?;
        let storage = reader.storage();
        let db = &storage.db;
        let snapshots = selection.snapshots(db)?;
        let (shared, other_folders) = selection.shared_folders(db)?;
        let mut preview = CleanupPreview {
            folder_paths: Vec::new(),
            undated: 0,
            shared,
            other_folders,
            id: Uuid::new_v4().to_string(),
            version: 1,
            expires_at: (chrono::Utc::now() + chrono::Duration::minutes(15))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            present: 0,
            deleted: 0,
            unknown: 0,
            policies: Vec::new(),
        };
        self.cleanup_write(|tx|{
            tx.execute("INSERT INTO mail_backup_cleanups(id,session_tag,expires_at,selection,snapshot,state) VALUES(?1,?2,?3,?4,?5,'building')",
                params![preview.id,session,preview.expires_at,encode(&selection)?,encode(&snapshots)?])?;
            Ok(())
        })?;
        for s in snapshots
            .iter()
            .filter(|s| selection.includes(&s.binding.source_id))
        {
            let mut cursor = String::new();
            preview.undated += selection.undated(db, &s.binding.source_id)?;
            if let Some(folder) = selection.folder() {
                let mut paths = std::collections::BTreeSet::new();
                let mut stmt=db.prepare_cached("SELECT h.folder_path FROM mail_backup_memberships h JOIN mail_backup_copies c ON c.id=h.copy_id WHERE h.source_id=?1 AND h.folder_id=?2 AND c.trashed_at IS NULL")?;
                for path in stmt.query_map(params![s.binding.source_id, folder], |r| {
                    r.get::<_, String>(0)
                })? {
                    paths.insert(path?);
                }
                preview.folder_paths = paths.into_iter().collect();
            }
            let mut overlap = 0;
            let mut unknown = 0;
            loop {
                let ids = selection.page(db, &s.binding.source_id, &cursor)?;
                if ids.is_empty() {
                    break;
                }
                let mut page = Vec::with_capacity(ids.len());
                for id in ids {
                    let e = risk::inspect(db, &id, Check::Read(&storage.blobs))?
                        .ok_or_else(conflict)?;
                    match e.risk {
                        PRESENT => preview.present += 1,
                        DELETED => preview.deleted += 1,
                        _ => preview.unknown += 1,
                    }
                    overlap += u32::from(e.covered);
                    unknown += u32::from(e.covered && e.risk == UNKNOWN);
                    cursor.clone_from(&id);
                    page.push((id, e));
                }
                self.save_preview_page(&preview.id, &page)?;
            }
            if overlap > 0 {
                preview
                    .policies
                    .push(selection.impact(db, s, overlap, unknown)?)
            }
        }
        drop(reader);
        self.cleanup_write(|tx|{
            if tx.execute("UPDATE mail_backup_cleanups SET state='ready',summary=?2 WHERE id=?1 AND state='building' AND expires_at>?3",
                params![preview.id,encode(&preview)?,now()])?!=1{return Err(conflict())}
            Ok(preview)
        })
    }

    fn save_preview_page(&self, batch: &str, page: &[(String, Evidence)]) -> Result<(), AppError> {
        self.cleanup_write(|tx|{
            let mut stmt=tx.prepare_cached("INSERT INTO mail_backup_cleanup_items(batch_id,copy_id,version,risk,proof,size,covered) VALUES(?1,?2,?3,?4,?5,?6,?7)")?;
            for (id,item) in page{stmt.execute(params![batch,id,item.version,item.risk,item.proof,item.size,item.covered])?;}
            Ok(())
        })
    }

    #[cfg(test)]
    pub(crate) fn confirm_backup_cleanup(
        &self,
        session: &str,
        decision: CleanupDecision,
    ) -> Result<String, AppError> {
        self.confirm_backup_cleanup_checked(session, decision, |commit| commit())
    }

    /// Hash files first. The host must check the current session and access
    /// settings again while registering the short, durable transaction.
    pub fn confirm_backup_cleanup_checked(
        &self,
        session: &str,
        decision: CleanupDecision,
        grant: impl FnOnce(&dyn Fn() -> Result<(), AppError>) -> Result<(), AppError>,
    ) -> Result<String, AppError> {
        let session = tag(session)?;
        let encoded = encode(&decision)?;
        let reader = self.read_accounts()?;
        let storage = reader.storage();
        let db = &storage.db;
        let generation = revision(db)?;
        let (requested,snapshot,summary,prior)=db.query_row("SELECT selection,snapshot,summary,decision FROM mail_backup_cleanups
            WHERE id=?1 AND session_tag=?2 AND state<>'building' AND (expires_at>?3 OR decision IS NOT NULL)",params![decision.id,session,now()],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?))).optional()?.ok_or_else(conflict)?;
        if let Some(prior) = prior {
            return if prior == encoded {
                Ok(decision.id)
            } else {
                Err(conflict())
            };
        }
        let preview: CleanupPreview = decode(&summary)?;
        let selection: CleanupSelection = decode(&requested)?;
        decision.validate(&preview)?;
        if decision.action != selection.action {
            return Err(conflict());
        }
        let proofs = check_manifest(storage, &decision, None)?;
        storage.end_interrupted_transaction();
        grant(&|| {
            self.checked_cleanup_write(
                storage,
                generation,
                || check_manifest(storage, &decision, Some(&proofs)).map(|_| ()),
                |tx| {
                    if encode(&selection.snapshots(tx)?)? != snapshot
                        || tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM mail_backup_cleanups WHERE state='running')",
                            [],
                            |r| r.get::<_, bool>(0),
                        )?
                    {
                        return Err(conflict());
                    }
                    let stamp = now();
                    if decision.adjust {
                        for p in preview.policies.iter().filter(|p| decision.overlaps(p)) {
                            policy::apply(tx, p.change.as_ref().ok_or_else(conflict)?, &stamp)?;
                        }
                    }
                    if tx.execute(
                        "UPDATE mail_backup_cleanups SET state='running',decision=?2,confirmed_at=?3,selected=?4,version=version+1
                         WHERE id=?1 AND state='ready' AND version=?5 AND expires_at>?3 AND session_tag=?6",
                        params![decision.id, encoded, stamp, decision.mask(), decision.version, session],
                    )? != 1 {
                        return Err(conflict());
                    }
                    Ok(())
                },
            )
        })?;
        self.backup_notify.notify_one();
        Ok(decision.id)
    }
}

// Keep POP3 digest evidence outside the writer. Unrelated WAL commits may
// require another metadata pass, never another read of every message file.
#[derive(Default)]
struct Proofs(std::collections::HashMap<String, StoredBlob>);
impl Proofs {
    fn inspect(
        &mut self,
        storage: &Storage,
        id: &str,
        prior: Option<&Self>,
    ) -> Result<Evidence, AppError> {
        let check = match prior {
            Some(p) => Check::Recheck(p.0.get(id)),
            None => Check::Read(&storage.blobs),
        };
        let mut e = risk::inspect(&storage.db, id, check)?.ok_or_else(conflict)?;
        if prior.is_none()
            && let Some(blob) = e.verified.take()
        {
            self.0.insert(id.to_owned(), blob);
        }
        Ok(e)
    }
}
fn check_manifest(
    storage: &Storage,
    decision: &CleanupDecision,
    prior: Option<&Proofs>,
) -> Result<Proofs, AppError> {
    let db = &storage.db;
    let mut proofs = Proofs::default();
    let mut stmt = db.prepare_cached(
            "SELECT copy_id,version,risk,proof,covered FROM mail_backup_cleanup_items WHERE batch_id=?1",
        )?;
    let mut rows = stmt.query([&decision.id])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let id = row.get::<_, String>(0)?;
        let e = proofs.inspect(storage, &id, prior)?;
        if e.version != row.get::<_, i64>(1)?
            || e.risk != row.get::<_, u8>(2)?
            || e.proof != row.get::<_, String>(3)?
            || e.covered != row.get::<_, bool>(4)?
        {
            return Err(conflict());
        }
        if decision.mask() & e.risk != 0 {
            count += 1
        }
    }
    drop(rows);
    drop(stmt);
    if count != decision.count {
        return Err(conflict());
    }
    Ok(proofs)
}

fn refresh_if_changed(
    storage: &Storage,
    generation: i64,
    check: impl FnOnce() -> Result<(), AppError>,
) -> Result<i64, AppError> {
    if generation == revision(&storage.db)? {
        return Ok(generation);
    }
    storage.begin_read_snapshot()?;
    let current = revision(&storage.db)?;
    let result = check();
    storage.end_interrupted_transaction();
    result?;
    Ok(current)
}

fn revision(db: &Connection) -> Result<i64, AppError> {
    Ok(db.pragma_query_value(None, "data_version", |r| r.get(0))?)
}
/// Discard expired previews in pages so cancellation cannot hold the
/// writer for the entire mailbox. Retain fences across old scans.
pub(super) fn prune(db: &Connection) -> Result<bool, AppError> {
    let expired = db
        .prepare_cached(
            "SELECT id FROM mail_backup_cleanups WHERE state IN ('ready','building')
        AND expires_at<=?1 ORDER BY expires_at LIMIT 1",
        )?
        .query_row([now()], |r| r.get::<_, String>(0))
        .optional()?;
    if let Some(id) = expired {
        let removed = db.execute(
            "DELETE FROM mail_backup_cleanup_items WHERE batch_id=?1 AND copy_id IN
            (SELECT copy_id FROM mail_backup_cleanup_items WHERE batch_id=?1 LIMIT 128)",
            [&id],
        )?;
        if removed < 128 {
            db.execute("DELETE FROM mail_backup_cleanups WHERE id=?1", [id])?;
        }
        return Ok(true);
    }
    let stale=db.prepare_cached("SELECT f.epoch,f.source_id FROM (SELECT DISTINCT epoch,source_id FROM mail_backup_fences
        WHERE epoch<(SELECT epoch FROM mail_backup_cleanup_order WHERE singleton=1)) f
        WHERE NOT EXISTS(SELECT 1 FROM mail_backup_runs r WHERE r.source_id=f.source_id AND r.cleanup_epoch<=f.epoch
            AND r.state IN ('registering','running','partial') AND (r.state<>'partial' OR EXISTS(
                SELECT 1 FROM mail_backup_items i WHERE i.run_id=r.id AND i.state='failed'))) LIMIT 1")?
        .query_row([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional()?;
    if let Some((epoch, source)) = stale {
        db.execute("DELETE FROM mail_backup_fences WHERE (source_id,kind,identity,content_version) IN
            (SELECT source_id,kind,identity,content_version FROM mail_backup_fences WHERE epoch=?1 AND source_id=?2 LIMIT 128)",params![epoch,source])?;
        return Ok(true);
    }
    Ok(false)
}

#[tokio::test]
async fn cleanup_rechecks_a_commit_during_refresh_before_writing_once() {
    use crate::secrets::test_support::MemorySecrets;
    use std::{cell::Cell, sync::Arc};
    let dir = tempfile::TempDir::new().unwrap();
    let core = MailxCore::open(
        dir.path(),
        Arc::new(MemorySecrets::default()),
        tokio::runtime::Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    for related in [false, true] {
        let reader = core.read_accounts().unwrap();
        let storage = reader.storage();
        let generation = revision(&storage.db).unwrap();
        let version = retention::settings(&storage.db).unwrap().version;
        storage.end_interrupted_transaction();
        let unrelated = || {
            core.cleanup_write(|tx| {
                tx.execute(
                    "INSERT INTO mail_backup_collections VALUES(?1,'t')",
                    [Uuid::new_v4().to_string()],
                )?;
                Ok(())
            })
        };
        unrelated().unwrap();
        let checks = Cell::new(0);
        let writes = Cell::new(0);
        let result = core.checked_cleanup_write(
            storage,
            generation,
            || {
                checks.set(checks.get() + 1);
                if retention::settings(&storage.db)?.version != version {
                    return Err(conflict());
                }
                if checks.get() == 1 {
                    if related {
                        core.cleanup_write(|tx| {
                            tx.execute("UPDATE mail_backup_retention SET version=version+1", [])?;
                            Ok(())
                        })?;
                    } else {
                        unrelated()?;
                    }
                }
                Ok(())
            },
            |_| {
                writes.set(writes.get() + 1);
                Ok(())
            },
        );
        assert_eq!(checks.get(), 2);
        assert_eq!(writes.get(), usize::from(!related));
        if related {
            assert_eq!(result.unwrap_err().code, crate::ErrorCode::Conflict);
        } else {
            result.unwrap();
        }
    }
}
