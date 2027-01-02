//! Native recovery entries; Linux support depends on the current desktop host.

use std::sync::Mutex;

use mailx_core::SupportedLocale;
use serde::Deserialize;
use tauri::{
    AppHandle, Manager,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

use crate::{lifecycle, state::DesktopState, window_chrome};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::{background, foreground, unread};

const ID: &str = "mailx-tray";

#[derive(Default)]
pub(crate) struct TrayState {
    menu: Mutex<Option<TrayMenu>>,
    #[cfg(target_os = "macos")]
    mac: macos::Status,
    #[cfg(target_os = "linux")]
    host_available: std::sync::atomic::AtomicBool,
    #[cfg(target_os = "linux")]
    session_locked: std::sync::atomic::AtomicBool,
    #[cfg(target_os = "linux")]
    host_checked: std::sync::atomic::AtomicBool,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    icon: platform_icon::IconState,
}

struct TrayMenu {
    open: MenuItem<tauri::Wry>,
    compose: MenuItem<tauri::Wry>,
    sync: MenuItem<tauri::Wry>,
    settings: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
}

#[derive(Deserialize)]
struct Labels {
    open: String,
    compose: String,
    sync: String,
    settings: String,
    quit: String,
    /// Tray tooltip with unread mail; `{count}` is replaced.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    unread: String,
}

fn labels(locale: SupportedLocale) -> Labels {
    serde_json::from_str(match locale {
        SupportedLocale::ZhCn => include_str!("../../locales/zh-CN/desktop.json"),
        SupportedLocale::En => include_str!("../../locales/en/desktop.json"),
    })
    .expect("embedded desktop menu resources")
}

pub(crate) fn setup(app: &AppHandle) {
    refresh(app);
    #[cfg(target_os = "linux")]
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                let status =
                    tauri::async_runtime::spawn_blocking(crate::tray_support::desktop_status)
                        .await
                        .unwrap_or_default();
                let state = app.state::<TrayState>();
                let first_check = !state.host_checked.load(std::sync::atomic::Ordering::SeqCst);
                let host_changed = state
                    .host_available
                    .swap(status.host_available, std::sync::atomic::Ordering::SeqCst)
                    != status.host_available;
                let lock_changed = state
                    .session_locked
                    .swap(status.session_locked, std::sync::atomic::Ordering::SeqCst)
                    != status.session_locked;
                state
                    .host_checked
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                if first_check || host_changed || lock_changed {
                    refresh(&app);
                }
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        });
    }
}

fn background_checked(app: &AppHandle) -> bool {
    #[cfg(target_os = "linux")]
    {
        app.state::<TrayState>()
            .host_checked
            .load(std::sync::atomic::Ordering::SeqCst)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app;
        true
    }
}

/// Schedule GTK/AppKit operations on the UI thread. Menu items are updated in
/// place: AppIndicator does not support replacing a tray's menu.
pub(crate) fn refresh(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || refresh_on_main(&handle));
}

fn refresh_on_main(app: &AppHandle) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    let (locale, show_menu_bar, desktop_ready) = lifecycle::tray_options(app);
    let quitting = crate::compose::is_quitting(app) || crate::compose::is_exiting(app);
    let labels = labels(locale);
    let wanted = !cfg!(target_os = "macos") || show_menu_bar;
    #[cfg(target_os = "linux")]
    let wanted = wanted && crate::tray_support::appindicator_available();
    let mut slot = state.menu.lock().unwrap_or_else(|error| error.into_inner());
    if wanted && !quitting && slot.is_none() {
        *slot = create(app, &labels).ok();
    }
    let created = slot.is_some();
    if let Some(menu) = slot.as_ref() {
        for (item, text) in [
            (&menu.open, &labels.open),
            (&menu.compose, &labels.compose),
            (&menu.sync, &labels.sync),
            (&menu.settings, &labels.settings),
            (&menu.quit, &labels.quit),
        ] {
            let _ = item.set_text(text);
        }
        let _ = menu.compose.set_enabled(desktop_ready && !quitting);
        let _ = menu.settings.set_enabled(desktop_ready && !quitting);
        let _ = menu.sync.set_enabled(desktop_ready && !quitting);
        let _ = menu.quit.set_enabled(!quitting);
    }
    let visible = wanted && !quitting;
    #[cfg(target_os = "macos")]
    let menu_visible = app
        .tray_by_id(ID)
        .is_some_and(|icon| icon.set_visible(visible).is_ok() && visible);
    #[cfg(not(target_os = "macos"))]
    if let Some(icon) = app.tray_by_id(ID) {
        let _ = icon.set_visible(visible);
    }
    #[cfg(target_os = "windows")]
    if visible {
        let _ = platform_icon::show(app, &state.icon, &labels);
    } else {
        platform_icon::stop(app, &state.icon);
    }
    drop(slot);
    // Read completion before availability, so a concurrent first probe cannot
    // make an old availability value look like a completed result.
    let checked = background_checked(app);
    #[cfg(target_os = "linux")]
    let available = created
        && state
            .host_available
            .load(std::sync::atomic::Ordering::SeqCst);
    #[cfg(target_os = "linux")]
    if !visible || (checked && !available) {
        platform_icon::stop(app, &state.icon);
    } else if available
        && !state
            .icon
            .tracker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    {
        platform_icon::start(app);
    }
    #[cfg(target_os = "windows")]
    let available = created;
    #[cfg(target_os = "macos")]
    let available = {
        let _ = created;
        true
    }; // The Dock is restored whenever the menu bar cannot provide recovery.
    #[cfg(target_os = "macos")]
    macos::apply(app, &state.mac, menu_visible);
    lifecycle::set_background_available(app, available, checked);
}

