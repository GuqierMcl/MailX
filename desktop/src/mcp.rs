//! Local MCP server lifecycle inside the desktop host.
//!
//! The persisted switch is `settings.mcp.enabled` (default off). The server
//! runs only while the switch is on *and* the core is ready: `reconcile` is
//! called at startup (via the core's ready hook, after the single-instance
//! plugin has let this process live), when the user flips the switch, and
//! `shutdown` runs on real app exit. Hiding the main window in background mode
//! does not touch it.

use std::sync::{Arc, Mutex};

use mailx_core::tools::{McpActivityEntry, McpActivityLog, ToolAudit, ToolCallRecord};
use mailx_core::{ApiResult, AppError};
use mailx_mcp_server::{McpConfig, McpFailureCode, McpHandle, McpServer, McpStatus, StderrAudit};
use serde::Deserialize;
use tauri::async_runtime::JoinHandle;
use tauri::{Emitter, EventTarget, Manager, State, WebviewWindow};

use crate::commands::{EmptyArgs, authorize, parse, respond};
use crate::mcp_sidecar::McpClientConfig;
use crate::state::DesktopState;

pub(crate) const STATUS_EVENT: &str = "mailx://mcp-status-changed";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Start,
    Stop,
    Keep,
}

/// What to do given the switch, core readiness and whether a healthy server
/// is running. A failed server counts as not running so that turning the
/// switch on again retries.
pub(crate) fn plan(wanted: bool, core_ready: bool, running: bool) -> Action {
    match (wanted, running) {
        (true, false) if core_ready => Action::Start,
        (false, true) => Action::Stop,
        _ => Action::Keep,
    }
}

/// Status shown after a start attempt.
pub(crate) fn status_after_start(result: &Result<(), McpFailureCode>) -> Option<McpStatus> {
    result
        .as_ref()
        .err()
        .map(|code| McpStatus::Failed { code: *code })
}

/// The tool registry both local MCP and the built-in assistant use: the same
/// default account, UI language, undo-send window, open-draft check and
/// audit. The MCP server adds its UI openers on top.
pub(crate) fn shared_tools(
    app: &tauri::AppHandle,
    state: &DesktopState,
    core: mailx_core::MailxCore,
) -> mailx_core::tools::Tools {
    let default_state = state.clone();
    let tools = mailx_core::tools::Tools::new(core, move || default_state.default_account_id())
        .with_undo_send_seconds({
            let send_state = state.clone();
            move || send_state.undo_send_seconds().map_err(Into::into)
        })
        .with_locale({
            let locale_state = state.clone();
            // The same locale the UI's reply command uses.
            move || {
                locale_state
                    .notification_settings()
                    .map(|(_, locale)| locale)
                    .unwrap_or_else(crate::locale::system_locale)
            }
        })
        // The user's switch for letting the assistant read HTML; read per call.
        .with_read_mail_html({
            let read_state = state.clone();
            move || read_state.read_mail_html()
        })
        .with_draft_open_check({
            let handle = app.clone();
            move |draft_id| {
                let inline = handle.state::<crate::compose::InlineComposerDraft>().get();
                crate::window_access::draft_open_in(
                    handle.webview_windows().into_keys(),
                    inline,
                    draft_id,
                )
            }
        })
        .with_audit(Arc::new(StderrAudit));
    match state.data_dir() {
        Ok(directory) => tools.with_attachment_export_dir(directory.join("mcp").join("exports")),
        Err(_) => tools,
    }
}

struct CompositeMcpAudit {
    stderr: StderrAudit,
    activity: McpActivityLog,
}

impl ToolAudit for CompositeMcpAudit {
    fn record(&self, record: &ToolCallRecord) {
        self.stderr.record(record);
        self.activity
            .record_tool_call(record, mailx_mcp_server::TOOL_PREFIX);
    }
}

#[derive(Default)]
struct Slot {
    handle: Option<McpHandle>,
    watcher: Option<JoinHandle<()>>,
}

struct Inner {
    slot: tokio::sync::Mutex<Slot>,
    status: Mutex<McpStatus>,
    activity: McpActivityLog,
}

#[derive(Clone)]
pub(crate) struct McpManager(Arc<Inner>);

