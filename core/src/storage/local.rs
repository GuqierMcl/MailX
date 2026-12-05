//! The local container: an account with no server, credentials or proxy.
//!
//! Created on demand when the user first adds a local folder, not at startup,
//! so a fresh install never grows an empty account. Its structural Trash folder
//! is always present so deleting a local folder can keep mail recoverable.

use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use super::Storage;
use crate::error::AppError;

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl Storage {
    /// Returns the local container id, creating the account and its structural
    /// Trash folder when missing.
    pub(crate) fn ensure_local_account(&mut self) -> Result<String, AppError> {
        let tx = self.db.transaction()?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM accounts
                 WHERE COALESCE(protocol_kind, mail_backend) = 'local'
                 ORDER BY created_at, id LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let account_id = match existing {
            Some(id) => id,
            None => {
                let id = Uuid::new_v4().to_string();
                let timestamp = now();
                tx.execute(
                    "INSERT INTO accounts(id,revision,display_name,color,sender_name,use_provider_icon,sync_window,email_address,provider_id,mailbox_source_id,created_at,updated_at,mail_backend,protocol_kind)
                     VALUES (?1,1,'Local Folders',NULL,NULL,0,NULL,'',NULL,'local',?2,?2,'imapSmtp','local')",
                    params![id, timestamp],
                )?;
                id
            }
        };
        ensure_local_trash(&tx, &account_id)?;
        tx.commit()?;
        Ok(account_id)
    }
}

/// Inserts the local container's structural Trash folder and its UID allocator
/// row when they are missing. The folder cannot be deleted by the user.
fn ensure_local_trash(tx: &Connection, account_id: &str) -> Result<(), AppError> {
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM folders
             WHERE account_id = ?1 AND mailbox_source_id = 'local'
               AND origin = 'local' AND role = 'trash'
             LIMIT 1",
            [account_id],
            |row| row.get(0),
        )
        .optional()?;
    if existing.is_some() {
        return Ok(());
    }
    let folder_id = Uuid::new_v4().to_string();
    let remote_name = format!("local:{folder_id}");
    tx.execute(
        "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at, origin)
         VALUES (?1,?2,'local',?3,NULL,'Trash',NULL,'trash',1,'[]',0,0,NULL,1,?4,'local')",
        params![folder_id, account_id, remote_name, now()],
    )?;
    tx.execute(
        "INSERT INTO folder_seq(folder_id,generation,highest_uid) VALUES (?1,1,0)",
        [&folder_id],
    )?;
    Ok(())
}
