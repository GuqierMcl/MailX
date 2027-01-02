use mailx_core::{
    Account, ApiResult, AppError, ErrorCode, LocalImportReport, SettingsSnapshot, SystemFont,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tauri::{Emitter, EventTarget, Manager, State, WebviewWindow, ipc::InvokeBody};

use crate::rpc_bridge::desktop_rpc_commands;
use crate::state::{DesktopState, StartupStatus};
use crate::window_access::{self, WindowKind};
use crate::window_chrome::{self, WindowAction, WindowChrome, WindowTheme};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmptyArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs<T> {
    request: T,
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

desktop_rpc_commands!(
    // accounts
    accounts_list,
    accounts_get,
    accounts_create,
    accounts_remove,
    accounts_update_connection,
    accounts_update_profile,
    accounts_set_icon,
    accounts_get_icon,
    accounts_update_route,
    accounts_verify_connection,
    accounts_cancel_verification,
    accounts_verify_draft_connection,
    accounts_cancel_draft_verification,
    accounts_discover_ews_settings,
    accounts_oauth_token_verify,
    accounts_oauth_token_create,
    accounts_oauth_token_reauthorize,
    // folders
    folders_list,
    folders_create,
    folders_rename,
    folders_delete,
    folders_empty,
    folders_role_overrides_get,
    folders_role_overrides_set,
    folders_preferences_set,
    folders_offline_status,
    folders_offline_estimate,
    folders_offline_download,
    folders_offline_retry,
    folders_offline_clear,
    folders_offline_clear_all,
    folders_offline_storage,
    folders_backup_to_local,
    folders_transfer_cancel,
    folders_pinned_reorder,
    folders_reorder,
    folders_order_reset,
    folders_create_local,
    folders_rename_local,
    folders_delete_local,
    local_import_undo,
    // emails, avatars & cache
    emails_list,
    emails_save_to_local,
    emails_overview,
    emails_get,
    emails_get_conversation,
    emails_header_insights,
    emails_fetch_body,
    emails_request_previews,
    emails_warm_body_session,
    emails_set_flag,
    emails_delete,
    emails_undo_delete,
    emails_move,
    emails_undo_move,
    emails_move_batches,
    emails_move_details,
    emails_claim_move_notice,
    emails_recheck_move,
    emails_save_move_original,
    emails_discard_move_flag,
    emails_clear_move_pin,
    emails_archive,
    emails_archive_category,
    emails_migrate_local_archives,
    emails_unarchive,
    emails_undo_archive,
    emails_set_aside,
    emails_unset_aside,
    emails_undo_set_aside,
    emails_snooze,
    emails_unsnooze,
    emails_undo_snooze,
    emails_acknowledge_snooze,
    emails_watch_reply,
    emails_unwatch_reply,
    emails_undo_watch_reply,
    reminders_list,
    reminders_dismiss,
    reminders_snooze,
    emails_set_reply_dismissed,
    emails_set_flags,
    emails_set_tags,
    emails_set_category,
    emails_restore_category,
    emails_mark_scope_read,
    emails_select,
    categories_list,
    categories_create,
    categories_update,
    categories_delete,
    categories_reorder,
    tags_list,
    tags_create,
    tags_update,
    tags_delete,
    tags_reorder,
    rules_list,
    rules_upsert,
    rules_delete,
    rules_reorder,
    rules_preview,
    rules_run,
    rules_ai_draft,
    avatars_get,
    image_cache_clear,
    // sync
    sync_states,
    sync_refresh,
    sync_backfill_tasks,
    sync_load_older_folder,
    sync_control_backfill,
    sync_focus_folder,
    sync_network_online,
    // contacts
    contacts_list,
    contacts_upsert,
    contacts_delete,
    contacts_list_groups,
    contacts_upsert_group,
    contacts_delete_group,
    contacts_list_collected,
    contacts_list_suppressions,
    contacts_set_suppression,
    contacts_import_vcard,
    contacts_export_vcard,
    contacts_merge,
    contacts_import_csv,
    contacts_export_csv,
    contacts_list_stats,
    contacts_list_attachments,
    contacts_list_org_peers,
    contacts_email_context,
    contacts_extract_signature,
    contacts_ai_extract_signature,
    contacts_set_auto_save_preference,
    contacts_list_aggregations,
    contacts_set_aggregation,
    contacts_rename_aggregation,
    contacts_inspect_aggregation,
    contacts_list_sender_rules,
    contacts_set_sender_rule,
    contacts_suggest,
    // settings & network
    settings_get,
    settings_update,
    network_proxy_password,
    network_set_proxy_password,
    network_remove_proxy_password,
    network_test_route,
    // translation
    translation_status,
    translation_translate,
    translation_cancel,
    translation_clear,
    translation_clear_all,
    translation_cache_stats,
    translation_keys,
    translation_set_key,
    translation_remove_key,
    translation_proxy_password,
    translation_set_proxy_password,
    translation_remove_proxy_password,
    translation_test,
    // ai
    ai_state,
    ai_save_connection,
    ai_remove_connection,
    ai_save_model,
    ai_remove_model,
    ai_set_default_model,
    ai_set_translation_model,
    ai_set_route,
    ai_set_proxy_password,
    ai_remove_proxy_password,
    ai_catalog,
    ai_list_models,
    ai_test,
    ai_provider_icon,
    // e2ee sync
    e2ee_sync_status,
    e2ee_sync_save_config,
    e2ee_sync_test_connection,
    e2ee_sync_setup_or_unlock,
    e2ee_sync_run_now,
    e2ee_sync_restore_from_remote,
    e2ee_sync_lock,
    e2ee_sync_disconnect,
    e2ee_sync_change_passphrase,
    e2ee_sync_recovery_key,
    e2ee_sync_reset_passphrase,
    e2ee_sync_clear_remote_secrets,
    // openpgp
    openpgp_state,
    openpgp_preview_import,
    openpgp_import,
    openpgp_delete_key,
    openpgp_export_public_key,
    openpgp_set_sender_key,
    openpgp_set_sender_defaults,
    openpgp_generate_key,
    openpgp_set_expiry,
    openpgp_revoke_key,
    openpgp_lookup_key,
    openpgp_compose_status,
    openpgp_decrypt_message,
);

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderHelpArgs {
    provider_id: String,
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
            .open_url(
                mailx_core::provider_help_url(&args.provider_id)?,
                None::<&str>,
            )
            .map_err(|_| AppError::new(ErrorCode::Internal))
    })))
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