fn create(app: &AppHandle, labels: &Labels) -> tauri::Result<TrayMenu> {
    let item = |id, label: &str| MenuItem::with_id(app, id, label, true, None::<&str>);
    let items = TrayMenu {
        open: item("tray-open", &labels.open)?,
        compose: item("tray-compose", &labels.compose)?,
        sync: item("tray-sync", &labels.sync)?,
        settings: item("tray-settings", &labels.settings)?,
        quit: item("tray-quit", &labels.quit)?,
    };
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &items.open,
            &items.compose,
            &items.sync,
            &items.settings,
            &separator,
            &items.quit,
        ],
    )?;
    #[cfg(target_os = "macos")]
    let image =
        tauri::image::Image::from_bytes(include_bytes!("../icons/tray/trayTemplate@2x.png"))?;
    // The bounded app tile stays legible on both light and dark notification
    // areas; the menu bar uses the OS-tinted template instead.
    #[cfg(not(target_os = "macos"))]
    let image = crate::app_icon::tray_32_image(crate::app_icon::current(app))?;
    let builder = TrayIconBuilder::with_id(ID);
    #[cfg(target_os = "linux")]
    let builder = {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute())
            .map_or_else(|| app.path().app_cache_dir(), Ok)?;
        builder.temp_dir_path(dir.join("mailx-tray"))
    };
    builder
        .icon(image)
        .icon_as_template(cfg!(target_os = "macos"))
        .tooltip("MailX")
        .menu(&menu)
        .show_menu_on_left_click(!cfg!(target_os = "windows"))
        .on_menu_event(|app, event| match event.id.as_ref() {
            "tray-open" => open_from_tray(app),
            "tray-quit" => crate::compose::request_quit(app),
            "tray-settings" => desktop_action(app, "settings"),
            "tray-compose" => desktop_action(app, "compose"),
            "tray-sync" => refresh_mail(app),
            _ => {}
        })
        .on_tray_icon_event(|icon, event| {
            if cfg!(target_os = "windows")
                && matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                )
            {
                open_from_tray(icon.app_handle());
            }
        })
        .build(app)?;
    Ok(items)
}

fn open_from_tray(app: &AppHandle) {
    if crate::compose::handle_reopen_during_quit(app, &[])
        == crate::compose::ReopenOutcome::RelaunchArmed
    {
        return;
    }
    window_chrome::focus_main_window(app);
}

fn desktop_action(app: &AppHandle, action: &str) {
    if !lifecycle::tray_options(app).2 || crate::compose::is_quitting(app) {
        return;
    }
    lifecycle::dispatch_desktop_action(app, serde_json::json!(action));
}

fn refresh_mail(app: &AppHandle) {
    if crate::compose::is_quitting(app) {
        return;
    }
    let state = app.state::<DesktopState>().inner().clone();
    tauri::async_runtime::spawn(async move {
        let _ = state
            .run(|core| {
                for account in core.accounts_list()? {
                    core.accounts_refresh_sync(&account.id)?;
                }
                Ok(())
            })
            .await;
    });
}

/// Lock knowledge only defers automatic recovery; explicit Open still works.
pub(crate) fn session_locked(app: &AppHandle) -> bool {
    #[cfg(target_os = "linux")]
    {
        app.state::<TrayState>()
            .session_locked
            .load(std::sync::atomic::Ordering::SeqCst)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app;
        false
    }
}

/// The unread number behind the tray dot and tooltip (Windows). Zero also
/// ends a flash: there is nothing left to look at. Reports what the icon did:
/// with no icon (not created yet, or gone after Explorer restarted) the
/// number stays in `IconState` and the repaint pass puts it there.
#[cfg(target_os = "windows")]
pub(crate) async fn set_unread(app: &AppHandle, count: u32) -> crate::badge::Painted {
    let Some(state) = app.try_state::<TrayState>() else {
        return crate::badge::Painted::Absent;
    };
    state
        .icon
        .unread
        .store(count, std::sync::atomic::Ordering::SeqCst);
    let handle = app.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let _ = app.run_on_main_thread(move || {
        let painted = match handle.try_state::<TrayState>() {
            Some(state) => {
                if count == 0 {
                    platform_icon::stop(&handle, &state.icon);
                }
                let labels = labels(lifecycle::tray_options(&handle).0);
                platform_icon::show(&handle, &state.icon, &labels)
            }
            None => crate::badge::Painted::Absent,
        };
        let _ = tx.send(painted);
    });
    rx.await.unwrap_or(crate::badge::Painted::Absent)
}

