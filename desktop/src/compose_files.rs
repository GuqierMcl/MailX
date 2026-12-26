//! Attaching local files to a draft.
//!
//! The page never names a path: a picker the host opens, an OS drop the host
//! receives, or an OS clipboard file list the host reads supplies the files,
//! and the request only says which draft and revision they belong to. The host
//! reads the bytes and the core stores them, so the composer window needs no
//! file-system permission.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mailx_core::InlineImage;
use mailx_core::{AddAttachmentRequest, ApiResult, AppError, Draft, ErrorCode, MailxCore};
use serde::{Deserialize, Serialize};
use tauri::http::HeaderMap;
use tauri::ipc::{InvokeBody, Response};
use tauri::{AppHandle, DragDropEvent, Emitter, EventTarget, Manager, State, WebviewWindow};

use crate::commands::{authorize, parse, respond};
use crate::rpc_bridge::desktop_rpc_commands;
use crate::state::DesktopState;

/// Tells a window about an OS file drag over it: entering, moving, dropping,
/// leaving. The payload never carries a path; the page claims a drop with
/// `attachments_add_dropped` and the drop's id.
pub(crate) const FILES_DROPPED_EVENT: &str = "composer://files-dropped";

/// More than this many paths in one drop or pick is a mistake, not a use case.
const MAX_PATHS: usize = 100;

/// Extensions the body accepts as inline images; the core checks the bytes.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DragPhase {
    Enter,
    Over,
    Drop,
    Leave,
}

/// What the page learns about a drag: where it is (CSS pixels of the window)
/// and what it holds, never which files.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DragNotice {
    drop_id: String,
    phase: DragPhase,
    position: Option<DragPosition>,
    /// Regular files that can be attached.
    files: u32,
    /// Folders and other entries that cannot; they are left out.
    folders: u32,
    /// Every file looks like an image the body can show.
    images: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(crate) struct DragPosition {
    x: f64,
    y: f64,
}

/// One drag the OS reported to a window.
#[derive(Debug)]
struct PendingDrag {
    id: String,
    /// The regular files, in the order the OS gave them.
    paths: Vec<PathBuf>,
    folders: u32,
    images: bool,
    /// Set once the files were released; only then may the page claim them.
    dropped: bool,
}

impl PendingDrag {
    fn new(paths: &[PathBuf]) -> Self {
        let mut files = Vec::new();
        let mut folders = 0;
        for path in paths.iter().take(MAX_PATHS) {
            if std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
                files.push(path.clone());
            } else {
                folders += 1;
            }
        }
        let images = !files.is_empty() && files.iter().all(|path| looks_like_image(path));
        Self {
            id: uuid::Uuid::new_v4().hyphenated().to_string(),
            paths: files,
            folders,
            images,
            dropped: false,
        }
    }

    fn notice(&self, phase: DragPhase, position: Option<DragPosition>) -> DragNotice {
        DragNotice {
            drop_id: self.id.clone(),
            phase,
            position,
            files: u32::try_from(self.paths.len()).unwrap_or(u32::MAX),
            folders: self.folders,
            images: self.images,
        }
    }
}

fn looks_like_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            IMAGE_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// Drags in progress and drops waiting to be claimed, one per window. A new
/// drag replaces whatever the window had, so an unclaimed drop never lingers
/// past the next one.
#[derive(Default)]
pub(crate) struct DroppedFiles {
    pending: Mutex<HashMap<String, PendingDrag>>,
}

impl DroppedFiles {
    /// Records one OS drag event and returns what to tell the page, if anything.
    fn record(
        &self,
        label: &str,
        event: &DragDropEvent,
        position: Option<DragPosition>,
    ) -> Option<DragNotice> {
        let mut pending = self.pending.lock().ok()?;
        match event {
            DragDropEvent::Enter { paths, .. } => {
                let drag = PendingDrag::new(paths);
                let notice = drag.notice(DragPhase::Enter, position);
                pending.insert(label.to_owned(), drag);
                Some(notice)
            }
            DragDropEvent::Over { .. } => pending
                .get(label)
                .filter(|drag| !drag.dropped)
                .map(|drag| drag.notice(DragPhase::Over, position)),
            DragDropEvent::Drop { paths, .. } => {
                // The drop names the files again; it is the authority.
                let mut drag = PendingDrag::new(paths);
                if let Some(previous) = pending.get(label).filter(|drag| !drag.dropped) {
                    drag.id.clone_from(&previous.id);
                }
                drag.dropped = true;
                let notice = drag.notice(DragPhase::Drop, position);
                pending.insert(label.to_owned(), drag);
                Some(notice)
            }
            DragDropEvent::Leave => {
                let drag = pending.remove(label)?;
                if drag.dropped {
                    // Some platforms report a leave after the drop; keep it claimable.
                    pending.insert(label.to_owned(), drag);
                    return None;
                }
                Some(drag.notice(DragPhase::Leave, None))
            }
            _ => None,
        }
    }

