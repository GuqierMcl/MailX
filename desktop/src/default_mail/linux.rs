#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::process::Command;
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

#[cfg(target_os = "linux")]
use mailx_core::{AppError, ErrorCode};
#[cfg(target_os = "linux")]
use tauri::{AppHandle, Manager};

#[cfg(target_os = "linux")]
use super::{Snapshot, failure};

const APPIMAGE_DESKTOP_ID: &str = "com.mailxapp.desktop.desktop";
const KNOWN_DESKTOP_IDS: [&str; 3] = [
    APPIMAGE_DESKTOP_ID,
    "MailX.desktop",
    "mailx-desktop.desktop",
];

fn desktop_file_handles_mailto(content: &str) -> bool {
    content.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("MimeType=")
            && trimmed["MimeType=".len()..]
                .split(';')
                .any(|mime| mime.trim().eq_ignore_ascii_case("x-scheme-handler/mailto"))
    })
}

fn desktop_file_matches_exec(content: &str, expected_exec: &str) -> bool {
    content.lines().any(|line| {
        let trimmed = line.trim();
        trimmed
            .strip_prefix("Exec=")
            .is_some_and(|exec| exec.trim() == expected_exec)
    })
}

fn matches_mailx_desktop_id(id: &str) -> bool {
    let trimmed = id.trim();
    KNOWN_DESKTOP_IDS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(trimmed))
}

/// Escapes an executable path for a Freedesktop `.desktop` `Exec=` entry and
/// appends `%U` so `mailto:` URLs are passed as a single URI argument.
/// Rejects control characters and doubles literal `%` to `%%` to prevent field
/// code injection.
fn format_desktop_exec_mailto(executable: &str) -> io::Result<String> {
    if executable.is_empty()
        || executable
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\n' | '\r' | '\0'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid executable path",
        ));
    }
    let mut quoted = String::with_capacity(executable.len() + 8);
    quoted.push('"');
    for ch in executable.chars() {
        match ch {
            '"' | '\\' | '`' | '$' => {
                quoted.push('\\');
                quoted.push(ch);
            }
            '%' => quoted.push_str("%%"),
            _ => quoted.push(ch),
        }
    }
    quoted.push_str("\" %U");
    Ok(quoted)
}

fn appimage_desktop_content(executable: &str) -> io::Result<String> {
    let exec = format_desktop_exec_mailto(executable)?;
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=MailX\nComment=The local-first, AI-native email client\nExec={exec}\nMimeType=x-scheme-handler/mailto;\nCategories=Network;Email;\nTerminal=false\n"
    ))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::other("missing desktop entry parent directory"))?;
    fs::create_dir_all(directory)?;
    let temporary = directory.join(format!(".mailx-desktop-{}", uuid::Uuid::new_v4()));
    let write_result = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn data_home(home: &Path) -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"))
}

#[cfg(target_os = "linux")]
fn application_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![data_home(home).join("applications")];
    let raw = std::env::var_os("XDG_DATA_DIRS");
    let system_dirs: Vec<PathBuf> = match raw {
        Some(value) if !value.is_empty() => std::env::split_paths(&value)
            .filter(|path| path.is_absolute())
            .collect(),
        _ => vec![
            PathBuf::from("/usr/local/share"),
            PathBuf::from("/usr/share"),
        ],
    };
    for dir in system_dirs {
        dirs.push(dir.join("applications"));
    }
    dirs
}

