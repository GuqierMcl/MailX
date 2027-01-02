//! A destination groups independent source snapshots. No account or message
//! identity is inferred from an address or from a historical collection.
use super::{BackupBinding, BackupScope, policy::now, runs::conflict, scope};
use crate::{
    AppError, MailxCore,
    storage::{encode, with_durable_synchronous_mut},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Destinations {
    pub previous_source_id: Option<String>,
    pub candidates: Vec<BackupBinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupChoice {
    pub request_id: String,
    pub account_id: String,
    pub mailbox_source_id: String,
    pub previous_source_id: Option<String>,
    /// None is an explicit choice of a new, independent collection.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub history: Option<BackupBinding>,
}

pub(super) fn candidates(db: &Connection, account: &str) -> Result<Option<Destinations>, AppError> {
    // Sources are append-only. Use insertion order even if the clock moves
    // backwards or several replacements commit in the same millisecond.
    let previous_source_id: Option<String> = db
        .query_row(
            "SELECT id FROM mail_backup_sources
        WHERE account_id=?1 AND detached_at IS NOT NULL ORDER BY rowid DESC LIMIT 1",
            [account],
            |r| r.get(0),
        )
        .optional()?;
    let candidates=db.prepare_cached("SELECT s.collection_id,s.id,s.version FROM mail_backup_sources s
        WHERE s.detached_at IS NOT NULL AND (s.id=?2 OR s.address=(SELECT email_address FROM accounts WHERE id=?1) COLLATE NOCASE)
        AND NOT EXISTS(SELECT 1 FROM mail_backup_sources other WHERE other.collection_id=s.collection_id
            AND (other.rowid>s.rowid OR other.detached_at IS NULL)) ORDER BY s.rowid DESC")?
        .query_map(params![account,previous_source_id],|r|Ok(BackupBinding{collection_id:r.get(0)?,source_id:r.get(1)?,version:r.get(2)?}))?
        .collect::<Result<Vec<_>,_>>()?;
    Ok(
        (previous_source_id.is_some() || !candidates.is_empty()).then_some(Destinations {
            previous_source_id,
            candidates,
        }),
    )
}

pub(super) fn attach(
    db: &Connection,
    scope: &BackupScope,
    history: Option<BackupBinding>,
    now: &str,
) -> Result<BackupBinding, AppError> {
    let collection_id = match history {
        Some(target) => target.collection_id,
        None => {
            let id = Uuid::new_v4().to_string();
            db.execute(
                "INSERT INTO mail_backup_collections(id,created_at) VALUES(?1,?2)",
                params![id, now],
            )?;
            id
        }
    };
    let source_id = Uuid::new_v4().to_string();
    if db.execute("INSERT INTO mail_backup_sources(id,collection_id,account_id,mailbox_source_id,backend,display_name,address,attached_at)
        SELECT ?1,?2,id,mailbox_source_id,?3,display_name,email_address,?4 FROM accounts WHERE id=?5 AND mailbox_source_id=?6",
        params![source_id,collection_id,scope.backend,now,scope.account_id,scope.mailbox_source_id])?!=1{return Err(conflict())}
    Ok(BackupBinding {
        collection_id,
        source_id,
        version: 1,
    })
}

impl MailxCore {
    pub fn choose_mail_backup(&self, mut choice: BackupChoice) -> Result<BackupBinding, AppError> {
        choice.request_id = Uuid::parse_str(&choice.request_id)
            .map_err(|_| AppError::validation("requestId"))?
            .to_string();
        let hash = format!("{:x}", Sha256::digest(encode(&choice)?.as_bytes()));
        let mut service = self.accounts()?;
        with_durable_synchronous_mut(&mut service.storage_mut().db, |db| {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let current = scope(&tx, &choice.account_id)?;
            if current.mailbox_source_id != choice.mailbox_source_id {
                return Err(conflict());
            }
            if let Some((source, previous)) = tx
                .query_row(
                    "SELECT source_id,request_hash FROM mail_backup_choices WHERE request_id=?1",
                    [&choice.request_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?
            {
                return current
                    .binding
                    .filter(|b| b.source_id == source && previous == hash)
                    .ok_or_else(conflict);
            }
            let options = current.destinations.as_ref().ok_or_else(conflict)?;
            if current.binding.is_some()
                || options.previous_source_id != choice.previous_source_id
                || choice
                    .history
                    .as_ref()
                    .is_some_and(|h| !options.candidates.contains(h))
            {
                return Err(conflict());
            }
            let binding = attach(&tx, &current, choice.history, &now())?;
            tx.execute("INSERT INTO mail_backup_choices(request_id,request_hash,source_id) VALUES(?1,?2,?3)",params![choice.request_id,hash,binding.source_id])?;
            tx.commit()?;
            Ok(binding)
        })
    }
}