    /// The files of this window's drop, if `drop_id` names it. Once only.
    fn take(&self, label: &str, drop_id: &str) -> Option<PendingDrag> {
        let mut pending = self.pending.lock().ok()?;
        let matches = pending
            .get(label)
            .is_some_and(|drag| drag.dropped && drag.id == drop_id);
        if matches { pending.remove(label) } else { None }
    }

    pub(crate) fn forget(&self, label: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(label);
        }
    }
}

/// Called for every OS drag event over the main window or a composer.
pub(crate) fn on_drag_drop(app: &AppHandle, label: &str, event: &DragDropEvent) {
    let Some(dropped) = app.try_state::<DroppedFiles>() else {
        return;
    };
    let position = match event {
        DragDropEvent::Enter { position, .. }
        | DragDropEvent::Over { position }
        | DragDropEvent::Drop { position, .. } => {
            let scale = app
                .get_webview_window(label)
                .and_then(|window| window.scale_factor().ok())
                .unwrap_or(1.0);
            Some(css_position(position.x, position.y, scale))
        }
        _ => None,
    };
    if let Some(notice) = dropped.record(label, event, position) {
        let _ = app.emit_to(
            EventTarget::webview_window(label),
            FILES_DROPPED_EVENT,
            notice,
        );
    }
}

/// The OS reports physical pixels; the page lays out in CSS pixels.
fn css_position(x: f64, y: f64, scale: f64) -> DragPosition {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    DragPosition {
        x: x / scale,
        y: y / scale,
    }
}

// ---------------------------------------------------------------- commands

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestArgs<T> {
    request: T,
}

/// What the page may say about adding: which draft, at which revision.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddFilesRequest {
    draft_id: String,
    expected_revision: u32,
}

/// Opens the native multi-select picker and attaches what the user chose.
/// `None` means the picker was cancelled.
#[tauri::command]
pub(crate) async fn attachments_add(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Option<Draft>>, ()> {
    use tauri_plugin_dialog::DialogExt;
    let args = authorize(&window, "attachments_add").and_then(|kind| {
        let args = parse::<RequestArgs<AddFilesRequest>>(request.body())?;
        crate::window_access::check_draft(kind, "attachments_add", &args.request.draft_id)?;
        Ok(args)
    });
    let result = async {
        let args = args?.request;
        let core = state.core()?;
        // The callback form never blocks the event loop; the wait happens on
        // the blocking pool. A dropped sender reads as "cancelled".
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
            .take(MAX_PATHS)
            .map(|path| path.into_path())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        attach_files(core, args, paths).await
    }
    .await;
    Ok(respond(result))
}

/// Where a drop's files go: the attachment list, or the body as images.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Placement {
    Attachment,
    Inline,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddDroppedRequest {
    draft_id: String,
    expected_revision: u32,
    drop_id: String,
    placement: Placement,
}

/// The draft after a drop was added, the images to insert into the body, and
/// how many images the body refused and were attached instead.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DroppedFilesAdded {
    draft: Draft,
    inserted: Vec<InlineImage>,
    attached_instead: u32,
}