/// Repaints the tray from the number it already holds, without changing it
/// and without ending a new-mail flash. Used where a surface may have been
/// lost rather than changed: the tray icon is added back later, or the
/// taskbar button is recreated.
#[cfg(target_os = "windows")]
pub(crate) async fn repaint(app: &AppHandle) -> crate::badge::Painted {
    let handle = app.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let _ = app.run_on_main_thread(move || {
        let painted = match handle.try_state::<TrayState>() {
            Some(state) => {
                let labels = labels(lifecycle::tray_options(&handle).0);
                platform_icon::show(&handle, &state.icon, &labels)
            }
            None => crate::badge::Painted::Absent,
        };
        let _ = tx.send(painted);
    });
    rx.await.unwrap_or(crate::badge::Painted::Absent)
}

/// Starts flashing the tray icon when due reminders arrive while the main
/// window is not in front and `reminders_tray_flash` is enabled.
pub(crate) fn reminders_due(app: &AppHandle, due: &mailx_core::RemindersDue) {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        if due.count == 0 || due.items.is_empty() {
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let Some(snapshot) = app
                .try_state::<DesktopState>()
                .and_then(|state| state.notification_snapshot())
            else {
                return;
            };
            if !snapshot.settings.notifications.reminders_tray_flash
                || crate::notifications::window_in_front(&app)
            {
                return;
            }
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                if crate::notifications::window_in_front(&handle) {
                    return;
                }
                if !crate::compose::is_quitting(&handle)
                    && !crate::compose::is_exiting(&handle)
                    && let Some(state) = handle.try_state::<TrayState>()
                    && state
                        .icon
                        .tracker
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .record_reminder_at(snapshot.revision)
                {
                    platform_icon::start(&handle);
                }
            });
        });
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let _ = (app, due);
}

/// Starts flashing the tray icon for new mail when the setting is on, the
/// mail would be announced (notifications on, account not muted) and the
/// main window is not in front.
pub(crate) fn new_mail(app: &AppHandle, mail: &mailx_core::NewMail) {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let app = app.clone();
        let mail = mail.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let Some(snapshot) = app
                .try_state::<DesktopState>()
                .and_then(|state| state.notification_snapshot())
            else {
                return;
            };
            let settings = snapshot.settings.notifications;
            let revision = snapshot.revision;
            if flash_tracker::would_flash(&mail, &settings)
                && !crate::notifications::window_in_front(&app)
            {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if crate::notifications::window_in_front(&handle)
                        || crate::compose::is_quitting(&handle)
                        || crate::compose::is_exiting(&handle)
                    {
                        return;
                    }
                    let Some(state) = handle.try_state::<TrayState>() else {
                        return;
                    };
                    let should_flash = state
                        .icon
                        .tracker
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .record_arrival_at(&mail, &settings, revision);
                    if should_flash {
                        platform_icon::start(&handle);
                    }
                });
            }
        });
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let _ = (app, mail);
}

/// Marks a newly arrived message as handled from a notification quick action
/// (read, archive, delete, star, or copy verification code). Stops tray
/// flashing immediately once no unseen arrivals remain.
pub(crate) fn acknowledge_mail(app: &AppHandle, email_id: &str) {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let handle = app.clone();
        let email_id = email_id.to_owned();
        let _ = app.run_on_main_thread(move || {
            if let Some(state) = handle.try_state::<TrayState>() {
                let empty = state
                    .icon
                    .tracker
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .acknowledge_email(&email_id);
                if empty {
                    platform_icon::stop(&handle, &state.icon);
                }
            }
        });
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let _ = (app, email_id);
}

/// Reconciles tracked unseen arrivals against local mailbox state (e.g. after
/// multi-device sync, local flag changes, moves, or deletions) and stops tray
/// flashing once none of the tracked arrivals remain unread in Inbox.
pub(crate) fn reconcile_flashing(app: &AppHandle) {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let Some(state) = app.try_state::<TrayState>() else {
            return;
        };
        let ids = state
            .icon
            .tracker
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .tracked_email_ids();
        if ids.is_empty() {
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let Ok(core) = app.state::<DesktopState>().core() else {
                return;
            };
            let Ok(still_unread) = core.unread_inbox_email_ids(&ids) else {
                return;
            };
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(state) = handle.try_state::<TrayState>() {
                    let empty = state
                        .icon
                        .tracker
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .reconcile_queried(&ids, &still_unread);
                    if empty {
                        platform_icon::stop(&handle, &state.icon);
                    }
                }
            });
        });
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let _ = app;
}

/// Drops tracked unseen arrivals belonging to a removed account and stops tray
/// flashing if none remain.
pub(crate) fn retire_account(app: &AppHandle, account_id: &str) {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let handle = app.clone();
        let account_id = account_id.to_owned();
        let _ = app.run_on_main_thread(move || {
            if let Some(state) = handle.try_state::<TrayState>() {
                let empty = state
                    .icon
                    .tracker
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .retire_account(&account_id);
                if empty {
                    platform_icon::stop(&handle, &state.icon);
                }
            }
        });
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let _ = (app, account_id);
}

