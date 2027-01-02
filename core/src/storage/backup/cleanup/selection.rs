use super::{CleanupAction, conflict};
use crate::{
    AppError, BackupBinding, BackupPolicyAction, BackupPolicyUpdate, BackupSelection,
    storage::backup::library::utc,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    tag = "kind",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CleanupScope {
    All,
    TrashBatch {
        batch_id: String,
        version: i64,
    },
    Collection {
        collection_id: String,
    },
    Source {
        binding: BackupBinding,
        folder_id: Option<String>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CleanupSelection {
    pub scope: CleanupScope,
    #[serde(default)]
    pub action: CleanupAction,
    pub since: Option<String>,
    pub until: Option<String>,
    pub time_zone: Option<String>,
}

#[derive(Serialize)]
pub(super) struct Snapshot {
    pub binding: BackupBinding,
    account: String,
    mailbox: String,
    policy_version: i64,
    state: String,
    since: Option<String>,
    zone: Option<String>,
    folders: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyImpact {
    pub source_id: String,
    pub count: u32,
    #[serde(default)]
    pub unknown: u32,
    pub paused: bool,
    pub since: Option<String>,
    pub folder_ids: Vec<String>,
    pub change: Option<BackupPolicyUpdate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adjust_blocked_reason: Option<String>,
}

impl CleanupSelection {
    pub(super) fn normalize(&mut self) -> Result<(), AppError> {
        if matches!(self.scope, CleanupScope::TrashBatch { .. })
            && (self.action != CleanupAction::Permanent
                || self.since.is_some()
                || self.until.is_some()
                || self.time_zone.is_some())
        {
            return Err(AppError::validation("scope"));
        }
        self.since = self.since.as_deref().map(utc).transpose()?;
        self.until = self.until.as_deref().map(utc).transpose()?;
        if matches!((&self.since,&self.until),(Some(a),Some(b)) if a>=b) {
            return Err(AppError::validation("date"));
        }
        if self.until.is_some()
            && self.time_zone.as_ref().is_none_or(|z| {
                z.trim().is_empty() || z.len() > 100 || z.chars().any(char::is_control)
            })
        {
            return Err(AppError::validation("timeZone"));
        }
        Ok(())
    }
    pub(super) fn folder(&self) -> Option<&str> {
        match &self.scope {
            CleanupScope::Source { folder_id, .. } => folder_id.as_deref(),
            _ => None,
        }
    }
    pub(super) fn includes(&self, id: &str) -> bool {
        !matches!(&self.scope,CleanupScope::Source{binding,..} if binding.source_id!=id)
    }
    // Include the other sources of the same collection in the version check.
    // Attaching a new mailbox must also invalidate a detached source's preview.
    pub(super) fn snapshots(&self, db: &Connection) -> Result<Vec<Snapshot>, AppError> {
        let group = match &self.scope {
            CleanupScope::All => None,
            CleanupScope::TrashBatch { batch_id, version } => {
                if !db.prepare_cached("SELECT EXISTS(SELECT 1 FROM mail_backup_cleanups WHERE id=?1 AND state='done' AND version=?2)")?
                    .query_row(params![batch_id,version],|r|r.get::<_,bool>(0))? {return Err(conflict())}
                None
            }
            CleanupScope::Collection { collection_id } => Some(collection_id),
            CleanupScope::Source { binding, .. } => Some(&binding.collection_id),
        };
        let mut list = db
            .prepare_cached(
                "SELECT s.id,s.collection_id,s.version,s.account_id,s.mailbox_source_id,
            coalesce(p.version,0),coalesce(p.state,'off'),p.since,p.time_zone
            FROM mail_backup_sources s LEFT JOIN mail_backup_policies p ON p.source_id=s.id
            WHERE ?1 IS NULL OR s.collection_id=?1 ORDER BY s.id",
            )?
            .query_map([group], |r| {
                Ok(Snapshot {
                    binding: BackupBinding {
                        source_id: r.get(0)?,
                        collection_id: r.get(1)?,
                        version: r.get(2)?,
                    },
                    account: r.get(3)?,
                    mailbox: r.get(4)?,
                    policy_version: r.get(5)?,
                    state: r.get(6)?,
                    since: r.get(7)?,
                    zone: r.get(8)?,
                    folders: vec![],
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if group.is_some() && list.is_empty()
            || matches!(&self.scope,CleanupScope::Source{binding,..} if !list.iter().any(|s|s.binding==*binding))
        {
            return Err(conflict());
        }
        let mut stmt=db.prepare_cached("SELECT folder_id FROM mail_backup_policy_folders WHERE source_id=?1 ORDER BY folder_id")?;
        for s in &mut list {
            s.folders = stmt
                .query_map([&s.binding.source_id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
        }
        Ok(list)
    }
    pub(super) fn undated(&self, db: &Connection, source: &str) -> Result<u32, AppError> {
        if self.since.is_none() && self.until.is_none() {
            return Ok(0);
        }
        Ok(db.prepare_cached(
            "SELECT count(*) FROM mail_backup_copies c WHERE source_id=?1 AND trashed_at IS NULL
             AND time_basis='unknown' AND (?2 IS NULL OR EXISTS(SELECT 1 FROM mail_backup_memberships h
                WHERE h.copy_id=c.id AND h.folder_id=?2))",
        )?.query_row(params![source,self.folder()], |r|r.get(0))?)
    }

    // Stream from the selected folder in copy order. A copy can have many
    // coordinates in one folder and still counts as a single protected item.
    pub(super) fn shared_folders(&self, db: &Connection) -> Result<(u32, Vec<String>), AppError> {
        let CleanupScope::Source {
            binding,
            folder_id: Some(folder),
        } = &self.scope
        else {
            return Ok((0, Vec::new()));
        };
        let mut stmt = db.prepare_cached(
            "SELECT h.copy_id, other.folder_path FROM mail_backup_memberships h INDEXED BY mail_backup_paths
             CROSS JOIN mail_backup_copies c ON c.id=h.copy_id AND c.trashed_at IS NULL
             CROSS JOIN mail_backup_memberships other ON other.copy_id=c.id AND other.folder_id<>h.folder_id
             WHERE h.source_id=?1 AND h.folder_id=?2
             AND (?3 IS NULL OR (c.time_basis<>'unknown' AND c.received_at>=?3))
             AND (?4 IS NULL OR (c.time_basis<>'unknown' AND c.received_at<?4))
             ORDER BY h.copy_id",
        )?;
        let mut rows = stmt.query(params![binding.source_id, folder, self.since, self.until])?;
        let mut previous = String::new();
        let mut paths = std::collections::BTreeSet::new();
        let mut shared = 0;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            if id != previous {
                previous = id;
                shared += 1;
            }
            paths.insert(row.get::<_, String>(1)?);
        }
        Ok((shared, paths.into_iter().collect()))
    }

    pub(super) fn page(
        &self,
        db: &Connection,
        source: &str,
        cursor: &str,
    ) -> Result<Vec<String>, AppError> {
        if let CleanupScope::TrashBatch { batch_id, .. } = &self.scope {
            return Ok(db
                .prepare_cached(
                    "SELECT c.id FROM mail_backup_copies c INDEXED BY mail_backup_batch
                WHERE c.trash_batch_id=?1 AND c.source_id=?2 AND c.id>?3 ORDER BY c.id LIMIT 128",
                )?
                .query_map(params![batch_id, source, cursor], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?);
        }
        Ok(db.prepare_cached("SELECT c.id FROM mail_backup_copies c WHERE c.source_id=?1 AND c.id>?2 AND c.trashed_at IS NULL
            AND (?3 IS NULL OR (c.time_basis<>'unknown' AND c.received_at>=?3))
            AND (?4 IS NULL OR (c.time_basis<>'unknown' AND c.received_at<?4))
            AND (?5 IS NULL OR (EXISTS(SELECT 1 FROM mail_backup_memberships h WHERE h.copy_id=c.id AND h.folder_id=?5)
              AND NOT EXISTS(SELECT 1 FROM mail_backup_memberships h WHERE h.copy_id=c.id AND h.folder_id<>?5)))
            ORDER BY c.id LIMIT 128")?.query_map(params![source,cursor,self.since,self.until,self.folder()],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }
    pub(super) fn impact(
        &self,
        db: &Connection,
        s: &Snapshot,
        count: u32,
        unknown: u32,
    ) -> Result<PolicyImpact, AppError> {
        let mut change = self.adjustment(s);
        let mut adjust_blocked_reason = None;
        if let Some(next) = &change
            && next.action == BackupPolicyAction::Enable
        {
            let current = super::super::scope(db, &s.account)?;
            if current.binding.as_ref() != Some(&s.binding)
                || current.mailbox_source_id != s.mailbox
            {
                return Err(conflict());
            }
            if current
                .check_selection(&s.mailbox, Some(&s.binding), &next.selection.folder_ids)
                .is_err()
            {
                change = None;
                adjust_blocked_reason = Some("folderUnavailable".into());
            }
        }
        Ok(PolicyImpact {
            source_id: s.binding.source_id.clone(),
            count,
            unknown,
            paused: s.state == "paused",
            since: s.since.clone(),
            folder_ids: s.folders.clone(),
            change,
            adjust_blocked_reason,
        })
    }
    fn adjustment(&self, s: &Snapshot) -> Option<BackupPolicyUpdate> {
        use BackupPolicyAction::{Disable, Enable};
        if self.since.is_some() {
            return None;
        }
        let mut selection = BackupSelection {
            account_id: s.account.clone(),
            mailbox_source_id: s.mailbox.clone(),
            binding: Some(s.binding.clone()),
            folder_ids: s.folders.clone(),
            since: s.since.clone(),
            time_zone: s.zone.clone(),
        };
        let action = match (self.folder(), &self.until) {
            (None, None) => Disable,
            (Some(folder), None) => {
                selection.folder_ids.retain(|f| f != folder);
                if selection.folder_ids.len() == s.folders.len() {
                    return None;
                }
                if selection.folder_ids.is_empty() {
                    Disable
                } else {
                    Enable
                }
            }
            (folder, Some(cutoff)) => {
                if folder.is_some_and(|f| s.folders.iter().any(|id| id != f))
                    || s.since.as_ref().is_some_and(|since| since >= cutoff)
                {
                    return None;
                }
                selection.since = Some(cutoff.clone());
                selection.time_zone = self.time_zone.clone();
                Enable
            }
        };
        Some(BackupPolicyUpdate {
            request_id: uuid::Uuid::new_v4().to_string(),
            version: s.policy_version,
            action,
            selection,
            from_now: false,
        })
    }
}
