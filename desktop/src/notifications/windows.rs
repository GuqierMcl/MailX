//! Windows toasts that report clicks: verification-code toasts with their
//! buttons, and ordinary toasts whose body opens MailX.
//!
//! Protocol activation is used for both the banner and Notification Center.
//! The ordinary plugin's in-process Activated receiver ends at banner timeout,
//! so keeping that receiver alive is not a substitute for this activation path.
//! Windows launches our registered executable with an opaque action URI; Tauri's
//! single-instance callback forwards it to the running process. A cold launch
//! for copy or undo exits quietly because the parent keeps action tokens only
//! for this launch; a cold launch for open starts MailX normally.

use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use mailx_core::NotificationAction;
use tauri::{AppHandle, Manager};
use uuid::Uuid;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::{DateTime, IReference, PropertyValue},
    UI::Notifications::{ToastNotification, ToastNotificationManager},
    core::{HSTRING, Interface, h},
};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

use super::{CodeAction, CodeActionHandler, CodeNotification, CodeNotificationKind};

const ACTION_ARGUMENT: &str = "--mailx-notification-action";
const GROUP: &str = "mailx-verification-codes";
const UNDO_GROUP: &str = "mailx-verification-code-undo";
/// Ordinary notifications: new mail, send results and the settings sample.
const MAIL_GROUP: &str = "mailx-mail";
const NOTIFICATION_ICON_DARK_FILE: &str = "notification-icon.png";
const NOTIFICATION_ICON_LIGHT_FILE: &str = "notification-icon-light.png";

fn notification_icon_spec(icon: mailx_core::AppIcon) -> (&'static str, &'static [u8]) {
    match crate::app_icon::normalize(icon) {
        mailx_core::AppIcon::Light => (
            NOTIFICATION_ICON_LIGHT_FILE,
            crate::app_icon::icon_256_png(mailx_core::AppIcon::Light),
        ),
        mailx_core::AppIcon::Dark | mailx_core::AppIcon::Invalid => (
            NOTIFICATION_ICON_DARK_FILE,
            crate::app_icon::icon_256_png(mailx_core::AppIcon::Dark),
        ),
    }
}

struct Native {
    scheme: String,
    app_id: HSTRING,
    handler: CodeActionHandler,
}

/// Install the per-user protocol handler for this exact application identifier.
/// Isolated development builds use their own identifier and cannot replace the
/// installed application's handler. No elevation or external process is used.
pub(super) fn setup(app: &AppHandle, handler: CodeActionHandler) -> Result<(), ()> {
    if crate::storage_location::PORTABLE_BUILD {
        // Portable builds must never write HKCU protocol or AUMID keys; return
        // Err so `notifications` cleanly uses its in-process plugin fallback.
        return Err(());
    }
    let identifier = &app.config().identifier;
    let scheme = scheme(identifier).ok_or(())?;
    let executable = std::env::current_exe().map_err(|_| ())?;
    let command = registration_command(&executable).ok_or(())?;
    let classes = RegKey::predef(HKEY_CURRENT_USER);
    let (protocol, _) = classes
        .create_subkey(format!(r"Software\Classes\{scheme}"))
        .map_err(|_| ())?;
    protocol
        .set_value("", &"MailX notification action")
        .map_err(|_| ())?;
    protocol.set_value("URL Protocol", &"").map_err(|_| ())?;
    let (open, _) = protocol
        .create_subkey(r"shell\open\command")
        .map_err(|_| ())?;
    open.set_value("", &command).map_err(|_| ())?;

    // The installed app already has an AUMID shortcut. Register its display
    // name and icon too, so Windows shows MailX's tile next to toasts instead
    // of a blank icon (including isolated developer executables that have no
    // shortcut). Failure to write the icon leaves notifications working.
    let (identity, _) = classes
        .create_subkey(format!(r"Software\Classes\AppUserModelId\{identifier}"))
        .map_err(|_| ())?;
    identity
        .set_value(
            "DisplayName",
            &app.config().product_name.as_deref().unwrap_or("MailX"),
        )
        .map_err(|_| ())?;
    write_aumid_icon(app, &identity, crate::app_icon::current(app));

    let app_id = HSTRING::from(identifier);
    // Only this feature's group is removed. Ordinary mail notifications keep
    // their existing lifecycle. Old codes cannot regain a token after restart.
    if let Ok(history) = ToastNotificationManager::History() {
        let _ = history.RemoveGroupWithId(&HSTRING::from(GROUP), &app_id);
        let _ = history.RemoveGroupWithId(&HSTRING::from(UNDO_GROUP), &app_id);
    }
    app.manage(Native {
        scheme,
        app_id,
        handler,
    });
    Ok(())
}

