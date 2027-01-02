use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, params};

use super::{Storage, decode, encode};
use crate::{
    AppError, ErrorCode,
    accounts::{model::CredentialSnapshot, types::RemoveAccountRequest},
};

impl Storage {
    pub(crate) fn create_request_was_removed(&self, request_id: &str) -> Result<bool, AppError> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM removed_create_requests WHERE request_id = ?1)",
            [request_id],
            |row| row.get(0),
        )?)
    }

    /// All checks and durable cleanup intents share the transaction with the
    /// cascading delete. AccountService's lock also serializes queue claims.
    #[cfg(test)]
    pub(crate) fn remove_account(
        &mut self,
        request: &RemoveAccountRequest,
    ) -> Result<Vec<String>, AppError> {
        self.remove_account_checked(request, None)
    }

    pub(crate) fn remove_account_checked(
        &mut self,
        request: &RemoveAccountRequest,
        backup_confirmation: Option<&str>,
    ) -> Result<Vec<String>, AppError> {
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            let id = &request.account_id;
            let revision: Option<u32> = tx
                .query_row("SELECT revision FROM accounts WHERE id = ?1", [id], |row| {
                    row.get(0)
                })
                .optional()?;
            match revision {
                Some(revision) if revision != request.expected_revision => {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                None => {
                    let receipt: Option<(u32, String)> = tx
                    .query_row(
                        "SELECT revision, draft_ids FROM account_removals WHERE account_id = ?1",
                        [id],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                    return match receipt {
                        Some((revision, drafts)) if revision == request.expected_revision => {
                            decode(&drafts)
                        }
                        Some(_) => Err(AppError::new(ErrorCode::Conflict)),
                        None => Err(AppError::new(ErrorCode::NotFound)),
                    };
                }
                Some(_) => {}
            }
            super::backup::check_change(&tx, id, crate::BackupChange::Remove, backup_confirmation)?;
            let sending: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM outbox WHERE account_id = ?1 AND state = 'sending')",
                [id],
                |row| row.get(0),
            )?;
            if sending {
                return Err(AppError::new(ErrorCode::AlreadySending));
            }
            let authoritative_count: u32 = tx.query_row(
            "SELECT COUNT(*) FROM messages
             WHERE account_id = ?1 AND (id IN (SELECT message_id FROM message_move_resolutions) OR (body_retention = 'authoritative' AND remote_state <> 'deleted'))",
            [id],
            |row| row.get(0),
        )?;
            if authoritative_count > 0 && !request.confirm_authoritative_destroy {
                return Err(AppError::authoritative_destroy_confirmation_required(
                    authoritative_count,
                ));
            }
            let retired_at =
                chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            {
                let hashes: Vec<String> = {
                    let mut stmt = tx.prepare(
                        "SELECT DISTINCT b.raw_sha256
                     FROM message_bodies b
                     JOIN messages m ON m.id = b.message_id
                     WHERE m.account_id = ?1
                     UNION
                     SELECT DISTINCT da.blob_hash
                     FROM draft_attachments da
                     JOIN drafts d ON d.id = da.draft_id
                     WHERE d.account_id = ?1
                     UNION
                     SELECT DISTINCT snapshot_hash
                     FROM outbox
                     WHERE account_id = ?1 AND snapshot_hash IS NOT NULL
                     UNION
                     SELECT DISTINCT icon_blob_hash
                     FROM accounts
                     WHERE id = ?1 AND icon_blob_hash IS NOT NULL",
                    )?;
                    stmt.query_map([id], |row| row.get(0))?
                        .collect::<Result<_, _>>()?
                };
                super::bodies::retire_blob_hashes(
                    &tx,
                    hashes.iter().map(String::as_str),
                    "remove_account",
                    &retired_at,
                )?;
            }
            let draft_ids = {
                let mut statement =
                    tx.prepare("SELECT id FROM drafts WHERE account_id = ?1 ORDER BY id")?;
                statement
                    .query_map([id], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            let mut secret_refs = {
                let mut statement = tx.prepare(
                "SELECT secret_ref FROM auth_profiles WHERE account_id = ?1
                 UNION SELECT secret_ref FROM network_routes WHERE account_id = ?1 AND secret_ref IS NOT NULL",
            )?;
                statement
                    .query_map([id], |row| row.get::<_, String>(0))?
                    .collect::<Result<BTreeSet<_>, _>>()?
            };
            let mut create_requests = {
                let mut statement =
                    tx.prepare("SELECT request_id FROM create_requests WHERE account_id = ?1")?;
                statement
                    .query_map([id], |row| row.get::<_, String>(0))?
                    .collect::<Result<BTreeSet<_>, _>>()?
            };
            {
                // Include applied and unapplied writes: either may have left keys
                // in the host store. Never run their recovery before removal.
                let mut statement = tx.prepare(
                    "SELECT snapshot_json, new_refs_json, retired_refs_json, create_request_json
                 FROM credential_journal WHERE account_id = ?1",
                )?;
                let journals = statement.query_map([id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                })?;
                for journal in journals {
                    let (snapshot, new, retired, create) = journal?;
                    let snapshot: CredentialSnapshot = decode(&snapshot)?;
                    if snapshot.account_id() != id {
                        return Err(AppError::new(ErrorCode::StorageIncompatible));
                    }
                    secret_refs.extend(snapshot.refs());
                    secret_refs.extend(decode::<Vec<String>>(&new)?);
                    secret_refs.extend(decode::<Vec<String>>(&retired)?);
                    if let Some(create) = create {
                        create_requests.insert(decode::<(String, String)>(&create)?.0);
                    }
                }
            }
            tx.execute(
                "INSERT INTO account_removals(account_id, revision, draft_ids) VALUES (?1, ?2, ?3)
             ON CONFLICT(account_id) DO UPDATE SET
                 revision = excluded.revision,
                 draft_ids = excluded.draft_ids",
                params![id, request.expected_revision, encode(&draft_ids)?],
            )?;
            for request_id in create_requests {
                tx.execute(
                    "INSERT INTO removed_create_requests(request_id, account_id) VALUES (?1, ?2)
                 ON CONFLICT(request_id) DO UPDATE SET account_id = excluded.account_id",
                    params![request_id, id],
                )?;
            }
            for key in secret_refs {
                tx.execute(
                    "INSERT OR IGNORE INTO secret_gc(secret_ref, account_id) VALUES (?1, ?2)",
                    params![key, id],
                )?;
            }
            // v1 configuration and create-idempotency rows have no CASCADE.
            // Removing journals in this transaction prevents later recovery from
            // applying any obsolete snapshot or losing its key-cleanup intent.
            for table in [
                "credential_journal",
                "identity_smtp",
                "create_requests",
                "mail_connections",
                "ews_connections",
                "pop3_connections",
                "graph_connections",
                "network_routes",
                "auth_profiles",
            ] {
                tx.execute(&format!("DELETE FROM {table} WHERE account_id = ?1"), [id])?;
            }
            // Bulk-delete FTS5 / search_docs and EWS item rows via their PK/folder_id
            // indexes before cascading `DELETE FROM accounts`, avoiding per-row trigger
            // overhead and full `ews_items` table scans.
            tx.execute(
                "DELETE FROM search_fts WHERE rowid IN (
                   SELECT d.rowid FROM search_docs d
                   JOIN messages m ON m.id = d.email_id
                   WHERE m.account_id = ?1
                 )",
                [id],
            )?;
            tx.execute(
                "DELETE FROM search_docs WHERE email_id IN (
                   SELECT id FROM messages WHERE account_id = ?1
                 )",
                [id],
            )?;
            tx.execute(
                "DELETE FROM search_fts WHERE rowid IN (
                   SELECT d.rowid FROM search_docs d
                   JOIN outbox o ON d.email_id = 'local-sent:' || o.id
                   WHERE o.account_id = ?1
                 )",
                [id],
            )?;
            tx.execute(
                "DELETE FROM search_docs WHERE email_id IN (
                   SELECT 'local-sent:' || id FROM outbox WHERE account_id = ?1
                 )",
                [id],
            )?;
            tx.execute(
                "DELETE FROM ews_items WHERE folder_id IN (
                   SELECT id FROM folders WHERE account_id = ?1
                 )",
                [id],
            )?;
            // Saved assistant conversations whose tool calls touched this account
            // go with it; their messages and account links follow by cascade.
            tx.execute(
                "DELETE FROM assistant_conversations WHERE id IN (
               SELECT conversation_id FROM assistant_conversation_accounts WHERE account_id = ?1)",
                [id],
            )?;
            tx.execute("DELETE FROM accounts WHERE id = ?1", [id])?;
            tx.commit()?;
            Ok(draft_ids)
        })
    }

    pub(crate) fn removed_secrets(&self) -> Result<Vec<String>, AppError> {
        let mut statement = self
            .db
            .prepare("SELECT DISTINCT secret_ref FROM secret_gc ORDER BY secret_ref")?;
        Ok(statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    pub(crate) fn removed_secrets_pending(&self, account_id: &str) -> Result<bool, AppError> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM secret_gc WHERE account_id = ?1)",
            [account_id],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn acknowledge_removed_secret(&self, key: &str) -> Result<(), AppError> {
        self.db
            .execute("DELETE FROM secret_gc WHERE secret_ref = ?1", [key])?;
        Ok(())
    }
}
