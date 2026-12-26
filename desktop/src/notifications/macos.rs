//! Native macOS notifications:
//! - In a packaged `.app` bundle on macOS 11+, uses `UNUserNotificationCenter`
//!   (`UserNotifications.framework`) for all notifications: pre-registered
//!   localized categories for single-mail quick actions, due reminder actions,
//!   single-button verification-code copy/undo, foreground presentation, and
//!   pending/delivered cleanup by opaque token identifier.
//! - In unbundled development binaries (`tauri dev`, `cargo test`) or if
//!   `UNUserNotificationCenter` is unavailable, falls back cleanly to the
//!   existing `tauri-plugin-notification` + `mac-notification-sys` path
//!   without ever calling `UNUserNotificationCenter::currentNotificationCenter()`.

use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
};
use std::time::Duration;

use mailx_core::{NotificationAction, ReminderKind, SupportedLocale};
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::{Action, ActionType, NotificationExt};

use super::{CodeAction, CodeActionHandler, CodeNotification, CodeNotificationKind};

// Legacy foreground hook for the unbundled `mac-notification-sys` fallback.
// Packaged `.app` builds use `UNUserNotificationCenterDelegate` instead.
#[allow(unsafe_code)]
unsafe extern "C" {
    safe fn mailx_notifications_show_when_foreground() -> bool;
}

/// Idempotent. A `false` return means the legacy delegate class could not be
/// found, which leaves macOS's ordinary behavior (no banner while in front).
fn enable_foreground_presentation() -> bool {
    mailx_notifications_show_when_foreground()
}

/// The ordinary notification tap handler must ignore notifications with this
/// key: the dedicated handler owns both their copy and open actions.
pub(super) const TOKEN_KEY: &str = "mailxVerificationToken";

const COPY_ACTION: &str = "mailx-copy-verification-code";
const UNDO_ACTION: &str = "mailx-undo-verification-code-deletion";
const MAIL_STAR_ACTION: &str = "mailx-mail-star";
const MAIL_READ_ACTION: &str = "mailx-mail-read";
const MAIL_ARCHIVE_ACTION: &str = "mailx-mail-archive";
const MAIL_DELETE_ACTION: &str = "mailx-mail-delete";
const REMINDER_SNOOZE_ACTION: &str = "mailx-reminder-snooze";
const REMINDER_DISMISS_ACTION: &str = "mailx-reminder-dismiss";
const CODE_CATEGORY_PREFIX: &str = "mailx.code.";

const AUTH_UNKNOWN: u8 = 0;
const AUTH_NOT_DETERMINED: u8 = 1;
const AUTH_DENIED: u8 = 2;
const AUTH_ALLOWED: u8 = 3;

/// `true` once `setup()` has verified a macOS 11+ `.app` bundle, probed
/// `UNUserNotificationCenter`, installed the delegate, and registered categories.
static UN_ACTIVE: AtomicBool = AtomicBool::new(false);
static AUTH_STATUS: AtomicU8 = AtomicU8::new(AUTH_UNKNOWN);
static ALERT_DISABLED: AtomicBool = AtomicBool::new(false);

pub(super) type TokenCheck = Arc<dyn Fn(&str) -> bool + Send + Sync>;
pub(super) type ValidityCheck = Arc<dyn Fn() -> bool + Send + Sync>;
pub(super) type RejectionCallback = Arc<dyn Fn() + Send + Sync>;

