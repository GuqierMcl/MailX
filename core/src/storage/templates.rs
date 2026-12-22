//! Persistence for email templates, their files, and per-kind defaults.
use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{Storage, bodies::StoredBlob, decode, encode};
use crate::{
    AppError, ErrorCode,
    drafts::{
        templates::{
            AccountTemplateDefault, AccountTemplateMode, MAX_TEMPLATES, Template,
            TemplateAttachment, TemplateDefault, TemplateImage, TemplatesState,
        },
        types::DraftKind,
    },
    mail::MailAddress,
};

pub(crate) struct TemplateImageRow {
    pub summary: TemplateImage,
    pub blob: StoredBlob,
}

pub(crate) struct TemplateAttachmentRow {
    pub summary: TemplateAttachment,
    pub blob: StoredBlob,
}

/// A regular attachment to store with a template.
pub(crate) struct NewTemplateAttachment<'a> {
    pub id: &'a str,
    pub file_name: &'a str,
    pub media_type: &'a str,
    pub blob: &'a StoredBlob,
}

pub(crate) struct NewTemplateImage<'a> {
    pub id: &'a str,
    pub file_name: &'a str,
    pub media_type: &'a str,
    pub blob: &'a StoredBlob,
    pub content_id: &'a str,
}

pub(crate) struct SaveTemplateRow<'a> {
    pub id: &'a str,
    pub is_new: bool,
    pub name: &'a str,
    pub subject: &'a str,
    pub to: &'a [MailAddress],
    pub cc: &'a [MailAddress],
    pub bcc: &'a [MailAddress],
    pub body_html: &'a str,
    pub body_text: &'a str,
    pub images: &'a [NewTemplateImage<'a>],
    pub attachments: &'a [NewTemplateAttachment<'a>],
    pub now: &'a str,
}

const TEMPLATE_COLUMNS: &str = "id, name, subject, to_addresses, cc_addresses, bcc_addresses, body_html, body_text, created_at, updated_at";

fn parse_template(row: &Row<'_>) -> rusqlite::Result<Result<Template, AppError>> {
    let id: String = row.get(0)?;
    let name: String = row.get(1)?;
    let subject: String = row.get(2)?;
    let to_raw: String = row.get(3)?;
    let cc_raw: String = row.get(4)?;
    let bcc_raw: String = row.get(5)?;
    let body_html: String = row.get(6)?;
    let body_text: String = row.get(7)?;
    let created_at: String = row.get(8)?;
    let updated_at: String = row.get(9)?;
    Ok((|| {
        Ok(Template {
            id,
            name,
            subject,
            to: decode(&to_raw)?,
            cc: decode(&cc_raw)?,
            bcc: decode(&bcc_raw)?,
            body_html,
            body_text,
            images: Vec::new(),
            attachments: Vec::new(),
            variables: Vec::new(),
            created_at,
            updated_at,
        })
    })())
}

fn size_of(value: i64) -> rusqlite::Result<u64> {
    u64::try_from(value).map_err(|_| rusqlite::Error::InvalidQuery)
}

fn images_for(db: &Connection, template_id: &str) -> Result<Vec<TemplateImageRow>, AppError> {
    let mut statement = db.prepare(
        "SELECT id, file_name, media_type, size, blob_hash, content_id
         FROM template_files WHERE template_id = ?1 AND inline = 1 ORDER BY rowid",
    )?;
    statement
        .query_map([template_id], |row| {
            let size = size_of(row.get(3)?)?;
            Ok(TemplateImageRow {
                summary: TemplateImage {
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
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))
}

fn attachments_for(
    db: &Connection,
    template_id: &str,
) -> Result<Vec<TemplateAttachmentRow>, AppError> {
    let mut statement = db.prepare(
        "SELECT id, file_name, media_type, size, blob_hash
         FROM template_files WHERE template_id = ?1 AND inline = 0 ORDER BY rowid",
    )?;
    statement
        .query_map([template_id], |row| {
            let size = size_of(row.get(3)?)?;
            Ok(TemplateAttachmentRow {
                summary: TemplateAttachment {
                    id: row.get(0)?,
                    file_name: row.get(1)?,
                    media_type: row.get(2)?,
                    size,
                },
                blob: StoredBlob {
                    sha256: row.get(4)?,
                    size,
                },
            })
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))
}

fn all_attachments(db: &Connection) -> Result<HashMap<String, Vec<TemplateAttachment>>, AppError> {
    let mut statement = db.prepare(
        "SELECT template_id, id, file_name, media_type, size
         FROM template_files WHERE inline = 0 ORDER BY rowid",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            TemplateAttachment {
                id: row.get(1)?,
                file_name: row.get(2)?,
                media_type: row.get(3)?,
                size: size_of(row.get(4)?)?,
            },
        ))
    })?;
    let mut grouped: HashMap<String, Vec<TemplateAttachment>> = HashMap::new();
    for row in rows {
        let (id, file) = row.map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
        grouped.entry(id).or_default().push(file);
    }
    Ok(grouped)
}

