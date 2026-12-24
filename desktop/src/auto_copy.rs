//! Opt-in new-mail automation. Clipboard writes stay in the Rust host even
//! when the webview is hidden or released; notification preferences are separate.

use std::{
    collections::{HashSet, VecDeque},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use mailx_core::mail::verification_code::is_candidate_subject;
use mailx_core::{AppError, ErrorCode, MailxCore, NewMail, NotificationScope, SettingsSnapshot};
use tauri::{AppHandle, Manager};

use crate::{state::DesktopState, verification_codes};

const MAX_CANDIDATES: usize = 5;
/// One worker leaves the shared two-read gate at least one slot for
/// notification previews and the reader's own recognition.
const MAX_WORKERS: usize = 1;
const MAX_COPIED: usize = 512;
const BATCH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct AutoCopy {
    /// Held only for short bookkeeping, never across clipboard I/O: NewMail
    /// admission runs on core worker threads and must not wait on the OS.
    policy: Mutex<Policy>,
    /// Serializes the final clipboard write with settings changes, so an
    /// opt-out either lands before a write's admission or after it finishes.
    write_gate: Mutex<()>,
}

impl AutoCopy {
    fn policy(&self) -> MutexGuard<'_, Policy> {
        self.policy
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn settings_changed(&self, snapshot: &SettingsSnapshot) {
        let _gate = self
            .write_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        self.policy().apply(snapshot);
    }

    /// Admission and commit take the policy lock briefly; the clipboard call
    /// runs between them under the write gate only.
    fn write(
        &self,
        snapshot: &SettingsSnapshot,
        epoch: u64,
        message: &Message,
        deadline: Instant,
        write: impl FnOnce() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        let _gate = self
            .write_gate
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        {
            let mut policy = self.policy();
            policy.apply(snapshot);
            policy.admit(epoch, message, deadline)?;
        }
        write()?;
        self.policy().record(message);
        Ok(())
    }
}

#[derive(Default)]
struct Policy {
    revision: Option<u64>,
    enabled: bool,
    scope: NotificationScope,
    muted_accounts: HashSet<String>,
    muted_senders: HashSet<String>,
    // Disabling and re-enabling must not resurrect work admitted before opt-out.
    epoch: u64,
    copied: VecDeque<String>,
    newest: Option<(DateTime<Utc>, String)>,
    workers: usize,
    pending: Option<Batch>,
}

impl Policy {
    fn allows(&self, message: &Message) -> bool {
        if self.muted_accounts.contains(&message.account_id)
            || self.muted_senders.contains(&message.sender_address)
        {
            return false;
        }
        match self.scope {
            NotificationScope::All => true,
            NotificationScope::MainList => message.in_main_list,
            NotificationScope::PriorityOnly => message.is_priority,
        }
    }

    fn apply(&mut self, snapshot: &SettingsSnapshot) {
        if self
            .revision
            .is_some_and(|revision| revision >= snapshot.revision)
        {
            return;
        }
        let enabled = snapshot.settings.mail.auto_copy_verification_codes;
        let notifications = &snapshot.settings.notifications;
        let scope = notifications.effective_scope();
        let scope_tightened = matches!(
            (self.scope, scope),
            (
                NotificationScope::All,
                NotificationScope::MainList | NotificationScope::PriorityOnly
            ) | (NotificationScope::MainList, NotificationScope::PriorityOnly)
        );
        if enabled != self.enabled || scope_tightened {
            self.epoch = self.epoch.wrapping_add(1);
            self.pending = None;
        }
        self.enabled = enabled;
        self.scope = scope;
        self.muted_accounts = notifications.muted_accounts.iter().cloned().collect();
        self.muted_senders = notifications
            .muted_senders
            .iter()
            .map(|sender| sender.trim().to_ascii_lowercase())
            .filter(|sender| !sender.is_empty())
            .collect();
        self.revision = Some(snapshot.revision);
        if let Some(mut pending) = self.pending.take() {
            pending.messages.retain(|message| self.allows(message));
            if !pending.messages.is_empty() {
                self.pending = Some(pending);
            }
        }
    }

    /// Capture consent when the event arrives, before any async scheduling.
    /// Bursts coalesce to five newest pending candidates instead of losing the
    /// newest event while the worker waits on older network reads.
    fn enqueue(&mut self, messages: Vec<Message>) -> bool {
        if !self.enabled {
            return false;
        }
        let filtered: Vec<Message> = messages
            .into_iter()
            .filter(|message| self.allows(message))
            .collect();
        if filtered.is_empty() {
            return false;
        }
        let pending = self.pending.get_or_insert_with(|| Batch {
            epoch: self.epoch,
            messages: Vec::new(),
        });
        pending.messages.extend(filtered);
        sort_candidates(&mut pending.messages);
        if self.workers >= MAX_WORKERS {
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

    fn admit(&self, epoch: u64, message: &Message, deadline: Instant) -> Result<(), AppError> {
        let rank = (message.received_at, message.email_id.clone());
        if !self.enabled
            || !self.allows(message)
            || self.epoch != epoch
            || Instant::now() >= deadline
            || self.copied.contains(&message.email_id)
            || self.newest.as_ref().is_some_and(|newest| newest >= &rank)
        {
            return Err(AppError::new(ErrorCode::Forbidden));
        }
        Ok(())
    }

    /// Only after a successful write, so a failure does not consume the candidate.
    fn record(&mut self, message: &Message) {
        self.newest = Some((message.received_at, message.email_id.clone()));
        self.copied.push_back(message.email_id.clone());
        while self.copied.len() > MAX_COPIED {
            self.copied.pop_front();
        }
    }
}

#[derive(Clone)]
struct Message {
    account_id: String,
    email_id: String,
    sender_address: String,
    received_at: DateTime<Utc>,
    is_priority: bool,
    in_main_list: bool,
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
                account_id: mail.account_id.clone(),
                email_id: message.email_id.clone(),
                sender_address: message.from.address.trim().to_ascii_lowercase(),
                received_at,
                is_priority: message.is_priority,
                in_main_list: message.in_main_list,
            })
        })
        .collect::<Vec<_>>();
    sort_candidates(&mut messages);
    messages
}