/// Must run in the single-instance callback before normal window activation.
/// Recognized launch intent is consumed even for malformed/expired requests;
/// such a request must never fall through to a surprise main-window focus.
pub(crate) fn handle_launch(app: &AppHandle, args: &[String]) -> bool {
    if !is_action_launch(args) {
        return false;
    }
    if let Some(native) = app.try_state::<Native>()
        && let Some(action) = parse_launch(&native.scheme, args)
    {
        (native.handler)(action);
    }
    true
}

/// A fresh process with this intent has no live action vault. The host checks
/// this after single-instance setup and, unless it is an open request, exits
/// without creating a main window.
pub(crate) fn is_action_launch(args: &[String]) -> bool {
    args.iter().any(|arg| arg == ACTION_ARGUMENT)
}

/// Whether the launch asks to open MailX (a click on a notification body).
/// Unlike copy and undo, a fresh process can honor it by starting normally:
/// the target is gone with the old process, but the window still opens.
pub(crate) fn is_open_launch(args: &[String]) -> bool {
    let Some(index) = args.iter().position(|arg| arg == ACTION_ARGUMENT) else {
        return false;
    };
    args.len() == index + 2
        && args[index + 1]
            .split_once("://")
            .is_some_and(|(scheme, path)| {
                scheme.ends_with(".notification") && path.starts_with("open/")
            })
}

/// Remove only code notifications when preview permission is revoked or an
/// account is retired. Action authorization is still checked by the host.
pub(super) fn clear(app: &AppHandle) {
    if let Some(native) = app.try_state::<Native>()
        && let Ok(history) = ToastNotificationManager::History()
    {
        let _ = history.RemoveGroupWithId(&HSTRING::from(GROUP), &native.app_id);
    }
}

pub(super) fn show(app: &AppHandle, notification: CodeNotification) -> Result<(), ()> {
    let native = app.try_state::<Native>().ok_or(())?;
    // windows-core's factory loader handles CO_E_NOTINITIALIZED by calling
    // CoIncrementMTAUsage and retrying. These safe WinRT APIs therefore work
    // on the host's blocking worker without a hand-written unsafe COM init.
    let document = document(&native.scheme, &notification).map_err(|_| ())?;
    let toast = ToastNotification::CreateToastNotification(&document).map_err(|_| ())?;
    let group = match notification.kind {
        CodeNotificationKind::Copy => GROUP,
        CodeNotificationKind::Undo => UNDO_GROUP,
    };
    toast.SetGroup(&HSTRING::from(group)).map_err(|_| ())?;
    // Windows tags are limited to 16 characters. These are random correlation
    // tags only; action authorization always uses the complete UUID token.
    let tag = Uuid::parse_str(&notification.token)
        .map_err(|_| ())?
        .simple()
        .to_string();
    toast.SetTag(&HSTRING::from(&tag[..16])).map_err(|_| ())?;
    let expires = expiration_time(SystemTime::now(), notification.expires_in).ok_or(())?;
    let expires: IReference<DateTime> = PropertyValue::CreateDateTime(expires)
        .and_then(|value| value.cast())
        .map_err(|_| ())?;
    toast.SetExpirationTime(&expires).map_err(|_| ())?;
    ToastNotificationManager::CreateToastNotifierWithId(&native.app_id)
        .and_then(|notifier| notifier.Show(&toast))
        .map_err(|_| ())
}