/// Drops tracked unseen arrivals from a newly blocked sender and stops tray
/// flashing if none remain.
pub(crate) fn revoke_sender(app: &AppHandle, address: &str) {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let handle = app.clone();
        let address = address.to_owned();
        let _ = app.run_on_main_thread(move || {
            if let Some(state) = handle.try_state::<TrayState>() {
                let empty = state
                    .icon
                    .tracker
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .revoke_sender(&address);
                if empty {
                    platform_icon::stop(&handle, &state.icon);
                }
            }
        });
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let _ = (app, address);
}

/// The main window came to the front: whatever the flash announced is in view.
pub(crate) fn stop_flashing(app: &AppHandle) {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(state) = handle.try_state::<TrayState>() {
                platform_icon::stop(&handle, &state.icon);
            }
        });
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let _ = app;
}

/// Turning the flash (or notifications) off, muting an account or sender, or
/// tightening notification scope stops a flash whose arrivals no longer qualify.
pub(crate) fn settings_changed(app: &AppHandle, snapshot: &mailx_core::SettingsSnapshot) {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let notifications = snapshot.settings.notifications.clone();
        let revision = snapshot.revision;
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(state) = handle.try_state::<TrayState>() {
                let should_stop = state
                    .icon
                    .tracker
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .apply_settings_at(&notifications, revision);
                if should_stop {
                    platform_icon::stop(&handle, &state.icon);
                }
            }
        });
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let notifications = &snapshot.settings.notifications;
        if !notifications.enabled || !notifications.tray_flash {
            stop_flashing(app);
        }
    }
}

/// Tracks newly arrived messages that triggered tray flashing so the
/// flash can stop as soon as all of them are acknowledged, read/moved/deleted
/// elsewhere, or suppressed by updated notification preferences — even while
/// older unread messages remain.
#[cfg(any(target_os = "windows", target_os = "linux", test))]
mod flash_tracker {
    use std::collections::{HashMap, HashSet};

    use mailx_core::{NewMail, NotificationScope, NotificationSettings};

    const MAX_TRACKED_EMAILS: usize = 512;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct UnseenMail {
        account_id: String,
        sender_address: String,
        is_priority: bool,
        in_main_list: bool,
    }

    #[derive(Default, Debug)]
    pub(super) struct FlashTracker {
        entries: HashMap<String, UnseenMail>,
        untracked_accounts: HashSet<String>,
        retired_accounts: HashSet<String>,
        settings_revision: u64,
        reminder_due: bool,
    }

    fn message_allowed(
        message: &mailx_core::NewMailMessage,
        settings: &NotificationSettings,
    ) -> bool {
        let scope_ok = match settings.effective_scope() {
            NotificationScope::All => true,
            NotificationScope::MainList => message.in_main_list,
            NotificationScope::PriorityOnly => message.is_priority,
        };
        !settings.is_sender_muted(&message.from.address) && scope_ok
    }

    /// Checks whether `mail` contains at least one deliverable arrival under
    /// `settings`, without discarding message details when `show_preview` is off.
    pub(super) fn would_flash(mail: &NewMail, settings: &NotificationSettings) -> bool {
        if !settings.enabled
            || !settings.tray_flash
            || mail.count == 0
            || settings.muted_accounts.contains(&mail.account_id)
        {
            return false;
        }
        if mail.messages.is_empty() {
            return settings.effective_scope() == NotificationScope::All;
        }
        mail.messages
            .iter()
            .any(|message| message_allowed(message, settings))
    }

    impl FlashTracker {
        pub(super) fn is_empty(&self) -> bool {
            !self.reminder_due && self.entries.is_empty() && self.untracked_accounts.is_empty()
        }

        pub(super) fn record_reminder_at(&mut self, revision: u64) -> bool {
            if revision < self.settings_revision {
                return false;
            }
            self.settings_revision = revision;
            self.reminder_due = true;
            true
        }

        pub(super) fn clear(&mut self) {
            self.reminder_due = false;
            self.entries.clear();
            self.untracked_accounts.clear();
        }

        pub(super) fn record_arrival_at(
            &mut self,
            mail: &NewMail,
            settings: &NotificationSettings,
            revision: u64,
        ) -> bool {
            if revision < self.settings_revision
                || self.retired_accounts.contains(&mail.account_id)
                || !would_flash(mail, settings)
            {
                return false;
            }
            self.settings_revision = revision;
            if mail.messages.is_empty() {
                self.untracked_accounts.insert(mail.account_id.clone());
                return true;
            }
            let mut added = false;
            for message in &mail.messages {
                if !message_allowed(message, settings) {
                    continue;
                }
                added = true;
                if self.entries.len() >= MAX_TRACKED_EMAILS
                    && !self.entries.contains_key(&message.email_id)
                {
                    continue;
                }
                self.entries.insert(
                    message.email_id.clone(),
                    UnseenMail {
                        account_id: mail.account_id.clone(),
                        sender_address: message.from.address.trim().to_ascii_lowercase(),
                        is_priority: message.is_priority,
                        in_main_list: message.in_main_list,
                    },
                );
            }
            added
        }

