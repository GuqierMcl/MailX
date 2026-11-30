//! Opt-in new-mail automation. Clipboard writes stay in the Rust host even
//! when the webview is hidden or released; notification preferences are separate.

use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use mailx_core::mail::verification_code::is_candidate_subject;
use mailx_core::{AppError, ErrorCode, MailxCore, NewMail, SettingsSnapshot};
use tauri::{AppHandle, Manager};

use crate::{state::DesktopState, verification_codes};

const MAX_CANDIDATES: usize = 5;
const MAX_COPIED: usize = 512;
const BATCH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct AutoCopy {
    policy: Mutex<Policy>,
}

#[derive(Default)]
struct Policy {
    revision: Option<u64>,
    enabled: bool,
    // Disabling and re-enabling must not resurrect work admitted before opt-out.
    epoch: u64,
    copied: VecDeque<String>,
    newest: Option<(DateTime<Utc>, String)>,
    workers: usize,
    pending: Option<Batch>,
}

impl Policy {
    fn apply(&mut self, snapshot: &SettingsSnapshot) {
        if self
            .revision
            .is_some_and(|revision| revision >= snapshot.revision)
        {
            return;
        }
        let enabled = snapshot.settings.mail.auto_copy_verification_codes;
        if enabled != self.enabled {
            self.epoch = self.epoch.wrapping_add(1);
            self.pending = None;
        }
        self.enabled = enabled;
        self.revision = Some(snapshot.revision);
    }

    /// Capture consent when the event arrives, before any async scheduling.
    /// Bursts coalesce to five newest pending candidates instead of losing the
    /// newest event while both workers wait on older network reads.
    fn enqueue(&mut self, messages: Vec<Message>) -> bool {
        if !self.enabled || messages.is_empty() {
            return false;
        }
        let pending = self.pending.get_or_insert_with(|| Batch {
            epoch: self.epoch,
            messages: Vec::new(),
        });
        pending.messages.extend(messages);
        sort_candidates(&mut pending.messages);
        if self.workers >= 2 {
            return false;
        }
        self.workers += 1;
        true
    }

    fn next_batch(&mut self) -> Option<Batch> {
        let batch = self.pending.take();
        if batch.is_none() {
            self.workers -= 1;
        }
        batch
    }

