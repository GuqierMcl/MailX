//! Isolated top-level print preview windows (`print-{job_token}`).
//!
//! Each print window loads directly from `BODY_ORIGIN` (`mailx-body://localhost`
//! on macOS/Linux, `http://mailx-body.localhost` on Windows) so untrusted email
//! HTML never executes in a Tauri IPC-privileged origin, has zero Tauri
//! capabilities, and uses standard OS window decorations.

use std::sync::Arc;
use std::time::Duration;

use mailx_core::mail::print::PrintEmailItemRequest;
use mailx_core::{ApiResult, AppError, ErrorCode};
use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Manager, State, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

use crate::body_protocol::{BODY_ORIGIN, BodyProtocol};
use crate::commands::{authorize, parse, respond};
use crate::compose::{centered_position, centered_size};
use crate::state::DesktopState;
use crate::window_chrome::{self, MAIN_WINDOW};

pub(crate) const PRINT_WINDOW_PREFIX: &str = "print-";

const PRINT_WIDTH: f64 = 860.0;
const PRINT_HEIGHT: f64 = 720.0;
const PRINT_MIN_WIDTH: f64 = 520.0;
const PRINT_MIN_HEIGHT: f64 = 420.0;
const PRINT_CENTER_MARGIN: f64 = 24.0;
const PRINT_CASCADE_STEP: f64 = 24.0;
/// Same two-frame teardown settle used by composers so macOS WebKit finishes
/// queued display callbacks before a hidden webview is destroyed.
const CLOSE_SETTLE: Duration = Duration::from_millis(32);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrintEmailsArgs {
    items: Vec<PrintEmailItemRequest>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreparedPrint {
    pub print_token: String,
}

#[tauri::command]
pub(crate) async fn emails_print(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, Arc<BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<PreparedPrint>, ()> {
    let args =
        authorize(&window, "emails_print").and_then(|_| parse::<PrintEmailsArgs>(request.body()));
    let result = async {
        let args = args?;
        if crate::compose::is_quitting(window.app_handle())
            || crate::compose::is_exiting(window.app_handle())
        {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let snapshot = state.settings(|store| store.get()).await?;
        let policy = snapshot.settings.security.remote_images;
        let include_quotes = snapshot.settings.translation.include_quotes;
        protocol.set_appearance(snapshot.settings.appearance);
        protocol.set_locale(snapshot.effective_locale);
        let core = state.core()?;
        let (job_token, window_title) = protocol
            .prepare_print(&core, &args.items, policy, include_quotes)
            .await?;

        let app = window.app_handle().clone();
        let token_for_open = job_token.clone();
        let open_result = tokio::task::spawn_blocking(move || {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let app_ui = app.clone();
            if app
                .run_on_main_thread(move || {
                    let res = open_print_window(&app_ui, &token_for_open, &window_title);
                    let _ = tx.send(res);
                })
                .is_err()
            {
                return Err(AppError::new(ErrorCode::Internal));
            }
            rx.recv()
                .map_err(|_| AppError::new(ErrorCode::Internal))?
                .map_err(|_| AppError::new(ErrorCode::Internal))
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))
        .and_then(|res| res);

        if let Err(err) = open_result {
            protocol.release_print_job(&job_token);
            return Err(err);
        }

        Ok(PreparedPrint {
            print_token: job_token,
        })
    }
    .await;
    Ok(respond(result))
}

pub(crate) fn close_all_print_windows(app: &AppHandle) {
    let targets: Vec<WebviewWindow> = app
        .webview_windows()
        .into_iter()
        .filter(|(label, _)| label.starts_with(PRINT_WINDOW_PREFIX))
        .map(|(_, window)| window)
        .collect();
    for window in targets {
        dismiss_print_window(window);
    }
}

fn dismiss_print_window(window: WebviewWindow) {
    let _ = window.hide();
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    crate::compose::mark_window_closing(&app, &label);
    #[cfg(target_os = "macos")]
    crate::tray::refresh(&app);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(CLOSE_SETTLE).await;
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.destroy();
        }
    });
}

fn print_window_count(app: &AppHandle) -> usize {
    app.webview_windows()
        .keys()
        .filter(|label| label.starts_with(PRINT_WINDOW_PREFIX))
        .count()
}

struct Placement {
    size: (f64, f64),
    position: Option<(f64, f64)>,
}

