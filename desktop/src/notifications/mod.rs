//! New-mail notifications on the desktop: the system notification center plus,
//! for MailX's own sounds, a sound played here.
//!
//! What may be announced at all (switch, muted accounts, previews) is decided
//! by the core for every host (`NewMail::for_delivery`); this module only adds
//! the desktop's own rules: stay quiet while the window is in front unless the
//! user asked otherwise, and which sound goes with it.
mod codes;
#[cfg(target_os = "macos")]
mod macos;
mod sounds;
#[cfg(windows)]
mod windows;

pub(crate) use codes::write_verification_code;
pub(crate) use codes::{new_mail, retire_codes, revoke_sender_codes, settings_changed};
pub(crate) use codes::{show_code_cleanup_failed, show_code_undo, show_code_undo_unavailable};
#[cfg(windows)]
pub(crate) use windows::{handle_launch, is_action_launch, is_open_launch, update_app_icon};

#[cfg(any(target_os = "macos", windows))]
const CODE_ACTION_TTL: std::time::Duration = std::time::Duration::from_secs(5 * 60);

#[cfg(any(target_os = "macos", windows))]
struct CodeNotification {
    title: String,
    body: String,
    copy_label: String,
    token: String,
    sound: Option<&'static str>,
    kind: CodeNotificationKind,
    expires_in: std::time::Duration,
    #[cfg(target_os = "macos")]
    locale: SupportedLocale,
    #[cfg(windows)]
    mail_actions: Vec<(mailx_core::NotificationAction, String)>,
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone, Copy)]
enum CodeNotificationKind {
    Copy,
    Undo,
}

#[cfg(any(target_os = "macos", windows))]
enum CodeAction {
    Copy(String),
    Open(String),
    Undo(String),
    Mail {
        token: String,
        action: mailx_core::NotificationAction,
    },
    ReminderSnooze(String),
    ReminderDismiss(String),
}

#[cfg(any(target_os = "macos", windows))]
type CodeActionHandler = Arc<dyn Fn(CodeAction) + Send + Sync>;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use mailx_core::diagnostics::{DiagnosticEvent, NewMailNoticeOutcome, account_alias};
use mailx_core::{
    NewMail, NotificationAction, NotificationSettings, NotificationSound, OutboxChanged,
    OutboxState, ReminderKind, RemindersDue, SnoozeDue, SupportedLocale,
};
use serde::Serialize;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_notification::NotificationExt;

use crate::window_chrome::{self, MAIN_WINDOW};

/// Pushed to the main window when the user clicks a notification.
pub(crate) const OPEN_EVENT: &str = "mailx://notification-open";
/// Keys of the payload a notification carries back when it is clicked.
const ACCOUNT_KEY: &str = "mailxAccountId";
const EMAIL_KEY: &str = "mailxEmailId";
const OUTBOX_KEY: &str = "mailxOutboxId";

/// The sound name each notification center plays as its default.
#[cfg(target_os = "macos")]
const SYSTEM_SOUND: &str = "NSUserNotificationDefaultSoundName";
#[cfg(windows)]
const SYSTEM_SOUND: &str = "Default";
#[cfg(not(any(target_os = "macos", windows)))]
const SYSTEM_SOUND: &str = "message-new-email";

/// A delayed core event or notification lookup may outlive account removal.
/// The final delivery shares this lock with retirement, so it cannot display
/// a new notification after the account-removed event reaches the host.
#[derive(Default)]
pub(crate) struct AccountNotifications {
    removed: Mutex<HashSet<String>>,
}

impl AccountNotifications {
    pub(crate) fn retire(&self, account_id: &str) {
        self.removed
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(account_id.to_owned());
    }

    fn deliver<T>(
        &self,
        account_id: &str,
        prepare: impl FnOnce() -> Option<T>,
        show: impl FnOnce(T),
    ) -> bool {
        if !self
            .removed
            .lock()
            .is_ok_and(|removed| !removed.contains(account_id))
        {
            return false;
        }
        // Settings and window lookups can block. Do not hold the retirement
        // lock while waiting for them; check again before the native side effect.
        let Some(prepared) = prepare() else {
            return false;
        };
        let Ok(removed) = self.removed.lock() else {
            return false;
        };
        if removed.contains(account_id) {
            return false;
        }
        show(prepared);
        drop(removed);
        true
    }
}

/// Everything needed to show one notification, decided without side effects.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Shown {
    pub title: String,
    pub body: String,
    /// Sound the notification center plays; `None` shows it silently.
    pub system_sound: Option<&'static str>,
    /// Sound MailX plays itself (the notification is then silent).
    pub own_sound: Option<NotificationSound>,
    pub account_id: String,
    /// Set when the notification is about exactly one message.
    pub email_id: Option<String>,
    /// Set when the notification reports a send result.
    pub outbox_id: Option<String>,
    /// Quick-action buttons for single new-mail notifications when previews are on.
    pub actions: Vec<NotificationAction>,
    /// Whether `title` or `body` carries sender/subject preview content.
    pub has_preview: bool,
    pub locale: SupportedLocale,
}

/// (system sound, own sound) for the chosen sound setting.
fn sounds_for(sound: NotificationSound) -> (Option<&'static str>, Option<NotificationSound>) {
    match sound {
        NotificationSound::System => (Some(SYSTEM_SOUND), None),
        NotificationSound::None => (None, None),
        own => (None, Some(own)),
    }
}

/// Why [`plan_localized`] keeps `mail` quiet, for the diagnostic log; `None`
/// when it is announced.
fn withheld(
    mail: &NewMail,
    settings: &NotificationSettings,
    window_in_front: bool,
) -> Option<NewMailNoticeOutcome> {
    if !settings.enabled {
        Some(NewMailNoticeOutcome::Off)
    } else if settings.muted_accounts.contains(&mail.account_id) {
        Some(NewMailNoticeOutcome::AccountMuted)
    } else if mail.for_delivery(settings).is_none() {
        Some(NewMailNoticeOutcome::Filtered)
    } else if window_in_front && !settings.when_focused {
        Some(NewMailNoticeOutcome::WindowInFront)
    } else {
        None
    }
}

