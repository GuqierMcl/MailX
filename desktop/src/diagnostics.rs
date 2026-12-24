//! Bounded, local storage for typed diagnostics from the desktop host and core.

mod files;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, Utc};
use mailx_core::diagnostics::{DiagnosticContext, DiagnosticEvent, DiagnosticSink};
use serde::Serialize;

use self::files::LogFiles;

const QUEUE_CAPACITY: usize = 256;
const LINE_LIMIT: usize = 2048;
const RECENT_ERROR_LIMIT: usize = 10;
const REPEAT_CAPACITY: usize = 64;
const REPEAT_INTERVAL: Duration = Duration::from_secs(30);
const DISK_RETRY_INTERVAL: Duration = Duration::from_secs(2);
const SHUTDOWN_WAIT: Duration = Duration::from_millis(250);

pub(crate) struct Diagnostics {
    sender: SyncSender<Message>,
    control: Arc<Control>,
    done: Mutex<Receiver<()>>,
}

enum Message {
    Event(DiagnosticEvent),
    Stop,
}

#[derive(Default)]
struct Control {
    stopping: AtomicBool,
    dropped: AtomicU64,
}

impl Diagnostics {
    pub(crate) fn start(data_dir: &Path) -> Self {
        let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
        let (done_sender, done) = mpsc::channel();
        let control = Arc::new(Control::default());
        let writer_control = control.clone();
        let data_dir = data_dir.to_owned();
        let _ = std::thread::Builder::new()
            .name("mailx-diagnostics".into())
            .spawn(move || {
                let mut writer = Writer::new(&data_dir);
                writer.run(receiver, &writer_control);
                // Release the per-profile lock before signaling completion.
                drop(writer);
                let _ = done_sender.send(());
            });
        Self {
            sender,
            control,
            done: Mutex::new(done),
        }
    }

    pub(crate) fn sink(&self) -> DiagnosticSink {
        let sender = self.sender.clone();
        let control = self.control.clone();
        Arc::new(move |event| {
            if !control.stopping.load(Ordering::Relaxed)
                && matches!(
                    sender.try_send(Message::Event(event)),
                    Err(TrySendError::Full(_))
                )
            {
                control.dropped.fetch_add(1, Ordering::Relaxed);
            }
        })
    }

    pub(crate) fn shutdown(&self) {
        if self.stop()
            && let Ok(done) = self.done.try_lock()
        {
            let _ = done.recv_timeout(SHUTDOWN_WAIT);
        }
    }

    fn stop(&self) -> bool {
        if self.control.stopping.swap(true, Ordering::Relaxed) {
            return false;
        }
        // A full queue already guarantees that the writer can wake up.
        let _ = self.sender.try_send(Message::Stop);
        true
    }
}

/// Records a host-side event when the writer is running. Never blocks: a full
/// queue drops the event, which is what keeps a broken disk from stalling the
/// caller.
pub(crate) fn record(app: &tauri::AppHandle, event: DiagnosticEvent) {
    use tauri::Manager;
    if let Some(logs) = app.try_state::<Diagnostics>() {
        (logs.sink())(event);
    }
}

/// One error record from the diagnostic log, newest first in
/// [`DiagnosticsOverview::recent_errors`]. Only fixed event names, timestamps
/// and a fixed detail code/area/location are returned; never mail or credentials.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticsErrorSummary {
    timestamp: String,
    event: String,
    detail: Option<String>,
}

/// What the settings page shows about the local diagnostic logs.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticsOverview {
    file_count: usize,
    total_bytes: u64,
    entry_count: usize,
    error_count: usize,
    last_recorded_at: Option<String>,
    last_error_at: Option<String>,
    recent_errors: Vec<DiagnosticsErrorSummary>,
}

/// Lightweight borrowed view of one diagnostic JSONL record for overview
/// aggregation without building a full `serde_json::Value` tree per line.
/// Keep the classified events in sync with `mailx_core::diagnostics::DiagnosticEvent`.
#[derive(serde::Deserialize)]
struct LogLineView<'a> {
    #[serde(borrow)]
    timestamp: Option<&'a str>,
    #[serde(borrow)]
    event: Option<&'a str>,
    #[serde(borrow)]
    code: Option<&'a str>,
    #[serde(borrow)]
    content_type: Option<&'a str>,
    #[serde(borrow)]
    command: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow)]
    operation: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow)]
    location: Option<&'a str>,
    #[serde(borrow)]
    area: Option<&'a str>,
    #[serde(borrow)]
    surface: Option<&'a str>,
    #[serde(borrow)]
    outcome: Option<&'a str>,
    #[serde(borrow)]
    reason: Option<&'a str>,
    #[serde(borrow)]
    failure: Option<&'a str>,
    #[serde(borrow)]
    stage: Option<&'a str>,
}