struct Registered {
    // Kept strongly alive for the lifetime of the process because
    // `UNUserNotificationCenter.delegate` is a weak Objective-C property.
    _delegate: Option<un_backend::HeldDelegate>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ActionSpec {
    id: &'static str,
    title: String,
    destructive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CategorySpec {
    id: String,
    actions: Vec<ActionSpec>,
}

struct RequestSpec {
    token: String,
    title: String,
    body: String,
    category_id: Option<String>,
    play_default_sound: bool,
    on_rejected: Option<RejectionCallback>,
}

/// Register the native notification backend once during host startup (before
/// `applicationDidFinishLaunching` finishes).
pub(super) fn setup(
    app: &AppHandle,
    handler: CodeActionHandler,
    is_live_code_token: TokenCheck,
) -> Result<(), ()> {
    if app.try_state::<Registered>().is_some() {
        return Err(());
    }

    if let Some(delegate) = un_backend::try_setup(handler.clone(), is_live_code_token) {
        UN_ACTIVE.store(true, Ordering::Release);
        app.manage(Registered {
            _delegate: Some(delegate),
        });
        return Ok(());
    }

    // Unbundled development binary / cargo test fallback: use the existing
    // `tauri-plugin-notification` + `foreground.m` path.
    let _ = enable_foreground_presentation();
    app.notification()
        .on_action(move |performed| {
            let token = performed
                .notification()
                .and_then(|notification| notification.extra().get(TOKEN_KEY))
                .and_then(|value| value.as_str());
            if let Some(action) = action(performed.action_id(), token) {
                handler(action);
            }
        })
        .map_err(|_| ())?;
    app.manage(Registered { _delegate: None });
    Ok(())
}

/// Queue a verification-code copy or undo notification.
///
/// On macOS, verification-code notifications intentionally carry only the
/// single "Copy code" (or "Undo") button so hovering reveals a one-click button
/// instead of collapsing into an Options menu.
pub(super) fn show(
    app: &AppHandle,
    notification: CodeNotification,
    still_valid: ValidityCheck,
    on_rejected: Option<RejectionCallback>,
) -> Result<(), ()> {
    if app.try_state::<Registered>().is_none() || notification.expires_in.is_zero() {
        return Err(());
    }

    if UN_ACTIVE.load(Ordering::Acquire) {
        let token = notification.token.clone();
        let expires_in = notification.expires_in;
        let spec = RequestSpec {
            token: notification.token,
            title: notification.title,
            body: notification.body,
            category_id: Some(code_category_id(notification.kind, notification.locale)),
            play_default_sound: notification.sound.is_some(),
            on_rejected,
        };
        let delivered = match notification.kind {
            CodeNotificationKind::Undo => un_backend::submit_undo_confirmed(spec),
            CodeNotificationKind::Copy => un_backend::submit_async(spec, still_valid),
        };
        if delivered.is_ok() {
            spawn_expiry_cleanup(token, expires_in);
        }
        return delivered;
    }

    // Legacy fallback (unbundled `tauri dev`).
    let action_id = button_action(&notification.kind);
    let category = format!("{action_id}:{}", notification.copy_label);
    app.notification()
        .register_action_types(vec![
            ActionType::builder(&category)
                .actions(vec![
                    Action::builder(action_id, notification.copy_label).build(),
                ])
                .build(),
        ])
        .map_err(|_| ())?;
    let mut builder = app
        .notification()
        .builder()
        .title(notification.title)
        .body(notification.body)
        .action_type_id(category)
        .extra(TOKEN_KEY, notification.token);
    if let Some(sound) = notification.sound {
        builder = builder.sound(sound);
    }
    builder.show().map_err(|_| ())
}

/// Attempt to show an ordinary or quick-action mail notification through
/// `UNUserNotificationCenter`.
///
/// - `None`: `UNUserNotificationCenter` is inactive (unbundled dev/test); caller
///   should fall back to [`show_plain`].
/// - `Some(true)`: submitted to `UNUserNotificationCenter`.
/// - `Some(false)`: `UNUserNotificationCenter` is active and declined delivery
///   (e.g. notifications denied in macOS System Settings); caller must NOT fall
///   back to the legacy backend or play a custom sound.
#[allow(clippy::too_many_arguments)]
pub(super) fn try_show_mail(
    app: &AppHandle,
    title: String,
    body: String,
    sound: Option<&'static str>,
    token: String,
    actions: &[NotificationAction],
    locale: SupportedLocale,
    still_valid: ValidityCheck,
    on_rejected: Option<RejectionCallback>,
) -> Option<bool> {
    if !UN_ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    if app.try_state::<Registered>().is_none() {
        return Some(false);
    }
    let spec = RequestSpec {
        token,
        title,
        body,
        category_id: mail_category_id(actions, locale),
        play_default_sound: sound.is_some(),
        on_rejected,
    };
    Some(un_backend::submit_async(spec, still_valid).is_ok())
}

/// Attempt to show a due reminder notification with native quick actions
/// (`Snooze 1 hour` and `Got it` / `End watch`) through `UNUserNotificationCenter`.
///
/// Uses the same `Option<bool>` contract as [`try_show_mail`].
#[allow(clippy::too_many_arguments)]
pub(super) fn try_show_reminder(
    app: &AppHandle,
    title: String,
    body: String,
    sound: Option<&'static str>,
    token: String,
    kind: ReminderKind,
    locale: SupportedLocale,
    still_valid: ValidityCheck,
    on_rejected: Option<RejectionCallback>,
) -> Option<bool> {
    if !UN_ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    if app.try_state::<Registered>().is_none() {
        return Some(false);
    }
    let spec = RequestSpec {
        token,
        title,
        body,
        category_id: Some(reminder_category_id(kind, locale)),
        play_default_sound: sound.is_some(),
        on_rejected,
    };
    Some(un_backend::submit_async(spec, still_valid).is_ok())
}

/// Remove pending and delivered notifications matching `tokens` from macOS
/// Notification Center. Safe no-op when `UNUserNotificationCenter` is inactive.
pub(super) fn remove_delivered(tokens: &[String]) {
    if !UN_ACTIVE.load(Ordering::Acquire) || tokens.is_empty() {
        return;
    }
    un_backend::remove_pending_and_delivered(tokens);
}

/// Synchronously refresh cached authorization status (bounded by `timeout`)
/// outside any notification mutex, e.g. right before sending a test notification
/// after the user re-enabled MailX in macOS System Settings.
pub(super) fn refresh_auth_status_blocking(timeout: Duration) {
    if !UN_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    un_backend::refresh_settings_blocking(timeout);
}

fn spawn_expiry_cleanup(token: String, expires_in: Duration) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(expires_in).await;
        remove_delivered(std::slice::from_ref(&token));
    });
}

/// Notifications still waiting for a click in the unbundled legacy fallback,
/// each on a thread of its own.
static WAITING: AtomicUsize = AtomicUsize::new(0);
/// Beyond this many, further notifications are shown without waiting for a
/// click, so a full Notification Center cannot pile up threads.
const MAX_WAITING: usize = 32;