fn document(scheme: &str, notification: &CodeNotification) -> windows::core::Result<XmlDocument> {
    // Tokens and scheme are validated before producing XML; message content is
    // always a text node, never XML or activation arguments.
    let open = action_uri(scheme, "open", &notification.token).ok_or_else(invalid_argument)?;
    let action = match notification.kind {
        CodeNotificationKind::Copy => "copy",
        CodeNotificationKind::Undo => "undo",
    };
    let button_uri =
        action_uri(scheme, action, &notification.token).ok_or_else(invalid_argument)?;
    let mut buttons = vec![(notification.copy_label.clone(), button_uri)];
    if matches!(notification.kind, CodeNotificationKind::Copy) {
        for (mail_action, label) in &notification.mail_actions {
            let uri = action_uri(scheme, mail_action_name(*mail_action), &notification.token)
                .ok_or_else(invalid_argument)?;
            buttons.push((label.clone(), uri));
        }
    }
    let button_refs = buttons
        .iter()
        .map(|(label, uri)| (label.as_str(), uri.as_str()))
        .collect::<Vec<_>>();
    toast_document(
        &open,
        &notification.title,
        &notification.body,
        &button_refs,
        notification.sound.is_some(),
    )
}

fn mail_action_name(action: NotificationAction) -> &'static str {
    match action {
        NotificationAction::Star => "star",
        NotificationAction::Read => "read",
        NotificationAction::Archive => "archive",
        NotificationAction::Delete => "delete",
    }
}

fn parse_mail_action(name: &str) -> Option<NotificationAction> {
    match name {
        "star" => Some(NotificationAction::Star),
        "read" => Some(NotificationAction::Read),
        "archive" => Some(NotificationAction::Archive),
        "delete" => Some(NotificationAction::Delete),
        _ => None,
    }
}

fn invalid_argument() -> windows::core::Error {
    windows::core::Error::from_hresult(windows::core::HRESULT(0x80070057_u32 as i32))
}

/// A toast whose body (and optional button) activates `launch` through the
/// registered protocol. Windows starts the registered executable with it
/// whether the toast is on screen or in Notification Center.
fn toast_document(
    launch: &str,
    title: &str,
    body: &str,
    buttons: &[(&str, &str)],
    sound: bool,
) -> windows::core::Result<XmlDocument> {
    let document = XmlDocument::new()?;
    let toast = document.CreateElement(h!("toast"))?;
    toast.SetAttribute(h!("activationType"), h!("protocol"))?;
    toast.SetAttribute(h!("launch"), &HSTRING::from(launch))?;
    let visual = document.CreateElement(h!("visual"))?;
    let binding = document.CreateElement(h!("binding"))?;
    binding.SetAttribute(h!("template"), h!("ToastGeneric"))?;
    for value in [title, body].into_iter().filter(|value| !value.is_empty()) {
        let text = document.CreateElement(h!("text"))?;
        text.AppendChild(&document.CreateTextNode(&HSTRING::from(value))?)?;
        binding.AppendChild(&text)?;
    }
    visual.AppendChild(&binding)?;
    toast.AppendChild(&visual)?;
    if !buttons.is_empty() {
        let actions = document.CreateElement(h!("actions"))?;
        for &(label, arguments) in buttons.iter().take(5) {
            let button = document.CreateElement(h!("action"))?;
            button.SetAttribute(h!("content"), &HSTRING::from(label))?;
            button.SetAttribute(h!("activationType"), h!("protocol"))?;
            button.SetAttribute(h!("arguments"), &HSTRING::from(arguments))?;
            actions.AppendChild(&button)?;
        }
        toast.AppendChild(&actions)?;
    }
    let audio = document.CreateElement(h!("audio"))?;
    if sound {
        audio.SetAttribute(h!("src"), h!("ms-winsoundevent:Notification.Default"))?;
    } else {
        audio.SetAttribute(h!("silent"), h!("true"))?;
    }
    toast.AppendChild(&audio)?;
    document.AppendChild(&toast)?;
    Ok(document)
}