fn all_images(db: &Connection) -> Result<HashMap<String, Vec<TemplateImage>>, AppError> {
    let mut statement = db.prepare(
        "SELECT template_id, id, file_name, media_type, size, content_id
         FROM template_files WHERE inline = 1 ORDER BY rowid",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            TemplateImage {
                id: row.get(1)?,
                file_name: row.get(2)?,
                media_type: row.get(3)?,
                size: size_of(row.get(4)?)?,
                content_id: row.get(5)?,
            },
        ))
    })?;
    let mut grouped: HashMap<String, Vec<TemplateImage>> = HashMap::new();
    for row in rows {
        let (id, image) = row.map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
        grouped.entry(id).or_default().push(image);
    }
    Ok(grouped)
}

fn parse_kind(value: &str) -> rusqlite::Result<DraftKind> {
    DraftKind::parse(value).ok_or(rusqlite::Error::InvalidQuery)
}

fn template_exists(db: &Connection, id: &str) -> Result<bool, AppError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM templates WHERE id = ?1)",
        [id],
        |r| r.get(0),
    )?)
}

impl Storage {
    pub(crate) fn templates_state(&self) -> Result<TemplatesState, AppError> {
        let mut images = all_images(&self.db)?;
        let mut attachments = all_attachments(&self.db)?;
        let templates = self
            .db
            .prepare(&format!(
                "SELECT {TEMPLATE_COLUMNS} FROM templates
                 ORDER BY sort_order ASC, created_at ASC, id ASC"
            ))?
            .query_map([], parse_template)?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|template| {
                let mut template = template?;
                template.images = images.remove(&template.id).unwrap_or_default();
                template.attachments = attachments.remove(&template.id).unwrap_or_default();
                template.fill_variables();
                Ok(template)
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        let defaults = self
            .db
            .prepare("SELECT kind, template_id FROM template_defaults ORDER BY kind")?
            .query_map([], |row| {
                Ok(TemplateDefault {
                    kind: parse_kind(&row.get::<_, String>(0)?)?,
                    template_id: row.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
        let account_defaults = self
            .db
            .prepare(
                "SELECT account_id, kind, mode, template_id FROM account_templates
                 ORDER BY account_id, kind",
            )?
            .query_map([], |row| {
                let mode: String = row.get(2)?;
                let selection = match (mode.as_str(), row.get::<_, Option<String>>(3)?) {
                    ("none", None) => AccountTemplateMode::None,
                    ("specific", Some(template_id)) => {
                        AccountTemplateMode::Specific { template_id }
                    }
                    _ => return Err(rusqlite::Error::InvalidQuery),
                };
                Ok(AccountTemplateDefault {
                    account_id: row.get(0)?,
                    kind: parse_kind(&row.get::<_, String>(1)?)?,
                    selection,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
        Ok(TemplatesState {
            templates,
            defaults,
            account_defaults,
        })
    }

    pub(crate) fn get_template(
        &self,
        id: &str,
    ) -> Result<(Template, Vec<TemplateImageRow>, Vec<TemplateAttachmentRow>), AppError> {
        let mut template = self
            .db
            .query_row(
                &format!("SELECT {TEMPLATE_COLUMNS} FROM templates WHERE id = ?1"),
                [id],
                parse_template,
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))??;
        let rows = images_for(&self.db, id)?;
        let files = attachments_for(&self.db, id)?;
        template.images = rows.iter().map(|row| row.summary.clone()).collect();
        template.attachments = files.iter().map(|row| row.summary.clone()).collect();
        template.fill_variables();
        Ok((template, rows, files))
    }

    /// The template `account_id` uses for `kind`: its own override, else (for
    /// reply-all) whatever it uses for reply, else the global default.
    pub(crate) fn account_template_id(
        &self,
        account_id: &str,
        kind: DraftKind,
    ) -> Result<Option<String>, AppError> {
        let entry: Option<(String, Option<String>)> = self
            .db
            .query_row(
                "SELECT mode, template_id FROM account_templates
                 WHERE account_id = ?1 AND kind = ?2",
                params![account_id, kind.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match entry {
            Some((mode, _)) if mode == "none" => Ok(None),
            Some((mode, Some(id))) if mode == "specific" => Ok(Some(id)),
            _ if kind == DraftKind::ReplyAll => {
                self.account_template_id(account_id, DraftKind::Reply)
            }
            _ => Ok(self
                .db
                .query_row(
                    "SELECT template_id FROM template_defaults WHERE kind = ?1",
                    [kind.as_str()],
                    |row| row.get(0),
                )
                .optional()?),
        }
    }

    pub(crate) fn save_template(&mut self, row: &SaveTemplateRow<'_>) -> Result<(), AppError> {
        let to_json = encode(&row.to)?;
        let cc_json = encode(&row.cc)?;
        let bcc_json = encode(&row.bcc)?;
        let tx = self.db.transaction()?;
        if row.is_new {
            let count: i64 = tx.query_row("SELECT COUNT(*) FROM templates", [], |r| r.get(0))?;
            if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_TEMPLATES {
                return Err(AppError::validation("templates.limit"));
            }
            let next_order: i64 = tx.query_row(
                "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM templates",
                [],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO templates
                    (id, name, subject, to_addresses, cc_addresses, bcc_addresses, body_html, body_text, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                params![
                    row.id,
                    row.name,
                    row.subject,
                    to_json,
                    cc_json,
                    bcc_json,
                    row.body_html,
                    row.body_text,
                    next_order,
                    row.now
                ],
            )?;
        } else {
            let updated = tx.execute(
                "UPDATE templates SET name = ?2, subject = ?3, to_addresses = ?4, cc_addresses = ?5,
                    bcc_addresses = ?6, body_html = ?7, body_text = ?8, updated_at = ?9
                 WHERE id = ?1",
                params![
                    row.id,
                    row.name,
                    row.subject,
                    to_json,
                    cc_json,
                    bcc_json,
                    row.body_html,
                    row.body_text,
                    row.now
                ],
            )?;
            if updated == 0 {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            let hashes: Vec<String> = {
                let mut stmt =
                    tx.prepare("SELECT blob_hash FROM template_files WHERE template_id = ?1")?;
                stmt.query_map([row.id], |r| r.get(0))?
                    .collect::<Result<_, _>>()?
            };
            super::bodies::retire_blob_hashes(
                &tx,
                hashes.iter().map(String::as_str),
                "update_template",
                row.now,
            )?;
            tx.execute(
                "DELETE FROM template_files WHERE template_id = ?1",
                [row.id],
            )?;
        }
        for image in row.images {
            let size = i64::try_from(image.blob.size)
                .map_err(|_| AppError::new(ErrorCode::AttachmentTooLarge))?;
            tx.execute(
                "INSERT INTO template_files
                    (template_id, id, file_name, media_type, size, blob_hash, inline, content_id,
                     created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8)",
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
        for file in row.attachments {
            let size = i64::try_from(file.blob.size)
                .map_err(|_| AppError::new(ErrorCode::AttachmentTooLarge))?;
            tx.execute(
                "INSERT INTO template_files
                    (template_id, id, file_name, media_type, size, blob_hash, inline, content_id,
                     created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, NULL, ?7)",
                params![
                    row.id,
                    file.id,
                    file.file_name,
                    file.media_type,
                    size,
                    file.blob.sha256,
                    row.now,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn delete_template(&mut self, id: &str) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        let hashes: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT blob_hash FROM template_files WHERE template_id = ?1")?;
            stmt.query_map([id], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        if tx.execute("DELETE FROM templates WHERE id = ?1", [id])? == 0 {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let retired_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        super::bodies::retire_blob_hashes(
            &tx,
            hashes.iter().map(String::as_str),
            "delete_template",
            &retired_at,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Callers have checked that `kind` has a global default (not reply-all).
    pub(crate) fn set_default_template(
        &mut self,
        kind: DraftKind,
        template_id: Option<&str>,
    ) -> Result<(), AppError> {
        match template_id {
            Some(id) => {
                if !template_exists(&self.db, id)? {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                self.db.execute(
                    "INSERT INTO template_defaults (kind, template_id) VALUES (?1, ?2)
                     ON CONFLICT(kind) DO UPDATE SET template_id = excluded.template_id",
                    params![kind.as_str(), id],
                )?;
            }
            None => {
                self.db.execute(
                    "DELETE FROM template_defaults WHERE kind = ?1",
                    [kind.as_str()],
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn set_account_template(
        &mut self,
        account_id: &str,
        kind: DraftKind,
        selection: &AccountTemplateMode,
    ) -> Result<(), AppError> {
        if !self.account_exists(account_id)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        match selection {
            AccountTemplateMode::FollowDefault => {
                self.db.execute(
                    "DELETE FROM account_templates WHERE account_id = ?1 AND kind = ?2",
                    params![account_id, kind.as_str()],
                )?;
            }
            AccountTemplateMode::None => {
                self.db.execute(
                    "INSERT INTO account_templates (account_id, kind, mode, template_id)
                     VALUES (?1, ?2, 'none', NULL)
                     ON CONFLICT(account_id, kind) DO UPDATE SET mode = 'none', template_id = NULL",
                    params![account_id, kind.as_str()],
                )?;
            }
            AccountTemplateMode::Specific { template_id } => {
                if !template_exists(&self.db, template_id)? {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
                self.db.execute(
                    "INSERT INTO account_templates (account_id, kind, mode, template_id)
                     VALUES (?1, ?2, 'specific', ?3)
                     ON CONFLICT(account_id, kind)
                     DO UPDATE SET mode = 'specific', template_id = excluded.template_id",
                    params![account_id, kind.as_str(), template_id],
                )?;
            }
        }
        Ok(())
    }
}
