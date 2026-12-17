//! Saving attachments. The core hands a host the decoded bytes and a safe file
//! name from the message's local raw copy; where those bytes go (a save dialog
//! on the desktop, an HTTP download on a server) is the host's business.
use super::MailxCore;
use crate::{AppError, ErrorCode, mail::filename::safe_file_name, mail::render};
use std::collections::HashSet;

/// Everything about an attachment a host needs before it asks for the bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentInfo {
    /// A single path component, already safe on every supported platform.
    pub file_name: String,
    /// The sender's claim. Hosts must not let it decide how a file is opened or
    /// rendered: a server sends `application/octet-stream` with `attachment`
    /// disposition and `nosniff` whatever this says.
    pub mime_type: String,
    pub size: u64,
}

pub struct AttachmentFile {
    pub info: AttachmentInfo,
    pub bytes: Vec<u8>,
}

fn missing() -> AppError {
    AppError::new(ErrorCode::NotFound)
}

/// Attachment ids are `<email id>:<part index>`, as the email detail lists them.
/// `None` when the id belongs to another message or carries no part number.
pub fn attachment_part_index(email_id: &str, attachment_id: &str) -> Option<u32> {
    attachment_id
        .strip_prefix(email_id)
        .and_then(|rest| rest.strip_prefix(':'))
        .filter(|index| !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|index| index.parse().ok())
}

fn part_index(email_id: &str, attachment_id: &str) -> Result<usize, AppError> {
    attachment_part_index(email_id, attachment_id)
        .map(|index| index as usize)
        .ok_or_else(missing)
}

fn info(part: &render::RenderedPart) -> AttachmentInfo {
    AttachmentInfo {
        file_name: safe_file_name(part.filename.as_deref(), &part.mime_type),
        mime_type: part.mime_type.clone(),
        size: part.size,
    }
}