/// Summarizes the diagnostic log files the user can export. Only typed records
/// already written under `logs/` are read; each archive is scanned one file at
/// a time without buffering all archives together.
pub(crate) fn overview(data_dir: &Path) -> std::io::Result<DiagnosticsOverview> {
    let mut summary = DiagnosticsOverview {
        file_count: 0,
        total_bytes: 0,
        entry_count: 0,
        error_count: 0,
        last_recorded_at: None,
        last_error_at: None,
        recent_errors: Vec::new(),
    };
    files::for_each_archive(data_dir, |bytes| {
        summary.file_count += 1;
        summary.total_bytes += bytes.len() as u64;
        for line in bytes
            .split(|&byte| byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let Ok(record) = serde_json::from_slice::<LogLineView<'_>>(line) else {
                continue;
            };
            summary.entry_count += 1;
            if let Some(timestamp) = record.timestamp {
                summary.last_recorded_at = Some(timestamp.to_owned());
            }
            let Some(event) = record.event else {
                continue;
            };
            let Some(detail) = error_detail(event, &record) else {
                continue;
            };
            summary.error_count += 1;
            if let Some(timestamp) = record.timestamp {
                summary.last_error_at = Some(timestamp.to_owned());
            }
            summary.recent_errors.insert(
                0,
                DiagnosticsErrorSummary {
                    timestamp: record.timestamp.unwrap_or_default().to_owned(),
                    event: event.to_owned(),
                    detail,
                },
            );
            summary.recent_errors.truncate(RECENT_ERROR_LIMIT);
        }
        Ok(())
    })?;
    Ok(summary)
}

/// Streams existing log archives (oldest first, complete lines only) directly
/// into an atomic file write at `destination`.
pub(crate) fn export_to(data_dir: &Path, destination: &Path) -> Result<(), mailx_core::AppError> {
    use std::io::Write;

    crate::attachment_save::write_atomically_with(destination, |file| {
        files::for_each_archive(data_dir, |bytes| file.write_all(bytes))
    })
}

/// Mirrors the fixed response media type allowlist in core. A manually edited
/// or older log must not be able to expose arbitrary response header text in
/// the settings summary.
fn is_known_remote_image_content_type(value: &str) -> bool {
    matches!(
        value,
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/avif"
            | "image/heic"
            | "image/heif"
            | "image/jxl"
            | "image/svg+xml"
            | "image/bmp"
            | "image/tiff"
            | "image/x-icon"
            | "application/octet-stream"
            | "text/html"
            | "text/plain"
            | "application/json"
            | "application/xml"
            | "unknown"
    )
}

/// Allowed client-generated IMAP verbs reported in folder failure summaries.
fn is_known_imap_command(verb: &str) -> bool {
    matches!(
        verb,
        "STATUS"
            | "EXAMINE"
            | "SELECT"
            | "LIST"
            | "CREATE"
            | "RENAME"
            | "DELETE"
            | "UNSELECT"
            | "SUBSCRIBE"
            | "UNSUBSCRIBE"
            | "UID SEARCH"
            | "UID FETCH"
            | "UID STORE"
            | "UID COPY"
            | "UID MOVE"
            | "UID EXPUNGE"
            | "APPEND"
            | "CAPABILITY"
            | "NOOP"
            | "IDLE"
            | "LOGIN"
            | "LOGOUT"
    )
}

fn is_known_folder_operation(operation: &str) -> bool {
    matches!(operation, "create" | "rename" | "delete" | "empty")
}

fn deletion_command_label(command: &str) -> Option<&'static str> {
    match command {
        "select" => Some("SELECT"),
        "uid_move" => Some("UID MOVE"),
        "uid_copy" => Some("UID COPY"),
        "uid_store" => Some("UID STORE"),
        "uid_expunge" => Some("UID EXPUNGE"),
        _ => None,
    }
}

fn is_known_imap_outcome(outcome: &str) -> bool {
    matches!(
        outcome,
        "timeout"
            | "transport"
            | "authentication"
            | "policy"
            | "unsupported"
            | "protocol"
            | "rejected"
            | "mailbox"
            | "too_large"
    )
}

fn is_known_deletion_give_back(reason: &str) -> bool {
    matches!(
        reason,
        "unsupported" | "uid_validity_changed" | "copy_unconfirmed"
    )
}

