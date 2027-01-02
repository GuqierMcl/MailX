//! A number is evidence for a single position. Missing observations are no-ops.
use super::{AppError, Connection, Storage, SyncTarget, current_target, params};
use crate::{
    accounts::backend::MailBackend,
    mail::compatibility::{IdentityCapability, ProviderIdentity},
};
use std::{borrow::Cow, collections::BTreeMap};

impl ProviderIdentity {
    pub(crate) fn parts(&self) -> (&'static str, Cow<'_, str>) {
        match self {
            Self::Gmail(id) => ("gmail_message_id", Cow::Owned(id.to_string())),
            Self::EmailId(id) => ("imap_emailid", Cow::Borrowed(id)),
        }
    }
}

pub(super) fn observe(
    db: &Connection,
    target: &SyncTarget,
    id: &str,
    value: &ProviderIdentity,
    existing: bool,
) -> Result<bool, AppError> {
    let (kind, text) = value.parts();
    let changed = db.prepare_cached(
        "INSERT INTO message_provider_identities(message_id,account_id,mailbox_source_id,kind,value)
         VALUES (?1,?2,?3,?4,?5)
         ON CONFLICT(message_id) DO UPDATE SET
           conflicted=(kind=excluded.kind),
           value=CASE WHEN kind=excluded.kind THEN value ELSE excluded.value END,
           kind=excluded.kind
         WHERE account_id=excluded.account_id AND mailbox_source_id=excluded.mailbox_source_id
           AND conflicted=0 AND ((kind=excluded.kind AND value<>excluded.value)
             OR (kind='imap_emailid' AND excluded.kind='gmail_message_id'))"
    )?.execute(params![id,target.account_id,target.mailbox_source_id,kind,text])?;
    if changed != 0 && matches!(value, ProviderIdentity::EmailId(_)) {
        crate::storage::backup::identity::invalidate_other_labels(db, id)?;
    }
    if changed != 0 && matches!(value, ProviderIdentity::Gmail(_)) {
        if existing {
            crate::storage::organization::keep_local(
                db,
                &target.account_id,
                &target.mailbox_source_id,
                id,
            )?;
        }
        crate::storage::backup::identity::observe(db, target, id)?;
        // A label can arrive after the first inconclusive check without
        // a COPYUID. Only a new matching observation re-arms verification.
        db.prepare_cached("UPDATE message_move_resolutions SET evidence_version=evidence_version+1
            WHERE message_id IN (SELECT message_id FROM message_provider_identities
                WHERE account_id=?1 AND mailbox_source_id=?2 AND kind='gmail_message_id' AND value=?3 AND conflicted=0)
              AND target_folder_id=?4 AND target_uid_validity=?5 AND method='move' AND receipt_uid IS NULL
              AND checked_version=evidence_version AND state='unresolved'")?
            .execute(params![target.account_id,target.mailbox_source_id,text,target.folder_id,target.uid_validity])?;
    }
    Ok(changed != 0)
}

/// Capture local versions before I/O, including when a UID returns to its old folder.
#[derive(Default)]
pub(crate) struct RepairPage {
    pub before: i64,
    pub positions: BTreeMap<u32, (String, i64)>,
}

pub(in crate::storage) const PAGE:&str =
    "SELECT m.uid,m.id,coalesce((SELECT position_version FROM message_versions WHERE message_id=m.id),0),m.remote_state='present' AND m.sync_link_state='linked'
        AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND (p.message_id IS NULL OR (?4 AND p.kind='imap_emailid' AND p.conflicted=0))
     FROM messages m LEFT JOIN message_provider_identities p ON p.message_id=m.id
     WHERE m.folder_id=?1 AND m.uid_validity=?2 AND m.uid<?3 ORDER BY m.uid DESC LIMIT 32";

impl Storage {
    /// Limit visited rows, not just hits. A fully numbered folder stays cheap.
    pub(crate) fn identity_page(
        &self,
        target: &SyncTarget,
        before: i64,
        cap: IdentityCapability,
    ) -> Result<RepairPage, AppError> {
        let mut page = RepairPage::default();
        if !current_target(&self.db, target)? {
            return Ok(page);
        }
        let mut stmt = self.db.prepare_cached(PAGE)?;
        let mut rows = stmt.query(params![
            target.folder_id,
            target.uid_validity,
            before,
            cap == IdentityCapability::Gmail
        ])?;
        while let Some(row) = rows.next()? {
            page.before = row.get(0)?;
            if row.get::<_, bool>(3)? {
                page.positions
                    .insert(row.get(0)?, (row.get(1)?, row.get(2)?));
            }
        }
        Ok(page)
    }

    pub(crate) fn save_provider_ids(
        &mut self,
        target: &SyncTarget,
        revision: u32,
        positions: &BTreeMap<u32, (String, i64)>,
        values: &[(u32, ProviderIdentity)],
    ) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        if !current_target(&tx, target)?
            || !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM accounts WHERE id=?1 AND revision=?2)",
                params![target.account_id, revision],
                |r| r.get::<_, bool>(0),
            )?
            || Self::account_backend_in(&tx, &target.account_id)?.backend != MailBackend::ImapSmtp
        {
            return Ok(false);
        }
        let mut changed = false;
        let gmail = crate::storage::folders::account_uses_overlapping_label_folders(
            &tx,
            &target.account_id,
        )?;
        let grouping = super::label_groups::Snapshot::capture(
            &tx,
            target,
            gmail,
            positions.keys().copied(),
            &[],
            values.iter().map(|(_, v)| v),
        )?;
        for (uid, value) in values {
            if !gmail && matches!(value, ProviderIdentity::Gmail(_)) {
                continue;
            }
            let Some((id, version)) = positions.get(uid) else {
                continue;
            };
            if tx
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE id=?1 AND folder_id=?2
                   AND uid_validity=?3 AND uid=?4 AND coalesce((SELECT position_version FROM message_versions WHERE message_id=messages.id),0)=?5 AND remote_state='present'
                   AND id NOT IN (SELECT message_id FROM message_move_resolutions) AND sync_link_state='linked')",
                )?
                .query_row(
                    params![id, target.folder_id, target.uid_validity, uid, version],
                    |r| r.get::<_, bool>(0),
                )?
            {
                changed |= observe(&tx, target, id, value, true)?;
            }
        }
        if changed {
            if let Some(grouping) = grouping {
                grouping.finish(&tx, target)?;
            }
            let ids = positions
                .values()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>();
            crate::storage::organization::recheck(&tx, &ids)?;
            crate::storage::flag_changes::reconcile_object_flags(
                &tx,
                &ids,
                &chrono::Utc::now().to_rfc3339(),
            )?;
        }
        let registered = changed
            && crate::storage::backup::increment::receive(
                &tx,
                &target.folder_id,
                target.uid_validity,
                &values.iter().map(|(uid, _)| *uid).collect::<Vec<_>>(),
            )?;
        tx.commit()?;
        if registered {
            self.backup_notify.notify_one();
        }
        Ok(changed)
    }
}