fn log_notice(app: &AppHandle, mail: &NewMail, outcome: NewMailNoticeOutcome) {
    crate::diagnostics::record(
        app,
        DiagnosticEvent::NewMailNotice {
            account: account_alias(&mail.account_id),
            messages: mail.count,
            outcome,
        },
    );
}

/// Whether and how to announce `mail`, given the settings and whether the main
/// window is in front.
pub(crate) fn plan_localized(
    mail: &NewMail,
    settings: &NotificationSettings,
    window_in_front: bool,
    locale: SupportedLocale,
) -> Option<Shown> {
    let mail = mail.for_delivery(settings)?;
    if window_in_front && !settings.when_focused {
        return None;
    }
    let (title, body) = mail.summary_localized(locale);
    let (system_sound, own_sound) = sounds_for(settings.sound);
    let email_id = match mail.messages.as_slice() {
        [message] if mail.count == 1 => Some(message.email_id.clone()),
        _ => None,
    };
    let actions = if email_id.is_some() && settings.show_preview {
        settings.normalized_actions()
    } else {
        Vec::new()
    };
    Some(Shown {
        title,
        body,
        system_sound,
        own_sound,
        email_id,
        account_id: mail.account_id,
        outbox_id: None,
        actions,
        has_preview: settings.show_preview,
        locale,
    })
}

/// Whether a queue state is a final answer worth announcing.
pub(crate) fn announces_send_result(state: OutboxState) -> bool {
    matches!(
        state,
        OutboxState::Accepted | OutboxState::Failed | OutboxState::Unknown
    )
}

/// Whether and how to announce a send result. The subject is only included
/// when previews are on, like new mail; `enabled` and the in-front rule apply
/// the same way. Accepted results are silent; failures and unknown outcomes
/// use the chosen sound.
pub(crate) fn plan_send_result_localized(
    change: &OutboxChanged,
    subject: Option<&str>,
    settings: &NotificationSettings,
    window_in_front: bool,
    locale: SupportedLocale,
) -> Option<Shown> {
    let title = locale.send_result(change.state)?;
    if !settings.enabled || (window_in_front && !settings.when_focused) {
        return None;
    }
    let body = if settings.show_preview {
        match subject.map(str::trim) {
            Some(subject) if !subject.is_empty() => subject.to_owned(),
            Some(_) => locale.no_subject(),
            // The subject could not be read: say nothing rather than guess.
            None => String::new(),
        }
    } else {
        String::new()
    };
    let (system_sound, own_sound) = if change.state == OutboxState::Accepted {
        (None, None)
    } else {
        sounds_for(settings.sound)
    };
    let has_preview = settings.show_preview && !body.is_empty();
    Some(Shown {
        title,
        body,
        system_sound,
        own_sound,
        account_id: change.account_id.clone(),
        email_id: None,
        outbox_id: Some(change.outbox_id.clone()),
        actions: Vec::new(),
        has_preview,
        locale,
    })
}

/// Whether and how to announce snoozed mail that just became due.
pub(crate) fn plan_snooze_due_localized(
    due: &SnoozeDue,
    settings: &NotificationSettings,
    window_in_front: bool,
    locale: SupportedLocale,
) -> Option<Shown> {
    let delivered = due.for_delivery(settings)?;
    if window_in_front && !settings.when_focused {
        return None;
    }
    let (title, body) = delivered.summary_localized(settings.show_preview, locale);
    let (system_sound, own_sound) = sounds_for(settings.sound);
    let (account_id, email_id) = match delivered.items.as_slice() {
        [item] if delivered.count == 1 && settings.show_preview && !item.email_id.is_empty() => {
            (item.account_id.clone(), Some(item.email_id.clone()))
        }
        [first, ..] => (first.account_id.clone(), None),
        [] => return None,
    };
    Some(Shown {
        title,
        body,
        system_sound,
        own_sound,
        account_id,
        email_id,
        outbox_id: None,
        actions: Vec::new(),
        has_preview: settings.show_preview,
        locale,
    })
}

/// Planned OS notification for one or more due user reminders.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ShownReminder {
    pub title: String,
    pub body: String,
    pub system_sound: Option<&'static str>,
    pub own_sound: Option<NotificationSound>,
    pub account_id: String,
    pub email_id: Option<String>,
    /// Present for single-item notifications with preview enabled, enabling native quick actions.
    pub reminder_id: Option<String>,
    pub reminder_kind: Option<ReminderKind>,
    pub has_preview: bool,
    pub locale: SupportedLocale,
}

/// Whether and how to announce due user reminders (snoozes, watch-for-reply, etc.).
///
/// Unlike passive `NewMail`, reminders bypass foreground suppression, `priorityOnly`,
/// and muted-sender rules; they are controlled by `settings.reminders_enabled` and
/// honor `settings.show_preview` for privacy.
pub(crate) fn plan_reminders_due_localized(
    due: &RemindersDue,
    settings: &NotificationSettings,
    locale: SupportedLocale,
) -> Option<ShownReminder> {
    let delivered = due.for_delivery(settings)?;
    let (title, body) = delivered.summary_localized(settings.show_preview, locale);
    let (system_sound, own_sound) = sounds_for(settings.sound);
    let (account_id, email_id, reminder_id, reminder_kind) = match delivered.items.as_slice() {
        [item] if delivered.count == 1 && settings.show_preview && !item.email_id.is_empty() => (
            item.account_id.clone(),
            Some(item.email_id.clone()),
            Some(item.id.clone()),
            Some(item.kind),
        ),
        [first, ..] => (first.account_id.clone(), None, None, None),
        [] => return None,
    };
    Some(ShownReminder {
        title,
        body,
        system_sound,
        own_sound,
        account_id,
        email_id,
        reminder_id,
        reminder_kind,
        has_preview: settings.show_preview,
        locale,
    })
}