    fn write(
        &mut self,
        epoch: u64,
        message: &Message,
        deadline: Instant,
        write: impl FnOnce() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        let rank = (message.received_at, message.email_id.clone());
        if !self.enabled
            || self.epoch != epoch
            || Instant::now() >= deadline
            || self.copied.contains(&message.email_id)
            || self.newest.as_ref().is_some_and(|newest| newest >= &rank)
        {
            return Err(AppError::new(ErrorCode::Forbidden));
        }
        write()?;
        self.newest = Some(rank);
        self.copied.push_back(message.email_id.clone());
        while self.copied.len() > MAX_COPIED {
            self.copied.pop_front();
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Message {
    email_id: String,
    received_at: DateTime<Utc>,
}

struct Batch {
    epoch: u64,
    messages: Vec<Message>,
}

fn sort_candidates(messages: &mut Vec<Message>) {
    messages.sort_by(|a, b| (b.received_at, &b.email_id).cmp(&(a.received_at, &a.email_id)));
    messages.dedup_by(|a, b| a.email_id == b.email_id);
    messages.truncate(MAX_CANDIDATES);
}

fn candidates(mail: &NewMail, now: DateTime<Utc>) -> Vec<Message> {
    let mut messages = mail
        .messages
        .iter()
        .filter_map(|message| {
            if !is_candidate_subject(&message.subject) {
                return None;
            }
            let received_at = DateTime::parse_from_rfc3339(&message.received_at)
                .ok()?
                .to_utc();
            let age = now.signed_duration_since(received_at);
            if age < chrono::Duration::zero() || age > chrono::Duration::minutes(10) {
                return None;
            }
            Some(Message {
                email_id: message.email_id.clone(),
                received_at,
            })
        })
        .collect::<Vec<_>>();
    sort_candidates(&mut messages);
    messages
}

pub(crate) fn settings_changed(app: &AppHandle, snapshot: &SettingsSnapshot) {
    if let Some(state) = app.try_state::<AutoCopy>() {
        state
            .policy
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .apply(snapshot);
    }
}

pub(crate) fn setup(app: &AppHandle, state: &DesktopState) {
    let app = app.clone();
    state.add_ready_hook(move || {
        if let Some(snapshot) = app.state::<DesktopState>().notification_snapshot() {
            settings_changed(&app, &snapshot);
        }
    });
}

fn failure(app: &AppHandle, error: AppError) {
    if error.code != ErrorCode::Forbidden
        && let Some(diagnostics) = app.try_state::<crate::diagnostics::Diagnostics>()
    {
        diagnostics.sink()(
            mailx_core::diagnostics::DiagnosticEvent::VerificationCodeCopyFailure {
                code: error.code,
            },
        );
    }
}

/// Called only for actual NewMail events, before any notification filtering.
/// Admission is bounded before spawning; no webview or notification is needed.
pub(crate) fn new_mail(app: &AppHandle, mail: &NewMail) {
    let messages = candidates(mail, Utc::now());
    if messages.is_empty() {
        return;
    }
    let state = app.state::<AutoCopy>();
    if !state
        .policy
        .lock()
        .is_ok_and(|mut policy| policy.enqueue(messages))
    {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let next = app
                .state::<AutoCopy>()
                .policy
                .lock()
                .ok()
                .and_then(|mut policy| policy.next_batch());
            let Some(batch) = next else { break };
            process_batch(&app, batch).await;
        }
    });
}

async fn process_batch(app: &AppHandle, batch: Batch) {
    let initial = {
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || app.state::<DesktopState>().core()).await
    };
    let Ok(Ok(core)) = initial else { return };
    let Batch { epoch, messages } = batch;
    let deadline = Instant::now() + BATCH_TIMEOUT;
    for message in messages {
        if !app
            .state::<AutoCopy>()
            .policy
            .lock()
            .is_ok_and(|policy| policy.enabled && policy.epoch == epoch)
        {
            break;
        }
        let result = tokio::time::timeout_at(
            tokio::time::Instant::from_std(deadline),
            core.notification_verification_code(message.email_id.clone()),
        )
        .await;
        match result {
            Ok(Ok(Some(_))) => {}
            Ok(Ok(None)) => continue,
            Ok(Err(error)) => {
                failure(app, error);
                continue;
            }
            Err(_) => break,
        }
        let copied = {
            let app = app.clone();
            let core = core.clone();
            tauri::async_runtime::spawn_blocking(move || {
                copy(&app, &core, epoch, &message, deadline)
            })
            .await
        };
        match copied {
            Ok(Ok(())) => break, // One clipboard value per batch, newest eligible first.
            Ok(Err(error)) => failure(app, error),
            Err(_) => failure(app, AppError::new(ErrorCode::Internal)),
        }
    }
}

fn copy(
    app: &AppHandle,
    core: &MailxCore,
    epoch: u64,
    message: &Message,
    deadline: Instant,
) -> Result<(), AppError> {
    let status = core.cached_verification_code_status(&message.email_id)?;
    let recognition = status
        .recognition_id
        .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
    // Lock order: core service -> settings read -> auto policy -> clipboard.
    // No code under the policy lock calls back into core.
    core.copy_new_verification_code(&message.email_id, &recognition, |code| {
        let snapshot = app
            .state::<DesktopState>()
            .notification_snapshot()
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
        let state = app.state::<AutoCopy>();
        let mut policy = state
            .policy
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        policy.apply(&snapshot);
        policy.write(epoch, message, deadline, || {
            verification_codes::write_clipboard(app, code)
        })
    })?;
    Ok(())
}

#[cfg(test)]
mod tests;
