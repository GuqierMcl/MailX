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

    /// The decoded content of one listed attachment. Normally it comes from the
    /// local raw copy without touching the network; the deferred attachment of
    /// an oversize partial body has no local bytes and fetches only its MIME
    /// section on demand. The body must still be the one that was read when the
    /// bytes are returned, so an attachment of a message that was deleted or
    /// re-synced meanwhile is never handed out.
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
    /// Streams one listed attachment to `sink` in chunks.
    ///
    /// A normal attachment is decoded from the local copy and handed over as
    /// one chunk. The deferred attachment of an oversize partial body is
    /// streamed straight from its IMAP section fetch, so the payload is never
    /// held in memory; parts that need the MIME parser (a text part's charset
    /// conversion) keep the buffered path and arrive as one chunk.
    pub async fn attachment_content_streaming(
        &self,
        email_id: String,
        attachment_id: String,
        mut sink: impl FnMut(&[u8]) -> Result<(), AppError> + Send,
    ) -> Result<AttachmentInfo, AppError> {
        let index = part_index(&email_id, &attachment_id)?;
        let (identity, partial, blob, part) = {
            let service = self.read_accounts()?;
            let identity = service.body_identity(&email_id)?;
            let partial = service.body_is_partial(&identity)?;
            let (blob, part) = service
                .body_attachment(&identity, index)?
                .ok_or_else(missing)?;
            (identity, partial, blob, part)
        };
        if partial && !part.is_inline {
            let cannot_upgrade = identity
                .size
                .is_none_or(|size| size > render::MAX_MESSAGE_BYTES as u64);
            if cannot_upgrade {
                let deferred = {
                    let service = self.read_accounts()?;
                    let blobs = service.body_blobs();
                    let raw = blobs.read(&blob).map_err(|_| missing())?;
                    render::deferred_attachment(&raw, index)
                };
                if let Some(deferred) = deferred
                    && let Some(mut decoder) =
                        render::DeferredSectionDecoder::for_deferred(&deferred)
                {
                    let streamed = {
                        let mut feed = |chunk: &[u8]| decoder.push(chunk, &mut sink);
                        self.bodies
                            .stream_deferred_attachment(email_id.clone(), index, &mut feed)
                            .await?
                    };
                    if streamed {
                        decoder.finish(&mut sink)?;
                        let unchanged = self
                            .read_accounts()?
                            .body_stamp(&identity)?
                            .is_some_and(|(current, _)| current == blob);
                        if !unchanged {
                            return Err(missing());
                        }
                        return Ok(info(&part));
                    }
                }
            }
        }
        let file = self.attachment_content(email_id, attachment_id).await?;
        sink(&file.bytes)?;
        Ok(file.info)
    }

    pub(crate) fn attachment_content_blocking(
        &self,
        email_id: &str,
        attachment_id: &str,
    ) -> Result<AttachmentFile, AppError> {
        let index = part_index(email_id, attachment_id)?;
        let (identity, partial, blob, part) = {
            let service = self.read_accounts()?;
            let identity = service.body_identity(email_id)?;
            let partial = service.body_is_partial(&identity)?;
            let (blob, part) = service
                .body_attachment(&identity, index)?
                .ok_or_else(missing)?;
            (identity, partial, blob, part)
        };
        if partial && !part.is_inline {
            // A deferred attachment lives only on the server. When the message
            // is above the whole-message bound the body can never be upgraded,
            // so read just that MIME section instead; otherwise the existing
            // whole-body upgrade keeps the cache complete.
            let cannot_upgrade = identity
                .size
                .is_none_or(|size| size > render::MAX_MESSAGE_BYTES as u64);
            if cannot_upgrade
                && let Some(bytes) = self.deferred_attachment_blocking(email_id, index)?
            {
                let unchanged = self
                    .read_accounts()?
                    .body_stamp(&identity)?
                    .is_some_and(|(current, _)| current == blob);
                if !unchanged {
                    return Err(missing());
                }
                return Ok(AttachmentFile {
                    info: info(&part),
                    bytes,
                });
            }
            self.ensure_full_body_blocking(email_id)?;
        }
        let (raw, blobs, part) = {
            let service = self.read_accounts()?;
            let (raw, part) = service
                .body_attachment(&identity, index)?
                .ok_or_else(missing)?;
            (raw, service.body_blobs(), part)
        };
        let message = self.read_attachment_snapshot(&identity, &raw, &blobs)?;
        let content = render::attachment_content(&message, index).map_err(|_| missing())?;
        Ok(AttachmentFile {
            info: info(&part),
            bytes: content.bytes,
        })
    }

    /// Reads one deferred attachment of a partial body from the server.
    /// `Ok(None)` means this body has no deferred stub to fetch on demand.
    pub(crate) fn deferred_attachment_blocking(
        &self,
        email_id: &str,
        part_index: usize,
    ) -> Result<Option<Vec<u8>>, AppError> {
        self.bodies
            .fetch_deferred_attachment_blocking(
                email_id.to_owned(),
                part_index,
                std::time::Duration::from_secs(600),
            )
            .map_err(|error| match error {
                crate::sync::bodies::BlockingFetchError::App(error) => error,
                crate::sync::bodies::BlockingFetchError::Timeout => {
                    AppError::new(ErrorCode::BodyFetchFailed)
                }
                crate::sync::bodies::BlockingFetchError::Unavailable => {
                    AppError::new(ErrorCode::Internal)
                }
            })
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