pub(crate) fn reminders_due(
    app: &AppHandle,
    due: RemindersDue,
    accounts: Arc<AccountNotifications>,
) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(state) = app.try_state::<crate::state::DesktopState>() else {
            return;
        };
        let Some((settings, locale)) = state.notification_settings() else {
            return;
        };
        let Some(shown) = plan_reminders_due_localized(&due, &settings, locale) else {
            return;
        };
        let account_id = shown.account_id.clone();
        accounts.deliver(
            &account_id,
            || Some(shown),
            |shown| show_reminder(&app, shown),
        );
    });
}

fn show_reminder(app: &AppHandle, shown: ShownReminder) {
    let target = OpenRequest {
        account_id: shown.account_id,
        email_id: shown.email_id,
        outbox_id: None,
    };
    #[cfg(target_os = "macos")]
    if let (Some(reminder_id), Some(kind)) = (shown.reminder_id.as_deref(), shown.reminder_kind) {
        let token = open_reminder_token(app, Some(target.clone()), reminder_id);
        let app_valid = app.clone();
        let token_valid = token.clone();
        let still_valid: macos::ValidityCheck = Arc::new(move || {
            lookup_open_target(&app_valid, &token_valid).is_some()
                && app_valid
                    .try_state::<crate::state::DesktopState>()
                    .and_then(|state| state.notification_settings())
                    .is_some_and(|(settings, _)| {
                        settings.reminders_enabled && settings.show_preview
                    })
        });
        let app_reject = app.clone();
        let token_reject = token.clone();
        let on_rejected: macos::RejectionCallback = Arc::new(move || {
            remove_open_target(&app_reject, &token_reject);
        });
        match macos::try_show_reminder(
            app,
            shown.title.clone(),
            shown.body.clone(),
            shown.system_sound,
            token.clone(),
            kind,
            shown.locale,
            still_valid,
            Some(on_rejected),
        ) {
            Some(true) => {
                if let Some(sound) = shown.own_sound {
                    sounds::play(sound);
                }
                return;
            }
            Some(false) => {
                remove_open_target(app, &token);
                return;
            }
            None => {
                remove_open_target(app, &token);
            }
        }
    }
    #[cfg(windows)]
    if let (Some(reminder_id), Some(kind)) = (shown.reminder_id.as_deref(), shown.reminder_kind) {
        let token = open_reminder_token(app, Some(target.clone()), reminder_id);
        let dismiss_label = match kind {
            ReminderKind::Snooze => shown.locale.action_dismiss_reminder(),
            ReminderKind::WatchReply => shown.locale.action_end_watch(),
        };
        let buttons = [
            ("reminder_snooze", shown.locale.action_snooze_1h()),
            ("reminder_dismiss", dismiss_label),
        ];
        if windows::show_reminder(
            app,
            &shown.title,
            &shown.body,
            shown.system_sound.is_some(),
            &token,
            &buttons,
        )
        .is_ok()
        {
            if let Some(sound) = shown.own_sound {
                sounds::play(sound);
            }
            return;
        }
        remove_open_target(app, &token);
    }
    if present_with_actions(
        app,
        shown.title,
        shown.body,
        shown.system_sound,
        Some(target),
        &[],
        shown.locale,
        DeliveryKind::Reminder {
            has_preview: shown.has_preview,
        },
    ) && let Some(sound) = shown.own_sound
    {
        sounds::play(sound);
    }
}

pub(crate) fn snooze_due(app: &AppHandle, due: SnoozeDue, accounts: Arc<AccountNotifications>) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(state) = app.try_state::<crate::state::DesktopState>() else {
            return;
        };
        let Some((settings, locale)) = state.notification_settings() else {
            return;
        };
        let Some(shown) = plan_snooze_due_localized(&due, &settings, window_in_front(&app), locale)
        else {
            return;
        };
        let account_id = shown.account_id.clone();
        accounts.deliver(
            &account_id,
            || Some(shown),
            |shown| {
                show(&app, shown);
            },
        );
    });
}