/// Legacy unbundled fallback: show a notification without buttons and run
/// `on_click` when the user clicks it. Never called when `UN_ACTIVE` is true.
pub(super) fn show_plain(
    app: &AppHandle,
    title: String,
    body: String,
    sound: Option<&'static str>,
    on_click: Box<dyn FnOnce() + Send>,
) -> Result<(), ()> {
    if UN_ACTIVE.load(Ordering::Acquire) {
        return Err(());
    }
    // The same attribution the plugin uses. Only the first call takes effect,
    // whichever of the two sends first.
    let _ = mac_notification_sys::set_application(if tauri::is_dev() {
        "com.apple.Terminal"
    } else {
        &app.config().identifier
    });
    // Cheap and idempotent; setup() normally installed it already.
    let _ = enable_foreground_presentation();
    let wait = WAITING
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |waiting| {
            (waiting < MAX_WAITING).then_some(waiting + 1)
        })
        .is_ok();
    let spawned = std::thread::Builder::new()
        .name("mailx-notification".into())
        .spawn(move || {
            let mut notification = mac_notification_sys::Notification::new();
            notification.title(&title).message(&body).maybe_sound(sound);
            if wait {
                notification.wait_for_click(true);
            } else {
                notification.asynchronous(true);
            }
            let response = notification.send();
            if wait {
                WAITING.fetch_sub(1, Ordering::SeqCst);
            }
            if matches!(
                response,
                Ok(mac_notification_sys::NotificationResponse::Click)
            ) {
                on_click();
            }
        });
    if spawned.is_err() {
        if wait {
            WAITING.fetch_sub(1, Ordering::SeqCst);
        }
        return Err(());
    }
    Ok(())
}

fn button_action(kind: &CodeNotificationKind) -> &'static str {
    match kind {
        CodeNotificationKind::Copy => COPY_ACTION,
        CodeNotificationKind::Undo => UNDO_ACTION,
    }
}

fn mail_action_id(action: NotificationAction) -> &'static str {
    match action {
        NotificationAction::Star => MAIL_STAR_ACTION,
        NotificationAction::Read => MAIL_READ_ACTION,
        NotificationAction::Archive => MAIL_ARCHIVE_ACTION,
        NotificationAction::Delete => MAIL_DELETE_ACTION,
    }
}

fn mail_action_slug(action: NotificationAction) -> &'static str {
    match action {
        NotificationAction::Star => "star",
        NotificationAction::Read => "read",
        NotificationAction::Archive => "archive",
        NotificationAction::Delete => "delete",
    }
}

fn code_category_id(kind: CodeNotificationKind, locale: SupportedLocale) -> String {
    let kind_slug = match kind {
        CodeNotificationKind::Copy => "copy",
        CodeNotificationKind::Undo => "undo",
    };
    format!("{CODE_CATEGORY_PREFIX}{kind_slug}.{}", locale.as_tag())
}

fn reminder_category_id(kind: ReminderKind, locale: SupportedLocale) -> String {
    let kind_slug = match kind {
        ReminderKind::Snooze => "snooze",
        ReminderKind::WatchReply => "watch_reply",
    };
    format!("mailx.reminder.{kind_slug}.{}", locale.as_tag())
}

fn canonical_mail_actions(actions: &[NotificationAction]) -> Vec<NotificationAction> {
    NotificationAction::ALL
        .into_iter()
        .filter(|candidate| actions.contains(candidate))
        .collect()
}

fn mail_category_id(actions: &[NotificationAction], locale: SupportedLocale) -> Option<String> {
    let canonical = canonical_mail_actions(actions);
    if canonical.is_empty() {
        return None;
    }
    let slug = canonical
        .into_iter()
        .map(mail_action_slug)
        .collect::<Vec<_>>()
        .join("-");
    Some(format!("mailx.mail.{slug}.{}", locale.as_tag()))
}

fn build_all_category_specs() -> Vec<CategorySpec> {
    let mut specs = Vec::new();
    for locale in SupportedLocale::ALL {
        specs.push(CategorySpec {
            id: code_category_id(CodeNotificationKind::Copy, locale),
            actions: vec![ActionSpec {
                id: COPY_ACTION,
                title: locale.copy_verification_code(),
                destructive: false,
            }],
        });
        specs.push(CategorySpec {
            id: code_category_id(CodeNotificationKind::Undo, locale),
            actions: vec![ActionSpec {
                id: UNDO_ACTION,
                title: locale.code_undo(),
                destructive: false,
            }],
        });
        specs.push(CategorySpec {
            id: reminder_category_id(ReminderKind::Snooze, locale),
            actions: vec![
                ActionSpec {
                    id: REMINDER_SNOOZE_ACTION,
                    title: locale.action_snooze_1h(),
                    destructive: false,
                },
                ActionSpec {
                    id: REMINDER_DISMISS_ACTION,
                    title: locale.action_dismiss_reminder(),
                    destructive: false,
                },
            ],
        });
        specs.push(CategorySpec {
            id: reminder_category_id(ReminderKind::WatchReply, locale),
            actions: vec![
                ActionSpec {
                    id: REMINDER_SNOOZE_ACTION,
                    title: locale.action_snooze_1h(),
                    destructive: false,
                },
                ActionSpec {
                    id: REMINDER_DISMISS_ACTION,
                    title: locale.action_end_watch(),
                    destructive: false,
                },
            ],
        });

        let subset_count = 1usize << NotificationAction::ALL.len();
        for mask in 1..subset_count {
            let subset: Vec<NotificationAction> = NotificationAction::ALL
                .into_iter()
                .enumerate()
                .filter(|(idx, _)| (mask & (1usize << idx)) != 0)
                .map(|(_, action)| action)
                .collect();
            let id = mail_category_id(&subset, locale).expect("non-empty subset");
            let actions = subset
                .into_iter()
                .map(|action| ActionSpec {
                    id: mail_action_id(action),
                    title: locale.notification_action(action),
                    destructive: action == NotificationAction::Delete,
                })
                .collect();
            specs.push(CategorySpec { id, actions });
        }
    }
    specs
}