impl McpManager {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Inner {
            slot: tokio::sync::Mutex::new(Slot::default()),
            status: Mutex::new(McpStatus::Off),
            activity: McpActivityLog::new(),
        }))
    }

    pub(crate) fn status(&self) -> McpStatus {
        self.0.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub(crate) fn activity(&self) -> Vec<McpActivityEntry> {
        self.0.activity.snapshot()
    }

    fn publish(&self, app: &tauri::AppHandle, status: McpStatus) {
        if let Ok(mut current) = self.0.status.lock() {
            if *current == status {
                return;
            }
            current.clone_from(&status);
        }
        let _ = app.emit_to(
            EventTarget::webview_window(crate::window_chrome::MAIN_WINDOW),
            STATUS_EVENT,
            status,
        );
    }

    /// Brings the server in line with the persisted switch. Serialized, so
    /// concurrent flips and the ready hook cannot start two servers.
    pub(crate) async fn reconcile(&self, app: &tauri::AppHandle) {
        let state = app.state::<DesktopState>().inner().clone();
        let mut slot = self.0.slot.lock().await;

        // A server that failed on its own is cleaned up so it can restart.
        if slot
            .handle
            .as_ref()
            .is_some_and(|handle| !matches!(handle.status(), McpStatus::Running { .. }))
        {
            self.stop_slot(app, &mut slot, false).await;
        }

        let wanted = state.mcp_enabled();
        let allow_trash = wanted && state.mcp_allow_trash();
        let read_html = wanted && state.mcp_read_html();
        let max_connections = state.mcp_max_connections() as usize;
        let excluded_accounts = state.mcp_excluded_accounts();
        let core = state.core().ok();
        match plan(wanted, core.is_some(), slot.handle.is_some()) {
            Action::Keep => {
                if let Some(handle) = slot.handle.as_ref() {
                    handle.set_allow_trash(allow_trash).await;
                    handle.set_read_html(read_html).await;
                    handle.set_max_connections(max_connections).await;
                    if let Ok(excluded_accounts) = excluded_accounts {
                        handle.set_excluded_accounts(excluded_accounts).await;
                    }
                }
            }
            Action::Stop => self.stop_slot(app, &mut slot, true).await,
            Action::Start => {
                let (Some(core), Ok(data_dir), Ok(excluded_accounts)) =
                    (core, state.data_dir(), excluded_accounts)
                else {
                    return;
                };
                let tools = shared_tools(app, &state, core)
                    .with_audit(Arc::new(CompositeMcpAudit {
                        stderr: StderrAudit,
                        activity: self.0.activity.clone(),
                    }))
                    .with_ui_opener({
                        let handle = app.clone();
                        move |account_id, email_id| {
                            if crate::compose::is_quitting(&handle)
                                || crate::compose::is_exiting(&handle)
                            {
                                return Err(mailx_core::tools::ToolError::new(
                                    mailx_core::tools::ToolErrorCode::Unavailable,
                                ));
                            }
                            let opened =
                                crate::notifications::open_email(&handle, account_id, email_id);
                            if opened {
                                Ok(())
                            } else {
                                Err(mailx_core::tools::ToolError::new(
                                    mailx_core::tools::ToolErrorCode::Unavailable,
                                ))
                            }
                        }
                    })
                    .with_draft_opener({
                        let handle = app.clone();
                        let draft_state = state.clone();
                        move |account_id, draft_id| {
                            let handle = handle.clone();
                            let draft_state = draft_state.clone();
                            let account_id = account_id.to_owned();
                            let draft_id = draft_id.to_owned();
                            // Tools execute on spawn_blocking. Build the
                            // window on the async runtime, as composer_open
                            // does, to avoid Windows synchronous IPC hangs.
                            tauri::async_runtime::block_on(tauri::async_runtime::spawn(
                                async move {
                                    crate::compose::open_agent_draft(
                                        &handle,
                                        &draft_state,
                                        account_id,
                                        draft_id,
                                    )
                                    .await
                                },
                            ))
                            .map_err(|_| {
                                mailx_core::tools::ToolError::new(
                                    mailx_core::tools::ToolErrorCode::Unavailable,
                                )
                            })?
                            .map_err(|_| {
                                mailx_core::tools::ToolError::new(
                                    mailx_core::tools::ToolErrorCode::Unavailable,
                                )
                            })
                        }
                    });
                let config = McpConfig {
                    data_dir,
                    tools: Arc::new(tools),
                    allow_trash,
                    read_html,
                    max_connections,
                    excluded_accounts,
                    activity_log: Some(self.0.activity.clone()),
                };
                match McpServer::start(config).await {
                    Ok(handle) => {
                        let mut changes = handle.subscribe();
                        self.publish(app, handle.status());
                        let manager = self.clone();
                        let watcher_app = app.clone();
                        slot.watcher = Some(tauri::async_runtime::spawn(async move {
                            while changes.changed().await.is_ok() {
                                let status = changes.borrow_and_update().clone();
                                manager.publish(&watcher_app, status);
                            }
                        }));
                        slot.handle = Some(handle);
                    }
                    Err(error) => {
                        let failed = status_after_start(&Err(error.code)).unwrap_or_default();
                        eprintln!("[mailx-mcp] start failed: {}", error.code);
                        self.publish(app, failed);
                    }
                }
            }
        }
    }

    async fn stop_slot(&self, app: &tauri::AppHandle, slot: &mut Slot, publish_off: bool) {
        if let Some(watcher) = slot.watcher.take() {
            watcher.abort();
        }
        if let Some(handle) = slot.handle.take() {
            let before = handle.status();
            handle.stop().await;
            if publish_off || matches!(before, McpStatus::Running { .. }) {
                self.publish(app, McpStatus::Off);
            }
        }
        self.0.activity.clear();
    }

    /// Updates Trash permission on any running server handle.
    pub(crate) async fn set_allow_trash_live(&self, allow_trash: bool) {
        let slot = self.0.slot.lock().await;
        if let Some(handle) = slot.handle.as_ref() {
            handle.set_allow_trash(allow_trash).await;
        }
    }

    /// Updates HTML-reading permission on any running server handle.
    pub(crate) async fn set_read_html_live(&self, read_html: bool) {
        let slot = self.0.slot.lock().await;
        if let Some(handle) = slot.handle.as_ref() {
            handle.set_read_html(read_html).await;
        }
    }

    /// Updates the concurrent session cap on any running server handle.
    pub(crate) async fn set_max_connections_live(&self, max_connections: usize) {
        let slot = self.0.slot.lock().await;
        if let Some(handle) = slot.handle.as_ref() {
            handle.set_max_connections(max_connections).await;
        }
    }

    /// Updates the excluded account list on any running server handle.
    pub(crate) async fn set_excluded_accounts_live(&self, excluded_accounts: Vec<String>) {
        let slot = self.0.slot.lock().await;
        if let Some(handle) = slot.handle.as_ref() {
            handle.set_excluded_accounts(excluded_accounts).await;
        }
    }

    /// Stops the server and waits; called once on real exit.
    pub(crate) fn shutdown(&self, app: &tauri::AppHandle) {
        let manager = self.clone();
        let app = app.clone();
        tauri::async_runtime::block_on(async move {
            let mut slot = manager.0.slot.lock().await;
            manager.stop_slot(&app, &mut slot, true).await;
        });
    }
}