/// Streams every message of a local or remote folder as an mboxrd archive
/// through the native save dialog. Missing or partial bodies are fetched whole
/// first; cancelling deletes the incomplete `.part` temp file.
#[tauri::command]
pub(crate) async fn folders_export_mbox(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::FolderExportOutcome>, ()> {
    use crate::attachment_save::{StreamTempFile, with_extension_if_missing};
    use mailx_core::{FolderExportOutcome, FolderExportStatus};
    use std::sync::{Arc, Mutex};
    use tauri_plugin_dialog::DialogExt;

    let args = authorize(&window, "folders_export_mbox")
        .and_then(|_| parse::<mailx_host_rpc::folders::FolderTransferArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let folder_id = args.folder_id.clone();
        let suggested = state
            .run(move |core| core.folder_export_filename(&folder_id))
            .await?;
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        app.dialog()
            .file()
            .set_parent(&window)
            .set_file_name(save_dialog_name(&suggested))
            .set_can_create_directories(true)
            .save_file(move |path| {
                let _ = reply.send(path);
            });
        let picked = tauri::async_runtime::spawn_blocking(move || answer.recv().ok().flatten())
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let Some(picked) = picked else {
            return Ok(FolderExportOutcome {
                status: FolderExportStatus::Cancelled,
                filename: suggested,
                total_count: 0,
                exported_count: 0,
                skipped_count: 0,
                bytes_written: 0,
                failure_reasons: Vec::new(),
            });
        };
        let destination = picked
            .into_path()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let destination = with_extension_if_missing(destination, "mbox");
        if let Some(job_id) = args.job_id.as_deref()
            && core.consume_folder_transfer_cancel(job_id)
        {
            return Ok(FolderExportOutcome {
                status: FolderExportStatus::Cancelled,
                filename: suggested,
                total_count: 0,
                exported_count: 0,
                skipped_count: 0,
                bytes_written: 0,
                failure_reasons: Vec::new(),
            });
        }
        let temp_file =
            tauri::async_runtime::spawn_blocking(move || StreamTempFile::create(destination))
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))??;
        let writer = Arc::new(Mutex::new(Some(temp_file)));
        let writer_for_chunks = Arc::clone(&writer);
        let outcome = core
            .export_folder_mbox_streaming_deferred(
                &args.folder_id,
                args.job_id.as_deref(),
                move |chunk| {
                    let writer = Arc::clone(&writer_for_chunks);
                    async move {
                        tauri::async_runtime::spawn_blocking(move || {
                            let mut guard = writer
                                .lock()
                                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
                            let file = guard
                                .as_mut()
                                .ok_or_else(|| AppError::new(ErrorCode::StorageUnavailable))?;
                            file.write_chunk(&chunk)
                        })
                        .await
                        .map_err(|_| AppError::new(ErrorCode::Internal))?
                    }
                },
            )
            .await;
        match outcome {
            Ok(outcome) if outcome.status == FolderExportStatus::Saved => {
                let committed = tauri::async_runtime::spawn_blocking(move || {
                    let file = writer
                        .lock()
                        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?
                        .take()
                        .ok_or_else(|| AppError::new(ErrorCode::StorageUnavailable))?;
                    file.commit()
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
                if let Err(err) = committed {
                    if let Some(job_id) = args.job_id.as_deref() {
                        core.emit_folder_export_final(
                            job_id,
                            &args.folder_id,
                            mailx_core::FolderTransferPhase::Failed,
                            &outcome,
                        );
                    }
                    return Err(err);
                }
                if let Some(job_id) = args.job_id.as_deref() {
                    core.emit_folder_export_final(
                        job_id,
                        &args.folder_id,
                        mailx_core::FolderTransferPhase::Complete,
                        &outcome,
                    );
                }
                Ok(outcome)
            }
            Ok(outcome) => {
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    if let Ok(mut guard) = writer.lock() {
                        drop(guard.take());
                    }
                })
                .await;
                Ok(outcome)
            }
            Err(err) => {
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    if let Ok(mut guard) = writer.lock() {
                        drop(guard.take());
                    }
                })
                .await;
                Err(err)
            }
        }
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContactsSaveVcardArgs {
    #[serde(default)]
    contact_ids: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VcardSaveOutcome {
    pub status: crate::attachment_save::SaveOutcome,
    pub count: u32,
}

/// Exports saved contacts (all or selected IDs) as a `.vcf` file through the native save dialog.
#[tauri::command]
pub(crate) async fn contacts_save_vcard_file(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<VcardSaveOutcome>, ()> {
    use crate::attachment_save::{SaveOutcome, with_extension_if_missing, write_atomically};
    use tauri_plugin_dialog::DialogExt;
    let args = authorize(&window, "contacts_save_vcard_file")
        .and_then(|_| parse::<ContactsSaveVcardArgs>(request.body()));
    let result = async {
        let args = args?;
        let exported = match state.core() {
            Ok(core) => core.export_contacts_vcard(args.contact_ids.as_deref())?,
            Err(error) => return Err(error),
        };
        if exported.count == 0 {
            return Ok(VcardSaveOutcome {
                status: SaveOutcome::Saved,
                count: 0,
            });
        }
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        app.dialog()
            .file()
            .set_parent(&window)
            .set_file_name("mailx-contacts.vcf")
            .add_filter("vCard", &["vcf"])
            .set_can_create_directories(true)
            .save_file(move |path| {
                let _ = reply.send(path);
            });
        let picked = tauri::async_runtime::spawn_blocking(move || answer.recv().ok().flatten())
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let Some(picked) = picked else {
            return Ok(VcardSaveOutcome {
                status: SaveOutcome::Cancelled,
                count: 0,
            });
        };
        let destination = picked
            .into_path()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let destination = with_extension_if_missing(destination, "vcf");
        let bytes = exported.vcard_text.into_bytes();
        tauri::async_runtime::spawn_blocking(move || write_atomically(&destination, &bytes))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(VcardSaveOutcome {
            status: SaveOutcome::Saved,
            count: exported.count,
        })
    }
    .await;
    Ok(respond(result))
}

/// Exports saved contacts (all or selected IDs) as a UTF-8 `.csv` file through the native save dialog.
#[tauri::command]
pub(crate) async fn contacts_save_csv_file(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<VcardSaveOutcome>, ()> {
    use crate::attachment_save::{SaveOutcome, with_extension_if_missing, write_atomically};
    use tauri_plugin_dialog::DialogExt;
    let args = authorize(&window, "contacts_save_csv_file")
        .and_then(|_| parse::<ContactsSaveVcardArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let contact_ids = args.contact_ids;
        let exported = tauri::async_runtime::spawn_blocking(move || {
            core.export_contacts_csv(contact_ids.as_deref())
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        if exported.count == 0 {
            return Ok(VcardSaveOutcome {
                status: SaveOutcome::Saved,
                count: 0,
            });
        }
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        app.dialog()
            .file()
            .set_parent(&window)
            .set_file_name("mailx-contacts.csv")
            .add_filter("CSV", &["csv"])
            .set_can_create_directories(true)
            .save_file(move |path| {
                let _ = reply.send(path);
            });
        let picked = tauri::async_runtime::spawn_blocking(move || answer.recv().ok().flatten())
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let Some(picked) = picked else {
            return Ok(VcardSaveOutcome {
                status: SaveOutcome::Cancelled,
                count: 0,
            });
        };
        let destination = picked
            .into_path()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let destination = with_extension_if_missing(destination, "csv");
        let bytes = exported.csv_text.into_bytes();
        tauri::async_runtime::spawn_blocking(move || write_atomically(&destination, &bytes))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(VcardSaveOutcome {
            status: SaveOutcome::Saved,
            count: exported.count,
        })
    }
    .await;
    Ok(respond(result))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareBodyArgs {
    email_id: String,
    move_batch: Option<mailx_core::MoveBatchKey>,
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
        if let Some(batch) = args.move_batch {
            if args.load_remote_images || args.translation.is_some() {
                return Err(AppError::validation("request"));
            }
            let original = mailx_core::MoveOriginal {
                email_id: args.email_id,
                batch,
            };
            return protocol.prepare_move(&state.core()?, original).await;
        }
        let settings = state.settings(|store| store.get()).await?.settings;
        let policy = settings.security.remote_images;
        let allow = match policy {
            mailx_core::RemoteImagePolicy::Automatic => true,
            mailx_core::RemoteImagePolicy::Ask => args.load_remote_images,
            mailx_core::RemoteImagePolicy::Never => false,
        };
        let core = state.core()?;
        let result = protocol
            .prepare_with_images(
                &core,
                args.email_id.clone(),
                allow,
                policy == mailx_core::RemoteImagePolicy::Ask && args.load_remote_images,
                args.translation
                    .map(|target| (target, settings.translation.include_quotes)),
            )
            .await;
        if result.is_ok() {
            crate::inbox_prefetch::after_read(window.app_handle(), &core, args.email_id);
        }
        result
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
pub(crate) async fn emails_body_subresource_status(
    window: WebviewWindow,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::body_protocol::BodySubresourceStatus>, ()> {
    Ok(respond(
        authorize(&window, "emails_body_subresource_status")
            .and_then(|_| parse::<BodyLinksArgs>(request.body()))
            .and_then(|args| protocol.subresource_status(&args.email_id, &args.document_token)),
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
    /// An attachment inside an OpenPGP-encrypted message, decrypted again for
    /// this save (docs/architecture/openpgp.md).
    Decrypted {
        #[serde(rename = "emailId")]
        email_id: String,
        #[serde(rename = "decryptedIndex")]
        decrypted_index: u32,
        #[serde(default)]
        prompt: bool,
    },
    /// A backup of an OpenPGP secret key, protected with the passphrase the
    /// user just chose. Always asks where to save.
    OpenPgpBackup {
        #[serde(rename = "openpgpBackup")]
        request: mailx_core::openpgp::ExportOpenPgpSecretKeyRequest,
    },
    /// The sync recovery phrase, already shown to the user, written to a text
    /// file they pick. Always asks where to save: it is as sensitive as a password.
    SyncRecoveryKey {
        #[serde(rename = "syncRecoveryKeyText")]
        text: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AttachmentRevealArgs {
    token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AttachmentOpenArgs {
    email_id: String,
    #[serde(default)]
    attachment_id: Option<String>,
    #[serde(default)]
    decrypted_index: Option<u32>,
    #[serde(default)]
    confirm: bool,
}

#[derive(serde::Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum AttachmentOpenOutcome {
    Opened {
        #[serde(rename = "fileName")]
        file_name: String,
    },
    ConfirmationRequired {
        #[serde(rename = "fileName")]
        file_name: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
        risk: mailx_core::AttachmentRisk,
        decrypted: bool,
    },
}

/// Opens one attachment with the system default program.
///
/// The webview names only the attachment identifier — never a path or file
/// name — so a compromised page cannot point `open_path` at arbitrary files.
/// Bytes are fetched and validated from the core before anything touches disk.
/// Risky files (by extension, MIME or magic signature) and decrypted OpenPGP
/// attachments require explicit confirmation before writing a temporary copy
/// into MailX's own `opened-attachments` folder.
#[tauri::command]
pub(crate) async fn attachments_open(
    window: WebviewWindow,
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<AttachmentOpenOutcome>, ()> {
    use mailx_core::{AttachmentCopyKey, StageRequest, attachment_part_index};
    use tauri_plugin_opener::OpenerExt;
    let args = authorize(&window, "attachments_open")
        .and_then(|_| parse::<AttachmentOpenArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let (key, decrypted) = match (&args.attachment_id, args.decrypted_index) {
            (Some(attachment_id), None) => {
                let part = attachment_part_index(&args.email_id, attachment_id)
                    .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
                (AttachmentCopyKey::regular(&args.email_id, part)?, false)
            }
            (None, Some(index)) => (AttachmentCopyKey::decrypted(&args.email_id, index)?, true),
            _ => return Err(AppError::validation("attachmentId")),
        };
        let file = match (&args.attachment_id, args.decrypted_index) {
            (Some(attachment_id), None) => {
                core.attachment_content(args.email_id.clone(), attachment_id.clone())
                    .await?
            }
            (None, Some(index)) => {
                core.openpgp_decrypted_attachment(args.email_id.clone(), index)
                    .await?
            }
            _ => return Err(AppError::validation("attachmentId")),
        };
        let risk =
            mailx_core::attachment_risk(&file.info.file_name, &file.info.mime_type, &file.bytes);
        if (risk.is_risky() || decrypted) && !args.confirm {
            return Ok(AttachmentOpenOutcome::ConfirmationRequired {
                file_name: file.info.file_name,
                mime_type: file.info.mime_type,
                risk,
                decrypted,
            });
        }
        let store = state.attachment_store()?;
        let file_name = file.info.file_name;
        let outcome_name = file_name.clone();
        let bytes = file.bytes;
        let staged = tauri::async_runtime::spawn_blocking(move || {
            store.stage(StageRequest {
                key: &key,
                file_name: &file_name,
                bytes: &bytes,
                opened_at: mailx_core::unix_now(),
            })
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        app.opener()
            .open_path(staged.path.to_string_lossy().as_ref(), None::<&str>)
            .map_err(|_| AppError::new(ErrorCode::AttachmentOpenFailed))?;
        Ok(AttachmentOpenOutcome::Opened {
            file_name: outcome_name,
        })
    }
    .await;
    Ok(respond(result))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AttachmentCopyArgs {
    email_id: String,
    #[serde(default)]
    attachment_id: Option<String>,
    #[serde(default)]
    decrypted_index: Option<u32>,
    #[serde(default)]
    confirm: bool,
}

#[derive(serde::Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum AttachmentCopyOutcome {
    Copied {
        #[serde(rename = "fileName")]
        file_name: String,
    },
    ConfirmationRequired {
        #[serde(rename = "fileName")]
        file_name: String,
        decrypted: bool,
    },
}

/// Stages one attachment as a writable owner-only local copy inside MailX's
/// managed attachment store and places its file reference on the OS clipboard.
/// Decrypted OpenPGP attachments require explicit confirmation before writing
/// a temporary plaintext copy (24-hour retention + clipboard history exclusion).
#[tauri::command]
pub(crate) async fn attachments_copy(
    window: WebviewWindow,
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<AttachmentCopyOutcome>, ()> {
    use mailx_core::{AttachmentCopyKey, StageRequest, attachment_part_index};
    let args = authorize(&window, "attachments_copy")
        .and_then(|_| parse::<AttachmentCopyArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let (key, decrypted, file) = match (&args.attachment_id, args.decrypted_index) {
            (Some(attachment_id), None) => {
                let part = attachment_part_index(&args.email_id, attachment_id)
                    .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
                let key = AttachmentCopyKey::regular_copy(&args.email_id, part)?;
                let file = core
                    .attachment_content(args.email_id.clone(), attachment_id.clone())
                    .await?;
                (key, false, file)
            }
            (None, Some(index)) => {
                let key = AttachmentCopyKey::decrypted_copy(&args.email_id, index)?;
                let file = core
                    .openpgp_decrypted_attachment(args.email_id.clone(), index)
                    .await?;
                (key, true, file)
            }
            _ => return Err(AppError::validation("attachmentId")),
        };
        if decrypted && !args.confirm {
            return Ok(AttachmentCopyOutcome::ConfirmationRequired {
                file_name: file.info.file_name,
                decrypted: true,
            });
        }
        let store = state.attachment_store()?;
        let file_name = file.info.file_name;
        let outcome_name = file_name.clone();
        let bytes = file.bytes;
        tauri::async_runtime::spawn_blocking(move || {
            let staged = store.stage_copy(StageRequest {
                key: &key,
                file_name: &file_name,
                bytes: &bytes,
                opened_at: mailx_core::unix_now(),
            })?;
            crate::verification_codes::write_clipboard_files(&app, &[staged.path], decrypted)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(AttachmentCopyOutcome::Copied {
            file_name: outcome_name,
        })
    }
    .await;
    Ok(respond(result))
}

struct ChannelAttachmentSink {
    tx: tokio::sync::mpsc::Sender<Vec<u8>>,
}

impl mailx_core::AttachmentSink for ChannelAttachmentSink {
    fn on_chunk<'a>(
        &'a mut self,
        chunk: &'a [u8],
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AppError>> + Send + 'a>>
    {
        let owned = chunk.to_vec();
        Box::pin(async move {
            self.tx
                .send(owned)
                .await
                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))
        })
    }
}

/// Streams one attachment into `temp` on a dedicated blocking disk writer task
/// with bounded backpressure, returning the populated `StreamTempFile` ready
/// for atomic commit.
async fn stream_attachment_to_temp(
    core: mailx_core::MailxCore,
    email_id: String,
    attachment_id: String,
    temp: crate::attachment_save::StreamTempFile,
) -> Result<crate::attachment_save::StreamTempFile, AppError> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(8);
    let writer_task = tauri::async_runtime::spawn_blocking(move || {
        let mut temp = temp;
        while let Some(chunk) = rx.blocking_recv() {
            temp.write_chunk(&chunk)?;
        }
        Ok::<_, AppError>(temp)
    });
    let mut sink = ChannelAttachmentSink { tx };
    let streamed = core
        .attachment_content_streaming(email_id, attachment_id, &mut sink)
        .await;
    drop(sink);
    let written = writer_task
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?;
    match (streamed, written) {
        (Ok(_), Ok(temp)) => Ok(temp),
        // Preserve a disk write error (e.g. ENOSPC) when the channel closed because the writer failed.
        (_, Err(err)) => Err(err),
        (Err(err), Ok(temp)) => {
            drop(temp);
            Err(err)
        }
    }
}

/// Writes one attachment to the destination the user picked in the save
/// dialog, streaming its payload straight to the temporary file.
async fn write_attachment_to(
    core: mailx_core::MailxCore,
    email_id: String,
    attachment_id: String,
    destination: std::path::PathBuf,
) -> Result<(), AppError> {
    let temp = tauri::async_runtime::spawn_blocking({
        let destination = destination.clone();
        move || crate::attachment_save::StreamTempFile::create(destination)
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::Internal))??;
    let temp = stream_attachment_to_temp(core, email_id, attachment_id, temp).await?;
    tauri::async_runtime::spawn_blocking(move || temp.commit())
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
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
        AttachmentSaveOutcome, picked_destination, usable_directory, write_atomically,
        write_atomically_private, write_unique_in_dir,
    };
    use tauri_plugin_dialog::DialogExt;

    /// What a save writes: decoded bytes already in hand (archive, decrypted
    /// attachment, secret), or one attachment whose payload streams straight
    /// to the file from its source.
    enum PendingSave {
        Bytes {
            bytes: Vec<u8>,
            private: bool,
        },
        Attachment {
            email_id: String,
            attachment_id: String,
        },
    }

    let args = authorize(&window, "attachments_save")
        .and_then(|_| parse::<AttachmentArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        // Metadata is checked before any dialog opens.
        let (name, content, force_prompt) = match args {
            AttachmentArgs::Single {
                email_id,
                attachment_id,
                prompt,
            } => {
                // Only the metadata is loaded here; the payload is streamed
                // when the save actually writes the file.
                let info = core
                    .attachment_info(email_id.clone(), attachment_id.clone())
                    .await?;
                (
                    info.file_name,
                    PendingSave::Attachment {
                        email_id,
                        attachment_id,
                    },
                    prompt,
                )
            }
            AttachmentArgs::Archive {
                email_id,
                attachment_ids,
                prompt,
            } => (
                "attachments.zip".to_owned(),
                PendingSave::Bytes {
                    bytes: core.attachment_archive(email_id, attachment_ids).await?,
                    private: false,
                },
                prompt,
            ),
            AttachmentArgs::Decrypted {
                email_id,
                decrypted_index,
                prompt,
            } => {
                let file = core
                    .openpgp_decrypted_attachment(email_id, decrypted_index)
                    .await?;
                (
                    file.info.file_name,
                    PendingSave::Bytes {
                        bytes: file.bytes,
                        private: false,
                    },
                    prompt,
                )
            }
            AttachmentArgs::SyncRecoveryKey { text } => (
                "MailX-sync-recovery-key.txt".to_owned(),
                PendingSave::Bytes {
                    bytes: text.into_bytes(),
                    private: true,
                },
                true,
            ),
            AttachmentArgs::OpenPgpBackup { request } => {
                let core = core.clone();
                let file =
                    tokio::task::spawn_blocking(move || core.openpgp_export_secret_key(request))
                        .await
                        .map_err(|_| {
                            mailx_core::AppError::new(mailx_core::ErrorCode::Internal)
                        })??;
                (
                    file.info.file_name,
                    PendingSave::Bytes {
                        bytes: file.bytes,
                        private: true,
                    },
                    true,
                )
            }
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
                match &content {
                    PendingSave::Bytes { bytes, .. } => {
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
                    }
                    PendingSave::Attachment {
                        email_id,
                        attachment_id,
                    } => {
                        // Validate directory writability before starting any network
                        // stream: only a missing/unwritable directory falls back to
                        // the save dialog; download errors surface directly.
                        let created = tauri::async_runtime::spawn_blocking({
                            let dir = dir.clone();
                            move || crate::attachment_save::StreamTempFile::create_in(&dir)
                        })
                        .await
                        .map_err(|_| AppError::new(ErrorCode::Internal))?;
                        match created {
                            Ok(temp) => {
                                let temp = stream_attachment_to_temp(
                                    core.clone(),
                                    email_id.clone(),
                                    attachment_id.clone(),
                                    temp,
                                )
                                .await?;
                                let destination = tauri::async_runtime::spawn_blocking(move || {
                                    temp.commit_unique(&dir, &direct_name)
                                })
                                .await
                                .map_err(|_| AppError::new(ErrorCode::Internal))??;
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
        let picked = picked
            .into_path()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let destination =
            tauri::async_runtime::spawn_blocking(move || picked_destination(picked, &name))
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let saved_path = destination.clone();
        match content {
            PendingSave::Bytes { bytes, private } => {
                tauri::async_runtime::spawn_blocking(move || {
                    if private {
                        write_atomically_private(&destination, &bytes)
                    } else {
                        write_atomically(&destination, &bytes)
                    }
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))??;
            }
            PendingSave::Attachment {
                email_id,
                attachment_id,
            } => {
                write_attachment_to(core.clone(), email_id, attachment_id, destination).await?;
            }
        }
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
struct AttachmentImagePreviewArgs {
    email_id: String,
    attachment_id: String,
}

/// Returns a validated passive preview (browser-native format or static PNG
/// fallback) of an image attachment from the local raw copy for the in-app
/// lightbox.
#[tauri::command]
pub(crate) async fn attachments_preview_image(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<tauri::ipc::Response, AppError> {
    authorize(&window, "attachments_preview_image")?;
    let args = parse::<AttachmentImagePreviewArgs>(request.body())?;
    let core = state.core()?;
    let image = core
        .attachment_image_preview(args.email_id, args.attachment_id)
        .await?;
    Ok(tauri::ipc::Response::new(image.bytes))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BodyImagePreviewArgs {
    email_id: String,
    document_token: String,
    source: crate::body_protocol::BodyImageSource,
}

/// Returns a validated raster image bound to an active body document token for
/// the main-window in-app lightbox.
#[tauri::command]
pub(crate) async fn emails_preview_body_image(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<tauri::ipc::Response, AppError> {
    authorize(&window, "emails_preview_body_image")?;
    let args = parse::<BodyImagePreviewArgs>(request.body())?;
    let core = state.core()?;
    let policy = state
        .settings(|store| store.get())
        .await
        .map(|snapshot| snapshot.settings.security.remote_images)
        .unwrap_or(mailx_core::RemoteImagePolicy::Never);
    let image = protocol
        .preview_image(
            &core,
            &args.email_id,
            &args.document_token,
            args.source,
            policy,
        )
        .await?;
    Ok(tauri::ipc::Response::new(image.bytes))
}

/// Returns a validated passive `data:image/...` payload for hydrating an image
/// inside an isolated body frame when legacy WebView2 drops cross-origin
/// iframe subresource requests to `mailx-body`.
#[tauri::command]
pub(crate) async fn emails_hydrate_body_image(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::body_protocol::HydratedBodyImage>, ()> {
    let args = authorize(&window, "emails_hydrate_body_image")
        .and_then(|_| parse::<BodyImagePreviewArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let policy = state
            .settings(|store| store.get())
            .await
            .map(|snapshot| snapshot.settings.security.remote_images)
            .unwrap_or(mailx_core::RemoteImagePolicy::Never);
        protocol
            .hydrate_image(
                &core,
                &args.email_id,
                &args.document_token,
                args.source,
                policy,
            )
            .await
    }
    .await;
    Ok(respond(result))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BodyImageUrlArgs {
    email_id: String,
    document_token: String,
    index: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClipboardWriteTextArgs {
    text: String,
}

/// Copies a validated body image (decoded into bounded RGBA8 pixels) to the
/// native system clipboard.
#[tauri::command]
pub(crate) async fn emails_copy_body_image(
    window: WebviewWindow,
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "emails_copy_body_image")
        .and_then(|_| parse::<BodyImagePreviewArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let policy = state
            .settings(|store| store.get())
            .await
            .map(|snapshot| snapshot.settings.security.remote_images)
            .unwrap_or(mailx_core::RemoteImagePolicy::Never);
        let image = protocol
            .preview_image(
                &core,
                &args.email_id,
                &args.document_token,
                args.source,
                policy,
            )
            .await?;
        tauri::async_runtime::spawn_blocking(move || {
            let decoded = mailx_core::mail::render::decode_rgba(&image)
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
            crate::verification_codes::write_clipboard_image(
                &app,
                decoded.width,
                decoded.height,
                &decoded.rgba,
            )
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(())
    }
    .await;
    Ok(respond(result))
}

/// Saves a body image, or the original of one too large to show, through the
/// native Save As dialog (always prompting for destination) and returns an
/// opaque reveal token on success.
#[tauri::command]
pub(crate) async fn emails_save_body_image(
    window: WebviewWindow,
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::attachment_save::AttachmentSaveOutcome>, ()> {
    use crate::attachment_save::{
        AttachmentSaveOutcome, usable_directory, with_extension_if_missing, write_atomically,
    };
    use tauri_plugin_dialog::DialogExt;
    let args = authorize(&window, "emails_save_body_image")
        .and_then(|_| parse::<BodyImagePreviewArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let snapshot = state.settings(|store| store.get()).await.ok();
        let policy = snapshot
            .as_ref()
            .map(|snap| snap.settings.security.remote_images)
            .unwrap_or(mailx_core::RemoteImagePolicy::Never);
        let (bytes, mime_type) = protocol
            .image_to_save(
                &core,
                &args.email_id,
                &args.document_token,
                &args.source,
                policy,
            )
            .await?;
        let (suggested_name, ext) = protocol
            .suggested_image_filename(
                &core,
                &args.email_id,
                &args.document_token,
                &args.source,
                &mime_type,
            )
            .await;
        let configured_dir = snapshot
            .as_ref()
            .and_then(|snap| usable_directory(snap.settings.general.download_directory.as_deref()));
        let initial_dir = configured_dir.or_else(|| {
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
            .set_file_name(&suggested_name)
            .set_can_create_directories(true);
        if let Some(dir) = initial_dir {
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
        let destination = with_extension_if_missing(
            picked
                .into_path()
                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?,
            ext,
        );
        let saved_path = destination.clone();
        tauri::async_runtime::spawn_blocking(move || write_atomically(&destination, &bytes))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        let token = state.register_attachment_reveal(saved_path);
        Ok(AttachmentSaveOutcome::Saved {
            reveal_token: Some(token),
            used_default_directory: false,
            fallback_from_missing_directory: false,
        })
    }
    .await;
    Ok(respond(result))
}

/// Copies the original `http(s)` URL of a remote body image slot strictly from
/// the local cache without making any network request.
#[tauri::command]
pub(crate) async fn emails_copy_body_image_url(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "emails_copy_body_image_url")
        .and_then(|_| parse::<BodyImageUrlArgs>(request.body()));
    let result = async {
        let args = args?;
        let core = state.core()?;
        let url = protocol
            .resolve_remote_image_url(&core, &args.email_id, args.index, &args.document_token)
            .await?;
        let app = window.app_handle().clone();
        tauri::async_runtime::spawn_blocking(move || {
            crate::verification_codes::write_clipboard(&app, &url)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(())
    }
    .await;
    Ok(respond(result))
}

/// Copies plain text to the native system clipboard from the trusted main window.
#[tauri::command]
pub(crate) async fn clipboard_write_text(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "clipboard_write_text")
        .and_then(|_| parse::<ClipboardWriteTextArgs>(request.body()));
    let result = async {
        let args = args?;
        if args.text.is_empty() || args.text.len() > 2_000_000 {
            return Err(AppError::validation("text"));
        }
        let app = window.app_handle().clone();
        tauri::async_runtime::spawn_blocking(move || {
            crate::verification_codes::write_clipboard(&app, &args.text)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(())
    }
    .await;
    Ok(respond(result))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowPerformArgs {
    action: WindowAction,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WindowSetThemeArgs {
    theme: WindowTheme,
    window_translucency: Option<bool>,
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
    crate::app_icon::settings_changed(app, snapshot);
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
        window_chrome::set_theme(&window, args.theme, args.window_translucency)
            .map_err(|_| AppError::new(ErrorCode::Internal))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mailx_core::{CancelDraftVerification, VerifyAccountConnection, VerifyDraftConnection};
    use mailx_host_rpc::{
        AccountIdArgs as GetArgs,
        emails::{
            ArchiveEmailsArgs, DeleteEmailsArgs, EmailListArgs, FlagName, SelectEmailsArgs,
            SetFlagsArgs,
        },
    };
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
        use mailx_core::provider_help_url;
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
            (
                "aliyun",
                "https://help.aliyun.com/zh/document_detail/36576.html",
            ),
            (
                "aliyun-qiye",
                "https://help.aliyun.com/zh/document_detail/36576.html",
            ),
            ("linuxdo", "https://webmail.linux.do/"),
            ("189", "https://help.189.cn/client/client.html"),
            (
                "yahoo",
                "https://help.yahoo.com/kb/generate-third-party-passwords-sln15241.html",
            ),
            (
                "yandex",
                "https://yandex.com/support/yandex-360/customers/mail/en/mail-clients/others",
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
            "LINUXDO",
            "linux.do",
            "linuxdo/../",
            "189.cn",
            "189/../",
            "189.com",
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
            "ALIYUN",
            "aliyun.com",
            "qiye.aliyun.com",
            "aliyun_qiye",
            "YAHOO",
            "yahoo.com",
            "yahoo.co.jp",
            "ymail.com",
            "YANDEX",
            "yandex.com",
            "yandex.ru",
            "ya.ru",
        ] {
            assert_eq!(
                provider_help_url(provider).unwrap_err(),
                AppError::validation("providerId")
            );
        }
        for provider in [
            "linuxdo",
            "139",
            "icloud",
            "gmail",
            "sina",
            "feishu",
            "lark",
            "aliyun",
            "aliyun-qiye",
            "189",
            "yahoo",
            "yandex",
        ] {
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
        Ok(_) => match state.settings(|store| store.get()).await {
            Ok(snapshot) => {
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    crate::notifications::test(
                        &app,
                        &snapshot.settings.notifications,
                        snapshot.effective_locale,
                    );
                })
                .await
                .map_err(|_| mailx_core::AppError::new(mailx_core::ErrorCode::Internal))
            }
            Err(error) => Err(error),
        },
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

#[tauri::command]
pub(crate) async fn e2ee_backup_export(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::attachment_save::SaveOutcome>, ()> {
    use crate::attachment_save::{SaveOutcome, with_extension_if_missing, write_atomically};
    use tauri_plugin_dialog::DialogExt;

    let args = authorize(&window, "e2ee_backup_export")
        .and_then(|_| parse::<WriteArgs<mailx_core::E2eeBackupExportRequest>>(request.body()));
    let result = async {
        let args = args?;
        let req = args.request;
        let bytes = state
            .run(move |core| {
                core.e2ee_sync()
                    .export_backup(&req.passphrase, req.include_secrets)
            })
            .await?;
        let default_name = format!(
            "mailx-backup-{}.mailxbak",
            chrono::Utc::now().format("%Y%m%d-%H%M%S")
        );
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        app.dialog()
            .file()
            .set_parent(&window)
            .add_filter("MailX Backup", &["mailxbak"])
            .set_file_name(default_name)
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
        let destination = with_extension_if_missing(destination, "mailxbak");
        tauri::async_runtime::spawn_blocking(move || write_atomically(&destination, &bytes))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(SaveOutcome::Saved)
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn e2ee_backup_pick(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Option<mailx_core::E2eePickedBackup>>, ()> {
    use tauri_plugin_dialog::DialogExt;

    let args =
        authorize(&window, "e2ee_backup_pick").and_then(|_| parse::<EmptyArgs>(request.body()));
    let result = async {
        let _ = args?;
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        app.dialog()
            .file()
            .set_parent(&window)
            .add_filter("MailX Backup", &["mailxbak"])
            .pick_file(move |path| {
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
        let meta =
            std::fs::metadata(&path).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        if meta.len() > mailx_core::MAX_BACKUP_FILE_BYTES {
            return Err(AppError::validation("backup"));
        }
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("backup.mailxbak")
            .to_owned();
        let backup_token = state.register_staged_backup(path);
        Ok(Some(mailx_core::E2eePickedBackup {
            backup_token,
            file_name,
            size_bytes: meta.len(),
        }))
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn e2ee_backup_preview(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::E2eeMergePreview>, ()> {
    let args = authorize(&window, "e2ee_backup_preview")
        .and_then(|_| parse::<WriteArgs<mailx_core::E2eeBackupPreviewRequest>>(request.body()));
    let result = async {
        let req = args?.request;
        let path = state
            .resolve_staged_backup(&req.backup_token)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let bytes = tauri::async_runtime::spawn_blocking(move || {
            let meta = std::fs::metadata(&path)
                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
            if meta.len() > mailx_core::MAX_BACKUP_FILE_BYTES {
                return Err(AppError::validation("backup"));
            }
            std::fs::read(&path).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        state
            .run(move |core| {
                core.e2ee_sync().preview_backup(
                    &bytes,
                    req.passphrase.as_ref(),
                    req.recovery_key.as_ref(),
                )
            })
            .await
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn e2ee_backup_import(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::E2eeBackupImportOutcome>, ()> {
    let args = authorize(&window, "e2ee_backup_import")
        .and_then(|_| parse::<WriteArgs<mailx_core::E2eeBackupImportRequest>>(request.body()));
    let result = async {
        let req = args?.request;
        let path = state
            .resolve_staged_backup(&req.backup_token)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let bytes = tauri::async_runtime::spawn_blocking(move || {
            let meta = std::fs::metadata(&path)
                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
            if meta.len() > mailx_core::MAX_BACKUP_FILE_BYTES {
                return Err(AppError::validation("backup"));
            }
            std::fs::read(&path).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        let outcome = state
            .run(move |core| {
                core.e2ee_sync().import_backup(
                    &bytes,
                    req.passphrase.as_ref(),
                    req.recovery_key.as_ref(),
                    req.strategy,
                )
            })
            .await?;
        if outcome.applied_records > 0 {
            crate::updater::refresh_route_in_background(window.app_handle());
        }
        Ok(outcome)
    }
    .await;
    Ok(respond(result))
}

#[cfg(test)]
mod future_size_tests {
    use super::*;
    use std::future::Future;

    fn command_future_size<F: Future>(
        _: fn(
            WebviewWindow,
            State<'static, DesktopState>,
            State<'static, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
            tauri::ipc::Request<'static>,
        ) -> F,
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
                "accounts_oauth_token_verify",
                command_future_size(accounts_oauth_token_verify),
            ),
            (
                "accounts_oauth_token_create",
                command_future_size(accounts_oauth_token_create),
            ),
            (
                "accounts_oauth_token_reauthorize",
                command_future_size(accounts_oauth_token_reauthorize),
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
