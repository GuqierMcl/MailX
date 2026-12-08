//! Typed HTTP RPC dispatcher (`/api/v1/rpc/{command}`) for `mailx-server`.
//!
//! All host-agnostic domain commands delegate directly to `mailx-host-rpc`
//! under `RpcScope::Main`. Only server/web-specific commands (OAuth device
//! flow, isolated body token store, remote MCP settings, inline composer
//! tracking, web verification-code copy) are handled here.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use mailx_core::tools::{Audience, Grant};
use mailx_core::{
    ActionItemExportInput, ActionItemStatus, AiService, AppError, Assistant, BeginOAuthAccount,
    BeginOAuthReauthorization, ConfirmOAuthMailbox, CreateOAuthAccount, ErrorCode, MailxCore,
    OAuthSessionRequest, RemoteImagePolicy, SenderIdentity, SettingsChanged, SettingsPatch,
    SettingsSnapshot, SettingsStore, SignaturesState, StartupStatus, TemplatesState,
};
use mailx_host_rpc::{
    BatchIdArgs, EmptyArgs, HostRpcContext, RpcScope, WriteArgs, parse_args, to_json,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::state::AppState;
use crate::tenant_manager::UserRuntime;

struct ServerRpcContext<'a> {
    runtime: &'a Arc<UserRuntime>,
}

impl HostRpcContext for ServerRpcContext<'_> {
    fn core(&self) -> Result<MailxCore, AppError> {
        self.runtime.touch();
        Ok(self.runtime.core.clone())
    }

    fn run_core<T, F>(&self, op: F) -> impl Future<Output = Result<T, AppError>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&MailxCore) -> Result<T, AppError> + Send + 'static,
    {
        self.runtime.run_blocking(op)
    }

    fn run_settings<T, F>(&self, op: F) -> impl Future<Output = Result<T, AppError>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&SettingsStore) -> Result<T, AppError> + Send + 'static,
    {
        self.runtime.run_settings(op)
    }

    fn ai(&self) -> Result<Arc<AiService>, AppError> {
        self.runtime.touch();
        Ok(Arc::clone(&self.runtime.ai))
    }

    fn assistant(&self) -> Result<Assistant, AppError> {
        self.runtime.touch();
        self.runtime.assistant()
    }

    fn on_account_revoked(&self, account_id: &str) {
        self.runtime.body_store.revoke_account(account_id);
    }

    fn on_remote_images_revoked(&self) {
        self.runtime.body_store.revoke_remote_images();
    }

    fn on_settings_updated(&self, snapshot: &SettingsSnapshot, _prefetch_started: bool) {
        if let Ok(val) = serde_json::to_value(SettingsChanged {
            revision: snapshot.revision,
        }) {
            self.runtime.emit_sse("mailx://settings-changed", val);
        }
    }

    fn on_assistant_consent_changed(&self) {
        if let Some(snapshot) = self.runtime.settings_snapshot()
            && let Ok(val) = serde_json::to_value(SettingsChanged {
                revision: snapshot.revision,
            })
        {
            self.runtime.emit_sse("mailx://settings-changed", val);
        }
    }

    fn on_sender_blocked(&self, _address: &str) {
        self.runtime.body_store.revoke_remote_images();
    }

    fn on_identities_changed(&self, identities: &[SenderIdentity]) {
        if let Ok(val) = serde_json::to_value(identities) {
            self.runtime.emit_sse("mailx://identities-changed", val);
        }
    }

    fn on_signatures_changed(&self, state: &SignaturesState) {
        if let Ok(val) = serde_json::to_value(state) {
            self.runtime.emit_sse("mailx://signatures-changed", val);
        }
    }

    fn on_templates_changed(&self, state: &TemplatesState) {
        if let Ok(val) = serde_json::to_value(state) {
            self.runtime.emit_sse("mailx://templates-changed", val);
        }
    }
}

