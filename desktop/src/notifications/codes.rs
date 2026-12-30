//! Bounded preparation of new-mail notifications and explicit copy actions.
//! Codes remain in this process; native action payloads contain only random IDs.

use std::{collections::HashMap, sync::Arc, time::Duration};

use mailx_core::diagnostics::NewMailNoticeOutcome;
use mailx_core::mail::verification_code::{Candidate, is_candidate_subject};
use mailx_core::{NewMail, NotificationSettings, SettingsSnapshot, SupportedLocale};
use tauri::{AppHandle, Manager};

use super::{
    AccountNotifications, Shown, log_notice, plan_localized, show, window_in_front, withheld,
};
use crate::state::DesktopState;

const MAX_CODE_NOTICES: usize = 5;
const PREPARATION_TIMEOUT: Duration = Duration::from_secs(8);

struct CodeState {
    batches: Arc<tokio::sync::Semaphore>,
    // Copy lock order: account retirement -> core service -> policy -> actions
    // -> clipboard. Notification preparation queries core before locking policy.
    policy: std::sync::Mutex<Option<Policy>>,
    #[cfg(any(target_os = "macos", windows))]
    actions: std::sync::Mutex<ActionStore>,
    #[cfg(any(target_os = "macos", windows))]
    native_available: bool,
}

/// Called from the core's copy callback after message identity is locked. Read
/// preferences now, so waiting for the core cannot retain an old cleanup choice.
/// This function must never call back into core while holding the policy lock.
pub(crate) fn write_verification_code(
    app: &AppHandle,
    snapshot: &SettingsSnapshot,
    email_id: &str,
    recognition_id: &str,
    native_token: Option<&str>,
    write: impl FnOnce() -> Result<(), mailx_core::AppError>,
) -> Result<mailx_core::VerificationCodeCopyPolicy, mailx_core::AppError> {
    let state = app.state::<CodeState>();
    let mut policy_guard = state
        .policy
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    apply_policy(
        &mut policy_guard,
        snapshot.revision,
        &snapshot.settings.notifications,
        snapshot.effective_locale,
        snapshot
            .settings
            .mail
            .mark_verification_mail_read_after_copy,
        snapshot.settings.mail.trash_verification_mail_after_copy,
    );
    let policy = policy_guard.as_ref().unwrap();
    let copy_policy = mailx_core::VerificationCodeCopyPolicy {
        mark_read_after_copy: policy.mark_read_after_copy,
        trash_after_copy: policy.trash_after_copy,
    };
    #[cfg(any(target_os = "macos", windows))]
    if let Some(token) = native_token {
        let mut actions = state
            .actions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let entry = actions
            .get(token, std::time::Instant::now())
            .filter(|entry| {
                entry.email_id == email_id
                    && entry.recognition_id == recognition_id
                    && copy_allowed(
                        &policy.settings,
                        &entry.account_id,
                        &entry.sender_address,
                        entry.is_priority,
                    )
            })
            .ok_or_else(|| mailx_core::AppError::new(mailx_core::ErrorCode::Forbidden))?;
        let _ = entry;
        write()?;
        actions.remove(token);
        drop(actions);
        drop(policy_guard);
        #[cfg(target_os = "macos")]
        super::macos::remove_delivered(&[token.to_owned()]);
        return Ok(copy_policy);
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (email_id, recognition_id);
        if native_token.is_some() {
            return Err(mailx_core::AppError::new(mailx_core::ErrorCode::Forbidden));
        }
    }
    write()?;
    Ok(copy_policy)
}

struct Policy {
    revision: u64,
    settings: NotificationSettings,
    locale: SupportedLocale,
    mark_read_after_copy: bool,
    trash_after_copy: bool,
}

fn apply_policy(
    policy: &mut Option<Policy>,
    revision: u64,
    settings: &NotificationSettings,
    locale: SupportedLocale,
    mark_read_after_copy: bool,
    trash_after_copy: bool,
) {
    if policy
        .as_ref()
        .is_none_or(|current| current.revision < revision)
    {
        *policy = Some(Policy {
            revision,
            settings: settings.clone(),
            locale,
            mark_read_after_copy,
            trash_after_copy,
        });
    }
}

