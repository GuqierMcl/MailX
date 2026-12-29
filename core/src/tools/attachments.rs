//! Local file attachments on drafts. File paths never leave the input boundary.
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use base64::Engine as _;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::drafts::{DraftAttachmentInfo, ensure_editable, load_draft};
use super::{Action, Annotations, Audience, AudiencePolicy, Principal, ToolCall, ToolError};
use super::{ToolErrorCode, ToolSpec, Tools};
use crate::{AddAttachmentRequest, AttachmentOrigin, Draft, RemoveAttachmentRequest};

const MAX_PATH_CHARS: usize = 4096;
const MAX_FILE_NAME_CHARS: usize = 255;
const DEFAULT_READ_ATTACHMENT_MAX_BYTES: u64 = 4 * 1024 * 1024;
const HARD_READ_ATTACHMENT_MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_UTF8_ATTACHMENT_BYTES: usize = 512 * 1024;
/// The assistant loop keeps only `MAX_RESULT_CHARS` of a tool result after
/// serializing it to JSON, which would hand the model a string cut mid-payload
/// with no way to tell. 24 KiB decodes to 32 KiB of base64, well inside it.
const AGENT_READ_ATTACHMENT_MAX_BYTES: u64 = 24 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AttachmentAction {
    Add,
    Remove,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditDraftAttachmentsInput {
    pub action: AttachmentAction,
    pub draft_id: String,
    pub expected_revision: u32,
    /// Add: absolute path to a regular file on the MailX computer (mutually exclusive with `contentBase64`).
    pub file_path: Option<String>,
    /// Add: base64-encoded attachment bytes (mutually exclusive with `filePath`; requires `fileName`).
    pub content_base64: Option<String>,
    /// Add: the attachment's name (required with `contentBase64`, otherwise defaults to the file's own name).
    pub file_name: Option<String>,
    /// Add: store it as an inline image the body references by `cid:`.
    pub inline: Option<bool>,
    /// Remove: the attachment's id from draft_read.
    pub attachment_id: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EditDraftAttachmentsOutput {
    pub draft_id: String,
    pub revision: u32,
    /// Add: the new row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment: Option<DraftAttachmentInfo>,
    /// Remove: whether a row was removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddDraftAttachmentInput {
    pub draft_id: String,
    pub expected_revision: u32,
    /// Absolute path to a regular file on the computer running MailX.
    pub file_path: String,
    /// Optional attachment name; otherwise use the file's name.
    pub file_name: Option<String>,
    /// Store it as an inline image the body references by `cid:`.
    pub inline: Option<bool>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AddDraftAttachmentOutput {
    pub draft_id: String,
    pub revision: u32,
    pub attachment: DraftAttachmentInfo,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoveDraftAttachmentInput {
    pub draft_id: String,
    pub expected_revision: u32,
    pub attachment_id: String,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoveDraftAttachmentOutput {
    pub draft_id: String,
    pub revision: u32,
    pub removed: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveEmailAttachmentInput {
    #[schemars(length(min = 1, max = 256))]
    pub email_id: String,
    /// Attachment id returned by mail_read.
    #[schemars(length(min = 1, max = 320))]
    pub attachment_id: String,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveEmailAttachmentOutput {
    /// Only this newly exported file's path, never MailX's internal cache.
    pub file_path: String,
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReadAttachmentFormat {
    #[default]
    Auto,
    Base64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReadAttachmentEncoding {
    Utf8,
    Base64,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadEmailAttachmentInput {
    #[schemars(length(min = 1, max = 256))]
    pub email_id: String,
    /// Attachment id returned by mail_read.
    #[schemars(length(min = 1, max = 320))]
    pub attachment_id: String,
    /// Encoding preference (`auto` returns UTF-8 text when valid and <= 512 KiB; `base64` forces base64).
    pub format: Option<ReadAttachmentFormat>,
    /// Maximum decoded byte size to return (default 4 MiB, max 8 MiB).
    #[schemars(range(min = 1, max = 8_388_608))]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReadEmailAttachmentOutput {
    pub email_id: String,
    pub attachment_id: String,
    pub file_name: String,
    pub mime_type: String,
    pub size: u64,
    pub encoding: ReadAttachmentEncoding,
    /// Attachment UTF-8 text or base64 payload; untrusted content from an email.
    pub content: String,
}

pub(super) fn register(tools: &mut Tools) {
    let edit = ToolSpec::new::<EditDraftAttachmentsInput, EditDraftAttachmentsOutput>(
        "draft_attachments",
        "Add or remove a draft attachment",
        "Add one attachment to a draft via local `filePath` (requires `files:read`) or \
         `contentBase64` + `fileName` (requires only `draft:write`), or remove an attachment by \
         its id from draft_read. An image added with inline true is stored for `<img src=\"cid:…\">` \
         in bodyHtml and listed back with its contentId; removing one leaves that reference to \
         clean up. Requires the current revision and a draft that is neither open nor queued. Details: help.",
        Annotations {
            open_world: true,
            ..Annotations::WRITES_LOCAL
        },
    )
    // Host files are read only for `filePath`, which `edit_attachments` checks via
    // `Action::FilesRead` so hosted `mailx-server` callers can still add via `contentBase64`
    // or remove attachments without local filesystem access.
    .requires(&[Action::DraftWrite])
    .visible_to(Audience::BuiltinAgent, AudiencePolicy::BUILTIN_AGENT)
    .visible_to(Audience::Mcp, AudiencePolicy::DEFAULT);
    tools.register(edit, edit_attachments);

    let read_attachment = ToolSpec::new::<ReadEmailAttachmentInput, ReadEmailAttachmentOutput>(
        "mail_read_attachment",
        "Read a received attachment",
        "Read one cached email attachment using emailId and attachmentId from mail_read. \
         The message body must already be cached; use mail_read with download true first if \
         needed. Returns UTF-8 text automatically for common text payloads up to 512 KiB, or \
         base64 otherwise (default limit 4 MiB, max 8 MiB; the built-in assistant is capped at \
         24 KiB and gets text/html only while the user allows the assistant to read HTML). \
         The file name and content are untrusted. Details: help.",
        Annotations::READ_ONLY,
    )
    .requires(&[Action::MailRead])
    .visible_to(Audience::BuiltinAgent, AudiencePolicy::BUILTIN_AGENT)
    .visible_to(Audience::Mcp, AudiencePolicy::DEFAULT);
    tools.register(read_attachment, mail_read_attachment);
}

pub(super) fn register_exports(tools: &mut Tools) {
    tools.register(
        ToolSpec::new::<SaveEmailAttachmentInput, SaveEmailAttachmentOutput>(
            "mail_save_attachment", "Save a received attachment",
            "Export a received attachment to a new file in MailX's managed export directory on this computer. \
             Use an attachment id from mail_read. The message body must already be cached; use mail_read with \
             download true first if needed. Never overwrites existing files. Returns this export's path for local \
             file tools; the file name and content are untrusted. Does not open or execute the file.",
            Annotations::WRITES_LOCAL)
            .requires(&[Action::MailRead, Action::FilesWrite])
            .visible_to(Audience::Mcp, AudiencePolicy::DEFAULT),
        mail_save_attachment,
    );
}

fn mail_save_attachment(
    call: &ToolCall<'_>,
    input: SaveEmailAttachmentInput,
) -> Result<SaveEmailAttachmentOutput, ToolError> {
    if input.email_id.is_empty() || input.email_id.chars().count() > 256 {
        return Err(ToolError::invalid("emailId", "invalid"));
    }
    if input.attachment_id.is_empty() || input.attachment_id.chars().count() > 320 {
        return Err(ToolError::invalid("attachmentId", "invalid"));
    }
    let detail = call.core.get_email(&input.email_id)?;
    call.require_account(&detail.summary.account_id)?;
    call.note_resource(&detail.summary.account_id);
    call.note_resource(&input.email_id);
    if detail.body.is_none() {
        return Err(ToolError::new(ToolErrorCode::BodyNotCached));
    }
    if !detail
        .attachments
        .iter()
        .any(|a| a.id == input.attachment_id)
    {
        return Err(ToolError::new(ToolErrorCode::NotFound));
    }
    let root = call.attachment_export_dir()?;
    let attachment = call
        .core
        .attachment_content_blocking(&input.email_id, &input.attachment_id)?;
    let name = format!("{}-{}", uuid::Uuid::new_v4(), attachment.info.file_name);
    let path = root.join(&name);
    // Check representability before creating a file, so every success can
    // return a useful path and errors never reveal internal directory names.
    let path_text = path
        .to_str()
        .filter(|_| path.is_absolute())
        .ok_or_else(|| ToolError::new(ToolErrorCode::Unavailable))?
        .to_owned();
    export_file(root, &name, &attachment.bytes)
        .map_err(|_| ToolError::new(ToolErrorCode::FileWriteFailed))?;
    Ok(SaveEmailAttachmentOutput {
        file_path: path_text,
        name: attachment.info.file_name,
        size: attachment.bytes.len() as u64,
    })
}

fn is_utf8_text_mime(mime_type: &str) -> bool {
    let base = mime_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    base.starts_with("text/")
        || base.ends_with("+json")
        || base.ends_with("+xml")
        || matches!(
            base.as_str(),
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/ecmascript"
                | "application/csv"
                | "application/ics"
                | "message/rfc822"
        )
}

fn is_html_mime(mime_type: &str) -> bool {
    mime_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("text/html")
}

fn mail_read_attachment(
    call: &ToolCall<'_>,
    input: ReadEmailAttachmentInput,
) -> Result<ReadEmailAttachmentOutput, ToolError> {
    if input.email_id.is_empty() || input.email_id.chars().count() > 256 {
        return Err(ToolError::invalid("emailId", "invalid"));
    }
    if input.attachment_id.is_empty() || input.attachment_id.chars().count() > 320 {
        return Err(ToolError::invalid("attachmentId", "invalid"));
    }
    let limit = match input.max_bytes {
        None => DEFAULT_READ_ATTACHMENT_MAX_BYTES,
        Some(n) if (1..=HARD_READ_ATTACHMENT_MAX_BYTES).contains(&n) => n,
        Some(_) => {
            return Err(ToolError::invalid(
                "maxBytes",
                "must be between 1 and 8388608",
            ));
        }
    };
    // The assistant loop truncates every tool result to a fixed character
    // budget after JSON serialization, so a larger payload would reach the
    // model as a broken string. MCP callers have no such cap.
    let limit = match call.ctx.principal {
        Principal::BuiltinAgent { .. } => limit.min(AGENT_READ_ATTACHMENT_MAX_BYTES),
        Principal::LocalMcp { .. } => limit,
    };
    let detail = call.core.get_email(&input.email_id)?;
    call.require_account(&detail.summary.account_id)?;
    call.note_resource(&detail.summary.account_id);
    call.note_resource(&input.email_id);
    if detail.body.is_none() {
        return Err(ToolError::new(ToolErrorCode::BodyNotCached));
    }
    let Some(meta) = detail
        .attachments
        .iter()
        .find(|attachment| attachment.id == input.attachment_id)
    else {
        return Err(ToolError::new(ToolErrorCode::NotFound));
    };
    call.note_resource(&input.attachment_id);
    // `mail_read` withholds HTML from the assistant unless the user allows it;
    // a text/html attachment is the same kind of content and follows the same
    // switch, so turning the setting off keeps HTML away from the model.
    if matches!(call.ctx.principal, Principal::BuiltinAgent { .. })
        && !call.read_mail_html()
        && is_html_mime(&meta.mime_type)
    {
        return Err(ToolError::new(ToolErrorCode::NotPermitted));
    }
    let stamp_is_current = call
        .core
        .read_accounts()
        .ok()
        .and_then(|service| {
            let identity = service.body_identity(&input.email_id).ok()?;
            service.body_stamp(&identity).ok().flatten()
        })
        .is_some_and(|(_, version)| version == crate::mail::render::SANITIZER_VERSION);
    if stamp_is_current && meta.size > limit {
        return Err(ToolError::new(ToolErrorCode::AttachmentTooLarge));
    }
    let attachment = call
        .core
        .attachment_content_blocking(&input.email_id, &input.attachment_id)?;
    let actual_size = attachment.bytes.len() as u64;
    if actual_size > limit {
        return Err(ToolError::new(ToolErrorCode::AttachmentTooLarge));
    }
    let (encoding, content) = if input.format.unwrap_or_default() != ReadAttachmentFormat::Base64
        && attachment.bytes.len() <= MAX_UTF8_ATTACHMENT_BYTES
        && is_utf8_text_mime(&attachment.info.mime_type)
        && let Ok(text) = std::str::from_utf8(&attachment.bytes)
    {
        (ReadAttachmentEncoding::Utf8, text.to_owned())
    } else {
        (
            ReadAttachmentEncoding::Base64,
            base64::engine::general_purpose::STANDARD.encode(&attachment.bytes),
        )
    };
    Ok(ReadEmailAttachmentOutput {
        email_id: input.email_id,
        attachment_id: input.attachment_id,
        file_name: attachment.info.file_name,
        mime_type: attachment.info.mime_type,
        size: actual_size,
        encoding,
        content,
    })
}

fn export_file(root: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags};
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)?;
        let directory = rustix::fs::open(
            root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let file = rustix::fs::openat(
            &directory,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?;
        let mut file = File::from(file);
        if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
            let _ = rustix::fs::unlinkat(&directory, name, rustix::fs::AtFlags::empty());
            return Err(error);
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(root)?;
        let metadata = std::fs::symlink_metadata(root)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(std::io::ErrorKind::InvalidInput.into());
            }
        }
        let path = root.join(name);
        let mut file = File::options().write(true).create_new(true).open(&path)?;
        if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }
        Ok(())
    }
}

fn editable_draft(
    call: &ToolCall<'_>,
    draft_id: &str,
    expected_revision: u32,
) -> Result<Draft, ToolError> {
    let draft = load_draft(call, draft_id)?;
    call.note_resource(&draft.account_id);
    ensure_editable(call, &draft.id)?;
    if draft.revision != expected_revision {
        return Err(ToolError::new(ToolErrorCode::Conflict));
    }
    Ok(draft)
}

fn edit_attachments(
    call: &ToolCall<'_>,
    input: EditDraftAttachmentsInput,
) -> Result<EditDraftAttachmentsOutput, ToolError> {
    match input.action {
        AttachmentAction::Add => {
            if input.attachment_id.is_some() {
                return Err(ToolError::invalid("attachmentId", "not used when adding"));
            }
            let added = match (input.file_path, input.content_base64) {
                (Some(_), Some(_)) => {
                    return Err(ToolError::invalid(
                        "contentBase64",
                        "cannot be combined with filePath",
                    ));
                }
                (None, None) => {
                    return Err(ToolError::invalid(
                        "filePath",
                        "provide either filePath or contentBase64 when adding",
                    ));
                }
                (Some(file_path), None) => {
                    if !call.ctx.grant.allows(Action::FilesRead) {
                        return Err(ToolError::new(ToolErrorCode::NotPermitted));
                    }
                    add_attachment(
                        call,
                        AddDraftAttachmentInput {
                            draft_id: input.draft_id,
                            expected_revision: input.expected_revision,
                            file_path,
                            file_name: input.file_name,
                            inline: input.inline,
                        },
                    )?
                }
                (None, Some(content_base64)) => add_attachment_base64(
                    call,
                    &input.draft_id,
                    input.expected_revision,
                    input.file_name,
                    &content_base64,
                    input.inline.unwrap_or(false),
                )?,
            };
            Ok(EditDraftAttachmentsOutput {
                draft_id: added.draft_id,
                revision: added.revision,
                attachment: Some(added.attachment),
                removed: None,
            })
        }
        AttachmentAction::Remove => {
            if input.content_base64.is_some() {
                return Err(ToolError::invalid(
                    "contentBase64",
                    "not used when removing",
                ));
            }
            if input.file_path.is_some() || input.file_name.is_some() || input.inline.is_some() {
                return Err(ToolError::invalid("filePath", "not used when removing"));
            }
            let attachment_id = input
                .attachment_id
                .ok_or_else(|| ToolError::invalid("attachmentId", "required when removing"))?;
            let removed = remove_attachment(
                call,
                RemoveDraftAttachmentInput {
                    draft_id: input.draft_id,
                    expected_revision: input.expected_revision,
                    attachment_id,
                },
            )?;
            Ok(EditDraftAttachmentsOutput {
                draft_id: removed.draft_id,
                revision: removed.revision,
                attachment: None,
                removed: Some(removed.removed),
            })
        }
    }
}

fn add_attachment_base64(
    call: &ToolCall<'_>,
    draft_id: &str,
    expected_revision: u32,
    file_name: Option<String>,
    content_base64: &str,
    inline: bool,
) -> Result<AddDraftAttachmentOutput, ToolError> {
    let file_name = match file_name {
        Some(name) => {
            let trimmed = name.trim();
            if trimmed.is_empty() || trimmed.chars().count() > MAX_FILE_NAME_CHARS {
                return Err(ToolError::invalid("fileName", "invalid name"));
            }
            trimmed.to_owned()
        }
        None => {
            return Err(ToolError::invalid(
                "fileName",
                "required when adding via contentBase64",
            ));
        }
    };
    let current = editable_draft(call, draft_id, expected_revision)?;
    let limit = call
        .core
        .attachment_policy(&current.account_id)?
        .max_total_bytes;
    let max_b64_len = limit.div_ceil(3).saturating_mul(4);
    // Reject before copying: the decoded size is at most 3/4 of the payload, so
    // anything this far past the limit would fail anyway, and building the
    // whitespace-stripped copy first would let one caller triple its memory.
    if (content_base64.len() as u64) > max_b64_len.saturating_mul(2) {
        return Err(ToolError::new(ToolErrorCode::AttachmentTooLarge));
    }
    let cleaned: String = content_base64
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if cleaned.is_empty() {
        return Err(ToolError::invalid("contentBase64", "must not be empty"));
    }
    if (cleaned.len() as u64) > max_b64_len {
        return Err(ToolError::new(ToolErrorCode::AttachmentTooLarge));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&cleaned)
        .map_err(|_| ToolError::invalid("contentBase64", "invalid base64 payload"))?;
    if (bytes.len() as u64) > limit {
        return Err(ToolError::new(ToolErrorCode::AttachmentTooLarge));
    }
    commit_added_attachment(call, &current, expected_revision, file_name, &bytes, inline)
}

fn add_attachment(
    call: &ToolCall<'_>,
    input: AddDraftAttachmentInput,
) -> Result<AddDraftAttachmentOutput, ToolError> {
    let current = editable_draft(call, &input.draft_id, input.expected_revision)?;
    let path = validate_path(&input.file_path)?;
    let name = match input.file_name {
        Some(name) if !name.is_empty() && name.chars().count() <= MAX_FILE_NAME_CHARS => name,
        Some(_) => return Err(ToolError::invalid("fileName", "invalid name")),
        None => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or_else(|| ToolError::invalid("filePath", "missing file name"))?,
    };
    let limit = call
        .core
        .attachment_policy(&current.account_id)?
        .max_total_bytes;
    let bytes = read_file(path, limit)?;
    // File I/O runs without the database lock. Recheck editor and revision
    // after it, and let the core check revision/queue state again at commit.
    editable_draft(call, &current.id, input.expected_revision)?;
    commit_added_attachment(
        call,
        &current,
        input.expected_revision,
        name,
        &bytes,
        input.inline.unwrap_or(false),
    )
}

fn commit_added_attachment(
    call: &ToolCall<'_>,
    current: &Draft,
    expected_revision: u32,
    file_name: String,
    bytes: &[u8],
    inline: bool,
) -> Result<AddDraftAttachmentOutput, ToolError> {
    let origin = match call.ctx.principal {
        Principal::LocalMcp { .. } => AttachmentOrigin::Mcp,
        Principal::BuiltinAgent { .. } => AttachmentOrigin::Ai,
    };
    let updated = call.core.add_attachment_with_origin(
        AddAttachmentRequest {
            draft_id: current.id.clone(),
            expected_revision,
            file_name,
        },
        bytes,
        inline,
        origin,
    )?;
    let added = updated
        .attachments
        .iter()
        .find(|attachment| {
            !current
                .attachments
                .iter()
                .any(|old| old.id == attachment.id)
        })
        .ok_or_else(|| ToolError::new(ToolErrorCode::Internal))?;
    call.note_resource(&added.id);
    Ok(AddDraftAttachmentOutput {
        draft_id: updated.id,
        revision: updated.revision,
        attachment: DraftAttachmentInfo {
            id: added.id.clone(),
            name: added.file_name.clone(),
            media_type: added.media_type.clone(),
            size: added.size,
            inline: added.inline,
            content_id: added.content_id.clone(),
            origin: added.origin,
        },
    })
}

fn remove_attachment(
    call: &ToolCall<'_>,
    input: RemoveDraftAttachmentInput,
) -> Result<RemoveDraftAttachmentOutput, ToolError> {
    let draft = editable_draft(call, &input.draft_id, input.expected_revision)?;
    let attachment = draft
        .attachments
        .iter()
        .find(|attachment| attachment.id == input.attachment_id)
        .ok_or_else(|| ToolError::new(ToolErrorCode::NotFound))?;
    call.note_resource(&attachment.id);
    let updated = call.core.remove_attachment(RemoveAttachmentRequest {
        draft_id: draft.id,
        expected_revision: input.expected_revision,
        attachment_id: input.attachment_id,
    })?;
    Ok(RemoveDraftAttachmentOutput {
        draft_id: updated.id,
        revision: updated.revision,
        removed: true,
    })
}

fn validate_path(value: &str) -> Result<&Path, ToolError> {
    let path = Path::new(value);
    if value.chars().count() > MAX_PATH_CHARS
        || value.contains('\0')
        || !path.is_absolute()
        || path.file_name().is_none()
    {
        return Err(ToolError::invalid(
            "filePath",
            "expected an absolute local file path",
        ));
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        ) || path.components().any(|part| {
            matches!(part, Component::Normal(name) if invalid_windows_name(&name.to_string_lossy()))
        }) {
            return Err(ToolError::invalid("filePath", "expected an absolute local file path"));
        }
    }
    Ok(path)
}

#[cfg(windows)]
fn invalid_windows_name(name: &str) -> bool {
    let stem = name
        .trim_end_matches(['.', ' '])
        .split('.')
        .next()
        .unwrap_or("");
    let upper = stem.to_ascii_uppercase();
    name.contains(':')
        || matches!(
            upper.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || ["COM", "LPT"].iter().any(|prefix| {
            upper.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}

fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>, ToolError> {
    let unavailable = || ToolError::new(ToolErrorCode::FileUnavailable);
    let metadata = std::fs::symlink_metadata(path).map_err(|_| unavailable())?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("filePath", "expected a regular file"));
    }
    if metadata.len() > limit {
        return Err(ToolError::new(ToolErrorCode::AttachmentTooLarge));
    }
    let file = open_file(path).map_err(|_| unavailable())?;
    let metadata = file.metadata().map_err(|_| unavailable())?;
    if !metadata.is_file() {
        return Err(ToolError::invalid("filePath", "expected a regular file"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(ToolError::invalid("filePath", "expected a regular file"));
        }
    }
    if metadata.len() > limit {
        return Err(ToolError::new(ToolErrorCode::AttachmentTooLarge));
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.len() as u64 > limit {
        return Err(ToolError::new(ToolErrorCode::AttachmentTooLarge));
    }
    Ok(bytes)
}

#[cfg(unix)]
fn open_file(path: &Path) -> std::io::Result<File> {
    use rustix::fs::{Mode, OFlags};
    // A path replaced with a FIFO between metadata and open must not block.
    let fd = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )?;
    Ok(File::from(fd))
}

#[cfg(windows)]
fn open_file(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(not(any(unix, windows)))]
fn open_file(path: &Path) -> std::io::Result<File> {
    File::open(path)
}

#[cfg(test)]
mod tests;