fn is_valid_app_bundle_paths(bundle_path: &Path, has_bundle_id: bool, exe_path: &Path) -> bool {
    if !has_bundle_id {
        return false;
    }
    if !bundle_path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        return false;
    }
    if !bundle_path.join("Contents").join("Info.plist").is_file() {
        return false;
    }
    let macos_dir = bundle_path.join("Contents").join("MacOS");
    let canonical_dir = std::fs::canonicalize(&macos_dir).unwrap_or(macos_dir);
    let canonical_exe = std::fs::canonicalize(exe_path).unwrap_or_else(|_| exe_path.to_path_buf());
    canonical_exe.starts_with(&canonical_dir)
}

fn action(identifier: &str, token: Option<&str>) -> Option<CodeAction> {
    let token = token.filter(|token| !token.is_empty())?;
    match identifier {
        COPY_ACTION => Some(CodeAction::Copy(token.to_owned())),
        UNDO_ACTION => Some(CodeAction::Undo(token.to_owned())),
        MAIL_STAR_ACTION => Some(CodeAction::Mail {
            token: token.to_owned(),
            action: NotificationAction::Star,
        }),
        MAIL_READ_ACTION => Some(CodeAction::Mail {
            token: token.to_owned(),
            action: NotificationAction::Read,
        }),
        MAIL_ARCHIVE_ACTION => Some(CodeAction::Mail {
            token: token.to_owned(),
            action: NotificationAction::Archive,
        }),
        MAIL_DELETE_ACTION => Some(CodeAction::Mail {
            token: token.to_owned(),
            action: NotificationAction::Delete,
        }),
        REMINDER_SNOOZE_ACTION => Some(CodeAction::ReminderSnooze(token.to_owned())),
        REMINDER_DISMISS_ACTION => Some(CodeAction::ReminderDismiss(token.to_owned())),
        "tap" => Some(CodeAction::Open(token.to_owned())),
        _ => None,
    }
}

#[allow(unsafe_code)]
mod un_backend {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::PathBuf;
    use std::ptr::NonNull;
    use std::sync::{Arc, atomic::Ordering, mpsc};
    use std::time::Duration;

