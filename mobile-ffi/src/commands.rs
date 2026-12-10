//! Command dispatcher bridging mobile JSON-RPC invocations onto `mailx-host-rpc`
//! and mobile-specific host services (`MobileBodyProtocol`, host status, activity,
//! and clipboard-returning verification-code copy).

use std::future::Future;
use std::sync::Arc;

use mailx_core::{
    Activity, AiService, AppError, Assistant, ErrorCode, MailxCore, SettingsStore,
    VerificationCodeCopyOutcome,
};
use mailx_host_rpc::{BatchIdArgs, EmptyArgs, HostRpcContext, RpcScope, parse_args, to_json};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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
