//! Isolated reader for historical content. Grants contain identifiers and a
//! key fingerprint only. Re-open and validate the MIME bytes on each use.
use super::{AttachmentFile, AttachmentInfo, MailxCore};
use crate::{
    AppError, BackupCopyRef, ErrorCode,
    mail::{
        filename::safe_file_name,
        render::{self, InlineImage, Rendered},
    },
    openpgp::OpenPgpExisting,
};
use serde::Serialize;

#[derive(Clone)]
pub struct BackupBodyBinding {
    copy: BackupCopyRef,
    fingerprint: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupAttachment {
    pub index: usize,
    pub file_name: String,
    pub mime_type: String,
    pub size: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupDetail {
    pub text: String,
    pub has_html: bool,
    pub truncated: bool,
    pub attachments: Vec<BackupAttachment>,
    pub encrypted: bool,
    pub decrypted: bool,
}

struct Opened {
    bytes: Vec<u8>,
    rendered: Option<Rendered>,
    fingerprint: Option<String>,
    encrypted: bool,
}
fn missing() -> AppError {
    AppError::new(ErrorCode::NotFound)
}

impl MailxCore {
    fn open_backup(&self, key: &BackupCopyRef, decrypt: bool) -> Result<Opened, AppError> {
        let header = self.backup_header(key)?;
        let raw = self.mail_backup_eml(key)?;
        let (bytes, fingerprint, inline) = if decrypt {
            if !header.encrypted {
                return Err(missing());
            }
            let (bytes, fingerprint, inline) =
                self.open_backup_envelope(&raw, header.from.address)?;
            (bytes, Some(fingerprint), inline)
        } else {
            (raw, None, false)
        };
        let rendered = if inline {
            None
        } else {
            Some(render::render_stored(&bytes, &key.copy_id, false).map_err(|_| missing())?)
        };
        self.check_backup_reader(key, fingerprint.as_deref())?;
        Ok(Opened {
            bytes,
            rendered,
            fingerprint,
            encrypted: header.encrypted,
        })
    }

    fn check_backup_reader(
        &self,
        key: &BackupCopyRef,
        fingerprint: Option<&str>,
    ) -> Result<(), AppError> {
        let reader = self.read_accounts()?;
        key.authorize(&reader.storage().db)?;
        if let Some(fingerprint) = fingerprint
            && reader
                .openpgp_existing(&[fingerprint.to_owned()])?
                .get(fingerprint)
                != Some(&OpenPgpExisting::Secret)
        {
            return Err(missing());
        }
        Ok(())
    }

    pub fn prepare_backup_body(
        &self,
        key: BackupCopyRef,
        decrypt: bool,
    ) -> Result<(BackupDetail, BackupBodyBinding), AppError> {
        let opened = self.open_backup(&key, decrypt)?;
        let (text, has_html, truncated, attachments) = match opened.rendered {
            Some(r) => {
                let attachments = r
                    .parts
                    .iter()
                    .filter(|p| !p.is_inline)
                    .map(|part| BackupAttachment {
                        index: part.part_index,
                        file_name: safe_file_name(part.filename.as_deref(), &part.mime_type),
                        mime_type: part.mime_type.clone(),
                        size: part.size,
                    })
                    .collect();
                (
                    r.plain_text.unwrap_or_default(),
                    r.sanitized_html.is_some(),
                    r.truncated,
                    attachments,
                )
            }
            None => (
                String::from_utf8_lossy(&opened.bytes).trim().to_owned(),
                false,
                false,
                vec![],
            ),
        };
        let detail = BackupDetail {
            text,
            has_html,
            truncated,
            attachments,
            encrypted: opened.encrypted,
            decrypted: decrypt,
        };
        Ok((
            detail,
            BackupBodyBinding {
                copy: key,
                fingerprint: opened.fingerprint,
            },
        ))
    }

    pub fn mail_backup_mbox_entry(&self, key: &BackupCopyRef) -> Result<Vec<u8>, AppError> {
        let header = self.backup_header(key)?;
        let received_at: String = self.read_accounts()?.storage().db.query_row(
            "SELECT received_at FROM mail_backup_copies WHERE id=?1 AND version=?2",
            rusqlite::params![key.copy_id, key.version],
            |r| r.get(0),
        )?;
        let bytes = self.mail_backup_eml(key)?;
        let mut out = Vec::with_capacity(bytes.len() + 80);
        super::local_files::append_mboxrd_entry(
            &mut out,
            &header.from.address,
            &received_at,
            &bytes,
        );
        Ok(out)
    }

    pub fn backup_attachment(
        &self,
        key: &BackupCopyRef,
        index: usize,
        decrypt: bool,
    ) -> Result<(AttachmentFile, BackupBodyBinding), AppError> {
        let opened = self.open_backup(key, decrypt)?;
        let rendered = opened.rendered.ok_or_else(missing)?;
        let part = rendered
            .parts
            .iter()
            .find(|p| !p.is_inline && p.part_index == index)
            .ok_or_else(missing)?;
        let bytes = render::attachment_content(&opened.bytes, index)
            .map_err(|_| missing())?
            .bytes;
        self.check_backup_reader(key, opened.fingerprint.as_deref())?;
        Ok((
            AttachmentFile {
                info: AttachmentInfo {
                    file_name: safe_file_name(part.filename.as_deref(), &part.mime_type),
                    mime_type: part.mime_type.clone(),
                    size: bytes.len() as u64,
                },
                bytes,
            },
            BackupBodyBinding {
                copy: key.clone(),
                fingerprint: opened.fingerprint,
            },
        ))
    }
}

impl BackupBodyBinding {
    pub fn check(&self, core: &MailxCore) -> Result<(), AppError> {
        core.check_backup_reader(&self.copy, self.fingerprint.as_deref())
    }
    pub fn copy_id(&self) -> &str {
        &self.copy.copy_id
    }
    async fn read<T: Send + 'static>(
        &self,
        core: &MailxCore,
        op: impl FnOnce(Rendered, &[u8]) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        let binding = self.clone();
        core.run_transfer_blocking(move |core| {
            let opened = core.open_backup(&binding.copy, binding.fingerprint.is_some())?;
            if binding.fingerprint != opened.fingerprint {
                return Err(missing());
            }
            let value = op(opened.rendered.ok_or_else(missing)?, &opened.bytes)?;
            core.check_backup_reader(&binding.copy, binding.fingerprint.as_deref())?;
            Ok(value)
        })
        .await
    }
    pub async fn document(&self, core: &MailxCore) -> Result<String, AppError> {
        self.read(core, |r, _| r.sanitized_html.ok_or_else(missing))
            .await
    }
    pub async fn links(&self, core: &MailxCore) -> Result<Vec<String>, AppError> {
        self.read(core, |r, _| Ok(r.links)).await
    }
    pub async fn part(&self, core: &MailxCore, cid: String) -> Result<InlineImage, AppError> {
        self.read(core, move |r, bytes| {
            let part = r
                .parts
                .iter()
                .find(|p| {
                    p.content_id
                        .as_ref()
                        .is_some_and(|c| c.eq_ignore_ascii_case(&cid))
                })
                .ok_or_else(missing)?;
            render::inline_image(bytes, part.part_index, &cid).map_err(|_| missing())
        })
        .await
    }
    pub async fn part_index(
        &self,
        core: &MailxCore,
        index: usize,
    ) -> Result<InlineImage, AppError> {
        self.read(core, move |r, bytes| {
            if !r.parts.iter().any(|p| p.part_index == index) {
                return Err(missing());
            }
            render::inline_image_at(bytes, index).map_err(|_| missing())
        })
        .await
    }
}