pub(crate) fn setup(app: &AppHandle, accounts: Arc<AccountNotifications>) {
    #[cfg(any(target_os = "macos", windows))]
    let native_available = {
        let handle = app.clone();
        let handler: super::CodeActionHandler = Arc::new(move |action| {
            let handle = handle.clone();
            let accounts = accounts.clone();
            tauri::async_runtime::spawn_blocking(move || handle_action(&handle, &accounts, action));
        });
        #[cfg(target_os = "macos")]
        {
            let live_app = app.clone();
            let is_live_code_token: super::macos::TokenCheck = Arc::new(move |token| {
                let in_codes = live_app.try_state::<CodeState>().is_some_and(|state| {
                    state
                        .actions
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .entries
                        .iter()
                        .any(|entry| entry.token == token)
                });
                in_codes || crate::verification_codes::has_live_undo_token(&live_app, token)
            });
            native::setup(app, handler, is_live_code_token).is_ok()
        }
        #[cfg(windows)]
        {
            native::setup(app, handler).is_ok()
        }
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = accounts;
    app.manage(CodeState {
        batches: Arc::new(tokio::sync::Semaphore::new(2)),
        policy: Default::default(),
        #[cfg(any(target_os = "macos", windows))]
        actions: Default::default(),
        #[cfg(any(target_os = "macos", windows))]
        native_available,
    });
}

/// Initial filtering avoids fetching content for suppressed/private notices.
/// Settings and focus are read again after preparation, immediately before show.
pub(crate) fn new_mail(app: &AppHandle, mail: NewMail, accounts: Arc<AccountNotifications>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let initial = {
            let app = app.clone();
            let mail = mail.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let state = app.try_state::<DesktopState>()?;
                let (settings, _) = state.notification_settings()?;
                if let Some(reason) = withheld(&mail, &settings, window_in_front(&app)) {
                    log_notice(&app, &mail, reason);
                    return None;
                }
                Some((settings, state.core().ok()))
            })
            .await
            .ok()
            .flatten()
        };
        let Some((settings, core)) = initial else {
            return;
        };
        let mut found = HashMap::new();
        let gate = app.state::<CodeState>().batches.clone();
        // A burst cannot queue unlimited network jobs or hold ordinary notices.
        if settings.show_preview
            && let Some(core) = core.as_ref()
            && let Ok(_permit) = gate.try_acquire_owned()
        {
            let deadline = tokio::time::Instant::now() + PREPARATION_TIMEOUT;
            for message in mail
                .messages
                .iter()
                .filter(|message| {
                    is_candidate_subject(&message.subject)
                        && !settings.is_sender_muted(&message.from.address)
                        && scope_allows(&settings, message)
                })
                .take(MAX_CODE_NOTICES)
            {
                let Ok(snapshot) = app
                    .state::<DesktopState>()
                    .settings(|store| store.get())
                    .await
                else {
                    break;
                };
                let current = &snapshot.settings.notifications;
                if !current.enabled
                    || !current.show_preview
                    || current.muted_accounts.contains(&mail.account_id)
                {
                    break;
                }
                if current.is_sender_muted(&message.from.address) || !scope_allows(current, message)
                {
                    continue;
                }
                let result = tokio::time::timeout_at(
                    deadline,
                    core.notification_verification_code(message.email_id.clone()),
                )
                .await;
                match result {
                    Ok(Ok(Some(candidate))) => {
                        crate::verification_codes::recognized(&app, message.email_id.clone());
                        found.insert(message.email_id.clone(), candidate);
                    }
                    Err(_) => break,
                    _ => {}
                }
            }
        }
        tauri::async_runtime::spawn_blocking(move || {
            let current = accounts.deliver(
                &mail.account_id,
                || {
                    let state = app.try_state::<DesktopState>()?;
                    let snapshot = state.notification_snapshot()?;
                    found.retain(|id, _| {
                        core.as_ref().is_some_and(|core| {
                            core.notification_code_is_current(&mail.account_id, id)
                                .unwrap_or(false)
                        })
                    });
                    let recognitions: HashMap<String, String> = found
                        .iter()
                        .filter_map(|(id, candidate)| {
                            core.as_ref()?
                                .cached_verification_code_status(id)
                                .ok()
                                .filter(|status| {
                                    status.code.as_deref() == Some(candidate.code.as_str())
                                })
                                .and_then(|status| status.recognition_id)
                                .map(|recognition| (id.clone(), recognition))
                        })
                        .collect();
                    found.retain(|id, _| recognitions.contains_key(id));
                    Some((
                        snapshot,
                        window_in_front(&app),
                        std::mem::take(&mut found),
                        recognitions,
                    ))
                },
                |(snapshot, focused, found, recognitions)| {
                    let state = app.state::<CodeState>();
                    let mut policy = state.policy.lock().unwrap_or_else(|e| e.into_inner());
                    apply_policy(
                        &mut policy,
                        snapshot.revision,
                        &snapshot.settings.notifications,
                        snapshot.effective_locale,
                        snapshot
                            .settings
                            .mail
                            .mark_verification_mail_read_after_copy,
                        snapshot.settings.mail.trash_verification_mail_after_copy,
                    );
                    let policy = policy.as_ref().unwrap();
                    let deliveries =
                        plan_batch(&mail, &policy.settings, focused, policy.locale, &found);
                    let mut outcome = withheld(&mail, &policy.settings, focused)
                        .unwrap_or(NewMailNoticeOutcome::Refused);
                    for delivery in deliveries {
                        let recognition = delivery
                            .shown
                            .email_id
                            .as_ref()
                            .and_then(|id| recognitions.get(id))
                            .cloned();
                        if deliver(&app, delivery, policy.locale, recognition) {
                            outcome = NewMailNoticeOutcome::Submitted;
                        }
                    }
                    log_notice(&app, &mail, outcome);
                },
            );
            if !current {
                log_notice(&app, &mail, NewMailNoticeOutcome::Outdated);
            }
        })
        .await
        .ok();
    });
}