impl MailxCore {
    /// Metadata of a listed attachment of a downloaded message. Fails with
    /// `NotFound` for a message that is gone, whose body is not available, or an
    /// id that is not one of its listed attachments.
    pub async fn attachment_info(
        &self,
        email_id: String,
        attachment_id: String,
    ) -> Result<AttachmentInfo, AppError> {
        let index = part_index(&email_id, &attachment_id)?;
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let service = core.read_accounts()?;
            let identity = service.body_identity(&email_id)?;
            let (_, part) = service
                .body_attachment(&identity, index)?
                .ok_or_else(missing)?;
            Ok(info(&part))
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// The decoded content, read from the local raw copy: no network. The body
    /// must still be the one that was read when the bytes are returned, so an
    /// attachment of a message that was deleted or re-synced meanwhile is never
    /// handed out. A deferred attachment upgrades the partial body first.
    pub async fn attachment_content(
        &self,
        email_id: String,
        attachment_id: String,
    ) -> Result<AttachmentFile, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            core.attachment_content_blocking(&email_id, &attachment_id)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// The decoded content only when it is already in the local raw copy. A
    /// deferred attachment returns `None` instead of triggering a full body
    /// download, so automatic attachment download never pulls larger deferred
    /// parts into the local cache.
    pub async fn attachment_content_if_local(
        &self,
        email_id: String,
        attachment_id: String,
    ) -> Result<Option<AttachmentFile>, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            core.attachment_content_inner(&email_id, &attachment_id, false)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// A validated passive image preview of an image attachment from the local
    /// raw copy. Browser-native formats keep their format; non-native rasters
    /// and valid SVGs are converted to bounded PNG. Rejects HTML, scripts, and
    /// broken payloads.
    pub async fn attachment_image_preview(
        &self,
        email_id: String,
        attachment_id: String,
    ) -> Result<render::InlineImage, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let file = core.attachment_content_blocking(&email_id, &attachment_id)?;
            render::validate_image(&file.bytes, &file.info.mime_type).map_err(|_| missing())
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// Build the selected entries from one checked, size-limited local MIME snapshot.
    pub async fn attachment_archive(
        &self,
        email_id: String,
        ids: Vec<String>,
    ) -> Result<Vec<u8>, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let selected = ids
                .iter()
                .map(|id| part_index(&email_id, id))
                .collect::<Result<HashSet<_>, _>>()?;
            if selected.is_empty() || selected.len() != ids.len() {
                return Err(AppError::validation("attachmentIds"));
            }
            let (identity, partial_has_selected_regular_attachment) = {
                let accounts = core.read_accounts()?;
                let identity = accounts.body_identity(&email_id)?;
                let partial = accounts.body_is_partial(&identity)?;
                let mut requires_full = false;
                if partial {
                    for index in &selected {
                        if let Some((_, part)) = accounts.body_attachment(&identity, *index)?
                            && !part.is_inline
                        {
                            requires_full = true;
                            break;
                        }
                    }
                }
                (identity, requires_full)
            };
            if partial_has_selected_regular_attachment {
                core.ensure_full_body_blocking(&email_id)?;
            }
            let (raw, blobs) = {
                let accounts = core.read_accounts()?;
                let raw = accounts.body_stamp(&identity)?.ok_or_else(missing)?.0;
                (raw, accounts.body_blobs())
            };
            let message = core.read_attachment_snapshot(&identity, &raw, &blobs)?;
            render::attachment_archive(&message, selected)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// Synchronous equivalent for the shared blocking tool layer.
    pub(crate) fn attachment_content_blocking(
        &self,
        email_id: &str,
        attachment_id: &str,
    ) -> Result<AttachmentFile, AppError> {
        self.attachment_content_inner(email_id, attachment_id, true)?
            .ok_or_else(missing)
    }

    fn attachment_content_inner(
        &self,
        email_id: &str,
        attachment_id: &str,
        upgrade_deferred: bool,
    ) -> Result<Option<AttachmentFile>, AppError> {
        let index = part_index(email_id, attachment_id)?;
        let (identity, partial) = {
            let service = self.read_accounts()?;
            let identity = service.body_identity(email_id)?;
            let partial = service.body_is_partial(&identity)?;
            (identity, partial)
        };
        let (raw, blobs, mut part) = {
            let service = self.read_accounts()?;
            let (raw, part) = service
                .body_attachment(&identity, index)?
                .ok_or_else(missing)?;
            (raw, service.body_blobs(), part)
        };
        let mut message = self.read_attachment_snapshot(&identity, &raw, &blobs)?;
        if partial
            && !part.is_inline
            && render::attachment_is_deferred(&message, index).unwrap_or(true)
        {
            if !upgrade_deferred {
                return Ok(None);
            }
            self.ensure_full_body_blocking(email_id)?;
            let (raw, blobs, refreshed) = {
                let service = self.read_accounts()?;
                let (raw, part) = service
                    .body_attachment(&identity, index)?
                    .ok_or_else(missing)?;
                (raw, service.body_blobs(), part)
            };
            part = refreshed;
            message = self.read_attachment_snapshot(&identity, &raw, &blobs)?;
        }
        let content = render::attachment_content(&message, index).map_err(|_| missing())?;
        Ok(Some(AttachmentFile {
            info: info(&part),
            bytes: content.bytes,
        }))
    }

    fn read_attachment_snapshot(
        &self,
        identity: &crate::storage::bodies::BodyIdentity,
        raw: &crate::storage::bodies::StoredBlob,
        blobs: &crate::storage::bodies::BlobStore,
    ) -> Result<Vec<u8>, AppError> {
        let message = blobs.read(raw).map_err(|_| missing())?;
        let unchanged = self
            .read_accounts()?
            .body_stamp(identity)?
            .is_some_and(|(current, _)| &current == raw);
        if !unchanged {
            return Err(missing());
        }
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

    #[tokio::test]
    async fn attachment_image_preview_validates_raster_and_rejects_disguised_files() {
        let dir = TempDir::new().unwrap();
        let raw = format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=mix\r\n\r\n\
             --mix\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nhello\r\n\
             --mix\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=\"photo.png\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n\
             --mix\r\nContent-Type: image/png\r\nContent-Disposition: attachment; filename=\"fake.png\"\r\n\r\n\
             <svg onload=alert(1)></svg>\r\n\
             --mix--\r\n"
        );
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[raw.as_bytes()],
        )
        .unwrap();
        let detail = core.get_email(&ids[0]).unwrap();
        let photo = detail
            .attachments
            .iter()
            .find(|a| a.filename == "photo.png")
            .expect("photo attachment");
        let fake = detail
            .attachments
            .iter()
            .find(|a| a.filename == "fake.png")
            .expect("fake attachment");

        let preview = core
            .attachment_image_preview(ids[0].clone(), photo.id.clone())
            .await
            .expect("valid png previews");
        assert_eq!(preview.mime_type, "image/png");
        assert!(preview.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

        let err = core
            .attachment_image_preview(ids[0].clone(), fake.id.clone())
            .await
            .err()
            .expect("disguised svg rejected");
        assert_eq!(err.code, ErrorCode::NotFound);
    }
}
