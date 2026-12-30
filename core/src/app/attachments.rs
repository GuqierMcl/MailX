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

/// Asynchronous destination for streamed attachment bytes.
pub trait AttachmentSink: Send {
    fn on_chunk<'a>(
        &'a mut self,
        chunk: &'a [u8],
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AppError>> + Send + 'a>>;
}

impl AttachmentSink for Vec<u8> {
    fn on_chunk<'a>(
        &'a mut self,
        chunk: &'a [u8],
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AppError>> + Send + 'a>>
    {
        self.extend_from_slice(chunk);
        Box::pin(std::future::ready(Ok(())))
    }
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
    /// Ensures a cached body whose `sanitizer_version` is outdated (or whose
    /// local sanitizer rebuild is currently in flight) is rebuilt from the
    /// local MIME blob before reading `message_parts` or attachment bytes.
    async fn ensure_cached_body_fresh(&self, email_id: &str) -> Result<(), AppError> {
        let core = self.clone();
        let id = email_id.to_owned();
        let needs_refresh = tokio::task::spawn_blocking(move || -> Result<bool, AppError> {
            let stamp = {
                let service = core.read_accounts()?;
                let Ok(identity) = service.body_identity(&id) else {
                    return Ok(false);
                };
                service.body_stamp(&identity)?
            };
            Ok(match stamp {
                Some((_, version)) => version != render::SANITIZER_VERSION,
                None => core.bodies.has_cached_rebuild_in_flight(&id),
            })
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        if needs_refresh {
            let _ = self.bodies.refresh(email_id.to_owned()).await;
        }
        Ok(())
    }

    /// Metadata of a listed attachment of a downloaded message. Fails with
    /// `NotFound` for a message that is gone, whose body is not available, or an
    /// id that is not one of its listed attachments.
    pub async fn attachment_info(
        &self,
        email_id: String,
        attachment_id: String,
    ) -> Result<AttachmentInfo, AppError> {
        let index = part_index(&email_id, &attachment_id)?;
        self.ensure_cached_body_fresh(&email_id).await?;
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
        let _ = part_index(&email_id, &attachment_id)?;
        self.ensure_cached_body_fresh(&email_id).await?;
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
        let _ = part_index(&email_id, &attachment_id)?;
        self.ensure_cached_body_fresh(&email_id).await?;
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
        let selected = ids
            .iter()
            .map(|id| part_index(&email_id, id))
            .collect::<Result<HashSet<_>, _>>()?;
        if selected.is_empty() || selected.len() != ids.len() {
            return Err(AppError::validation("attachmentIds"));
        }
        self.ensure_cached_body_fresh(&email_id).await?;
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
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
        sink: &mut dyn AttachmentSink,
    ) -> Result<AttachmentInfo, AppError> {
        let index = part_index(&email_id, &attachment_id)?;
        self.ensure_cached_body_fresh(&email_id).await?;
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
                .is_some_and(|size| size > render::MAX_MESSAGE_BYTES as u64);
            if cannot_upgrade
                && self
                    .bodies
                    .stream_deferred_attachment(email_id.clone(), index, sink)
                    .await?
            {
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
        let file = self.attachment_content(email_id, attachment_id).await?;
        if !file.bytes.is_empty() {
            sink.on_chunk(&file.bytes).await?;
        }
        Ok(file.info)
    }

    /// Synchronous equivalent for the shared blocking tool layer.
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
            // is above the whole-message bound the body can never be upgraded:
            // read a deferred stub through its MIME section, reject an
            // unfetchable stub rather than returning 0 bytes, and read small
            // non-deferred attachments directly from the local partial blob.
            let cannot_upgrade = identity
                .size
                .is_some_and(|size| size > render::MAX_MESSAGE_BYTES as u64);
            if cannot_upgrade {
                let blobs = self.read_accounts()?.body_blobs();
                let raw = self.read_attachment_snapshot(&identity, &blob, &blobs)?;
                let has_section = render::deferred_attachment(&raw, index).is_some();
                let is_deferred_stub = render::is_deferred_attachment_stub(&raw, index);
                if has_section {
                    let bytes = self
                        .deferred_attachment_blocking(email_id, index)?
                        .ok_or_else(|| AppError::new(ErrorCode::BodyFetchFailed))?;
                    let unchanged = self
                        .read_accounts()?
                        .body_stamp(&identity)?
                        .is_some_and(|(current, _)| current == blob);
                    if !unchanged {
                        return Err(missing());
                    }
                    let mut file_info = info(&part);
                    file_info.size = bytes.len() as u64;
                    return Ok(AttachmentFile {
                        info: file_info,
                        bytes,
                    });
                }
                if is_deferred_stub {
                    return Err(AppError::new(ErrorCode::BodyFetchFailed));
                }
            } else {
                self.ensure_full_body_blocking(email_id)?;
            }
        }
        let (raw, blobs, part) = {
            let service = self.read_accounts()?;
            let (raw, part) = service
                .body_attachment(&identity, index)?
                .ok_or_else(missing)?;
            (raw, service.body_blobs(), part)
        };
        let message = self.read_attachment_snapshot(&identity, &raw, &blobs)?;
        let content =
            render::attachment_content_with_meta(&message, index).map_err(|_| missing())?;
        let file_info = AttachmentInfo {
            file_name: safe_file_name(
                content.file_name.as_deref().or(part.filename.as_deref()),
                &content.mime_type,
            ),
            mime_type: content.mime_type,
            size: content.bytes.len() as u64,
        };
        Ok(AttachmentFile {
            info: file_info,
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

    #[tokio::test]
    async fn attachment_content_streaming_decodes_deferred_binary_base64_once() {
        use base64::Engine as _;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        const BINARY_PAYLOAD: &[u8] = b"%PDF-1.7\n\x93\x8c\x8b\x9e\x00\xff binary content";
        const ATTACHMENT_OCTETS: u64 = 150 * 1024 * 1024;
        const HEADER: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <stream-bin@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n";

        let dir = TempDir::new().unwrap();
        let core = MailxCore::open(
            dir.path(),
            std::sync::Arc::new(crate::secrets::test_support::MemorySecrets::default()),
            tokio::runtime::Handle::current(),
            std::sync::Arc::new(|_: &crate::events::CoreEvent| {}),
        )
        .unwrap();
        let (connector, mut connections) = tokio::sync::mpsc::unbounded_channel();
        core.bodies.set_test_connector(connector);

        let oversize = u32::try_from(render::MAX_MESSAGE_BYTES + 1).unwrap();
        let email_id = {
            let mut accounts = core.accounts().unwrap();
            let account = crate::sync::bodies::tests::create_account(&mut accounts, "stream");
            let (_, ids) =
                crate::sync::bodies::tests::seed(&mut accounts, &account, &[Some(oversize)]);
            ids[0].clone()
        };

        let login = crate::imap::ImapLogin {
            host: "imap.example.test".into(),
            port: 993,
            tls: crate::accounts::types::TlsMode::Implicit,
            username: "stream".into(),
            credential: crate::imap::ProtocolCredential::Password(
                crate::secrets::SecretValue::new("synthetic-password".into()),
            ),
            trusted_certificate: None,
        };

        // 1. Fetch oversize message through BODYSTRUCTURE partial plan.
        let fetch_core = core.clone();
        let fetch_id = email_id.clone();
        let fetch_job = tokio::spawn(async move { fetch_core.bodies.fetch(fetch_id).await });
        let req = tokio::time::timeout(std::time::Duration::from_secs(3), connections.recv())
            .await
            .unwrap()
            .unwrap();
        let (client, server) = tokio::io::duplex(32 * 1024);
        let structure = format!(
            "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 14 1 NIL NIL NIL)(\"APPLICATION\" \"PDF\" (\"NAME\" \"big.pdf\") NIL NIL \"BASE64\" {ATTACHMENT_OCTETS} NIL (\"ATTACHMENT\" (\"FILENAME\" \"big.pdf\")) NIL)\"MIXED\" (\"BOUNDARY\" \"outer\") NIL NIL)"
        );
        let peer = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
            for (verb, reply) in [
                ("LOGIN", "{tag} OK\r\n"),
                ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
                (
                    "EXAMINE",
                    "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
                ),
            ] {
                let mut line = String::new();
                server.read_line(&mut line).await.unwrap();
                assert!(line.contains(verb), "expected {verb}, got {line}");
                let tag = line.split_ascii_whitespace().next().unwrap();
                server
                    .get_mut()
                    .write_all(reply.replace("{tag}", tag).as_bytes())
                    .await
                    .unwrap();
            }
            let mut line = String::new();
            server.read_line(&mut line).await.unwrap();
            assert!(line.contains("(UID BODYSTRUCTURE)"), "got {line}");
            let tag = line.split_ascii_whitespace().next().unwrap();
            server
                .get_mut()
                .write_all(
                    format!("* 1 FETCH (BODYSTRUCTURE {structure} UID 1)\r\n{tag} OK\r\n")
                        .as_bytes(),
                )
                .await
                .unwrap();
            line.clear();
            server.read_line(&mut line).await.unwrap();
            assert!(
                line.contains("(UID BODY.PEEK[HEADER] BODY.PEEK[1])"),
                "got {line}"
            );
            let tag = line.split_ascii_whitespace().next().unwrap();
            let mut reply =
                format!("* 1 FETCH (UID 1 BODY[HEADER] {{{}}}\r\n", HEADER.len()).into_bytes();
            reply.extend_from_slice(HEADER);
            reply.extend_from_slice(
                format!(" BODY[1] {{14}}\r\nsynthetic body)\r\n{tag} OK\r\n").as_bytes(),
            );
            server.get_mut().write_all(&reply).await.unwrap();
        });
        let session = crate::imap::test_body_session(Box::new(client), &login)
            .await
            .unwrap();
        assert!(req.send(Ok(session)).is_ok());
        let detail = tokio::time::timeout(std::time::Duration::from_secs(3), fetch_job)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        peer.await.unwrap();
        let attachment = detail
            .attachments
            .iter()
            .find(|a| a.filename == "big.pdf")
            .expect("deferred pdf attachment");

        // 2. Stream via MailxCore::attachment_content_streaming and confirm exact
        // binary bytes arrive without double Base64 decoding.
        let encoded = base64::engine::general_purpose::STANDARD.encode(BINARY_PAYLOAD);
        let stream_core = core.clone();
        let stream_email_id = email_id.clone();
        let stream_att_id = attachment.id.clone();
        let stream_job = tokio::spawn(async move {
            let mut out = Vec::new();
            let info = stream_core
                .attachment_content_streaming(stream_email_id, stream_att_id, &mut out)
                .await?;
            Ok::<_, AppError>((info, out))
        });
        let req = tokio::time::timeout(std::time::Duration::from_secs(3), connections.recv())
            .await
            .unwrap()
            .unwrap();
        let (client, server) = tokio::io::duplex(32 * 1024);
        let peer = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
            for (verb, reply) in [
                ("LOGIN", "{tag} OK\r\n"),
                ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
                (
                    "EXAMINE",
                    "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY]\r\n",
                ),
            ] {
                let mut line = String::new();
                server.read_line(&mut line).await.unwrap();
                assert!(line.contains(verb), "expected {verb}, got {line}");
                let tag = line.split_ascii_whitespace().next().unwrap();
                server
                    .get_mut()
                    .write_all(reply.replace("{tag}", tag).as_bytes())
                    .await
                    .unwrap();
            }
            let mut line = String::new();
            server.read_line(&mut line).await.unwrap();
            assert!(line.contains("(UID BODY.PEEK[2])"), "got {line}");
            let tag = line.split_ascii_whitespace().next().unwrap();
            let mut reply =
                format!("* 1 FETCH (UID 1 BODY[2] {{{}}}\r\n", encoded.len()).into_bytes();
            reply.extend_from_slice(encoded.as_bytes());
            reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
            server.get_mut().write_all(&reply).await.unwrap();
        });
        let session = crate::imap::test_body_session(Box::new(client), &login)
            .await
            .unwrap();
        assert!(req.send(Ok(session)).is_ok());
        let (info, out) = tokio::time::timeout(std::time::Duration::from_secs(3), stream_job)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        peer.await.unwrap();

        assert_eq!(info.file_name, "big.pdf");
        assert_eq!(out, BINARY_PAYLOAD);
    }

