//! Mail history is owned by the instance. Only live source links follow an
//! account. A profile is a filter and must never enter these keys.
// i is the frozen item, r its run and p the current policy. An evicted
// delivery may only have its original coordinates left.
macro_rules! matches_selection {
    () => {"(EXISTS(SELECT 1 FROM mail_backup_policy_folders f WHERE f.source_id=p.source_id AND f.folder_id=i.folder_id)
        AND (p.since IS NULL OR (i.original_at IS NOT NULL AND i.original_at>=p.since))
        AND NOT EXISTS(SELECT 1 FROM messages m LEFT JOIN message_original_dates d ON d.message_id=m.id
            WHERE m.id=i.current_id AND (NOT EXISTS(SELECT 1 FROM mail_backup_policy_folders f
                WHERE f.source_id=p.source_id AND f.folder_id=m.folder_id)
                OR (p.since IS NOT NULL AND (d.original_at IS NULL OR d.original_at<p.since)))))"};
}
macro_rules! active_selection {
    () => {
        concat!(
            "(r.policy_epoch IS NULL OR EXISTS(SELECT 1 FROM mail_backup_policies p
        WHERE p.source_id=r.source_id AND p.epoch=r.policy_epoch AND p.state='enabled' AND ",
            matches_selection!(),
            "))"
        )
    };
}

pub(crate) mod cleanup;
pub(crate) mod history;
pub(super) mod identity;
pub(super) mod increment;
pub(in crate::storage) mod movement;
pub(crate) mod reading;
mod reuse;
pub(crate) use reuse::repair_reference;
pub(crate) mod library;
pub(crate) mod policy;
pub(crate) mod runs;
pub(crate) mod save;
pub(crate) mod scheduler;