pub async fn apply_settings_patch(
    runtime: &Arc<UserRuntime>,
    patch: SettingsPatch,
) -> Result<SettingsSnapshot, AppError> {
    let ctx = ServerRpcContext { runtime };
    mailx_host_rpc::settings::apply_settings_patch(&ctx, patch).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareBodyArgs {
    email_id: String,
    #[serde(default)]
    load_remote_images: bool,
    #[serde(default)]
    translation: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BodyTokenArgs {
    email_id: String,
    document_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LinkRequestArgs {
    email_id: String,
    index: usize,
    document_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LinkOpenArgs {
    email_id: String,
    index: usize,
    document_token: String,
    request_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CopyVerificationArgs {
    email_id: String,
    recognition_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderIdArgs {
    provider_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActionExportArgs {
    input: ActionItemExportInput,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareDraftBodyArgs {
    draft_id: String,
    expected_revision: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InlineComposerArgs {
    #[serde(default)]
    draft_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EnabledArgs {
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AllowTrashArgs {
    allow_trash: bool,
}

fn emit_mcp_settings_and_status(
    state: &AppState,
    runtime: &Arc<UserRuntime>,
    snap: &SettingsSnapshot,
) -> Value {
    if let Ok(val) = serde_json::to_value(SettingsChanged {
        revision: snap.revision,
    }) {
        runtime.emit_sse("mailx://settings-changed", val);
    }
    let status = if state.config.remote_mcp_enabled && snap.settings.mcp.enabled {
        json!({ "state": "running", "clients": [] })
    } else {
        json!({ "state": "off" })
    };
    runtime.emit_sse("mailx://mcp-status-changed", status.clone());
    status
}

fn provider_help_url(provider_id: &str) -> Result<&'static str, AppError> {
    match provider_id {
        "qq" => Ok("https://help.mail.qq.com/detail/0/1087"),
        "139" => Ok("https://help.mail.10086.cn/statichtml/22/Content/1234606.html"),
        "icloud" => Ok("https://support.apple.com/en-us/102654"),
        "gmail" => Ok("https://support.google.com/accounts/answer/185833"),
        "sina" => Ok("https://help.sina.com.cn/comquestiondetail/view/1566/"),
        "feishu" => Ok("https://www.feishu.cn/hc/zh-CN/articles/902478147400"),
        "lark" => Ok(
            "https://www.larksuite.com/hc/en-US/articles/378111206512-log-in-to-lark-mail-through-a-third-party-email-client",
        ),
        "netease163" | "netease126" | "neteaseYeah" => Ok(
            "https://help.mail.163.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2a5feb28b66796d3b",
        ),
        _ => Err(AppError::validation("providerId")),
    }
}

pub async fn dispatch(
    state: &Arc<AppState>,
    runtime: &Arc<UserRuntime>,
    command: &str,
    payload: Value,
) -> Result<Value, AppError> {
    if mailx_host_rpc::is_shared_command(command) {
        let ctx = ServerRpcContext { runtime };
        return mailx_host_rpc::dispatch(&ctx, RpcScope::Main, command, payload).await;
    }

    match command {
        // --- Startup ---
        "app_get_startup_status" | "app_retry_startup" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(StartupStatus::Ready { revision: 1 })
        }

        // --- Provider Help & Device OAuth ---
        "accounts_open_provider_help" => {
            let args: ProviderIdArgs = parse_args(payload)?;
            let url = provider_help_url(&args.provider_id)?;
            to_json(json!({ "url": url }))
        }
        "accounts_oauth_begin" => {
            let args: WriteArgs<BeginOAuthAccount> = parse_args(payload)?;
            let started = runtime
                .core
                .begin_oauth_account_device(args.request)
                .await?;
            to_json(json!({
                "sessionId": started.session_id,
                "authorizationUrl": started.verification_uri_complete.as_deref().unwrap_or(&started.verification_uri),
                "deviceCode": {
                    "userCode": started.user_code,
                    "verificationUri": started.verification_uri,
                    "verificationUriComplete": started.verification_uri_complete,
                    "expiresInSecs": started.expires_in_secs,
                },
            }))
        }
        "accounts_oauth_reauthorize" => {
            let args: WriteArgs<BeginOAuthReauthorization> = parse_args(payload)?;
            let started = runtime
                .core
                .begin_oauth_reauthorization_device(args.request)
                .await?;
            to_json(json!({
                "sessionId": started.session_id,
                "authorizationUrl": started.verification_uri_complete.as_deref().unwrap_or(&started.verification_uri),
                "deviceCode": {
                    "userCode": started.user_code,
                    "verificationUri": started.verification_uri,
                    "verificationUriComplete": started.verification_uri_complete,
                    "expiresInSecs": started.expires_in_secs,
                },
            }))
        }
        "accounts_oauth_poll" => {
            let args: WriteArgs<OAuthSessionRequest> = parse_args(payload)?;
            match runtime
                .core
                .poll_finish_oauth_account(args.request, Duration::from_secs(15))
                .await?
            {
                Some(result) => to_json(json!({ "status": "complete", "result": result })),
                None => to_json(json!({ "status": "pending" })),
            }
        }
        "accounts_oauth_reauthorize_poll" => {
            let args: WriteArgs<OAuthSessionRequest> = parse_args(payload)?;
            match runtime
                .core
                .poll_finish_oauth_reauthorization(args.request, Duration::from_secs(15))
                .await?
            {
                Some(result) => to_json(json!({ "status": "complete", "result": result })),
                None => to_json(json!({ "status": "pending" })),
            }
        }
        "accounts_oauth_finish" => {
            let args: WriteArgs<OAuthSessionRequest> = parse_args(payload)?;
            to_json(runtime.core.finish_oauth_account(args.request).await?)
        }
        "accounts_oauth_confirm_mailbox" => {
            let args: WriteArgs<ConfirmOAuthMailbox> = parse_args(payload)?;
            to_json(runtime.core.confirm_oauth_mailbox(args.request).await?)
        }
        "accounts_oauth_create" => {
            let args: WriteArgs<CreateOAuthAccount> = parse_args(payload)?;
            to_json(runtime.core.create_oauth_account(args.request).await?)
        }
        "accounts_oauth_reauthorize_finish" => {
            let args: WriteArgs<OAuthSessionRequest> = parse_args(payload)?;
            to_json(
                runtime
                    .core
                    .finish_oauth_reauthorization(args.request)
                    .await?,
            )
        }
        "accounts_oauth_cancel" => {
            let args: WriteArgs<OAuthSessionRequest> = parse_args(payload)?;
            runtime.core.cancel_oauth_account(args.request)?;
            Ok(Value::Null)
        }

        // --- Isolated Body Sandbox & Bound Links ---
        "emails_prepare_body" => {
            let args: PrepareBodyArgs = parse_args(payload)?;
            let settings = runtime.run_settings(|s| s.get()).await?.settings;
            let policy = settings.security.remote_images;
            let allow = match policy {
                RemoteImagePolicy::Automatic => true,
                RemoteImagePolicy::Ask => args.load_remote_images,
                RemoteImagePolicy::Never => false,
            };
            let explicit = policy == RemoteImagePolicy::Ask && args.load_remote_images;
            let translation = args
                .translation
                .map(|target| (target, settings.translation.include_quotes));
            to_json(
                runtime
                    .body_store
                    .prepare_email(&runtime.core, args.email_id, allow, explicit, translation)
                    .await?,
            )
        }
        "drafts_prepare_body" => {
            let args: PrepareDraftBodyArgs = parse_args(payload)?;
            to_json(
                runtime
                    .body_store
                    .prepare_draft(&runtime.core, args.draft_id, args.expected_revision)
                    .await?,
            )
        }
        "emails_release_body" => {
            let args: BodyTokenArgs = parse_args(payload)?;
            runtime
                .body_store
                .release(&args.email_id, &args.document_token)?;
            Ok(Value::Null)
        }
        "emails_body_delivered" => {
            let args: BodyTokenArgs = parse_args(payload)?;
            to_json(
                runtime
                    .body_store
                    .body_delivered(&args.email_id, &args.document_token)?,
            )
        }
        "emails_image_status" => {
            let args: BodyTokenArgs = parse_args(payload)?;
            let policy = runtime
                .run_settings(|s| s.get())
                .await?
                .settings
                .security
                .remote_images;
            to_json(
                runtime
                    .body_store
                    .image_status(&runtime.core, &args.email_id, &args.document_token, policy)
                    .await?,
            )
        }
        "emails_retry_images" => {
            let args: BodyTokenArgs = parse_args(payload)?;
            let policy = runtime
                .run_settings(|s| s.get())
                .await?
                .settings
                .security
                .remote_images;
            to_json(
                runtime
                    .body_store
                    .retry_images(&runtime.core, &args.email_id, &args.document_token, policy)
                    .await?,
            )
        }
        "emails_body_links" => {
            let args: BodyTokenArgs = parse_args(payload)?;
            to_json(
                runtime
                    .body_store
                    .list_links(&runtime.core, args.email_id, args.document_token)
                    .await?,
            )
        }
        "links_request" => {
            let args: LinkRequestArgs = parse_args(payload)?;
            let event = runtime
                .body_store
                .request_link(
                    &runtime.core,
                    args.email_id,
                    args.index,
                    args.document_token,
                )
                .await?;
            if let Ok(val) = serde_json::to_value(&event) {
                runtime.emit_sse("mailx://link-request", val);
            }
            Ok(Value::Null)
        }
        "links_open" => {
            let args: LinkOpenArgs = parse_args(payload)?;
            let url = runtime
                .body_store
                .confirm_link(
                    &runtime.core,
                    args.email_id,
                    args.index,
                    args.document_token,
                    args.request_id,
                )
                .await?;
            to_json(json!({ "url": url }))
        }

        // --- Web Verification Code Copy & Undo ---
        "emails_copy_verification_code" => {
            let args: CopyVerificationArgs = parse_args(payload)?;
            let trash_after = runtime
                .run_settings(|s| s.get())
                .await
                .is_ok_and(|snap| snap.settings.mail.trash_verification_mail_after_copy);
            let outcome = runtime
                .run_blocking(move |c| {
                    c.copy_verification_code(
                        &args.email_id,
                        &args.recognition_id,
                        trash_after,
                        |_code| Ok(()),
                    )
                })
                .await?;
            to_json(outcome)
        }
        "emails_undo_verification_code_delete" => {
            let args: BatchIdArgs = parse_args(payload)?;
            runtime
                .run_blocking(move |c| c.undo_delete(&args.batch_id))
                .await?;
            Ok(Value::Null)
        }

        // --- Web Document Action Items ---
        "mail_list_document_actions" => {
            let args: BodyTokenArgs = parse_args(payload)?;
            let mut listed = runtime
                .body_store
                .list_document_actions(&args.email_id, &args.document_token)?;
            if !listed.items.is_empty()
                && let Ok(states) = runtime.core.email_action_states(args.email_id).await
            {
                for item in &mut listed.items {
                    if let Some(status) = states.get(&item.id) {
                        item.status = *status;
                    }
                }
            }
            to_json(listed)
        }
        "mail_copy_action_item_text" => {
            let args: ActionExportArgs = parse_args(payload)?;
            let text = MailxCore::format_action_item_task_text(&args.input)?;
            let _ = runtime
                .core
                .set_action_item_status(
                    args.input.email_id,
                    args.input.item_id,
                    ActionItemStatus::Added,
                )
                .await;
            to_json(json!({ "text": text }))
        }

        // --- Inline Composer State ---
        "composer_set_inline" => {
            let args: InlineComposerArgs = parse_args(payload)?;
            let parsed = match args.draft_id {
                Some(raw) => {
                    Some(Uuid::parse_str(&raw).map_err(|_| AppError::validation("draftId"))?)
                }
                None => None,
            };
            runtime.set_inline_draft(parsed);
            Ok(Value::Null)
        }

        // --- Remote MCP Status & Toggle ---
        "mcp_get_status" => {
            let _: EmptyArgs = parse_args(payload)?;
            let enabled = state.config.remote_mcp_enabled && runtime.mcp_enabled();
            if enabled {
                to_json(json!({ "state": "running", "clients": [] }))
            } else {
                to_json(json!({ "state": "off" }))
            }
        }
        "mcp_set_enabled" => {
            let args: EnabledArgs = parse_args(payload)?;
            let enabled = args.enabled;
            let snap = runtime
                .run_settings(move |store| store.set_mcp_enabled(enabled))
                .await?;
            Ok(emit_mcp_settings_and_status(state, runtime, &snap))
        }
        "mcp_set_allow_trash" => {
            let args: AllowTrashArgs = parse_args(payload)?;
            let allow_trash = args.allow_trash;
            let snap = runtime
                .run_settings(move |store| store.set_mcp_allow_trash(allow_trash))
                .await?;
            Ok(emit_mcp_settings_and_status(state, runtime, &snap))
        }
        "mcp_client_config" => {
            let endpoint = format!("{}/mcp", state.config.public_origin);
            to_json(json!({
                "command": "npx",
                "args": ["-y", "mcp-remote", endpoint.clone()],
                "display": {
                    "command": endpoint,
                    "discovery": "Authorization: Bearer <mcp_token>"
                }
            }))
        }
        "mcp_diagnose" => {
            let enabled = state.config.remote_mcp_enabled && runtime.mcp_enabled();
            if !enabled {
                return to_json(json!({ "ok": false, "code": "disabled" }));
            }
            let grant = Grant::remote_mcp_for(runtime.mcp_allow_trash());
            let tool_count = runtime
                .tools
                .list(Audience::Mcp)
                .into_iter()
                .filter(|d| d.required_actions.iter().all(|a| grant.allows(*a)))
                .count();
            to_json(json!({
                "ok": true,
                "code": "ready",
                "toolCount": tool_count,
            }))
        }
        _ => Err(AppError::new(ErrorCode::Unsupported)),
    }
}