struct Delivery {
    shown: Shown,
    code: Option<Candidate>,
    sender_address: Option<String>,
    is_priority: bool,
}

/// Detected messages leave the ordinary account summary, so each arrival is
/// represented once. Sound is played only for the first notice in the batch.
fn plan_batch(
    mail: &NewMail,
    settings: &NotificationSettings,
    focused: bool,
    locale: SupportedLocale,
    found: &HashMap<String, Candidate>,
) -> Vec<Delivery> {
    if plan_localized(mail, settings, focused, locale).is_none() {
        return Vec::new();
    }
    if !settings.show_preview {
        return vec![Delivery {
            shown: plan_localized(mail, settings, focused, locale).unwrap(),
            code: None,
            sender_address: None,
            is_priority: false,
        }];
    }
    let mut remaining = mail.clone();
    let mut deliveries = Vec::new();
    let mut emitted = std::collections::HashSet::new();
    for message in &mail.messages {
        let Some(code) = found.get(&message.email_id) else {
            continue;
        };
        if !emitted.insert(&message.email_id) {
            continue;
        }
        let one = NewMail {
            count: 1,
            messages: vec![message.clone()],
            ..mail.clone()
        };
        let Some(mut shown) = plan_localized(&one, settings, focused, locale) else {
            continue;
        };
        shown.body = format!("{}\n{}", locale.verification_code(&code.code), shown.body);
        deliveries.push(Delivery {
            shown,
            code: Some(code.clone()),
            sender_address: Some(message.from.address.clone()),
            is_priority: message.is_priority,
        });
    }
    remaining
        .messages
        .retain(|message| !emitted.contains(&message.email_id));
    remaining.count = remaining.count.saturating_sub(emitted.len() as u32);
    if let Some(shown) = plan_localized(&remaining, settings, focused, locale) {
        deliveries.push(Delivery {
            shown,
            code: None,
            sender_address: None,
            is_priority: false,
        });
    }
    for delivery in deliveries.iter_mut().skip(1) {
        delivery.shown.system_sound = None;
        delivery.shown.own_sound = None;
    }
    deliveries
}