pub(crate) fn setup(app: &AppHandle, accounts: Arc<AccountNotifications>) {
    #[cfg(any(target_os = "macos", windows))]
    app.manage(OpenTargets::default());
    codes::setup(app, accounts);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeliveryKind {
    Mail { has_preview: bool },
    Reminder { has_preview: bool },
    Test { has_preview: bool },
    Feedback,
}

#[cfg(any(target_os = "macos", test))]
fn delivery_allowed_by_settings(
    kind: DeliveryKind,
    account_id: Option<&str>,
    settings: &NotificationSettings,
) -> bool {
    match kind {
        DeliveryKind::Mail { has_preview } => {
            settings.enabled
                && (!has_preview || settings.show_preview)
                && account_id.is_none_or(|id| !settings.muted_accounts.iter().any(|m| m == id))
        }
        DeliveryKind::Reminder { has_preview } => {
            settings.reminders_enabled && (!has_preview || settings.show_preview)
        }
        DeliveryKind::Test { has_preview } => {
            settings.enabled && (!has_preview || settings.show_preview)
        }
        DeliveryKind::Feedback => true,
    }
}

/// `false` when the system did not take the notification.
pub(crate) fn show(app: &AppHandle, shown: Shown) -> bool {
    let target = OpenRequest {
        account_id: shown.account_id,
        email_id: shown.email_id,
        outbox_id: shown.outbox_id,
    };
    let submitted = present_with_actions(
        app,
        shown.title,
        shown.body,
        shown.system_sound,
        Some(target),
        &shown.actions,
        shown.locale,
        DeliveryKind::Mail {
            has_preview: shown.has_preview,
        },
    );
    if submitted && let Some(sound) = shown.own_sound {
        sounds::play(sound);
    }
    submitted
}

/// Shows a notification without buttons; a click on it brings MailX forward
/// and, with a `target`, opens it. `false` when it could not be shown.
///
/// macOS and Windows use their own native paths, since the plugin does not
/// report those clicks there (see `macos::show_plain`, `windows::show_plain`).
/// The plugin remains the fallback and the path on Linux.
fn present(
    app: &AppHandle,
    title: String,
    body: String,
    system_sound: Option<&'static str>,
    target: Option<OpenRequest>,
) -> bool {
    present_with_actions(
        app,
        title,
        body,
        system_sound,
        target,
        &[],
        SupportedLocale::ZhCn,
        DeliveryKind::Feedback,
    )
}

#[allow(clippy::too_many_arguments)]
fn present_with_actions(
    app: &AppHandle,
    title: String,
    body: String,
    system_sound: Option<&'static str>,
    target: Option<OpenRequest>,
    actions: &[NotificationAction],
    locale: SupportedLocale,
    kind: DeliveryKind,
) -> bool {
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (actions, locale, kind);
    #[cfg(any(target_os = "macos", windows))]
    let is_test = matches!(kind, DeliveryKind::Test { .. });
    #[cfg(target_os = "macos")]
    {
        let token = if is_test {
            open_test_token(app)
        } else {
            open_token(app, target.clone())
        };
        let app_valid = app.clone();
        let token_valid = token.clone();
        let account_id = target.as_ref().map(|item| item.account_id.clone());
        let still_valid: macos::ValidityCheck = Arc::new(move || {
            let settings_ok = match kind {
                DeliveryKind::Feedback => true,
                _ => app_valid
                    .try_state::<crate::state::DesktopState>()
                    .and_then(|state| state.notification_settings())
                    .is_some_and(|(settings, _)| {
                        delivery_allowed_by_settings(kind, account_id.as_deref(), &settings)
                    }),
            };
            if is_test {
                settings_ok
            } else {
                settings_ok && lookup_open_target(&app_valid, &token_valid).is_some()
            }
        });
        let app_reject = app.clone();
        let token_reject = token.clone();
        let on_rejected: macos::RejectionCallback = Arc::new(move || {
            remove_open_target(&app_reject, &token_reject);
        });
        match macos::try_show_mail(
            app,
            title.clone(),
            body.clone(),
            system_sound,
            token.clone(),
            actions,
            locale,
            still_valid,
            Some(on_rejected),
        ) {
            Some(true) => return true,
            Some(false) => {
                remove_open_target(app, &token);
                return false;
            }
            None => {
                remove_open_target(app, &token);
            }
        }
        let handle = app.clone();
        let opened = target.clone();
        if macos::show_plain(
            app,
            title.clone(),
            body.clone(),
            system_sound,
            Box::new(move || open(&handle, opened)),
        )
        .is_ok()
        {
            return true;
        }
    }
    #[cfg(windows)]
    {
        let token = if is_test {
            open_test_token(app)
        } else {
            open_token(app, target.clone())
        };
        let buttons = actions
            .iter()
            .copied()
            .map(|action| (action, locale.notification_action(action)))
            .collect::<Vec<_>>();
        if windows::show_plain(app, &title, &body, system_sound.is_some(), &token, &buttons).is_ok()
        {
            return true;
        }
    }
    let mut builder = app.notification().builder().title(title);
    if !body.is_empty() {
        builder = builder.body(body);
    }
    if let Some(target) = target {
        builder = builder.extra(ACCOUNT_KEY, target.account_id);
        if let Some(email_id) = target.email_id {
            builder = builder.extra(EMAIL_KEY, email_id);
        }
        if let Some(outbox_id) = target.outbox_id {
            builder = builder.extra(OUTBOX_KEY, outbox_id);
        }
    }
    if let Some(sound) = system_sound {
        builder = builder.sound(sound);
    }
    builder.show().is_ok()
}

/// What the ordinary native notifications of this launch open, by the opaque
/// token their activation carries. Bounded; an evicted or unknown token still
/// brings the window forward.
#[cfg(any(target_os = "macos", windows))]
#[derive(Clone, Debug)]
struct OpenTargetEntry {
    token: String,
    target: Option<OpenRequest>,
    reminder_id: Option<String>,
    is_test: bool,
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Default)]
struct OpenTargets(Mutex<std::collections::VecDeque<OpenTargetEntry>>);

#[cfg(any(target_os = "macos", windows))]
const MAX_OPEN_TARGETS: usize = 256;

#[cfg(any(target_os = "macos", windows))]
fn insert_open_target(app: &AppHandle, target: Option<OpenRequest>, is_test: bool) -> String {
    let token = uuid::Uuid::new_v4().to_string();
    insert_open_target_with_token(app, &token, target, None, is_test);
    token
}

#[cfg(any(target_os = "macos", windows))]
fn open_reminder_token(app: &AppHandle, target: Option<OpenRequest>, reminder_id: &str) -> String {
    let token = uuid::Uuid::new_v4().to_string();
    insert_open_target_with_token(app, &token, target, Some(reminder_id.to_owned()), false);
    token
}

#[cfg(any(target_os = "macos", windows))]
fn insert_open_target_with_token(
    app: &AppHandle,
    token: &str,
    target: Option<OpenRequest>,
    reminder_id: Option<String>,
    is_test: bool,
) {
    if let Some(targets) = app.try_state::<OpenTargets>() {
        let mut targets = targets.0.lock().unwrap_or_else(|error| error.into_inner());
        targets.retain(|entry| entry.token != token);
        while targets.len() >= MAX_OPEN_TARGETS {
            targets.pop_front();
        }
        targets.push_back(OpenTargetEntry {
            token: token.to_owned(),
            target,
            reminder_id,
            is_test,
        });
    }
}

#[cfg(any(target_os = "macos", windows))]
fn open_token(app: &AppHandle, target: Option<OpenRequest>) -> String {
    insert_open_target(app, target, false)
}

#[cfg(any(target_os = "macos", windows))]
fn open_test_token(app: &AppHandle) -> String {
    insert_open_target(app, None, true)
}

#[cfg(any(target_os = "macos", windows))]
fn lookup_open_target(app: &AppHandle, token: &str) -> Option<OpenTargetEntry> {
    app.try_state::<OpenTargets>().and_then(|targets| {
        targets
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .find(|entry| entry.token == token)
            .cloned()
    })
}

