//! Typed HTTP RPC dispatcher (`/api/v1/rpc/{command}`) for `mailx-server`.
//!
//! All host-agnostic domain commands delegate directly to `mailx-host-rpc`
//! under `RpcScope::Main`. Only server/web-specific commands (OAuth device
//! flow, isolated body token store, remote MCP settings, inline composer
//! tracking, web verification-code copy) are handled here.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use mailx_core::{
    AiService, AppError, AppSettings, Assistant, BeginOAuthAccount, BeginOAuthReauthorization,
    ConfirmOAuthMailbox, CreateOAuthAccount, ErrorCode, MailxCore, OAuthSessionRequest,
    RemoteImagePolicy, SenderIdentity, SettingsChanged, SettingsPatch, SettingsSnapshot,
    SettingsStore, SignaturesState, TemplatesState,
};
use mailx_host_rpc::{
    BatchIdArgs, EmptyArgs, HostRpcContext, RpcScope, WriteArgs, parse_args, to_json,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::instance_runtime::InstanceRuntime;
use crate::mcp_http::ToolSetting;
use crate::state::RequestError;

struct ServerRpcContext<'a> {
    runtime: &'a Arc<InstanceRuntime>,
}

impl HostRpcContext for ServerRpcContext<'_> {
    fn core(&self) -> Result<MailxCore, AppError> {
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

    fn patch_settings(
        &self,
        patch: SettingsPatch,
    ) -> impl Future<Output = Result<(AppSettings, SettingsSnapshot), AppError>> + Send {
        let notifications = self.runtime.notifications.clone();
        self.runtime.run_settings(move |store| {
            if patch.notifications.is_none() {
                return store.patch_with_previous_settings(patch);
            }
            notifications.write_settings(store, |store| store.patch_with_previous_settings(patch))
        })
    }

    fn ai(&self) -> Result<Arc<AiService>, AppError> {
        Ok(Arc::clone(&self.runtime.ai))
    }

    fn assistant(&self) -> Result<Assistant, AppError> {
        self.runtime.assistant()
    }

    fn on_account_revoked(&self, account_id: &str) {
        self.runtime.notifications.invalidate(account_id);
        self.runtime.body_store.revoke_account(account_id);
    }

    fn on_remote_images_revoked(&self) {
        self.runtime.body_store.revoke_remote_images();
    }

    fn on_settings_updated(&self, snapshot: &SettingsSnapshot) {
        self.runtime.notifications.settings_changed(snapshot);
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareBodyArgs {
    email_id: String,
    move_batch: Option<mailx_core::MoveBatchKey>,
    #[serde(default)]
    load_remote_images: bool,
    #[serde(default)]
    translation: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrintEmailsArgs {
    items: Vec<mailx_core::mail::print::PrintEmailItemRequest>,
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
struct PrepareDraftBodyArgs {
    draft_id: String,
    expected_revision: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InlineComposerArgs {
    editor_id: String,
    sequence: std::num::NonZeroU64,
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadHtmlArgs {
    read_html: bool,
}

// Both Web flows call this after the browser reports a successful clipboard write.
pub(super) async fn complete_verification_copy(
    runtime: &Arc<InstanceRuntime>,
    email_id: String,
    recognition_id: String,
) -> Result<Value, AppError> {
    let policy = runtime
        .run_settings(|s| s.get())
        .await
        .map(|snap| mailx_core::VerificationCodeCopyPolicy {
            mark_read_after_copy: snap.settings.mail.mark_verification_mail_read_after_copy,
            trash_after_copy: snap.settings.mail.trash_verification_mail_after_copy,
        })
        .unwrap_or_default();
    let outcome =
        runtime
            .run_blocking(move |c| {
                c.copy_verification_code_with_options(&email_id, &recognition_id, policy, |_code| {
                    Ok(())
                })
            })
            .await?;
    to_json(outcome)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MaxConnectionsArgs {
    max_connections: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExcludedAccountsArgs {
    excluded_accounts: Vec<String>,
}

async fn update_mcp_tools(
    session: crate::body_server::BodySession<'_>,
    runtime: &Arc<InstanceRuntime>,
    change: ToolSetting,
) -> Result<Value, RequestError> {
    let hash = session.hash.to_owned();
    let access = session.access.clone();
    let sessions = session.state.mcp_sessions.clone();
    let runtime = Arc::clone(runtime);
    session
        .state
        .run_auth(move |auth| {
            auth.with_active_session(&hash, |_| {
                let current = auth.settings();
                if current.values.access != access {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                sessions.set_tool_setting(&runtime, auth, change)
            })
        })
        .await
        .map_err(RequestError::Auth)?
        .ok_or(RequestError::Auth(crate::auth::AuthError::Unauthenticated))?
        .map_err(RequestError::App)
}

pub(crate) async fn dispatch(
    runtime: &Arc<InstanceRuntime>,
    body_session: crate::body_server::BodySession<'_>,
    command: &str,
    payload: Value,
) -> Result<Value, RequestError> {
    if mailx_host_rpc::is_shared_command(command) {
        let ctx = ServerRpcContext { runtime };
        return mailx_host_rpc::dispatch(&ctx, RpcScope::Main, command, payload)
            .await
            .map_err(Into::into);
    }

    let state = body_session.state;
    match command {
        // --- Provider Help & Device OAuth ---
        "accounts_open_provider_help" => {
            let args: ProviderIdArgs = parse_args(payload)?;
            let url = mailx_core::provider_help_url(&args.provider_id)?;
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
            if let Some(batch) = args.move_batch {
                if args.load_remote_images || args.translation.is_some() {
                    return Err(AppError::validation("request").into());
                }
                let original = mailx_core::MoveOriginal { email_id: args.email_id, batch };
                let prepared = runtime.body_store.prepare_move(body_session, &runtime.core, original).await?;
                return to_json(prepared).map_err(Into::into);
            }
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
            let prepared = runtime
                .body_store
                .prepare_email(
                    body_session,
                    &runtime.core,
                    args.email_id.clone(),
                    allow,
                    explicit,
                    translation,
                )
                .await?;
            runtime.request_neighbor_prefetch(args.email_id);
            to_json(prepared)
        }
        "emails_print" => {
            let args: PrintEmailsArgs = parse_args(payload)?;
            let snapshot = runtime.run_settings(|s| s.get()).await?;
            let policy = snapshot.settings.security.remote_images;
            let include_quotes = snapshot.settings.translation.include_quotes;
            let prepared = runtime
                .body_store
                .prepare_print(
                    body_session,
                    &runtime.core,
                    crate::body_server::PreparePrintOptions {
                        items: &args.items,
                        policy,
                        include_quotes,
                        appearance: &snapshot.settings.appearance,
                        locale: snapshot.effective_locale,
                        body_origin: &state.config.body_origin,
                    },
                )
                .await?;
            to_json(prepared)
        }
        "drafts_prepare_body" => {
            let args: PrepareDraftBodyArgs = parse_args(payload)?;
            to_json(
                runtime
                    .body_store
                    .prepare_draft(
                        body_session,
                        &runtime.core,
                        args.draft_id,
                        args.expected_revision,
                    )
                    .await?,
            )
        }
        // Decrypted OpenPGP HTML for the isolated body view; the binding stays
        // in this user's token store (docs/architecture/openpgp.md).
        "openpgp_prepare_body" => {
            let args: mailx_host_rpc::EmailIdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .body_store
                    .prepare_openpgp(
                        body_session,
                        &runtime.core,
                        args.email_id,
                    )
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
                    .retry_images(body_session, &runtime.core, args.email_id, args.document_token, policy)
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
            complete_verification_copy(runtime, args.email_id, args.recognition_id).await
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

        // --- Inline Composer State ---
        "composer_set_inline" => {
            let args: InlineComposerArgs = parse_args(payload)?;
            let editor = Uuid::parse_str(&args.editor_id)
                .map_err(|_| AppError::validation("editorId"))?;
            let draft = args.draft_id.as_deref().map(Uuid::parse_str).transpose()
                .map_err(|_| AppError::validation("draftId"))?;
            runtime.set_inline_draft(editor, args.sequence.get(), draft);
            Ok(Value::Null)
        }

        // --- Remote MCP Status & Toggle ---
        "mcp_get_status" => {
            let _: EmptyArgs = parse_args(payload)?;
            Ok(crate::mcp_http::status(
                runtime,
                &state.mcp_sessions,
                state.settings().values.remote_mcp.enabled(),
            ))
        }
        "mcp_set_enabled" => {
            let args: EnabledArgs = parse_args(payload)?;
            return update_mcp_tools(body_session, runtime, ToolSetting::Enabled(args.enabled)).await;
        }
        "mcp_set_allow_trash" => {
            let args: AllowTrashArgs = parse_args(payload)?;
            return update_mcp_tools(body_session, runtime, ToolSetting::AllowTrash(args.allow_trash)).await;
        }
        "mcp_set_read_html" => {
            let args: ReadHtmlArgs = parse_args(payload)?;
            return update_mcp_tools(body_session, runtime, ToolSetting::ReadHtml(args.read_html)).await;
        }
        "mcp_set_max_connections" => {
            let args: MaxConnectionsArgs = parse_args(payload)?;
            return update_mcp_tools(
                body_session,
                runtime,
                ToolSetting::MaxConnections(args.max_connections),
            )
            .await;
        }
        "mcp_set_excluded_accounts" => {
            let args: ExcludedAccountsArgs = parse_args(payload)?;
            return update_mcp_tools(
                body_session,
                runtime,
                ToolSetting::ExcludedAccounts(args.excluded_accounts),
            )
            .await;
        }
        "mcp_get_activity" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.mcp_activity.snapshot())
        }
        "mcp_client_config" => {
            let endpoint = state.mcp_resource();
            to_json(json!({
                "command": "npx",
                "args": ["-y", "mcp-remote", endpoint.clone()],
                "display": {
                    "command": endpoint,
                    "discovery": "Authorization: Bearer <mcp_token>"
                }
            }))
        }

        _ => Err(AppError::new(ErrorCode::Unsupported)),
    }.map_err(Into::into)
}