    #[tokio::test]
    async fn oversize_partial_body_reads_inline_small_attachment_locally_and_rejects_legacy_stub() {
        const PARTIAL: &[u8] = b"From: sender@example.test\r\n\
            Subject: mixed oversize partial\r\n\
            Message-ID: <mixed-partial@example.test>\r\n\
            MIME-Version: 1.0\r\n\
            Content-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n\
            --mix\r\n\
            Content-Type: text/plain; charset=\"utf-8\"\r\n\r\n\
            body\r\n\
            --mix\r\n\
            Content-Type: text/calendar; name=\"invite.ics\"\r\n\
            Content-Disposition: attachment; filename=\"invite.ics\"\r\n\r\n\
            BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n\
            --mix\r\n\
            Content-Type: application/pdf; name=\"legacy.pdf\"\r\n\
            Content-Disposition: attachment; filename=\"legacy.pdf\"\r\n\
            Content-Transfer-Encoding: base64\r\n\
            X-MailX-Deferred-Attachment: 150000000\r\n\r\n\r\n\
            --mix--\r\n";

        let dir = TempDir::new().unwrap();
        let core = MailxCore::open(
            dir.path(),
            std::sync::Arc::new(crate::secrets::test_support::MemorySecrets::default()),
            tokio::runtime::Handle::current(),
            std::sync::Arc::new(|_: &crate::events::CoreEvent| {}),
        )
        .unwrap();
        let (connector, mut connections) = tokio::sync::mpsc::unbounded_channel();
        core.bodies.set_test_connector(connector);

        let oversize = u32::try_from(render::MAX_MESSAGE_BYTES + 1).unwrap();
        let email_id = {
            let mut accounts = core.accounts().unwrap();
            let account = crate::sync::bodies::tests::create_account(&mut accounts, "mixed");
            let (_, ids) =
                crate::sync::bodies::tests::seed(&mut accounts, &account, &[Some(oversize)]);
            let email_id = ids[0].clone();
            let identity = accounts.body_identity(&email_id).unwrap();
            assert!(accounts.body_begin(&identity).unwrap());
            let blobs = accounts.body_blobs();
            let blob = blobs.put(PARTIAL).unwrap();
            let rendered = render::render_stored(PARTIAL, &email_id, true).unwrap();
            assert!(
                accounts
                    .body_commit_download(&identity, &blob, &rendered, true, false)
                    .unwrap()
            );
            email_id
        };

        let detail = core.get_email(&email_id).unwrap();
        let small = detail
            .attachments
            .iter()
            .find(|a| a.filename == "invite.ics")
            .expect("small non-deferred attachment");
        let legacy = detail
            .attachments
            .iter()
            .find(|a| a.filename == "legacy.pdf")
            .expect("legacy deferred stub");

        // 1. Small non-deferred attachment on oversize partial body reads and streams locally.
        let file = core
            .attachment_content(email_id.clone(), small.id.clone())
            .await
            .expect("small local attachment succeeds without full upgrade");
        assert_eq!(file.bytes, b"BEGIN:VCALENDAR\r\nEND:VCALENDAR");
        let mut streamed = Vec::new();
        core.attachment_content_streaming(email_id.clone(), small.id.clone(), &mut streamed)
            .await
            .expect("small local attachment streams without full upgrade");
        assert_eq!(streamed, b"BEGIN:VCALENDAR\r\nEND:VCALENDAR");
        assert!(connections.try_recv().is_err());

        // 2. Legacy deferred stub without X-MailX-Section fails with BodyFetchFailed (never 0 bytes).
        let err = core
            .attachment_content(email_id.clone(), legacy.id.clone())
            .await
            .err()
            .expect("legacy stub without section must fail");
        assert_eq!(err.code, ErrorCode::BodyFetchFailed);
        assert!(connections.try_recv().is_err());
    }
}
