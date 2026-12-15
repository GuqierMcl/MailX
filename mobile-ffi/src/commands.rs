//! Command dispatcher bridging mobile JSON-RPC invocations onto `mailx-host-rpc`
//! and mobile-specific host services (`MobileBodyProtocol`, host status, activity,
//! and clipboard-returning verification-code copy).

use std::future::Future;
use std::sync::Arc;

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use mailx_core::{
    Activity, AiService, AppError, Assistant, ErrorCode, MailxCore, SettingsStore,
    VerificationCodeCopyOutcome,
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

        // Verification code copy (returns `{ code, outcome }` for native clipboard write)
        "emails_copy_verification_code" => {
            let args: VerificationCodeCopyArgs = parse_args(payload)?;
            let trash_after = match args.trash_after_copy {
                Some(flag) => flag,
                None => host
                    .settings
                    .get()
                    .is_ok_and(|snap| snap.settings.mail.trash_verification_mail_after_copy),
            };
            let mut copied = String::new();
            let outcome = host.core.copy_verification_code(
                &args.email_id,
                &args.recognition_id,
                trash_after,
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
