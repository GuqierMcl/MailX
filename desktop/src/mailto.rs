//! System `mailto:` launch and activation routing.
//!
//! External `mailto:` links can arrive on cold start (argv / macOS `Opened`),
//! while running in the foreground, or while minimized / released to the
//! background tray. Delivery is always pushed onto the async runtime so the
//! Windows `single-instance` `WM_COPYDATA` UI callback never blocks or builds
//! windows inline.

use std::collections::VecDeque;
use std::sync::Mutex;

use mailx_core::{ComposeOpenMode, CreateDraftRequest, parse_mailto_url};
use tauri::{AppHandle, Manager};

use crate::state::DesktopState;
use crate::window_access::parse_draft_id;

pub(crate) const MAX_MAILTO_URLS: usize = 8;
pub(crate) const MAX_MAILTO_BYTES: usize = 65_536;

#[derive(Default)]
struct Buffer {
    ready: bool,
    started_hidden: bool,
    pending: VecDeque<String>,
}

/// Buffers `mailto:` URLs that arrive before `MailxCore` finishes opening.
#[derive(Default)]
pub(crate) struct MailtoQueue(Mutex<Buffer>);

impl MailtoQueue {
    pub(crate) fn from_startup_args<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let pending = extract_mailto_args(args).into_iter().collect();
        Self(Mutex::new(Buffer {
            ready: false,
            started_hidden: false,
            pending,
        }))
    }

    pub(crate) fn mark_started_hidden(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .started_hidden = true;
    }

    fn take_started_hidden(&self) -> bool {
        let mut inner = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let was_hidden = inner.started_hidden;
        inner.started_hidden = false;
        was_hidden
    }

    /// Buffers validated URLs while `MailxCore` is not ready, or returns `Some`
    /// when ready for immediate async dispatch.
    pub(crate) fn enqueue_or_take_ready(&self, accepted: Vec<String>) -> Option<Vec<String>> {
        let mut inner = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if inner.ready {
            return Some(accepted);
        }
        for url in accepted {
            if inner.pending.len() >= MAX_MAILTO_URLS {
                break;
            }
            inner.pending.push_back(url);
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn pending_for_test(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending
            .iter()
            .cloned()
            .collect()
    }
}

fn accept_mailto_str(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() < 7
        || trimmed.len() > MAX_MAILTO_BYTES
        || !trimmed.as_bytes()[..7].eq_ignore_ascii_case(b"mailto:")
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Extracts bounded `mailto:` arguments from a process argv slice (skipping
/// `argv[0]`). Never interprets unknown arguments as flags.
pub(crate) fn extract_mailto_args<I, S>(args: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .skip(1)
        .filter_map(|arg| accept_mailto_str(arg.as_ref()))
        .take(MAX_MAILTO_URLS)
        .collect()
}

pub(crate) fn has_mailto_arg<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    !extract_mailto_args(args).is_empty()
}

/// Whether a cold start carrying a `mailto:` link can create the main window
/// hidden first so `openMode == Window` pops only the composer window without
/// leaving the user with no tray/Dock path back to the main window.
pub(crate) fn can_start_hidden_for_mailto<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    if !has_mailto_arg(args) {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        crate::tray_support::appindicator_available()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// Handles a second-instance invocation. Returns `true` when one or more
/// `mailto:` arguments were captured so the caller does not unconditionally
/// raise `MAIN_WINDOW` over the user's browser.
pub(crate) fn handle_single_instance<S: AsRef<str>>(app: &AppHandle, args: &[S]) -> bool {
    let urls = extract_mailto_args(args);
    if urls.is_empty() {
        return false;
    }
    enqueue_or_dispatch(app, urls);
    true
}

/// Buffers `mailto:` URLs until `MailxCore` is ready, or spawns async routing
/// immediately once ready. Never blocks the caller thread.
pub(crate) fn enqueue_or_dispatch(app: &AppHandle, urls: Vec<String>) {
    let accepted: Vec<String> = urls
        .into_iter()
        .filter_map(|url| accept_mailto_str(&url))
        .take(MAX_MAILTO_URLS)
        .collect();
    if accepted.is_empty() {
        return;
    }
    if crate::compose::handle_reopen_during_quit(app, &accepted)
        == crate::compose::ReopenOutcome::RelaunchArmed
    {
        return;
    }
    let Some(queue) = app.try_state::<MailtoQueue>() else {
        return;
    };
    if let Some(dispatch) = queue.enqueue_or_take_ready(accepted) {
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            process_urls(handle, dispatch).await;
        });
    }
}

/// Connects `MailtoQueue` to `DesktopState` startup completion and failure.
pub(crate) fn setup(app: &AppHandle, state: &DesktopState) {
    let ready_app = app.clone();
    state.add_ready_hook(move || {
        let drained: Vec<String> = {
            let Some(queue) = ready_app.try_state::<MailtoQueue>() else {
                return;
            };
            let mut inner = queue
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.ready = true;
            inner.started_hidden = false;
            inner.pending.drain(..).collect()
        };
        if !drained.is_empty() {
            let handle = ready_app.clone();
            tauri::async_runtime::spawn(async move {
                process_urls(handle, drained).await;
            });
        }
    });

    // If a cold-start `mailto:` hid `MAIN_WINDOW` and core startup failed,
    // reveal `MAIN_WINDOW` so the user sees the recovery screen.
    let failed_app = app.clone();
    state.add_startup_failed_hook(move || {
        if let Some(queue) = failed_app.try_state::<MailtoQueue>()
            && queue.take_started_hidden()
        {
            crate::window_chrome::focus_main_window(&failed_app);
        }
    });
}

async fn process_urls(app: AppHandle, urls: Vec<String>) {
    if crate::compose::is_quitting(&app) {
        return;
    }
    let Some(state) = app.try_state::<DesktopState>() else {
        return;
    };
    let compose_settings = state.compose_settings().unwrap_or_default();
    if matches!(
        compose_settings.open_mode,
        ComposeOpenMode::Inline | ComposeOpenMode::Floating
    ) {
        for url in urls {
            crate::lifecycle::dispatch_mailto_to_main(&app, url);
        }
        return;
    }

    let default_account_id = compose_settings.default_account_id;
    for url in urls {
        if crate::compose::is_quitting(&app) {
            return;
        }
        let Some(prefill) = parse_mailto_url(&url) else {
            crate::lifecycle::dispatch_mailto_to_main(&app, url);
            continue;
        };
        let default_for_run = default_account_id.clone();
        let created = state
            .run(move |core| {
                core.draft_create(
                    CreateDraftRequest {
                        account_id: None,
                        sender_address: None,
                        to: prefill.to,
                        cc: prefill.cc,
                        bcc: prefill.bcc,
                        subject: prefill.subject,
                        body_html: prefill.body_html,
                        client_mutation_id: uuid::Uuid::new_v4().hyphenated().to_string(),
                        signature: None,
                        template: None,
                    },
                    &default_for_run,
                )
            })
            .await;

        let opened = match created {
            Ok(draft) => match parse_draft_id(&draft.id) {
                Some(id) => crate::compose::open_checked_draft(&app, &state, id, true, None, None)
                    .await
                    .is_ok(),
                None => false,
            },
            Err(_) => false,
        };
        if !opened {
            crate::lifecycle::dispatch_mailto_to_main(&app, url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_only_bounded_mailto_args_skipping_argv0() {
        let oversized = format!("mailto:a@example.com?body={}", "x".repeat(MAX_MAILTO_BYTES));
        let args = vec![
            "mailto:ignored-as-argv0@example.com".to_owned(),
            "--flag".to_owned(),
            "https://example.com".to_owned(),
            "  MAILTO:alice@example.com?subject=Hi  ".to_owned(),
            oversized,
            "mailto:bob@example.com".to_owned(),
        ];
        assert_eq!(
            extract_mailto_args(&args),
            vec![
                "MAILTO:alice@example.com?subject=Hi".to_owned(),
                "mailto:bob@example.com".to_owned(),
            ]
        );
    }

    #[test]
    fn caps_extracted_mailto_args_to_max_limit() {
        let mut args = vec!["mailx-desktop".to_owned()];
        for i in 0..16 {
            args.push(format!("mailto:user{i}@example.com"));
        }
        let extracted = extract_mailto_args(&args);
        assert_eq!(extracted.len(), MAX_MAILTO_URLS);
        assert_eq!(extracted[0], "mailto:user0@example.com");
        assert_eq!(extracted[7], "mailto:user7@example.com");
    }

    #[test]
    fn cold_start_queue_buffers_up_to_cap() {
        let mut args = vec!["mailx-desktop".to_owned()];
        for i in 0..12 {
            args.push(format!("mailto:u{i}@example.com"));
        }
        let queue = MailtoQueue::from_startup_args(&args);
        let inner = queue.0.lock().unwrap();
        assert!(!inner.ready);
        assert_eq!(inner.pending.len(), MAX_MAILTO_URLS);
    }
}