pub(crate) fn settings_changed(app: &AppHandle, snapshot: &SettingsSnapshot) {
    if let Some(state) = app.try_state::<AutoCopy>() {
        state.settings_changed(snapshot);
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
    if !state.policy().enqueue(messages) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut slot = WorkerSlot(Some(app.clone()));
        loop {
            // A separate statement: the guard must drop before the batch runs.
            let next = app.state::<AutoCopy>().policy().next_batch();
            let Some(batch) = next else { break };
            process_batch(&app, batch).await;
        }
        // `next_batch` released the slot when it found nothing to do.
        slot.0 = None;
    });
}

/// Returns the worker slot if the task unwinds, so a panic cannot leave the
/// feature permanently busy until restart.
struct WorkerSlot(Option<AppHandle>);

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        if let Some(app) = self.0.take() {
            let state = app.state::<AutoCopy>();
            let mut policy = state.policy();
            policy.workers = policy.workers.saturating_sub(1);
        }
    }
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
        let (active, allowed) = app
            .state::<AutoCopy>()
            .policy
            .lock()
            .map(|policy| {
                (
                    policy.enabled && policy.epoch == epoch,
                    policy.allows(&message),
                )
            })
            .unwrap_or((false, false));
        if !active {
            break;
        }
        if !allowed {
            continue;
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
    let mut locale = None;
    // Lock order: core service -> settings read -> write gate -> clipboard.
    // The policy lock is never held across the clipboard call or core.
    let outcome = core.copy_new_verification_code(&message.email_id, &recognition, |code| {
        let snapshot = app
            .state::<DesktopState>()
            .notification_snapshot()
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
        locale = Some(snapshot.effective_locale);
        app.state::<AutoCopy>()
            .write(&snapshot, epoch, message, deadline, || {
                verification_codes::write_clipboard(app, code)
            })
    })?;
    // Same workbench toast as a notification-button copy; auto-copy never
    // arranges cleanup, so this only announces the result.
    if let Some(locale) = locale {
        verification_codes::finish_copy(app, core, outcome, true, locale);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