        #[cfg(test)]
        pub(super) fn record_arrival(
            &mut self,
            mail: &NewMail,
            settings: &NotificationSettings,
        ) -> bool {
            self.record_arrival_at(mail, settings, self.settings_revision)
        }

        pub(super) fn acknowledge_email(&mut self, email_id: &str) -> bool {
            let was_active = !self.is_empty();
            self.entries.remove(email_id);
            was_active && self.is_empty()
        }

        pub(super) fn tracked_email_ids(&self) -> Vec<String> {
            self.entries.keys().cloned().collect()
        }

        /// Removes only those `queried_ids` that are no longer unread in Inbox,
        /// leaving any newer arrivals added concurrently untouched.
        pub(super) fn reconcile_queried(
            &mut self,
            queried_ids: &[String],
            still_unread_inbox: &HashSet<String>,
        ) -> bool {
            let was_active = !self.is_empty();
            for id in queried_ids {
                if !still_unread_inbox.contains(id) {
                    self.entries.remove(id);
                }
            }
            was_active && self.is_empty()
        }

        pub(super) fn apply_settings_at(
            &mut self,
            settings: &NotificationSettings,
            revision: u64,
        ) -> bool {
            if revision < self.settings_revision {
                return false;
            }
            self.settings_revision = revision;
            let was_active = !self.is_empty();
            self.reminder_due &= settings.reminders_tray_flash;
            if !settings.enabled || !settings.tray_flash {
                self.entries.clear();
                self.untracked_accounts.clear();
                return self.is_empty();
            }
            let scope = settings.effective_scope();
            if scope != NotificationScope::All {
                self.untracked_accounts.clear();
            } else {
                self.untracked_accounts
                    .retain(|account_id| !settings.muted_accounts.contains(account_id));
            }
            self.entries.retain(|_, entry| {
                let scope_ok = match scope {
                    NotificationScope::All => true,
                    NotificationScope::MainList => entry.in_main_list,
                    NotificationScope::PriorityOnly => entry.is_priority,
                };
                !settings.muted_accounts.contains(&entry.account_id)
                    && !settings.is_sender_muted(&entry.sender_address)
                    && scope_ok
            });
            was_active && self.is_empty()
        }

        #[cfg(test)]
        pub(super) fn apply_settings(&mut self, settings: &NotificationSettings) -> bool {
            let next = self.settings_revision;
            self.apply_settings_at(settings, next)
        }

        pub(super) fn retire_account(&mut self, account_id: &str) -> bool {
            let was_active = !self.is_empty();
            self.retired_accounts.insert(account_id.to_owned());
            self.untracked_accounts.remove(account_id);
            self.entries
                .retain(|_, entry| entry.account_id != account_id);
            was_active && self.is_empty()
        }

        pub(super) fn revoke_sender(&mut self, address: &str) -> bool {
            let was_active = !self.is_empty();
            let normalized = address.trim().to_ascii_lowercase();
            self.entries
                .retain(|_, entry| entry.sender_address != normalized);
            was_active && self.is_empty()
        }
    }
}

/// Refreshes the Windows/Linux tray icon after the chosen Dark/Light app icon changes.
pub(crate) fn app_icon_changed(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(state) = handle.try_state::<TrayState>() {
                platform_icon::refresh_picture(&handle, &state.icon);
            }
        });
    }
    #[cfg(target_os = "windows")]
    {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(state) = handle.try_state::<TrayState>() {
                let labels = labels(lifecycle::tray_options(&handle).0);
                let _ = platform_icon::show(&handle, &state.icon, &labels);
            }
        });
    }
    #[cfg(target_os = "macos")]
    let _ = app;
}

/// Windows 和 Linux 共用闪烁时钟。只在主线程替换像素，托盘条目和菜单始终保留。
#[cfg(any(target_os = "windows", target_os = "linux"))]
mod platform_icon {
    #[cfg(target_os = "windows")]
    use std::sync::atomic::AtomicU32;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    use tauri::{AppHandle, Manager, image::Image};

    #[cfg(target_os = "windows")]
    use super::Labels;
    use super::{ID, TrayState};
    #[cfg(target_os = "windows")]
    use crate::unread_icons;

    const FLASH_INTERVAL: Duration = Duration::from_millis(500);

    #[derive(Default)]
    pub(super) struct IconState {
        #[cfg(target_os = "windows")]
        pub(super) unread: AtomicU32,
        /// The running flash, by generation; `None` while steady.
        flash: Mutex<Option<u64>>,
        generations: AtomicU64,
        pub(super) tracker: Mutex<super::flash_tracker::FlashTracker>,
    }

    struct Frames {
        size: u32,
        plain: Vec<u8>,
        #[cfg(target_os = "windows")]
        dotted: Vec<u8>,
        blank: Vec<u8>,
    }