/// Registers the manager and starts the server once the core is ready.
pub(crate) fn setup(app: &tauri::AppHandle, state: &DesktopState) {
    let manager = McpManager::new();
    app.manage(manager.clone());
    let hook_app = app.clone();
    state.add_ready_hook(move || {
        let manager = hook_app.state::<McpManager>().inner().clone();
        let app = hook_app.clone();
        tauri::async_runtime::spawn(async move { manager.reconcile(&app).await });
    });
}

pub(crate) fn shutdown(app: &tauri::AppHandle) {
    if let Some(manager) = app.try_state::<McpManager>() {
        manager.shutdown(app);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetEnabledArgs {
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetAllowTrashArgs {
    allow_trash: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetReadHtmlArgs {
    read_html: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetMaxConnectionsArgs {
    max_connections: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetExcludedAccountsArgs {
    excluded_accounts: Vec<String>,
}

#[tauri::command]
pub(crate) async fn mcp_get_status(
    window: WebviewWindow,
    manager: State<'_, McpManager>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<McpStatus>, ()> {
    let args =
        authorize(&window, "mcp_get_status").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(args.map(|_| manager.status())))
}

#[tauri::command]
pub(crate) async fn mcp_set_enabled(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    manager: State<'_, McpManager>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<McpStatus>, ()> {
    let args =
        authorize(&window, "mcp_set_enabled").and_then(|_| parse::<SetEnabledArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => set_enabled(&app, &state, &manager, args.enabled).await,
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn mcp_set_allow_trash(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    manager: State<'_, McpManager>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<McpStatus>, ()> {
    let args = authorize(&window, "mcp_set_allow_trash")
        .and_then(|_| parse::<SetAllowTrashArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => set_allow_trash(&app, &state, &manager, args.allow_trash).await,
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn mcp_set_read_html(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    manager: State<'_, McpManager>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<McpStatus>, ()> {
    let args = authorize(&window, "mcp_set_read_html")
        .and_then(|_| parse::<SetReadHtmlArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => set_read_html(&app, &state, &manager, args.read_html).await,
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn mcp_set_max_connections(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    manager: State<'_, McpManager>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<McpStatus>, ()> {
    let args = authorize(&window, "mcp_set_max_connections")
        .and_then(|_| parse::<SetMaxConnectionsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => set_max_connections(&app, &state, &manager, args.max_connections).await,
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn mcp_set_excluded_accounts(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    manager: State<'_, McpManager>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<McpStatus>, ()> {
    let args = authorize(&window, "mcp_set_excluded_accounts")
        .and_then(|_| parse::<SetExcludedAccountsArgs>(request.body()));
    Ok(respond(match args {
        Ok(args) => set_excluded_accounts(&app, &state, &manager, args.excluded_accounts).await,
        Err(error) => Err(error),
    }))
}

#[tauri::command]
pub(crate) async fn mcp_get_activity(
    window: WebviewWindow,
    manager: State<'_, McpManager>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<McpActivityEntry>>, ()> {
    let args =
        authorize(&window, "mcp_get_activity").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(args.map(|_| manager.activity())))
}

/// Command and arguments a client needs to start the bridge. Reads no secret:
/// the discovery file's token is only ever read by the bridge itself.
#[tauri::command]
pub(crate) async fn mcp_client_config(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<McpClientConfig>, ()> {
    let args =
        authorize(&window, "mcp_client_config").and_then(|_| parse::<EmptyArgs>(request.body()));
    Ok(respond(args.and_then(|_| {
        crate::mcp_sidecar::current_client_config(&state.data_dir()?)
    })))
}

async fn set_enabled(
    app: &tauri::AppHandle,
    state: &DesktopState,
    manager: &McpManager,
    enabled: bool,
) -> Result<McpStatus, AppError> {
    let snapshot = state
        .settings(move |store| store.set_mcp_enabled(enabled))
        .await?;
    crate::commands::emit_settings_changed(app, &snapshot);
    manager.reconcile(app).await;
    Ok(manager.status())
}

async fn set_allow_trash(
    app: &tauri::AppHandle,
    state: &DesktopState,
    manager: &McpManager,
    allow_trash: bool,
) -> Result<McpStatus, AppError> {
    let snapshot = state
        .settings(move |store| store.set_mcp_allow_trash(allow_trash))
        .await?;
    crate::commands::emit_settings_changed(app, &snapshot);
    manager.set_allow_trash_live(allow_trash).await;
    Ok(manager.status())
}

async fn set_read_html(
    app: &tauri::AppHandle,
    state: &DesktopState,
    manager: &McpManager,
    read_html: bool,
) -> Result<McpStatus, AppError> {
    let snapshot = state
        .settings(move |store| store.set_mcp_read_html(read_html))
        .await?;
    crate::commands::emit_settings_changed(app, &snapshot);
    manager.set_read_html_live(read_html).await;
    Ok(manager.status())
}

async fn set_max_connections(
    app: &tauri::AppHandle,
    state: &DesktopState,
    manager: &McpManager,
    max_connections: u32,
) -> Result<McpStatus, AppError> {
    let snapshot = state
        .settings(move |store| store.set_mcp_max_connections(max_connections))
        .await?;
    crate::commands::emit_settings_changed(app, &snapshot);
    manager
        .set_max_connections_live(snapshot.settings.mcp.max_connections as usize)
        .await;
    Ok(manager.status())
}

async fn set_excluded_accounts(
    app: &tauri::AppHandle,
    state: &DesktopState,
    manager: &McpManager,
    excluded_accounts: Vec<String>,
) -> Result<McpStatus, AppError> {
    let snapshot = state
        .settings(move |store| store.set_mcp_excluded_accounts(excluded_accounts))
        .await?;
    crate::commands::emit_settings_changed(app, &snapshot);
    manager
        .set_excluded_accounts_live(snapshot.settings.mcp.excluded_accounts.clone())
        .await;
    Ok(manager.status())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_starts_only_when_wanted_ready_and_not_running() {
        assert_eq!(plan(true, true, false), Action::Start);
        assert_eq!(plan(true, false, false), Action::Keep);
        assert_eq!(plan(true, true, true), Action::Keep);
        assert_eq!(plan(false, true, false), Action::Keep);
        assert_eq!(plan(false, false, false), Action::Keep);
    }

    #[test]
    fn plan_stops_whenever_running_but_not_wanted() {
        assert_eq!(plan(false, true, true), Action::Stop);
        assert_eq!(plan(false, false, true), Action::Stop);
    }

    #[test]
    fn failed_start_maps_to_failed_status() {
        assert_eq!(status_after_start(&Ok(())), None);
        assert_eq!(
            status_after_start(&Err(McpFailureCode::EndpointInUse)),
            Some(McpStatus::Failed {
                code: McpFailureCode::EndpointInUse
            })
        );
    }

    #[test]
    fn switch_is_off_by_default() {
        assert!(!mailx_core::McpSettings::default().enabled);
        assert!(!mailx_core::AppSettings::default().mcp.enabled);
        assert!(!mailx_core::McpSettings::default().allow_trash);
        assert!(!mailx_core::AppSettings::default().mcp.allow_trash);
        assert!(!mailx_core::McpSettings::default().read_html);
        assert!(!mailx_core::AppSettings::default().mcp.read_html);
    }
}