/// Adds the files of the drop `dropId` names to this window's draft. `None`
/// means that drop is gone (claimed already, or replaced by a newer drag).
#[tauri::command]
pub(crate) async fn attachments_add_dropped(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Option<DroppedFilesAdded>>, ()> {
    let args = authorize(&window, "attachments_add_dropped").and_then(|kind| {
        let args = parse::<RequestArgs<AddDroppedRequest>>(request.body())?;
        crate::window_access::check_draft(kind, "attachments_add_dropped", &args.request.draft_id)?;
        Ok(args)
    });
    let result = async {
        let args = args?.request;
        let core = state.core()?;
        let Some(drag) = app
            .try_state::<DroppedFiles>()
            .and_then(|dropped| dropped.take(window.label(), &args.drop_id))
        else {
            return Ok(None);
        };
        let request = AddFilesRequest {
            draft_id: args.draft_id,
            expected_revision: args.expected_revision,
        };
        let placement = args.placement;
        let added = tauri::async_runtime::spawn_blocking(move || {
            add_dropped(&core, request, placement, &drag.paths)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(Some(added))
    }
    .await;
    Ok(respond(result))
}

/// The draft after OS clipboard files were added, the images to insert into
/// the body, and how many folders or non-regular entries were skipped.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClipboardFilesAdded {
    draft: Option<Draft>,
    inserted: Vec<InlineImage>,
    folders: u32,
}

fn add_clipboard_paths(
    core: &MailxCore,
    request: AddFilesRequest,
    paths: &[PathBuf],
) -> Result<Option<ClipboardFilesAdded>, AppError> {
    if paths.is_empty() {
        return Ok(None);
    }
    let mut files = Vec::new();
    let mut folders = 0u32;
    for path in paths.iter().take(MAX_PATHS) {
        if std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
            files.push(path.clone());
        } else {
            folders += 1;
        }
    }
    if files.is_empty() {
        return Ok(Some(ClipboardFilesAdded {
            draft: None,
            inserted: Vec::new(),
            folders,
        }));
    }
    // Copied image files go into the body like an image dropped on the text;
    // everything else, including images the body refuses, stays an attachment.
    let added = add_dropped(core, request, Placement::Inline, &files)?;
    Ok(Some(ClipboardFilesAdded {
        draft: Some(added.draft),
        inserted: added.inserted,
        folders,
    }))
}

/// Reads copied local file paths directly from the OS clipboard, stores valid
/// images as inline images, and attaches every other regular file. `None`
/// means the OS clipboard holds no file list.
#[tauri::command]
pub(crate) async fn attachments_add_clipboard(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Option<ClipboardFilesAdded>>, ()> {
    let args = authorize(&window, "attachments_add_clipboard").and_then(|kind| {
        let args = parse::<RequestArgs<AddFilesRequest>>(request.body())?;
        crate::window_access::check_draft(
            kind,
            "attachments_add_clipboard",
            &args.request.draft_id,
        )?;
        Ok(args)
    });
    let result = async {
        let args = args?.request;
        let core = state.core()?;
        tauri::async_runtime::spawn_blocking(move || {
            let Ok(mut clipboard) = arboard::Clipboard::new() else {
                return Ok(None);
            };
            let Ok(paths) = clipboard.get().file_list() else {
                return Ok(None);
            };
            if paths.is_empty() {
                return Ok(None);
            }
            add_clipboard_paths(&core, args, &paths)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }
    .await;
    Ok(respond(result))
}

/// Stores one attachment whose bytes the page holds (paste of a virtual file).
/// The request body is the raw file bytes; see the header constants.
#[tauri::command]
pub(crate) async fn attachments_add_bytes(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Draft>, ()> {
    let args = authorize(&window, "attachments_add_bytes").and_then(|kind| {
        let (args, file_name) = raw_request(request.headers())?;
        crate::window_access::check_draft(kind, "attachments_add_bytes", &args.draft_id)?;
        let InvokeBody::Raw(bytes) = request.body() else {
            return Err(AppError::validation("request"));
        };
        Ok((args, file_name, bytes.clone()))
    });
    Ok(respond(match args {
        Ok((args, file_name, bytes)) => {
            state
                .run(move |core| {
                    let draft = core.get_draft(&args.draft_id)?;
                    let limit = core.attachment_policy(&draft.account_id)?.max_total_bytes;
                    if bytes.len() as u64 > limit {
                        return Err(AppError::new(ErrorCode::AttachmentTooLarge));
                    }
                    core.add_attachment(
                        AddAttachmentRequest {
                            draft_id: args.draft_id,
                            expected_revision: args.expected_revision,
                            file_name,
                        },
                        &bytes,
                    )
                })
                .await
        }
        Err(error) => Err(error),
    }))
}

desktop_rpc_commands!(attachments_remove, attachments_policy);

// ------------------------------------------------------------ inline images

/// Header names of `inline_images_add_bytes`; the body is the image itself.
const DRAFT_HEADER: &str = "x-mailx-draft-id";
const REVISION_HEADER: &str = "x-mailx-expected-revision";
const FILE_NAME_HEADER: &str = "x-mailx-file-name";

/// The draft after the images were stored, and the `cid:` handles to insert.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InlineImagesAdded {
    draft: Draft,
    inserted: Vec<InlineImage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PreviewArgs {
    draft_id: String,
    attachment_id: String,
}

/// Opens the native image picker and stores the chosen pictures as inline
/// images in one step. `None` means the picker was cancelled.
#[tauri::command]
pub(crate) async fn inline_images_add(
    window: WebviewWindow,
    app: AppHandle,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Option<InlineImagesAdded>>, ()> {
    use tauri_plugin_dialog::DialogExt;
    let args = authorize(&window, "inline_images_add").and_then(|kind| {
        let args = parse::<RequestArgs<AddFilesRequest>>(request.body())?;
        crate::window_access::check_draft(kind, "inline_images_add", &args.request.draft_id)?;
        Ok(args)
    });
    let result = async {
        let args = args?.request;
        let core = state.core()?;
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        app.dialog()
            .file()
            .set_parent(&window)
            .set_title("插入图片")
            .add_filter(
                "图片",
                &["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "ico"],
            )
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
            .take(MAX_PATHS)
            .map(|path| path.into_path())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let added =
            tauri::async_runtime::spawn_blocking(move || insert_from_paths(&core, args, &paths))
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(Some(added))
    }
    .await;
    Ok(respond(result))
}

/// Stores one image whose bytes the page holds (paste, or a file it already
/// read). The request body is the raw image; see the header constants.
#[tauri::command]
pub(crate) async fn inline_images_add_bytes(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<InlineImagesAdded>, ()> {
    let args = authorize(&window, "inline_images_add_bytes").and_then(|kind| {
        let (args, file_name) = raw_request(request.headers())?;
        crate::window_access::check_draft(kind, "inline_images_add_bytes", &args.draft_id)?;
        let InvokeBody::Raw(bytes) = request.body() else {
            return Err(AppError::validation("request"));
        };
        Ok((args, file_name, bytes.clone()))
    });
    Ok(respond(match args {
        Ok((args, file_name, bytes)) => {
            state
                .run(move |core| {
                    let draft = core.get_draft(&args.draft_id)?;
                    let limit = core.attachment_policy(&draft.account_id)?.max_total_bytes;
                    if bytes.len() as u64 > limit {
                        return Err(AppError::new(ErrorCode::AttachmentTooLarge));
                    }
                    add_inline(core, &args, vec![(file_name, bytes)])
                })
                .await
        }
        Err(error) => Err(error),
    }))
}

/// The validated preview of an inline image, as raw bytes. A failure rejects
/// the call with the serialized `AppError`.
#[tauri::command]
pub(crate) async fn inline_image_preview(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<Response, AppError> {
    let kind = authorize(&window, "inline_image_preview")?;
    let args = parse::<PreviewArgs>(request.body())?;
    crate::window_access::check_draft(kind, "inline_image_preview", &args.draft_id)?;
    let (_media_type, bytes) = state
        .run(move |core| core.inline_image_preview(&args.draft_id, &args.attachment_id))
        .await?;
    Ok(Response::new(bytes))
}

/// Reads the draft, revision and file name the page put in the headers.
fn raw_request(headers: &HeaderMap) -> Result<(AddFilesRequest, String), AppError> {
    let text = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| AppError::validation("request"))
    };
    let draft_id = text(DRAFT_HEADER)?.to_owned();
    let expected_revision = text(REVISION_HEADER)?
        .parse::<u32>()
        .map_err(|_| AppError::validation("request"))?;
    let file_name = percent_encoding::percent_decode_str(text(FILE_NAME_HEADER)?)
        .decode_utf8()
        .map_err(|_| AppError::validation("request"))?
        .into_owned();
    if file_name.is_empty() {
        return Err(AppError::validation("request"));
    }
    Ok((
        AddFilesRequest {
            draft_id,
            expected_revision,
        },
        file_name,
    ))
}

fn insert_from_paths(
    core: &MailxCore,
    request: AddFilesRequest,
    paths: &[PathBuf],
) -> Result<InlineImagesAdded, AppError> {
    if paths.is_empty() {
        return Err(AppError::validation("files"));
    }
    let draft = core.get_draft(&request.draft_id)?;
    let limit = core.attachment_policy(&draft.account_id)?.max_total_bytes;
    let files = paths
        .iter()
        .map(|path| read_file(path, limit))
        .collect::<Result<Vec<_>, _>>()?;
    add_inline(core, &request, files)
}

fn add_inline(
    core: &MailxCore,
    request: &AddFilesRequest,
    files: Vec<(String, Vec<u8>)>,
) -> Result<InlineImagesAdded, AppError> {
    let (draft, inserted) =
        core.add_inline_images(&request.draft_id, request.expected_revision, files)?;
    Ok(InlineImagesAdded { draft, inserted })
}

async fn attach_files(
    core: MailxCore,
    request: AddFilesRequest,
    paths: Vec<PathBuf>,
) -> Result<Option<Draft>, AppError> {
    let draft = tauri::async_runtime::spawn_blocking(move || add_all(&core, request, &paths))
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
    Ok(Some(draft))
}

/// Adds the files one by one, each against the revision the previous one
/// produced. The first failure stops the rest; what was already added stays
/// (the page reloads the draft after an error).
fn add_all(
    core: &MailxCore,
    request: AddFilesRequest,
    paths: &[PathBuf],
) -> Result<Draft, AppError> {
    let draft = core.get_draft(&request.draft_id)?;
    let limit = core.attachment_policy(&draft.account_id)?.max_total_bytes;
    let mut revision = request.expected_revision;
    let mut latest = None;
    for path in paths {
        let (file_name, bytes) = read_file(path, limit)?;
        let added = core.add_attachment(
            AddAttachmentRequest {
                draft_id: request.draft_id.clone(),
                expected_revision: revision,
                file_name,
            },
            &bytes,
        )?;
        revision = added.revision;
        latest = Some(added);
    }
    match latest {
        Some(draft) => Ok(draft),
        None => Err(AppError::validation("files")),
    }
}

/// Adds a drop's files. Placed inline, the images the body can show go in as
/// one batch, last: adding anything after them would drop them again, since
/// the saved body does not reference them yet. The rest, including images the
/// body refuses, are attached one by one first. Every file is read before
/// anything is added; a failure while adding stops the rest and keeps what
/// was already added (the page reloads the draft after an error).
fn add_dropped(
    core: &MailxCore,
    request: AddFilesRequest,
    placement: Placement,
    paths: &[PathBuf],
) -> Result<DroppedFilesAdded, AppError> {
    let draft = core.get_draft(&request.draft_id)?;
    let limit = core.attachment_policy(&draft.account_id)?.max_total_bytes;
    let mut total = 0u64;
    let mut attach = Vec::new();
    let mut inline = Vec::new();
    let mut attached_instead = 0;
    for path in paths {
        let (file_name, bytes) = read_file(path, limit)?;
        total = total.saturating_add(bytes.len() as u64);
        if total > limit {
            return Err(AppError::new(ErrorCode::AttachmentTooLarge));
        }
        if placement == Placement::Inline {
            if MailxCore::inline_image_supported(&bytes) {
                inline.push((file_name, bytes));
                continue;
            }
            attached_instead += 1;
        }
        attach.push((file_name, bytes));
    }
    let mut revision = request.expected_revision;
    let mut latest = None;
    for (file_name, bytes) in attach {
        let added = core.add_attachment(
            AddAttachmentRequest {
                draft_id: request.draft_id.clone(),
                expected_revision: revision,
                file_name,
            },
            &bytes,
        )?;
        revision = added.revision;
        latest = Some(added);
    }
    let mut inserted = Vec::new();
    if !inline.is_empty() {
        let (added, images) = core.add_inline_images(&request.draft_id, revision, inline)?;
        latest = Some(added);
        inserted = images;
    }
    match latest {
        Some(draft) => Ok(DroppedFilesAdded {
            draft,
            inserted,
            attached_instead,
        }),
        None => Err(AppError::validation("files")),
    }
}

/// Reads a regular file whole, refusing anything larger than `limit` before
/// it is read so a huge file never fills memory.
fn read_file(path: &Path, limit: u64) -> Result<(String, Vec<u8>), AppError> {
    let unreadable = || AppError::new(ErrorCode::StorageUnavailable);
    let metadata = std::fs::metadata(path).map_err(|_| unreadable())?;
    if !metadata.is_file() {
        return Err(AppError::validation("files"));
    }
    if metadata.len() > limit {
        return Err(AppError::new(ErrorCode::AttachmentTooLarge));
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| AppError::validation("files"))?;
    let bytes = std::fs::read(path).map_err(|_| unreadable())?;
    Ok((file_name, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mailx-drop-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn enter(file: &Path) -> DragDropEvent {
        DragDropEvent::Enter {
            paths: vec![file.to_path_buf()],
            position: tauri::PhysicalPosition::new(0.0, 0.0),
        }
    }

    fn drop_event(file: &Path) -> DragDropEvent {
        DragDropEvent::Drop {
            paths: vec![file.to_path_buf()],
            position: tauri::PhysicalPosition::new(0.0, 0.0),
        }
    }

    #[test]
    fn a_drop_is_claimed_once_by_its_id_and_per_window() {
        let dir = temp_dir("claim");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"a").unwrap();
        let dropped = DroppedFiles::default();
        let entered = dropped.record("main", &enter(&file), None).unwrap();
        // Hovering is not a drop: nothing can be claimed yet.
        assert!(dropped.take("main", &entered.drop_id).is_none());
        let released = dropped.record("main", &drop_event(&file), None).unwrap();
        assert_eq!(released.drop_id, entered.drop_id);
        assert_eq!(released.phase, DragPhase::Drop);
        // A leave after the drop does not discard it.
        assert!(
            dropped
                .record("main", &DragDropEvent::Leave, None)
                .is_none()
        );
        assert!(dropped.take("composer-x", &released.drop_id).is_none());
        assert!(dropped.take("main", "other").is_none());
        assert_eq!(
            dropped.take("main", &released.drop_id).unwrap().paths,
            vec![file.clone()]
        );
        assert!(dropped.take("main", &released.drop_id).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_drag_replaces_an_unclaimed_drop_and_a_leave_clears_a_hover() {
        let dir = temp_dir("replace");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"a").unwrap();
        let dropped = DroppedFiles::default();
        let first = dropped.record("main", &drop_event(&file), None).unwrap();
        let second = dropped.record("main", &enter(&file), None).unwrap();
        assert_ne!(first.drop_id, second.drop_id);
        assert!(dropped.take("main", &first.drop_id).is_none());
        let left = dropped.record("main", &DragDropEvent::Leave, None).unwrap();
        assert_eq!((left.phase, left.position), (DragPhase::Leave, None));
        assert!(
            dropped
                .record(
                    "main",
                    &DragDropEvent::Over {
                        position: tauri::PhysicalPosition::new(1.0, 1.0)
                    },
                    None
                )
                .is_none()
        );
        dropped.record("main", &drop_event(&file), None).unwrap();
        dropped.forget("main");
        assert!(dropped.pending.lock().unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn folders_are_counted_apart_and_images_are_told_by_extension() {
        let dir = temp_dir("kinds");
        let folder = dir.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let png = dir.join("a.PNG");
        let jpeg = dir.join("b.jpeg");
        let text = dir.join("c.txt");
        for file in [&png, &jpeg, &text] {
            std::fs::write(file, b"x").unwrap();
        }
        let images = PendingDrag::new(&[png.clone(), jpeg.clone(), folder.clone()]);
        assert_eq!(
            (images.paths.len(), images.folders, images.images),
            (2, 1, true)
        );
        let mixed = PendingDrag::new(&[png.clone(), text.clone()]);
        assert!(!mixed.images);
        let only_folder = PendingDrag::new(&[folder.clone(), dir.join("missing.png")]);
        assert_eq!(
            (
                only_folder.paths.len(),
                only_folder.folders,
                only_folder.images
            ),
            (0, 2, false)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dropped_images_go_inline_and_ones_the_body_refuses_are_attached() {
        use base64::Engine as _;
        let directory = tempfile::TempDir::new().unwrap();
        let (core, _) = MailxCore::body_test_fixture(
            directory.path(),
            tokio::runtime::Handle::current(),
            &[b"Subject: hi\r\n\r\nhi\r\n"],
        )
        .unwrap();
        let account: String = rusqlite::Connection::open(directory.path().join("mailx.sqlite3"))
            .unwrap()
            .query_row("SELECT id FROM accounts", [], |row| row.get(0))
            .unwrap();
        let draft = core
            .draft_create(
                serde_json::from_value(serde_json::json!({
                    "accountId": account, "to": [], "cc": [], "bcc": [], "subject": "",
                    "bodyHtml": "", "clientMutationId": uuid::Uuid::new_v4().to_string(),
                }))
                .unwrap(),
                &account,
            )
            .unwrap();
        let files = temp_dir("inline");
        let png = files.join("dot.png");
        std::fs::write(
            &png,
            base64::engine::general_purpose::STANDARD
                .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC")
                .unwrap(),
        )
        .unwrap();
        // Named like an image, but not one.
        let fake = files.join("fake.png");
        std::fs::write(&fake, b"not an image").unwrap();
        let request = |revision| AddFilesRequest {
            draft_id: draft.id.clone(),
            expected_revision: revision,
        };

        let second = files.join("dot2.png");
        std::fs::copy(&png, &second).unwrap();
        let added = add_dropped(
            &core,
            request(draft.revision),
            Placement::Inline,
            &[png.clone(), fake.clone(), second],
        )
        .unwrap();
        // Both images survive: neither is dropped by adding the other file.
        let names: Vec<_> = added
            .inserted
            .iter()
            .map(|image| image.file_name.as_str())
            .collect();
        assert_eq!(names, ["dot.png", "dot2.png"]);
        assert_eq!(added.attached_instead, 1);
        let mut kinds: Vec<_> = added
            .draft
            .attachments
            .iter()
            .map(|item| (item.file_name.as_str(), item.inline))
            .collect();
        kinds.sort();
        assert_eq!(
            kinds,
            [("dot.png", true), ("dot2.png", true), ("fake.png", false)]
        );

        let attached = add_dropped(
            &core,
            request(added.draft.revision),
            Placement::Attachment,
            std::slice::from_ref(&png),
        )
        .unwrap();
        assert!(attached.inserted.is_empty());
        assert!(!attached.draft.attachments.last().unwrap().inline);

        // A stale revision is refused, not attached against the newer draft.
        let stale = add_dropped(
            &core,
            request(draft.revision),
            Placement::Attachment,
            &[png],
        );
        assert_eq!(
            stale.err().map(|error| error.code),
            Some(ErrorCode::Conflict)
        );
        std::fs::remove_dir_all(&files).unwrap();
    }

    #[test]
    fn positions_become_css_pixels() {
        assert_eq!(
            css_position(200.0, 100.0, 2.0),
            DragPosition { x: 100.0, y: 50.0 }
        );
        assert_eq!(
            css_position(30.0, 40.0, 0.0),
            DragPosition { x: 30.0, y: 40.0 }
        );
        assert_eq!(
            css_position(30.0, 40.0, f64::NAN),
            DragPosition { x: 30.0, y: 40.0 }
        );
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(
                tauri::http::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
        }
        map
    }

    #[test]
    fn raw_inline_headers_are_decoded_and_bad_ones_refused() {
        let ok = headers(&[
            (DRAFT_HEADER, "d1"),
            (REVISION_HEADER, "7"),
            (FILE_NAME_HEADER, "%E5%9B%BE%20a.png"),
        ]);
        let (request, name) = raw_request(&ok).unwrap();
        assert_eq!(
            (
                request.draft_id.as_str(),
                request.expected_revision,
                name.as_str()
            ),
            ("d1", 7, "图 a.png")
        );
        let missing = headers(&[(DRAFT_HEADER, "d1"), (REVISION_HEADER, "7")]);
        assert!(raw_request(&missing).is_err());
        let bad_revision = headers(&[
            (DRAFT_HEADER, "d1"),
            (REVISION_HEADER, "-1"),
            (FILE_NAME_HEADER, "a.png"),
        ]);
        assert!(raw_request(&bad_revision).is_err());
        let bad_utf8 = headers(&[
            (DRAFT_HEADER, "d1"),
            (REVISION_HEADER, "1"),
            (FILE_NAME_HEADER, "%FF"),
        ]);
        assert!(raw_request(&bad_utf8).is_err());
        let empty_name = headers(&[
            (DRAFT_HEADER, "d1"),
            (REVISION_HEADER, "1"),
            (FILE_NAME_HEADER, ""),
        ]);
        assert!(raw_request(&empty_name).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn clipboard_paths_insert_images_inline_and_attach_other_files() {
        use base64::Engine as _;
        let directory = tempfile::TempDir::new().unwrap();
        let (core, _) = MailxCore::body_test_fixture(
            directory.path(),
            tokio::runtime::Handle::current(),
            &[b"Subject: hi\r\n\r\nhi\r\n"],
        )
        .unwrap();
        let account: String = rusqlite::Connection::open(directory.path().join("mailx.sqlite3"))
            .unwrap()
            .query_row("SELECT id FROM accounts", [], |row| row.get(0))
            .unwrap();
        let draft = core
            .draft_create(
                serde_json::from_value(serde_json::json!({
                    "accountId": account, "to": [], "cc": [], "bcc": [], "subject": "",
                    "bodyHtml": "", "clientMutationId": uuid::Uuid::new_v4().to_string(),
                }))
                .unwrap(),
                &account,
            )
            .unwrap();
        let request = |revision| AddFilesRequest {
            draft_id: draft.id.clone(),
            expected_revision: revision,
        };

        // Empty list returns None.
        assert!(
            add_clipboard_paths(&core, request(draft.revision), &[])
                .unwrap()
                .is_none()
        );

        let files = tempfile::TempDir::new().unwrap();
        let folder = files.path().join("subdir");
        std::fs::create_dir_all(&folder).unwrap();
        let missing = files.path().join("missing.txt");

        // Only folders / non-regular entries returns draft: None with count.
        let folders_only =
            add_clipboard_paths(&core, request(draft.revision), &[folder.clone(), missing])
                .unwrap()
                .unwrap();
        assert!(folders_only.draft.is_none());
        assert_eq!(folders_only.folders, 2);
        let unchanged = core.get_draft(&draft.id).unwrap();
        assert_eq!(unchanged.revision, draft.revision);
        assert!(unchanged.attachments.is_empty());

        // A PDF, a valid PNG image and a folder: the image is stored for the
        // body, the PDF stays a regular attachment, and the folder is skipped.
        let pdf = files.path().join("report.pdf");
        std::fs::write(&pdf, b"%PDF-1.4\nhello").unwrap();
        let png = files.path().join("dot.png");
        std::fs::write(
            &png,
            base64::engine::general_purpose::STANDARD
                .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC")
                .unwrap(),
        )
        .unwrap();

        let added = add_clipboard_paths(&core, request(draft.revision), &[pdf, png, folder])
            .unwrap()
            .unwrap();
        assert_eq!(added.folders, 1);
        let inserted: Vec<_> = added
            .inserted
            .iter()
            .map(|image| (image.file_name.as_str(), image.content_id.is_empty()))
            .collect();
        assert_eq!(inserted, [("dot.png", false)]);
        let updated = added.draft.unwrap();
        let mut names: Vec<_> = updated
            .attachments
            .iter()
            .map(|att| (att.file_name.as_str(), att.inline, att.content_id.is_none()))
            .collect();
        names.sort();
        assert_eq!(
            names,
            [("dot.png", true, false), ("report.pdf", false, true)]
        );

        // Oversized file is rejected with AttachmentTooLarge.
        let limit = core.attachment_policy(&account).unwrap().max_total_bytes;
        let huge = files.path().join("huge.bin");
        let huge_file = std::fs::File::create(&huge).unwrap();
        huge_file.set_len(limit + 1).unwrap();
        drop(huge_file);
        let err = add_clipboard_paths(&core, request(updated.revision), &[huge]).unwrap_err();
        assert_eq!(err.code, ErrorCode::AttachmentTooLarge);
    }

    #[test]
    fn a_directory_or_missing_file_is_refused_and_an_oversized_one_is_not_read() {
        let dir = std::env::temp_dir().join(format!("mailx-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(read_file(&dir, 10).is_err());
        assert!(read_file(&dir.join("missing"), 10).is_err());
        let file = dir.join("note.txt");
        std::fs::write(&file, b"0123456789ab").unwrap();
        assert_eq!(
            read_file(&file, 10).unwrap_err().code,
            ErrorCode::AttachmentTooLarge
        );
        let (name, bytes) = read_file(&file, 12).unwrap();
        assert_eq!((name.as_str(), bytes.len()), ("note.txt", 12));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
