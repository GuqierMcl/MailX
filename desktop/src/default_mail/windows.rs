use std::io;

use mailx_core::AppError;
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_READ},
};

use super::{Snapshot, failure};

const PROG_ID: &str = "MailX.mailto";
const CLASS_KEY: &str = r"Software\Classes\MailX.mailto";
const CLASS_ICON_KEY: &str = r"Software\Classes\MailX.mailto\DefaultIcon";
const CLASS_COMMAND_KEY: &str = r"Software\Classes\MailX.mailto\shell\open\command";
const CLIENT_KEY: &str = r"Software\Clients\Mail\MailX";
const CAPABILITIES_KEY: &str = r"Software\Clients\Mail\MailX\Capabilities";
const URL_ASSOC_KEY: &str = r"Software\Clients\Mail\MailX\Capabilities\URLAssociations";
const REGISTERED_APPS_KEY: &str = r"Software\RegisteredApplications";
const USER_CHOICE_LATEST_KEY: &str =
    r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\mailto\UserChoiceLatest\ProgId";
const USER_CHOICE_KEY: &str =
    r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\mailto\UserChoice";

const APP_NAME: &str = "MailX";
const APP_DESCRIPTION: &str = "The local-first, AI-native email client";
const PROTOCOL_DESCRIPTION: &str = "URL:MailTo Protocol";

fn current_exe_string() -> io::Result<String> {
    let path = dunce::canonicalize(std::env::current_exe()?)?;
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("non-UTF-8 executable path"))
}

fn format_open_command(exe_path: &str) -> String {
    format!("\"{exe_path}\" \"%1\"")
}

fn format_default_icon(exe_path: &str) -> String {
    format!("\"{exe_path}\",0")
}

fn prog_id_matches(prog_id: &str) -> bool {
    prog_id.trim().eq_ignore_ascii_case(PROG_ID)
}

fn read_prog_id_value(user: &RegKey, subkey: &str) -> io::Result<Option<String>> {
    match user
        .open_subkey_with_flags(subkey, KEY_READ)
        .and_then(|key| key.get_value::<String, _>("ProgId"))
    {
        Ok(prog_id) => Ok(Some(prog_id)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_is_default() -> io::Result<bool> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    // Windows 11 24H2+ writes active URL protocol associations under
    // `UserChoiceLatest\ProgId` before/alongside legacy `UserChoice`.
    if let Some(prog_id) = read_prog_id_value(&user, USER_CHOICE_LATEST_KEY)? {
        return Ok(prog_id_matches(&prog_id));
    }
    Ok(
        read_prog_id_value(&user, USER_CHOICE_KEY)?
            .is_some_and(|prog_id| prog_id_matches(&prog_id)),
    )
}

fn ensure_registered(exe_path: &str) -> io::Result<()> {
    let user = RegKey::predef(HKEY_CURRENT_USER);

    let (class_key, _) = user.create_subkey(CLASS_KEY)?;
    class_key.set_value("", &PROTOCOL_DESCRIPTION)?;
    class_key.set_value("URL Protocol", &"")?;

    let (icon_key, _) = user.create_subkey(CLASS_ICON_KEY)?;
    icon_key.set_value("", &format_default_icon(exe_path))?;

    let (cmd_key, _) = user.create_subkey(CLASS_COMMAND_KEY)?;
    cmd_key.set_value("", &format_open_command(exe_path))?;

    let (client_key, _) = user.create_subkey(CLIENT_KEY)?;
    client_key.set_value("", &APP_NAME)?;

    let (caps_key, _) = user.create_subkey(CAPABILITIES_KEY)?;
    caps_key.set_value("ApplicationName", &APP_NAME)?;
    caps_key.set_value("ApplicationDescription", &APP_DESCRIPTION)?;

    let (url_assoc_key, _) = user.create_subkey(URL_ASSOC_KEY)?;
    url_assoc_key.set_value("mailto", &PROG_ID)?;

    let (registered_apps_key, _) = user.create_subkey(REGISTERED_APPS_KEY)?;
    registered_apps_key.set_value(APP_NAME, &CAPABILITIES_KEY)?;

    Ok(())
}

/// Repairs a stale `MailX.mailto` open command when MailX was already installed
/// and later moved or updated. Does nothing when the key does not exist yet.
pub(super) fn repair_stale_registration_if_present() {
    let Ok(exe_path) = current_exe_string() else {
        return;
    };
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let existing = user
        .open_subkey_with_flags(CLASS_COMMAND_KEY, KEY_READ)
        .and_then(|key| key.get_value::<String, _>(""));
    if let Ok(command) = existing
        && command != format_open_command(&exe_path)
    {
        let _ = ensure_registered(&exe_path);
    }
}

pub(super) fn get_snapshot() -> Result<Snapshot, AppError> {
    if current_exe_string().is_err() {
        return Ok(Snapshot {
            is_default: false,
            available: false,
            opens_system_settings: true,
        });
    }
    let is_default = read_is_default().map_err(|_| failure())?;
    Ok(Snapshot {
        is_default,
        available: true,
        opens_system_settings: true,
    })
}

pub(super) fn set_default(app: &AppHandle) -> Result<Snapshot, AppError> {
    let exe_path = current_exe_string().map_err(|_| failure())?;
    ensure_registered(&exe_path).map_err(|_| failure())?;
    app.opener()
        .open_url("ms-settings:defaultapps", None::<&str>)
        .map_err(|_| failure())?;
    get_snapshot()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_windows_exe_paths_with_spaces() {
        let exe = r"C:\Users\Alice Smith\AppData\Local\Programs\MailX\mailx-desktop.exe";
        assert_eq!(
            format_open_command(exe),
            "\"C:\\Users\\Alice Smith\\AppData\\Local\\Programs\\MailX\\mailx-desktop.exe\" \"%1\""
        );
        assert_eq!(
            format_default_icon(exe),
            "\"C:\\Users\\Alice Smith\\AppData\\Local\\Programs\\MailX\\mailx-desktop.exe\",0"
        );
    }

    #[test]
    fn matches_prog_id_case_insensitively() {
        assert!(prog_id_matches("MailX.mailto"));
        assert!(prog_id_matches("  MAILX.MAILTO "));
        assert!(!prog_id_matches("AppXq0fevzme2pys62n3e0fbqa7peapykr8v"));
        assert!(!prog_id_matches(""));
    }
}