/// `false` when the system did not take the notification.
fn deliver(
    app: &AppHandle,
    delivery: Delivery,
    locale: SupportedLocale,
    recognition: Option<String>,
) -> bool {
    #[cfg(any(target_os = "macos", windows))]
    if delivery.code.is_some() {
        let state = app.state::<CodeState>();
        if state.native_available
            && let Some(email_id) = delivery.shown.email_id.clone()
        {
            let Some(recognition_id) = recognition else {
                return show(app, delivery.shown);
            };
            let token = state
                .actions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    delivery.shown.account_id.clone(),
                    email_id.clone(),
                    recognition_id,
                    delivery.sender_address.unwrap_or_default(),
                    delivery.is_priority,
                    std::time::Instant::now(),
                );
            let notice = super::CodeNotification {
                title: delivery.shown.title.clone(),
                body: delivery.shown.body.clone(),
                copy_label: locale.copy_verification_code(),
                token: token.clone(),
                sound: delivery.shown.system_sound,
                kind: super::CodeNotificationKind::Copy,
                expires_in: super::CODE_ACTION_TTL,
                #[cfg(target_os = "macos")]
                locale,
                #[cfg(windows)]
                mail_actions: delivery
                    .shown
                    .actions
                    .iter()
                    .copied()
                    .map(|action| (action, locale.notification_action(action)))
                    .collect(),
            };
            super::insert_open_target_with_token(
                app,
                &token,
                Some(super::OpenRequest {
                    account_id: delivery.shown.account_id.clone(),
                    email_id: Some(email_id.clone()),
                    outbox_id: None,
                }),
                None,
                false,
            );
            #[cfg(target_os = "macos")]
            let shown_ok = {
                let app_valid = app.clone();
                let token_valid = token.clone();
                let still_valid: super::macos::ValidityCheck = Arc::new(move || {
                    app_valid.try_state::<CodeState>().is_some_and(|state| {
                        state
                            .actions
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(&token_valid, std::time::Instant::now())
                            .is_some()
                    })
                });
                let app_reject = app.clone();
                let token_reject = token.clone();
                let on_rejected: super::macos::RejectionCallback = Arc::new(move || {
                    super::remove_open_target(&app_reject, &token_reject);
                    if let Some(state) = app_reject.try_state::<CodeState>() {
                        state
                            .actions
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&token_reject);
                    }
                });
                native::show(app, notice, still_valid, Some(on_rejected)).is_ok()
            };
            #[cfg(windows)]
            let shown_ok = native::show(app, notice).is_ok();
            if shown_ok {
                if let Some(sound) = delivery.shown.own_sound {
                    super::sounds::play(sound);
                }
                return true;
            }
            super::remove_open_target(app, &token);
            state
                .actions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&token);
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (
        delivery.code,
        delivery.sender_address,
        delivery.is_priority,
        locale,
        recognition,
    );
    show(app, delivery.shown)
}

pub(crate) fn settings_changed(app: &AppHandle, snapshot: &SettingsSnapshot) {
    if let Some(state) = app.try_state::<CodeState>() {
        let mut policy = state.policy.lock().unwrap_or_else(|e| e.into_inner());
        apply_policy(
            &mut policy,
            snapshot.revision,
            &snapshot.settings.notifications,
            snapshot.effective_locale,
            snapshot
                .settings
                .mail
                .mark_verification_mail_read_after_copy,
            snapshot.settings.mail.trash_verification_mail_after_copy,
        );
        #[cfg(any(target_os = "macos", windows))]
        let (removed, clear_windows) = {
            let settings = &policy.as_ref().unwrap().settings;
            let clear = !settings.enabled || !settings.show_preview;
            let removed = state
                .actions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain_allowed(settings);
            (removed, clear)
        };
        drop(policy);
        #[cfg(target_os = "macos")]
        {
            let _ = clear_windows;
            super::remove_open_targets(app, &removed);
            super::macos::remove_delivered(&removed);
        }
        #[cfg(windows)]
        {
            let _ = removed;
            if clear_windows {
                super::windows::clear(app);
            }
        }
    }
}

