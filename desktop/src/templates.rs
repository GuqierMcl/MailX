//! Desktop IPC commands for email templates (sending.md section 17.10).
//! Template editor images are staged with the signature image commands.
use mailx_core::{
    ApiResult, AppError, ErrorCode, MAX_TEMPLATE_ATTACHMENT_BYTES, MAX_TEMPLATE_ATTACHMENTS,
    StagedTemplateAttachment, TemplatesState,
};
use serde::Deserialize;
use tauri::ipc::Response;
use tauri::{AppHandle, Emitter, EventTarget, Manager, State, WebviewWindow};

use crate::commands::{authorize, parse, respond};
use crate::rpc_bridge::desktop_rpc_commands;
use crate::signatures::StagedSignaturePreviews;
use crate::state::DesktopState;
use crate::window_access::{WindowKind, url_allowed};

pub(crate) const TEMPLATES_EVENT: &str = "mailx://templates-changed";

pub(crate) fn emit_templates_changed(app: &AppHandle, state: &TemplatesState) {
    for (label, window) in app.webview_windows() {
        if WindowKind::parse(&label).is_some() && window.url().is_ok_and(|url| url_allowed(&url)) {
            let _ = app.emit_to(
                EventTarget::webview_window(label),
                TEMPLATES_EVENT,
                state.clone(),
            );
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PreviewArgs {
    template_id: Option<String>,
    image_id: String,
}

desktop_rpc_commands!(
    templates_list,
    templates_save,
    templates_delete,
    templates_set_default,
    templates_set_account_default,
    templates_save_from_draft,
    drafts_apply_template,
);

#[tauri::command]
pub(crate) async fn templates_image_preview(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    previews: State<'_, StagedSignaturePreviews>,
    request: tauri::ipc::Request<'_>,
) -> Result<Response, AppError> {
    authorize(&window, "templates_image_preview")?;
    let args = parse::<PreviewArgs>(request.body())?;
    if let Some(bytes) = previews.get(&args.image_id) {
        return Ok(Response::new(bytes));
    }
    let Some(template_id) = args.template_id else {
        return Err(AppError::new(ErrorCode::NotFound));
    };
    let (_mime, bytes) = state
        .run(move |core| core.template_image_preview(&template_id, &args.image_id))
        .await?;
    Ok(Response::new(bytes))
}

/// Main window: opens the file picker for the template editor and stores the
/// chosen files; `null` when cancelled. Nothing is attached to a template
/// until it is saved.
#[tauri::command]
pub(crate) async fn templates_add_attachments(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<ApiResult<Option<Vec<StagedTemplateAttachment>>>, ()> {
    use tauri_plugin_dialog::DialogExt;
    let auth = authorize(&window, "templates_add_attachments");
    let result = async {
        auth?;
        let core = state.core()?;
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        app.dialog()
            .file()
            .set_parent(&window)
            .set_title("添加附件")
            .pick_files(move |paths| {
                let _ = reply.send(paths);
            });
        let picked = tauri::async_runtime::spawn_blocking(move || answer.recv().ok().flatten())
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let Some(picked) = picked else {
            return Ok(None);
        };
        let paths = picked
            .into_iter()
            .take(MAX_TEMPLATE_ATTACHMENTS)
            .map(|path| path.into_path())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let staged = tauri::async_runtime::spawn_blocking(move || {
            paths
                .iter()
                .map(|path| {
                    let (name, bytes) =
                        crate::signatures::read_bounded(path, MAX_TEMPLATE_ATTACHMENT_BYTES)?;
                    core.prepare_template_attachment(&name, &bytes)
                })
                .collect::<Result<Vec<_>, AppError>>()
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(Some(staged))
    }
    .await;
    Ok(respond(result))
}