#[cfg(target_os = "linux")]
fn find_installed_desktop_id(home: &Path) -> Option<String> {
    for dir in application_dirs(home) {
        for id in KNOWN_DESKTOP_IDS {
            let candidate = dir.join(id);
            if let Ok(content) = fs::read_to_string(&candidate)
                && desktop_file_handles_mailto(&content)
            {
                return Some(id.to_owned());
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn has_tool(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        let candidate = dir.join(name);
        candidate.is_file()
    })
}

#[cfg(target_os = "linux")]
fn query_default_handler() -> io::Result<Option<String>> {
    if has_tool("xdg-settings")
        && let Ok(output) = Command::new("xdg-settings")
            .args(["get", "default-url-scheme-handler", "mailto"])
            .output()
        && output.status.success()
    {
        let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !value.is_empty() {
            return Ok(Some(value));
        }
    }
    if has_tool("xdg-mime") {
        let output = Command::new("xdg-mime")
            .args(["query", "default", "x-scheme-handler/mailto"])
            .output()?;
        if output.status.success() {
            let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            return Ok((!value.is_empty()).then_some(value));
        }
    }
    Ok(None)
}

#[cfg(target_os = "linux")]
fn set_default_handler(desktop_id: &str) -> io::Result<()> {
    if has_tool("xdg-settings")
        && let Ok(status) = Command::new("xdg-settings")
            .args(["set", "default-url-scheme-handler", "mailto", desktop_id])
            .status()
        && status.success()
    {
        return Ok(());
    }
    if has_tool("xdg-mime") {
        let status = Command::new("xdg-mime")
            .args(["default", desktop_id, "x-scheme-handler/mailto"])
            .status()?;
        if status.success() {
            return Ok(());
        }
    }
    Err(io::Error::other("xdg default handler command failed"))
}

#[cfg(target_os = "linux")]
fn has_xdg_helper() -> bool {
    has_tool("xdg-settings") || has_tool("xdg-mime")
}

#[cfg(target_os = "linux")]
fn valid_appimage_path(app: &AppHandle) -> Option<PathBuf> {
    app.env()
        .appimage
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
}

#[cfg(target_os = "linux")]
pub(super) fn get_snapshot(app: &AppHandle) -> Result<Snapshot, AppError> {
    let Ok(home) = app.path().home_dir() else {
        return Ok(Snapshot {
            is_default: false,
            available: false,
            opens_system_settings: false,
        });
    };
    let installed = find_installed_desktop_id(&home);
    let appimage = valid_appimage_path(app);
    if !has_xdg_helper() || (installed.is_none() && appimage.is_none()) {
        return Ok(Snapshot {
            is_default: false,
            available: false,
            opens_system_settings: false,
        });
    }
    let handler = query_default_handler().map_err(|_| failure())?;
    let is_default = match handler.as_deref() {
        Some(id) if matches_mailx_desktop_id(id) => {
            // When running as an AppImage and the active default is our
            // user-level AppImage desktop entry, verify its `Exec=` still
            // points to this AppImage path (otherwise let the user refresh it).
            if let Some(appimage_path) = appimage.as_deref()
                && id.trim().eq_ignore_ascii_case(APPIMAGE_DESKTOP_ID)
            {
                let entry_path = data_home(&home)
                    .join("applications")
                    .join(APPIMAGE_DESKTOP_ID);
                let expected_exec = appimage_path
                    .to_str()
                    .and_then(|s| format_desktop_exec_mailto(s).ok());
                match (fs::read_to_string(&entry_path).ok(), expected_exec) {
                    (Some(content), Some(exec)) => {
                        desktop_file_handles_mailto(&content)
                            && desktop_file_matches_exec(&content, &exec)
                    }
                    _ => false,
                }
            } else {
                true
            }
        }
        _ => false,
    };
    Ok(Snapshot {
        is_default,
        available: true,
        opens_system_settings: false,
    })
}

#[cfg(target_os = "linux")]
pub(super) fn set_default(app: &AppHandle) -> Result<Snapshot, AppError> {
    let home = app.path().home_dir().map_err(|_| failure())?;
    if !has_xdg_helper() {
        return Err(AppError::new(ErrorCode::Unsupported));
    }
    // Always prioritize and rewrite the AppImage desktop entry when running
    // from an AppImage so moving or upgrading the file refreshes `Exec=`.
    let desktop_id = if let Some(appimage) = valid_appimage_path(app) {
        let executable = appimage.to_str().ok_or_else(failure)?;
        let content = appimage_desktop_content(executable).map_err(|_| failure())?;
        let target = data_home(&home)
            .join("applications")
            .join(APPIMAGE_DESKTOP_ID);
        write_atomic(&target, content.as_bytes()).map_err(|_| failure())?;
        APPIMAGE_DESKTOP_ID.to_owned()
    } else if let Some(id) = find_installed_desktop_id(&home) {
        id
    } else {
        return Err(AppError::new(ErrorCode::Unsupported));
    };

    set_default_handler(&desktop_id).map_err(|_| failure())?;
    get_snapshot(app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn escapes_desktop_exec_special_chars_and_percent_field_codes() {
        assert_eq!(
            format_desktop_exec_mailto("/opt/Mail X/MailX.AppImage").unwrap(),
            "\"/opt/Mail X/MailX.AppImage\" %U"
        );
        assert_eq!(
            format_desktop_exec_mailto("/tmp/a\"b\\c`d$e%f%u/MailX.AppImage").unwrap(),
            "\"/tmp/a\\\"b\\\\c\\`d\\$e%%f%%u/MailX.AppImage\" %U"
        );
        assert!(format_desktop_exec_mailto("/tmp/bad\nline").is_err());
        assert!(format_desktop_exec_mailto("/tmp/bad\rline").is_err());
        assert!(format_desktop_exec_mailto("").is_err());
    }

    #[test]
    fn recognizes_mailto_mime_type_and_known_desktop_ids() {
        let entry = appimage_desktop_content("/opt/MailX.AppImage").unwrap();
        assert!(desktop_file_handles_mailto(&entry));
        assert!(desktop_file_matches_exec(
            &entry,
            &format_desktop_exec_mailto("/opt/MailX.AppImage").unwrap()
        ));
        assert!(!desktop_file_matches_exec(
            &entry,
            &format_desktop_exec_mailto("/opt/MailX_0.9.3.AppImage").unwrap()
        ));
        assert!(!desktop_file_handles_mailto(
            "[Desktop Entry]\nMimeType=text/plain;\n"
        ));
        assert!(matches_mailx_desktop_id("MailX.desktop\n"));
        assert!(matches_mailx_desktop_id("com.mailxapp.desktop.desktop"));
        assert!(matches_mailx_desktop_id("mailx-desktop.desktop"));
        assert!(!matches_mailx_desktop_id("thunderbird.desktop"));
    }

    #[test]
    fn writes_desktop_entry_atomically() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("applications").join(APPIMAGE_DESKTOP_ID);
        let content = appimage_desktop_content("/opt/MailX.AppImage").unwrap();
        write_atomic(&target, content.as_bytes()).unwrap();
        let read = fs::read_to_string(&target).unwrap();
        assert_eq!(read, content);
    }
}