pub(crate) fn retire_codes(app: &AppHandle, account_id: &str) {
    #[cfg(any(target_os = "macos", windows))]
    if let Some(state) = app.try_state::<CodeState>() {
        #[cfg(target_os = "macos")]
        let mut removed = Vec::new();
        state
            .actions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .retain(|entry| {
                let keep = entry.account_id != account_id;
                #[cfg(target_os = "macos")]
                if !keep {
                    removed.push(entry.token.clone());
                }
                keep
            });
        #[cfg(target_os = "macos")]
        super::macos::remove_delivered(&removed);
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (app, account_id);
}

/// Immediately invalidates any pending native verification-code copy tokens
/// for a sender address after that sender is locally blocked.
pub(crate) fn revoke_sender_codes(app: &AppHandle, sender_address: &str) {
    #[cfg(any(target_os = "macos", windows))]
    if let Some(state) = app.try_state::<CodeState>() {
        let target = sender_address.trim();
        let removed = state
            .actions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain_unblocked(target);
        #[cfg(target_os = "macos")]
        {
            super::remove_open_targets(app, &removed);
            super::macos::remove_delivered(&removed);
        }
        #[cfg(windows)]
        let _ = removed;
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (app, sender_address);
}

#[cfg(target_os = "macos")]
use super::macos as native;
#[cfg(windows)]
use super::windows as native;

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone)]
struct CodeEntry {
    token: String,
    account_id: String,
    email_id: String,
    recognition_id: String,
    sender_address: String,
    is_priority: bool,
    expires: std::time::Instant,
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Default)]
struct ActionStore {
    entries: std::collections::VecDeque<CodeEntry>,
}

#[cfg(any(target_os = "macos", windows))]
impl ActionStore {
    fn insert(
        &mut self,
        account_id: String,
        email_id: String,
        recognition_id: String,
        sender_address: String,
        is_priority: bool,
        now: std::time::Instant,
    ) -> String {
        self.entries.retain(|entry| entry.expires > now);
        while self.entries.len() >= 128 {
            self.entries.pop_front();
        }
        let token = uuid::Uuid::new_v4().to_string();
        self.entries.push_back(CodeEntry {
            token: token.clone(),
            account_id,
            email_id,
            recognition_id,
            sender_address,
            is_priority,
            expires: now + super::CODE_ACTION_TTL,
        });
        token
    }
    fn get(&mut self, token: &str, now: std::time::Instant) -> Option<CodeEntry> {
        self.entries.retain(|entry| entry.expires > now);
        self.entries
            .iter()
            .find(|entry| entry.token == token)
            .cloned()
    }
    fn remove(&mut self, token: &str) {
        self.entries.retain(|entry| entry.token != token);
    }
    fn retain_allowed(&mut self, settings: &NotificationSettings) -> Vec<String> {
        let mut removed = Vec::new();
        self.entries.retain(|entry| {
            let keep = copy_allowed(
                settings,
                &entry.account_id,
                &entry.sender_address,
                entry.is_priority,
            );
            if !keep {
                removed.push(entry.token.clone());
            }
            keep
        });
        removed
    }
    fn retain_unblocked(&mut self, sender_address: &str) -> Vec<String> {
        let mut removed = Vec::new();
        self.entries.retain(|entry| {
            let keep = !entry
                .sender_address
                .trim()
                .eq_ignore_ascii_case(sender_address);
            if !keep {
                removed.push(entry.token.clone());
            }
            keep
        });
        removed
    }
}

#[cfg(any(target_os = "macos", windows))]
fn copy_allowed(
    settings: &NotificationSettings,
    account_id: &str,
    sender_address: &str,
    is_priority: bool,
) -> bool {
    settings.enabled
        && settings.show_preview
        && !settings.muted_accounts.iter().any(|id| id == account_id)
        && !settings.is_sender_muted(sender_address)
        && (settings.effective_scope() != mailx_core::NotificationScope::PriorityOnly
            || is_priority)
}