use super::{Storage, folders::has_virtual_mirror_attr};
use crate::{AppError, ErrorCode, MailxCore, accounts::backend::MailBackend, mail::FolderRole};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupFolder {
    pub id: String,
    pub name: String,
    pub role: FolderRole,
    pub selected_by_default: bool,
    pub on_demand: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupScope {
    pub account_id: String,
    pub mailbox_source_id: String,
    pub backend: &'static str,
    pub can_prefetch: bool,
    pub can_fetch_original: bool,
    pub folders: Vec<BackupFolder>,
    pub binding: Option<BackupBinding>,
    pub destinations: Option<history::Destinations>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupBinding {
    pub collection_id: String,
    pub source_id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BackupChange {
    Remove,
    Replace,
    ReplaceKeepingLocalFolders,
}

impl From<crate::accounts::types::LocalFolderSourcePolicy> for BackupChange {
    fn from(value: crate::accounts::types::LocalFolderSourcePolicy) -> Self {
        use crate::accounts::types::LocalFolderSourcePolicy;
        match value {
            LocalFolderSourcePolicy::Reject => Self::Replace,
            LocalFolderSourcePolicy::MigrateLocalFolders => Self::ReplaceKeepingLocalFolders,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupImpact {
    pub originals: u32,
    pub protected: u32,
    pub uncertain: u32,
    pub unprotected: u32,
    pub unfinished: u32,
    pub in_scope_protected: u32,
    pub in_scope_unprotected: u32,
    pub outside_protected: u32,
    pub outside_unprotected: u32,
    pub confirmation: String,
}

impl MailxCore {
    /// A read-only snapshot. Merely selecting an account never binds it.
    pub fn mail_backup_scope(&self, account_id: &str) -> Result<BackupScope, AppError> {
        let reader = self.read_accounts()?;
        scope(&reader.storage().db, account_id)
    }

    pub fn mail_backup_impact(
        &self,
        account_id: &str,
        change: BackupChange,
    ) -> Result<BackupImpact, AppError> {
        let reader = self.read_accounts()?;
        impact(&reader.storage().db, account_id, change)
    }
}

pub(super) const ACTIVE: &str = "SELECT collection_id,id,version FROM mail_backup_sources
    WHERE account_id=?1 AND mailbox_source_id=?2 AND detached_at IS NULL";

pub(crate) fn scope(db: &Connection, account: &str) -> Result<BackupScope, AppError> {
    let profile = Storage::account_backend_in(db, account)?;
    if profile.backend == MailBackend::Local {
        return Err(AppError::new(ErrorCode::Unsupported));
    }
    let source: String = db.query_row(
        "SELECT mailbox_source_id FROM accounts WHERE id=?1",
        [account],
        |r| r.get(0),
    )?;
    let binding = db
        .query_row(ACTIVE, [account, &source], |r| {
            Ok(BackupBinding {
                collection_id: r.get(0)?,
                source_id: r.get(1)?,
                version: r.get(2)?,
            })
        })
        .optional()?;
    let pop_inbox = if profile.backend == MailBackend::Pop3 {
        Storage::pop3_inbox_in(db, account, &source)?
    } else {
        None
    };
    let mut statement = db.prepare(
        "SELECT id,name,role,attributes FROM folders
        WHERE account_id=?1 AND mailbox_source_id=?2 AND selectable=1 AND origin='remote' AND move_retention=0")?;
    let mut rows = statement.query([account, &source])?;
    let mut folders = Vec::new();
    while let Some(row) = rows.next()? {
        let role = FolderRole::from_db_str(&row.get::<_, String>(2)?)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        let id: String = row.get(0)?;
        if profile.backend == MailBackend::Pop3 && Some(&id) != pop_inbox.as_ref() {
            continue;
        }
        folders.push(BackupFolder {
            id,
            name: row.get(1)?,
            role,
            on_demand: has_virtual_mirror_attr(&row.get::<_, String>(3)?),
            selected_by_default: matches!(role, FolderRole::Inbox | FolderRole::Sent),
        });
    }
    folders.sort_by(|a, b| {
        (!a.selected_by_default, &a.name, &a.id).cmp(&(!b.selected_by_default, &b.name, &b.id))
    });
    let can_fetch = profile.capabilities.supports_on_demand_body;
    Ok(BackupScope {
        account_id: account.into(),
        mailbox_source_id: source,
        backend: profile.backend.as_db_str(),
        can_prefetch: can_fetch,
        can_fetch_original: can_fetch,
        folders,
        destinations: if binding.is_none() {
            history::candidates(db, account)?
        } else {
            None
        },
        binding,
    })
}

impl BackupScope {
    /// Re-run on the writer's snapshot before accepting a selection.
    pub fn check_selection(
        &self,
        mailbox_source_id: &str,
        binding: Option<&BackupBinding>,
        folders: &[String],
    ) -> Result<(), AppError> {
        if self.mailbox_source_id != mailbox_source_id || self.binding.as_ref() != binding {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let mut available: std::collections::HashSet<_> =
            self.folders.iter().map(|f| &f.id).collect();
        if folders.is_empty() || folders.iter().any(|id| !available.remove(id)) {
            return Err(AppError::validation("folderIds"));
        }
        Ok(())
    }
}

// Use the existing account index for a deterministic stream, including stale
// locally held rows and unresolved moves. No MIME data is read under the lock.
pub(super) const IMPACT: &str = "SELECT m.id,m.folder_id,m.remote_state,
    coalesce(v.position_version,0),coalesce(v.content_version,0),
    c.id,c.version,c.health,
    CASE WHEN r.message_id IS NOT NULL OR p.message_id IS NOT NULL THEN 'uncertain'
         WHEN (c.id IS NULL OR c.trashed_at IS NOT NULL) AND EXISTS(
           SELECT 1 FROM mail_backup_items i JOIN mail_backup_runs w ON w.id=i.run_id
           WHERE i.current_id=m.id AND i.state IN ('working','queued','waiting') AND w.source_id=?3) THEN 'unfinished'
         WHEN c.id IS NULL OR c.trashed_at IS NOT NULL THEN 'missing'
         WHEN c.health<>'healthy' OR c.conflict_key IS NOT NULL OR c.is_current=0 OR l.position_version<>coalesce(v.position_version,0)
            OR l.content_version<>coalesce(v.content_version,0) THEN 'uncertain'
         ELSE 'protected' END,
    EXISTS(SELECT 1 FROM mail_backup_policy_folders x JOIN mail_backup_policies a ON a.source_id=x.source_id
        WHERE x.source_id=?3 AND x.folder_id=m.folder_id AND a.state<>'off'
          AND (a.since IS NULL OR EXISTS(SELECT 1 FROM message_original_dates d WHERE d.message_id=m.id AND d.original_at>=a.since)))
    FROM messages m INDEXED BY messages_by_account
    CROSS JOIN folders f ON f.id=m.folder_id
    LEFT JOIN message_versions v ON v.message_id=m.id
    LEFT JOIN message_move_resolutions r ON r.message_id=m.id
    LEFT JOIN message_content_pending p ON p.message_id=m.id
    LEFT JOIN mail_backup_links l ON l.message_id=m.id AND l.source_id=?3
    LEFT JOIN mail_backup_copies c ON c.id=l.copy_id AND c.source_id=l.source_id
    WHERE m.account_id=?1 AND m.mailbox_source_id=?2
      AND (m.remote_state<>'deleted' OR r.message_id IS NOT NULL)
      AND (?4=0 OR f.origin='remote' OR f.move_retention=1)
    ORDER BY m.remote_state, m.received_at DESC, m.id DESC";

pub(super) fn impact(
    db: &Connection,
    account: &str,
    change: BackupChange,
) -> Result<BackupImpact, AppError> {
    let scope = scope(db, account)?;
    let mut digest = Sha256::new();
    digest.update(super::encode(&(
        account,
        &scope.mailbox_source_id,
        scope.backend,
        &scope.binding,
        change,
    ))?);
    // A second session can change a selection without changing a single
    // current item. Bind confirmation to the policy even for empty folders.
    if let Some(binding) = &scope.binding {
        let policy: Option<String> = db.query_row(
            "SELECT json_array(version, state, since, time_zone,
                (SELECT json_group_array(folder_id ORDER BY folder_id) FROM mail_backup_policy_folders WHERE source_id=?1))
             FROM mail_backup_policies WHERE source_id=?1",
            [&binding.source_id], |r| r.get(0),
        ).optional()?;
        digest.update(super::encode(&policy)?);
    }
    let mut stmt = db.prepare_cached(IMPACT)?;
    let mut rows = stmt.query(params![
        account,
        scope.mailbox_source_id,
        scope.binding.as_ref().map(|b| &b.source_id),
        change == BackupChange::ReplaceKeepingLocalFolders
    ])?;
    let mut impact = BackupImpact {
        originals: 0,
        protected: 0,
        uncertain: 0,
        unprotected: 0,
        unfinished: 0,
        in_scope_protected: 0,
        in_scope_unprotected: 0,
        outside_protected: 0,
        outside_unprotected: 0,
        confirmation: String::new(),
    };
    while let Some(row) = rows.next()? {
        impact.originals += 1;
        let state: String = row.get(8)?;
        let in_scope = row.get::<_, bool>(9)?;
        match (in_scope, state == "protected") {
            (true, true) => impact.in_scope_protected += 1,
            (true, false) => impact.in_scope_unprotected += 1,
            (false, true) => impact.outside_protected += 1,
            (false, false) => impact.outside_unprotected += 1,
        }
        match state.as_str() {
            "protected" => impact.protected += 1,
            "uncertain" => impact.uncertain += 1,
            "unfinished" => impact.unfinished += 1,
            _ => impact.unprotected += 1,
        }
        digest.update(super::encode(&(
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<i64>>(6)?,
            row.get::<_, Option<String>>(7)?,
            state,
            in_scope,
        ))?);
    }
    impact.confirmation = format!("{:x}", digest.finalize());
    Ok(impact)
}

pub(crate) fn check_change(
    db: &Connection,
    account: &str,
    change: BackupChange,
    confirmation: Option<&str>,
) -> Result<(), AppError> {
    let Some(token) = confirmation else {
        let bound: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_backup_sources
              WHERE account_id=?1 AND detached_at IS NULL)",
            [account],
            |r| r.get(0),
        )?;
        return if bound {
            Err(AppError::new(ErrorCode::Conflict))
        } else {
            Ok(())
        };
    };
    if change == BackupChange::Remove
        && Storage::account_backend_in(db, account)?.backend == MailBackend::Local
    {
        // The local container has no backup selection. Its ordinary
        // authoritative-destruction confirmation still applies.
        return Ok(());
    }
    if token.is_empty() {
        return Err(AppError {
            field: Some("backupConfirmation".into()),
            ..AppError::new(ErrorCode::ConfirmationRequired)
        });
    }
    if impact(db, account, change)?.confirmation != token {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    Ok(())
}

/// Keep original date evidence separate from the list's fallback timestamp.
/// Confirmed moves keep the same message id and therefore its first date.
pub(super) fn remember_date(
    db: &Connection,
    id: &str,
    record: &crate::sync::headers::MessageRecord,
    exchange: bool,
    sent: bool,
    revisit: bool,
) -> Result<(), AppError> {
    let (date, basis) = match (&record.sent_at, record.server_received_at) {
        (Some(date), _) if exchange && sent => (date, "sent"),
        (_, true) => (&record.received_at, "received"),
        (Some(date), false) => (date, if exchange { "sent" } else { "header" }),
        _ => return Ok(()),
    };
    let changed=db.prepare_cached("INSERT INTO message_original_dates(message_id,original_at,basis)
        VALUES(?1,?2,?3) ON CONFLICT(message_id) DO UPDATE SET original_at=excluded.original_at,basis=excluded.basis
        WHERE basis='header' AND excluded.basis<>'header'")?.execute(params![id,date,basis])?;
    if changed > 0 && revisit {
        revise_date(db, id, date, basis)?;
    }
    Ok(())
}

// An observed date is stronger than a fallback. Keep the original list sort
// order, frozen paths and historical versions, but revoke stale previews and
// in-flight preparations for this exact delivery before the writer commits.
pub(super) fn revise_date(
    db: &Connection,
    id: &str,
    date: &str,
    basis: &str,
) -> Result<(), AppError> {
    db.prepare_cached("UPDATE mail_backup_copies SET received_at=?2,time_basis=?3,version=version+1
        WHERE id=(SELECT l.copy_id FROM mail_backup_links l LEFT JOIN message_versions v ON v.message_id=l.message_id
            WHERE l.message_id=?1 AND l.content_version=coalesce(v.content_version,0)
            AND l.position_version=coalesce(v.position_version,0))
        AND original_id=?1 AND is_current=1 AND trashed_at IS NULL
        AND (received_at<>?2 OR time_basis<>?3)")?.execute(params![id,date,basis])?;
    db.prepare_cached("UPDATE mail_backup_items SET original_at=?2,time_basis=?3,lease=lease+1,
        state=CASE WHEN state='working' THEN 'queued' ELSE state END
        WHERE current_id=?1 AND state IN ('queued','working','waiting','failed')
        AND coalesce(current_content,content_version)=coalesce((SELECT content_version FROM message_versions WHERE message_id=?1),0)
        AND coalesce(current_position,position_version)=coalesce((SELECT position_version FROM message_versions WHERE message_id=?1),0)
        AND (original_at IS NOT ?2 OR time_basis IS NOT ?3)")?.execute(params![id,date,basis])?;
    db.prepare_cached("UPDATE mail_backup_items AS i SET state='stopped',reason='dateResolved',lease=lease+1
        WHERE i.current_id=?1 AND i.state IN ('queued','working','waiting','failed','unknown')
        AND EXISTS (SELECT 1 FROM mail_backup_runs r JOIN mail_backup_policies p ON p.source_id=r.source_id
            AND p.epoch=r.policy_epoch WHERE r.id=i.run_id AND p.since>?2)")?.execute(params![id,date])?;
    Ok(())
}

/// An identical original may return with better date evidence after the
/// backup was in trash or a provider version temporarily revoked its link.
fn refresh_copy_date(db: &Connection, target: &str) -> Result<(), AppError> {
    db.prepare_cached("UPDATE mail_backup_copies AS c SET received_at=d.original_at,time_basis=d.basis,version=c.version+1
        FROM mail_backup_links l JOIN message_original_dates d ON d.message_id=l.message_id
        WHERE c.id=?1 AND l.copy_id=c.id AND c.original_id=l.message_id
        AND (c.received_at<>d.original_at OR c.time_basis<>d.basis)")?.execute([target])?;
    Ok(())
}
