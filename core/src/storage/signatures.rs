//! Persistence for global email signatures, their inline images, and per-account defaults.
use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{Storage, bodies::StoredBlob};
use crate::{
    AppError, ErrorCode,
    drafts::signatures::{
        AccountReplySignatureDefault, AccountReplySignatureMode, AccountSignatureDefault,
        AccountSignatureMode, GlobalReplySignatureMode, MAX_SIGNATURES, Signature,
        SignatureEditorMode, SignatureImage, SignaturesState,
    },
    drafts::types::DraftKind,
};

pub(crate) struct SignatureImageRow {
    pub summary: SignatureImage,
    pub blob: StoredBlob,
}

pub(crate) struct NewSignatureImage<'a> {
    pub id: &'a str,
    pub file_name: &'a str,
    pub media_type: &'a str,
    pub blob: &'a StoredBlob,
    pub content_id: &'a str,
}

pub(crate) struct SaveSignatureRow<'a> {
    pub id: &'a str,
    pub is_new: bool,
    pub name: &'a str,
    pub body_html: &'a str,
    pub body_text: &'a str,
    pub editor_mode: SignatureEditorMode,
    pub images: &'a [NewSignatureImage<'a>],
    pub now: &'a str,
}

fn parse_editor_mode(value: &str) -> rusqlite::Result<SignatureEditorMode> {
    match value {
        "visual" => Ok(SignatureEditorMode::Visual),
        "source" => Ok(SignatureEditorMode::Source),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

fn parse_image(row: &Row<'_>) -> rusqlite::Result<SignatureImageRow> {
    let size = u64::try_from(row.get::<_, i64>(3)?).map_err(|_| rusqlite::Error::InvalidQuery)?;
    Ok(SignatureImageRow {
        summary: SignatureImage {
            id: row.get(0)?,
            file_name: row.get(1)?,
            media_type: row.get(2)?,
            size,
            content_id: row.get(5)?,
        },
        blob: StoredBlob {
            sha256: row.get(4)?,
            size,
        },
    })
}

fn images_for(db: &Connection, signature_id: &str) -> Result<Vec<SignatureImageRow>, AppError> {
    let mut statement = db.prepare(
        "SELECT id, file_name, media_type, size, blob_hash, content_id
         FROM signature_images WHERE signature_id = ?1 ORDER BY rowid",
    )?;
    let rows = statement
        .query_map([signature_id], parse_image)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
    Ok(rows)
}

fn all_images(db: &Connection) -> Result<HashMap<String, Vec<SignatureImage>>, AppError> {
    let mut statement = db.prepare(
        "SELECT signature_id, id, file_name, media_type, size, content_id
         FROM signature_images ORDER BY rowid",
    )?;
    let mut grouped: HashMap<String, Vec<SignatureImage>> = HashMap::new();
    let rows = statement.query_map([], |row| {
        let sig_id: String = row.get(0)?;
        let size =
            u64::try_from(row.get::<_, i64>(4)?).map_err(|_| rusqlite::Error::InvalidQuery)?;
        Ok((
            sig_id,
            SignatureImage {
                id: row.get(1)?,
                file_name: row.get(2)?,
                media_type: row.get(3)?,
                size,
                content_id: row.get(5)?,
            },
        ))
    })?;
    for row in rows {
        let (sig_id, image) = row.map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
        grouped.entry(sig_id).or_default().push(image);
    }
    Ok(grouped)
}

impl Storage {
    /// Ids of signatures written with the HTML source editor. Saving a draft
    /// uses this so a source signature keeps its layout even if its block's
    /// mode attribute went missing.
    pub(crate) fn source_signature_ids(&self) -> Result<HashSet<String>, AppError> {
        let mut statement = self
            .db
            .prepare("SELECT id FROM signatures WHERE editor_mode = 'source'")?;
        let ids = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        Ok(ids)
    }

    pub(crate) fn signatures_state(&self) -> Result<SignaturesState, AppError> {
        let mut images = all_images(&self.db)?;
        let mut statement = self.db.prepare(
            "SELECT id, name, body_html, body_text, is_default, created_at, updated_at, editor_mode
             FROM signatures ORDER BY sort_order ASC, created_at ASC, id ASC",
        )?;
        let signatures = statement
            .query_map([], |row| {
                let id: String = row.get(0)?;
                Ok(Signature {
                    name: row.get(1)?,
                    body_html: row.get(2)?,
                    body_text: row.get(3)?,
                    images: Vec::new(),
                    is_default: row.get::<_, i64>(4)? != 0,
                    created_at: row.get(5)?,
                    updated_at: row.get(6)?,
                    editor_mode: parse_editor_mode(&row.get::<_, String>(7)?)?,
                    id,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|mut sig| {
                sig.images = images.remove(&sig.id).unwrap_or_default();
                sig
            })
            .collect();

        let mut defaults_stmt = self.db.prepare(
            "SELECT account_id, mode, signature_id FROM account_signatures ORDER BY account_id",
        )?;
        let account_defaults = defaults_stmt
            .query_map([], |row| {
                let account_id: String = row.get(0)?;
                let mode: String = row.get(1)?;
                let sig_id: Option<String> = row.get(2)?;
                let selection = match (mode.as_str(), sig_id) {
                    ("none", None) => AccountSignatureMode::None,
                    ("specific", Some(signature_id)) => {
                        AccountSignatureMode::Specific { signature_id }
                    }
                    _ => return Err(rusqlite::Error::InvalidQuery),
                };
                Ok(AccountSignatureDefault {
                    account_id,
                    selection,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;

        let reply_default = match self
            .db
            .query_row(
                "SELECT mode, signature_id FROM signature_reply_default WHERE id = 1",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()?
        {
            None => GlobalReplySignatureMode::FollowNew,
            Some((mode, None)) if mode == "none" => GlobalReplySignatureMode::None,
            Some((mode, Some(signature_id))) if mode == "specific" => {
                GlobalReplySignatureMode::Specific { signature_id }
            }
            _ => return Err(AppError::new(ErrorCode::StorageIncompatible)),
        };

        let mut reply_defaults_stmt = self.db.prepare(
            "SELECT account_id, mode, signature_id FROM account_reply_signatures ORDER BY account_id",
        )?;
        let account_reply_defaults = reply_defaults_stmt
            .query_map([], |row| {
                let account_id: String = row.get(0)?;
                let mode: String = row.get(1)?;
                let sig_id: Option<String> = row.get(2)?;
                let selection = match (mode.as_str(), sig_id) {
                    ("followGlobal", None) => AccountReplySignatureMode::FollowGlobal,
                    ("sameAsNew", None) => AccountReplySignatureMode::SameAsNew,
                    ("none", None) => AccountReplySignatureMode::None,
                    ("specific", Some(signature_id)) => {
                        AccountReplySignatureMode::Specific { signature_id }
                    }
                    _ => return Err(rusqlite::Error::InvalidQuery),
                };
                Ok(AccountReplySignatureDefault {
                    account_id,
                    selection,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;

        Ok(SignaturesState {
            signatures,
            account_defaults,
            reply_default,
            account_reply_defaults,
        })
    }

    pub(crate) fn get_signature(
        &self,
        id: &str,
    ) -> Result<(Signature, Vec<SignatureImageRow>), AppError> {
        let mut sig = self
            .db
            .query_row(
                "SELECT id, name, body_html, body_text, is_default, created_at, updated_at, editor_mode
                 FROM signatures WHERE id = ?1",
                [id],
                |row| {
                    Ok(Signature {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        body_html: row.get(2)?,
                        body_text: row.get(3)?,
                        images: Vec::new(),
                        is_default: row.get::<_, i64>(4)? != 0,
                        created_at: row.get(5)?,
                        updated_at: row.get(6)?,
                        editor_mode: parse_editor_mode(&row.get::<_, String>(7)?)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let rows = images_for(&self.db, id)?;
        sig.images = rows.iter().map(|row| row.summary.clone()).collect();
        Ok((sig, rows))
    }

    /// Resolves the effective global new-mail default signature id.
    fn global_new_default_signature_id(&self) -> Result<Option<String>, AppError> {
        Ok(self
            .db
            .query_row(
                "SELECT id FROM signatures WHERE is_default = 1 LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Resolves the effective global reply/forward default signature id.
    fn global_reply_default_signature_id(&self) -> Result<Option<String>, AppError> {
        let entry: Option<(String, Option<String>)> = self
            .db
            .query_row(
                "SELECT mode, signature_id FROM signature_reply_default WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match entry {
            Some((mode, _)) if mode == "none" => Ok(None),
            Some((mode, Some(sig_id))) if mode == "specific" => Ok(Some(sig_id)),
            _ => self.global_new_default_signature_id(),
        }
    }

    /// Resolves the effective default signature id for `account_id` on new mail:
    /// - `none` override -> `None`
    /// - `specific` override -> `Some(signature_id)`
    /// - no override (follow default) -> the signature marked `is_default = 1`, if any.
    pub(crate) fn account_default_signature_id(
        &self,
        account_id: &str,
    ) -> Result<Option<String>, AppError> {
        let entry: Option<(String, Option<String>)> = self
            .db
            .query_row(
                "SELECT mode, signature_id FROM account_signatures WHERE account_id = ?1",
                [account_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match entry {
            Some((mode, _)) if mode == "none" => Ok(None),
            Some((mode, Some(sig_id))) if mode == "specific" => Ok(Some(sig_id)),
            _ => self.global_new_default_signature_id(),
        }
    }

    /// Resolves the effective default signature id for `account_id` and `kind`:
    /// `DraftKind::New` uses the new-mail slot; replies/forwards use the
    /// reply/forward slot (with `auto` following the account's own new-mail
    /// override when set, otherwise following the global reply/forward default).
    pub(crate) fn account_default_signature_id_for_kind(
        &self,
        account_id: &str,
        kind: DraftKind,
    ) -> Result<Option<String>, AppError> {
        if kind == DraftKind::New {
            return self.account_default_signature_id(account_id);
        }
        let reply_entry: Option<(String, Option<String>)> = self
            .db
            .query_row(
                "SELECT mode, signature_id FROM account_reply_signatures WHERE account_id = ?1",
                [account_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match reply_entry {
            Some((mode, _)) if mode == "none" => Ok(None),
            Some((mode, Some(sig_id))) if mode == "specific" => Ok(Some(sig_id)),
            Some((mode, _)) if mode == "followGlobal" => self.global_reply_default_signature_id(),
            Some((mode, _)) if mode == "sameAsNew" => self.account_default_signature_id(account_id),
            _ => {
                let has_account_new_override: bool = self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM account_signatures WHERE account_id = ?1)",
                    [account_id],
                    |row| row.get(0),
                )?;
                if has_account_new_override {
                    self.account_default_signature_id(account_id)
                } else {
                    self.global_reply_default_signature_id()
                }
            }
        }
    }

    pub(crate) fn save_signature(
        &mut self,
        row: &SaveSignatureRow<'_>,
    ) -> Result<Signature, AppError> {
        let tx = self.db.transaction()?;
        if row.is_new {
            let count: i64 = tx.query_row("SELECT COUNT(*) FROM signatures", [], |r| r.get(0))?;
            if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_SIGNATURES {
                return Err(AppError::validation("signatures.limit"));
            }
            let next_order: i64 = tx.query_row(
                "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM signatures",
                [],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO signatures
                    (id, name, body_html, body_text, editor_mode, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    row.id,
                    row.name,
                    row.body_html,
                    row.body_text,
                    row.editor_mode.as_str(),
                    next_order,
                    row.now,
                ],
            )?;
        } else {
            let updated = tx.execute(
                "UPDATE signatures
                 SET name = ?2, body_html = ?3, body_text = ?4, editor_mode = ?5, updated_at = ?6
                 WHERE id = ?1",
                params![
                    row.id,
                    row.name,
                    row.body_html,
                    row.body_text,
                    row.editor_mode.as_str(),
                    row.now,
                ],
            )?;
            if updated == 0 {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            let hashes: Vec<String> = {
                let mut stmt =
                    tx.prepare("SELECT blob_hash FROM signature_images WHERE signature_id = ?1")?;
                stmt.query_map([row.id], |r| r.get(0))?
                    .collect::<Result<_, _>>()?
            };
            super::bodies::retire_blob_hashes(
                &tx,
                hashes.iter().map(String::as_str),
                "update_signature",
                row.now,
            )?;
            tx.execute(
                "DELETE FROM signature_images WHERE signature_id = ?1",
                [row.id],
            )?;
        }
        for image in row.images {
            let size = i64::try_from(image.blob.size)
                .map_err(|_| AppError::new(ErrorCode::AttachmentTooLarge))?;
            tx.execute(
                "INSERT INTO signature_images
                    (signature_id, id, file_name, media_type, size, blob_hash, content_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    row.id,
                    image.id,
                    image.file_name,
                    image.media_type,
                    size,
                    image.blob.sha256,
                    image.content_id,
                    row.now,
                ],
            )?;
        }
        tx.commit()?;
        Ok(self.get_signature(row.id)?.0)
    }

    pub(crate) fn delete_signature(&mut self, id: &str) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        let hashes: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT blob_hash FROM signature_images WHERE signature_id = ?1")?;
            stmt.query_map([id], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        let deleted = tx.execute("DELETE FROM signatures WHERE id = ?1", [id])?;
        if deleted == 0 {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let retired_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        super::bodies::retire_blob_hashes(
            &tx,
            hashes.iter().map(String::as_str),
            "delete_signature",
            &retired_at,
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn set_global_default_signature(
        &mut self,
        signature_id: Option<&str>,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        if let Some(sig_id) = signature_id {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM signatures WHERE id = ?1)",
                [sig_id],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(AppError::new(ErrorCode::NotFound));
            }
        }
        tx.execute(
            "UPDATE signatures SET is_default = 0 WHERE is_default = 1",
            [],
        )?;
        if let Some(sig_id) = signature_id {
            tx.execute(
                "UPDATE signatures SET is_default = 1 WHERE id = ?1",
                [sig_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn set_global_reply_default_signature(
        &mut self,
        selection: &GlobalReplySignatureMode,
    ) -> Result<(), AppError> {
        match selection {
            GlobalReplySignatureMode::FollowNew => {
                self.db
                    .execute("DELETE FROM signature_reply_default WHERE id = 1", [])?;
            }
            GlobalReplySignatureMode::None => {
                self.db.execute(
                    "INSERT INTO signature_reply_default (id, mode, signature_id)
                     VALUES (1, 'none', NULL)
                     ON CONFLICT(id) DO UPDATE SET mode = 'none', signature_id = NULL",
                    [],
                )?;
            }
            GlobalReplySignatureMode::Specific { signature_id } => {
                let exists: bool = self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM signatures WHERE id = ?1)",
                    [signature_id],
                    |r| r.get(0),
                )?;
                if !exists {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                self.db.execute(
                    "INSERT INTO signature_reply_default (id, mode, signature_id)
                     VALUES (1, 'specific', ?1)
                     ON CONFLICT(id) DO UPDATE SET mode = 'specific', signature_id = excluded.signature_id",
                    [signature_id],
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn set_account_signature_defaults(
        &mut self,
        account_id: &str,
        selection: Option<&AccountSignatureMode>,
        reply_selection: Option<&AccountReplySignatureMode>,
    ) -> Result<(), AppError> {
        if !self.account_exists(account_id)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let tx = self.db.transaction()?;
        if let Some(selection) = selection {
            match selection {
                AccountSignatureMode::FollowDefault => {
                    tx.execute(
                        "DELETE FROM account_signatures WHERE account_id = ?1",
                        [account_id],
                    )?;
                }
                AccountSignatureMode::None => {
                    tx.execute(
                        "INSERT INTO account_signatures (account_id, mode, signature_id)
                         VALUES (?1, 'none', NULL)
                         ON CONFLICT(account_id) DO UPDATE SET mode = 'none', signature_id = NULL",
                        [account_id],
                    )?;
                }
                AccountSignatureMode::Specific { signature_id } => {
                    let exists: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM signatures WHERE id = ?1)",
                        [signature_id],
                        |r| r.get(0),
                    )?;
                    if !exists {
                        return Err(AppError::new(ErrorCode::NotFound));
                    }
                    tx.execute(
                        "INSERT INTO account_signatures (account_id, mode, signature_id)
                         VALUES (?1, 'specific', ?2)
                         ON CONFLICT(account_id) DO UPDATE SET mode = 'specific', signature_id = excluded.signature_id",
                        params![account_id, signature_id],
                    )?;
                }
            }
        }
        if let Some(reply_selection) = reply_selection {
            match reply_selection {
                AccountReplySignatureMode::Auto => {
                    tx.execute(
                        "DELETE FROM account_reply_signatures WHERE account_id = ?1",
                        [account_id],
                    )?;
                }
                AccountReplySignatureMode::FollowGlobal => {
                    tx.execute(
                        "INSERT INTO account_reply_signatures (account_id, mode, signature_id)
                         VALUES (?1, 'followGlobal', NULL)
                         ON CONFLICT(account_id) DO UPDATE SET mode = 'followGlobal', signature_id = NULL",
                        [account_id],
                    )?;
                }
                AccountReplySignatureMode::SameAsNew => {
                    tx.execute(
                        "INSERT INTO account_reply_signatures (account_id, mode, signature_id)
                         VALUES (?1, 'sameAsNew', NULL)
                         ON CONFLICT(account_id) DO UPDATE SET mode = 'sameAsNew', signature_id = NULL",
                        [account_id],
                    )?;
                }
                AccountReplySignatureMode::None => {
                    tx.execute(
                        "INSERT INTO account_reply_signatures (account_id, mode, signature_id)
                         VALUES (?1, 'none', NULL)
                         ON CONFLICT(account_id) DO UPDATE SET mode = 'none', signature_id = NULL",
                        [account_id],
                    )?;
                }
                AccountReplySignatureMode::Specific { signature_id } => {
                    let exists: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM signatures WHERE id = ?1)",
                        [signature_id],
                        |r| r.get(0),
                    )?;
                    if !exists {
                        return Err(AppError::new(ErrorCode::NotFound));
                    }
                    tx.execute(
                        "INSERT INTO account_reply_signatures (account_id, mode, signature_id)
                         VALUES (?1, 'specific', ?2)
                         ON CONFLICT(account_id) DO UPDATE SET mode = 'specific', signature_id = excluded.signature_id",
                        params![account_id, signature_id],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
}