#[cfg(any(target_os = "macos", windows))]
fn remove_open_target(app: &AppHandle, token: &str) {
    if let Some(targets) = app.try_state::<OpenTargets>() {
        targets
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|entry| entry.token != token);
    }
}

#[cfg(target_os = "macos")]
fn remove_open_targets(app: &AppHandle, tokens: &[String]) {
    if tokens.is_empty() {
        return;
    }
    if let Some(targets) = app.try_state::<OpenTargets>() {
        targets
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|entry| !tokens.iter().any(|token| token == &entry.token));
    }
}

/// A click on an ordinary notification body that came back with `token`.
#[cfg(any(target_os = "macos", windows))]
fn open_from_token(app: &AppHandle, token: &str) {
    let target = lookup_open_target(app, token).and_then(|entry| entry.target);
    open(app, target);
}

/// Forgets what notifications of a removed account would open.
pub(crate) fn retire_open_targets(app: &AppHandle, account_id: &str) {
    #[cfg(any(target_os = "macos", windows))]
    {
        #[cfg(target_os = "macos")]
        let mut retired = Vec::new();
        if let Some(targets) = app.try_state::<OpenTargets>() {
            targets
                .0
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .retain(|entry| {
                    let keep = entry
                        .target
                        .as_ref()
                        .is_none_or(|target| target.account_id != account_id);
                    #[cfg(target_os = "macos")]
                    if !keep {
                        retired.push(entry.token.clone());
                    }
                    keep
                });
        }
        #[cfg(target_os = "macos")]
        macos::remove_delivered(&retired);
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (app, account_id);
}

/// Brings the window forward and, with a target, tells the page what to show.
fn open(app: &AppHandle, target: Option<OpenRequest>) {
    if crate::compose::handle_reopen_during_quit(app, &[])
        == crate::compose::ReopenOutcome::RelaunchArmed
    {
        return;
    }
    window_chrome::focus_main_window(app);
    if let Some(target) = target {
        crate::lifecycle::dispatch_open_request(app, target);
    }
}

pub(crate) fn window_in_front<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.get_webview_window(MAIN_WINDOW).is_some_and(|window| {
        window.is_focused().unwrap_or(false)
            && window.is_visible().unwrap_or(false)
            && !window.is_minimized().unwrap_or(false)
    })
}

/// Handles a send result from the core, off the core's worker for the same
/// reason as `new_mail`. `lookup` returns the notification settings and the
/// item's subject (read only to be shown when previews are on).
pub(crate) fn send_result(
    app: &AppHandle,
    change: OutboxChanged,
    accounts: Arc<AccountNotifications>,
    lookup: impl FnOnce() -> Option<(NotificationSettings, Option<String>, SupportedLocale)>
    + Send
    + 'static,
) {
    if !announces_send_result(change.state) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        accounts.deliver(
            &change.account_id,
            || {
                let (settings, subject, locale) = lookup()?;
                plan_send_result_localized(
                    &change,
                    subject.as_deref(),
                    &settings,
                    window_in_front(&app),
                    locale,
                )
            },
            |shown| {
                show(&app, shown);
            },
        );
    });
}

fn test_actions(settings: &NotificationSettings) -> Vec<NotificationAction> {
    if settings.show_preview {
        settings.normalized_actions()
    } else {
        Vec::new()
    }
}

/// A sample notification under the current settings, ignoring whether the
/// window is in front: the user is looking at the settings when asking.
pub(crate) fn test(app: &AppHandle, settings: &NotificationSettings, locale: SupportedLocale) {
    #[cfg(target_os = "macos")]
    macos::refresh_auth_status_blocking(std::time::Duration::from_millis(500));
    let (system_sound, own_sound) = sounds_for(settings.sound);
    let (title, body) = if settings.show_preview {
        ("MailX".to_owned(), locale.test_notification())
    } else {
        ("MailX".to_owned(), locale.new_mail(1))
    };
    let actions = test_actions(settings);
    if present_with_actions(
        app,
        title,
        body,
        system_sound,
        None,
        &actions,
        locale,
        DeliveryKind::Test {
            has_preview: settings.show_preview,
        },
    ) && let Some(sound) = own_sound
    {
        sounds::play(sound);
    }
}

/// Plays one of MailX's own sounds, for choosing between them.
pub(crate) fn preview(sound: NotificationSound) {
    sounds::play(sound);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenRequest {
    account_id: String,
    email_id: Option<String>,
    /// Set for send results: the queue item to show.
    outbox_id: Option<String>,
}

/// A click on a notification shown through the plugin (Linux, and the
/// fallback elsewhere) brings the window forward and tells the page what to
/// show. Clicks on notifications of an older launch report nothing.
pub(crate) fn on_click(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.notification().on_action(move |performed| {
        #[cfg(target_os = "macos")]
        if performed
            .notification()
            .is_some_and(|notification| notification.extra().contains_key(macos::TOKEN_KEY))
        {
            return;
        }
        if performed.action_id() != "tap" {
            return;
        }
        let extra = performed.notification().map(|n| n.extra().clone());
        let text = |key: &str| {
            extra
                .as_ref()
                .and_then(|extra| extra.get(key))
                .and_then(|value| value.as_str())
                .map(str::to_owned)
        };
        open(
            &handle,
            text(ACCOUNT_KEY).map(|account_id| OpenRequest {
                account_id,
                email_id: text(EMAIL_KEY),
                outbox_id: text(OUTBOX_KEY),
            }),
        );
    });
}

/// Brings the main window forward (showing or recreating it when hidden or
/// released) and asks the page to open one message, the same event a
/// notification click sends. `false` when the main window cannot be reached or
/// the host is quitting/exiting. Callers triggered by an explicit user
/// notification click must handle `compose::handle_reopen_during_quit` first;
/// untrusted MCP callers never cancel a user quit through this helper.
pub(crate) fn open_email(app: &AppHandle, account_id: &str, email_id: &str) -> bool {
    if crate::compose::is_quitting(app) || crate::compose::is_exiting(app) {
        return false;
    }
    if app.get_webview_window(MAIN_WINDOW).is_none()
        && !crate::lifecycle::can_recreate_main_window(app)
    {
        return false;
    }
    window_chrome::focus_main_window(app);
    crate::lifecycle::dispatch_open_request(
        app,
        OpenRequest {
            account_id: account_id.to_owned(),
            email_id: Some(email_id.to_owned()),
            outbox_id: None,
        },
    );
    true
}

#[cfg(test)]
mod open_request_tests {
    use super::OpenRequest;

    #[test]
    fn open_request_uses_the_camel_case_shape_the_page_listens_for() {
        let value = serde_json::to_value(OpenRequest {
            account_id: "a1".into(),
            email_id: Some("e1".into()),
            outbox_id: None,
        })
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({ "accountId": "a1", "emailId": "e1", "outboxId": null })
        );
    }
}