fn scope_allows(settings: &NotificationSettings, message: &mailx_core::NewMailMessage) -> bool {
    match settings.effective_scope() {
        mailx_core::NotificationScope::All => true,
        mailx_core::NotificationScope::MainList => message.in_main_list,
        mailx_core::NotificationScope::PriorityOnly => message.is_priority,
    }
}

#[cfg(any(target_os = "macos", windows))]
fn handle_action(app: &AppHandle, accounts: &AccountNotifications, action: super::CodeAction) {
    if !matches!(action, super::CodeAction::Open(_)) && crate::compose::is_exiting(app) {
        return;
    }
    let (copy, token) = match action {
        super::CodeAction::Copy(token) => (true, token),
        super::CodeAction::Open(token) => (false, token),
        super::CodeAction::Undo(token) => {
            if crate::verification_codes::undo_native(app, &token).is_err()
                && let Some((_, locale)) = app
                    .try_state::<DesktopState>()
                    .and_then(|state| state.notification_settings())
            {
                super::present(
                    app,
                    locale.code_undo_failed(),
                    locale.code_undo_failed_hint(),
                    None,
                    None,
                );
            }
            return;
        }
        super::CodeAction::Mail { token, action } => {
            handle_mail_action(app, accounts, &token, action);
            return;
        }
        super::CodeAction::ReminderSnooze(token) => {
            handle_reminder_action(app, accounts, &token, true);
            return;
        }
        super::CodeAction::ReminderDismiss(token) => {
            handle_reminder_action(app, accounts, &token, false);
            return;
        }
    };
    let Some(state) = app.try_state::<CodeState>() else {
        return;
    };
    let entry = state
        .actions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&token, std::time::Instant::now());
    if !copy {
        if crate::compose::handle_reopen_during_quit(app, &[])
            == crate::compose::ReopenOutcome::RelaunchArmed
        {
            return;
        }
        if let Some(entry) = entry {
            super::open_email(app, &entry.account_id, &entry.email_id);
        } else {
            // An ordinary notification, or a code whose action expired.
            super::open_from_token(app, &token);
        }
        return;
    }
    let Some(desktop) = app.try_state::<DesktopState>() else {
        return;
    };
    let Some(snapshot) = desktop.notification_snapshot() else {
        return;
    };
    let Some(entry) = entry else {
        let mut policy = state.policy.lock().unwrap_or_else(|e| e.into_inner());
        apply_policy(
            &mut policy,
            snapshot.revision,
            &snapshot.settings.notifications,
            snapshot.effective_locale,
            snapshot
                .settings
                .mail
                .mark_verification_mail_read_after_copy,
            snapshot.settings.mail.trash_verification_mail_after_copy,
        );
        let policy = policy.as_ref().unwrap();
        if policy.settings.enabled && policy.settings.show_preview {
            copy_unavailable(app, policy.locale, None);
        }
        return;
    };
    let mut copied_for_finish = None;
    accounts.deliver(
        &entry.account_id,
        || {
            Some(desktop.core().ok().is_some_and(|core| {
                core.notification_code_is_current(&entry.account_id, &entry.email_id)
                    .unwrap_or(false)
            }))
        },
        |current| {
            if !current {
                copy_unavailable(app, snapshot.effective_locale, Some(&entry));
                return;
            }
            let copied = desktop.core().and_then(|core| {
                crate::verification_codes::copy(
                    app,
                    &core,
                    &entry.email_id,
                    &entry.recognition_id,
                    Some(&token),
                )
                .map(|outcome| (core, outcome))
            });
            match copied {
                Ok(pair) => {
                    copied_for_finish = Some(pair);
                }
                Err(_) => {
                    if desktop
                        .notification_settings()
                        .is_some_and(|(settings, _)| {
                            copy_allowed(
                                &settings,
                                &entry.account_id,
                                &entry.sender_address,
                                entry.is_priority,
                            )
                        })
                    {
                        copy_unavailable(app, snapshot.effective_locale, Some(&entry));
                    }
                }
            }
        },
    );
    // Run post-copy cleanup and Undo notification offer after releasing the
    // account-retirement mutex so Undo confirmation never blocks retirement.
    if let Some((core, outcome)) = copied_for_finish {
        crate::verification_codes::finish_copy(
            app,
            &core,
            outcome,
            true,
            snapshot.effective_locale,
        );
    }
}