    /// The notification area's icon size in pixels: 16 at 100% scaling,
    /// 20 at 125%, 24 at 150%, 32 at 200%. Read once, at the scaling MailX
    /// started with.
    #[cfg(target_os = "windows")]
    #[allow(unsafe_code)]
    fn tray_size() -> usize {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
        // SAFETY: GetSystemMetrics only reads a system value.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
        usize::try_from(size)
            .ok()
            .filter(|size| (12..=256).contains(size))
            .unwrap_or(16)
    }

    #[cfg(target_os = "windows")]
    fn load_frames(icon: mailx_core::AppIcon) -> Option<Frames> {
        let image = Image::from_bytes(crate::app_icon::icon_256_png(icon)).ok()?;
        let source = image.width() as usize;
        if source != image.height() as usize {
            return None;
        }
        let size = tray_size();
        let plain = unread_icons::downscale(image.rgba(), source, size);
        Some(Frames {
            size: size as u32,
            dotted: unread_icons::with_dot(&plain, size),
            plain,
            blank: unread_icons::blank(size),
        })
    }

    #[cfg(target_os = "linux")]
    fn load_frames(icon: mailx_core::AppIcon) -> Option<Frames> {
        let image = crate::app_icon::tray_32_image(icon).ok()?;
        Some(Frames {
            size: image.width(),
            plain: image.rgba().to_vec(),
            blank: vec![0; image.rgba().len()],
        })
    }

