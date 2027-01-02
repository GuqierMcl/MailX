use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) use mailx_core::StartupStatus;
use mailx_core::{
    Activity, AiService, AppError, Assistant, ErrorCode, Events, MailxCore, SettingsStore,
    secrets::SecretStore,
};
use tauri::Manager;

struct Inner {
    data_dir: Mutex<Result<PathBuf, AppError>>,
    secrets: Arc<dyn SecretStore>,
    events: Events,
    storage: Mutex<Option<crate::storage_location::StorageLocationState>>,
    app: Mutex<Option<tauri::AppHandle>>,
    late_diagnostics: Mutex<Option<crate::LateDiagnostics>>,
    core: Mutex<Option<MailxCore>>,
    /// The latest word on how the window is being used. Window events can come
    /// before the core has opened, so it is kept here and handed over when it does.
    activity: Mutex<Activity>,
    settings: Mutex<Option<Arc<SettingsStore>>>,
    /// AI provider settings need only the settings, secrets and data
    /// directory, so they work even when the mail store could not open.
    ai: Mutex<Option<Arc<AiService>>>,
    /// The built-in assistant, created on first use once the core is ready.
    assistant: Mutex<Option<Assistant>>,
    startup: Mutex<StartupStatus>,
    initialization_in_flight: AtomicBool,
    /// Called each time the core becomes ready (also after a retry).
    ready_hooks: Mutex<Vec<ReadyHook>>,
    /// Called when core startup transitions to `Failed`.
    failed_hooks: Mutex<Vec<ReadyHook>>,
    attachment_reveals: crate::attachment_save::RevealStore,
    staged_backups: crate::attachment_save::RevealStore,
    opened_attachments: Mutex<Option<Arc<mailx_core::OpenedAttachmentStore>>>,
}

type ReadyHook = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub(crate) struct DesktopState(Arc<Inner>);

pub(crate) struct StartupMaintenanceGuard<'a>(&'a DesktopState);

impl StartupMaintenanceGuard<'_> {
    /// Atomically hands off the held maintenance slot directly into a new
    /// startup attempt without opening a race window in between.
    pub(crate) fn finish_and_retry_startup(self) {
        let state = self.0;
        std::mem::forget(self);
        let should_start = match state.0.startup.lock() {
            Ok(mut status) => match &*status {
                StartupStatus::Failed {
                    can_retry: true, ..
                } => {
                    let revision = revision(&status).saturating_add(1);
                    *status = StartupStatus::Initializing {
                        revision,
                        migration: None,
                    };
                    true
                }
                _ => false,
            },
            Err(_) => false,
        };
        if should_start {
            state.spawn_initialization_claimed();
        } else {
            state
                .0
                .initialization_in_flight
                .store(false, Ordering::Release);
        }
    }
}

impl Drop for StartupMaintenanceGuard<'_> {
    fn drop(&mut self) {
        self.0
            .0
            .initialization_in_flight
            .store(false, Ordering::Release);
    }
}

impl DesktopState {
    pub(crate) fn new(
        data_dir: Result<PathBuf, AppError>,
        secrets: Arc<dyn SecretStore>,
        events: Events,
    ) -> Self {
        Self(Arc::new(Inner {
            data_dir: Mutex::new(data_dir),
            secrets,
            events,
            storage: Mutex::new(None),
            app: Mutex::new(None),
            late_diagnostics: Mutex::new(None),
            core: Mutex::new(None),
            activity: Mutex::new(Activity::default()),
            settings: Mutex::new(None),
            ai: Mutex::new(None),
            assistant: Mutex::new(None),
            // The setup hook immediately schedules this first attempt. Keep
            // the state initializing during the short scheduling window.
            startup: Mutex::new(StartupStatus::Initializing {
                revision: 1,
                migration: None,
            }),
            initialization_in_flight: AtomicBool::new(false),
            ready_hooks: Mutex::new(Vec::new()),
            failed_hooks: Mutex::new(Vec::new()),
            attachment_reveals: crate::attachment_save::RevealStore::default(),
            staged_backups: crate::attachment_save::RevealStore::default(),
            opened_attachments: Mutex::new(None),
        }))
    }

    pub(crate) fn register_attachment_reveal(&self, path: PathBuf) -> String {
        self.0.attachment_reveals.register(path)
    }

    pub(crate) fn resolve_attachment_reveal(&self, token: &str) -> Option<PathBuf> {
        self.0.attachment_reveals.resolve(token)
    }

    pub(crate) fn register_staged_backup(&self, path: PathBuf) -> String {
        self.0.staged_backups.register(path)
    }