fn is_known_body_fetch_stage(stage: &str) -> bool {
    matches!(stage, "plan" | "connect" | "fetch" | "render" | "store")
}

fn is_known_compose_stage(stage: &str) -> bool {
    matches!(stage, "create_draft" | "create_draft_from" | "open_window")
}

/// Classifies one record. `None` means the event is informational; `Some(detail)`
/// is an error with its fixed detail (code, area, surface, location), if any.
fn error_detail(event: &str, record: &LogLineView<'_>) -> Option<Option<String>> {
    let owned = |value: Option<&str>| value.map(str::to_owned);
    let detail = match event {
        "startup_failure"
        | "window_build_failed"
        | "sync_failure"
        | "verification_code_copy_failure"
        | "inbox_prefetch_failure"
        | "received_as_failure"
        | "oversized_image_failure"
        | "auto_save_contacts_failure"
        | "mail_rule_execution_failure"
        | "draft_mirror_failure"
        | "oauth_sign_in_failure" => owned(record.code),
        // A folder failure also names the operation that broke, so the report
        // says where to look. Only client-generated IMAP verbs in the allowlist
        // are shown; folder names and server text are never included.
        "sync_folder_failure" => {
            let command = record
                .command
                .as_deref()
                .filter(|verb| is_known_imap_command(verb));
            match (record.code, command) {
                (Some(code), Some(command)) => Some(format!("{code} · {command}")),
                (code, _) => owned(code),
            }
        }
        "panic" => owned(record.location),
        "remote_image_failure" => {
            let content_type = record
                .content_type
                .filter(|value| is_known_remote_image_content_type(value));
            match (record.code, content_type) {
                (Some(code), Some(content_type)) => Some(format!("{code} · {content_type}")),
                (code, _) => owned(code),
            }
        }
        "ui_failure" => owned(record.area),
        "unread_indicator_failed" => owned(record.surface),
        "window_load_stalled"
        | "window_load_failed"
        | "close_without_ui"
        | "local_body_unavailable"
        | "authoritative_body_corrupt" => None,
        "body_fetch" => {
            if record.outcome != Some("failed") && record.failure.is_none() {
                return None;
            }
            let stage = record
                .stage
                .filter(|value| is_known_body_fetch_stage(value));
            match (record.failure, stage) {
                (Some(failure), Some(stage)) => Some(format!("{failure} · {stage}")),
                (failure, _) => owned(failure),
            }
        }
        "compose_open_failure" => {
            let stage = record.stage.filter(|value| is_known_compose_stage(value));
            match (record.code, stage) {
                (Some(code), Some(stage)) => Some(format!("{code} · {stage}")),
                (code, _) => owned(code),
            }
        }
        "imap_deletion_failure" => {
            let outcome = record.outcome.filter(|value| is_known_imap_outcome(value));
            let command = record.command.as_deref().and_then(deletion_command_label);
            match (outcome, command) {
                (Some(outcome), Some(command)) => Some(format!("{outcome} · {command}")),
                (Some(outcome), None) => Some(outcome.to_owned()),
                (None, Some(command)) => Some(command.to_owned()),
                (None, None) => None,
            }
        }
        "imap_deletion_given_back" => record
            .reason
            .filter(|value| is_known_deletion_give_back(value))
            .map(str::to_owned),
        "folder_operation_failure" => {
            let op = record
                .operation
                .as_deref()
                .filter(|value| is_known_folder_operation(value));
            let command = record
                .command
                .as_deref()
                .filter(|verb| is_known_imap_command(verb));
            let parts: Vec<&str> = [op, record.code, command].into_iter().flatten().collect();
            (!parts.is_empty()).then(|| parts.join(" · "))
        }
        // `migration_started`, `migration_finished`, and `migration_failed`
        // stay informational here so migration failures are not double-counted
        // alongside the enclosing `startup_failure` record.
        _ => return None,
    };
    Some(detail)
}

fn storage_failure() -> mailx_core::AppError {
    mailx_core::AppError::new(mailx_core::ErrorCode::StorageUnavailable)
}