    fn frames(icon: mailx_core::AppIcon) -> Option<&'static Frames> {
        static DARK: OnceLock<Option<Frames>> = OnceLock::new();
        static LIGHT: OnceLock<Option<Frames>> = OnceLock::new();
        let slot = match crate::app_icon::normalize(icon) {
            mailx_core::AppIcon::Dark | mailx_core::AppIcon::Invalid => &DARK,
            mailx_core::AppIcon::Light => &LIGHT,
        };
        slot.get_or_init(|| load_frames(icon)).as_ref()
    }

    #[cfg(all(test, target_os = "linux"))]
    #[test]
    fn linux_flash_preserves_icon_size_and_caches_both_variants() {
        assert_eq!(FLASH_INTERVAL, Duration::from_millis(500));
        for variant in [mailx_core::AppIcon::Dark, mailx_core::AppIcon::Light] {
            let pair = frames(variant).unwrap();
            assert!(std::ptr::eq(pair, frames(variant).unwrap()));
            let original = crate::app_icon::tray_32_image(variant).unwrap();
            assert_eq!(pair.size, original.width());
            assert_eq!(pair.size, original.height());
            assert_eq!(steady(pair, &IconState::default()), original.rgba());
            assert!(pair.plain.chunks_exact(4).any(|pixel| pixel[3] != 0));
            assert_eq!(pair.blank.len(), pair.plain.len());
            assert!(pair.blank.chunks_exact(4).all(|pixel| pixel[3] == 0));
        }
    }

    fn steady<'a>(frames: &'a Frames, _state: &IconState) -> &'a [u8] {
        #[cfg(target_os = "windows")]
        if _state.unread.load(Ordering::SeqCst) > 0 {
            return &frames.dotted;
        }
        &frames.plain
    }

    #[cfg(target_os = "linux")]
    pub(super) fn refresh_picture(app: &AppHandle, state: &IconState) {
        if !flashing(state)
            && let Some(frames) = frames(crate::app_icon::current(app))
        {
            set_picture(app, frames, &frames.plain);
        }
    }

    fn set_picture(app: &AppHandle, frames: &Frames, pixels: &[u8]) -> bool {
        app.tray_by_id(ID).is_some_and(|icon| {
            icon.set_icon(Some(Image::new_owned(
                pixels.to_vec(),
                frames.size,
                frames.size,
            )))
            .is_ok()
        })
    }

    fn flashing(state: &IconState) -> bool {
        state
            .flash
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    /// The tooltip, and the steady picture unless a flash owns it. Reports
    /// whether the icon took it: without a tray icon (not created yet, or
    /// gone after Explorer restarted) nothing is painted, and the number
    /// stays in `IconState` for the next attempt.
    #[cfg(target_os = "windows")]
    pub(super) fn show(
        app: &AppHandle,
        state: &IconState,
        labels: &Labels,
    ) -> crate::badge::Painted {
        use crate::badge::Painted;

        let unread = state.unread.load(Ordering::SeqCst);
        let Some(icon) = app.tray_by_id(ID) else {
            return Painted::Absent;
        };
        let tooltip = if unread == 0 {
            "MailX".to_owned()
        } else {
            labels.unread.replace("{count}", &unread.to_string())
        };
        let tooltip = icon.set_tooltip(Some(tooltip)).is_ok();
        // A flash owns the picture while it runs; the tooltip is still ours.
        let picture = flashing(state)
            || frames(crate::app_icon::current(app))
                .is_none_or(|frames| set_picture(app, frames, steady(frames, state)));
        if tooltip && picture {
            Painted::Shown
        } else {
            Painted::Failed
        }
    }

    /// Main thread only. A flash already running just keeps going. Nothing
    /// starts while the main window is in front (focus may have arrived
    /// since the caller checked), without a tray icon, or without pictures.
    pub(super) fn start(app: &AppHandle) {
        let Some(tray) = app.try_state::<TrayState>() else {
            return;
        };
        if crate::compose::is_quitting(app)
            || crate::compose::is_exiting(app)
            || crate::notifications::window_in_front(app)
            || app.tray_by_id(ID).is_none()
            || frames(crate::app_icon::current(app)).is_none()
        {
            return;
        }
        #[cfg(target_os = "linux")]
        if !tray.host_available.load(Ordering::SeqCst) {
            return;
        }
        let state = &tray.icon;
        let generation = {
            let mut flash = state
                .flash
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if flash.is_some() {
                return;
            }
            let generation = state.generations.fetch_add(1, Ordering::SeqCst) + 1;
            *flash = Some(generation);
            generation
        };
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let mut lit = false;
            loop {
                let handle = app.clone();
                let tick = app.run_on_main_thread(move || {
                    let Some(tray) = handle.try_state::<TrayState>() else {
                        return;
                    };
                    let state = &tray.icon;
                    let current = *state
                        .flash
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    if current != Some(generation) {
                        return;
                    }
                    // The window came forward without a focus event reaching
                    // us, or the tray went away: the flash has no job left.
                    let Some(frames) = frames(crate::app_icon::current(&handle)) else {
                        stop(&handle, state);
                        return;
                    };
                    if crate::compose::is_quitting(&handle)
                        || crate::compose::is_exiting(&handle)
                        || crate::notifications::window_in_front(&handle)
                        || handle.tray_by_id(ID).is_none()
                    {
                        stop(&handle, state);
                        return;
                    }
                    let pixels = if lit {
                        steady(frames, state)
                    } else {
                        &frames.blank
                    };
                    if !set_picture(&handle, frames, pixels) {
                        stop(&handle, state);
                    }
                });
                if tick.is_err() {
                    return;
                }
                tokio::time::sleep(FLASH_INTERVAL).await;
                let Some(tray) = app.try_state::<TrayState>() else {
                    return;
                };
                let current = *tray
                    .icon
                    .flash
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if current != Some(generation) {
                    return;
                }
                lit = !lit;
            }
        });
    }

    /// Main thread only: ends a flash and puts the steady picture back.
    pub(super) fn stop(app: &AppHandle, state: &IconState) {
        state
            .tracker
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
        let was = state
            .flash
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if was.is_some()
            && let Some(frames) = frames(crate::app_icon::current(app))
        {
            set_picture(app, frames, steady(frames, state));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use mailx_core::{
        MailAddress, NewMail, NewMailMessage, NotificationScope, NotificationSettings,
    };

    use super::flash_tracker::FlashTracker;
    use super::*;

    fn flash_settings() -> NotificationSettings {
        NotificationSettings {
            enabled: true,
            tray_flash: true,
            ..NotificationSettings::default()
        }
    }

    fn arrival(account_id: &str, messages: &[(&str, &str, bool, bool)]) -> NewMail {
        NewMail {
            account_id: account_id.to_owned(),
            account_name: account_id.to_owned(),
            count: messages.len() as u32,
            messages: messages
                .iter()
                .map(|(id, sender, is_priority, in_main_list)| NewMailMessage {
                    email_id: (*id).to_owned(),
                    from: MailAddress {
                        name: None,
                        address: (*sender).to_owned(),
                    },
                    subject: "Hello".to_owned(),
                    received_at: "2026-01-01T00:00:00Z".to_owned(),
                    is_priority: *is_priority,
                    in_main_list: *in_main_list,
                })
                .collect(),
        }
    }

    #[test]
    fn both_native_menus_have_all_recovery_and_quit_actions() {
        for locale in [SupportedLocale::ZhCn, SupportedLocale::En] {
            let labels = labels(locale);
            for text in [
                labels.open,
                labels.compose,
                labels.sync,
                labels.settings,
                labels.quit,
            ] {
                assert!(!text.trim().is_empty());
            }
        }
    }

    #[test]
    fn mail_and_reminders_can_keep_flashing_independently() {
        let mut tracker = FlashTracker::default();
        let mut settings = flash_settings();
        let mail = arrival("acc", &[("msg", "a@example.com", false, true)]);
        assert!(tracker.record_reminder_at(1));
        assert!(tracker.record_arrival(&mail, &settings));
        assert!(!tracker.acknowledge_email("msg"));
        settings.tray_flash = false;
        assert!(!tracker.apply_settings_at(&settings, 2));
        assert!(!tracker.is_empty());
        settings.reminders_tray_flash = false;
        assert!(tracker.apply_settings_at(&settings, 3));
        assert!(!tracker.record_reminder_at(1));
        assert!(tracker.is_empty());
        assert!(tracker.record_reminder_at(4));
        assert!(tracker.record_arrival(&mail, &flash_settings()));
        assert!(!tracker.apply_settings_at(
            &NotificationSettings {
                reminders_tray_flash: false,
                ..flash_settings()
            },
            5
        ));
        assert!(tracker.acknowledge_email("msg"));
        tracker.clear();
        assert!(tracker.is_empty());
    }

    #[test]
    fn flash_tracker_stops_when_last_unseen_arrival_is_acknowledged() {
        let mut tracker = FlashTracker::default();
        let settings = flash_settings();
        let mail = arrival(
            "acc-1",
            &[
                ("m-1", "alice@example.com", false, true),
                ("m-2", "bob@example.com", false, true),
            ],
        );
        assert!(tracker.record_arrival(&mail, &settings));
        // Acknowledging the first of two keeps flashing.
        assert!(!tracker.acknowledge_email("m-1"));
        assert!(!tracker.is_empty());
        // Acknowledging the last one stops flashing immediately.
        assert!(tracker.acknowledge_email("m-2"));
        assert!(tracker.is_empty());
        // Duplicate acknowledgement after empty does not re-trigger stop.
        assert!(!tracker.acknowledge_email("m-2"));
    }

    #[test]
    fn flash_tracker_keeps_tracking_when_show_preview_is_off() {
        let mut tracker = FlashTracker::default();
        let settings = NotificationSettings {
            show_preview: false,
            ..flash_settings()
        };
        let mail = arrival("acc-1", &[("m-priv", "alice@example.com", false, true)]);
        assert!(tracker.record_arrival(&mail, &settings));
        assert_eq!(tracker.tracked_email_ids(), vec!["m-priv".to_owned()]);
        // Remote sync marks m-priv read -> reconcile stops flashing.
        let queried = tracker.tracked_email_ids();
        assert!(tracker.reconcile_queried(&queried, &HashSet::new()));
        assert!(tracker.is_empty());
    }

    #[test]
    fn flash_tracker_reconcile_preserves_concurrent_new_arrivals() {
        let mut tracker = FlashTracker::default();
        let settings = flash_settings();
        assert!(tracker.record_arrival(
            &arrival("acc-1", &[("m-old", "a@example.com", false, true)]),
            &settings,
        ));
        let queried = tracker.tracked_email_ids();

        // While SQL query is running, a brand-new mail arrives.
        assert!(tracker.record_arrival(
            &arrival("acc-1", &[("m-new", "b@example.com", false, true)]),
            &settings,
        ));

        // Reconciliation reports m-old is no longer unread; m-new must stay!
        assert!(!tracker.reconcile_queried(&queried, &HashSet::new()));
        assert_eq!(tracker.tracked_email_ids(), vec!["m-new".to_owned()]);
    }

    #[test]
    fn flash_tracker_filters_by_settings_account_removal_and_blocked_sender() {
        let mut tracker = FlashTracker::default();
        let mut settings = flash_settings();
        assert!(tracker.record_arrival(
            &arrival(
                "acc-1",
                &[
                    ("m-main", "alice@example.com", false, true),
                    ("m-folded", "news@example.com", false, false),
                    ("m-vip", "boss@example.com", true, true),
                ],
            ),
            &settings,
        ));
        assert!(tracker.record_arrival(
            &arrival("acc-2", &[("m-acc2", "carol@example.com", false, true)]),
            &settings,
        ));

        // Tightening scope to MainList drops m-folded only.
        settings.scope = NotificationScope::MainList;
        assert!(!tracker.apply_settings(&settings));
        let ids: HashSet<String> = tracker.tracked_email_ids().into_iter().collect();
        assert!(!ids.contains("m-folded"));
        assert!(ids.contains("m-main"));
        assert!(ids.contains("m-vip"));
        assert!(ids.contains("m-acc2"));

        // Muting acc-2 removes m-acc2.
        settings.muted_accounts.push("acc-2".to_owned());
        assert!(!tracker.apply_settings(&settings));
        assert!(!tracker.tracked_email_ids().contains(&"m-acc2".to_owned()));

        // Blocking boss@example.com removes m-vip.
        assert!(!tracker.revoke_sender("BOSS@example.com"));
        assert_eq!(tracker.tracked_email_ids(), vec!["m-main".to_owned()]);

        // Retiring acc-1 removes the last remaining tracked mail and stops flash,
        // and late arrivals for the retired account cannot restart flashing.
        assert!(tracker.retire_account("acc-1"));
        assert!(tracker.is_empty());
        assert!(!tracker.record_arrival(
            &arrival("acc-1", &[("m-late", "a@example.com", true, true)]),
            &flash_settings(),
        ));

        // Stale settings snapshots cannot restart flashing after a newer revision disabled it.
        assert!(tracker.record_arrival_at(
            &arrival("acc-3", &[("m-x", "a@example.com", true, true)]),
            &flash_settings(),
            2,
        ));
        settings.tray_flash = false;
        assert!(tracker.apply_settings_at(&settings, 3));
        assert!(tracker.is_empty());
        assert!(!tracker.record_arrival_at(
            &arrival("acc-3", &[("m-stale", "a@example.com", true, true)]),
            &flash_settings(),
            2,
        ));
    }
}
