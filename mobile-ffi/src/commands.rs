//! Command dispatcher bridging mobile JSON-RPC invocations onto `mailx-host-rpc`
//! and mobile-specific host services (`MobileBodyProtocol`, host status, activity,
//! and clipboard-returning verification-code copy).

use std::future::Future;
use std::sync::Arc;

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use mailx_core::{
    Activity, AddAttachmentRequest, AiService, AppError, Assistant, Draft, ErrorCode, MailxCore,
    SettingsStore, VerificationCodeCopyOutcome,
};
use mailx_host_rpc::{BatchIdArgs, EmptyArgs, HostRpcContext, RpcScope, parse_args, to_json};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{HostHandles, build_host_status};

struct MobileRpcContext {
    host: HostHandles,
}

impl HostRpcContext for MobileRpcContext {
    fn core(&self) -> Result<MailxCore, AppError> {
        Ok(self.host.core.clone())
    }

    fn run_core<T, F>(&self, op: F) -> impl Future<Output = Result<T, AppError>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&MailxCore) -> Result<T, AppError> + Send + 'static,
    {
        let core = self.host.core.clone();
        async move {
            tokio::task::spawn_blocking(move || op(&core))
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))?
        }
    }

    fn run_settings<T, F>(&self, op: F) -> impl Future<Output = Result<T, AppError>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&SettingsStore) -> Result<T, AppError> + Send + 'static,
    {
        let settings = Arc::clone(&self.host.settings);
        async move {
            tokio::task::spawn_blocking(move || op(&settings))
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))?
        }
    }

    fn ai(&self) -> Result<Arc<AiService>, AppError> {
        Ok(Arc::clone(&self.host.ai))
    }

    fn assistant(&self) -> Result<Assistant, AppError> {
        self.host.assistant()
    }

    fn on_account_revoked(&self, account_id: &str) {
        self.host.body_protocol.revoke_account(account_id);
    }

    fn on_remote_images_revoked(&self) {
        self.host.body_protocol.revoke_remote_images();
    }

    fn on_sender_blocked(&self, _address: &str) {
        self.host.body_protocol.revoke_remote_images();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareBodyArgs {
    email_id: String,
    #[serde(default)]
    load_remote_images: bool,
    #[serde(default)]
    origin_prefix: Option<String>,
    #[serde(default)]
    dark_mode: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TokenArgs {
    token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResolveLinkArgs {
    email_id: String,
    token: String,
    index: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetActivityArgs {
    activity: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VerificationCodeCopyArgs {
    email_id: String,
    recognition_id: String,
    #[serde(default)]
    mark_read_after_copy: Option<bool>,
    #[serde(default)]
    trash_after_copy: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MobileVerificationCodeCopy {
    code: String,
    outcome: VerificationCodeCopyOutcome,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExportAttachmentArgs {
    email_id: String,
    attachment_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExportDraftAttachmentArgs {
    draft_id: String,
    attachment_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MobileAttachmentFile {
    path: String,
    #[serde(default)]
    file_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddAttachmentFilesArgs {
    draft_id: String,
    expected_revision: u32,
    files: Vec<MobileAttachmentFile>,
}

const MAX_ATTACHMENT_FILES: usize = 100;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportedAttachment {
    path: String,
    file_name: String,
    mime_type: String,
    size_bytes: usize,
}

const ATTACHMENT_CACHE_DIR: &str = "attachment-cache";
const ATTACHMENT_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const ATTACHMENT_CACHE_MAX_ENTRIES: usize = 64;

fn export_attachment_to_cache(
    data_dir: &Path,
    file_name: &str,
    mime_type: String,
    bytes: &[u8],
) -> Result<ExportedAttachment, AppError> {
    let safe_name = Path::new(file_name)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .unwrap_or("attachment");

    let cache_root = data_dir.join(ATTACHMENT_CACHE_DIR);
    fs::create_dir_all(&cache_root).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    prune_attachment_cache(&cache_root);

    let entry_dir = cache_root.join(Uuid::new_v4().to_string());
    fs::create_dir_all(&entry_dir).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    let target = entry_dir.join(safe_name);
    fs::write(&target, bytes).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;

    Ok(ExportedAttachment {
        path: target.to_string_lossy().into_owned(),
        file_name: safe_name.to_owned(),
        mime_type,
        size_bytes: bytes.len(),
    })
}

fn prune_attachment_cache(cache_root: &Path) {
    let Ok(entries) = fs::read_dir(cache_root) else {
        return;
    };
    let now = SystemTime::now();
    let mut kept = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let expired = now
            .duration_since(modified)
            .map(|age| age > ATTACHMENT_CACHE_TTL)
            .unwrap_or(false);
        if expired {
            let _ = fs::remove_dir_all(&path);
        } else {
            kept.push((modified, path));
        }
    }
    if kept.len() >= ATTACHMENT_CACHE_MAX_ENTRIES {
        kept.sort_by_key(|(modified, _)| *modified);
        let excess = kept.len() + 1 - ATTACHMENT_CACHE_MAX_ENTRIES;
        for (_, path) in kept.into_iter().take(excess) {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn percent_decode_path(input: &str) -> Result<String, AppError> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(AppError::validation("files"));
            }
            let hi = (bytes[i + 1] as char)
                .to_digit(16)
                .ok_or_else(|| AppError::validation("files"))?;
            let lo = (bytes[i + 2] as char)
                .to_digit(16)
                .ok_or_else(|| AppError::validation("files"))?;
            let value = ((hi << 4) | lo) as u8;
            if value == 0 {
                return Err(AppError::validation("files"));
            }
            decoded.push(value);
            i += 3;
        } else {
            if bytes[i] == 0 {
                return Err(AppError::validation("files"));
            }
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(decoded).map_err(|_| AppError::validation("files"))
}

fn strip_windows_drive_uri_slash(decoded: &str) -> &str {
    let bytes = decoded.as_bytes();
    if bytes.len() >= 4
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes[3] == b'/' || bytes[3] == b'\\')
    {
        &decoded[1..]
    } else {
        decoded
    }
}

fn resolve_local_file_path(raw: &str) -> Result<PathBuf, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(AppError::validation("files"));
    }
    let path_str = if let Some(rest) = trimmed.strip_prefix("file://") {
        let raw_path = if rest.starts_with('/') {
            rest
        } else if rest.starts_with("localhost/") {
            &rest["localhost".len()..]
        } else {
            return Err(AppError::validation("files"));
        };
        let decoded = percent_decode_path(raw_path)?;
        if cfg!(windows) {
            strip_windows_drive_uri_slash(&decoded).to_owned()
        } else {
            decoded
        }
    } else if trimmed.contains("://") {
        return Err(AppError::validation("files"));
    } else {
        trimmed.to_owned()
    };

    let path = PathBuf::from(&path_str);
    if !path.is_absolute() {
        return Err(AppError::validation("files"));
    }
    Ok(path)
}

fn read_sandboxed_attachment_file(
    data_dir: &Path,
    input: &MobileAttachmentFile,
    limit: u64,
) -> Result<(String, Vec<u8>), AppError> {
    let path = resolve_local_file_path(&input.path)?;
    let symlink_meta =
        fs::symlink_metadata(&path).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    if symlink_meta.file_type().is_symlink() || !symlink_meta.is_file() {
        return Err(AppError::validation("files"));
    }
    if symlink_meta.len() > limit {
        return Err(AppError::new(ErrorCode::AttachmentTooLarge));
    }

    let canonical_path =
        fs::canonicalize(&path).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    let canonical_data_dir = fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let allowed_export_cache = canonical_data_dir.join(ATTACHMENT_CACHE_DIR);
    if canonical_path.starts_with(&canonical_data_dir)
        && !canonical_path.starts_with(&allowed_export_cache)
    {
        return Err(AppError::validation("files"));
    }

    let file = fs::File::open(&canonical_path)
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    let opened_meta = file
        .metadata()
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    if !opened_meta.is_file() {
        return Err(AppError::validation("files"));
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    if bytes.len() as u64 > limit {
        return Err(AppError::new(ErrorCode::AttachmentTooLarge));
    }

    let file_name = input
        .file_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            canonical_path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
        })
        .ok_or_else(|| AppError::validation("files"))?;

    Ok((file_name, bytes))
}

fn add_attachment_files(
    core: &MailxCore,
    data_dir: &Path,
    args: AddAttachmentFilesArgs,
) -> Result<Draft, AppError> {
    if args.files.is_empty() || args.files.len() > MAX_ATTACHMENT_FILES {
        return Err(AppError::validation("files"));
    }
    let draft = core.get_draft(&args.draft_id)?;
    let limit = core.attachment_policy(&draft.account_id)?.max_total_bytes;
    let mut revision = args.expected_revision;
    let mut latest = None;
    for file in &args.files {
        let (file_name, bytes) = read_sandboxed_attachment_file(data_dir, file, limit)?;
        let added = core.add_attachment(
            AddAttachmentRequest {
                draft_id: args.draft_id.clone(),
                expected_revision: revision,
                file_name,
            },
            &bytes,
        )?;
        revision = added.revision;
        latest = Some(added);
    }
    latest.ok_or_else(|| AppError::validation("files"))
}
pub(crate) fn dispatch(
    host: HostHandles,
    command: &str,
    payload: Value,
) -> Result<Value, AppError> {
    if mailx_host_rpc::is_shared_command(command) {
        let runtime = host.runtime.clone();
        let ctx = MobileRpcContext { host };
        return runtime.block_on(mailx_host_rpc::dispatch(
            &ctx,
            RpcScope::Main,
            command,
            payload,
        ));
    }

    match command {
        // Host & lifecycle
        "host_status" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(build_host_status(
                &host.data_dir,
                &host.settings,
                &host.core,
            )?)
        }
        "app_set_activity" => {
            let args: SetActivityArgs = parse_args(payload)?;
            let activity = match args.activity.as_str() {
                "foreground" | "active" => Activity::Active,
                "background" => Activity::Background,
                _ => return Err(AppError::validation("activity")),
            };
            host.core.set_activity(activity);
            Ok(json!({ "ok": true }))
        }

        // Isolated mobile body protocol
        "emails_prepare_body" => {
            let args: PrepareBodyArgs = parse_args(payload)?;
            let prepared = host.runtime.block_on(host.body_protocol.prepare(
                &host.core,
                &host.settings,
                args.email_id,
                args.load_remote_images,
                args.origin_prefix.as_deref(),
                args.dark_mode,
            ))?;
            to_json(prepared)
        }
        "emails_release_body" => {
            let args: TokenArgs = parse_args(payload)?;
            host.body_protocol.release(&args.token);
            Ok(json!({ "ok": true }))
        }
        "emails_resolve_link" => {
            let args: ResolveLinkArgs = parse_args(payload)?;
            let url = host.runtime.block_on(host.body_protocol.resolve_link(
                &host.core,
                &args.email_id,
                &args.token,
                args.index,
            ))?;
            Ok(json!({ "url": url }))
        }
        "attachments_export_to_cache" => {
            let args: ExportAttachmentArgs = parse_args(payload)?;
            let file = host.runtime.block_on(
                host.core
                    .attachment_content(args.email_id, args.attachment_id),
            )?;
            to_json(export_attachment_to_cache(
                &host.data_dir,
                &file.info.file_name,
                file.info.mime_type,
                &file.bytes,
            )?)
        }
        "draft_attachments_export_to_cache" => {
            let args: ExportDraftAttachmentArgs = parse_args(payload)?;
            let (summary, bytes) = host
                .core
                .draft_attachment_content(&args.draft_id, &args.attachment_id)?;
            to_json(export_attachment_to_cache(
                &host.data_dir,
                &summary.file_name,
                summary.media_type,
                &bytes,
            )?)
        }
        "attachments_add_files" => {
            let args: AddAttachmentFilesArgs = parse_args(payload)?;
            let core = host.core.clone();
            let data_dir = host.data_dir.clone();
            let updated = host.runtime.block_on(async move {
                tokio::task::spawn_blocking(move || add_attachment_files(&core, &data_dir, args))
                    .await
                    .map_err(|_| AppError::new(ErrorCode::Internal))?
            })?;
            to_json(updated)
        }

        // Verification code copy (returns `{ code, outcome }` for native clipboard write)
        "emails_copy_verification_code" => {
            let args: VerificationCodeCopyArgs = parse_args(payload)?;
            let snap = host.settings.get().ok();
            let policy = mailx_core::VerificationCodeCopyPolicy {
                mark_read_after_copy: args.mark_read_after_copy.unwrap_or_else(|| {
                    snap.as_ref()
                        .is_some_and(|s| s.settings.mail.mark_verification_mail_read_after_copy)
                }),
                trash_after_copy: args.trash_after_copy.unwrap_or_else(|| {
                    snap.as_ref()
                        .is_some_and(|s| s.settings.mail.trash_verification_mail_after_copy)
                }),
            };
            let mut copied = String::new();
            let outcome = host.core.copy_verification_code_with_options(
                &args.email_id,
                &args.recognition_id,
                policy,
                |code| {
                    copied = code.to_owned();
                    Ok(())
                },
            )?;
            to_json(MobileVerificationCodeCopy {
                code: copied,
                outcome,
            })
        }
        "emails_undo_verification_code_delete" => {
            let args: BatchIdArgs = parse_args(payload)?;
            host.core.undo_delete(&args.batch_id)?;
            Ok(Value::Null)
        }

        _ => Err(AppError::validation("command")),
    }
}

#[cfg(test)]
mod tests {
    use super::strip_windows_drive_uri_slash;

    #[test]
    fn strip_windows_drive_uri_slash_handles_rfc8089_drive_paths() {
        assert_eq!(
            strip_windows_drive_uri_slash("/C:/Users/runner/cached uuid 01.bin"),
            "C:/Users/runner/cached uuid 01.bin"
        );
        assert_eq!(
            strip_windows_drive_uri_slash("/d:\\temp\\a.txt"),
            "d:\\temp\\a.txt"
        );
        assert_eq!(
            strip_windows_drive_uri_slash("/var/folders/a.txt"),
            "/var/folders/a.txt"
        );
        assert_eq!(
            strip_windows_drive_uri_slash("/C:relative.txt"),
            "/C:relative.txt"
        );
    }
}