/// Show an ordinary toast with optional quick-action buttons. A click comes
/// back as an `open` (or mail action) URI carrying `token`, also from
/// Notification Center, where the plugin's in-process click handler no longer
/// exists.
pub(super) fn show_plain(
    app: &AppHandle,
    title: &str,
    body: &str,
    sound: bool,
    token: &str,
    mail_actions: &[(NotificationAction, String)],
) -> Result<(), ()> {
    let native = app.try_state::<Native>().ok_or(())?;
    let open = action_uri(&native.scheme, "open", token).ok_or(())?;
    let mut buttons = Vec::with_capacity(mail_actions.len());
    for (action, label) in mail_actions {
        let uri = action_uri(&native.scheme, mail_action_name(*action), token).ok_or(())?;
        buttons.push((label.clone(), uri));
    }
    let button_refs = buttons
        .iter()
        .map(|(label, uri)| (label.as_str(), uri.as_str()))
        .collect::<Vec<_>>();
    let document = toast_document(&open, title, body, &button_refs, sound).map_err(|_| ())?;
    let toast = ToastNotification::CreateToastNotification(&document).map_err(|_| ())?;
    toast.SetGroup(&HSTRING::from(MAIL_GROUP)).map_err(|_| ())?;
    ToastNotificationManager::CreateToastNotifierWithId(&native.app_id)
        .and_then(|notifier| notifier.Show(&toast))
        .map_err(|_| ())
}

/// Show a due reminder toast with quick-action buttons (`reminder_snooze`, `reminder_dismiss`).
pub(super) fn show_reminder(
    app: &AppHandle,
    title: &str,
    body: &str,
    sound: bool,
    token: &str,
    reminder_actions: &[(&str, String)],
) -> Result<(), ()> {
    let native = app.try_state::<Native>().ok_or(())?;
    let open = action_uri(&native.scheme, "open", token).ok_or(())?;
    let mut buttons = Vec::with_capacity(reminder_actions.len());
    for (action_name, label) in reminder_actions {
        let uri = action_uri(&native.scheme, action_name, token).ok_or(())?;
        buttons.push((label.clone(), uri));
    }
    let button_refs = buttons
        .iter()
        .map(|(label, uri)| (label.as_str(), uri.as_str()))
        .collect::<Vec<_>>();
    let document = toast_document(&open, title, body, &button_refs, sound).map_err(|_| ())?;
    let toast = ToastNotification::CreateToastNotification(&document).map_err(|_| ())?;
    toast.SetGroup(&HSTRING::from(MAIL_GROUP)).map_err(|_| ())?;
    ToastNotificationManager::CreateToastNotifierWithId(&native.app_id)
        .and_then(|notifier| notifier.Show(&toast))
        .map_err(|_| ())
}

fn write_aumid_icon(app: &AppHandle, identity: &RegKey, icon: mailx_core::AppIcon) {
    let (file_name, bytes) = notification_icon_spec(icon);
    if let Ok(local_data_dir) = app.path().app_local_data_dir()
        && let Some(icon_path) = ensure_notification_icon(&local_data_dir, file_name, bytes)
    {
        let _ = identity.set_value("IconUri", &icon_path);
        let _ = identity.set_value("IconBackgroundColor", &"0");
    }
}

/// Updates the per-user AppUserModelId notification icon file and registry URI
/// when the user switches between the Dark and Light app icons.
pub(crate) fn update_app_icon(app: &AppHandle, icon: mailx_core::AppIcon) {
    if crate::storage_location::PORTABLE_BUILD {
        return;
    }
    let identifier = &app.config().identifier;
    let classes = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok((identity, _)) =
        classes.create_subkey(format!(r"Software\Classes\AppUserModelId\{identifier}"))
    {
        write_aumid_icon(app, &identity, icon);
    }
}

fn ensure_notification_icon(dir: &Path, file_name: &str, icon_bytes: &[u8]) -> Option<String> {
    fs::create_dir_all(dir).ok()?;
    let target = dir.join(file_name);
    if fs::read(&target).ok().as_deref() != Some(icon_bytes) {
        let temp = dir.join(format!("{file_name}.{}.tmp", Uuid::new_v4()));
        if fs::write(&temp, icon_bytes).is_err() {
            let _ = fs::remove_file(&temp);
            return None;
        }
        if fs::rename(&temp, &target).is_err() {
            let _ = fs::remove_file(&temp);
            return None;
        }
    }
    let path = dunce::simplified(&target).to_str()?;
    (!path.is_empty() && !path.contains(['\r', '\n'])).then(|| path.to_owned())
}

fn scheme(identifier: &str) -> Option<String> {
    let mut chars = identifier.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    {
        return None;
    }
    Some(format!("{}.notification", identifier.to_ascii_lowercase()))
}

fn registration_command(executable: &Path) -> Option<String> {
    let path = executable.to_str()?;
    if path.is_empty() || path.contains(['"', '\r', '\n']) {
        return None;
    }
    Some(format!("\"{path}\" {ACTION_ARGUMENT} \"%1\""))
}

