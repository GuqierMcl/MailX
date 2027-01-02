//! A completed work item is not a reusable reference. Start at the current
//! authorized position each time and recheck every edge before committing.
use super::{BackupBinding, runs::Claim, save::check_source};
use crate::mail::compatibility::ProviderIdentity;
use crate::{
    AppError, ErrorCode, MailxCore,
    storage::{
        bodies::{self, BodyIdentity, StoredBlob},
        message_identity::{self, Evidence},
        with_durable_synchronous_mut,
    },
};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(PartialEq, Eq)]
pub(super) struct Reference {
    pub id: String,
    pub version: i64,
    pub blob: StoredBlob,
}

/// A missing cache must not discard the backup's expected digest during an
/// exact repair. A changed mapping has a different content version.
pub(crate) fn repair_reference(
    db: &Connection,
    m: &BodyIdentity,
) -> Result<Option<StoredBlob>, AppError> {
    Ok(db.query_row(
        "SELECT c.raw_sha256,c.raw_size FROM mail_backup_links l
         JOIN mail_backup_sources s ON s.id=l.source_id JOIN mail_backup_copies c ON c.id=l.copy_id
         WHERE l.message_id=?1 AND l.position_version=?2 AND l.content_version=?3
          AND s.account_id=?4 AND s.mailbox_source_id=?5 AND s.detached_at IS NULL
          AND c.health IN ('missing','corrupt') AND c.is_current=1 AND c.trashed_at IS NULL AND c.conflict_key IS NULL",
        params![m.message_id,m.position_version,m.content_version,m.account_id,m.mailbox_source_id],
        |r|Ok(StoredBlob{sha256:r.get(0)?,size:r.get::<_,u32>(1)?.into()})
    ).optional()?)
}

fn linked(
    db: &Connection,
    source: &str,
    id: &str,
    recheck: bool,
) -> Result<Option<Reference>, AppError> {
    Ok(db.prepare_cached("SELECT c.id,c.version,c.raw_sha256,c.raw_size FROM mail_backup_links l
        JOIN mail_backup_copies c ON c.id=l.copy_id AND c.source_id=l.source_id
        LEFT JOIN message_versions v ON v.message_id=l.message_id
        WHERE l.message_id=?1 AND l.source_id=?2 AND l.position_version=coalesce(v.position_version,0)
          AND l.content_version=coalesce(v.content_version,0) AND (c.health='healthy' OR (?3 AND c.health IN ('unavailable','missing','corrupt'))) AND c.conflict_key IS NULL
          AND c.is_current=1 AND c.trashed_at IS NULL
          AND NOT EXISTS(SELECT 1 FROM message_bodies b WHERE b.message_id=?1 AND b.is_partial=0
              AND (b.raw_sha256<>c.raw_sha256 OR b.raw_size<>c.raw_size))
          AND NOT EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=?1)
          AND NOT EXISTS(SELECT 1 FROM message_moves WHERE message_id=?1)
          AND NOT EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=?1)
          AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=?1)")?
        .query_row(params![id,source,recheck],|r|Ok(Reference{id:r.get(0)?,version:r.get(1)?,blob:StoredBlob{sha256:r.get(2)?,size:r.get::<_,u32>(3)?.into()}})).optional()?)
}

/// Only an A2 object relation authorizes adding a label to an existing copy.
/// A content-only match must reserve its own independent delivery.
pub(super) fn lookup(
    db: &Connection,
    binding: &BackupBinding,
    m: &BodyIdentity,
) -> Result<Option<Reference>, AppError> {
    if let Some(copy) = linked(db, &binding.source_id, &m.message_id, false)? {
        return Ok(Some(copy));
    }
    let numbered: bool = db
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM message_provider_identities WHERE message_id=?1
        AND kind='gmail_message_id' AND conflicted=0)
        AND NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts WHERE message_id=?1 AND source_id=?2 AND content_version=?3)
        AND NOT EXISTS(SELECT 1 FROM mail_backup_restore_moves WHERE survivor_id=?1 AND content_version=?3)",
        )?
        .query_row(params![m.message_id,binding.source_id,m.content_version], |r| r.get(0))?;
    if !numbered {
        return Ok(None);
    }
    let Some(p) = message_identity::positions(
        db,
        &m.account_id,
        &m.mailbox_source_id,
        &[&m.message_id],
        false,
    )?
    .remove(&m.message_id) else {
        return Ok(None);
    };
    if !p.linked || p.pending || !matches!(p.evidence, Evidence::Imap(ProviderIdentity::Gmail(_))) {
        return Ok(None);
    }
    let mut found = None;
    for id in message_identity::resolve_message_targets(db, &p)?.local {
        if let Some(copy) = linked(db, &binding.source_id, &id, false)? {
            if found.as_ref().is_some_and(|other| other != &copy) {
                return Ok(None);
            }
            found = Some(copy);
        }
    }
    if let Some(copy) = &found {
        let mismatch: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_bodies WHERE message_id=?1 AND is_partial=0
            AND (raw_sha256<>?2 OR raw_size<>?3)) OR EXISTS(SELECT 1 FROM mail_backup_deliveries
            WHERE source_id=?4 AND original_id=?1 AND content_version=?5 AND copy_id<>?6)
            OR EXISTS(SELECT 1 FROM mail_backup_move_originals WHERE survivor_id=?1 AND source_id=?4
                AND content_version=?5 AND (raw_sha256,raw_size)<>(?2,?3))",
            params![
                m.message_id,
                copy.blob.sha256,
                copy.blob.size as i64,
                binding.source_id,
                m.content_version,
                copy.id
            ],
            |r| r.get(0),
        )?;
        if mismatch {
            return Ok(None);
        }
    }
    Ok(found)
}