    pub(crate) fn resolve_staged_backup(&self, token: &str) -> Option<PathBuf> {
        self.0.staged_backups.resolve(token)
    }

    pub(crate) fn attach_startup_context(
        &self,
        app: tauri::AppHandle,
        storage: crate::storage_location::StorageLocationState,
        late_diagnostics: crate::LateDiagnostics,
    ) {
        if let Ok(mut slot) = self.0.app.lock() {
            *slot = Some(app);
        }
        if let Ok(mut slot) = self.0.storage.lock() {
            *slot = Some(storage);
        }
        if let Ok(mut slot) = self.0.late_diagnostics.lock() {
            *slot = Some(late_diagnostics);
        }
    }

    /// Drops held core/settings/AI/assistant handles so SQLite closes and
    /// `mailx.lock` is released before `tauri::process::restart` exits.
    pub(crate) fn shutdown(&self) {
        let assistant = self.0.assistant.lock().ok().and_then(|mut s| s.take());
        let ai = self.0.ai.lock().ok().and_then(|mut s| s.take());
        let settings = self.0.settings.lock().ok().and_then(|mut s| s.take());
        let opened = self
            .0
            .opened_attachments
            .lock()
            .ok()
            .and_then(|mut s| s.take());
        let core = self.0.core.lock().ok().and_then(|mut s| s.take());
        if let Some(ref core) = core {
            core.arm_shutdown_checkpoint();
        }
        drop(assistant);
        drop(ai);
        drop(settings);
        drop(opened);
        drop(core);
    }

    fn ensure_post_storage_services(&self, handle: &tauri::AppHandle, dir: &std::path::Path) {
        if handle
            .try_state::<crate::diagnostics::Diagnostics>()
            .is_none()
        {
            let diagnostics = crate::diagnostics::Diagnostics::start(dir);
            let sink = diagnostics.sink();
            if let Some(late) = self.0.late_diagnostics.lock().ok().and_then(|s| s.clone())
                && let Ok(mut slot) = late.lock()
            {
                *slot = Some(sink.clone());
            }
            sink(mailx_core::diagnostics::DiagnosticEvent::Startup);
            crate::diagnostics::record_panics(sink);
            handle.manage(diagnostics);
        }
        crate::updater::start_scheduler(handle);
    }

    pub(crate) fn attachment_store(
        &self,
    ) -> Result<Arc<mailx_core::OpenedAttachmentStore>, AppError> {
        let mut slot = self
            .0
            .opened_attachments
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if let Some(store) = slot.as_ref() {
            return Ok(store.clone());
        }
        let root = self.data_dir()?.join(mailx_core::OPENED_ATTACHMENTS_DIR);
        let store = Arc::new(mailx_core::OpenedAttachmentStore::new(root));
        *slot = Some(store.clone());
        Ok(store)
    }

    /// Registers work to run whenever the core becomes ready, for services
    /// that need the core (the local MCP server, the app icon badge).
    pub(crate) fn add_ready_hook(&self, hook: impl Fn() + Send + Sync + 'static) {
        if let Ok(mut hooks) = self.0.ready_hooks.lock() {
            hooks.push(Arc::new(hook));
        }
    }

    /// Registers work to run if core startup fails, so a hidden cold-start
    /// main window can be revealed to show the error screen.
    pub(crate) fn add_startup_failed_hook(&self, hook: impl Fn() + Send + Sync + 'static) {
        if let Ok(mut hooks) = self.0.failed_hooks.lock() {
            hooks.push(Arc::new(hook));
        }
    }

    pub(crate) fn data_dir(&self) -> Result<PathBuf, AppError> {
        self.0
            .data_dir
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?
            .clone()
    }

    pub(crate) fn diagnostics_sink(&self) -> Option<mailx_core::diagnostics::DiagnosticSink> {
        self.0.events.diagnostics()
    }

    /// The persisted `mcp.enabled` switch; false when settings cannot be read.
    pub(crate) fn mcp_enabled(&self) -> bool {
        self.settings_store()
            .and_then(|store| store.get())
            .is_ok_and(|snapshot| snapshot.settings.mcp.enabled)
    }

    /// The persisted `mcp.allow_trash` switch; false when settings cannot be read.
    pub(crate) fn mcp_allow_trash(&self) -> bool {
        self.settings_store()
            .and_then(|store| store.get())
            .is_ok_and(|snapshot| snapshot.settings.mcp.allow_trash)
    }

    /// The persisted `mcp.read_html` switch; false when settings cannot be read.
    pub(crate) fn mcp_read_html(&self) -> bool {
        self.settings_store()
            .and_then(|store| store.get())
            .is_ok_and(|snapshot| snapshot.settings.mcp.read_html)
    }