    use block2::{DynBlock, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, ProtocolObject};
    use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, exception, msg_send};
    use objc2_foundation::{
        NSArray, NSBundle, NSError, NSObject, NSObjectProtocol, NSOperatingSystemVersion,
        NSProcessInfo, NSSet, NSString,
    };
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNAuthorizationStatus, UNErrorCode, UNMutableNotificationContent,
        UNNotification, UNNotificationAction, UNNotificationActionOptions, UNNotificationCategory,
        UNNotificationCategoryOptions, UNNotificationDefaultActionIdentifier,
        UNNotificationDismissActionIdentifier, UNNotificationPresentationOptionNone,
        UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
        UNNotificationSetting, UNNotificationSettings, UNNotificationSound,
        UNUserNotificationCenter, UNUserNotificationCenterDelegate,
    };

    use super::{
        ALERT_DISABLED, AUTH_ALLOWED, AUTH_DENIED, AUTH_NOT_DETERMINED, AUTH_STATUS, AUTH_UNKNOWN,
        CODE_CATEGORY_PREFIX, CodeActionHandler, RequestSpec, TokenCheck, ValidityCheck, action,
        build_all_category_specs, is_valid_app_bundle_paths,
    };

    const UNDO_CONFIRM_TIMEOUT: Duration = Duration::from_millis(500);

    pub(super) type HeldDelegate = Retained<MailXUserNotificationDelegate>;

    pub(super) struct DelegateIvars {
        handler: CodeActionHandler,
    }

    define_class!(
        // SAFETY:
        // - `NSObject` has no subclassing requirements.
        // - `MailXUserNotificationDelegate` does not implement `Drop`.
        #[unsafe(super(NSObject))]
        #[name = "MailXUserNotificationDelegate"]
        #[ivars = DelegateIvars]
        pub(super) struct MailXUserNotificationDelegate;

        unsafe impl NSObjectProtocol for MailXUserNotificationDelegate {}

        unsafe impl UNUserNotificationCenterDelegate for MailXUserNotificationDelegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                notification: &UNNotification,
                completion_handler: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                let options = catch_unwind(AssertUnwindSafe(|| {
                    let mut opts = UNNotificationPresentationOptions::Banner
                        | UNNotificationPresentationOptions::List;
                    if notification.request().content().sound().is_some() {
                        opts |= UNNotificationPresentationOptions::Sound;
                    }
                    opts
                }))
                .unwrap_or(UNNotificationPresentationOptionNone);
                completion_handler.call((options,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive_response(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                completion_handler: &DynBlock<dyn Fn()>,
            ) {
                let parsed = catch_unwind(AssertUnwindSafe(|| {
                    let raw_action = response.actionIdentifier();
                    // SAFETY: Extern static `NSString * const` symbols provided by
                    // `UserNotifications.framework`.
                    let default_id = unsafe { UNNotificationDefaultActionIdentifier };
                    let dismiss_id = unsafe { UNNotificationDismissActionIdentifier };
                    let mapped_id = if raw_action.isEqualToString(default_id) {
                        "tap".to_owned()
                    } else if raw_action.isEqualToString(dismiss_id) {
                        "dismiss".to_owned()
                    } else {
                        raw_action.to_string()
                    };
                    let token = response.notification().request().identifier().to_string();
                    action(&mapped_id, Some(&token))
                }))
                .ok()
                .flatten();

                // Always invoke the system completion handler before running
                // Rust dispatch, and never allow panics across Objective-C FFI.
                completion_handler.call(());

                if let Some(code_action) = parsed {
                    let _ = catch_unwind(AssertUnwindSafe(|| {
                        (self.ivars().handler)(code_action);
                    }));
                }
            }
        }
    );

    impl MailXUserNotificationDelegate {
        fn new(handler: CodeActionHandler) -> Retained<Self> {
            let this = Self::alloc().set_ivars(DelegateIvars { handler });
            // SAFETY: Standard designated `-[NSObject init]`.
            unsafe { msg_send![super(this), init] }
        }
    }

    fn is_macos_11_or_newer() -> bool {
        NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
            majorVersion: 11,
            minorVersion: 0,
            patchVersion: 0,
        })
    }

    fn has_valid_app_bundle() -> bool {
        let bundle = NSBundle::mainBundle();
        let bundle_path = PathBuf::from(bundle.bundlePath().to_string());
        let has_bundle_id = bundle
            .bundleIdentifier()
            .is_some_and(|id| !id.to_string().is_empty());
        let Ok(exe_path) = std::env::current_exe() else {
            return false;
        };
        is_valid_app_bundle_paths(&bundle_path, has_bundle_id, &exe_path)
    }

    fn map_auth_status(status: UNAuthorizationStatus) -> u8 {
        match status {
            UNAuthorizationStatus::NotDetermined => AUTH_NOT_DETERMINED,
            UNAuthorizationStatus::Denied => AUTH_DENIED,
            UNAuthorizationStatus::Authorized
            | UNAuthorizationStatus::Provisional
            | UNAuthorizationStatus::Ephemeral => AUTH_ALLOWED,
            _ => AUTH_UNKNOWN,
        }
    }

    fn record_settings(status: UNAuthorizationStatus, alert: UNNotificationSetting) -> u8 {
        let mapped = map_auth_status(status);
        AUTH_STATUS.store(mapped, Ordering::Release);
        ALERT_DISABLED.store(alert == UNNotificationSetting::Disabled, Ordering::Release);
        mapped
    }

    fn auth_options() -> UNAuthorizationOptions {
        UNAuthorizationOptions::Alert
            | UNAuthorizationOptions::Sound
            | UNAuthorizationOptions::Badge
    }

    fn build_un_categories() -> Retained<NSSet<UNNotificationCategory>> {
        let empty_intents: Retained<NSArray<NSString>> = NSArray::from_slice(&[]);
        let categories: Vec<Retained<UNNotificationCategory>> = build_all_category_specs()
            .into_iter()
            .map(|spec| {
                let actions: Vec<Retained<UNNotificationAction>> = spec
                    .actions
                    .into_iter()
                    .map(|act| {
                        let options = if act.destructive {
                            UNNotificationActionOptions::Destructive
                        } else {
                            UNNotificationActionOptions::empty()
                        };
                        UNNotificationAction::actionWithIdentifier_title_options(
                            &NSString::from_str(act.id),
                            &NSString::from_str(&act.title),
                            options,
                        )
                    })
                    .collect();
                let actions_array = NSArray::from_retained_slice(&actions);
                UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                    &NSString::from_str(&spec.id),
                    &actions_array,
                    &empty_intents,
                    UNNotificationCategoryOptions::empty(),
                )
            })
            .collect();
        NSSet::from_retained_slice(&categories)
    }

    fn build_request(spec: &RequestSpec) -> Retained<UNNotificationRequest> {
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&spec.title));
        if !spec.body.is_empty() {
            content.setBody(&NSString::from_str(&spec.body));
        }
        if let Some(category_id) = &spec.category_id {
            content.setCategoryIdentifier(&NSString::from_str(category_id));
        }
        if spec.play_default_sound {
            let sound = UNNotificationSound::defaultSound();
            content.setSound(Some(&sound));
        } else {
            content.setSound(None);
        }
        UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&spec.token),
            &content,
            None,
        )
    }

    fn add_request_async(center: &UNUserNotificationCenter, spec: &RequestSpec) {
        let request = build_request(spec);
        let on_rejected = spec.on_rejected.clone();
        let completion = RcBlock::new(move |error: *mut NSError| {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                if !error.is_null() {
                    // SAFETY: Non-null `NSError *` supplied by `UserNotifications` for the
                    // duration of the completion handler.
                    let code = unsafe { &*error }.code();
                    if code == UNErrorCode::NotificationsNotAllowed.0 {
                        AUTH_STATUS.store(AUTH_DENIED, Ordering::Release);
                    }
                    if let Some(on_rejected) = &on_rejected {
                        on_rejected();
                    }
                } else {
                    AUTH_STATUS.store(AUTH_ALLOWED, Ordering::Release);
                }
            }));
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&completion));
    }

    fn refresh_settings_async(center: &UNUserNotificationCenter) {
        let completion = RcBlock::new(move |settings_ptr: NonNull<UNNotificationSettings>| {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                // SAFETY: Valid `UNNotificationSettings` pointer for this callback.
                let settings = unsafe { settings_ptr.as_ref() };
                record_settings(settings.authorizationStatus(), settings.alertSetting());
            }));
        });
        center.getNotificationSettingsWithCompletionHandler(&completion);
    }

    fn cleanup_stale_code_notifications(
        center: &UNUserNotificationCenter,
        is_live_code_token: TokenCheck,
    ) {
        let completion =
            RcBlock::new(move |notifications_ptr: NonNull<NSArray<UNNotification>>| {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    // SAFETY: Valid `NSArray<UNNotification>` for the duration of this callback.
                    let notifications = unsafe { notifications_ptr.as_ref() };
                    let count = notifications.count();
                    let mut stale = Vec::new();
                    for idx in 0..count {
                        let item = notifications.objectAtIndex(idx);
                        let request = item.request();
                        let category = request.content().categoryIdentifier().to_string();
                        if category.starts_with(CODE_CATEGORY_PREFIX) {
                            let id = request.identifier().to_string();
                            if !id.is_empty() && !is_live_code_token(&id) {
                                stale.push(id);
                            }
                        }
                    }
                    if !stale.is_empty() {
                        remove_pending_and_delivered(&stale);
                    }
                }));
            });
        center.getDeliveredNotificationsWithCompletionHandler(&completion);
    }

    pub(super) fn try_setup(
        handler: CodeActionHandler,
        is_live_code_token: TokenCheck,
    ) -> Option<HeldDelegate> {
        if !is_macos_11_or_newer() || !has_valid_app_bundle() {
            return None;
        }
        // Guard against any Objective-C `NSInternalInconsistencyException` from
        // broken LaunchServices registration or damaged bundles.
        let center = exception::catch(AssertUnwindSafe(
            UNUserNotificationCenter::currentNotificationCenter,
        ))
        .ok()?;
        let delegate = MailXUserNotificationDelegate::new(handler);
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        let categories = build_un_categories();
        center.setNotificationCategories(&categories);
        refresh_settings_async(&center);
        cleanup_stale_code_notifications(&center, is_live_code_token);
        Some(delegate)
    }

    pub(super) fn refresh_settings_blocking(timeout: Duration) {
        if MainThreadMarker::new().is_some() {
            let center = UNUserNotificationCenter::currentNotificationCenter();
            refresh_settings_async(&center);
            return;
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let (tx, rx) = mpsc::channel::<()>();
        let completion = RcBlock::new(move |settings_ptr: NonNull<UNNotificationSettings>| {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                // SAFETY: Valid `UNNotificationSettings` pointer for this callback.
                let settings = unsafe { settings_ptr.as_ref() };
                record_settings(settings.authorizationStatus(), settings.alertSetting());
                let _ = tx.send(());
            }));
        });
        center.getNotificationSettingsWithCompletionHandler(&completion);
        let _ = rx.recv_timeout(timeout);
    }

    /// Submit a mail, verification-code copy, or due-reminder notification
    /// without blocking the caller (and therefore without holding
    /// `AccountNotifications`'s retirement mutex across XPC waits).
    pub(super) fn submit_async(spec: RequestSpec, still_valid: ValidityCheck) -> Result<(), ()> {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        match AUTH_STATUS.load(Ordering::Acquire) {
            AUTH_ALLOWED => {
                add_request_async(&center, &spec);
                Ok(())
            }
            AUTH_DENIED => {
                // Refresh asynchronously so re-enabling MailX in System Settings
                // takes effect on subsequent notifications.
                refresh_settings_async(&center);
                Err(())
            }
            _ => {
                // Capture only `Send + Sync` plain Rust values inside ObjC
                // completion blocks; never move `Retained<UN*>` across threads.
                let spec = Arc::new(spec);
                let completion = RcBlock::new(
                    move |settings_ptr: NonNull<UNNotificationSettings>| {
                        let _ = catch_unwind(AssertUnwindSafe(|| {
                            // SAFETY: Valid `UNNotificationSettings` pointer for this callback.
                            let settings = unsafe { settings_ptr.as_ref() };
                            let mapped = record_settings(
                                settings.authorizationStatus(),
                                settings.alertSetting(),
                            );
                            match mapped {
                                AUTH_ALLOWED => {
                                    if still_valid() {
                                        let center =
                                            UNUserNotificationCenter::currentNotificationCenter();
                                        add_request_async(&center, &spec);
                                    } else if let Some(on_rejected) = &spec.on_rejected {
                                        on_rejected();
                                    }
                                }
                                AUTH_NOT_DETERMINED => {
                                    let spec_inner = Arc::clone(&spec);
                                    let still_valid_inner = Arc::clone(&still_valid);
                                    let auth_completion = RcBlock::new(
                                        move |granted: Bool, _err: *mut NSError| {
                                            let _ = catch_unwind(AssertUnwindSafe(|| {
                                                let center =
                                                    UNUserNotificationCenter::currentNotificationCenter();
                                                if granted.as_bool() {
                                                    AUTH_STATUS
                                                        .store(AUTH_ALLOWED, Ordering::Release);
                                                    refresh_settings_async(&center);
                                                    if still_valid_inner() {
                                                        add_request_async(&center, &spec_inner);
                                                    } else if let Some(on_rejected) =
                                                        &spec_inner.on_rejected
                                                    {
                                                        on_rejected();
                                                    }
                                                } else {
                                                    AUTH_STATUS
                                                        .store(AUTH_DENIED, Ordering::Release);
                                                    if let Some(on_rejected) =
                                                        &spec_inner.on_rejected
                                                    {
                                                        on_rejected();
                                                    }
                                                }
                                            }));
                                        },
                                    );
                                    let center =
                                        UNUserNotificationCenter::currentNotificationCenter();
                                    center.requestAuthorizationWithOptions_completionHandler(
                                        auth_options(),
                                        &auth_completion,
                                    );
                                }
                                _ => {
                                    if let Some(on_rejected) = &spec.on_rejected {
                                        on_rejected();
                                    }
                                }
                            }
                        }));
                    },
                );
                center.getNotificationSettingsWithCompletionHandler(&completion);
                Ok(())
            }
        }
    }

    /// Submit a 5-second Undo notification and confirm XPC acceptance within a
    /// bounded timeout so `offer_undo` can safely roll back deletion if macOS
    /// rejected or hid notifications.
    pub(super) fn submit_undo_confirmed(spec: RequestSpec) -> Result<(), ()> {
        let on_main = MainThreadMarker::new().is_some();
        if !on_main {
            // Re-read live settings so mid-session changes to MailX's alert
            // style in System Settings are caught before offering Undo.
            refresh_settings_blocking(Duration::from_millis(150));
        }
        if AUTH_STATUS.load(Ordering::Acquire) != AUTH_ALLOWED
            || ALERT_DISABLED.load(Ordering::Acquire)
        {
            return Err(());
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        if on_main {
            add_request_async(&center, &spec);
            return Ok(());
        }
        let request = build_request(&spec);
        let token_cleanup = spec.token.clone();
        let (tx, rx) = mpsc::channel::<bool>();
        let completion = RcBlock::new(move |error: *mut NSError| {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                if !error.is_null() {
                    // SAFETY: Non-null `NSError *` valid for this completion call.
                    let code = unsafe { &*error }.code();
                    if code == UNErrorCode::NotificationsNotAllowed.0 {
                        AUTH_STATUS.store(AUTH_DENIED, Ordering::Release);
                    }
                    let _ = tx.send(false);
                } else if tx.send(true).is_err() {
                    // The caller already timed out and rolled back deletion;
                    // pull the late notification so a dead Undo button never stays.
                    remove_pending_and_delivered(std::slice::from_ref(&token_cleanup));
                }
            }));
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&completion));
        match rx.recv_timeout(UNDO_CONFIRM_TIMEOUT) {
            Ok(true) => Ok(()),
            _ => {
                // Ensure a late XPC delivery after timeout cannot surface an
                // Undo button for an already-restored deletion batch.
                remove_pending_and_delivered(std::slice::from_ref(&spec.token));
                Err(())
            }
        }
    }

    pub(super) fn remove_pending_and_delivered(tokens: &[String]) {
        if tokens.is_empty() {
            return;
        }
        let ids: Vec<Retained<NSString>> = tokens
            .iter()
            .filter(|token| !token.is_empty())
            .map(|token| NSString::from_str(token))
            .collect();
        if ids.is_empty() {
            return;
        }
        let array = NSArray::from_retained_slice(&ids);
        let center = UNUserNotificationCenter::currentNotificationCenter();
        center.removePendingNotificationRequestsWithIdentifiers(&array);
        center.removeDeliveredNotificationsWithIdentifiers(&array);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_native_delegate_is_told_to_present_while_the_app_is_in_front() {
        assert!(enable_foreground_presentation());
        // Idempotent: the second call finds the method already installed.
        assert!(enable_foreground_presentation());
    }

    #[test]
    fn copy_undo_mail_reminder_and_body_taps_are_routed_as_distinct_actions() {
        assert!(matches!(
            action(COPY_ACTION, Some("opaque-token")),
            Some(CodeAction::Copy(token)) if token == "opaque-token"
        ));
        assert!(matches!(
            action(UNDO_ACTION, Some("opaque-token")),
            Some(CodeAction::Undo(token)) if token == "opaque-token"
        ));
        for (id, expected) in [
            (MAIL_STAR_ACTION, NotificationAction::Star),
            (MAIL_READ_ACTION, NotificationAction::Read),
            (MAIL_ARCHIVE_ACTION, NotificationAction::Archive),
            (MAIL_DELETE_ACTION, NotificationAction::Delete),
        ] {
            assert!(matches!(
                action(id, Some("opaque-token")),
                Some(CodeAction::Mail { token, action: parsed })
                    if token == "opaque-token" && parsed == expected
            ));
        }
        assert!(matches!(
            action(REMINDER_SNOOZE_ACTION, Some("opaque-token")),
            Some(CodeAction::ReminderSnooze(token)) if token == "opaque-token"
        ));
        assert!(matches!(
            action(REMINDER_DISMISS_ACTION, Some("opaque-token")),
            Some(CodeAction::ReminderDismiss(token)) if token == "opaque-token"
        ));
        assert!(matches!(
            action("tap", Some("opaque-token")),
            Some(CodeAction::Open(token)) if token == "opaque-token"
        ));
        assert_eq!(button_action(&CodeNotificationKind::Copy), COPY_ACTION);
        assert_eq!(button_action(&CodeNotificationKind::Undo), UNDO_ACTION);
    }

    #[test]
    fn other_notifications_and_dismissals_never_trigger_actions() {
        for identifier in [
            "tap",
            COPY_ACTION,
            UNDO_ACTION,
            MAIL_STAR_ACTION,
            MAIL_READ_ACTION,
            MAIL_ARCHIVE_ACTION,
            MAIL_DELETE_ACTION,
            REMINDER_SNOOZE_ACTION,
            REMINDER_DISMISS_ACTION,
            "dismiss",
            "unknown",
        ] {
            assert!(action(identifier, None).is_none());
            assert!(action(identifier, Some("")).is_none());
        }
        assert!(action("dismiss", Some("opaque-token")).is_none());
        assert!(action("unknown", Some("opaque-token")).is_none());
    }

    #[test]
    fn pre_registered_categories_cover_every_locale_and_normalized_mail_subset() {
        let specs = build_all_category_specs();
        // Per locale: copy (1) + undo (1) + reminders (2) + non-empty mail subsets (15) = 19.
        assert_eq!(specs.len(), 19 * SupportedLocale::ALL.len());
        let ids: std::collections::HashSet<&str> =
            specs.iter().map(|spec| spec.id.as_str()).collect();
        assert_eq!(ids.len(), specs.len());

        for locale in SupportedLocale::ALL {
            assert!(mail_category_id(&[], locale).is_none());
            // Reversed and duplicated inputs normalize to the canonical category ID.
            let messy = mail_category_id(
                &[
                    NotificationAction::Delete,
                    NotificationAction::Star,
                    NotificationAction::Delete,
                ],
                locale,
            )
            .unwrap();
            let canonical = mail_category_id(
                &[NotificationAction::Star, NotificationAction::Delete],
                locale,
            )
            .unwrap();
            assert_eq!(messy, canonical);
            assert!(ids.contains(canonical.as_str()));

            // Verification-code notifications always stay single-button.
            let copy_spec = specs
                .iter()
                .find(|spec| spec.id == code_category_id(CodeNotificationKind::Copy, locale))
                .unwrap();
            assert_eq!(copy_spec.actions.len(), 1);
            assert_eq!(copy_spec.actions[0].id, COPY_ACTION);
            assert!(!copy_spec.actions[0].destructive);

            // Only Delete carries the destructive flag.
            let all_mail = specs
                .iter()
                .find(|spec| spec.id == mail_category_id(&NotificationAction::ALL, locale).unwrap())
                .unwrap();
            assert_eq!(all_mail.actions.len(), 4);
            for act in &all_mail.actions {
                assert_eq!(act.destructive, act.id == MAIL_DELETE_ACTION);
            }

            // Reminders expose Snooze 1h and Dismiss/End-watch.
            for kind in [ReminderKind::Snooze, ReminderKind::WatchReply] {
                let rem = specs
                    .iter()
                    .find(|spec| spec.id == reminder_category_id(kind, locale))
                    .unwrap();
                assert_eq!(rem.actions.len(), 2);
                assert_eq!(rem.actions[0].id, REMINDER_SNOOZE_ACTION);
                assert_eq!(rem.actions[1].id, REMINDER_DISMISS_ACTION);
            }
        }
    }

    #[test]
    fn app_bundle_detection_accepts_only_valid_packaged_apps() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("MailX.app");
        let macos = app.join("Contents").join("MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("mailx-desktop");
        std::fs::write(&exe, b"").unwrap();

        // Missing Info.plist -> rejected.
        assert!(!is_valid_app_bundle_paths(&app, true, &exe));

        let plist = app.join("Contents").join("Info.plist");
        std::fs::write(&plist, b"<plist/>").unwrap();

        // Valid packaged bundle -> accepted.
        assert!(is_valid_app_bundle_paths(&app, true, &exe));
        // Missing bundle identifier -> rejected.
        assert!(!is_valid_app_bundle_paths(&app, false, &exe));

        // Executable outside Contents/MacOS -> rejected.
        let outside_exe = root.path().join("mailx-desktop");
        std::fs::write(&outside_exe, b"").unwrap();
        assert!(!is_valid_app_bundle_paths(&app, true, &outside_exe));

        // Unbundled target/debug directory -> rejected.
        let debug_dir = root.path().join("target").join("debug");
        std::fs::create_dir_all(&debug_dir).unwrap();
        let debug_exe = debug_dir.join("mailx-desktop");
        std::fs::write(&debug_exe, b"").unwrap();
        assert!(!is_valid_app_bundle_paths(&debug_dir, true, &debug_exe));

        // remove_delivered and refresh_auth_status_blocking are safe no-ops in
        // unbundled cargo tests (UN_ACTIVE stays false).
        assert!(!UN_ACTIVE.load(Ordering::Acquire));
        remove_delivered(&["a6406420-2448-4a63-baa1-074e7c66c04b".into()]);
        refresh_auth_status_blocking(Duration::from_millis(10));
    }
}