#[cfg(any(target_os = "macos", windows))]
fn handle_reminder_action(
    app: &AppHandle,
    accounts: &AccountNotifications,
    token: &str,
    snooze_one_hour: bool,
) {
    let Some(desktop) = app.try_state::<DesktopState>() else {
        return;
    };
    let Some(entry) = super::lookup_open_target(app, token) else {
        return;
    };
    let Some(reminder_id) = entry.reminder_id else {
        return;
    };
    let Some(account_id) = entry.target.map(|t| t.account_id) else {
        return;
    };
    accounts.deliver(
        &account_id,
        || Some(reminder_id.clone()),
        |reminder_id| {
            let result = desktop.core().and_then(|core| {
                if snooze_one_hour {
                    let next = (chrono::Utc::now() + chrono::Duration::hours(1))
                        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                    core.snooze_reminder(&reminder_id, &next)
                } else {
                    core.dismiss_reminders(std::slice::from_ref(&reminder_id), &[])
                }
            });
            if result.is_ok() {
                super::remove_open_target(app, token);
                #[cfg(target_os = "macos")]
                super::macos::remove_delivered(&[token.to_owned()]);
                crate::badge::refresh(app);
                let still_due = desktop
                    .core()
                    .and_then(|core| core.list_reminders(None))
                    .map(|snap| !snap.due.is_empty())
                    .unwrap_or(false);
                if !still_due {
                    crate::tray::stop_flashing(app);
                }
            }
        },
    );
}

#[cfg(any(target_os = "macos", windows))]
fn handle_mail_action(
    app: &AppHandle,
    accounts: &AccountNotifications,
    token: &str,
    action: mailx_core::NotificationAction,
) {
    let Some(desktop) = app.try_state::<DesktopState>() else {
        return;
    };
    let Some((settings, locale)) = desktop.notification_settings() else {
        return;
    };

    let target = if let Some(entry) = super::lookup_open_target(app, token) {
        if entry.is_test {
            // Test notifications preview the configured buttons without mutating any mail.
            return;
        }
        entry
            .target
            .filter(|target| target.outbox_id.is_none())
            .and_then(|target| {
                target
                    .email_id
                    .map(|email_id| (target.account_id, email_id))
            })
    } else {
        app.try_state::<CodeState>()
            .and_then(|state| {
                state
                    .actions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(token, std::time::Instant::now())
            })
            .map(|entry| (entry.account_id, entry.email_id))
    };

    let Some((account_id, email_id)) = target else {
        if settings.enabled {
            super::present(
                app,
                locale.notification_action_unavailable(),
                locale.notification_action_unavailable_hint(),
                None,
                None,
            );
        }
        return;
    };

    accounts.deliver(
        &account_id,
        || Some((account_id.clone(), email_id.clone())),
        |(account_id, email_id)| {
            let result =
                desktop.core().and_then(|core| match action {
                    mailx_core::NotificationAction::Star => core
                        .set_emails_flag(
                            std::slice::from_ref(&email_id),
                            mailx_core::MessageFlag::Starred,
                            true,
                        )
                        .and_then(|outcome| {
                            if outcome.results.iter().any(|item| {
                                item.outcome == mailx_core::FlagBatchItemOutcome::Failed
                            }) {
                                Err(mailx_core::AppError::new(mailx_core::ErrorCode::NotFound))
                            } else {
                                Ok(())
                            }
                        }),
                    mailx_core::NotificationAction::Read => core
                        .set_emails_flag(
                            std::slice::from_ref(&email_id),
                            mailx_core::MessageFlag::Read,
                            true,
                        )
                        .and_then(|outcome| {
                            if outcome.results.iter().any(|item| {
                                item.outcome == mailx_core::FlagBatchItemOutcome::Failed
                            }) {
                                Err(mailx_core::AppError::new(mailx_core::ErrorCode::NotFound))
                            } else {
                                Ok(())
                            }
                        }),
                    mailx_core::NotificationAction::Archive => core
                        .change_email_archive(
                            std::slice::from_ref(&email_id),
                            true,
                            mailx_core::MailChangeSource::User,
                        )
                        .map(|_| ()),
                    mailx_core::NotificationAction::Delete => core
                        .delete_emails(std::slice::from_ref(&email_id), false)
                        .map(|_| ()),
                });
            match result {
                Ok(()) => {
                    crate::tray::acknowledge_mail(app, &email_id);
                    if action == mailx_core::NotificationAction::Delete {
                        super::remove_open_target(app, token);
                        #[cfg(target_os = "macos")]
                        super::macos::remove_delivered(&[token.to_owned()]);
                        if let Some(state) = app.try_state::<CodeState>() {
                            state
                                .actions
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .remove(token);
                        }
                        crate::badge::refresh(app);
                        let change = mailx_core::MailStateChanged {
                            account_ids: vec![account_id],
                            email_ids: vec![email_id],
                            source: mailx_core::MailChangeSource::User,
                            kind: mailx_core::MailStateChangeKind::Flags,
                            changed_count: 1,
                            undo_token: None,
                        };
                        let _ = tauri::Emitter::emit_to(
                            app,
                            tauri::EventTarget::webview_window(crate::window_chrome::MAIN_WINDOW),
                            mailx_core::CoreEvent::MailStateChanged(change.clone()).wire_name(),
                            &change,
                        );
                    }
                }
                Err(_) => {
                    if settings.enabled {
                        super::present(
                            app,
                            locale.notification_action_failed(),
                            locale.notification_action_failed_hint(),
                            None,
                            Some(super::OpenRequest {
                                account_id,
                                email_id: Some(email_id),
                                outbox_id: None,
                            }),
                        );
                    }
                }
            }
        },
    );
}