#[cfg(test)]
fn plan(mail: &NewMail, settings: &NotificationSettings, window_in_front: bool) -> Option<Shown> {
    plan_localized(mail, settings, window_in_front, SupportedLocale::ZhCn)
}

#[cfg(test)]
fn plan_send_result(
    change: &OutboxChanged,
    subject: Option<&str>,
    settings: &NotificationSettings,
    window_in_front: bool,
) -> Option<Shown> {
    plan_send_result_localized(
        change,
        subject,
        settings,
        window_in_front,
        SupportedLocale::ZhCn,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mailx_core::{MailAddress, NewMailMessage};

    #[test]
    fn the_logged_reason_matches_what_is_kept_quiet() {
        use NewMailNoticeOutcome as Outcome;
        let on = NotificationSettings::default();
        let off = NotificationSettings {
            enabled: false,
            ..on.clone()
        };
        let muted_account = NotificationSettings {
            muted_accounts: vec!["a1".into()],
            ..on.clone()
        };
        let arrived = mail(1, &["e1"]);
        let muted_sender = NotificationSettings {
            muted_senders: vec![arrived.messages[0].from.address.clone()],
            ..on.clone()
        };
        let in_front = NotificationSettings {
            when_focused: true,
            ..on.clone()
        };
        for (settings, focused, expected) in [
            (&on, false, None),
            (&on, true, Some(Outcome::WindowInFront)),
            (&in_front, true, None),
            (&off, false, Some(Outcome::Off)),
            (&muted_account, false, Some(Outcome::AccountMuted)),
            (&muted_sender, true, Some(Outcome::Filtered)),
        ] {
            assert_eq!(withheld(&arrived, settings, focused), expected);
            assert_eq!(
                plan(&arrived, settings, focused).is_none(),
                expected.is_some()
            );
        }
    }

    #[test]
    fn removed_accounts_reject_late_notifications_and_in_flight_settings_lookups() {
        use std::sync::{
            Barrier,
            atomic::{AtomicUsize, Ordering},
        };
        let accounts = Arc::new(AccountNotifications::default());
        let looked_up = Arc::new(Barrier::new(2));
        let resume = Arc::new(Barrier::new(2));
        let shown = Arc::new(AtomicUsize::new(0));
        let worker = {
            let accounts = accounts.clone();
            let looked_up = looked_up.clone();
            let resume = resume.clone();
            let shown = shown.clone();
            std::thread::spawn(move || {
                accounts.deliver(
                    "removed",
                    || {
                        looked_up.wait();
                        resume.wait();
                        Some(())
                    },
                    |_| {
                        shown.fetch_add(1, Ordering::SeqCst);
                    },
                )
            })
        };
        looked_up.wait();
        accounts.retire("removed");
        resume.wait();
        assert!(!worker.join().unwrap());
        assert!(!accounts.deliver::<()>(
            "removed",
            || panic!("late events must not look up settings"),
            |_| panic!("removed account must stay quiet")
        ));
        assert!(accounts.deliver(
            "other",
            || Some(()),
            |_| {
                shown.fetch_add(1, Ordering::SeqCst);
            }
        ));
        assert_eq!(shown.load(Ordering::SeqCst), 1);
    }

    fn mail(count: u32, ids: &[&str]) -> NewMail {
        NewMail {
            account_id: "a1".into(),
            account_name: "工作".into(),
            count,
            messages: ids
                .iter()
                .map(|id| NewMailMessage {
                    email_id: (*id).into(),
                    from: MailAddress {
                        name: Some("Lin".into()),
                        address: "lin@x.io".into(),
                    },
                    subject: "周报".into(),
                    received_at: "2026-10-22T08:00:00.000Z".into(),
                    is_priority: false,
                    in_main_list: true,
                })
                .collect(),
        }
    }

    #[test]
    fn the_window_in_front_silences_notifications_unless_asked_for() {
        let settings = NotificationSettings::default();
        assert!(plan(&mail(1, &["e1"]), &settings, true).is_none());
        assert!(plan(&mail(1, &["e1"]), &settings, false).is_some());
        let always = NotificationSettings {
            when_focused: true,
            ..settings
        };
        assert!(plan(&mail(1, &["e1"]), &always, true).is_some());
    }

    #[test]
    fn english_text_preserves_preview_privacy_and_original_list_joining() {
        let settings = NotificationSettings::default();
        let private = NotificationSettings {
            show_preview: false,
            ..settings.clone()
        };
        let hidden =
            plan_localized(&mail(1, &["e1"]), &private, false, SupportedLocale::En).unwrap();
        assert_eq!(hidden.body, "1 new message");
        assert!(!format!("{hidden:?}").contains("周报"));
        let several = plan_localized(
            &mail(4, &["e1", "e2"]),
            &settings,
            false,
            SupportedLocale::En,
        )
        .unwrap();
        assert_eq!(several.body, "4 new messages from Lin and others");
        let failed = plan_send_result_localized(
            &change(OutboxState::Failed),
            Some(" "),
            &settings,
            false,
            SupportedLocale::En,
        )
        .unwrap();
        assert_eq!(failed.title, "Send failed");
        assert_eq!(failed.body, "(No subject)");
    }

    #[test]
    fn one_message_opens_itself_and_several_open_the_account() {
        let settings = NotificationSettings::default();
        let one = plan(&mail(1, &["e1"]), &settings, false).unwrap();
        assert_eq!(one.email_id.as_deref(), Some("e1"));
        assert_eq!(
            (one.title.as_str(), one.body.as_str()),
            ("Lin · 工作", "周报")
        );
        let many = plan(&mail(4, &["e1", "e2", "e3"]), &settings, false).unwrap();
        assert_eq!(many.email_id, None);
        assert_eq!(many.account_id, "a1");
        // Without previews nothing points at a particular message either.
        let private = NotificationSettings {
            show_preview: false,
            ..NotificationSettings::default()
        };
        let hidden = plan(&mail(1, &["e1"]), &private, false).unwrap();
        assert_eq!(hidden.email_id, None);
        assert_eq!(hidden.body, "1 封新邮件");
    }

    #[test]
    fn snooze_due_respects_show_preview_and_privacy() {
        let due = mailx_core::events::SnoozeDue {
            count: 1,
            items: vec![mailx_core::events::SnoozeDueItem {
                account_id: "a1".into(),
                account_name: "工作邮箱".into(),
                email_id: "e1".into(),
                from: mailx_core::MailAddress {
                    name: Some("Lin".into()),
                    address: "lin@example.com".into(),
                },
                subject: "机密合同".into(),
                is_priority: false,
            }],
        };
        let shown = plan_snooze_due_localized(
            &due,
            &NotificationSettings::default(),
            false,
            SupportedLocale::ZhCn,
        )
        .unwrap();
        assert_eq!(shown.email_id.as_deref(), Some("e1"));
        assert!(shown.body.contains("Lin"));
        assert!(shown.body.contains("机密合同"));

        let private = NotificationSettings {
            show_preview: false,
            ..NotificationSettings::default()
        };
        let hidden =
            plan_snooze_due_localized(&due, &private, false, SupportedLocale::ZhCn).unwrap();
        assert_eq!(hidden.email_id, None);
        assert!(!hidden.body.contains("Lin"));
        assert!(!hidden.body.contains("机密合同"));
    }

    #[test]
    fn reminders_due_bypasses_foreground_and_respects_reminders_enabled_and_preview() {
        let due = mailx_core::events::RemindersDue {
            count: 1,
            items: vec![mailx_core::ReminderItem {
                id: "watchReply:a1:m:secret".into(),
                kind: ReminderKind::WatchReply,
                account_id: "a1".into(),
                account_name: "工作邮箱".into(),
                email_id: "e-watch".into(),
                counterpart: mailx_core::MailAddress {
                    name: Some("Bob".into()),
                    address: "bob@example.com".into(),
                },
                conversation_id: None,
                additional_recipients: 0,
                subject: "报价确认".into(),
                message_at: "2026-10-21T09:00:00.000Z".into(),
                due_at: "2026-10-24T09:00:00.000Z".into(),
                is_due: true,
                is_read: true,
            }],
        };
        let shown = plan_reminders_due_localized(
            &due,
            &NotificationSettings::default(),
            SupportedLocale::ZhCn,
        )
        .unwrap();
        assert_eq!(shown.email_id.as_deref(), Some("e-watch"));
        assert_eq!(shown.reminder_id.as_deref(), Some("watchReply:a1:m:secret"));
        assert_eq!(shown.reminder_kind, Some(ReminderKind::WatchReply));
        assert!(shown.body.contains("Bob"));
        assert!(shown.body.contains("报价确认"));

        let private = NotificationSettings {
            show_preview: false,
            ..NotificationSettings::default()
        };
        let hidden = plan_reminders_due_localized(&due, &private, SupportedLocale::ZhCn).unwrap();
        assert_eq!(hidden.email_id, None);
        assert_eq!(hidden.reminder_id, None);
        assert!(!hidden.body.contains("Bob"));
        assert!(!hidden.body.contains("报价确认"));

        let disabled = NotificationSettings {
            reminders_enabled: false,
            ..NotificationSettings::default()
        };
        assert!(plan_reminders_due_localized(&due, &disabled, SupportedLocale::ZhCn).is_none());
    }

    fn change(state: OutboxState) -> OutboxChanged {
        OutboxChanged {
            account_id: "a1".into(),
            outbox_id: "o1".into(),
            draft_id: Some("d1".into()),
            state,
            attempts: 1,
            next_attempt_at: None,
            error_reason: None,
        }
    }

    #[test]
    fn only_final_send_results_are_announced() {
        let settings = NotificationSettings::default();
        for (state, title) in [
            (OutboxState::Accepted, "已发送"),
            (OutboxState::Failed, "发送失败"),
            (OutboxState::Unknown, "可能已发送，需要确认"),
        ] {
            assert!(announces_send_result(state));
            let shown = plan_send_result(&change(state), Some("周报"), &settings, false).unwrap();
            assert_eq!(shown.title, title);
            assert_eq!(shown.body, "周报");
            assert_eq!(shown.outbox_id.as_deref(), Some("o1"));
            assert_eq!(shown.email_id, None);
        }
        for state in [
            OutboxState::Queued,
            OutboxState::Sending,
            OutboxState::Canceled,
        ] {
            assert!(!announces_send_result(state));
            assert!(plan_send_result(&change(state), Some("x"), &settings, false).is_none());
        }
    }

    #[test]
    fn send_results_follow_the_preview_focus_and_enabled_settings() {
        let settings = NotificationSettings::default();
        let failed = change(OutboxState::Failed);
        assert!(plan_send_result(&failed, None, &settings, true).is_none());
        let always = NotificationSettings {
            when_focused: true,
            ..NotificationSettings::default()
        };
        assert!(plan_send_result(&failed, None, &always, true).is_some());
        let off = NotificationSettings {
            enabled: false,
            ..NotificationSettings::default()
        };
        assert!(plan_send_result(&failed, None, &off, false).is_none());
        let private = NotificationSettings {
            show_preview: false,
            ..NotificationSettings::default()
        };
        let hidden = plan_send_result(&failed, Some("机密主题"), &private, false).unwrap();
        assert_eq!(hidden.body, "");
        assert!(!format!("{hidden:?}").contains("机密主题"));
        let blank = plan_send_result(&failed, Some("  "), &settings, false).unwrap();
        assert_eq!(blank.body, "（无主题）");
    }

    #[test]
    fn accepted_is_silent_but_failures_use_the_chosen_sound() {
        let settings = NotificationSettings::default();
        let accepted =
            plan_send_result(&change(OutboxState::Accepted), None, &settings, false).unwrap();
        assert_eq!((accepted.system_sound, accepted.own_sound), (None, None));
        let failed =
            plan_send_result(&change(OutboxState::Failed), None, &settings, false).unwrap();
        assert_eq!(
            (failed.system_sound, failed.own_sound),
            sounds_for(settings.sound)
        );
    }

    #[test]
    fn only_one_of_the_two_sounds_ever_plays() {
        let with = |sound| {
            plan(
                &mail(1, &["e1"]),
                &NotificationSettings {
                    sound,
                    ..NotificationSettings::default()
                },
                false,
            )
            .unwrap()
        };
        let system = with(NotificationSound::System);
        assert_eq!(
            (system.system_sound, system.own_sound),
            (Some(SYSTEM_SOUND), None)
        );
        let chime = with(NotificationSound::Chime);
        assert_eq!(
            (chime.system_sound, chime.own_sound),
            (None, Some(NotificationSound::Chime))
        );
        let quiet = with(NotificationSound::None);
        assert_eq!((quiet.system_sound, quiet.own_sound), (None, None));
    }

    #[test]
    fn muted_senders_suppress_ordinary_notifications() {
        let settings = NotificationSettings {
            muted_senders: vec!["lin@x.io".into()],
            ..NotificationSettings::default()
        };
        assert!(plan(&mail(2, &["e1", "e2"]), &settings, false).is_none());
    }

    #[test]
    fn main_list_notification_scope_filters_folded_arrivals() {
        let mut mixed = mail(2, &["e1", "e2"]);
        mixed.messages[0].in_main_list = false;
        mixed.messages[1].in_main_list = true;

        let main_only = NotificationSettings {
            scope: mailx_core::NotificationScope::MainList,
            ..NotificationSettings::default()
        };
        let planned = plan(&mixed, &main_only, false).unwrap();
        assert_eq!(planned.email_id.as_deref(), Some("e2"));

        let mut all_folded = mail(1, &["e1"]);
        all_folded.messages[0].in_main_list = false;
        assert!(plan(&all_folded, &main_only, false).is_none());
        assert!(plan(&all_folded, &NotificationSettings::default(), false).is_some());
    }

    #[test]
    fn quick_actions_only_attach_to_single_new_mail_with_preview_enabled() {
        let settings = NotificationSettings::default();
        let single = plan(&mail(1, &["e1"]), &settings, false).unwrap();
        assert_eq!(
            single.actions,
            vec![
                NotificationAction::Star,
                NotificationAction::Read,
                NotificationAction::Archive,
            ]
        );

        let private = NotificationSettings {
            show_preview: false,
            ..settings.clone()
        };
        assert!(
            plan(&mail(1, &["e1"]), &private, false)
                .unwrap()
                .actions
                .is_empty()
        );
        assert!(
            plan(&mail(2, &["e1", "e2"]), &settings, false)
                .unwrap()
                .actions
                .is_empty()
        );
        assert!(
            plan_send_result(&change(OutboxState::Failed), Some("x"), &settings, false)
                .unwrap()
                .actions
                .is_empty()
        );
    }

    #[test]
    fn test_notification_actions_follow_show_preview() {
        let settings = NotificationSettings::default();
        assert_eq!(
            test_actions(&settings),
            vec![
                NotificationAction::Star,
                NotificationAction::Read,
                NotificationAction::Archive,
            ]
        );
        let private = NotificationSettings {
            show_preview: false,
            ..settings
        };
        assert!(test_actions(&private).is_empty());
    }

    #[test]
    fn deferred_delivery_policy_distinguishes_mail_reminders_test_and_feedback() {
        let mut settings = NotificationSettings {
            enabled: false,
            reminders_enabled: true,
            show_preview: true,
            ..NotificationSettings::default()
        };
        // Passive mail and test require `enabled`, while due reminders and
        // feedback notices remain allowed when `enabled` is off.
        assert!(!delivery_allowed_by_settings(
            DeliveryKind::Mail { has_preview: false },
            Some("a1"),
            &settings
        ));
        assert!(!delivery_allowed_by_settings(
            DeliveryKind::Test { has_preview: false },
            None,
            &settings
        ));
        assert!(delivery_allowed_by_settings(
            DeliveryKind::Reminder { has_preview: true },
            Some("a1"),
            &settings
        ));
        assert!(delivery_allowed_by_settings(
            DeliveryKind::Feedback,
            None,
            &settings
        ));

        // Revoking `show_preview` blocks any preview-bearing notification even
        // when it carries zero action buttons, while keeping private notices.
        settings.enabled = true;
        settings.show_preview = false;
        assert!(!delivery_allowed_by_settings(
            DeliveryKind::Mail { has_preview: true },
            Some("a1"),
            &settings
        ));
        assert!(delivery_allowed_by_settings(
            DeliveryKind::Mail { has_preview: false },
            Some("a1"),
            &settings
        ));
        assert!(!delivery_allowed_by_settings(
            DeliveryKind::Reminder { has_preview: true },
            Some("a1"),
            &settings
        ));
        assert!(delivery_allowed_by_settings(
            DeliveryKind::Reminder { has_preview: false },
            Some("a1"),
            &settings
        ));

        // Muting an account revokes pending passive mail notices for that account.
        settings.muted_accounts = vec!["a1".into()];
        assert!(!delivery_allowed_by_settings(
            DeliveryKind::Mail { has_preview: false },
            Some("a1"),
            &settings
        ));
        assert!(delivery_allowed_by_settings(
            DeliveryKind::Mail { has_preview: false },
            Some("a2"),
            &settings
        ));
    }
}
