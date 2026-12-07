//! Complete typed RPC dispatcher (`/api/v1/rpc/{command}`) covering all `MailxClient` operations
//! with strict per-user `UserRuntime` scoping and `#[serde(deny_unknown_fields)]` validation.

use std::sync::Arc;
use std::time::Duration;

use mailx_core::AppError;
use mailx_core::secrets::SecretValue;
use mailx_core::tools::{Audience, Grant};
use mailx_core::{
    ActionItemExportInput, ActionItemStatus, AiModelRef, AiModelSource, ApplyDraftSignatureRequest,
    ApplyDraftTemplateRequest, BackfillControlAction, BeginOAuthAccount, BeginOAuthReauthorization,
    Caller, CancelConnectionVerification, CancelDraftVerification, ComposeTask,
    ConfirmOAuthMailbox, CreateAccountRequest, CreateDraftFromRequest, CreateDraftRequest,
    CreateOAuthAccount, DiscoverEwsSettings, EmailListQuery, ErrorCode, FlagChange,
    IdentitySmtpTarget, LOCAL_SENT_PREFIX, MailChangeSource, MailOverviewQuery, MailxCore,
    MarkReadScope, MessageFlag, OAuthSessionRequest, QueueSendRequest, RemoteImagePolicy,
    RemoveAccountRequest, RemoveAttachmentRequest, ResolveUnknownRequest, RunKind,
    SaveAiConnection, SaveIdentityRequest, SaveIdentitySmtpRequest, SavePrimaryIdentityRequest,
    SaveSignatureRequest, SaveTemplateFromDraftRequest, SaveTemplateRequest,
    SetAccountSignatureRequest, SetAccountTemplateRequest, SetDefaultIdentityRequest,
    SetDefaultSignatureRequest, SetDefaultTemplateRequest, SettingsChanged, SettingsPatch,
    SettingsSnapshot, StartupStatus, UnknownResolution, UpdateConnectionRequest,
    UpdateDraftRequest, UpdateProfileRequest, VerifyAccountConnection, VerifyDraftConnection,
    VerifyIdentitySmtp,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::state::AppState;
use crate::tenant_manager::UserRuntime;

fn parse_args<T: DeserializeOwned>(value: Value) -> Result<T, AppError> {
    serde_json::from_value(value).map_err(|_| AppError::validation("request"))
}

fn to_json<T: Serialize>(value: T) -> Result<Value, AppError> {
    serde_json::to_value(value).map_err(|_| AppError::new(ErrorCode::Internal))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs<T> {
    request: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AccountIdArgs {
    account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EmailIdArgs {
    email_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmailListArgs {
    query: EmailListQuery,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmailOverviewArgs {
    query: MailOverviewQuery,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestPreviewsArgs {
    email_ids: Vec<String>,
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

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum FlagName {
    Read,
    Starred,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum FlagOutcome {
    Unchanged,
    Queued,
    LocalOnly,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetFlagArgs {
    email_id: String,
    flag: FlagName,
    wanted: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetFlagsArgs {
    email_ids: Vec<String>,
    flag: FlagName,
    wanted: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeleteEmailsArgs {
    email_ids: Vec<String>,
    confirmed_permanent: bool,
    #[serde(default)]
    partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MoveEmailsArgs {
    email_ids: Vec<String>,
    target_folder_id: String,
    #[serde(default)]
    partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BatchIdArgs {
    batch_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ArchiveEmailsArgs {
    email_ids: Vec<String>,
    #[serde(default)]
    partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UndoArchiveArgs {
    undo_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SuggestContactsArgs {
    query: String,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetContactAggregationArgs {
    address: String,
    aggregated: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AvatarArgs {
    account_id: String,
    address: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FolderLoadOlderArgs {
    folder_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MarkScopeReadArgs {
    scope: MarkReadScope,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SnoozeEmailsArgs {
    email_ids: Vec<String>,
    snoozed_until: String,
    #[serde(default)]
    partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UnsnoozeEmailsArgs {
    email_ids: Vec<String>,
    #[serde(default)]
    partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UndoSnoozeArgs {
    undo_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AcknowledgeSnoozeArgs {
    email_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateLocalFolderArgs {
    name: String,
    #[serde(default)]
    parent_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RenameLocalFolderArgs {
    folder_id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FolderIdArgs {
    folder_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SaveToLocalArgs {
    email_ids: Vec<String>,
    target_folder_id: String,
    #[serde(default)]
    delete_original: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackfillControlArgs {
    account_id: String,
    action: BackfillControlAction,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VerificationStatusArgs {
    email_id: String,
    allow_fetch: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CopyVerificationArgs {
    email_id: String,
    recognition_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TranslateArgs {
    email_id: String,
    #[serde(default)]
    target_language: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetTranslationKeyArgs {
    provider: mailx_core::settings::TranslationProviderId,
    key: SecretValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveTranslationKeyArgs {
    provider: mailx_core::settings::TranslationProviderId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretPasswordArgs {
    password: SecretValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AiDefaultModelArgs {
    model: Option<AiModelRef>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AiRouteArgs {
    route: mailx_core::settings::ServiceRoute,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AiCatalogArgs {
    refresh: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AiListModelsArgs {
    connection_id: String,
    source: AiModelSource,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AiTestArgs {
    connection_id: String,
    model_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderIdArgs {
    provider_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetActionStatusArgs {
    email_id: String,
    item_id: String,
    status: ActionItemStatus,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActionExportArgs {
    input: ActionItemExportInput,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AssistantEmailActionsArgs {
    email_id: String,
    #[serde(default)]
    time_zone: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunIdArgs {
    run_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AssistantRespondArgs {
    run_id: String,
    request_id: String,
    approved: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AssistantListArgs {
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConversationIdArgs {
    conversation_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ComposeAssistReq {
    draft_id: String,
    task: ComposeTask,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DraftListArgs {
    #[serde(default)]
    account_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareDraftBodyArgs {
    draft_id: String,
    expected_revision: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DismissIdentityArgs {
    account_id: String,
    address: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OutboxListArgs {
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    include_all: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OutboxResolveArgs {
    id: String,
    choice: UnknownResolution,
    client_mutation_id: String,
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

pub async fn apply_settings_patch(
    runtime: &Arc<UserRuntime>,
    patch: SettingsPatch,
) -> Result<SettingsSnapshot, AppError> {
    let changes_security = patch.security.is_some();
    let changes_mail = patch.mail.is_some();
    let snapshot = runtime
        .run_settings(move |store| store.patch(patch))
        .await?;
    if changes_security && snapshot.settings.security.remote_images != RemoteImagePolicy::Automatic
    {
        runtime.body_store.revoke_remote_images();
    }
    if changes_mail {
        let sync_window = snapshot.settings.mail.sync_window;
        let mark_read_on_archive_or_delete = snapshot.settings.mail.mark_read_on_archive_or_delete;
        let _ = runtime
            .run_blocking(move |core| {
                core.set_mark_read_on_archive_or_delete(mark_read_on_archive_or_delete);
                core.set_sync_window(sync_window).map(|_| ())
            })
            .await;
    }
    if let Ok(val) = serde_json::to_value(SettingsChanged {
        revision: snapshot.revision,
    }) {
        runtime.emit_sse("mailx://settings-changed", val);
    }
    Ok(snapshot)
}

async fn translation_inputs(
    runtime: &Arc<UserRuntime>,
) -> Result<(mailx_core::settings::TranslationSettings, String), AppError> {
    let snapshot = runtime.run_settings(|store| store.get()).await?;
    let language = serde_json::to_value(snapshot.effective_locale)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
    Ok((snapshot.settings.translation, language))
}

async fn translation_ai_target(
    runtime: &Arc<UserRuntime>,
    settings: &mailx_core::settings::TranslationSettings,
) -> Result<Option<mailx_core::AiModelTarget>, AppError> {
    if settings.provider != Some(mailx_core::settings::TranslationProviderId::Ai) {
        return Ok(None);
    }
    match runtime.ai.translation_target().await {
        Ok(target) => Ok(Some(target)),
        Err(err) if err.code == ErrorCode::AiNotConfigured => {
            Err(AppError::new(ErrorCode::TranslationNotConfigured))
        }
        Err(err) => Err(err),
    }
}

async fn translation_ai_binding(
    runtime: &Arc<UserRuntime>,
    settings: &mailx_core::settings::TranslationSettings,
) -> Result<Option<mailx_core::settings::AiConsent>, AppError> {
    if settings.provider != Some(mailx_core::settings::TranslationProviderId::Ai) {
        return Ok(None);
    }
    runtime.ai.translation_binding().await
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
    match command {
        // --- Startup & Settings ---
        "app_get_startup_status" | "app_retry_startup" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(StartupStatus::Ready { revision: 1 })
        }
        "settings_get" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.run_settings(|s| s.get()).await?)
        }
        "settings_update" => {
            let args: WriteArgs<SettingsPatch> = parse_args(payload)?;
            to_json(apply_settings_patch(runtime, args.request).await?)
        }
        "settings_pick_download_directory" => Ok(Value::Null),
        "settings_clear_download_directory" => {
            let snap = runtime
                .run_settings(|s| s.set_download_directory(None))
                .await?;
            to_json(snap)
        }
        "autostart_get" => to_json(json!({ "enabled": false, "available": false })),
        "autostart_set" => {
            let _: EnabledArgs = parse_args(payload)?;
            to_json(json!({ "enabled": false, "available": false }))
        }
        "notifications_test" | "notifications_preview_sound" | "diagnostics_report_ui_failure" => {
            Ok(Value::Null)
        }

        // --- Accounts & OAuth ---
        "accounts_list" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.run_blocking(|c| c.accounts_list()).await?)
        }
        "accounts_get" => {
            let args: AccountIdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.get_account(&args.account_id))
                    .await?,
            )
        }
        "accounts_create" => {
            let args: WriteArgs<CreateAccountRequest> = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.create_account(args.request))
                    .await?,
            )
        }
        "accounts_remove" => {
            let args: WriteArgs<RemoveAccountRequest> = parse_args(payload)?;
            let removed = runtime
                .run_blocking(move |c| c.remove_account(args.request))
                .await?;
            runtime.body_store.revoke_account(&removed.account_id);
            to_json(removed)
        }
        "accounts_update_connection" => {
            let args: WriteArgs<UpdateConnectionRequest> = parse_args(payload)?;
            let account = runtime
                .run_blocking(move |c| c.update_account_connection(args.request))
                .await?;
            runtime.body_store.revoke_account(&account.id);
            to_json(account)
        }
        "accounts_update_profile" => {
            let args: WriteArgs<UpdateProfileRequest> = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.update_account_profile(args.request))
                    .await?,
            )
        }
        "accounts_verify_connection" => {
            let args: WriteArgs<VerifyAccountConnection> = parse_args(payload)?;
            to_json(runtime.core.verify_account_connection(args.request).await?)
        }
        "accounts_cancel_verification" => {
            let args: WriteArgs<CancelConnectionVerification> = parse_args(payload)?;
            runtime
                .core
                .cancel_account_connection_verification(args.request)?;
            Ok(Value::Null)
        }
        "accounts_verify_draft_connection" => {
            let args: WriteArgs<VerifyDraftConnection> = parse_args(payload)?;
            to_json(runtime.core.verify_draft_connection(args.request).await?)
        }
        "accounts_cancel_draft_verification" => {
            let args: WriteArgs<CancelDraftVerification> = parse_args(payload)?;
            runtime.core.cancel_draft_verification(args.request)?;
            Ok(Value::Null)
        }
        "accounts_discover_ews_settings" => {
            let args: WriteArgs<DiscoverEwsSettings> = parse_args(payload)?;
            to_json(runtime.core.discover_ews_settings(args.request).await?)
        }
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

        // --- Folders, Sync, Emails & Body Sandbox ---
        "folders_list" => {
            let args: AccountIdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.mail_folders(&args.account_id))
                    .await?,
            )
        }
        "folders_create_local" => {
            let args: CreateLocalFolderArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| {
                        c.create_local_folder(&args.name, args.parent_id.as_deref())
                    })
                    .await?,
            )
        }
        "folders_rename_local" => {
            let args: RenameLocalFolderArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.rename_local_folder(&args.folder_id, &args.name))
                    .await?,
            )
        }
        "folders_delete_local" => {
            let args: FolderIdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.delete_local_folder(&args.folder_id))
                    .await?,
            )
        }
        "emails_save_to_local" => {
            let args: SaveToLocalArgs = parse_args(payload)?;
            to_json(
                runtime
                    .core
                    .save_emails_to_local(
                        &args.email_ids,
                        &args.target_folder_id,
                        args.delete_original,
                    )
                    .await?,
            )
        }
        "local_import_undo" => {
            let args: BatchIdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.undo_local_import(&args.batch_id))
                    .await?,
            )
        }
        "sync_states" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.run_blocking(|c| Ok(c.sync_states())).await?)
        }
        "sync_refresh" => {
            let args: AccountIdArgs = parse_args(payload)?;
            runtime
                .run_blocking(move |c| c.accounts_refresh_sync(&args.account_id))
                .await?;
            Ok(Value::Null)
        }
        "sync_backfill_tasks" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.run_blocking(|c| c.backfill_tasks()).await?)
        }
        "sync_load_older_folder" => {
            let args: FolderLoadOlderArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.load_older_folder(&args.folder_id))
                    .await?,
            )
        }
        "sync_control_backfill" => {
            let args: BackfillControlArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.control_backfill(&args.account_id, args.action))
                    .await?,
            )
        }
        "emails_list" => {
            let args: EmailListArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.list_emails(&args.query))
                    .await?,
            )
        }
        "emails_overview" => {
            let args: EmailOverviewArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.mail_overview(&args.query))
                    .await?,
            )
        }
        "emails_get" => {
            let args: EmailIdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.get_email(&args.email_id))
                    .await?,
            )
        }
        "emails_get_conversation" => {
            let args: EmailIdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.mail_conversation(&args.email_id))
                    .await?,
            )
        }
        "emails_fetch_body" => {
            let args: EmailIdArgs = parse_args(payload)?;
            to_json(runtime.core.fetch_body(args.email_id).await?)
        }
        "emails_request_previews" => {
            let args: RequestPreviewsArgs = parse_args(payload)?;
            runtime.core.request_previews(args.email_ids);
            Ok(Value::Null)
        }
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
        "emails_set_flag" => {
            let args: SetFlagArgs = parse_args(payload)?;
            let outcome = runtime
                .run_blocking(move |c| {
                    let flag = match args.flag {
                        FlagName::Read => MessageFlag::Read,
                        FlagName::Starred => MessageFlag::Starred,
                    };
                    Ok(
                        match c.set_message_flag(&args.email_id, flag, args.wanted)? {
                            FlagChange::Unchanged => FlagOutcome::Unchanged,
                            FlagChange::Queued => FlagOutcome::Queued,
                            FlagChange::LocalOnly => FlagOutcome::LocalOnly,
                        },
                    )
                })
                .await?;
            to_json(outcome)
        }
        "emails_set_flags" => {
            let args: SetFlagsArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| {
                        let flag = match args.flag {
                            FlagName::Read => MessageFlag::Read,
                            FlagName::Starred => MessageFlag::Starred,
                        };
                        c.set_emails_flag(&args.email_ids, flag, args.wanted)
                    })
                    .await?,
            )
        }
        "emails_delete" => {
            let args: DeleteEmailsArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| {
                        c.delete_emails_partial(
                            &args.email_ids,
                            args.confirmed_permanent,
                            args.partial,
                        )
                    })
                    .await?,
            )
        }
        "emails_undo_delete" => {
            let args: BatchIdArgs = parse_args(payload)?;
            runtime
                .run_blocking(move |c| c.undo_delete(&args.batch_id))
                .await?;
            Ok(Value::Null)
        }
        "emails_move" => {
            let args: MoveEmailsArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| {
                        c.move_emails(&args.email_ids, &args.target_folder_id, args.partial)
                    })
                    .await?,
            )
        }
        "emails_undo_move" => {
            let args: BatchIdArgs = parse_args(payload)?;
            runtime
                .run_blocking(move |c| c.undo_move(&args.batch_id))
                .await?;
            Ok(Value::Null)
        }
        "emails_archive" => {
            let args: ArchiveEmailsArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| {
                        c.change_email_archive_partial(
                            &args.email_ids,
                            true,
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
            )
        }
        "emails_unarchive" => {
            let args: ArchiveEmailsArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| {
                        c.change_email_archive_partial(
                            &args.email_ids,
                            false,
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
            )
        }
        "emails_undo_archive" => {
            let args: UndoArchiveArgs = parse_args(payload)?;
            runtime
                .run_blocking(move |c| c.undo_archive(&args.undo_token))
                .await?;
            Ok(Value::Null)
        }
        "emails_mark_scope_read" => {
            let args: MarkScopeReadArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.mark_scope_read(args.scope))
                    .await?,
            )
        }
        "emails_snooze" => {
            let args: SnoozeEmailsArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| {
                        c.change_email_snooze_partial(
                            &args.email_ids,
                            Some(&args.snoozed_until),
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
            )
        }
        "emails_unsnooze" => {
            let args: UnsnoozeEmailsArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| {
                        c.change_email_snooze_partial(
                            &args.email_ids,
                            None,
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
            )
        }
        "emails_undo_snooze" => {
            let args: UndoSnoozeArgs = parse_args(payload)?;
            runtime
                .run_blocking(move |c| c.undo_email_snooze(&args.undo_token))
                .await?;
            Ok(Value::Null)
        }
        "emails_acknowledge_snooze" => {
            let args: AcknowledgeSnoozeArgs = parse_args(payload)?;
            runtime
                .run_blocking(move |c| c.acknowledge_email_snooze(&args.email_ids))
                .await?;
            Ok(Value::Null)
        }
        "emails_select" => {
            let args: EmailListArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.select_emails(&args.query))
                    .await?,
            )
        }
        "contacts_list_aggregations" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(|c| c.list_contact_aggregations())
                    .await?,
            )
        }
        "contacts_set_aggregation" => {
            let args: SetContactAggregationArgs = parse_args(payload)?;
            runtime
                .run_blocking(move |c| c.set_contact_aggregation(&args.address, args.aggregated))
                .await?;
            Ok(Value::Null)
        }
        "contacts_suggest" => {
            let args: SuggestContactsArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.mail_contacts(&args.query, args.limit))
                    .await?,
            )
        }
        "avatars_get" => {
            let args: AvatarArgs = parse_args(payload)?;
            let enabled = runtime
                .run_settings(|s| s.get())
                .await?
                .settings
                .security
                .sender_avatars;
            if !enabled {
                return Ok(Value::Null);
            }
            to_json(
                runtime
                    .core
                    .sender_avatar(args.account_id, args.address)
                    .await?,
            )
        }
        "image_cache_clear" => {
            let _: EmptyArgs = parse_args(payload)?;
            runtime
                .run_blocking(|c| {
                    c.clear_image_cache();
                    Ok(())
                })
                .await?;
            Ok(Value::Null)
        }

        // --- Verification Codes ---
        "emails_verification_code_status" => {
            let args: VerificationStatusArgs = parse_args(payload)?;
            to_json(
                runtime
                    .core
                    .verification_code_status(args.email_id, args.allow_fetch)
                    .await?,
            )
        }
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

        // --- Calendar & Action Items ---
        "mail_get_calendar_items" => {
            let args: EmailIdArgs = parse_args(payload)?;
            to_json(runtime.core.email_calendar_items(args.email_id).await?)
        }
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
        "mail_set_action_item_status" => {
            let args: SetActionStatusArgs = parse_args(payload)?;
            runtime
                .core
                .set_action_item_status(args.email_id, args.item_id, args.status)
                .await?;
            Ok(Value::Null)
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
        "mail_action_item_capabilities" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(json!({ "calendarWrite": false, "remindersWrite": false }))
        }
        "mail_add_action_item_native" => to_json("unsupported"),
        "mail_open_calendar_privacy_settings" => Ok(Value::Null),

        // --- Translation ---
        "translation_status" => {
            let args: EmailIdArgs = parse_args(payload)?;
            let (settings, language) = translation_inputs(runtime).await?;
            let ai = translation_ai_binding(runtime, &settings).await?;
            to_json(
                runtime
                    .core
                    .translation_status(args.email_id, settings, language, ai)
                    .await?,
            )
        }
        "translation_translate" => {
            let args: TranslateArgs = parse_args(payload)?;
            let (settings, language) = translation_inputs(runtime).await?;
            let ai = translation_ai_target(runtime, &settings).await?;
            to_json(
                runtime
                    .core
                    .translate_email(args.email_id, settings, language, args.target_language, ai)
                    .await?,
            )
        }
        "translation_cancel" => {
            let args: EmailIdArgs = parse_args(payload)?;
            runtime.core.cancel_translation(&args.email_id);
            Ok(Value::Null)
        }
        "translation_clear" => {
            let args: EmailIdArgs = parse_args(payload)?;
            runtime.core.clear_translation(args.email_id).await?;
            Ok(Value::Null)
        }
        "translation_clear_all" => {
            let _: EmptyArgs = parse_args(payload)?;
            runtime.core.clear_translations().await?;
            Ok(Value::Null)
        }
        "translation_cache_stats" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.core.translation_cache_stats().await?)
        }
        "translation_keys" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.core.translation_keys().await?)
        }
        "translation_set_key" => {
            let args: SetTranslationKeyArgs = parse_args(payload)?;
            runtime
                .core
                .set_translation_key(args.provider, args.key)
                .await?;
            to_json(runtime.core.translation_keys().await?)
        }
        "translation_remove_key" => {
            let args: RemoveTranslationKeyArgs = parse_args(payload)?;
            runtime.core.remove_translation_key(args.provider).await?;
            to_json(runtime.core.translation_keys().await?)
        }
        "translation_proxy_password" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.core.translation_proxy_password().await?)
        }
        "translation_set_proxy_password" => {
            let args: SecretPasswordArgs = parse_args(payload)?;
            to_json(
                runtime
                    .core
                    .set_translation_proxy_password(args.password)
                    .await?,
            )
        }
        "translation_remove_proxy_password" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.core.remove_translation_proxy_password().await?)
        }
        "translation_test" => {
            let _: EmptyArgs = parse_args(payload)?;
            let (settings, _) = translation_inputs(runtime).await?;
            let ai = translation_ai_target(runtime, &settings).await?;
            to_json(runtime.core.test_translation(settings, ai).await?)
        }

        // --- AI Connections & Models ---
        "ai_state" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.ai.state().await?)
        }
        "ai_save_connection" => {
            let args: WriteArgs<SaveAiConnection> = parse_args(payload)?;
            to_json(runtime.ai.save_connection(args.request).await?)
        }
        "ai_remove_connection" => {
            let args: IdArgs = parse_args(payload)?;
            to_json(runtime.ai.remove_connection(&args.id).await?)
        }
        "ai_set_default_model" => {
            let args: AiDefaultModelArgs = parse_args(payload)?;
            to_json(runtime.ai.set_default_model(args.model).await?)
        }
        "ai_set_translation_model" => {
            let args: AiDefaultModelArgs = parse_args(payload)?;
            to_json(runtime.ai.set_translation_model(args.model).await?)
        }
        "ai_set_route" => {
            let args: AiRouteArgs = parse_args(payload)?;
            to_json(runtime.ai.set_route(args.route).await?)
        }
        "ai_set_proxy_password" => {
            let args: SecretPasswordArgs = parse_args(payload)?;
            to_json(runtime.ai.set_proxy_password(args.password).await?)
        }
        "ai_remove_proxy_password" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.ai.remove_proxy_password().await?)
        }
        "ai_catalog" => {
            let args: AiCatalogArgs = parse_args(payload)?;
            to_json(runtime.ai.catalog(args.refresh).await?)
        }
        "ai_list_models" => {
            let args: AiListModelsArgs = parse_args(payload)?;
            to_json(
                runtime
                    .ai
                    .list_models(&args.connection_id, args.source)
                    .await?,
            )
        }
        "ai_test" => {
            let args: AiTestArgs = parse_args(payload)?;
            to_json(runtime.ai.test(&args.connection_id, &args.model_id).await?)
        }
        "ai_provider_icon" => {
            let args: ProviderIdArgs = parse_args(payload)?;
            to_json(runtime.ai.provider_icon(&args.provider_id).await?)
        }

        // --- Built-in Assistant & Compose Assist ---
        "assistant_start" => {
            let args: WriteArgs<mailx_core::StartRun> = parse_args(payload)?;
            to_json(runtime.assistant()?.start(args.request).await?)
        }
        "assistant_cancel" => {
            let args: RunIdArgs = parse_args(payload)?;
            runtime.assistant()?.cancel(&args.run_id)?;
            Ok(Value::Null)
        }
        "assistant_snapshot" => {
            let args: RunIdArgs = parse_args(payload)?;
            to_json(runtime.assistant()?.snapshot(&args.run_id)?)
        }
        "assistant_respond" => {
            let args: AssistantRespondArgs = parse_args(payload)?;
            runtime
                .assistant()?
                .respond(&args.run_id, &args.request_id, args.approved)?;
            Ok(Value::Null)
        }
        "assistant_grant_consent" | "compose_assist_grant_consent" => {
            let _: EmptyArgs = parse_args(payload)?;
            let consent = runtime.assistant()?.grant_consent().await?;
            if let Ok(snap) = runtime.run_settings(|s| s.get()).await
                && let Ok(val) = serde_json::to_value(SettingsChanged {
                    revision: snap.revision,
                })
            {
                runtime.emit_sse("mailx://settings-changed", val);
            }
            to_json(consent)
        }
        "assistant_revoke_consent" => {
            let _: EmptyArgs = parse_args(payload)?;
            runtime.assistant()?.revoke_consent()?;
            if let Ok(snap) = runtime.run_settings(|s| s.get()).await
                && let Ok(val) = serde_json::to_value(SettingsChanged {
                    revision: snap.revision,
                })
            {
                runtime.emit_sse("mailx://settings-changed", val);
            }
            Ok(Value::Null)
        }
        "assistant_list_conversations" => {
            let args: AssistantListArgs = parse_args(payload)?;
            to_json(
                runtime
                    .assistant()?
                    .list_conversations(args.limit, args.cursor)
                    .await?,
            )
        }
        "assistant_get_conversation" => {
            let args: ConversationIdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .assistant()?
                    .mail_conversation(&args.conversation_id)
                    .await?,
            )
        }
        "assistant_delete_conversation" => {
            let args: ConversationIdArgs = parse_args(payload)?;
            runtime
                .assistant()?
                .delete_conversation(&args.conversation_id)
                .await?;
            Ok(Value::Null)
        }
        "assistant_clear_conversations" => {
            let _: EmptyArgs = parse_args(payload)?;
            runtime.assistant()?.clear_conversations().await?;
            Ok(Value::Null)
        }
        "assistant_email_summary" => {
            let args: EmailIdArgs = parse_args(payload)?;
            to_json(runtime.assistant()?.email_summary(&args.email_id).await?)
        }
        "assistant_email_action_items" => {
            let args: AssistantEmailActionsArgs = parse_args(payload)?;
            to_json(
                runtime
                    .assistant()?
                    .email_action_items(&args.email_id, args.time_zone.as_deref())
                    .await?,
            )
        }
        "assistant_clear_email_summaries" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.assistant()?.clear_email_summaries().await?)
        }
        "compose_assist_state" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.assistant()?.compose_state().await?)
        }
        "compose_assist_start" => {
            let args: WriteArgs<ComposeAssistReq> = parse_args(payload)?;
            to_json(
                runtime
                    .assistant()?
                    .start(mailx_core::StartRun {
                        kind: RunKind::ComposeAssist {
                            draft_id: args.request.draft_id,
                            task: args.request.task,
                        },
                    })
                    .await?,
            )
        }
        "compose_assist_cancel" => {
            let args: RunIdArgs = parse_args(payload)?;
            let assistant = runtime.assistant()?;
            if assistant.compose_run_draft(&args.run_id).is_none() {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            assistant.cancel(&args.run_id)?;
            Ok(Value::Null)
        }
        "compose_assist_snapshot" => {
            let args: RunIdArgs = parse_args(payload)?;
            let assistant = runtime.assistant()?;
            if assistant.compose_run_draft(&args.run_id).is_none() {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            to_json(assistant.snapshot(&args.run_id)?)
        }

        // --- Drafts, Identities, Signatures, Templates & Outbox ---
        "drafts_create" => {
            let args: WriteArgs<CreateDraftRequest> = parse_args(payload)?;
            let default_account = runtime
                .run_settings(|s| s.get())
                .await?
                .settings
                .compose
                .default_account_id;
            to_json(
                runtime
                    .run_blocking(move |c| c.draft_create(args.request, &default_account))
                    .await?,
            )
        }
        "drafts_create_from" => {
            let args: WriteArgs<CreateDraftFromRequest> = parse_args(payload)?;
            let locale = runtime.run_settings(|s| s.get()).await?.effective_locale;
            to_json(
                runtime
                    .run_blocking(move |c| c.create_draft_from_localized(args.request, locale))
                    .await?,
            )
        }
        "drafts_list" => {
            let args: DraftListArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.draft_list(args.account_id.as_deref()))
                    .await?,
            )
        }
        "drafts_get" => {
            let args: IdArgs = parse_args(payload)?;
            to_json(runtime.run_blocking(move |c| c.get_draft(&args.id)).await?)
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
        "drafts_update" => {
            let args: WriteArgs<UpdateDraftRequest> = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.draft_update(args.request))
                    .await?,
            )
        }
        "drafts_delete" => {
            let args: IdArgs = parse_args(payload)?;
            runtime
                .run_blocking(move |c| c.draft_delete(&args.id))
                .await?;
            Ok(Value::Null)
        }
        "drafts_apply_signature" => {
            let args: WriteArgs<ApplyDraftSignatureRequest> = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.draft_apply_signature(args.request))
                    .await?,
            )
        }
        "drafts_apply_template" => {
            let args: WriteArgs<ApplyDraftTemplateRequest> = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.draft_apply_template(args.request))
                    .await?,
            )
        }
        "attachments_remove" => {
            let args: WriteArgs<RemoveAttachmentRequest> = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.remove_attachment(args.request))
                    .await?,
            )
        }
        "attachments_policy" => {
            let args: AccountIdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.attachment_policy(&args.account_id))
                    .await?,
            )
        }
        "identities_list" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.run_blocking(|c| c.identities_list()).await?)
        }
        "identities_save" => {
            let args: WriteArgs<SaveIdentityRequest> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.identity_save(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://identities-changed", val);
            }
            to_json(updated)
        }
        "identities_save_smtp" => {
            let args: WriteArgs<SaveIdentitySmtpRequest> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.identity_save_smtp(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://identities-changed", val);
            }
            to_json(updated)
        }
        "identities_remove_smtp" => {
            let args: WriteArgs<IdentitySmtpTarget> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.identity_remove_smtp(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://identities-changed", val);
            }
            to_json(updated)
        }
        "identities_verify_smtp" => {
            let args: WriteArgs<VerifyIdentitySmtp> = parse_args(payload)?;
            to_json(runtime.core.verify_identity_smtp(args.request).await?)
        }
        "identities_save_primary" => {
            let args: WriteArgs<SavePrimaryIdentityRequest> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.identity_save_primary(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://identities-changed", val);
            }
            to_json(updated)
        }
        "identities_suggestions" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.run_blocking(|c| c.identities_suggestions()).await?)
        }
        "identities_dismiss_suggestion" => {
            let args: DismissIdentityArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| {
                        c.identities_dismiss_suggestion(&args.account_id, &args.address)
                    })
                    .await?,
            )
        }
        "identities_delete" => {
            let args: IdArgs = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.identity_delete(&args.id))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://identities-changed", val);
            }
            to_json(updated)
        }
        "identities_set_default" => {
            let args: WriteArgs<SetDefaultIdentityRequest> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.identity_set_default(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://identities-changed", val);
            }
            to_json(updated)
        }
        "signatures_list" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.run_blocking(|c| c.signatures_state()).await?)
        }
        "signatures_save" => {
            let args: WriteArgs<SaveSignatureRequest> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.save_signature(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://signatures-changed", val);
            }
            to_json(updated)
        }
        "signatures_delete" => {
            let args: IdArgs = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.delete_signature(&args.id))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://signatures-changed", val);
            }
            to_json(updated)
        }
        "signatures_set_default" => {
            let args: WriteArgs<SetDefaultSignatureRequest> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.set_default_signature(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://signatures-changed", val);
            }
            to_json(updated)
        }
        "signatures_set_account_default" => {
            let args: WriteArgs<SetAccountSignatureRequest> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.set_account_default_signature(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://signatures-changed", val);
            }
            to_json(updated)
        }
        "templates_list" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(runtime.run_blocking(|c| c.templates_state()).await?)
        }
        "templates_save" => {
            let args: WriteArgs<SaveTemplateRequest> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.save_template(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://templates-changed", val);
            }
            to_json(updated)
        }
        "templates_save_from_draft" => {
            let args: WriteArgs<SaveTemplateFromDraftRequest> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.save_template_from_draft(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://templates-changed", val);
            }
            to_json(updated)
        }
        "templates_delete" => {
            let args: IdArgs = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.delete_template(&args.id))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://templates-changed", val);
            }
            to_json(updated)
        }
        "templates_set_default" => {
            let args: WriteArgs<SetDefaultTemplateRequest> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.set_default_template(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://templates-changed", val);
            }
            to_json(updated)
        }
        "templates_set_account_default" => {
            let args: WriteArgs<SetAccountTemplateRequest> = parse_args(payload)?;
            let updated = runtime
                .run_blocking(move |c| c.set_account_default_template(args.request))
                .await?;
            if let Ok(val) = serde_json::to_value(&updated) {
                runtime.emit_sse("mailx://templates-changed", val);
            }
            to_json(updated)
        }
        "outbox_queue_send" => {
            let args: QueueSendRequest = parse_args(payload)?;
            let undo = runtime
                .run_settings(|s| s.get())
                .await?
                .settings
                .compose
                .undo_send_seconds;
            to_json(
                runtime
                    .run_blocking(move |c| c.queue_send(Caller::MainWindow, args, undo))
                    .await?,
            )
        }
        "outbox_list" => {
            let args: OutboxListArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| {
                        c.list_outbox(args.account_id.as_deref(), args.include_all)
                    })
                    .await?,
            )
        }
        "outbox_get" => {
            let args: IdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.outbox_read(&args.id))
                    .await?,
            )
        }
        "outbox_cancel" => {
            let args: IdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.outbox_cancel(&args.id))
                    .await?,
            )
        }
        "outbox_delete_failed" => {
            let args: IdArgs = parse_args(payload)?;
            runtime
                .run_blocking(move |c| c.outbox_delete_failed(&args.id))
                .await?;
            Ok(Value::Null)
        }
        "outbox_delete" => {
            let args: IdArgs = parse_args(payload)?;
            runtime
                .run_blocking(move |c| c.outbox_delete(&args.id))
                .await?;
            Ok(Value::Null)
        }
        "outbox_send_now" => {
            let args: IdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.outbox_send_now(&args.id))
                    .await?,
            )
        }
        "outbox_retry_now" => {
            let args: IdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.retry_outbox_now(&args.id))
                    .await?,
            )
        }
        "outbox_retry_sent_copy" => {
            let args: IdArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| c.retry_sent_copy(&args.id))
                    .await?,
            )
        }
        "outbox_remove_local_copy" => {
            let args: EmailIdArgs = parse_args(payload)?;
            if !args.email_id.starts_with(LOCAL_SENT_PREFIX) {
                return Err(AppError::validation("emailId"));
            }
            runtime
                .run_blocking(move |c| c.remove_local_copy(&args.email_id))
                .await?;
            Ok(Value::Null)
        }
        "outbox_resolve_unknown" => {
            let args: OutboxResolveArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |c| {
                        c.resolve_unknown(
                            Caller::MainWindow,
                            ResolveUnknownRequest {
                                id: args.id,
                                resolution: args.choice,
                                client_mutation_id: args.client_mutation_id,
                            },
                        )
                    })
                    .await?,
            )
        }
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

        // --- Updater (Server/Web edition: canInstall = false) ---
        "updater_get_state" | "updater_check" | "updater_download" | "updater_cancel"
        | "updater_restart" => to_json(json!({ "canInstall": false, "phase": "idle" })),
        "updater_acknowledge_installed" => Ok(Value::Null),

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
        "mcp_agents" => Ok(json!([])),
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