#[cfg(any(target_os = "macos", windows))]
fn copy_unavailable(app: &AppHandle, locale: SupportedLocale, entry: Option<&CodeEntry>) {
    super::present(
        app,
        locale.copy_code_unavailable(),
        locale.copy_code_open_mail(),
        None,
        entry.map(|entry| super::OpenRequest {
            account_id: entry.account_id.clone(),
            email_id: Some(entry.email_id.clone()),
            outbox_id: None,
        }),
    );
}

/// Background cleanup gets its own one-button undo notice. The notification
/// carries only an opaque undo token and expires with the existing delete queue.
pub(crate) fn show_code_undo(
    app: &AppHandle,
    token: String,
    expires_in: Duration,
    locale: SupportedLocale,
) -> Result<(), ()> {
    #[cfg(any(target_os = "macos", windows))]
    {
        if expires_in.is_zero() || !app.state::<CodeState>().native_available {
            return Err(());
        }
        let notice = super::CodeNotification {
            title: locale.code_copied_and_trashed(),
            body: locale.code_undo_hint(),
            copy_label: locale.code_undo(),
            token,
            sound: None,
            kind: super::CodeNotificationKind::Undo,
            expires_in,
            #[cfg(target_os = "macos")]
            locale,
            #[cfg(windows)]
            mail_actions: Vec::new(),
        };
        #[cfg(target_os = "macos")]
        {
            native::show(app, notice, Arc::new(|| true), None)
        }
        #[cfg(windows)]
        {
            native::show(app, notice)
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (app, token, expires_in, locale);
        Err(())
    }
}

pub(crate) fn show_code_undo_unavailable(app: &AppHandle, locale: SupportedLocale) {
    super::present(
        app,
        locale.code_undo_unavailable(),
        locale.code_undo_unavailable_hint(),
        None,
        None,
    );
}

pub(crate) fn show_code_cleanup_failed(app: &AppHandle, locale: SupportedLocale) {
    super::present(
        app,
        locale.code_copied_mail_kept(),
        locale.code_cleanup_failed_hint(),
        None,
        None,
    );
}

#[cfg(test)]
mod tests;
