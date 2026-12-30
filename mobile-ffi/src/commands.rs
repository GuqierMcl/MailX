//! Command dispatcher bridging mobile JSON-RPC invocations onto `mailx-host-rpc`
//! and mobile-specific host services (`MobileBodyProtocol`, host status, activity,
//! and clipboard-returning verification-code copy).

use std::future::Future;
use std::sync::Arc;

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use mailx_core::secrets::SecretValue;
use mailx_core::{
    Account, Activity, AddAttachmentRequest, AiService, AppError, Assistant, BeginOAuthAccount,
    BeginOAuthReauthorization, ConfirmOAuthMailbox, CreateOAuthAccount, Draft, E2eeMergeStrategy,
    ErrorCode, InlineImage, MAX_BACKUP_FILE_BYTES, MailxCore, OAuthSessionRequest,
    OAuthSignInResult, SettingsStore, VerificationCodeCopyOutcome,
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
    #[serde(default)]
    in_conversation: bool,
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
struct MobileBackupExportArgs {
    passphrase: SecretValue,
    #[serde(default)]
    include_secrets: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MobileBackupPreviewArgs {
    path: String,
    #[serde(default)]
    passphrase: Option<SecretValue>,
    #[serde(default)]
    recovery_key: Option<SecretValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MobileBackupImportArgs {
    path: String,
    #[serde(default)]
    passphrase: Option<SecretValue>,
    #[serde(default)]
    recovery_key: Option<SecretValue>,
    strategy: E2eeMergeStrategy,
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InlineImagesAdded {
    draft: Draft,
    inserted: Vec<InlineImage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InlineImagePreviewArgs {
    draft_id: String,
    attachment_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InlineImagePreviewData {
    data_uri: String,
    media_type: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeliverOAuthCallbackArgs {
    session_id: String,
    callback_url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MobileOAuthBrowserStart {
    session_id: String,
    authorization_url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MobileOAuthDeviceStart {
    session_id: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    user_code: String,
    expires_in_secs: u64,
    interval_secs: u64,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
enum MobileOAuthPollOutcome {
    Pending,
    Complete { result: OAuthSignInResult },
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
enum MobileOAuthReauthPollOutcome {
    Pending,
    Complete { account: Box<Account> },
}

const MOBILE_OAUTH_POLL_WAIT: Duration = Duration::from_secs(5);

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

/// Removes exported `.mailxbak` files from `attachment-cache` on startup and shutdown so
/// offline encrypted backups do not linger indefinitely in the shared export cache.
pub(crate) fn prune_backup_exports_in_cache(data_dir: &Path) {
    let cache_root = data_dir.join(ATTACHMENT_CACHE_DIR);
    let Ok(entries) = fs::read_dir(&cache_root) else {
        return;
    };
    for entry in entries.flatten() {
        let entry_path = entry.path();
        let Ok(children) = fs::read_dir(&entry_path) else {
            continue;
        };
        let has_backup = children.flatten().any(|child| {
            child
                .file_name()
                .to_str()
                .is_some_and(|name| name.to_ascii_lowercase().ends_with(".mailxbak"))
        });
        if has_backup {
            let _ = fs::remove_dir_all(&entry_path);
        }
    }
}

fn is_forbidden_app_private_path(canonical_path: &Path) -> bool {
    let components: Vec<String> = canonical_path
        .components()
        .filter_map(|c| c.as_os_str().to_str().map(|s| s.to_ascii_lowercase()))
        .collect();
    for (idx, part) in components.iter().enumerate() {
        if matches!(part.as_str(), "shared_prefs" | "databases" | "no_backup") {
            return true;
        }
        if part == "library"
            && let Some(next) = components.get(idx + 1)
            && matches!(next.as_str(), "preferences" | "cookies" | "webkit")
        {
            return true;
        }
    }
    false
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
    if is_forbidden_app_private_path(&canonical_path) {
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

fn format_utc_backup_filename() -> String {
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = sod / 3600;
    let min = (sod % 3600) / 60;
    let sec = sod % 60;
    // Howard Hinnant's civil-from-days algorithm (UTC).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("mailx-backup-{year:04}{month:02}{day:02}-{hour:02}{min:02}{sec:02}.mailxbak")
}

fn read_sandboxed_backup_bytes(data_dir: &Path, raw_path: &str) -> Result<Vec<u8>, AppError> {
    let input = MobileAttachmentFile {
        path: raw_path.to_owned(),
        file_name: Some("backup.mailxbak".to_owned()),
    };
    let (_, bytes) = read_sandboxed_attachment_file(data_dir, &input, MAX_BACKUP_FILE_BYTES)
        .map_err(|err| {
            if err.code == ErrorCode::AttachmentTooLarge {
                AppError::validation("backup")
            } else {
                err
            }
        })?;
    Ok(bytes)
}

fn encode_base64_standard(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn add_inline_image_files(
    core: &MailxCore,
    data_dir: &Path,
    args: AddAttachmentFilesArgs,
) -> Result<InlineImagesAdded, AppError> {
    if args.files.is_empty() || args.files.len() > MAX_ATTACHMENT_FILES {
        return Err(AppError::validation("files"));
    }
    let draft = core.get_draft(&args.draft_id)?;
    let limit = core.attachment_policy(&draft.account_id)?.max_total_bytes;
    let mut prepared = Vec::with_capacity(args.files.len());
    let mut total_bytes: u64 = 0;
    for file in &args.files {
        let (file_name, bytes) = read_sandboxed_attachment_file(data_dir, file, limit)?;
        total_bytes = total_bytes.saturating_add(bytes.len() as u64);
        if total_bytes > limit {
            return Err(AppError::new(ErrorCode::AttachmentTooLarge));
        }
        prepared.push((file_name, bytes));
    }
    let (draft, inserted) =
        core.add_inline_images(&args.draft_id, args.expected_revision, prepared)?;
    Ok(InlineImagesAdded { draft, inserted })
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
        let command_owned = command.to_owned();
        return crate::block_on_tokio(&runtime, move || {
            Box::pin(async move {
                mailx_host_rpc::dispatch(&ctx, RpcScope::Main, &command_owned, payload).await
            })
        })?;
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
            // Cancel any in-flight background flush before spawning a new one or resuming foreground.
            if let Ok(mut flush_slot) = host.bg_e2ee_flush.lock() {
                if let Some(prev) = flush_slot.take() {
                    prev.abort();
                }
                if activity == Activity::Background {
                    // Use `CloudSyncManager` (Weak<AccountService>) rather than cloning `MailxCore`
                    // so a detached flush task never keeps `Arc<Closing>` alive past host shutdown.
                    let e2ee = host.core.e2ee_sync();
                    let join = host.runtime.spawn(async move {
                        e2ee.flush_on_exit(Duration::from_secs(5)).await;
                    });
                    *flush_slot = Some(join.abort_handle());
                }
            }
            Ok(json!({ "ok": true }))
        }

        // Isolated mobile body protocol
        "emails_prepare_body" => {
            let args: PrepareBodyArgs = parse_args(payload)?;
            let body_protocol = host.body_protocol.clone();
            let core = host.core.clone();
            let settings = host.settings.clone();
            let prepared = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move {
                    body_protocol
                        .prepare(
                            &core,
                            &settings,
                            args.email_id,
                            crate::body_protocol::PrepareMobileBodyOptions {
                                load_remote_images: args.load_remote_images,
                                origin_prefix: args.origin_prefix.as_deref(),
                                dark_mode: args.dark_mode,
                                in_conversation: args.in_conversation,
                            },
                        )
                        .await
                })
            })??;
            to_json(prepared)
        }
        "emails_release_body" => {
            let args: TokenArgs = parse_args(payload)?;
            host.body_protocol.release(&args.token);
            Ok(json!({ "ok": true }))
        }
        "emails_resolve_link" => {
            let args: ResolveLinkArgs = parse_args(payload)?;
            let body_protocol = host.body_protocol.clone();
            let core = host.core.clone();
            let url = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move {
                    body_protocol
                        .resolve_link(&core, &args.email_id, &args.token, args.index)
                        .await
                })
            })??;
            Ok(json!({ "url": url }))
        }
        "attachments_export_to_cache" => {
            let args: ExportAttachmentArgs = parse_args(payload)?;
            let core = host.core.clone();
            let file = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move {
                    core.attachment_content(args.email_id, args.attachment_id)
                        .await
                })
            })??;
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
            let updated = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move {
                    tokio::task::spawn_blocking(move || {
                        add_attachment_files(&core, &data_dir, args)
                    })
                    .await
                    .map_err(|_| AppError::new(ErrorCode::Internal))?
                })
            })??;
            to_json(updated)
        }
        "inline_images_add_files" => {
            let args: AddAttachmentFilesArgs = parse_args(payload)?;
            let core = host.core.clone();
            let data_dir = host.data_dir.clone();
            let added = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move {
                    tokio::task::spawn_blocking(move || {
                        add_inline_image_files(&core, &data_dir, args)
                    })
                    .await
                    .map_err(|_| AppError::new(ErrorCode::Internal))?
                })
            })??;
            to_json(added)
        }
        "inline_image_preview_data_uri" => {
            let args: InlineImagePreviewArgs = parse_args(payload)?;
            let core = host.core.clone();
            let preview = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move {
                    tokio::task::spawn_blocking(move || {
                        let (media_type, bytes) =
                            core.inline_image_preview(&args.draft_id, &args.attachment_id)?;
                        let data_uri = format!(
                            "data:{media_type};base64,{}",
                            encode_base64_standard(&bytes)
                        );
                        Ok::<_, AppError>(InlineImagePreviewData {
                            data_uri,
                            media_type,
                        })
                    })
                    .await
                    .map_err(|_| AppError::new(ErrorCode::Internal))?
                })
            })??;
            to_json(preview)
        }
        "e2ee_backup_export_to_cache" => {
            let args: MobileBackupExportArgs = parse_args(payload)?;
            let core = host.core.clone();
            let data_dir = host.data_dir.clone();
            let exported = host.runtime.block_on(async move {
                tokio::task::spawn_blocking(move || {
                    let bytes = core
                        .e2ee_sync()
                        .export_backup(&args.passphrase, args.include_secrets)?;
                    let file_name = format_utc_backup_filename();
                    export_attachment_to_cache(
                        &data_dir,
                        &file_name,
                        "application/octet-stream".to_owned(),
                        &bytes,
                    )
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))?
            })?;
            to_json(exported)
        }
        "e2ee_backup_preview_file" => {
            let args: MobileBackupPreviewArgs = parse_args(payload)?;
            let core = host.core.clone();
            let data_dir = host.data_dir.clone();
            let preview = host.runtime.block_on(async move {
                tokio::task::spawn_blocking(move || {
                    let bytes = read_sandboxed_backup_bytes(&data_dir, &args.path)?;
                    core.e2ee_sync().preview_backup(
                        &bytes,
                        args.passphrase.as_ref(),
                        args.recovery_key.as_ref(),
                    )
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))?
            })?;
            to_json(preview)
        }
        "e2ee_backup_import_file" => {
            let args: MobileBackupImportArgs = parse_args(payload)?;
            let core = host.core.clone();
            let data_dir = host.data_dir.clone();
            let outcome = host.runtime.block_on(async move {
                tokio::task::spawn_blocking(move || {
                    let bytes = read_sandboxed_backup_bytes(&data_dir, &args.path)?;
                    core.e2ee_sync().import_backup(
                        &bytes,
                        args.passphrase.as_ref(),
                        args.recovery_key.as_ref(),
                        args.strategy,
                    )
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))?
            })?;
            to_json(outcome)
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

        // Mobile OAuth 2.0 (native custom-scheme redirect primary + RFC 8628 device-code fallback)
        "accounts_oauth_begin_mobile" => {
            let args: BeginOAuthAccount = parse_args(payload)?;
            let core = host.core.clone();
            let started = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move { core.begin_oauth_account_mobile(args).await })
            })??;
            to_json(MobileOAuthBrowserStart {
                session_id: started.session_id,
                authorization_url: started.authorization_url,
            })
        }
        "accounts_oauth_reauthorize_mobile" => {
            let args: BeginOAuthReauthorization = parse_args(payload)?;
            let core = host.core.clone();
            let started = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move { core.begin_oauth_reauthorization_mobile(args).await })
            })??;
            to_json(MobileOAuthBrowserStart {
                session_id: started.session_id,
                authorization_url: started.authorization_url,
            })
        }
        "accounts_oauth_deliver_callback" => {
            let args: DeliverOAuthCallbackArgs = parse_args(payload)?;
            host.core
                .deliver_oauth_mobile_callback(&args.session_id, &args.callback_url)?;
            Ok(json!({ "ok": true }))
        }
        "accounts_oauth_finish" => {
            let args: OAuthSessionRequest = parse_args(payload)?;
            let core = host.core.clone();
            let result = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move { core.finish_oauth_account(args).await })
            })??;
            to_json(result)
        }
        "accounts_oauth_reauthorize_finish" => {
            let args: OAuthSessionRequest = parse_args(payload)?;
            let core = host.core.clone();
            let account = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move { core.finish_oauth_reauthorization(args).await })
            })??;
            to_json(account)
        }
        "accounts_oauth_begin_device" => {
            let args: BeginOAuthAccount = parse_args(payload)?;
            let core = host.core.clone();
            let started = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move { core.begin_oauth_account_device(args).await })
            })??;
            to_json(MobileOAuthDeviceStart {
                session_id: started.session_id,
                verification_uri: started.verification_uri,
                verification_uri_complete: started.verification_uri_complete,
                user_code: started.user_code,
                expires_in_secs: started.expires_in_secs,
                interval_secs: started.interval_secs,
            })
        }
        "accounts_oauth_reauthorize_device" => {
            let args: BeginOAuthReauthorization = parse_args(payload)?;
            let core = host.core.clone();
            let started = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move { core.begin_oauth_reauthorization_device(args).await })
            })??;
            to_json(MobileOAuthDeviceStart {
                session_id: started.session_id,
                verification_uri: started.verification_uri,
                verification_uri_complete: started.verification_uri_complete,
                user_code: started.user_code,
                expires_in_secs: started.expires_in_secs,
                interval_secs: started.interval_secs,
            })
        }
        "accounts_oauth_poll" => {
            let args: OAuthSessionRequest = parse_args(payload)?;
            let core = host.core.clone();
            let polled = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move {
                    core.poll_finish_oauth_account(args, MOBILE_OAUTH_POLL_WAIT)
                        .await
                })
            })??;
            to_json(match polled {
                Some(result) => MobileOAuthPollOutcome::Complete { result },
                None => MobileOAuthPollOutcome::Pending,
            })
        }
        "accounts_oauth_reauthorize_poll" => {
            let args: OAuthSessionRequest = parse_args(payload)?;
            let core = host.core.clone();
            let polled = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move {
                    core.poll_finish_oauth_reauthorization(args, MOBILE_OAUTH_POLL_WAIT)
                        .await
                })
            })??;
            to_json(match polled {
                Some(account) => MobileOAuthReauthPollOutcome::Complete {
                    account: Box::new(account),
                },
                None => MobileOAuthReauthPollOutcome::Pending,
            })
        }
        "accounts_oauth_confirm_mailbox" => {
            let args: ConfirmOAuthMailbox = parse_args(payload)?;
            let core = host.core.clone();
            let result = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move { core.confirm_oauth_mailbox(args).await })
            })??;
            to_json(result)
        }
        "accounts_oauth_create" => {
            let args: CreateOAuthAccount = parse_args(payload)?;
            let core = host.core.clone();
            let account = crate::block_on_tokio(&host.runtime, move || {
                Box::pin(async move { core.create_oauth_account(args).await })
            })??;
            to_json(account)
        }
        "accounts_oauth_cancel" => {
            let args: OAuthSessionRequest = parse_args(payload)?;
            host.core.cancel_oauth_account(args)?;
            Ok(json!({ "ok": true }))
        }

        _ => Err(AppError::validation("command")),
    }
}

#[cfg(test)]
mod tests {
    use super::{encode_base64_standard, strip_windows_drive_uri_slash};

    #[test]
    fn encode_base64_standard_matches_rfc4648_vectors() {
        assert_eq!(encode_base64_standard(b""), "");
        assert_eq!(encode_base64_standard(b"f"), "Zg==");
        assert_eq!(encode_base64_standard(b"fo"), "Zm8=");
        assert_eq!(encode_base64_standard(b"foo"), "Zm9v");
        assert_eq!(encode_base64_standard(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64_standard(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64_standard(b"foobar"), "Zm9vYmFy");
    }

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