/// Summarizes the local diagnostic logs for the settings page.
#[tauri::command]
pub(crate) async fn diagnostics_overview(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::state::DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<mailx_core::ApiResult<DiagnosticsOverview>, ()> {
    let args = crate::commands::authorize(&window, "diagnostics_overview")
        .and_then(|_| crate::commands::parse::<crate::commands::EmptyArgs>(request.body()));
    let result = match args {
        Err(error) => Err(error),
        Ok(_) => match state.data_dir() {
            Err(error) => Err(error),
            Ok(data_dir) => tauri::async_runtime::spawn_blocking(move || overview(&data_dir))
                .await
                .map_err(|_| mailx_core::AppError::new(mailx_core::ErrorCode::Internal))
                .and_then(|result| result.map_err(|_| storage_failure())),
        },
    };
    Ok(crate::commands::respond(result))
}

/// Exports the local diagnostic logs through the native save dialog. The
/// webview passes no path and cannot choose what is written: the dialog opens
/// first (cancelling reads nothing from disk), then complete archives under
/// `logs/` are streamed atomically to the chosen destination.
#[tauri::command]
pub(crate) async fn diagnostics_export(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::state::DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<mailx_core::ApiResult<crate::attachment_save::SaveOutcome>, ()> {
    use crate::attachment_save::{SaveOutcome, with_extension_if_missing};
    use mailx_core::{AppError, ErrorCode};
    use tauri_plugin_dialog::DialogExt;

    let args = crate::commands::authorize(&window, "diagnostics_export")
        .and_then(|_| crate::commands::parse::<crate::commands::EmptyArgs>(request.body()));
    let result = async {
        args?;
        let data_dir = state.data_dir()?;
        let default_name = format!(
            "mailx-diagnostics-{}.jsonl",
            chrono::Utc::now().format("%Y%m%d-%H%M%S")
        );
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        app.dialog()
            .file()
            .set_parent(&window)
            .add_filter("MailX Diagnostics", &["jsonl"])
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
        let destination = with_extension_if_missing(destination, "jsonl");
        tauri::async_runtime::spawn_blocking(move || export_to(&data_dir, &destination))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(SaveOutcome::Saved)
    }
    .await;
    Ok(crate::commands::respond(result))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UiFailureArgs {
    area: mailx_core::diagnostics::UiArea,
}

/// The interface reports that one of its areas failed to render and fell back.
/// Only the area's name is accepted, never an error message or stack.
#[tauri::command]
pub(crate) fn diagnostics_report_ui_failure(
    window: tauri::WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<mailx_core::ApiResult<()>, ()> {
    use tauri::Manager;
    Ok(crate::commands::respond(
        crate::commands::authorize(&window, "diagnostics_report_ui_failure")
            .and_then(|_| crate::commands::parse::<UiFailureArgs>(request.body()))
            .map(|args| {
                if let Some(logs) = window.app_handle().try_state::<Diagnostics>() {
                    (logs.sink())(DiagnosticEvent::UiFailure { area: args.area });
                }
            }),
    ))
}

/// Records every panic's source location, then runs the previous hook. Add-ons
/// recover from their own panics (`mailx_core::diagnostics::addon`), so this
/// is the only trace those leave. The message is never logged: it can quote mail.
pub(crate) fn record_panics(sink: DiagnosticSink) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(location) = info.location() {
            sink(DiagnosticEvent::Panic {
                location: mailx_core::diagnostics::panic_location(
                    location.file(),
                    location.line(),
                    location.column(),
                ),
            });
        }
        previous(info);
    }));
}

impl Drop for Diagnostics {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Writer<'a> {
    data_dir: &'a Path,
    session: String,
    files: Option<LogFiles>,
    reopen_at: Instant,
    repeats: Vec<Repeat>,
}

struct Repeat {
    written_at: Instant,
    event: DiagnosticEvent,
    count: u64,
}

impl<'a> Writer<'a> {
    fn new(data_dir: &'a Path) -> Self {
        Self {
            data_dir,
            session: uuid::Uuid::new_v4().to_string(),
            files: None,
            reopen_at: Instant::now(),
            repeats: Vec::new(),
        }
    }