    /// The persisted `mcp.max_connections` cap; falls back to the default when settings cannot be read.
    pub(crate) fn mcp_max_connections(&self) -> u32 {
        self.settings_store()
            .and_then(|store| store.get())
            .map(|snapshot| snapshot.settings.mcp.max_connections)
            .unwrap_or(mailx_core::DEFAULT_MCP_MAX_CONNECTIONS)
    }

    /// The persisted `mcp.excluded_accounts` list. Returns `Err` if settings
    /// cannot be read so callers fail closed rather than exposing excluded accounts.
    pub(crate) fn mcp_excluded_accounts(&self) -> Result<Vec<String>, AppError> {
        self.settings_store()
            .and_then(|store| store.get())
            .map(|snapshot| snapshot.settings.mcp.excluded_accounts)
    }

    /// Called from the login-startup blocking worker, never on the UI thread.
    pub(crate) fn startup_background_prefs(&self) -> (bool, bool) {
        self.settings_store()
            .and_then(|store| store.get())
            .map(|snapshot| {
                (
                    snapshot.settings.general.silent_start,
                    snapshot.settings.general.release_ui_in_background,
                )
            })
            .unwrap_or((false, false))
    }

    /// Account the shared tools use when a call names none.
    /// The user's switch for letting the assistant read a mail's HTML.
    pub(crate) fn read_mail_html(&self) -> bool {
        self.settings_store()
            .and_then(|store| store.get())
            .is_ok_and(|snapshot| snapshot.settings.assistant.read_html)
    }

    pub(crate) fn default_account_id(&self) -> String {
        self.settings_store()
            .and_then(|store| store.get())
            .map(|snapshot| snapshot.settings.compose.default_account_id)
            .unwrap_or_default()
    }

    /// The sending tools use the same undo window as the composer.
    pub(crate) fn undo_send_seconds(&self) -> Result<u32, AppError> {
        Ok(self
            .settings_store()?
            .get()?
            .settings
            .compose
            .undo_send_seconds)
    }

    /// Remembers how the window is being used and tells the core if it is open.
    /// Repeats cost nothing: the core only reacts to a real change.
    ///
    /// Lock order is core, then activity, here and in `finish_initialization`.
    /// Both are held together so a core that opens right now gets this value
    /// and a value set right now reaches that core; neither can be lost.
    pub(crate) fn set_activity(&self, activity: Activity) {
        let Ok(core) = self.0.core.lock() else {
            return;
        };
        let Ok(mut current) = self.0.activity.lock() else {
            return;
        };
        *current = activity;
        if let Some(core) = core.as_ref() {
            core.set_activity(activity);
        }
    }

    pub(crate) fn startup_status(&self) -> StartupStatus {
        self.0
            .startup
            .lock()
            .map(|status| status.clone())
            .unwrap_or_else(|_| StartupStatus::Failed {
                revision: 0,
                error: AppError::new(ErrorCode::Internal),
                can_retry: false,
            })
    }

    /// Start the initial preparation attempt. The same method is used by the
    /// retry command; the status transition and atomic in-flight bit make
    /// concurrent retry clicks single-flight.
    pub(crate) fn start_initialization(&self) {
        if self
            .0
            .initialization_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        self.spawn_initialization_claimed();
    }

    fn spawn_initialization_claimed(&self) {
        let state = self.clone();
        tauri::async_runtime::spawn(async move {
            let result = tauri::async_runtime::spawn_blocking({
                let state = state.clone();
                move || state.open_service()
            })
            .await;
            let result = match result {
                Ok(result) => result,
                // A panic in the blocking worker must become a terminal,
                // inspectable startup failure rather than a stuck spinner.
                Err(_) => Err(AppError::new(ErrorCode::Internal)),
            };
            state.finish_initialization(result);
        });
    }