fn action_uri(scheme: &str, action: &str, token: &str) -> Option<String> {
    if !matches!(
        action,
        "copy"
            | "open"
            | "undo"
            | "star"
            | "read"
            | "archive"
            | "delete"
            | "reminder_snooze"
            | "reminder_dismiss"
    ) || Uuid::parse_str(token).ok()?.hyphenated().to_string() != token
    {
        return None;
    }
    Some(format!("{scheme}://{action}/{token}"))
}

fn parse_launch(scheme: &str, args: &[String]) -> Option<CodeAction> {
    let index = args.iter().position(|arg| arg == ACTION_ARGUMENT)?;
    if args.len() != index + 2 {
        return None;
    }
    let path = args[index + 1].strip_prefix(&format!("{scheme}://"))?;
    let (action, token) = path.split_once('/')?;
    action_uri(scheme, action, token)?;
    if let Some(mail_action) = parse_mail_action(action) {
        return Some(CodeAction::Mail {
            token: token.to_owned(),
            action: mail_action,
        });
    }
    match action {
        "copy" => Some(CodeAction::Copy(token.to_owned())),
        "open" => Some(CodeAction::Open(token.to_owned())),
        "undo" => Some(CodeAction::Undo(token.to_owned())),
        "reminder_snooze" => Some(CodeAction::ReminderSnooze(token.to_owned())),
        "reminder_dismiss" => Some(CodeAction::ReminderDismiss(token.to_owned())),
        _ => None,
    }
}

