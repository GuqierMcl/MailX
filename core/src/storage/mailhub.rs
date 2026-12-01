//! Atomic MailHub page application into the shared local inbox and search index.
#[cfg(test)]
mod tests;
use chrono::SecondsFormat;
use rusqlite::{OptionalExtension, params};

use super::{Storage, messages::SyncTarget};
use crate::{
    AppError, ErrorCode,
    mail::MailAddress,
    mailhub::{Identity, Mode, Page},
    sync::headers::MessageRecord,
};

pub(crate) struct Cursors {
    pub history: Option<String>,
    pub delta: String,
}

impl Storage {
    pub(crate) fn mailhub_inbox(
        &self,
        account_id: &str,
        source: &str,
    ) -> Result<Option<SyncTarget>, AppError> {
        Ok(self.db.query_row(
            "SELECT id, uid_validity FROM folders WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'inbox'",
            params![account_id, source],
            |row| Ok(SyncTarget {
                account_id: account_id.to_owned(),
                mailbox_source_id: source.to_owned(),
                folder_id: row.get(0)?,
                uid_validity: row.get(1)?,
            }),
        ).optional()?)
    }

    pub(crate) fn replace_mailhub_directory(
        &mut self,
        account_id: &str,
        directory: Vec<crate::mailhub::Address>,
    ) -> Result<(), AppError> {
        let snapshot =
            serde_json::to_string(&directory).map_err(|_| AppError::new(ErrorCode::Internal))?;
        self.db.execute(
            "INSERT INTO mailhub_directory (account_id, addresses_json) VALUES (?1, ?2)
             ON CONFLICT(account_id) DO UPDATE SET addresses_json = excluded.addresses_json",
            params![account_id, snapshot],
        )?;
        Ok(())
    }