impl Claim {
    pub(crate) fn reusable(
        &self,
        core: &MailxCore,
        stop: &tokio::sync::watch::Receiver<bool>,
    ) -> Result<bool, AppError> {
        let (m, mut copy) = {
            let reader = core.read_accounts()?;
            let db = &reader.storage().db;
            if !self.valid(db)? || *stop.borrow() {
                return Ok(true);
            }
            let Some(m) = bodies::read_identity(db, &self.current)? else {
                return Ok(false);
            };
            if !self.matches(&m) {
                return Ok(false);
            }
            // Reopen an inaccessible file before considering another download.
            let copy = match linked(db, &self.binding.source_id, &m.message_id, true)? {
                Some(copy) => copy,
                None => match lookup(db, &self.binding, &m)? {
                    Some(copy) => copy,
                    None => return Ok(false),
                },
            };
            check_source(db, &m, &self.binding)?;
            if self
                .current_hold(db, &m)?
                .is_some_and(|held| held.disputed || held.blob != copy.blob)
            {
                return Ok(false);
            }
            (m, copy)
        };
        // This is an independent read: it cannot repair a damaged file with
        // another reference to itself, and it never performs a network fetch.
        match core.read_backup_copy(&self.binding.collection_id, &copy.id, copy.version) {
            Ok(checked) if checked.complete => copy.version = checked.version,
            Ok(_) => return Ok(false),
            Err(e) if e.code == ErrorCode::StorageCorrupt => return Ok(false),
            Err(e) if e.code == ErrorCode::StorageUnavailable => {
                if !*stop.borrow() {
                    self.defer(
                        &core.accounts()?.storage().db,
                        "fileUnavailable",
                        chrono::Utc::now(),
                    )?;
                }
                return Ok(true);
            }
            Err(e) => return Err(e),
        }
        let mut service = core.accounts()?;
        let storage = service.storage_mut();
        if *stop.borrow() {
            return Ok(true);
        }
        with_durable_synchronous_mut(&mut storage.db, |db| {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if !self.valid(&tx)? {
                return Ok(true);
            }
            check_source(&tx, &m, &self.binding)?;
            if self
                .current_hold(&tx, &m)?
                .is_some_and(|held| held.disputed || held.blob != copy.blob)
                || lookup(&tx, &self.binding, &m)?.as_ref() != Some(&copy)
            {
                return Ok(false);
            }
            storage.blobs.require_live(&copy.blob)?;
            tx.execute("INSERT INTO mail_backup_links(message_id,source_id,copy_id,position_version,content_version)
                VALUES(?1,?2,?3,?4,?5) ON CONFLICT(message_id) DO UPDATE SET copy_id=excluded.copy_id,
                position_version=excluded.position_version,content_version=excluded.content_version WHERE source_id=excluded.source_id",
                params![m.message_id,self.binding.source_id,copy.id,m.position_version,m.content_version])?;
            tx.execute(
                "UPDATE mail_backup_copies SET verified_at=?2 WHERE id=?1",
                params![copy.id, super::policy::now()],
            )?;
            self.saved(&tx, &copy.id, m.content_version)?;
            tx.commit()?;
            Ok(true)
        })
    }

    pub(super) fn matches(&self, m: &BodyIdentity) -> bool {
        m.account_id == self.account
            && m.mailbox_source_id == self.mailbox
            && m.content_version == self.content
            && m.position_version == self.position
    }

    pub(super) fn saved(&self, db: &Connection, copy: &str, version: i64) -> Result<(), AppError> {
        self.preserve_path(db, copy, version)?;
        self.settle(db, "saved", None, Some(copy))
    }

    pub(super) fn preserve_path(
        &self,
        db: &Connection,
        copy: &str,
        version: i64,
    ) -> Result<(), AppError> {
        // A confirmed move preserves the frozen path, not necessarily the
        // content version. Never bind new Exchange bytes to an old version.
        let delivery = if self.current == self.original {
            version
        } else {
            // A retired live link need not free the frozen delivery. Never
            // treat its uniqueness constraint as a transient disk failure.
            if db
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM mail_backup_deliveries
                WHERE source_id=?1 AND original_id=?2 AND content_version=?3 AND copy_id<>?4)",
                )?
                .query_row(
                    params![
                        self.binding.source_id,
                        self.original,
                        self.frozen_content,
                        copy
                    ],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            self.frozen_content
        };
        db.execute("INSERT INTO mail_backup_memberships(copy_id,source_id,original_id,folder_id,folder_path,generation,uid,position_version,content_version)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(copy_id,original_id,folder_id,generation,uid,content_version) DO NOTHING",
            params![copy,self.binding.source_id,self.original,self.folder,self.path,self.generation,self.uid,self.frozen_position,delivery])?;
        Ok(())
    }
}
