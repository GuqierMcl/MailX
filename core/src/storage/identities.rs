//! Sender identities (aliases) and their signature and template overrides.
use rusqlite::params;

use super::{Storage, decode, encode};
use crate::{
    AccountTemplateMode, AppError, ErrorCode,
    drafts::types::DraftKind,
    identities::{
        IdentityReplySignature, IdentitySignature, IdentityTemplateDefault,
        MAX_IDENTITIES_PER_ACCOUNT, SenderIdentity,
    },
};

/// A validated alias to insert or update.
pub(crate) struct IdentityRow<'a> {
    pub sent_folder: Option<Option<&'a str>>,
    pub id: &'a str,
    pub account_id: &'a str,
    pub address: &'a str,
    pub sender_name: Option<&'a str>,
    pub reply_to: Option<&'a str>,
    pub bcc: Option<&'a [String]>,
    pub signature: &'a IdentitySignature,
    pub reply_signature: Option<&'a IdentityReplySignature>,
    pub template: Option<&'a [IdentityTemplateDefault]>,
    pub hidden: bool,
    pub now: &'a str,
}

fn signature(mode: Option<String>, signature_id: Option<String>) -> IdentitySignature {
    match (mode.as_deref(), signature_id) {
        (Some("none"), _) => IdentitySignature::None,
        (Some("specific"), Some(signature_id)) => IdentitySignature::Specific { signature_id },
        _ => IdentitySignature::FollowAccount,
    }
}

fn reply_signature(mode: Option<String>, signature_id: Option<String>) -> IdentityReplySignature {
    match (mode.as_deref(), signature_id) {
        (Some("followAccount"), _) => IdentityReplySignature::FollowAccount,
        (Some("sameAsNew"), _) => IdentityReplySignature::SameAsNew,
        (Some("none"), _) => IdentityReplySignature::None,
        (Some("specific"), Some(signature_id)) => IdentityReplySignature::Specific { signature_id },
        _ => IdentityReplySignature::Auto,
    }
}

fn validate_sent_folder(
    db: &rusqlite::Connection,
    account_id: &str,
    folder: Option<&str>,
) -> Result<(), AppError> {
    if let Some(folder) = folder {
        let valid: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM folders f JOIN accounts a ON a.id = f.account_id
             WHERE a.id=?1 AND f.id=?2 AND f.mailbox_source_id=a.mailbox_source_id
               AND f.selectable=1 AND f.role NOT IN ('trash','junk'))",
            params![account_id, folder],
            |r| r.get(0),
        )?;
        if !valid {
            return Err(AppError::validation("sentFolder"));
        }
    }
    Ok(())
}