    /// Claims the single-flight startup slot for offline maintenance (such as
    /// local database repair) so a concurrent `app_retry_startup` cannot open
    /// `mailx.sqlite3` while files are being swapped on Windows.
    pub(crate) fn try_lock_startup_maintenance(&self) -> Option<StartupMaintenanceGuard<'_>> {
        self.0
            .initialization_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| StartupMaintenanceGuard(self))
    }

    /// Move a retryable Failed snapshot back to Initializing and schedule one
    /// attempt. Non-retryable failures and snapshots guarded by in-flight
    /// startup or maintenance are intentionally left untouched.
    pub(crate) fn retry_startup(&self) -> StartupStatus {
        if self
            .0
            .initialization_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return self.startup_status();
        }
        let should_start = match self.0.startup.lock() {
            Ok(mut status) => match &*status {
                StartupStatus::Failed {
                    can_retry: true, ..
                } => {
                    let revision = revision(&status).saturating_add(1);
                    *status = StartupStatus::Initializing {
                        revision,
                        migration: None,
                    };
                    true
                }
                _ => false,
            },
            Err(_) => false,
        };
        if should_start {
            self.spawn_initialization_claimed();
        } else {
            self.0
                .initialization_in_flight
                .store(false, Ordering::Release);
        }
        self.startup_status()
    }

    /// Run a business operation only after startup has published a complete
    /// service. This does not wait for initialization: callers receive a
    /// fixed not-ready error and the UI can use the status command to explain
    /// the condition.
    pub(crate) async fn run<T, F>(&self, operation: F) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(&MailxCore) -> Result<T, AppError> + Send + 'static,
    {
        let core = self.core()?;
        // The core serializes store access itself; this only keeps the
        // blocking call off the async runtime.
        tauri::async_runtime::spawn_blocking(move || operation(&core))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// Preferences only need the data directory, so they stay available when
    /// the business service could not start. A failed open is retried on the
    /// next call.
    pub(crate) async fn settings<T, F>(&self, operation: F) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(&SettingsStore) -> Result<T, AppError> + Send + 'static,
    {
        let state = self.clone();
        tauri::async_runtime::spawn_blocking(move || operation(&*state.settings_store()?))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// Reads the current settings snapshot and resolves the desktop updater's
    /// effective global network route (including the global proxy password and
    /// a fresh OS static proxy snapshot) on a blocking worker thread.
    pub(crate) async fn updater_settings_and_route(
        &self,
    ) -> Result<
        (
            mailx_core::SettingsSnapshot,
            mailx_core::updater::UpdaterRoute,
        ),
        AppError,
    > {
        let state = self.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let snapshot = state.settings_store()?.get()?;
            let route = mailx_core::updater::resolve_updater_route(
                &snapshot.settings.network.route,
                state.0.secrets.as_ref(),
            );
            Ok((snapshot, route))
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// The current notification preferences, for code already off the async
    /// runtime. `None` when settings cannot be read: then nothing is shown.
    pub(crate) fn notification_settings(
        &self,
    ) -> Option<(
        mailx_core::NotificationSettings,
        mailx_core::SupportedLocale,
    )> {
        let snapshot = self.notification_snapshot()?;
        Some((snapshot.settings.notifications, snapshot.effective_locale))
    }

    /// The app icon badge preferences, for code already off the async
    /// runtime. `None` when settings cannot be read.
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    pub(crate) fn badge_settings(&self) -> Option<mailx_core::BadgeSettings> {
        Some(self.settings_store().ok()?.get().ok()?.settings.badge)
    }

    /// The compose preferences (`openMode`, `defaultAccountId`), for code
    /// already off the async runtime. `None` when settings cannot be read.
    pub(crate) fn compose_settings(&self) -> Option<mailx_core::ComposeSettings> {
        Some(self.settings_store().ok()?.get().ok()?.settings.compose)
    }

    /// Reads the already-opened `window_translucency` preference from memory
    /// without blocking the UI thread on disk I/O.
    pub(crate) fn cached_window_translucency(&self) -> Option<bool> {
        let guard = self.0.settings.lock().ok()?;
        let store = guard.as_ref()?;
        Some(store.get().ok()?.settings.appearance.window_translucency)
    }

    pub(crate) fn notification_snapshot(&self) -> Option<mailx_core::SettingsSnapshot> {
        self.settings_store().ok()?.get().ok()
    }

    /// The AI provider service, created on first use.
    pub(crate) fn ai(&self) -> Result<Arc<AiService>, AppError> {
        let store = self.settings_store()?;
        let mut slot = self
            .0
            .ai
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if let Some(service) = slot.as_ref() {
            return Ok(service.clone());
        }
        let directory = self.data_dir()?;
        let service = Arc::new(AiService::new(store, self.0.secrets.clone(), &directory));
        *slot = Some(service.clone());
        Ok(service)
    }

    /// The built-in assistant, created on first use. Its tools are the ones
    /// local MCP uses (same default account, language, undo-send window and
    /// open-draft check) without the UI openers. `CoreNotReady` until the core
    /// is open; nothing is cached before that.
    pub(crate) fn assistant(&self, app: &tauri::AppHandle) -> Result<Assistant, AppError> {
        let core = self.core()?;
        let mut slot = self
            .0
            .assistant
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if let Some(assistant) = slot.as_ref() {
            return Ok(assistant.clone());
        }
        let assistant = Assistant::new(
            core.clone(),
            self.ai()?,
            self.settings_store()?,
            crate::mcp::shared_tools(app, self, core),
            self.0.events.clone(),
        );
        *slot = Some(assistant.clone());
        Ok(assistant)
    }

    fn settings_store(&self) -> Result<Arc<SettingsStore>, AppError> {
        let mut slot = self
            .0
            .settings
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if let Some(store) = slot.as_ref() {
            return Ok(store.clone());
        }
        let directory = self.data_dir()?;
        let store = Arc::new(SettingsStore::open_with_locale(
            &directory,
            crate::locale::system_locale(),
        )?);
        *slot = Some(store.clone());
        Ok(store)
    }

    /// Clone a ready core for its asynchronous body operations. No database or
    /// credential access takes place on the WebView event thread here.
    pub(crate) fn core(&self) -> Result<MailxCore, AppError> {
        if !self.is_ready() {
            return Err(AppError::new(ErrorCode::CoreNotReady));
        }
        self.0
            .core
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::CoreNotReady))
    }

    fn is_ready(&self) -> bool {
        matches!(
            self.0.startup.lock().ok().as_deref(),
            Some(StartupStatus::Ready { .. })
        )
    }

    fn open_service(&self) -> Result<MailxCore, AppError> {
        let storage = self.0.storage.lock().ok().and_then(|s| s.clone());
        let app = self.0.app.lock().ok().and_then(|a| a.clone());
        if let Some(storage) = storage {
            // On a Retry click after fixing an external drive or bootstrap file,
            // re-resolve storage so a newly mounted path is picked up without restarting.
            if !storage.has_pending_migration()
                && self.data_dir().is_err()
                && let Some(handle) = app.as_ref()
            {
                let app_data_dir = handle
                    .path()
                    .app_data_dir()
                    .map_err(|_| AppError::new(ErrorCode::StorageUnavailable));
                let resolved = storage.resolve_for_retry(app_data_dir);
                storage.apply_resolved(&resolved);
                let next_dir = if resolved.pending_migration.is_some() {
                    Err(AppError::new(ErrorCode::CoreNotReady))
                } else {
                    resolved.data_dir.clone()
                };
                if let Ok(mut slot) = self.0.data_dir.lock() {
                    *slot = next_dir;
                }
                if resolved.pending_migration.is_none()
                    && let Ok(ref dir) = resolved.data_dir
                {
                    self.ensure_post_storage_services(handle, dir);
                }
            }

            match storage.execute_pending_migration_if_any(app.as_ref()) {
                Ok(Some(migrated_dir)) => {
                    mailx_core::validate_profile_directory(&migrated_dir)?;
                    if let Ok(mut slot) = self.0.data_dir.lock() {
                        *slot = Ok(migrated_dir.clone());
                    }
                    if let Some(handle) = app.as_ref() {
                        self.ensure_post_storage_services(handle, &migrated_dir);
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    if let Ok(mut slot) = self.0.data_dir.lock() {
                        *slot = Err(err.clone());
                    }
                    return Err(err);
                }
            }
        }
        let path = self.data_dir()?;
        let tauri::async_runtime::RuntimeHandle::Tokio(runtime) = tauri::async_runtime::handle();
        let on_progress = |progress: mailx_core::MigrationProgress| {
            self.record_migration_progress(progress);
        };
        MailxCore::open_with_progress(
            &path,
            self.0.secrets.clone(),
            runtime,
            self.0.events.clone(),
            Some(&on_progress),
        )
    }

    fn record_migration_progress(&self, progress: mailx_core::MigrationProgress) {
        if let Ok(mut current) = self.0.startup.lock()
            && let StartupStatus::Initializing { revision, .. } = &*current
        {
            let next_revision = revision.saturating_add(1);
            *current = StartupStatus::Initializing {
                revision: next_revision,
                migration: Some(mailx_core::StartupMigrationStatus {
                    from_version: progress.from_version,
                    to_version: progress.to_version,
                    current_version: progress.current_version,
                }),
            };
        }
    }

    fn finish_initialization(&self, result: Result<MailxCore, AppError>) {
        let status = match result {
            Ok(core) => match self.0.core.lock() {
                Ok(mut current) => {
                    // Apply what the window said while the core was still opening.
                    if let Ok(activity) = self.0.activity.lock() {
                        core.set_activity(*activity);
                    }
                    if let Ok(store) = self.settings_store() {
                        core.attach_settings_store(store);
                    }
                    core.e2ee_sync()
                        .set_github_cli_token_resolver(std::sync::Arc::new(
                            crate::gh_cli::resolve_github_cli_token,
                        ));
                    if let Some(snapshot) = self.notification_snapshot() {
                        core.set_mark_read_on_archive_or_delete(
                            snapshot.settings.mail.mark_read_on_archive_or_delete,
                        );
                        core.set_unread_counts_main_list_only(
                            snapshot.settings.mail.unread_counts_main_list_only,
                        );
                        let _ = core.set_sync_window(snapshot.settings.mail.sync_window);
                        core.set_sync_interval(snapshot.settings.mail.sync_interval);
                        let _ = core.set_offline_window(
                            snapshot.settings.mail.offline_window,
                            snapshot.revision,
                        );
                    }
                    *current = Some(core);
                    StartupStatus::Ready {
                        revision: self.next_revision(),
                    }
                }
                Err(_) => StartupStatus::Failed {
                    revision: self.next_revision(),
                    error: AppError::new(ErrorCode::Internal),
                    can_retry: false,
                },
            },
            Err(error) => StartupStatus::Failed {
                revision: self.next_revision(),
                can_retry: can_retry(&error),
                error,
            },
        };
        // Mark the worker finished before publishing Failed. A concurrent
        // retry can then only observe the old Initializing snapshot and will
        // not strand a new attempt between the status store and this flag.
        self.0
            .initialization_in_flight
            .store(false, Ordering::Release);
        let ready = matches!(status, StartupStatus::Ready { .. });
        if let Some(sink) = self.0.events.diagnostics() {
            use mailx_core::diagnostics::DiagnosticEvent;
            match &status {
                StartupStatus::Ready { .. } => sink(DiagnosticEvent::StartupReady),
                StartupStatus::Failed { error, .. } => {
                    sink(DiagnosticEvent::StartupFailure { code: error.code });
                }
                StartupStatus::Initializing { .. } => {}
            }
        }
        if let Ok(mut current) = self.0.startup.lock() {
            *current = status;
        }
        if ready {
            let hooks = self
                .0
                .ready_hooks
                .lock()
                .map(|hooks| hooks.clone())
                .unwrap_or_default();
            for hook in hooks {
                hook();
            }
        } else {
            let hooks = self
                .0
                .failed_hooks
                .lock()
                .map(|hooks| hooks.clone())
                .unwrap_or_default();
            for hook in hooks {
                hook();
            }
        }
    }

    fn next_revision(&self) -> u32 {
        self.0
            .startup
            .lock()
            .map(|status| revision(&status).saturating_add(1))
            .unwrap_or(1)
    }
}

fn revision(status: &StartupStatus) -> u32 {
    match status {
        StartupStatus::Initializing { revision, .. }
        | StartupStatus::Ready { revision }
        | StartupStatus::Failed { revision, .. } => *revision,
    }
}

fn can_retry(error: &AppError) -> bool {
    matches!(
        error.code,
        ErrorCode::StorageUnavailable
            | ErrorCode::StorageCorrupt
            | ErrorCode::AlreadyOpen
            | ErrorCode::SecretStoreLocked
            | ErrorCode::SecretStoreUnavailable
            | ErrorCode::Internal
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mailx_core::secrets::{SecretStoreError, SecretValue};
    use std::collections::HashMap;

    #[derive(Default)]
    struct MemorySecrets(Mutex<HashMap<String, String>>);

    impl SecretStore for MemorySecrets {
        fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(key)
                .cloned()
                .map(SecretValue::new))
        }
        fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
            self.0
                .lock()
                .unwrap()
                .insert(key.to_owned(), value.expose_secret().to_owned());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[test]
    fn failed_data_directory_is_retryable_and_does_not_open_business_service() {
        let state = DesktopState::new(
            Err(AppError::new(ErrorCode::StorageUnavailable)),
            Arc::new(MemorySecrets::default()),
            Arc::new(|_: &mailx_core::CoreEvent| {}),
        );
        assert!(matches!(
            state.startup_status(),
            StartupStatus::Initializing { .. }
        ));
        state.start_initialization();
        // The task is asynchronous; this assertion only verifies that the
        // scheduling call cannot synchronously publish a fake Ready state.
        assert!(!matches!(
            state.startup_status(),
            StartupStatus::Ready { .. }
        ));
    }

    #[test]
    fn startup_publishes_ready_before_business_call() {
        let directory = tempfile::tempdir().unwrap();
        let logs = crate::diagnostics::Diagnostics::start(directory.path());
        let state = DesktopState::new(
            Ok(directory.path().to_owned()),
            Arc::new(MemorySecrets::default()),
            Arc::new(crate::DesktopEvents {
                ui: Arc::new(|_: &mailx_core::CoreEvent| {}),
                handle: None,
                diagnostics: Arc::new(Mutex::new(Some(logs.sink()))),
            }),
        );
        state.start_initialization();
        // This checks readiness ordering, not startup performance. Migrations
        // and durable writes can exceed 500 ms on a busy CI filesystem.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            match state.startup_status() {
                StartupStatus::Ready { .. } => break,
                failure @ StartupStatus::Failed { .. } => {
                    panic!("startup failed: {failure:?}");
                }
                status @ StartupStatus::Initializing { .. } => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "startup did not reach Ready: {status:?}"
                    );
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let accounts = tauri::async_runtime::block_on(state.run(|core| core.accounts_list()))
            .expect("ready service should accept business calls");
        assert!(accounts.is_empty());
        logs.stop_and_wait_for_writer();
        let log = std::fs::read_to_string(directory.path().join("logs/diagnostics.jsonl")).unwrap();
        let record: serde_json::Value = serde_json::from_str(&log).unwrap();
        assert_eq!(record["event"], "startup_ready");
    }

    #[test]
    fn startup_upgrade_records_migration_diagnostics_before_ready() {
        let directory = tempfile::tempdir().unwrap();
        // Seed a minimal v1 schema database so DesktopState performs a real
        // multi-step upgrade on an existing profile.
        {
            let db = rusqlite::Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
            let v1_sql = include_str!("../../core/src/storage/schema.sql");
            db.execute_batch(v1_sql).unwrap();
            db.execute(
                "INSERT INTO schema_migrations(version, checksum) VALUES (1, ?1)",
                ["0000000000000000000000000000000000000000000000000000000000000000"],
            )
            .unwrap();
            db.pragma_update(None, "user_version", 1).unwrap();
        }
        // Replace the placeholder checksum with the real v1 checksum by copying it
        // from a fresh database's schema_migrations row 1.
        {
            let scratch = tempfile::tempdir().unwrap();
            let scratch_state = DesktopState::new(
                Ok(scratch.path().to_owned()),
                Arc::new(MemorySecrets::default()),
                Arc::new(|_: &mailx_core::CoreEvent| {}),
            );
            open_and_wait_until_ready(&scratch_state);
            let scratch_db =
                rusqlite::Connection::open(scratch.path().join("mailx.sqlite3")).unwrap();
            let v1_checksum: String = scratch_db
                .query_row(
                    "SELECT checksum FROM schema_migrations WHERE version = 1",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let db = rusqlite::Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
            db.execute(
                "UPDATE schema_migrations SET checksum = ?1 WHERE version = 1",
                [v1_checksum],
            )
            .unwrap();
        }

        let logs = crate::diagnostics::Diagnostics::start(directory.path());
        let state = DesktopState::new(
            Ok(directory.path().to_owned()),
            Arc::new(MemorySecrets::default()),
            Arc::new(crate::DesktopEvents {
                ui: Arc::new(|_: &mailx_core::CoreEvent| {}),
                handle: None,
                diagnostics: Arc::new(Mutex::new(Some(logs.sink()))),
            }),
        );
        open_and_wait_until_ready(&state);
        logs.stop_and_wait_for_writer();

        let log = std::fs::read_to_string(directory.path().join("logs/diagnostics.jsonl")).unwrap();
        let events: Vec<serde_json::Value> = log
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .filter(|e| {
                matches!(
                    e["event"].as_str(),
                    Some(
                        "migration_started"
                            | "migration_finished"
                            | "migration_failed"
                            | "startup_ready"
                            | "startup_failure"
                    )
                )
            })
            .collect();
        let names: Vec<&str> = events
            .iter()
            .map(|e| e["event"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec!["migration_started", "migration_finished", "startup_ready"]
        );
        assert_eq!(events[0]["from_version"], 1);
        assert!(events[0]["to_version"].as_u64().unwrap() > 1);
        assert_eq!(events[1]["from_version"], 1);
        assert_eq!(events[1]["to_version"], events[0]["to_version"]);
    }

    fn open_and_wait_until_ready(state: &DesktopState) {
        state.start_initialization();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !matches!(state.startup_status(), StartupStatus::Ready { .. }) {
            assert!(
                !matches!(state.startup_status(), StartupStatus::Failed { .. }),
                "startup failed"
            );
            assert!(std::time::Instant::now() < deadline, "never became ready");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn the_windows_activity_reaches_the_core_whether_it_is_told_before_or_after_startup() {
        // Told while the core is still closed: it is applied the moment the core opens.
        let early_directory = tempfile::tempdir().unwrap();
        let early = DesktopState::new(
            Ok(early_directory.path().to_owned()),
            Arc::new(MemorySecrets::default()),
            Arc::new(|_: &mailx_core::CoreEvent| {}),
        );
        early.set_activity(Activity::Background);
        open_and_wait_until_ready(&early);
        assert_eq!(early.core().unwrap().activity(), Activity::Background);

        // Told after startup: it goes straight through, and repeats change nothing.
        let late_directory = tempfile::tempdir().unwrap();
        let late = DesktopState::new(
            Ok(late_directory.path().to_owned()),
            Arc::new(MemorySecrets::default()),
            Arc::new(|_: &mailx_core::CoreEvent| {}),
        );
        open_and_wait_until_ready(&late);
        assert_eq!(late.core().unwrap().activity(), Activity::Active);
        for _ in 0..3 {
            late.set_activity(Activity::Background);
        }
        assert_eq!(late.core().unwrap().activity(), Activity::Background);
        late.set_activity(Activity::Active);
        assert_eq!(late.core().unwrap().activity(), Activity::Active);
    }

    #[test]
    fn business_calls_are_rejected_before_ready() {
        let state = DesktopState::new(
            Err(AppError::new(ErrorCode::StorageUnavailable)),
            Arc::new(MemorySecrets::default()),
            Arc::new(|_: &mailx_core::CoreEvent| {}),
        );
        // Async connection diagnostics use this path directly, before any probe.
        assert_eq!(state.core().err().unwrap().code, ErrorCode::CoreNotReady);
        let error =
            tauri::async_runtime::block_on(state.run(|_| Ok::<_, AppError>(()))).unwrap_err();
        assert_eq!(error.code, ErrorCode::CoreNotReady);
    }

    #[test]
    fn settings_work_before_the_business_service_is_ready() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::new(
            Ok(directory.path().to_owned()),
            Arc::new(MemorySecrets::default()),
            Arc::new(|_: &mailx_core::CoreEvent| {}),
        );
        let mut settings = mailx_core::AppSettings::default();
        settings.appearance.interface_font = "Inter, PingFang SC".into();
        let saved =
            tauri::async_runtime::block_on(state.settings(move |store| store.update(settings)))
                .unwrap();
        assert!(saved.stored);
        assert!(!state.is_ready());
        let loaded = tauri::async_runtime::block_on(state.settings(|store| store.get())).unwrap();
        assert_eq!(loaded, saved);
    }

    #[test]
    fn settings_report_an_unavailable_data_directory() {
        let state = DesktopState::new(
            Err(AppError::new(ErrorCode::StorageUnavailable)),
            Arc::new(MemorySecrets::default()),
            Arc::new(|_: &mailx_core::CoreEvent| {}),
        );
        let error =
            tauri::async_runtime::block_on(state.settings(|store| store.get())).unwrap_err();
        assert_eq!(error.code, ErrorCode::StorageUnavailable);
    }

    #[test]
    fn retry_only_transitions_retryable_failed_state() {
        let state = DesktopState::new(
            Err(AppError::new(ErrorCode::StorageIncompatible)),
            Arc::new(MemorySecrets::default()),
            Arc::new(|_: &mailx_core::CoreEvent| {}),
        );
        *state.0.startup.lock().unwrap() = StartupStatus::Failed {
            revision: 4,
            error: AppError::new(ErrorCode::StorageIncompatible),
            can_retry: false,
        };
        assert_eq!(state.retry_startup(), state.startup_status());
        assert!(matches!(
            state.startup_status(),
            StartupStatus::Failed { .. }
        ));
    }

    #[test]
    fn maintenance_guard_blocks_concurrent_retry_without_stranding_initializing() {
        let state = DesktopState::new(
            Err(AppError::new(ErrorCode::StorageCorrupt)),
            Arc::new(MemorySecrets::default()),
            Arc::new(|_: &mailx_core::CoreEvent| {}),
        );
        *state.0.startup.lock().unwrap() = StartupStatus::Failed {
            revision: 2,
            error: AppError::new(ErrorCode::StorageCorrupt),
            can_retry: true,
        };
        let guard = state.try_lock_startup_maintenance().unwrap();
        assert!(state.try_lock_startup_maintenance().is_none());

        // A concurrent retry while maintenance is active must leave the
        // Failed snapshot untouched instead of stranding in Initializing.
        let during = state.retry_startup();
        assert!(matches!(
            during,
            StartupStatus::Failed {
                revision: 2,
                can_retry: true,
                ..
            }
        ));
        assert!(matches!(
            state.startup_status(),
            StartupStatus::Failed { revision: 2, .. }
        ));

        drop(guard);
        assert!(!state.0.initialization_in_flight.load(Ordering::Acquire));
        assert!(matches!(
            state.startup_status(),
            StartupStatus::Failed { revision: 2, .. }
        ));
    }
}