    fn run(&mut self, events: Receiver<Message>, control: &Control) {
        let mut overflow_at = Instant::now();
        while !control.stopping.load(Ordering::Relaxed) {
            let now = Instant::now();
            self.flush_repeats(now, false);
            let mut overflow_pending = control.dropped.load(Ordering::Relaxed) > 0;
            if overflow_pending && now >= overflow_at {
                self.report_overflow(control);
                overflow_at = now + REPEAT_INTERVAL;
                overflow_pending = control.dropped.load(Ordering::Relaxed) > 0;
            }
            let deadline = self
                .repeats
                .first()
                .map(|item| item.written_at + REPEAT_INTERVAL)
                .into_iter()
                .chain(overflow_pending.then_some(overflow_at))
                .min();
            let message = match deadline {
                Some(deadline) => {
                    events.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                }
                None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match message {
                Ok(Message::Event(event)) => self.record(event, Instant::now()),
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        for message in events.try_iter().take(QUEUE_CAPACITY) {
            if let Message::Event(event) = message {
                self.record(event, Instant::now());
            }
        }
        self.flush_repeats(Instant::now(), true);
        self.report_overflow(control);
    }

    fn record(&mut self, event: DiagnosticEvent, now: Instant) {
        self.flush_repeats(now, false);
        if let DiagnosticEvent::SyncRecovery { context } = &event {
            self.flush_account_repeats(context);
        }
        if !matches!(
            event,
            DiagnosticEvent::SyncFailure { .. }
                | DiagnosticEvent::SyncRetry { .. }
                | DiagnosticEvent::ImapLoginFailure { .. }
        ) {
            self.write(&event, None);
            return;
        }
        if let Some(repeat) = self
            .repeats
            .iter_mut()
            .find(|repeat| same_retry(&repeat.event, &event))
        {
            repeat.event = event;
            repeat.count = repeat.count.saturating_add(1);
            return;
        }
        if self.repeats.len() == REPEAT_CAPACITY {
            let repeat = self.repeats.remove(0);
            self.report_repeat(&repeat);
        }
        self.write(&event, None);
        self.repeats.push(Repeat {
            written_at: now,
            event,
            count: 0,
        });
    }

    fn flush_account_repeats(&mut self, context: &DiagnosticContext) {
        let repeats: Vec<_> = self
            .repeats
            .extract_if(.., |repeat| {
                let previous = match &repeat.event {
                    DiagnosticEvent::SyncFailure { context, .. }
                    | DiagnosticEvent::SyncRetry { context, .. } => context,
                    _ => return false,
                };
                previous.account == context.account && previous.backend == context.backend
            })
            .collect();
        for repeat in repeats {
            self.report_repeat(&repeat);
        }
    }

    fn flush_repeats(&mut self, now: Instant, all: bool) {
        while let Some(first) = self.repeats.first() {
            if !all && now.duration_since(first.written_at) < REPEAT_INTERVAL {
                break;
            }
            let first = self.repeats.remove(0);
            self.report_repeat(&first);
        }
    }

    fn report_repeat(&mut self, repeat: &Repeat) {
        if repeat.count > 0 {
            self.write(&repeat.event, Some(repeat.count));
        }
    }

    fn report_overflow(&mut self, control: &Control) {
        let dropped = control.dropped.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            self.write(&QueueStatus::QueueOverflow { dropped }, None);
        }
    }

    fn write(&mut self, event: &impl Serialize, repeats: Option<u64>) {
        let now = Instant::now();
        if self.files.is_none() && now >= self.reopen_at {
            self.files = LogFiles::open(self.data_dir).ok();
            self.reopen_at = now + DISK_RETRY_INTERVAL;
        }
        if let Some(files) = self.files.as_mut()
            && let Some(line) = encode(&self.session, event, repeats)
            && files.append(&line).is_err()
        {
            self.files = None;
            self.reopen_at = now + DISK_RETRY_INTERVAL;
        }
    }
}

fn same_retry(first: &DiagnosticEvent, next: &DiagnosticEvent) -> bool {
    match (first, next) {
        (
            DiagnosticEvent::SyncFailure {
                context: a,
                code: a_code,
                will_retry: a_retry,
            },
            DiagnosticEvent::SyncFailure {
                context: b,
                code: b_code,
                will_retry: b_retry,
            },
        ) => {
            a.account == b.account
                && a.backend == b.backend
                && a_code == b_code
                && a_retry == b_retry
        }
        (
            DiagnosticEvent::SyncRetry { context: a, .. },
            DiagnosticEvent::SyncRetry { context: b, .. },
        ) => a.account == b.account && a.backend == b.backend,
        (DiagnosticEvent::ImapLoginFailure { .. }, DiagnosticEvent::ImapLoginFailure { .. }) => {
            first == next
        }
        _ => false,
    }
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum QueueStatus {
    QueueOverflow { dropped: u64 },
}

fn encode(session: &str, event: &impl Serialize, repeats: Option<u64>) -> Option<Vec<u8>> {
    #[derive(Serialize)]
    struct Record<'a, Event> {
        timestamp: String,
        version: &'static str,
        session: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        repeats: Option<u64>,
        #[serde(flatten)]
        event: &'a Event,
    }

    let mut line = serde_json::to_vec(&Record {
        timestamp: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        version: env!("CARGO_PKG_VERSION"),
        session,
        repeats,
        event,
    })
    .ok()?;
    if line.len() >= LINE_LIMIT {
        return None;
    }
    line.push(b'\n');
    Some(line)
}

#[cfg(test)]
mod tests;