    pub(crate) fn mailhub_directory(
        &self,
        account_id: &str,
        source: &str,
    ) -> Result<crate::MailHubDirectory, AppError> {
        let mut addresses = std::collections::BTreeSet::new();
        let mut projects = std::collections::BTreeMap::new();
        let mut statement = self.db.prepare(
            "SELECT DISTINCT h.received_address, h.project_id, h.project_name
             FROM mailhub_messages h JOIN folders f ON f.id = h.folder_id
             WHERE f.account_id = ?1 AND f.mailbox_source_id = ?2",
        )?;
        let mut rows = statement.query(params![account_id, source])?;
        while let Some(row) = rows.next()? {
            addresses.insert(row.get::<_, String>(0)?);
            if let (Some(id), Some(name)) = (
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ) {
                projects.insert(id, name);
            }
        }
        let snapshot: Option<String> = self
            .db
            .query_row(
                "SELECT addresses_json FROM mailhub_directory WHERE account_id = ?1",
                [account_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(snapshot) = snapshot {
            let directory: Vec<crate::mailhub::Address> =
                serde_json::from_str(&snapshot).map_err(|_| AppError::new(ErrorCode::Internal))?;
            for address in directory {
                addresses.insert(address.email);
                projects.extend(
                    address
                        .projects
                        .into_iter()
                        .map(|project| (project.id, project.name)),
                );
            }
        }
        Ok(crate::MailHubDirectory {
            addresses: addresses.into_iter().collect(),
            projects: projects
                .into_iter()
                .map(|(id, name)| crate::MailHubProject { id, name })
                .collect(),
        })
    }

    pub(crate) fn mailhub_cursors(
        &self,
        target: &SyncTarget,
        identity: &Identity,
    ) -> Result<Option<Cursors>, AppError> {
        self.db.query_row(
            "SELECT instance_id, mail_epoch, history_cursor, delta_cursor FROM mailhub_sync_state WHERE folder_id = ?1",
            [&target.folder_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get(2)?, row.get(3)?)),
        ).optional()?.map(|(instance, epoch, history, delta)| {
            if instance != identity.instance_id || epoch != identity.mail_epoch {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            Ok(Cursors { history, delta })
        }).transpose()
    }

    /// Returns newly inserted UIDs for folder invalidation and delta arrival selection.
    pub(crate) fn apply_mailhub_page(
        &mut self,
        target: &SyncTarget,
        revision: u32,
        identity: &Identity,
        mode: Mode<'_>,
        page: Page,
    ) -> Result<Vec<u32>, AppError> {
        let tx = self.db.transaction()?;
        let current: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM accounts a JOIN folders f ON f.account_id = a.id
               AND f.mailbox_source_id = a.mailbox_source_id
             WHERE a.id = ?1 AND a.mailbox_source_id = ?2 AND a.revision = ?3
               AND f.id = ?4 AND f.uid_validity = ?5 AND f.role = 'inbox'
               AND NOT EXISTS(SELECT 1 FROM mailhub_connections h WHERE h.account_id = a.id
                              AND (h.instance_id <> ?6 OR h.mail_epoch <> ?7)))",
            params![
                target.account_id,
                target.mailbox_source_id,
                revision,
                target.folder_id,
                target.uid_validity,
                identity.instance_id,
                identity.mail_epoch,
            ],
            |row| row.get(0),
        )?;
        if !current {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let advanced = match mode {
            Mode::Bootstrap => tx.execute(
                "INSERT INTO mailhub_sync_state(folder_id, instance_id, mail_epoch, history_cursor, delta_cursor, next_uid)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1) ON CONFLICT(folder_id) DO NOTHING",
                params![target.folder_id, identity.instance_id, identity.mail_epoch, page.next_cursor, page.delta_cursor],
            )?,
            Mode::History(previous) => tx.execute(
                "UPDATE mailhub_sync_state SET history_cursor = ?5
                 WHERE folder_id = ?1 AND instance_id = ?2 AND mail_epoch = ?3 AND history_cursor = ?4",
                params![target.folder_id, identity.instance_id, identity.mail_epoch, previous, page.next_cursor],
            )?,
            Mode::Delta(previous) => tx.execute(
                "UPDATE mailhub_sync_state SET delta_cursor = ?5
                 WHERE folder_id = ?1 AND instance_id = ?2 AND mail_epoch = ?3 AND delta_cursor = ?4",
                params![target.folder_id, identity.instance_id, identity.mail_epoch, previous, page.next_cursor],
            )?,
        };
        if advanced != 1 {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let now = chrono::Utc::now();
        let timestamp = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        // The normal inbox/search visibility guard requires a local folder generation.
        // MailHub's remote progress lives only in the opaque cursors above.
        if matches!(mode, Mode::Bootstrap) {
            let window_start = (now.date_naive() - chrono::Days::new(30)).to_string();
            tx.execute(
                "INSERT INTO folder_sync_cursors (folder_id, uid_validity, window_start, window_capped,
                  backfill_done, highest_uid, updated_at)
                 VALUES (?1, ?2, ?3, 0, 0, 0, ?4)",
                params![target.folder_id, target.uid_validity, window_start, timestamp],
            )?;
        }
        let mut next_uid: i64 = tx.query_row(
            "SELECT next_uid FROM mailhub_sync_state WHERE folder_id = ?1",
            [&target.folder_id],
            |row| row.get(0),
        )?;
        let mut records = Vec::with_capacity(page.items.len());
        let mut insert = tx.prepare(
            "INSERT INTO mailhub_messages(folder_id, remote_id, local_uid, received_address, project_id, project_name)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(folder_id, remote_id) DO NOTHING",
        )?;
        for message in page.items {
            let uid = u32::try_from(next_uid)
                .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
            let project = message.project.as_ref();
            if insert.execute(params![
                target.folder_id,
                message.id,
                uid,
                message.to_email,
                project.map(|p| &p.id),
                project.map(|p| &p.name)
            ])? == 0
            {
                continue;
            }
            next_uid += 1;
            records.push(MessageRecord {
                uid,
                message_id_header: message.message_id,
                original_message_id: None,
                sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
                in_reply_to: None,
                references_header: None,
                subject: message.subject,
                from_name: None,
                from_address: message.from_email,
                to_addresses: vec![MailAddress {
                    name: None,
                    address: message.to_email,
                }],
                cc_addresses: vec![],
                reply_to_addresses: vec![],
                received_at: message
                    .received_at
                    .to_rfc3339_opts(SecondsFormat::Millis, true),
                sent_at: None,
                size: Some(message.raw_size),
                is_read: false,
                is_flagged: false,
                flags: vec![],
                has_attachment: false,
            });
        }
        drop(insert);
        Self::store_message_headers(&tx, target, &records, &timestamp)?;
        tx.execute(
            "UPDATE folders SET total_count = total_count + ?2, unread_count = unread_count + ?2,
             synced_at = ?3 WHERE id = ?1",
            params![target.folder_id, records.len() as i64, timestamp],
        )?;
        tx.execute(
            "UPDATE mailhub_sync_state SET next_uid = ?2 WHERE folder_id = ?1",
            params![target.folder_id, next_uid],
        )?;
        if !matches!(mode, Mode::Delta(_)) && page.next_cursor.is_none() {
            tx.execute(
                "UPDATE folder_sync_cursors SET backfill_done = 1, updated_at = ?2 WHERE folder_id = ?1",
                params![target.folder_id, timestamp],
            )?;
        }
        tx.commit()?;
        let uids: Vec<_> = records.into_iter().map(|record| record.uid).collect();
        self.thread_stored(&target.folder_id, target.uid_validity, &uids);
        Ok(uids)
    }

    pub(crate) fn mailhub_remote_id(
        &self,
        target: &SyncTarget,
        uid: u32,
    ) -> Result<Option<String>, AppError> {
        Ok(self.db.query_row(
            "SELECT h.remote_id FROM mailhub_messages h JOIN messages m ON m.folder_id = h.folder_id AND m.uid = h.local_uid
             WHERE h.folder_id = ?1 AND h.local_uid = ?2 AND m.uid_validity = ?3
               AND m.account_id = ?4 AND m.mailbox_source_id = ?5",
            params![target.folder_id, uid, target.uid_validity, target.account_id, target.mailbox_source_id],
            |row| row.get(0),
        ).optional()?)
    }
}