fn print_placement(app: &AppHandle, slot: usize) -> Placement {
    let fallback = Placement {
        size: (PRINT_WIDTH, PRINT_HEIGHT),
        position: None,
    };
    let Some(main) = app.get_webview_window(MAIN_WINDOW) else {
        return fallback;
    };
    if !main.is_visible().unwrap_or(false) || main.is_minimized().unwrap_or(false) {
        return fallback;
    }
    let Ok(scale) = main.scale_factor() else {
        return fallback;
    };
    if !(scale.is_finite() && scale > 0.0) {
        return fallback;
    }
    let (Ok(origin), Ok(outer)) = (main.outer_position(), main.outer_size()) else {
        return fallback;
    };
    let app_size = (
        i32::try_from(outer.width).unwrap_or(i32::MAX),
        i32::try_from(outer.height).unwrap_or(i32::MAX),
    );
    let work_area = main.current_monitor().ok().flatten().map(|monitor| {
        let area = monitor.work_area();
        (
            (area.position.x, area.position.y),
            (
                i32::try_from(area.size.width).unwrap_or(i32::MAX),
                i32::try_from(area.size.height).unwrap_or(i32::MAX),
            ),
        )
    });
    let available = match work_area {
        Some((_, extent)) => (app_size.0.min(extent.0), app_size.1.min(extent.1)),
        None => app_size,
    };
    let size = centered_size(
        available,
        (
            (PRINT_WIDTH * scale).round() as i32,
            (PRINT_HEIGHT * scale).round() as i32,
        ),
        (
            (PRINT_MIN_WIDTH * scale).round() as i32,
            (PRINT_MIN_HEIGHT * scale).round() as i32,
        ),
        (PRINT_CENTER_MARGIN * scale).round() as i32,
    );
    let step = (PRINT_CASCADE_STEP * scale).round() as i32;
    let (x, y) = centered_position(
        ((origin.x, origin.y), app_size),
        step,
        slot,
        size,
        work_area,
    );
    Placement {
        size: (f64::from(size.0) / scale, f64::from(size.1) / scale),
        position: Some((f64::from(x) / scale, f64::from(y) / scale)),
    }
}

fn open_print_window(app: &AppHandle, job_token: &str, title: &str) -> tauri::Result<()> {
    if crate::compose::is_quitting(app) || crate::compose::is_exiting(app) {
        return Err(tauri::Error::WindowNotFound);
    }
    let label = format!("{PRINT_WINDOW_PREFIX}{job_token}");
    let doc_url_str = format!("{BODY_ORIGIN}/print/{job_token}?token={job_token}");
    let print_action_str = format!("{BODY_ORIGIN}/print-action/{job_token}/print");
    let close_action_str = format!("{BODY_ORIGIN}/print-action/{job_token}/close");
    let doc_url = Url::parse(&doc_url_str).map_err(tauri::Error::InvalidUrl)?;

    let slot = print_window_count(app);
    let placed = print_placement(app, slot);
    let nav_app = app.clone();
    let nav_label = label.clone();

    let builder = window_chrome::apply_portable_webview_data_dir(
        app,
        WebviewWindowBuilder::new(app, &label, WebviewUrl::CustomProtocol(doc_url))
            .title(title)
            .decorations(true)
            .inner_size(placed.size.0, placed.size.1)
            .min_inner_size(PRINT_MIN_WIDTH, PRINT_MIN_HEIGHT)
            .visible(false)
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
            .on_navigation(move |url| {
                let candidate = url.as_str();
                if candidate == doc_url_str {
                    return true;
                }
                if candidate == print_action_str {
                    let app_ui = nav_app.clone();
                    let target_label = nav_label.clone();
                    let _ = nav_app.run_on_main_thread(move || {
                        if let Some(win) = app_ui.get_webview_window(&target_label) {
                            let _ = win.print();
                        }
                    });
                    return false;
                }
                if candidate == close_action_str {
                    let app_ui = nav_app.clone();
                    let target_label = nav_label.clone();
                    let _ = nav_app.run_on_main_thread(move || {
                        if let Some(win) = app_ui.get_webview_window(&target_label) {
                            dismiss_print_window(win);
                        }
                    });
                    return false;
                }
                false
            }),
    );

    let builder = match placed.position {
        Some((x, y)) => builder.position(x, y),
        None => builder.center(),
    };
    let window = builder.build()?;
    if crate::compose::is_quitting(app) || crate::compose::is_exiting(app) {
        let _ = window.destroy();
        return Err(tauri::Error::WindowNotFound);
    }
    let current_icon = crate::app_icon::current(app);
    if current_icon == mailx_core::AppIcon::Light {
        crate::app_icon::apply_to_window(&window, current_icon);
    }

    let destroy_app = app.clone();
    let destroy_token = job_token.to_owned();
    let destroy_label = label.clone();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            crate::compose::finish_window_closing(&destroy_app, &destroy_label);
            if let Some(protocol) = destroy_app.try_state::<Arc<BodyProtocol>>() {
                protocol.release_print_job(&destroy_token);
            }
            #[cfg(target_os = "macos")]
            crate::tray::refresh(&destroy_app);
            if !crate::compose::is_quitting(&destroy_app)
                && crate::lifecycle::is_main_released(&destroy_app)
                && destroy_app.webview_windows().is_empty()
            {
                crate::lifecycle::expect_window_empty_exit(&destroy_app);
            }
        }
    });

    if let Err(err) = window.show() {
        let _ = window.destroy();
        return Err(err);
    }
    #[cfg(target_os = "macos")]
    crate::tray::refresh(app);
    let _ = window.set_focus();
    Ok(())
}