impl Storage {
    /// Every sending address of the given accounts (all when `None`): per
    /// account the primary address, then its aliases in the order added.
    /// Accounts come in the order they were added.
    pub(crate) fn sender_identities(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<SenderIdentity>, AppError> {
        let filter = account_ids.map(|ids| encode(&ids)).transpose()?;
        let mut accounts = self.db.prepare(
            "SELECT a.id, a.email_address, a.sender_name,
                    NOT EXISTS(SELECT 1 FROM sender_identities s
                               WHERE s.account_id = a.id AND s.is_default = 1),
                    a.reply_to, a.bcc, a.sent_folder
             FROM accounts a
             WHERE ?1 IS NULL OR a.id IN (SELECT value FROM json_each(?1))
             ORDER BY a.created_at, a.id",
        )?;
        let mut rows = accounts.query([&filter])?;
        let mut primaries = Vec::new();
        while let Some(row) = rows.next()? {
            primaries.push(SenderIdentity {
                id: None,
                smtp: None,
                sent_folder: row.get(6)?,
                account_id: row.get(0)?,
                address: row.get(1)?,
                sender_name: row.get(2)?,
                reply_to: row.get(4)?,
                bcc: decode(&row.get::<_, String>(5)?)?,
                is_wildcard: false,
                signature: IdentitySignature::FollowAccount,
                reply_signature: IdentityReplySignature::Auto,
                template: Vec::new(),
                hidden: false,
                is_primary: true,
                is_default: row.get(3)?,
            });
        }
        let mut aliases = self.db.prepare(
            "SELECT s.id, s.account_id, s.address, s.sender_name, s.reply_to, s.hidden,
                    s.is_default, g.mode, g.signature_id, s.bcc, s.is_wildcard, s.sent_folder,
                    rg.mode, rg.signature_id
             FROM sender_identities s
             LEFT JOIN identity_signatures g ON g.identity_id = s.id
             LEFT JOIN identity_reply_signatures rg ON rg.identity_id = s.id
             WHERE ?1 IS NULL OR s.account_id IN (SELECT value FROM json_each(?1))
             ORDER BY s.created_at, s.rowid",
        )?;
        let mut rows = aliases.query([&filter])?;
        let mut aliases = Vec::new();
        while let Some(row) = rows.next()? {
            let address: String = row.get(2)?;
            aliases.push(SenderIdentity {
                sent_folder: row.get(11)?,
                id: Some(row.get(0)?),
                smtp: None,
                account_id: row.get(1)?,
                is_wildcard: row.get(10)?,
                address,
                bcc: decode(&row.get::<_, String>(9)?)?,
                sender_name: row.get(3)?,
                reply_to: row.get(4)?,
                hidden: row.get(5)?,
                is_default: row.get(6)?,
                signature: signature(row.get(7)?, row.get(8)?),
                reply_signature: reply_signature(row.get(12)?, row.get(13)?),
                template: Vec::new(),
                is_primary: false,
            });
        }
        let mut templates = self.db.prepare(
            "SELECT t.identity_id, t.kind, t.mode, t.template_id
             FROM identity_templates t
             JOIN sender_identities s ON s.id = t.identity_id
             WHERE ?1 IS NULL OR s.account_id IN (SELECT value FROM json_each(?1))
             ORDER BY t.rowid",
        )?;
        let mut rows = templates.query([&filter])?;
        while let Some(row) = rows.next()? {
            let identity_id: String = row.get(0)?;
            let kind = DraftKind::parse(&row.get::<_, String>(1)?)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
            let mode: String = row.get(2)?;
            let template_id: Option<String> = row.get(3)?;
            let selection = match (mode.as_str(), template_id) {
                ("none", _) => AccountTemplateMode::None,
                ("specific", Some(template_id)) => AccountTemplateMode::Specific { template_id },
                _ => continue,
            };
            if let Some(alias) = aliases
                .iter_mut()
                .find(|alias| alias.id.as_deref() == Some(identity_id.as_str()))
            {
                alias
                    .template
                    .push(IdentityTemplateDefault { kind, selection });
            }
        }
        let mut all = Vec::with_capacity(primaries.len() + aliases.len());
        for primary in primaries {
            let account_id = primary.account_id.clone();
            let address = primary.address.clone();
            all.push(primary);
            // An alias the primary address was later changed to is the
            // primary now; it is not offered twice.
            all.extend(
                aliases
                    .iter()
                    .filter(|alias| {
                        alias.account_id == account_id
                            && !alias.address.eq_ignore_ascii_case(&address)
                    })
                    .cloned(),
            );
        }
        Ok(all)
    }

    /// One account's sending addresses, primary first. `NotFound` if the
    /// account does not exist.
    pub(crate) fn identities_of_account(
        &self,
        account_id: &str,
    ) -> Result<Vec<SenderIdentity>, AppError> {
        let all = self.sender_identities(Some(&[account_id.to_owned()]))?;
        if all.is_empty() {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        Ok(all)
    }

    pub(crate) fn save_primary_identity(
        &mut self,
        account_id: &str,
        reply_to: Option<Option<&str>>,
        bcc: Option<&[String]>,
        sent_folder: Option<Option<&str>>,
    ) -> Result<(), AppError> {
        validate_sent_folder(&self.db, account_id, sent_folder.flatten())?;
        let changed = self.db.execute(
            "UPDATE accounts SET reply_to = CASE WHEN ?2 THEN ?3 ELSE reply_to END,
                 bcc = COALESCE(?4, bcc),
                 sent_folder = CASE WHEN ?5 THEN ?6 ELSE sent_folder END WHERE id = ?1",
            params![
                account_id,
                reply_to.is_some(),
                reply_to.flatten(),
                bcc.map(|list| encode(&list)).transpose()?,
                sent_folder.is_some(),
                sent_folder.flatten()
            ],
        )?;
        if changed == 0 {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        Ok(())
    }

    /// Inserts or updates an alias, with its signature override, in one
    /// transaction. The unique index rejects a second alias with the same
    /// address as `conflict`.
    pub(crate) fn save_sender_identity(
        &mut self,
        row: &IdentityRow<'_>,
        is_new: bool,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        validate_sent_folder(&tx, row.account_id, row.sent_folder.flatten())?;
        let account_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM accounts WHERE id = ?1)",
            [row.account_id],
            |r| r.get(0),
        )?;
        if !account_exists {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let taken: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sender_identities
                           WHERE account_id = ?1 AND lower(address) = lower(?2) AND id <> ?3)",
            params![row.account_id, row.address, row.id],
            |r| r.get(0),
        )?;
        if taken {
            return Err(AppError::validation("address"));
        }
        if is_new {
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM sender_identities WHERE account_id = ?1",
                [row.account_id],
                |r| r.get(0),
            )?;
            if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_IDENTITIES_PER_ACCOUNT {
                return Err(AppError::validation("address"));
            }
            tx.execute(
                "INSERT INTO sender_identities
                    (id, account_id, address, sender_name, reply_to, hidden, created_at, updated_at, bcc, is_wildcard, sent_folder)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9, ?10)",
                params![
                    row.id,
                    row.account_id,
                    row.address,
                    row.sender_name,
                    row.reply_to,
                    row.hidden,
                    row.now,
                    encode(&row.bcc.unwrap_or_default())?,
                    row.address.starts_with("*@"),
                    row.sent_folder.flatten()
                ],
            )?;
        } else {
            if row.address.starts_with("*@") && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sender_identities WHERE id = ?1 AND account_id = ?2 AND is_default)",
                params![row.id, row.account_id],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(AppError::validation("address"));
            }
            let changed = tx.execute(
                "UPDATE sender_identities
                 SET address = ?3, sender_name = ?4, reply_to = ?5, hidden = ?6, updated_at = ?7,
                     bcc = COALESCE(?8, bcc), is_wildcard = ?9,
                     sent_folder = CASE WHEN ?10 THEN ?11 ELSE sent_folder END
                 WHERE id = ?1 AND account_id = ?2",
                params![
                    row.id,
                    row.account_id,
                    row.address,
                    row.sender_name,
                    row.reply_to,
                    row.hidden,
                    row.now,
                    row.bcc.map(|bcc| encode(&bcc)).transpose()?,
                    row.address.starts_with("*@"),
                    row.sent_folder.is_some(),
                    row.sent_folder.flatten()
                ],
            )?;
            if changed == 0 {
                return Err(AppError::new(ErrorCode::NotFound));
            }
        }
        match row.signature {
            IdentitySignature::FollowAccount => {
                tx.execute(
                    "DELETE FROM identity_signatures WHERE identity_id = ?1",
                    [row.id],
                )?;
            }
            IdentitySignature::None => {
                tx.execute(
                    "INSERT INTO identity_signatures (identity_id, mode, signature_id)
                     VALUES (?1, 'none', NULL)
                     ON CONFLICT(identity_id) DO UPDATE SET mode = 'none', signature_id = NULL",
                    [row.id],
                )?;
            }
            IdentitySignature::Specific { signature_id } => {
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM signatures WHERE id = ?1)",
                    [signature_id],
                    |r| r.get(0),
                )?;
                if !exists {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                tx.execute(
                    "INSERT INTO identity_signatures (identity_id, mode, signature_id)
                     VALUES (?1, 'specific', ?2)
                     ON CONFLICT(identity_id) DO UPDATE
                     SET mode = 'specific', signature_id = excluded.signature_id",
                    params![row.id, signature_id],
                )?;
            }
        }
        if let Some(reply_sig) = row.reply_signature {
            match reply_sig {
                IdentityReplySignature::Auto => {
                    tx.execute(
                        "DELETE FROM identity_reply_signatures WHERE identity_id = ?1",
                        [row.id],
                    )?;
                }
                IdentityReplySignature::FollowAccount => {
                    tx.execute(
                        "INSERT INTO identity_reply_signatures (identity_id, mode, signature_id)
                         VALUES (?1, 'followAccount', NULL)
                         ON CONFLICT(identity_id) DO UPDATE SET mode = 'followAccount', signature_id = NULL",
                        [row.id],
                    )?;
                }
                IdentityReplySignature::SameAsNew => {
                    tx.execute(
                        "INSERT INTO identity_reply_signatures (identity_id, mode, signature_id)
                         VALUES (?1, 'sameAsNew', NULL)
                         ON CONFLICT(identity_id) DO UPDATE SET mode = 'sameAsNew', signature_id = NULL",
                        [row.id],
                    )?;
                }
                IdentityReplySignature::None => {
                    tx.execute(
                        "INSERT INTO identity_reply_signatures (identity_id, mode, signature_id)
                         VALUES (?1, 'none', NULL)
                         ON CONFLICT(identity_id) DO UPDATE SET mode = 'none', signature_id = NULL",
                        [row.id],
                    )?;
                }
                IdentityReplySignature::Specific { signature_id } => {
                    let exists: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM signatures WHERE id = ?1)",
                        [signature_id],
                        |r| r.get(0),
                    )?;
                    if !exists {
                        return Err(AppError::new(ErrorCode::NotFound));
                    }
                    tx.execute(
                        "INSERT INTO identity_reply_signatures (identity_id, mode, signature_id)
                         VALUES (?1, 'specific', ?2)
                         ON CONFLICT(identity_id) DO UPDATE
                         SET mode = 'specific', signature_id = excluded.signature_id",
                        params![row.id, signature_id],
                    )?;
                }
            }
        }
        if let Some(list) = row.template {
            tx.execute(
                "DELETE FROM identity_templates WHERE identity_id = ?1",
                [row.id],
            )?;
            for item in list {
                match &item.selection {
                    AccountTemplateMode::FollowDefault => {}
                    AccountTemplateMode::None => {
                        tx.execute(
                            "INSERT INTO identity_templates (identity_id, kind, mode, template_id)
                             VALUES (?1, ?2, 'none', NULL)
                             ON CONFLICT(identity_id, kind) DO UPDATE
                             SET mode = 'none', template_id = NULL",
                            params![row.id, item.kind.as_str()],
                        )?;
                    }
                    AccountTemplateMode::Specific { template_id } => {
                        let exists: bool = tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM templates WHERE id = ?1)",
                            [template_id],
                            |r| r.get(0),
                        )?;
                        if !exists {
                            return Err(AppError::new(ErrorCode::NotFound));
                        }
                        tx.execute(
                            "INSERT INTO identity_templates (identity_id, kind, mode, template_id)
                             VALUES (?1, ?2, 'specific', ?3)
                             ON CONFLICT(identity_id, kind) DO UPDATE
                             SET mode = 'specific', template_id = excluded.template_id",
                            params![row.id, item.kind.as_str(), template_id],
                        )?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn delete_sender_identity(&mut self, id: &str) -> Result<(), AppError> {
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            Self::retire_alias_smtp(&tx, id)?;
            let removed = tx.execute("DELETE FROM sender_identities WHERE id = ?1", [id])?;
            if removed == 0 {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Marks `identity_id` as the account's default (`None`: the primary).
    pub(crate) fn set_default_sender_identity(
        &mut self,
        account_id: &str,
        identity_id: Option<&str>,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        let account_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM accounts WHERE id = ?1)",
            [account_id],
            |r| r.get(0),
        )?;
        if !account_exists {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        tx.execute(
            "UPDATE sender_identities SET is_default = 0 WHERE account_id = ?1 AND is_default = 1",
            [account_id],
        )?;
        if let Some(identity_id) = identity_id {
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sender_identities WHERE id = ?1 AND account_id = ?2 AND is_wildcard)",
                params![identity_id, account_id],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(AppError::validation("identityId"));
            }
            let changed = tx.execute(
                "UPDATE sender_identities SET is_default = 1 WHERE id = ?1 AND account_id = ?2",
                params![identity_id, account_id],
            )?;
            if changed == 0 {
                return Err(AppError::new(ErrorCode::NotFound));
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn wildcard_followup(
        &self,
        message: &crate::EmailSummary,
    ) -> Result<bool, AppError> {
        if message.local_only {
            return Ok(true);
        }
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM folders WHERE account_id = ?1 AND id = ?2 AND role = 'sent')
                 OR EXISTS(SELECT 1 FROM outbox WHERE account_id = ?1 AND state = 'accepted'
                           AND lower(json_extract(envelope, '$.from')) = lower(?3))",
            params![message.account_id, message.folder_id, message.from.address],
            |row| row.get(0),
        )?)
    }

    /// A wildcard domain may be shared. Only include concrete addresses
    /// that an accepted snapshot shows the account has sent from.
    pub(crate) fn own_addresses(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<String>, AppError> {
        own_addresses_on(&self.db, account_ids)
    }
}

pub(super) fn own_addresses_on(
    db: &rusqlite::Connection,
    account_ids: Option<&[String]>,
) -> Result<Vec<String>, AppError> {
    let filter = account_ids.map(|ids| encode(&ids)).transpose()?;
    let mut statement = db.prepare(
        "SELECT lower(email_address) FROM accounts
         WHERE ?1 IS NULL OR id IN (SELECT value FROM json_each(?1))
         UNION
         SELECT lower(address) FROM sender_identities
         WHERE is_wildcard = 0
           AND (?1 IS NULL OR account_id IN (SELECT value FROM json_each(?1)))
         UNION
         SELECT lower(json_extract(envelope, '$.from')) FROM outbox
         WHERE state = 'accepted' AND json_extract(envelope, '$.fromWildcard') = 1
           AND (?1 IS NULL OR account_id IN (SELECT value FROM json_each(?1)))",
    )?;
    let rows = statement
        .query_map([&filter], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}