fn expiration_time(now: SystemTime, expires_in: Duration) -> Option<DateTime> {
    if expires_in.is_zero() {
        return None;
    }
    // WinRT DateTime counts 100 ns intervals since 1601-01-01 UTC.
    const UNIX_OFFSET_SECONDS: u64 = 11_644_473_600;
    let after_unix = now.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let ticks = after_unix
        .checked_add(expires_in)?
        .as_nanos()
        .checked_div(100)?
        .checked_add(u128::from(UNIX_OFFSET_SECONDS) * 10_000_000)?;
    Some(DateTime {
        UniversalTime: ticks.try_into().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "a6406420-2448-4a63-baa1-074e7c66c04b";

    fn args(uri: &str) -> Vec<String> {
        ["MailX.exe", ACTION_ARGUMENT, uri]
            .map(String::from)
            .to_vec()
    }

    #[test]
    fn protocol_actions_round_trip_without_a_code_or_account_in_the_uri() {
        let scheme = scheme("com.mailxapp.desktop").unwrap();
        let copy = action_uri(&scheme, "copy", TOKEN).unwrap();
        assert!(
            matches!(parse_launch(&scheme, &args(&copy)), Some(CodeAction::Copy(token)) if token == TOKEN)
        );
        let open = action_uri(&scheme, "open", TOKEN).unwrap();
        assert!(
            matches!(parse_launch(&scheme, &args(&open)), Some(CodeAction::Open(token)) if token == TOKEN)
        );
        let undo = action_uri(&scheme, "undo", TOKEN).unwrap();
        assert!(
            matches!(parse_launch(&scheme, &args(&undo)), Some(CodeAction::Undo(token)) if token == TOKEN)
        );
        assert_ne!(scheme, super::scheme("com.mailxapp.desktop.dev").unwrap());
    }

    #[test]
    fn malformed_actions_are_consumed_but_never_dispatched() {
        let scheme = "com.mailxapp.desktop.notification";
        for uri in [
            format!("other://copy/{TOKEN}"),
            format!("{scheme}://send/{TOKEN}"),
            format!("{scheme}://copy/{TOKEN}?code=123456"),
            format!("{scheme}://copy/{TOKEN}/extra"),
            format!("{scheme}://copy/123456"),
            format!("{scheme}://copy/{}", TOKEN.replace('-', "")),
        ] {
            assert!(is_action_launch(&args(&uri)));
            assert!(parse_launch(scheme, &args(&uri)).is_none());
        }
        let mut extra = args(&format!("{scheme}://copy/{TOKEN}"));
        extra.push("--extra".into());
        assert!(parse_launch(scheme, &extra).is_none());
        assert!(!is_action_launch(&["MailX.exe".into()]));
    }

    #[test]
    fn only_open_actions_start_a_fresh_process() {
        let scheme = "com.mailxapp.desktop.notification";
        assert!(is_open_launch(&args(&format!("{scheme}://open/{TOKEN}"))));
        for uri in [
            format!("{scheme}://copy/{TOKEN}"),
            format!("{scheme}://undo/{TOKEN}"),
            format!("other://open/{TOKEN}"),
        ] {
            assert!(is_action_launch(&args(&uri)));
            assert!(!is_open_launch(&args(&uri)));
        }
        let mut extra = args(&format!("{scheme}://open/{TOKEN}"));
        extra.push("--extra".into());
        assert!(!is_open_launch(&extra));
        assert!(!is_open_launch(&["MailX.exe".into()]));
    }

    #[test]
    fn mail_actions_round_trip_never_cold_start_and_fit_within_toast_limit() {
        let scheme = scheme("com.mailxapp.desktop").unwrap();
        for action in NotificationAction::ALL {
            let name = mail_action_name(action);
            let uri = action_uri(&scheme, name, TOKEN).unwrap();
            assert!(
                matches!(parse_launch(&scheme, &args(&uri)), Some(CodeAction::Mail { token, action: parsed }) if token == TOKEN && parsed == action)
            );
            assert!(is_action_launch(&args(&uri)));
            assert!(!is_open_launch(&args(&uri)));
        }
        // Verification code toast with all 4 mail actions = 5 buttons (Windows ToastGeneric max).
        let notification = CodeNotification {
            title: "Sender".into(),
            body: "Code: 123456".into(),
            copy_label: "Copy code".into(),
            token: TOKEN.into(),
            sound: None,
            kind: CodeNotificationKind::Copy,
            expires_in: Duration::from_secs(300),
            mail_actions: NotificationAction::ALL
                .into_iter()
                .map(|action| (action, mail_action_name(action).to_owned()))
                .collect(),
        };
        let document = document(&scheme, &notification).unwrap();
        let xml = document.GetXml().unwrap().to_string();
        assert_eq!(xml.matches("<action ").count(), 5);
        for action in ["copy", "star", "read", "archive", "delete"] {
            assert!(xml.contains(&format!("{scheme}://{action}/{TOKEN}")));
        }
    }

    #[test]
    fn reminder_actions_round_trip_and_never_cold_start() {
        let scheme = scheme("com.mailxapp.desktop").unwrap();
        let snooze_uri = action_uri(&scheme, "reminder_snooze", TOKEN).unwrap();
        assert!(matches!(
            parse_launch(&scheme, &args(&snooze_uri)),
            Some(CodeAction::ReminderSnooze(ref t)) if t == TOKEN
        ));
        assert!(is_action_launch(&args(&snooze_uri)));
        assert!(!is_open_launch(&args(&snooze_uri)));

        let dismiss_uri = action_uri(&scheme, "reminder_dismiss", TOKEN).unwrap();
        assert!(matches!(
            parse_launch(&scheme, &args(&dismiss_uri)),
            Some(CodeAction::ReminderDismiss(ref t)) if t == TOKEN
        ));
        assert!(is_action_launch(&args(&dismiss_uri)));
        assert!(!is_open_launch(&args(&dismiss_uri)));
    }

    #[test]
    fn plain_toast_opens_through_the_protocol_and_has_no_button() {
        let launch = action_uri("com.mailxapp.desktop.notification", "open", TOKEN).unwrap();
        let document = toast_document(&launch, "Lin <x> & co", "", &[], true).unwrap();
        let xml = document.GetXml().unwrap().to_string();
        assert!(xml.contains(&format!("launch=\"{launch}\"")));
        assert_eq!(xml.matches("activationType=\"protocol\"").count(), 1);
        assert!(!xml.contains("<actions"));
        assert!(xml.contains("Lin &lt;x&gt; &amp; co"));
        assert_eq!(xml.matches("<text").count(), 1);
        assert!(xml.contains("Notification.Default"));
    }

    #[test]
    fn executable_and_uri_placeholder_are_independently_quoted() {
        assert_eq!(
            registration_command(Path::new(r"C:\Program Files\MailX\MailX.exe")).unwrap(),
            r#""C:\Program Files\MailX\MailX.exe" --mailx-notification-action "%1""#
        );
        assert!(registration_command(Path::new("bad\"path")).is_none());
        assert!(scheme("bad/identifier").is_none());
    }

    #[test]
    fn notification_xml_keeps_mail_text_out_of_markup_and_actions() {
        let notification = CodeNotification {
            title: "Mail <untrusted> & title".into(),
            body: "Verification code: 123456".into(),
            copy_label: "Copy & continue".into(),
            token: TOKEN.into(),
            sound: None,
            kind: CodeNotificationKind::Copy,
            expires_in: Duration::from_secs(300),
            mail_actions: Vec::new(),
        };
        let document = document("com.mailxapp.desktop.notification", &notification).unwrap();
        let xml = document.GetXml().unwrap().to_string();
        assert!(xml.contains("Mail &lt;untrusted&gt; &amp; title"));
        assert!(!xml.contains("<untrusted>"));
        assert_eq!(xml.matches("activationType=\"protocol\"").count(), 2);
        assert!(xml.contains(&format!("copy/{TOKEN}")));
        assert!(!xml.contains("copy/123456"));
        assert!(xml.contains("silent=\"true\""));
    }

    #[test]
    fn expiration_is_bounded_and_uses_winrt_epoch() {
        let at_epoch = expiration_time(SystemTime::UNIX_EPOCH, Duration::from_secs(300)).unwrap();
        assert_eq!(at_epoch.UniversalTime, (11_644_473_600 + 300) * 10_000_000);
        let undo = expiration_time(SystemTime::UNIX_EPOCH, Duration::from_millis(3500)).unwrap();
        assert_eq!(undo.UniversalTime, 11_644_473_600 * 10_000_000 + 35_000_000);
        assert!(expiration_time(SystemTime::UNIX_EPOCH, Duration::ZERO).is_none());
    }

    #[test]
    fn undo_notice_has_only_an_undo_button_and_no_code_in_its_arguments() {
        let notification = CodeNotification {
            title: "Code copied".into(),
            body: "The email was moved to Trash.".into(),
            copy_label: "Undo".into(),
            token: TOKEN.into(),
            sound: None,
            kind: CodeNotificationKind::Undo,
            expires_in: Duration::from_secs(5),
            mail_actions: Vec::new(),
        };
        let document = document("com.mailxapp.desktop.notification", &notification).unwrap();
        let xml = document.GetXml().unwrap().to_string();
        assert!(xml.contains(&format!("undo/{TOKEN}")));
        assert!(xml.contains(&format!("open/{TOKEN}")));
        assert!(!xml.contains("copy/"));
    }

    #[test]
    fn notification_icon_is_written_atomically_updated_and_reused() {
        let (dark_file, dark_png) = notification_icon_spec(mailx_core::AppIcon::Dark);
        let (light_file, light_png) = notification_icon_spec(mailx_core::AppIcon::Light);
        assert_ne!(dark_file, light_file);
        assert_ne!(dark_png, light_png);
        assert!(dark_png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(light_png.starts_with(b"\x89PNG\r\n\x1a\n"));

        let dir = tempfile::tempdir().unwrap();
        let path = ensure_notification_icon(dir.path(), dark_file, dark_png).unwrap();
        assert!(!path.starts_with(r"\\?\"));
        assert!(path.ends_with(dark_file));
        let target = Path::new(&path);
        assert_eq!(fs::read(target).unwrap(), dark_png);

        // Stale contents are replaced cleanly with no leftover temp files.
        fs::write(target, b"stale").unwrap();
        assert_eq!(
            ensure_notification_icon(dir.path(), dark_file, dark_png).as_deref(),
            Some(path.as_str())
        );
        assert_eq!(fs::read(target).unwrap(), dark_png);

        // Identical contents succeed without leaving any temp files behind.
        assert_eq!(
            ensure_notification_icon(dir.path(), dark_file, dark_png).as_deref(),
            Some(path.as_str())
        );
        let light_path = ensure_notification_icon(dir.path(), light_file, light_png).unwrap();
        assert!(light_path.ends_with(light_file));
        assert_eq!(fs::read(Path::new(&light_path)).unwrap(), light_png);
        let mut names = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, [light_file, dark_file]);
    }
}
