use mailx_core::{
    Account, AccountBackfillTask, AccountConnectionVerification, AccountRemoval, AccountSyncState,
    ApiResult, AppError, BackfillControlAction, CancelConnectionVerification,
    CancelDraftVerification, ConversationPage, CreateAccountRequest, DiscoverEwsSettings,
    DraftConnectionVerification, EmailDetail, EmailListQuery, EmailPage, ErrorCode,
    EwsSettingsDiscovery, Folder, LocalFolderDeletion, LocalFolderSave, LocalImportReport,
    MailOverview, MailOverviewQuery, RemoveAccountRequest, SettingsPatch, SettingsSnapshot,
    SystemFont, UpdateConnectionRequest, UpdateProfileRequest, VerifyAccountConnection,
    VerifyDraftConnection,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tauri::{Emitter, EventTarget, Manager, State, WebviewWindow, ipc::InvokeBody};

use crate::state::{DesktopState, StartupStatus};
use crate::window_access::{self, WindowKind};
use crate::window_chrome::{self, WindowAction, WindowChrome, WindowTheme};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmptyArgs {}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GetArgs {
    account_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs<T> {
    request: T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmailListArgs {
    query: EmailListQuery,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EmailGetArgs {
    email_id: String,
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
struct BodyLinksArgs {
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

pub(crate) fn parse<T: DeserializeOwned>(body: &InvokeBody) -> Result<T, AppError> {
    match body {
        InvokeBody::Json(value) => {
            serde_json::from_value(value.clone()).map_err(|_| AppError::validation("request"))
        }
        InvokeBody::Raw(_) => Err(AppError::validation("request")),
    }
}

/// Checks the calling window against the per-command whitelist in
/// `window_access`. The caller cannot supply its own principal, data
/// directory, SQL or credential reference.
pub(crate) fn authorize(window: &WebviewWindow, command: &str) -> Result<WindowKind, AppError> {
    let url = window.url().map_err(|_| AppError::validation("caller"))?;
    window_access::check_kind(window.label(), &url, command)
}

pub(crate) fn respond<T>(result: Result<T, AppError>) -> ApiResult<T> {
    ApiResult::from_result(result, uuid::Uuid::new_v4().to_string())
}

#[tauri::command]
pub(crate) async fn app_get_startup_status(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<StartupStatus>, ()> {
    let args = authorize(&window, "app_get_startup_status")
        .and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => Ok(state.startup_status()),
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn app_retry_startup(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<StartupStatus>, ()> {
    let args =
        authorize(&window, "app_retry_startup").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => Ok(state.retry_startup()),
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn accounts_list(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<Account>>, ()> {
    let args = authorize(&window, "accounts_list").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => state.run(|core| core.accounts_list()).await,
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn accounts_get(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Account>, ()> {
    let args = authorize(&window, "accounts_get").and_then(|_| parse::<GetArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.get_account(&args.account_id))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn accounts_create(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Account>, ()> {
    let args = authorize(&window, "accounts_create")
        .and_then(|_| parse::<WriteArgs<CreateAccountRequest>>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.create_account(args.request))
                .await
        }
        Err(error) => Err(error),
    }))
}

/// Removes this account's local data after the revision and sending checks.
#[tauri::command]
pub(crate) async fn accounts_remove(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<AccountRemoval>, ()> {
    let args = authorize(&window, "accounts_remove")
        .and_then(|_| parse::<WriteArgs<RemoveAccountRequest>>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            let result = state
                .run(move |core| core.remove_account(args.request))
                .await;
            if let Ok(removed) = &result {
                protocol.revoke_account(&removed.account_id);
            }
            result
        }
        Err(error) => Err(error),
    }))
}

/// Replaces the connection; the account's sync restarts immediately.
#[tauri::command]
pub(crate) async fn accounts_update_connection(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Account>, ()> {
    let args = authorize(&window, "accounts_update_connection")
        .and_then(|_| parse::<WriteArgs<UpdateConnectionRequest>>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            let result = state
                .run(move |core| core.update_account_connection(args.request))
                .await;
            if let Ok(account) = &result {
                protocol.revoke_account(&account.id);
            }
            result
        }
        Err(error) => Err(error),
    }))
}

/// Starts only reviewed registrations and opens the trusted authorization URL
/// directly in the system browser. The frontend receives only an opaque handle.
#[tauri::command]
pub(crate) async fn accounts_oauth_begin(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::OAuthSessionHandle>, ()> {
    use tauri_plugin_opener::OpenerExt;
    let args = authorize(&window, "accounts_oauth_begin")
        .and_then(|_| parse::<WriteArgs<mailx_core::BeginOAuthAccount>>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let start = Box::pin(core.begin_oauth_account(args.request)).await?;
        if window
            .opener()
            .open_url(start.authorization_url, None::<&str>)
            .is_err()
        {
            let _ = core.cancel_oauth_account(mailx_core::OAuthSessionRequest {
                session_id: start.session_id,
            });
            return Err(AppError::new(ErrorCode::Internal));
        }
        Ok(mailx_core::OAuthSessionHandle {
            session_id: start.session_id,
        })
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn accounts_oauth_reauthorize(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::OAuthSessionHandle>, ()> {
    use tauri_plugin_opener::OpenerExt;
    let args = authorize(&window, "accounts_oauth_reauthorize")
        .and_then(|_| parse::<WriteArgs<mailx_core::BeginOAuthReauthorization>>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let start = Box::pin(core.begin_oauth_reauthorization(args.request)).await?;
        if window
            .opener()
            .open_url(start.authorization_url, None::<&str>)
            .is_err()
        {
            let _ = core.cancel_oauth_account(mailx_core::OAuthSessionRequest {
                session_id: start.session_id,
            });
            return Err(AppError::new(ErrorCode::Internal));
        }
        Ok(mailx_core::OAuthSessionHandle {
            session_id: start.session_id,
        })
    }
    .await;
    Ok(respond(result))
}

/// Waits for the browser; the result says whether the mail server already
/// opened a mailbox with the sign-in or an address is still needed.
#[tauri::command]
pub(crate) async fn accounts_oauth_finish(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::OAuthSignInResult>, ()> {
    let args = authorize(&window, "accounts_oauth_finish")
        .and_then(|_| parse::<WriteArgs<mailx_core::OAuthSessionRequest>>(request.body()));
    Ok(respond(match args {
        Ok(args) => match state.core() {
            Ok(core) => Box::pin(core.finish_oauth_account(args.request)).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }))
}

/// Tries an address the user typed, with the token the session already holds.
#[tauri::command]
pub(crate) async fn accounts_oauth_confirm_mailbox(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::OAuthSignInResult>, ()> {
    let args = authorize(&window, "accounts_oauth_confirm_mailbox")
        .and_then(|_| parse::<WriteArgs<mailx_core::ConfirmOAuthMailbox>>(request.body()));
    Ok(respond(match args {
        Ok(args) => match state.core() {
            Ok(core) => Box::pin(core.confirm_oauth_mailbox(args.request)).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }))
}

/// Creates the account from a signed-in session; the page supplies only the profile.
#[tauri::command]
pub(crate) async fn accounts_oauth_create(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Account>, ()> {
    let args = authorize(&window, "accounts_oauth_create")
        .and_then(|_| parse::<WriteArgs<mailx_core::CreateOAuthAccount>>(request.body()));
    Ok(respond(match args {
        Ok(args) => match state.core() {
            Ok(core) => Box::pin(core.create_oauth_account(args.request)).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }))
}

/// Waits for the browser of a sign-in again and saves the renewed grant.
#[tauri::command]
pub(crate) async fn accounts_oauth_reauthorize_finish(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Account>, ()> {
    let args = authorize(&window, "accounts_oauth_reauthorize_finish")
        .and_then(|_| parse::<WriteArgs<mailx_core::OAuthSessionRequest>>(request.body()));
    Ok(respond(match args {
        Ok(args) => match state.core() {
            Ok(core) => Box::pin(core.finish_oauth_reauthorization(args.request)).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn accounts_oauth_cancel(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "accounts_oauth_cancel")
        .and_then(|_| parse::<WriteArgs<mailx_core::OAuthSessionRequest>>(request.body()));
    Ok(respond(args.and_then(|args| {
        state.core()?.cancel_oauth_account(args.request)
    })))
}

/// Authentication-only checks for the selected saved connection.
#[tauri::command]
pub(crate) async fn accounts_verify_connection(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<AccountConnectionVerification>, ()> {
    let args = authorize(&window, "accounts_verify_connection")
        .and_then(|_| parse::<WriteArgs<VerifyAccountConnection>>(request.body()));
    Ok(respond(match args {
        Ok(args) => match state.core() {
            Ok(core) => Box::pin(core.verify_account_connection(args.request)).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn accounts_cancel_verification(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "accounts_cancel_verification")
        .and_then(|_| parse::<WriteArgs<CancelConnectionVerification>>(request.body()));
    Ok(respond(args.and_then(|args| {
        state
            .core()?
            .cancel_account_connection_verification(args.request)
    })))
}

/// Authentication-only checks for the unsaved add-account form.
#[tauri::command]
pub(crate) async fn accounts_verify_draft_connection(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<DraftConnectionVerification>, ()> {
    let args = authorize(&window, "accounts_verify_draft_connection")
        .and_then(|_| parse::<WriteArgs<VerifyDraftConnection>>(request.body()));
    Ok(respond(match args {
        Ok(args) => match state.core() {
            Ok(core) => Box::pin(core.verify_draft_connection(args.request)).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn accounts_cancel_draft_verification(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "accounts_cancel_draft_verification")
        .and_then(|_| parse::<WriteArgs<CancelDraftVerification>>(request.body()));
    Ok(respond(args.and_then(|args| {
        state.core()?.cancel_draft_verification(args.request)
    })))
}

#[tauri::command]
pub(crate) async fn accounts_discover_ews_settings(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<EwsSettingsDiscovery>, ()> {
    let args = authorize(&window, "accounts_discover_ews_settings")
        .and_then(|_| parse::<WriteArgs<DiscoverEwsSettings>>(request.body()));
    Ok(respond(match args {
        Ok(args) => match state.core() {
            Ok(core) => Box::pin(core.discover_ews_settings(args.request)).await,
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderHelpArgs {
    provider_id: String,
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

#[tauri::command]
pub(crate) async fn accounts_open_provider_help(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    use tauri_plugin_opener::OpenerExt;
    let args = authorize(&window, "accounts_open_provider_help")
        .and_then(|_| parse::<ProviderHelpArgs>(request.body()));
    Ok(respond(args.and_then(|args| {
        window
            .opener()
            .open_url(provider_help_url(&args.provider_id)?, None::<&str>)
            .map_err(|_| AppError::new(ErrorCode::Internal))
    })))
}

/// Renames or recolors an account without touching its connection or sync.
#[tauri::command]
pub(crate) async fn accounts_update_profile(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Account>, ()> {
    let args = authorize(&window, "accounts_update_profile")
        .and_then(|_| parse::<WriteArgs<UpdateProfileRequest>>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.update_account_profile(args.request))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn folders_list(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<Folder>>, ()> {
    let args = authorize(&window, "folders_list").and_then(|_| parse::<GetArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.mail_folders(&args.account_id))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateLocalFolderArgs {
    name: String,
    #[serde(default)]
    parent_id: Option<String>,
}

#[tauri::command]
pub(crate) async fn folders_create_local(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Folder>, ()> {
    let args = authorize(&window, "folders_create_local")
        .and_then(|_| parse::<CreateLocalFolderArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.create_local_folder(&args.name, args.parent_id.as_deref()))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RenameLocalFolderArgs {
    folder_id: String,
    name: String,
}

#[tauri::command]
pub(crate) async fn folders_rename_local(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Folder>, ()> {
    let args = authorize(&window, "folders_rename_local")
        .and_then(|_| parse::<RenameLocalFolderArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.rename_local_folder(&args.folder_id, &args.name))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FolderIdArgs {
    folder_id: String,
}

#[tauri::command]
pub(crate) async fn folders_delete_local(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<LocalFolderDeletion>, ()> {
    let args = authorize(&window, "folders_delete_local")
        .and_then(|_| parse::<FolderIdArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.delete_local_folder(&args.folder_id))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SaveToLocalArgs {
    email_ids: Vec<String>,
    target_folder_id: String,
    #[serde(default)]
    delete_original: bool,
}

#[tauri::command]
pub(crate) async fn emails_save_to_local(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<LocalFolderSave>, ()> {
    let args = authorize(&window, "emails_save_to_local")
        .and_then(|_| parse::<SaveToLocalArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => match state.core() {
            Ok(core) => {
                core.save_emails_to_local(
                    &args.email_ids,
                    &args.target_folder_id,
                    args.delete_original,
                )
                .await
            }
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LocalFolderArgs {
    folder_id: String,
}

/// Picks `.eml` / mbox files in the native dialog and imports them into a local
/// folder. The request names the folder only; no path crosses the IPC boundary.
#[tauri::command]
pub(crate) async fn local_import(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Option<LocalImportReport>>, ()> {
    use tauri_plugin_dialog::DialogExt;
    let args =
        authorize(&window, "local_import").and_then(|_| parse::<LocalFolderArgs>(request.body()));
    let result = async {
        let args = args?;
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        app.dialog()
            .file()
            .set_parent(&window)
            .add_filter("Mail files", &["eml", "mbox", "mboxrd", "mbx"])
            .pick_files(move |paths| {
                let _ = reply.send(paths);
            });
        let picked = tauri::async_runtime::spawn_blocking(move || answer.recv().ok().flatten())
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let Some(picked) = picked else {
            return Ok(None);
        };
        let paths: Vec<std::path::PathBuf> = picked
            .into_iter()
            .filter_map(|path| path.into_path().ok())
            .collect();
        if paths.is_empty() {
            return Ok(None);
        }
        state
            .run(move |core| core.import_local_messages(&args.folder_id, &paths))
            .await
            .map(Some)
    }
    .await;
    Ok(respond(result))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BatchIdArgs {
    batch_id: String,
}

#[tauri::command]
pub(crate) async fn local_import_undo(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<u32>, ()> {
    let args =
        authorize(&window, "local_import_undo").and_then(|_| parse::<BatchIdArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.undo_local_import(&args.batch_id))
                .await
        }
        Err(error) => Err(error),
    }))
}

fn save_dialog_name(name: &str) -> String {
    if name.trim().is_empty() {
        "mail.eml".to_owned()
    } else {
        name.to_owned()
    }
}

/// Saves one message's exact stored MIME as `.eml`.
#[tauri::command]
pub(crate) async fn local_export_message(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::attachment_save::SaveOutcome>, ()> {
    use crate::attachment_save::{SaveOutcome, with_extension_if_missing, write_atomically};
    use tauri_plugin_dialog::DialogExt;
    let args = authorize(&window, "local_export_message")
        .and_then(|_| parse::<EmailGetArgs>(request.body()));
    let result = async {
        let args = args?;
        let (name, bytes) = match state.core() {
            Ok(core) => core.export_local_message(&args.email_id)?,
            Err(error) => return Err(error),
        };
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        app.dialog()
            .file()
            .set_parent(&window)
            .set_file_name(save_dialog_name(&name))
            .set_can_create_directories(true)
            .save_file(move |path| {
                let _ = reply.send(path);
            });
        let picked = tauri::async_runtime::spawn_blocking(move || answer.recv().ok().flatten())
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let Some(picked) = picked else {
            return Ok(SaveOutcome::Cancelled);
        };
        let destination = picked
            .into_path()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let destination = with_extension_if_missing(destination, "eml");
        tauri::async_runtime::spawn_blocking(move || write_atomically(&destination, &bytes))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(SaveOutcome::Saved)
    }
    .await;
    Ok(respond(result))
}

/// Saves every complete message of a local folder as one mboxrd file.
#[tauri::command]
pub(crate) async fn local_export_folder(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::attachment_save::SaveOutcome>, ()> {
    use crate::attachment_save::{SaveOutcome, with_extension_if_missing, write_atomically};
    use tauri_plugin_dialog::DialogExt;
    let args = authorize(&window, "local_export_folder")
        .and_then(|_| parse::<LocalFolderArgs>(request.body()));
    let result = async {
        let args = args?;
        let (name, bytes) = match state.core() {
            Ok(core) => core.export_local_folder(&args.folder_id)?,
            Err(error) => return Err(error),
        };
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        app.dialog()
            .file()
            .set_parent(&window)
            .set_file_name(save_dialog_name(&name))
            .set_can_create_directories(true)
            .save_file(move |path| {
                let _ = reply.send(path);
            });
        let picked = tauri::async_runtime::spawn_blocking(move || answer.recv().ok().flatten())
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let Some(picked) = picked else {
            return Ok(SaveOutcome::Cancelled);
        };
        let destination = picked
            .into_path()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let destination = with_extension_if_missing(destination, "mbox");
        tauri::async_runtime::spawn_blocking(move || write_atomically(&destination, &bytes))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(SaveOutcome::Saved)
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn emails_list(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<EmailPage>, ()> {
    let args =
        authorize(&window, "emails_list").and_then(|_| parse::<EmailListArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => state.run(move |core| core.list_emails(&args.query)).await,
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmailOverviewArgs {
    query: MailOverviewQuery,
}

/// The Now page's local mail statistics.
#[tauri::command]
pub(crate) async fn emails_overview(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<MailOverview>, ()> {
    let args = authorize(&window, "emails_overview")
        .and_then(|_| parse::<EmailOverviewArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => state.run(move |core| core.mail_overview(&args.query)).await,
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn emails_get(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<EmailDetail>, ()> {
    let args = authorize(&window, "emails_get").and_then(|_| parse::<EmailGetArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => state.run(move |core| core.get_email(&args.email_id)).await,
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn emails_get_conversation(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<ConversationPage>, ()> {
    let args = authorize(&window, "emails_get_conversation")
        .and_then(|_| parse::<EmailGetArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.mail_conversation(&args.email_id))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn emails_fetch_body(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<EmailDetail>, ()> {
    let args =
        authorize(&window, "emails_fetch_body").and_then(|_| parse::<EmailGetArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => match state.core() {
            Ok(core) => {
                let result = core.fetch_body(args.email_id.clone()).await;
                if result.is_ok() {
                    crate::inbox_prefetch::after_read(window.app_handle(), &core, args.email_id);
                }
                result
            }
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestPreviewsArgs {
    email_ids: Vec<String>,
}

#[tauri::command]
pub(crate) async fn emails_request_previews(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "emails_request_previews")
        .and_then(|_| parse::<RequestPreviewsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => state
            .core()
            .map(|core| core.request_previews(args.email_ids)),
        Err(error) => Err(error),
    }))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareBodyArgs {
    email_id: String,
    #[serde(default)]
    load_remote_images: bool,
    /// Target language of the translated variant to prepare.
    #[serde(default)]
    translation: Option<String>,
}

#[tauri::command]
pub(crate) async fn emails_prepare_body(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::body_protocol::PreparedBody>, ()> {
    let args = authorize(&window, "emails_prepare_body")
        .and_then(|_| parse::<PrepareBodyArgs>(request.body()));
    let result = async {
        let args = args?;
        let settings = state.settings(|store| store.get()).await?.settings;
        let policy = settings.security.remote_images;
        let allow = match policy {
            mailx_core::RemoteImagePolicy::Automatic => true,
            mailx_core::RemoteImagePolicy::Ask => args.load_remote_images,
            mailx_core::RemoteImagePolicy::Never => false,
        };
        protocol
            .prepare_with_images(
                &state.core()?,
                args.email_id,
                allow,
                policy == mailx_core::RemoteImagePolicy::Ask && args.load_remote_images,
                args.translation
                    .map(|target| (target, settings.translation.include_quotes)),
            )
            .await
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn emails_release_body(
    window: WebviewWindow,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    Ok(respond(
        authorize(&window, "emails_release_body")
            .and_then(|_| parse::<BodyLinksArgs>(request.body()))
            .and_then(|args| protocol.release(&args.email_id, &args.document_token)),
    ))
}

/// Whether the body frame actually received its document. WebView2 can show
/// an error page in the frame instead, which fires `load` all the same.
#[tauri::command]
pub(crate) async fn emails_body_delivered(
    window: WebviewWindow,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<bool>, ()> {
    Ok(respond(
        authorize(&window, "emails_body_delivered")
            .and_then(|_| parse::<BodyLinksArgs>(request.body()))
            .and_then(|args| protocol.body_delivered(&args.email_id, &args.document_token)),
    ))
}

#[tauri::command]
pub(crate) async fn emails_image_status(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<mailx_core::RemoteImageStatus>>, ()> {
    let args = authorize(&window, "emails_image_status")
        .and_then(|_| parse::<BodyLinksArgs>(request.body()));
    Ok(respond(
        async {
            let args = args?;
            let policy = state
                .settings(|store| store.get())
                .await?
                .settings
                .security
                .remote_images;
            protocol
                .image_status(&state.core()?, &args.email_id, &args.document_token, policy)
                .await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn emails_retry_images(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::body_protocol::PreparedBody>, ()> {
    let args = authorize(&window, "emails_retry_images")
        .and_then(|_| parse::<BodyLinksArgs>(request.body()));
    Ok(respond(
        async {
            let args = args?;
            let policy = state
                .settings(|store| store.get())
                .await?
                .settings
                .security
                .remote_images;
            protocol
                .retry_images(&state.core()?, &args.email_id, &args.document_token, policy)
                .await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn emails_body_links(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::body_protocol::BodyLinks>, ()> {
    let args = authorize(&window, "emails_body_links")
        .and_then(|_| parse::<BodyLinksArgs>(request.body()));
    let result = async {
        let args = args?;
        protocol
            .list_links(&state.core()?, args.email_id, args.document_token)
            .await
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn links_request(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    use tauri::Emitter;
    let args =
        authorize(&window, "links_request").and_then(|_| parse::<LinkRequestArgs>(request.body()));
    let result = async {
        let args = args?;
        let event = protocol
            .request_link(
                &state.core()?,
                args.email_id,
                args.index,
                args.document_token,
            )
            .await?;
        window
            .emit_to(
                tauri::EventTarget::webview_window("main"),
                crate::body_protocol::LINK_EVENT,
                event,
            )
            .map_err(|_| AppError::new(ErrorCode::Internal))
    }
    .await;
    Ok(respond(result))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LinkOpenOutcome {
    pub mailto: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LinkKind {
    Web,
    Mailto,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LinkKindOutcome {
    pub kind: LinkKind,
}

fn is_mailto(url: &str) -> bool {
    url.get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("mailto:"))
}

fn clean_mailto_segment(raw: &str) -> String {
    percent_encoding::percent_decode_str(raw)
        .decode_utf8_lossy()
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>()
        .trim()
        .to_owned()
}

fn mailto_copy_address(url: &str) -> Option<String> {
    if !is_mailto(url) {
        return None;
    }
    let after_scheme = &url[7..];
    let without_hash = after_scheme.split('#').next().unwrap_or("");
    let (path, query) = without_hash.split_once('?').unwrap_or((without_hash, ""));
    let decoded_path = clean_mailto_segment(path);
    if !decoded_path.is_empty() {
        return Some(decoded_path);
    }
    for part in query.split('&') {
        if part.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = part.split_once('=').unwrap_or((part, ""));
        let key = clean_mailto_segment(raw_key);
        if !key.eq_ignore_ascii_case("to") {
            continue;
        }
        let decoded_to = clean_mailto_segment(raw_value);
        if !decoded_to.is_empty() {
            return Some(decoded_to);
        }
    }
    None
}

fn link_kind(url: &str) -> LinkKind {
    if mailto_copy_address(url).is_some() {
        LinkKind::Mailto
    } else {
        LinkKind::Web
    }
}

fn copyable_link_target(url: &str) -> String {
    if !is_mailto(url) {
        return url.to_owned();
    }
    mailto_copy_address(url).unwrap_or_else(|| url.to_owned())
}

#[tauri::command]
pub(crate) async fn links_open(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<LinkOpenOutcome>, ()> {
    use tauri_plugin_opener::OpenerExt;
    let args = authorize(&window, "links_open").and_then(|_| parse::<LinkOpenArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let url = protocol
            .confirm_link(
                &core,
                args.email_id,
                args.index,
                args.document_token,
                args.request_id,
            )
            .await?;
        if is_mailto(&url) {
            return Ok(LinkOpenOutcome { mailto: Some(url) });
        }
        window
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        Ok(LinkOpenOutcome { mailto: None })
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn links_copy(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<LinkKindOutcome>, ()> {
    let args =
        authorize(&window, "links_copy").and_then(|_| parse::<LinkRequestArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let url = protocol
            .resolve_link(&core, &args.email_id, args.index, &args.document_token)
            .await?;
        let kind = link_kind(&url);
        let target = copyable_link_target(&url);
        let app = window.app_handle().clone();
        tauri::async_runtime::spawn_blocking(move || {
            crate::verification_codes::write_clipboard(&app, &target)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(LinkKindOutcome { kind })
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn links_open_context(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<LinkOpenOutcome>, ()> {
    use tauri_plugin_opener::OpenerExt;
    let args = authorize(&window, "links_open_context")
        .and_then(|_| parse::<LinkRequestArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let url = protocol
            .resolve_link(&core, &args.email_id, args.index, &args.document_token)
            .await?;
        if is_mailto(&url) {
            return Ok(LinkOpenOutcome { mailto: Some(url) });
        }
        window
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        Ok(LinkOpenOutcome { mailto: None })
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn links_kind(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<LinkKindOutcome>, ()> {
    let args =
        authorize(&window, "links_kind").and_then(|_| parse::<LinkRequestArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let url = protocol
            .resolve_link(&core, &args.email_id, args.index, &args.document_token)
            .await?;
        Ok(LinkKindOutcome {
            kind: link_kind(&url),
        })
    }
    .await;
    Ok(respond(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExternalLinkArgs {
    url: String,
}

/// Opens a web link the app itself shows (AI replies, summaries, help, about
/// and release pages) in the system browser. Mail body links never come here:
/// they go through the bound `links_request` / `links_open` / `links_open_context` flow.
#[tauri::command]
pub(crate) async fn links_open_external(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    use tauri_plugin_opener::OpenerExt;
    let args = authorize(&window, "links_open_external")
        .and_then(|_| parse::<ExternalLinkArgs>(request.body()));
    let result = args.and_then(|args| {
        let url = web_link(&args.url).ok_or_else(|| AppError::validation("link"))?;
        window
            .opener()
            .open_url(url.as_str(), None::<&str>)
            .map_err(|_| AppError::new(ErrorCode::Internal))
    });
    Ok(respond(result))
}

/// Plain http(s) links with a host and no embedded credentials.
pub(crate) fn web_link(text: &str) -> Option<tauri::Url> {
    let url = tauri::Url::parse(text).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[serde(untagged)]
enum AttachmentArgs {
    Single {
        #[serde(rename = "emailId")]
        email_id: String,
        #[serde(rename = "attachmentId")]
        attachment_id: String,
        #[serde(default)]
        prompt: bool,
    },
    Archive {
        #[serde(rename = "emailId")]
        email_id: String,
        #[serde(rename = "attachmentIds")]
        attachment_ids: Vec<String>,
        #[serde(default)]
        prompt: bool,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AttachmentRevealArgs {
    token: String,
}

/// Saves one attachment or ZIP archive to either the host-configured default
/// download folder or a destination chosen in the native save dialog.
/// The request carries no path, so a compromised page can never pick arbitrary
/// filesystem targets.
#[tauri::command]
pub(crate) async fn attachments_save(
    window: WebviewWindow,
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::attachment_save::AttachmentSaveOutcome>, ()> {
    use crate::attachment_save::{
        AttachmentSaveOutcome, usable_directory, write_atomically, write_unique_in_dir,
    };
    use tauri_plugin_dialog::DialogExt;
    let args = authorize(&window, "attachments_save")
        .and_then(|_| parse::<AttachmentArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        // Reads the local copy; the metadata is checked before any dialog opens.
        let (name, bytes, force_prompt) = match args {
            AttachmentArgs::Single {
                email_id,
                attachment_id,
                prompt,
            } => {
                let file = core.attachment_content(email_id, attachment_id).await?;
                (file.info.file_name, file.bytes, prompt)
            }
            AttachmentArgs::Archive {
                email_id,
                attachment_ids,
                prompt,
            } => (
                "attachments.zip".to_owned(),
                core.attachment_archive(email_id, attachment_ids).await?,
                prompt,
            ),
        };
        let (configured_dir, ask_location) = state
            .settings(|store| store.get())
            .await
            .map(|snapshot| {
                (
                    snapshot.settings.general.download_directory,
                    snapshot.settings.general.ask_download_location,
                )
            })
            .unwrap_or((None, true));
        let usable_dir = usable_directory(configured_dir.as_deref());
        let mut fallback_from_missing_directory = false;
        if !force_prompt && !ask_location && configured_dir.is_some() {
            if let Some(dir) = usable_dir.clone() {
                let direct_name = name.clone();
                let direct_bytes = bytes.clone();
                let saved = tauri::async_runtime::spawn_blocking(move || {
                    write_unique_in_dir(&dir, &direct_name, &direct_bytes)
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
                match saved {
                    Ok(destination) => {
                        let token = state.register_attachment_reveal(destination);
                        return Ok(AttachmentSaveOutcome::Saved {
                            reveal_token: Some(token),
                            used_default_directory: true,
                            fallback_from_missing_directory: false,
                        });
                    }
                    Err(_) => {
                        fallback_from_missing_directory = true;
                    }
                }
            } else {
                fallback_from_missing_directory = true;
            }
        }
        // The callback form never blocks the event loop; the wait happens on the
        // blocking pool. A dropped sender (the dialog could not open) reads as
        // "cancelled".
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        let mut dialog = app
            .dialog()
            .file()
            .set_parent(&window)
            .set_file_name(&name)
            .set_can_create_directories(true);
        if let Some(dir) = usable_dir {
            dialog = dialog.set_directory(dir);
        }
        dialog.save_file(move |path| {
            let _ = reply.send(path);
        });
        let picked = tauri::async_runtime::spawn_blocking(move || answer.recv().ok().flatten())
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let Some(picked) = picked else {
            return Ok(AttachmentSaveOutcome::Cancelled);
        };
        let destination = picked
            .into_path()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let saved_path = destination.clone();
        tauri::async_runtime::spawn_blocking(move || write_atomically(&destination, &bytes))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        let token = state.register_attachment_reveal(saved_path);
        Ok(AttachmentSaveOutcome::Saved {
            reveal_token: Some(token),
            used_default_directory: false,
            fallback_from_missing_directory,
        })
    }
    .await;
    Ok(respond(result))
}

/// Reveals a recently saved attachment in the system file manager using an
/// opaque token registered by `attachments_save`. Never opens or executes it.
#[tauri::command]
pub(crate) async fn attachments_reveal(
    window: WebviewWindow,
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    use tauri_plugin_opener::OpenerExt;
    let args = authorize(&window, "attachments_reveal")
        .and_then(|_| parse::<AttachmentRevealArgs>(request.body()));
    let result = async {
        let args = args?;
        let path = state
            .resolve_attachment_reveal(&args.token)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let exists = tokio::task::spawn_blocking({
            let check = path.clone();
            move || std::fs::symlink_metadata(&check).is_ok()
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if !exists {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        app.opener()
            .reveal_item_in_dir(&path)
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))
    }
    .await;
    Ok(respond(result))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetFlagArgs {
    email_id: String,
    flag: FlagName,
    wanted: bool,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum FlagName {
    Read,
    Starred,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum FlagOutcome {
    Unchanged,
    /// Saved; the server is updated in the background.
    Queued,
    /// Saved on this device only: the server cannot keep a starred flag here.
    LocalOnly,
}

/// Changes read / starred locally at once; the write to the server is queued.
#[tauri::command]
pub(crate) async fn emails_set_flag(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<FlagOutcome>, ()> {
    use mailx_core::{FlagChange, MessageFlag};
    let args =
        authorize(&window, "emails_set_flag").and_then(|_| parse::<SetFlagArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| {
                    let flag = match args.flag {
                        FlagName::Read => MessageFlag::Read,
                        FlagName::Starred => MessageFlag::Starred,
                    };
                    Ok(
                        match core.set_message_flag(&args.email_id, flag, args.wanted)? {
                            FlagChange::Unchanged => FlagOutcome::Unchanged,
                            FlagChange::Queued => FlagOutcome::Queued,
                            FlagChange::LocalOnly => FlagOutcome::LocalOnly,
                        },
                    )
                })
                .await
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeleteEmailsArgs {
    email_ids: Vec<String>,
    /// The user confirmed deleting for good; see `MailxCore::delete_emails`.
    confirmed_permanent: bool,
    /// Skip emails that cannot be deleted instead of refusing the batch.
    #[serde(default)]
    partial: bool,
}

/// Hides the emails at once and deletes them on the server after the undo
/// window.
#[tauri::command]
pub(crate) async fn emails_delete(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::EmailDeletion>, ()> {
    let args =
        authorize(&window, "emails_delete").and_then(|_| parse::<DeleteEmailsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => state
            .run(move |core| {
                core.delete_emails_partial(&args.email_ids, args.confirmed_permanent, args.partial)
            })
            .await
            .inspect(|_| crate::badge::refresh(window.app_handle())),
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MoveEmailsArgs {
    email_ids: Vec<String>,
    target_folder_id: String,
    /// Skip emails that cannot be moved instead of refusing the batch.
    #[serde(default)]
    partial: bool,
}

/// Shows the emails in the target folder at once and moves them on the
/// server after the undo window.
#[tauri::command]
pub(crate) async fn emails_move(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::EmailMove>, ()> {
    let args =
        authorize(&window, "emails_move").and_then(|_| parse::<MoveEmailsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => state
            .run(move |core| {
                core.move_emails(&args.email_ids, &args.target_folder_id, args.partial)
            })
            .await
            .inspect(|_| crate::badge::refresh(window.app_handle())),
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UndoMoveArgs {
    batch_id: String,
}

/// Takes back a move that has not reached the server yet.
#[tauri::command]
pub(crate) async fn emails_undo_move(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args =
        authorize(&window, "emails_undo_move").and_then(|_| parse::<UndoMoveArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => state
            .run(move |core| core.undo_move(&args.batch_id))
            .await
            .inspect(|_| crate::badge::refresh(window.app_handle())),
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UndoDeleteArgs {
    batch_id: String,
}

/// Takes back a deletion that has not reached the server yet.
#[tauri::command]
pub(crate) async fn emails_undo_delete(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "emails_undo_delete")
        .and_then(|_| parse::<UndoDeleteArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => state
            .run(move |core| core.undo_delete(&args.batch_id))
            .await
            .inspect(|_| crate::badge::refresh(window.app_handle())),
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ArchiveEmailsArgs {
    email_ids: Vec<String>,
    /// Skip emails that are not visible inbox mail instead of refusing the batch.
    #[serde(default)]
    partial: bool,
}

/// Archives inbox emails on this device only; the server is not touched.
#[tauri::command]
pub(crate) async fn emails_archive(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::ArchiveOutcome>, ()> {
    let args = authorize(&window, "emails_archive")
        .and_then(|_| parse::<ArchiveEmailsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| {
                    core.change_email_archive_partial(
                        &args.email_ids,
                        true,
                        args.partial,
                        mailx_core::MailChangeSource::User,
                    )
                })
                .await
        }
        Err(error) => Err(error),
    }))
}

/// Moves locally archived emails back to the inbox.
#[tauri::command]
pub(crate) async fn emails_unarchive(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::ArchiveOutcome>, ()> {
    let args = authorize(&window, "emails_unarchive")
        .and_then(|_| parse::<ArchiveEmailsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| {
                    core.change_email_archive_partial(
                        &args.email_ids,
                        false,
                        args.partial,
                        mailx_core::MailChangeSource::User,
                    )
                })
                .await
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetFlagsArgs {
    email_ids: Vec<String>,
    flag: FlagName,
    wanted: bool,
}

/// Changes read / starred on several emails; each reports its own result.
#[tauri::command]
pub(crate) async fn emails_set_flags(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::FlagBatchOutcome>, ()> {
    let args =
        authorize(&window, "emails_set_flags").and_then(|_| parse::<SetFlagsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| {
                    let flag = match args.flag {
                        FlagName::Read => mailx_core::MessageFlag::Read,
                        FlagName::Starred => mailx_core::MessageFlag::Starred,
                    };
                    core.set_emails_flag(&args.email_ids, flag, args.wanted)
                })
                .await
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MarkScopeReadArgs {
    scope: mailx_core::MarkReadScope,
}

/// Marks every unread message in a folder subtree, account, archived view, or
/// unified role read in one transaction and queues server write-back.
#[tauri::command]
pub(crate) async fn emails_mark_scope_read(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::MarkScopeReadOutcome>, ()> {
    let args = authorize(&window, "emails_mark_scope_read")
        .and_then(|_| parse::<MarkScopeReadArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.mark_scope_read(args.scope))
                .await
        }
        Err(error) => Err(error),
    }))
}

/// The senders aggregated into one list row.
#[tauri::command]
pub(crate) async fn contacts_list_aggregations(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<mailx_core::ContactAggregation>>, ()> {
    let args = authorize(&window, "contacts_list_aggregations")
        .and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => state.run(|core| core.list_contact_aggregations()).await,
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SuggestContactsArgs {
    query: String,
    #[serde(default)]
    limit: Option<u32>,
}

/// Recipient suggestions for a composer address field, from mail already on
/// this device. Main and composer windows; not an MCP tool.
#[tauri::command]
pub(crate) async fn contacts_suggest(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<mailx_core::ContactSuggestion>>, ()> {
    let args = authorize(&window, "contacts_suggest")
        .and_then(|_| parse::<SuggestContactsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.mail_contacts(&args.query, args.limit))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetContactAggregationArgs {
    address: String,
    aggregated: bool,
}

/// Starts or stops aggregating one sender address.
#[tauri::command]
pub(crate) async fn contacts_set_aggregation(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "contacts_set_aggregation")
        .and_then(|_| parse::<SetContactAggregationArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.set_contact_aggregation(&args.address, args.aggregated))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetSenderRuleArgs {
    address: String,
    is_priority: bool,
    is_blocked: bool,
}

/// Configured priority/blocked sender rules alongside own addresses.
#[tauri::command]
pub(crate) async fn contacts_list_sender_rules(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::SenderRulesSnapshot>, ()> {
    let args = authorize(&window, "contacts_list_sender_rules")
        .and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => state.run(|core| core.list_sender_rules()).await,
        Err(error) => Err(error),
    }))
}

/// Sets or clears priority/block flags for an exact sender address.
#[tauri::command]
pub(crate) async fn contacts_set_sender_rule(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::SenderRuleState>, ()> {
    let args = authorize(&window, "contacts_set_sender_rule")
        .and_then(|_| parse::<SetSenderRuleArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            let blocked_target = args.is_blocked.then(|| args.address.clone());
            let next_state = mailx_core::SenderRuleState {
                is_priority: args.is_priority,
                is_blocked: args.is_blocked,
            };
            let result = state
                .run(move |core| core.set_sender_rule(&args.address, next_state))
                .await;
            if let Some(address) = blocked_target.filter(|_| result.is_ok()) {
                crate::notifications::revoke_sender_codes(&app, &address);
                if let Some(protocol) =
                    app.try_state::<std::sync::Arc<crate::body_protocol::BodyProtocol>>()
                {
                    protocol.revoke_remote_images();
                }
            }
            result
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SelectEmailsArgs {
    query: EmailListQuery,
}

/// The first 500 emails of a list query, for "select all".
#[tauri::command]
pub(crate) async fn emails_select(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::EmailSelection>, ()> {
    let args =
        authorize(&window, "emails_select").and_then(|_| parse::<SelectEmailsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => state.run(move |core| core.select_emails(&args.query)).await,
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UndoArchiveArgs {
    undo_token: String,
}

/// Restores only the changes in a host-issued archive receipt.
#[tauri::command]
pub(crate) async fn emails_undo_archive(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "emails_undo_archive")
        .and_then(|_| parse::<UndoArchiveArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.undo_archive(&args.undo_token))
                .await
        }
        Err(error) => Err(error),
    }))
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

/// Snoozes inbox emails locally until `snoozedUntil`; the server is not touched.
#[tauri::command]
pub(crate) async fn emails_snooze(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::SnoozeOutcome>, ()> {
    let args =
        authorize(&window, "emails_snooze").and_then(|_| parse::<SnoozeEmailsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| {
                    core.change_email_snooze_partial(
                        &args.email_ids,
                        Some(&args.snoozed_until),
                        args.partial,
                        mailx_core::MailChangeSource::User,
                    )
                })
                .await
        }
        Err(error) => Err(error),
    }))
}

/// Cancels snooze and returns emails to the inbox.
#[tauri::command]
pub(crate) async fn emails_unsnooze(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::SnoozeOutcome>, ()> {
    let args = authorize(&window, "emails_unsnooze")
        .and_then(|_| parse::<UnsnoozeEmailsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| {
                    core.change_email_snooze_partial(
                        &args.email_ids,
                        None,
                        args.partial,
                        mailx_core::MailChangeSource::User,
                    )
                })
                .await
        }
        Err(error) => Err(error),
    }))
}

/// Restores only the changes in a host-issued snooze receipt.
#[tauri::command]
pub(crate) async fn emails_undo_snooze(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "emails_undo_snooze")
        .and_then(|_| parse::<UndoSnoozeArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.undo_email_snooze(&args.undo_token))
                .await
        }
        Err(error) => Err(error),
    }))
}

/// Dismisses the pending-reminder marker on awakened inbox messages.
#[tauri::command]
pub(crate) async fn emails_acknowledge_snooze(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "emails_acknowledge_snooze")
        .and_then(|_| parse::<AcknowledgeSnoozeArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.acknowledge_email_snooze(&args.email_ids))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn sync_refresh(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "sync_refresh").and_then(|_| parse::<GetArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.accounts_refresh_sync(&args.account_id))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn image_cache_clear(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args =
        authorize(&window, "image_cache_clear").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => {
            state
                .run(|core| {
                    core.clear_image_cache();
                    Ok(())
                })
                .await
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AvatarArgs {
    account_id: String,
    address: String,
}

/// No lookup, and so nothing sent to a third party, unless the user opted in.
#[tauri::command]
pub(crate) async fn avatars_get(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Option<mailx_core::AvatarImage>>, ()> {
    let args = authorize(&window, "avatars_get").and_then(|_| parse::<AvatarArgs>(request.body()));
    let result = async {
        let args = args?;
        if !state
            .settings(|store| store.get())
            .await?
            .settings
            .security
            .sender_avatars
        {
            return Ok(None);
        }
        state
            .core()?
            .sender_avatar(args.account_id, args.address)
            .await
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn sync_states(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<AccountSyncState>>, ()> {
    let args = authorize(&window, "sync_states").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => state.run(|core| Ok(core.sync_states())).await,
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FolderLoadOlderArgs {
    folder_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackfillControlArgs {
    account_id: String,
    action: BackfillControlAction,
}

#[tauri::command]
pub(crate) async fn sync_backfill_tasks(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<AccountBackfillTask>>, ()> {
    let args =
        authorize(&window, "sync_backfill_tasks").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => state.run(|core| core.backfill_tasks()).await,
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn sync_load_older_folder(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<AccountBackfillTask>>, ()> {
    let args = authorize(&window, "sync_load_older_folder")
        .and_then(|_| parse::<FolderLoadOlderArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.load_older_folder(&args.folder_id))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn sync_control_backfill(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<AccountBackfillTask>>, ()> {
    let args = authorize(&window, "sync_control_backfill")
        .and_then(|_| parse::<BackfillControlArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            state
                .run(move |core| core.control_backfill(&args.account_id, args.action))
                .await
        }
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowPerformArgs {
    action: WindowAction,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowSetThemeArgs {
    theme: WindowTheme,
}

#[tauri::command]
pub(crate) async fn settings_get(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<SettingsSnapshot>, ()> {
    let args = authorize(&window, "settings_get").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => state.settings(|store| store.get()).await,
        Err(error) => Err(error),
    }))
}

/// Lists the font families installed on this machine for the appearance
/// picker. Reading the font database is local and cannot be influenced by the
/// caller; failure only hides the picker, which then falls back to a text field.
#[tauri::command]
pub(crate) async fn settings_list_system_fonts(
    window: WebviewWindow,
) -> Result<ApiResult<Vec<SystemFont>>, ()> {
    let fonts = match authorize(&window, "settings_list_system_fonts") {
        Ok(_) => tauri::async_runtime::spawn_blocking(crate::fonts::system_fonts)
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal)),
        Err(error) => Err(error),
    };
    Ok(respond(fonts))
}

#[tauri::command]
pub(crate) async fn settings_update(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<SettingsSnapshot>, ()> {
    let args = authorize(&window, "settings_update")
        .and_then(|_| parse::<WriteArgs<SettingsPatch>>(request.body()));
    Ok(respond(match args {
        Ok(args) => {
            let changes_security = args.request.security.is_some();
            let changes_mail = args.request.mail.is_some();
            let result = state.settings(move |store| store.patch(args.request)).await;
            if changes_security
                && result.as_ref().is_ok_and(|s| {
                    s.settings.security.remote_images != mailx_core::RemoteImagePolicy::Automatic
                })
            {
                protocol.revoke_remote_images();
            }
            if let Ok(snapshot) = &result {
                if changes_mail {
                    let window = snapshot.settings.mail.sync_window;
                    let mark_read_on_archive_or_delete =
                        snapshot.settings.mail.mark_read_on_archive_or_delete;
                    let prefetch = snapshot.settings.mail.prefetch_inbox_bodies;
                    let revision = snapshot.revision;
                    let prefetch_app = app.clone();
                    let _ = state
                        .run(move |core| {
                            core.set_mark_read_on_archive_or_delete(mark_read_on_archive_or_delete);
                            if core.set_inbox_prefetch(prefetch, revision)? && prefetch {
                                crate::inbox_prefetch::start_synced_accounts(&prefetch_app, core);
                            }
                            core.set_sync_window(window).map(|_| ())
                        })
                        .await;
                }
                emit_settings_changed(&app, snapshot);
                crate::lifecycle::settings_changed(&app, snapshot);
                crate::updater::settings_changed(&app, snapshot);
            }
            result
        }
        Err(error) => Err(error),
    }))
}

/// Opens the native folder picker and stores the selected default download
/// folder in settings. Returns `None` when the user cancels the dialog.
#[tauri::command]
pub(crate) async fn settings_pick_download_directory(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
) -> Result<ApiResult<Option<SettingsSnapshot>>, ()> {
    use crate::attachment_save::usable_directory;
    use tauri_plugin_dialog::DialogExt;
    let result = async {
        authorize(&window, "settings_pick_download_directory")?;
        let current_dir = state
            .settings(|store| store.get())
            .await
            .ok()
            .and_then(|snapshot| {
                usable_directory(snapshot.settings.general.download_directory.as_deref())
            });
        let initial_dir = current_dir.or_else(|| {
            app.path()
                .download_dir()
                .ok()
                .filter(|path| std::fs::metadata(path).is_ok_and(|meta| meta.is_dir()))
        });
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        let mut dialog = app
            .dialog()
            .file()
            .set_parent(&window)
            .set_can_create_directories(true);
        if let Some(dir) = initial_dir {
            dialog = dialog.set_directory(dir);
        }
        dialog.pick_folder(move |path| {
            let _ = reply.send(path);
        });
        let picked = tauri::async_runtime::spawn_blocking(move || answer.recv().ok().flatten())
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let Some(picked) = picked else {
            return Ok(None);
        };
        let path = picked
            .into_path()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let is_dir = tokio::task::spawn_blocking({
            let check = path.clone();
            move || std::fs::metadata(&check).is_ok_and(|meta| meta.is_dir())
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if !is_dir {
            return Err(AppError::new(ErrorCode::StorageUnavailable));
        }
        let path_text = path
            .to_str()
            .ok_or_else(|| AppError::new(ErrorCode::StorageUnavailable))?
            .to_owned();
        let snapshot = state
            .settings(move |store| store.set_download_directory(Some(path_text)))
            .await?;
        emit_settings_changed(&app, &snapshot);
        Ok(Some(snapshot))
    }
    .await;
    Ok(respond(result))
}

/// Clears the default download folder and restores per-file save prompts.
#[tauri::command]
pub(crate) async fn settings_clear_download_directory(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
) -> Result<ApiResult<SettingsSnapshot>, ()> {
    let result = async {
        authorize(&window, "settings_clear_download_directory")?;
        let snapshot = state
            .settings(|store| store.set_download_directory(None))
            .await?;
        emit_settings_changed(&app, &snapshot);
        Ok(snapshot)
    }
    .await;
    Ok(respond(result))
}

pub(crate) fn emit_settings_changed(app: &tauri::AppHandle, snapshot: &SettingsSnapshot) {
    crate::auto_copy::settings_changed(app, snapshot);
    crate::notifications::settings_changed(app, snapshot);
    crate::tray::settings_changed(app, snapshot);
    crate::badge::refresh(app);
    let change = mailx_core::SettingsChanged {
        revision: snapshot.revision,
    };
    for (label, target) in app.webview_windows() {
        if target
            .url()
            .ok()
            .is_some_and(|url| window_access::check_kind(&label, &url, "settings_get").is_ok())
        {
            let _ = app.emit_to(
                EventTarget::webview_window(label),
                "mailx://settings-changed",
                change,
            );
        }
    }
}

// Window commands stay synchronous so they run on the main thread, which
// GTK settings and native window calls require.
#[tauri::command]
pub(crate) fn window_get_chrome(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> ApiResult<WindowChrome> {
    let args =
        authorize(&window, "window_get_chrome").and_then(|_| parse::<EmptyArgs>(request.body()));
    respond(args.map(|_| window_chrome::chrome(&window)))
}

#[tauri::command]
pub(crate) fn window_perform(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> ApiResult<()> {
    let args = authorize(&window, "window_perform")
        .and_then(|_| parse::<WindowPerformArgs>(request.body()));
    respond(args.and_then(|args| {
        window_chrome::perform(&window, args.action).map_err(|_| AppError::new(ErrorCode::Internal))
    }))
}

#[tauri::command]
pub(crate) fn window_set_theme(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> ApiResult<()> {
    let args = authorize(&window, "window_set_theme")
        .and_then(|_| parse::<WindowSetThemeArgs>(request.body()));
    respond(args.and_then(|args| {
        window_chrome::set_theme(&window, args.theme)
            .map_err(|_| AppError::new(ErrorCode::Internal))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_plain_web_links_open_externally() {
        for good in [
            "https://github.com/GuqierMcl/MailX/releases",
            "http://example.com/a?b=1",
        ] {
            assert!(web_link(good).is_some(), "{good}");
        }
        for bad in [
            "javascript:alert(1)",
            "data:text/html,x",
            "file:///etc/passwd",
            "tauri://localhost",
            "https://user:pw@example.com",
            "https://:pw@example.com",
            "mailto:a@b.c",
            "/relative",
            "not a url",
        ] {
            assert!(web_link(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn mailto_kind_and_copyable_target_strip_query_and_decode_address() {
        assert_eq!(link_kind("https://example.com/a"), LinkKind::Web);
        assert_eq!(link_kind("MAILTO:user@example.com"), LinkKind::Mailto);
        assert_eq!(
            link_kind("mailto:?to=alice%40example.com&subject=Hi"),
            LinkKind::Mailto
        );
        assert_eq!(link_kind("mailto:?subject=Share"), LinkKind::Web);
        assert_eq!(
            copyable_link_target("https://example.com/path?a=1"),
            "https://example.com/path?a=1"
        );
        assert_eq!(
            copyable_link_target("MAILTO:%20alice@example.com%20?subject=Hi#frag"),
            "alice@example.com"
        );
        assert_eq!(
            copyable_link_target("mailto:alice%0A@example.com"),
            "alice@example.com"
        );
        assert_eq!(
            copyable_link_target("mailto:alice@example.com,bob@example.com?cc=c@example.com"),
            "alice@example.com,bob@example.com"
        );
        assert_eq!(
            copyable_link_target("mailto:?to=alice%40example.com&subject=Hi"),
            "alice@example.com"
        );
        assert_eq!(
            copyable_link_target("mailto:?subject=Share"),
            "mailto:?subject=Share"
        );
    }

    #[test]
    fn batch_mail_arguments_default_to_strict_and_reject_unknown_fields() {
        let parse_json = |value| InvokeBody::Json(value);
        let strict = parse::<DeleteEmailsArgs>(&parse_json(
            json!({"emailIds": ["a"], "confirmedPermanent": false}),
        ))
        .unwrap();
        assert!(!strict.partial);
        let partial = parse::<DeleteEmailsArgs>(&parse_json(
            json!({"emailIds": ["a"], "confirmedPermanent": true, "partial": true}),
        ))
        .unwrap();
        assert!(partial.partial && partial.confirmed_permanent);
        assert!(
            !parse::<ArchiveEmailsArgs>(&parse_json(json!({"emailIds": ["a"]})))
                .unwrap()
                .partial
        );
        assert!(
            parse::<ArchiveEmailsArgs>(&parse_json(json!({"emailIds": ["a"], "partial": true})))
                .unwrap()
                .partial
        );
        assert!(
            parse::<ArchiveEmailsArgs>(&parse_json(json!({"emailIds": ["a"], "partial": "yes"})))
                .is_err()
        );
        let flags = parse::<SetFlagsArgs>(&parse_json(
            json!({"emailIds": ["a", "b"], "flag": "starred", "wanted": true}),
        ))
        .unwrap();
        assert_eq!(flags.email_ids, ["a", "b"]);
        assert!(matches!(flags.flag, FlagName::Starred) && flags.wanted);
        for forged in [
            json!({"emailIds": ["a"], "flag": "deleted", "wanted": true}),
            json!({"emailIds": ["a"], "flag": "read", "wanted": true, "source": "mcp"}),
            json!({"emailId": "a", "flag": "read", "wanted": true}),
        ] {
            assert!(parse::<SetFlagsArgs>(&parse_json(forged)).is_err());
        }
        let select = parse::<SelectEmailsArgs>(&parse_json(
            json!({"query": {"folderRole": "inbox", "unread": true, "limit": 5}}),
        ))
        .unwrap();
        assert_eq!(select.query.unread, Some(true));
        assert!(parse::<SelectEmailsArgs>(&parse_json(json!({"query": {}, "limit": 1}))).is_err());
    }

    #[test]
    fn malformed_and_forged_arguments_are_redacted() {
        for body in [
            json!({"accountId": ["synthetic-secret"]}),
            json!({"accountId": "id", "actor": "synthetic-secret"}),
            json!({"accountId": "id", "secretRef": "synthetic-secret"}),
        ] {
            let error = parse::<GetArgs>(&InvokeBody::Json(body)).err().unwrap();
            assert_eq!(error, AppError::validation("request"));
            assert!(
                !serde_json::to_string(&error)
                    .unwrap()
                    .contains("synthetic-secret")
            );
        }
        assert!(parse::<EmptyArgs>(&InvokeBody::Json(json!({"actor":"admin"}))).is_err());
        assert!(parse::<EmptyArgs>(&InvokeBody::Raw(vec![1, 2])).is_err());
    }

    #[test]
    fn verification_and_help_reject_arbitrary_targets_and_secret_arguments() {
        let args = json!({"request": {"accountId":"account", "expectedRevision":1, "verificationId":"attempt"}});
        assert!(parse::<WriteArgs<VerifyAccountConnection>>(&InvokeBody::Json(args)).is_ok());
        let forged = json!({"request": {"accountId":"account", "expectedRevision":1, "verificationId":"attempt", "password":"secret", "host":"attacker"}});
        assert!(parse::<WriteArgs<VerifyAccountConnection>>(&InvokeBody::Json(forged)).is_err());
        assert_eq!(
            provider_help_url("qq").unwrap(),
            "https://help.mail.qq.com/detail/0/1087"
        );
        assert_eq!(
            provider_help_url("139").unwrap(),
            "https://help.mail.10086.cn/statichtml/22/Content/1234606.html"
        );
        assert_eq!(
            provider_help_url("icloud").unwrap(),
            "https://support.apple.com/en-us/102654"
        );
        assert_eq!(
            provider_help_url("gmail").unwrap(),
            "https://support.google.com/accounts/answer/185833"
        );
        for provider in ["netease163", "netease126", "neteaseYeah"] {
            assert_eq!(
                provider_help_url(provider).unwrap(),
                "https://help.mail.163.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2a5feb28b66796d3b"
            );
        }
        for (provider, url) in [
            (
                "sina",
                "https://help.sina.com.cn/comquestiondetail/view/1566/",
            ),
            (
                "feishu",
                "https://www.feishu.cn/hc/zh-CN/articles/902478147400",
            ),
            (
                "lark",
                "https://www.larksuite.com/hc/en-US/articles/378111206512-log-in-to-lark-mail-through-a-third-party-email-client",
            ),
        ] {
            let args = parse::<ProviderHelpArgs>(&InvokeBody::Json(json!({"providerId":provider})))
                .unwrap();
            assert_eq!(provider_help_url(&args.provider_id).unwrap(), url);
            assert_eq!(
                provider_help_url(url).unwrap_err(),
                AppError::validation("providerId")
            );
        }
        for provider in [
            "https://attacker.invalid",
            "foxmail",
            "qq/../",
            "",
            "netease",
            "netease163/../",
            "NETEASE126",
            "yeah",
            "139.com",
            "139/../",
            "icloud.com",
            "icloud/../",
            "ICLOUD",
            "gmail.com",
            "gmail/../",
            "GMAIL",
            "google",
            "SINA",
            "sina.com",
            "fastmail",
            "Fastmail",
            "fastmail.com",
            "fastmail ",
            "FEISHU",
            "feishu/../",
            "feishu-intl",
            "lark-cn",
            "LARK",
            "larksuite",
        ] {
            assert_eq!(
                provider_help_url(provider).unwrap_err(),
                AppError::validation("providerId")
            );
        }
        for provider in ["139", "icloud", "gmail", "sina", "feishu", "lark"] {
            assert!(
                parse::<ProviderHelpArgs>(&InvokeBody::Json(
                    json!({"providerId":provider, "url":"https://attacker.invalid"})
                ))
                .is_err()
            );
        }
    }

    #[test]
    fn draft_verification_accepts_only_the_supplied_connection_and_attempt_id() {
        let connection = json!({
            "emailAddress":"fixture@example.test", "providerId":"neteaseYeah",
            "imap":{"host":"imap.yeah.net","port":993,"tls":"implicit","username":"fixture@example.test"},
            "smtp":{"host":"smtp.yeah.net","port":465,"tls":"implicit","username":"fixture@example.test"},
            "authentication":{"kind":"password","mode":"shared","password":{"action":"replace","value":"synthetic-secret"}},
            "route":{"kind":"direct"}
        });
        let args = json!({"request":{"verificationId":"attempt", "connection":connection}});
        assert!(parse::<WriteArgs<VerifyDraftConnection>>(&InvokeBody::Json(args.clone())).is_ok());
        for extra in ["accountId", "secretRef", "actor"] {
            let mut forged = args.clone();
            forged["request"][extra] = json!("synthetic-secret");
            let error = parse::<WriteArgs<VerifyDraftConnection>>(&InvokeBody::Json(forged))
                .err()
                .unwrap();
            assert_eq!(error, AppError::validation("request"));
            assert!(
                !serde_json::to_string(&error)
                    .unwrap()
                    .contains("synthetic-secret")
            );
        }
        let mut unknown_connection = args;
        unknown_connection["request"]["connection"]["secretRef"] = json!("synthetic-secret");
        assert!(
            parse::<WriteArgs<VerifyDraftConnection>>(&InvokeBody::Json(unknown_connection))
                .is_err()
        );
        let malformed = json!({"request":{"verificationId":"attempt", "connection":{
            "emailAddress":["synthetic-secret"]
        }}});
        assert_eq!(
            parse::<WriteArgs<VerifyDraftConnection>>(&InvokeBody::Json(malformed))
                .err()
                .unwrap(),
            AppError::validation("request")
        );
        assert!(
            parse::<WriteArgs<CancelDraftVerification>>(&InvokeBody::Json(json!({
                "request":{"verificationId":"attempt"}
            })))
            .is_ok()
        );
        for extra in ["accountId", "connection", "password", "secretRef"] {
            let mut args = json!({"request":{"verificationId":"attempt"}});
            args["request"][extra] = json!("synthetic-secret");
            assert!(parse::<WriteArgs<CancelDraftVerification>>(&InvokeBody::Json(args)).is_err());
        }
    }

    #[test]
    fn email_commands_accept_only_their_named_arguments() {
        let list = parse::<EmailListArgs>(&InvokeBody::Json(json!({
            "query": {"folderRole":"inbox", "limit":100, "text":"中文"}
        })))
        .unwrap();
        assert_eq!(list.query.limit, Some(100));
        assert_eq!(list.query.text.as_deref(), Some("中文"));
        let id = uuid::Uuid::new_v4().to_string();
        let detail = parse::<EmailGetArgs>(&InvokeBody::Json(json!({"emailId":id}))).unwrap();
        assert_eq!(detail.email_id, id);
        for body in [
            json!({}),
            json!({"query":null}),
            json!({"query":{}, "actor":"forged"}),
        ] {
            let error = parse::<EmailListArgs>(&InvokeBody::Json(body))
                .err()
                .unwrap();
            assert_eq!(error, AppError::validation("request"));
        }
        assert!(parse::<EmailGetArgs>(&InvokeBody::Json(json!({"accountId":id}))).is_err());
        assert!(
            parse::<EmailGetArgs>(&InvokeBody::Json(json!({"emailId":id,"path":"secret"})))
                .is_err()
        );
        let token = uuid::Uuid::new_v4().to_string();
        let request_id = uuid::Uuid::new_v4().to_string();
        let link = parse::<LinkOpenArgs>(&InvokeBody::Json(json!({
            "emailId":id,
            "index":0,
            "documentToken":token,
            "requestId":request_id
        })))
        .unwrap();
        assert_eq!(link.email_id, id);
        assert_eq!(link.index, 0);
        assert!(
            parse::<LinkRequestArgs>(&InvokeBody::Json(json!({
                "emailId": id, "index": 0, "documentToken": token
            })))
            .is_ok()
        );
        for body in [
            json!({"emailId":id,"index":0}),
            json!({"emailId":id,"index":0,"documentToken":token,"url":"https://example.invalid"}),
            json!({"emailId":id,"index":-1,"documentToken":token}),
        ] {
            assert!(parse::<LinkRequestArgs>(&InvokeBody::Json(body)).is_err());
        }
        for body in [
            json!({"emailId":id,"index":-1,"documentToken":token,"requestId":request_id}),
            json!({"emailId":id,"index":0,"documentToken":token}),
            json!({"emailId":id,"index":0,"documentToken":token,"requestId":request_id,"url":"https://untrusted.invalid"}),
        ] {
            assert!(parse::<LinkOpenArgs>(&InvokeBody::Json(body)).is_err());
        }
    }
}

/// Shows a sample notification with the saved settings, so the user can see
/// (and the system can ask for permission to show) what new mail will look like.
#[tauri::command]
pub(crate) async fn notifications_test(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args =
        authorize(&window, "notifications_test").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(match args {
        Ok(_) => state.settings(|store| store.get()).await.map(|snapshot| {
            crate::notifications::test(
                &app,
                &snapshot.settings.notifications,
                snapshot.effective_locale,
            )
        }),
        Err(error) => Err(error),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SoundArgs {
    sound: mailx_core::NotificationSound,
}

/// Plays one of MailX's own notification sounds; the system sound and "none"
/// play nothing here.
#[tauri::command]
pub(crate) async fn notifications_preview_sound(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "notifications_preview_sound")
        .and_then(|_| parse::<SoundArgs>(request.body()));
    Ok(respond(
        args.map(|args| crate::notifications::preview(args.sound)),
    ))
}

// ------------------------------------------------------------ translation

/// The saved settings, never anything the webview sends, plus the UI language
/// as its wire code.
async fn translation_inputs(
    state: &DesktopState,
) -> Result<(mailx_core::settings::TranslationSettings, String), AppError> {
    let snapshot = state.settings(|store| store.get()).await?;
    let language = serde_json::to_value(snapshot.effective_locale)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
    Ok((snapshot.settings.translation, language))
}

/// The model translation would use, resolved only when the saved service is
/// `ai`, so the other services never depend on the AI service building.
async fn translation_ai_target(
    state: &DesktopState,
    settings: &mailx_core::settings::TranslationSettings,
) -> Result<Option<mailx_core::AiModelTarget>, AppError> {
    if settings.provider != Some(mailx_core::settings::TranslationProviderId::Ai) {
        return Ok(None);
    }
    match state.ai()?.translation_target().await {
        Ok(target) => Ok(Some(target)),
        Err(error) if error.code == ErrorCode::AiNotConfigured => {
            Err(AppError::new(ErrorCode::TranslationNotConfigured))
        }
        Err(error) => Err(error),
    }
}

/// Which connection `ai` translation would use, from the settings alone.
async fn translation_ai_binding(
    state: &DesktopState,
    settings: &mailx_core::settings::TranslationSettings,
) -> Result<Option<mailx_core::settings::AiConsent>, AppError> {
    if settings.provider != Some(mailx_core::settings::TranslationProviderId::Ai) {
        return Ok(None);
    }
    state.ai()?.translation_binding().await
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
    key: mailx_core::secrets::SecretValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetTranslationProxyPasswordArgs {
    password: mailx_core::secrets::SecretValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveTranslationKeyArgs {
    provider: mailx_core::settings::TranslationProviderId,
}

#[tauri::command]
pub(crate) async fn translation_status(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::TranslationStatus>, ()> {
    let args = authorize(&window, "translation_status")
        .and_then(|_| parse::<EmailGetArgs>(request.body()));
    Ok(respond(
        async {
            let args = args?;
            let (settings, language) = translation_inputs(&state).await?;
            let ai = translation_ai_binding(&state, &settings).await?;
            state
                .core()?
                .translation_status(args.email_id, settings, language, ai)
                .await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn translation_translate(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::TranslationStatus>, ()> {
    let args = authorize(&window, "translation_translate")
        .and_then(|_| parse::<TranslateArgs>(request.body()));
    Ok(respond(
        async {
            let args = args?;
            let (settings, language) = translation_inputs(&state).await?;
            let ai = translation_ai_target(&state, &settings).await?;
            state
                .core()?
                .translate_email(args.email_id, settings, language, args.target_language, ai)
                .await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn translation_cancel(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "translation_cancel")
        .and_then(|_| parse::<EmailGetArgs>(request.body()));
    Ok(respond(args.and_then(|args| {
        if !window_access::valid_email_id(&args.email_id) {
            return Err(AppError::validation("emailId"));
        }
        state.core()?.cancel_translation(&args.email_id);
        Ok(())
    })))
}

#[tauri::command]
pub(crate) async fn translation_clear(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args =
        authorize(&window, "translation_clear").and_then(|_| parse::<EmailGetArgs>(request.body()));
    Ok(respond(
        async { state.core()?.clear_translation(args?.email_id).await }.await,
    ))
}

#[tauri::command]
pub(crate) async fn translation_clear_all(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "translation_clear_all")
        .and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(
        async {
            args?;
            state.core()?.clear_translations().await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn translation_cache_stats(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::TranslationCacheStats>, ()> {
    let args = authorize(&window, "translation_cache_stats")
        .and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(
        async {
            args?;
            state.core()?.translation_cache_stats().await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn translation_keys(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<mailx_core::TranslationKeyState>>, ()> {
    let args =
        authorize(&window, "translation_keys").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(
        async {
            args?;
            state.core()?.translation_keys().await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn translation_set_key(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<mailx_core::TranslationKeyState>>, ()> {
    let args = authorize(&window, "translation_set_key")
        .and_then(|_| parse::<SetTranslationKeyArgs>(request.body()));
    Ok(respond(
        async {
            let args = args?;
            let core = state.core()?;
            core.set_translation_key(args.provider, args.key).await?;
            core.translation_keys().await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn translation_remove_key(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<mailx_core::TranslationKeyState>>, ()> {
    let args = authorize(&window, "translation_remove_key")
        .and_then(|_| parse::<RemoveTranslationKeyArgs>(request.body()));
    Ok(respond(
        async {
            let args = args?;
            let core = state.core()?;
            core.remove_translation_key(args.provider).await?;
            core.translation_keys().await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn translation_proxy_password(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::TranslationProxyPasswordState>, ()> {
    let args = authorize(&window, "translation_proxy_password")
        .and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(
        async {
            args?;
            state.core()?.translation_proxy_password().await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn translation_set_proxy_password(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::TranslationProxyPasswordState>, ()> {
    let args = authorize(&window, "translation_set_proxy_password")
        .and_then(|_| parse::<SetTranslationProxyPasswordArgs>(request.body()));
    Ok(respond(
        async {
            state
                .core()?
                .set_translation_proxy_password(args?.password)
                .await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn translation_remove_proxy_password(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::TranslationProxyPasswordState>, ()> {
    let args = authorize(&window, "translation_remove_proxy_password")
        .and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(
        async {
            args?;
            state.core()?.remove_translation_proxy_password().await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn translation_test(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::TranslationTest>, ()> {
    let args =
        authorize(&window, "translation_test").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(
        Box::pin(async {
            args?;
            let (settings, _) = translation_inputs(&state).await?;
            let ai = translation_ai_target(&state, &settings).await?;
            state.core()?.test_translation(settings, ai).await
        })
        .await,
    ))
}

// --------------------------------------------------------------------- ai

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AiIdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AiDefaultModelArgs {
    model: Option<mailx_core::AiModelRef>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AiRouteArgs {
    route: mailx_core::settings::ServiceRoute,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AiPasswordArgs {
    password: mailx_core::secrets::SecretValue,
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
    source: mailx_core::AiModelSource,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AiTestArgs {
    connection_id: String,
    model_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AiProviderArgs {
    provider_id: String,
}

#[tauri::command]
pub(crate) async fn ai_state(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::AiState>, ()> {
    let args = authorize(&window, "ai_state").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(
        async {
            args?;
            state.ai()?.state().await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn ai_save_connection(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::SavedAiConnection>, ()> {
    let args = authorize(&window, "ai_save_connection")
        .and_then(|_| parse::<WriteArgs<mailx_core::SaveAiConnection>>(request.body()));
    Ok(respond(
        async { state.ai()?.save_connection(args?.request).await }.await,
    ))
}

#[tauri::command]
pub(crate) async fn ai_remove_connection(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::AiState>, ()> {
    let args =
        authorize(&window, "ai_remove_connection").and_then(|_| parse::<AiIdArgs>(request.body()));
    Ok(respond(
        async { state.ai()?.remove_connection(&args?.id).await }.await,
    ))
}

#[tauri::command]
pub(crate) async fn ai_set_default_model(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::AiState>, ()> {
    let args = authorize(&window, "ai_set_default_model")
        .and_then(|_| parse::<AiDefaultModelArgs>(request.body()));
    Ok(respond(
        async { state.ai()?.set_default_model(args?.model).await }.await,
    ))
}

#[tauri::command]
pub(crate) async fn ai_set_translation_model(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::AiState>, ()> {
    let args = authorize(&window, "ai_set_translation_model")
        .and_then(|_| parse::<AiDefaultModelArgs>(request.body()));
    Ok(respond(
        async { state.ai()?.set_translation_model(args?.model).await }.await,
    ))
}

#[tauri::command]
pub(crate) async fn ai_set_route(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::AiState>, ()> {
    let args =
        authorize(&window, "ai_set_route").and_then(|_| parse::<AiRouteArgs>(request.body()));
    Ok(respond(
        async { state.ai()?.set_route(args?.route).await }.await,
    ))
}

#[tauri::command]
pub(crate) async fn ai_set_proxy_password(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::AiState>, ()> {
    let args = authorize(&window, "ai_set_proxy_password")
        .and_then(|_| parse::<AiPasswordArgs>(request.body()));
    Ok(respond(
        async { state.ai()?.set_proxy_password(args?.password).await }.await,
    ))
}

#[tauri::command]
pub(crate) async fn ai_remove_proxy_password(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::AiState>, ()> {
    let args = authorize(&window, "ai_remove_proxy_password")
        .and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(
        async {
            args?;
            state.ai()?.remove_proxy_password().await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn ai_catalog(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::AiCatalog>, ()> {
    let args =
        authorize(&window, "ai_catalog").and_then(|_| parse::<AiCatalogArgs>(request.body()));
    Ok(respond(
        async { state.ai()?.catalog(args?.refresh).await }.await,
    ))
}

#[tauri::command]
pub(crate) async fn ai_list_models(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Option<Vec<mailx_core::AiModel>>>, ()> {
    let args = authorize(&window, "ai_list_models")
        .and_then(|_| parse::<AiListModelsArgs>(request.body()));
    Ok(respond(
        async {
            let args = args?;
            state
                .ai()?
                .list_models(&args.connection_id, args.source)
                .await
        }
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn ai_test(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::AiTestResult>, ()> {
    let args = authorize(&window, "ai_test").and_then(|_| parse::<AiTestArgs>(request.body()));
    Ok(respond(
        Box::pin(async {
            let args = args?;
            state.ai()?.test(&args.connection_id, &args.model_id).await
        })
        .await,
    ))
}

#[tauri::command]
pub(crate) async fn ai_provider_icon(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Option<mailx_core::AiProviderIcon>>, ()> {
    let args = authorize(&window, "ai_provider_icon")
        .and_then(|_| parse::<AiProviderArgs>(request.body()));
    Ok(respond(
        async { state.ai()?.provider_icon(&args?.provider_id).await }.await,
    ))
}

#[cfg(test)]
mod future_size_tests {
    use super::*;
    use std::future::Future;

    fn command_future_size<F: Future>(
        _: fn(WebviewWindow, State<'static, DesktopState>, tauri::ipc::Request<'static>) -> F,
    ) -> usize {
        std::mem::size_of::<F>()
    }

    #[test]
    fn verification_command_futures_stay_small_for_windows_ipc_stack() {
        // Tauri's release IPC path passes async command futures by value into
        // `respond_async_serialized` -> `async_runtime::spawn` on the UI thread.
        // Keep the top-level command futures small so Windows's stack is never
        // at risk even before the linker reserve guard.
        const MAX_COMMAND_FUTURE_BYTES: usize = 8 * 1024;
        for (name, size) in [
            (
                "accounts_verify_connection",
                command_future_size(accounts_verify_connection),
            ),
            (
                "accounts_verify_draft_connection",
                command_future_size(accounts_verify_draft_connection),
            ),
            (
                "accounts_discover_ews_settings",
                command_future_size(accounts_discover_ews_settings),
            ),
            (
                "emails_verification_code_status",
                command_future_size(crate::verification_codes::emails_verification_code_status),
            ),
            (
                "identities_verify_smtp",
                command_future_size(crate::identities::identities_verify_smtp),
            ),
            ("translation_test", command_future_size(translation_test)),
            ("ai_test", command_future_size(ai_test)),
        ] {
            assert!(
                size <= MAX_COMMAND_FUTURE_BYTES,
                "{name} future is {size} bytes (limit {MAX_COMMAND_FUTURE_BYTES})"
            );
        }
    }
}