/// Work is selected by local IDs already queued, never by a shared header.
pub(crate) struct RepairTarget {
    pub remote_name: String,
    pub target: SyncTarget,
    pub positions: BTreeMap<u32, (String, i64)>,
}
pub(in crate::storage) const PRIORITY:&str =
    "SELECT m.id,m.uid,m.folder_id,m.uid_validity,coalesce((SELECT position_version FROM message_versions WHERE message_id=m.id),0),f.remote_name
     FROM json_each(?1) j CROSS JOIN messages m ON m.id=j.value
     JOIN folders f ON f.id=m.folder_id JOIN folder_sync_cursors c ON c.folder_id=f.id
     JOIN accounts a ON a.id=m.account_id
     LEFT JOIN message_provider_identities p ON p.message_id=m.id
     WHERE m.account_id=?2 AND m.mailbox_source_id=?3 AND a.mailbox_source_id=?3 AND a.revision=?4
       AND f.selectable=1 AND f.origin='remote' AND c.uid_validity=m.uid_validity AND m.uid_validity>0
       AND m.remote_state='present' AND m.sync_link_state='linked' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
       AND (p.message_id IS NULL OR (?5 AND p.kind='imap_emailid' AND p.conflicted=0))";
impl Storage {
    pub(crate) fn priority_identities(
        &self,
        account: &str,
        source: &str,
        revision: u32,
        ids: &[&str],
        cap: IdentityCapability,
    ) -> Result<Vec<RepairTarget>, AppError> {
        let mut groups = BTreeMap::new();
        let mut stmt = self.db.prepare_cached(PRIORITY)?;
        let mut rows = stmt.query(params![
            super::encode(&ids)?,
            account,
            source,
            revision,
            cap == IdentityCapability::Gmail
        ])?;
        while let Some(row) = rows.next()? {
            let folder_id: String = row.get(2)?;
            let uid_validity = row.get(3)?;
            let remote_name = row.get(5)?;
            let group = groups
                .entry(folder_id.clone())
                .or_insert_with(|| RepairTarget {
                    remote_name,
                    target: SyncTarget {
                        account_id: account.to_owned(),
                        mailbox_source_id: source.to_owned(),
                        folder_id,
                        uid_validity,
                    },
                    positions: BTreeMap::new(),
                });
            group
                .positions
                .insert(row.get(1)?, (row.get(0)?, row.get(4)?));
        }
        Ok(groups.into_values().collect())
    }
}
