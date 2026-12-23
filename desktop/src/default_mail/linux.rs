#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
use mailx_core::{AppError, ErrorCode};
#[cfg(target_os = "linux")]
use tauri::{AppHandle, Manager};

#[cfg(target_os = "linux")]
use super::{Snapshot, failure};

const APPIMAGE_DESKTOP_ID: &str = "com.mailxapp.desktop.desktop";
/// Icon theme name the AppImage entry uses. The AppImage's own icons vanish
/// once it unmounts, so a copy goes into the user's hicolor theme.
const APPIMAGE_ICON_NAME: &str = "com.mailxapp.desktop";
#[cfg(target_os = "linux")]
const ICON_THEME_DIR: &str = "icons/hicolor";
const APPIMAGE_ICON_DIR: &str = "icons/hicolor/256x256/apps";
#[cfg(test)]
const APPIMAGE_ICON_PNG: &[u8] = include_bytes!("../../icons/128x128@2x.png");
/// Program name of packaged builds: deb / rpm run `/usr/bin/mailx-desktop`,
/// and the AppImage's AppRun starts the same name from its `Exec=` line.
const FALLBACK_WINDOW_CLASS: &str = "mailx-desktop";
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

/// Window class for `StartupWMClass=`. While `enableGTKAppId` stays off, GTK's
/// program name is the window's Wayland app_id and X11 WM_CLASS, and docks
/// match it against this key to show the entry's icon for the running window.
fn window_class(program_name: Option<&str>) -> &str {
    program_name
        .filter(|name| {
            !name.is_empty()
                && name.len() <= 255
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        })
        .unwrap_or(FALLBACK_WINDOW_CLASS)
}

#[cfg(target_os = "linux")]
fn current_window_class() -> String {
    let program_name = gtk::glib::prgname();
    window_class(program_name.as_deref()).to_owned()
}

fn appimage_icon_line() -> String {
    format!("Icon={APPIMAGE_ICON_NAME}")
}

fn appimage_window_class_line(window_class: &str) -> String {
    format!("StartupWMClass={window_class}")
}

fn appimage_desktop_content(executable: &str, window_class: &str) -> io::Result<String> {
    let exec = format_desktop_exec_mailto(executable)?;
    let icon = appimage_icon_line();
    let window_class = appimage_window_class_line(window_class);
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=MailX\nComment=The local-first, AI-native email client\nExec={exec}\n{icon}\n{window_class}\nMimeType=x-scheme-handler/mailto;\nCategories=Network;Email;\nTerminal=false\n"
    ))
}

fn appimage_entry_path(data_home: &Path) -> PathBuf {
    data_home.join("applications").join(APPIMAGE_DESKTOP_ID)
}

fn appimage_icon_path(data_home: &Path) -> PathBuf {
    data_home
        .join(APPIMAGE_ICON_DIR)
        .join(format!("{APPIMAGE_ICON_NAME}.png"))
}

/// Whether the `[Desktop Entry]` group already carries the managed `Icon=` and
/// `StartupWMClass=` lines. Other keys are not compared so manual edits to the
/// entry do not mark it as outdated.
fn appimage_entry_fields_current(content: &str, window_class: &str) -> bool {
    let icon_line = appimage_icon_line();
    let window_class_line = appimage_window_class_line(window_class);
    let mut icon_seen = false;
    let mut window_class_seen = false;
    let mut in_desktop_entry = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_desktop_entry = trimmed == "[Desktop Entry]";
        } else if in_desktop_entry {
            icon_seen |= trimmed == icon_line;
            window_class_seen |= trimmed == window_class_line;
        }
    }
    icon_seen && window_class_seen
}

/// Replaces the managed `Icon=` / `StartupWMClass=` lines and adds whichever is
/// missing to the `[Desktop Entry]` group. Every other line, including manual
/// edits the user made to the entry, is kept as is.
fn patch_appimage_entry(content: &str, window_class: &str) -> String {
    let icon_line = appimage_icon_line();
    let window_class_line = appimage_window_class_line(window_class);
    let mut icon_seen = false;
    let mut window_class_seen = false;
    let mut in_desktop_entry = false;
    let mut desktop_entry_seen = false;
    let mut insert_at = 0;
    let mut lines = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_desktop_entry = trimmed == "[Desktop Entry]";
            lines.push(line.to_owned());
            if in_desktop_entry {
                desktop_entry_seen = true;
                insert_at = lines.len();
            }
        } else if in_desktop_entry {
            if trimmed.starts_with("Icon=") {
                icon_seen = true;
                lines.push(icon_line.clone());
            } else if trimmed.starts_with("StartupWMClass=") {
                window_class_seen = true;
                lines.push(window_class_line.clone());
            } else {
                lines.push(line.to_owned());
            }
            if !trimmed.is_empty() {
                insert_at = lines.len();
            }
        } else {
            lines.push(line.to_owned());
        }
    }
    if !desktop_entry_seen {
        insert_at = lines.len();
    }
    let missing = [
        (!icon_seen).then_some(icon_line),
        (!window_class_seen).then_some(window_class_line),
    ];
    for (offset, line) in missing.into_iter().flatten().enumerate() {
        lines.insert(insert_at + offset, line);
    }
    let mut patched = lines.join("\n");
    if !patched.is_empty() {
        patched.push('\n');
    }
    patched
}

/// Makes a newly written icon show up in menus without a desktop restart.
///
/// GTK trusts an `icon-theme.cache` that is not older than the theme directory
/// and then stops scanning the theme's subdirectories. A cache MailX created in
/// the user's hicolor theme would therefore hide icons other apps later drop
/// into an existing subdirectory without refreshing it. So an existing cache is
/// refreshed (best effort) but none is created; otherwise, or when refreshing
/// fails, the theme directory's modification time is set to now. Running GTK
/// programs then rescan the theme, and an older cache stops being trusted.
/// Failures are ignored: the icon file is already in place.
#[cfg(target_os = "linux")]
fn refresh_icon_cache(data_home: &Path) {
    let theme = data_home.join(ICON_THEME_DIR);
    if theme.join("icon-theme.cache").is_file() && update_icon_cache(&theme) {
        return;
    }
    let _ = touch_directory(&theme);
}

/// Rewrites an existing GTK icon cache. `--ignore-theme-index` lets it run
/// although the user's hicolor directory has no `index.theme`.
#[cfg(target_os = "linux")]
fn update_icon_cache(theme: &Path) -> bool {
    has_tool("gtk-update-icon-cache")
        && Command::new("gtk-update-icon-cache")
            .args(["--force", "--ignore-theme-index", "--quiet"])
            .arg(theme)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
}

#[cfg(target_os = "linux")]
fn touch_directory(path: &Path) -> io::Result<()> {
    fs::File::open(path)?.set_modified(std::time::SystemTime::now())
}

fn write_appimage_icon(data_home: &Path, icon_png: &[u8]) -> io::Result<()> {
    write_atomic(&appimage_icon_path(data_home), icon_png)?;
    #[cfg(target_os = "linux")]
    refresh_icon_cache(data_home);
    Ok(())
}

/// Writes the icon before the entry, so the entry never names a missing icon.
fn write_appimage_entry(
    data_home: &Path,
    executable: &str,
    window_class: &str,
    icon_png: &[u8],
) -> io::Result<()> {
    let content = appimage_desktop_content(executable, window_class)?;
    write_appimage_icon(data_home, icon_png)?;
    write_atomic(&appimage_entry_path(data_home), content.as_bytes())
}

/// Brings the entry the user already created for this AppImage up to date,
/// for example one an older MailX wrote without `Icon=` or `StartupWMClass=`.
/// Only the managed icon and those two lines are repaired; every other line
/// stays as the user left it. Does nothing when there is no entry or it points
/// at another AppImage path: the settings page offers to repoint those.
/// Returns whether it wrote.
fn refresh_appimage_entry(
    data_home: &Path,
    executable: &str,
    window_class: &str,
    icon_png: &[u8],
) -> io::Result<bool> {
    let Ok(current) = fs::read_to_string(appimage_entry_path(data_home)) else {
        return Ok(false);
    };
    let exec = format_desktop_exec_mailto(executable)?;
    if !desktop_file_handles_mailto(&current) || !desktop_file_matches_exec(&current, &exec) {
        return Ok(false);
    }
    let icon_current =
        fs::read(appimage_icon_path(data_home)).is_ok_and(|bytes| bytes.as_slice() == icon_png);
    let entry_current = appimage_entry_fields_current(&current, window_class);
    if icon_current && entry_current {
        return Ok(false);
    }
    let mut wrote = false;
    if !icon_current {
        write_appimage_icon(data_home, icon_png)?;
        wrote = true;
    }
    if !entry_current {
        let patched = patch_appimage_entry(&current, window_class);
        write_atomic(&appimage_entry_path(data_home), patched.as_bytes())?;
        wrote = true;
    }
    Ok(wrote)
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
                let entry_path = appimage_entry_path(&data_home(&home));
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
        let icon_png = crate::app_icon::icon_256_png(crate::app_icon::current(app));
        write_appimage_entry(
            &data_home(&home),
            executable,
            &current_window_class(),
            icon_png,
        )
        .map_err(|_| failure())?;
        APPIMAGE_DESKTOP_ID.to_owned()
    } else if let Some(id) = find_installed_desktop_id(&home) {
        id
    } else {
        return Err(AppError::new(ErrorCode::Unsupported));
    };

    set_default_handler(&desktop_id).map_err(|_| failure())?;
    get_snapshot(app)
}

/// Startup refresh of the AppImage entry; see [`refresh_appimage_entry`].
/// Leaves the system default handler alone.
#[cfg(target_os = "linux")]
pub(super) fn refresh_appimage_entry_if_present(app: &AppHandle) {
    let (Some(appimage), Ok(home)) = (valid_appimage_path(app), app.path().home_dir()) else {
        return;
    };
    let Some(executable) = appimage.to_str() else {
        return;
    };
    let icon_png = crate::app_icon::icon_256_png(crate::app_icon::current(app));
    let _ = refresh_appimage_entry(
        &data_home(&home),
        executable,
        &current_window_class(),
        icon_png,
    );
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
        let entry = appimage_desktop_content("/opt/MailX.AppImage", "mailx-desktop").unwrap();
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
        let content = appimage_desktop_content("/opt/MailX.AppImage", "mailx-desktop").unwrap();
        write_atomic(&target, content.as_bytes()).unwrap();
        let read = fs::read_to_string(&target).unwrap();
        assert_eq!(read, content);
    }

    #[test]
    fn appimage_entry_names_its_icon_and_window_class() {
        let entry = appimage_desktop_content("/opt/MailX.AppImage", "mailx-desktop").unwrap();
        let lines: Vec<&str> = entry.lines().collect();
        assert!(lines.contains(&"Icon=com.mailxapp.desktop"));
        assert!(lines.contains(&"StartupWMClass=mailx-desktop"));
    }

    #[test]
    fn window_class_keeps_safe_program_names_only() {
        assert_eq!(window_class(Some("mailx-desktop")), "mailx-desktop");
        assert_eq!(window_class(Some("AppRun.wrapped")), "AppRun.wrapped");
        assert_eq!(window_class(None), "mailx-desktop");
        assert_eq!(window_class(Some("")), "mailx-desktop");
        assert_eq!(window_class(Some("mail x")), "mailx-desktop");
        assert_eq!(window_class(Some("mailx\nStartupNotify")), "mailx-desktop");
        assert_eq!(window_class(Some("mailx\u{0}")), "mailx-desktop");
        assert_eq!(window_class(Some(&"a".repeat(256))), "mailx-desktop");
    }

    #[test]
    fn embedded_icon_is_a_256_pixel_png() {
        assert_eq!(&APPIMAGE_ICON_PNG[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&APPIMAGE_ICON_PNG[12..16], b"IHDR");
        assert_eq!(&APPIMAGE_ICON_PNG[16..24], &[0, 0, 1, 0, 0, 0, 1, 0]);
        assert!(APPIMAGE_ICON_DIR.ends_with("256x256/apps"));
    }

    #[test]
    fn writes_icon_and_entry_together() {
        let dir = TempDir::new().unwrap();
        write_appimage_entry(
            dir.path(),
            "/opt/MailX.AppImage",
            "mailx-desktop",
            APPIMAGE_ICON_PNG,
        )
        .unwrap();
        assert_eq!(
            fs::read(
                dir.path()
                    .join("icons/hicolor/256x256/apps/com.mailxapp.desktop.png")
            )
            .unwrap(),
            APPIMAGE_ICON_PNG
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("applications").join(APPIMAGE_DESKTOP_ID)).unwrap(),
            appimage_desktop_content("/opt/MailX.AppImage", "mailx-desktop").unwrap()
        );
    }

    #[test]
    fn refreshes_an_outdated_entry_for_this_appimage_only() {
        let dir = TempDir::new().unwrap();
        let entry = dir.path().join("applications").join(APPIMAGE_DESKTOP_ID);
        let icon = appimage_icon_path(dir.path());

        // No entry yet: the user never asked, so nothing is created.
        assert!(
            !refresh_appimage_entry(
                dir.path(),
                "/opt/MailX.AppImage",
                "mailx-desktop",
                APPIMAGE_ICON_PNG
            )
            .unwrap()
        );
        assert!(!entry.exists());
        assert!(!icon.exists());

        // An entry written by MailX 0.9.4 and earlier, without Icon= and StartupWMClass=.
        let old = "[Desktop Entry]\nType=Application\nName=MailX\nComment=The local-first, AI-native email client\nExec=\"/opt/MailX.AppImage\" %U\nMimeType=x-scheme-handler/mailto;\nCategories=Network;Email;\nTerminal=false\n";
        write_atomic(&entry, old.as_bytes()).unwrap();
        assert!(
            refresh_appimage_entry(
                dir.path(),
                "/opt/MailX.AppImage",
                "mailx-desktop",
                APPIMAGE_ICON_PNG
            )
            .unwrap()
        );
        let refreshed = fs::read_to_string(&entry).unwrap();
        assert!(appimage_entry_fields_current(&refreshed, "mailx-desktop"));
        for line in old.lines() {
            assert!(refreshed.lines().any(|kept| kept == line));
        }
        assert_eq!(fs::read(&icon).unwrap(), APPIMAGE_ICON_PNG);

        // Up to date: no further writes.
        assert!(
            !refresh_appimage_entry(
                dir.path(),
                "/opt/MailX.AppImage",
                "mailx-desktop",
                APPIMAGE_ICON_PNG
            )
            .unwrap()
        );

        // Switching icon variant rewrites only the icon file.
        let light_png = crate::app_icon::icon_256_png(mailx_core::AppIcon::Light);
        assert!(
            refresh_appimage_entry(
                dir.path(),
                "/opt/MailX.AppImage",
                "mailx-desktop",
                light_png
            )
            .unwrap()
        );
        assert_eq!(fs::read(&icon).unwrap(), light_png);

        // A missing icon is written back.
        fs::remove_file(&icon).unwrap();
        assert!(
            refresh_appimage_entry(
                dir.path(),
                "/opt/MailX.AppImage",
                "mailx-desktop",
                APPIMAGE_ICON_PNG
            )
            .unwrap()
        );
        assert!(icon.exists());

        // An entry for another AppImage path is left for the settings page.
        let other = old.replace("/opt/MailX.AppImage", "/opt/MailX_0.9.3.AppImage");
        write_atomic(&entry, other.as_bytes()).unwrap();
        assert!(
            !refresh_appimage_entry(
                dir.path(),
                "/opt/MailX.AppImage",
                "mailx-desktop",
                APPIMAGE_ICON_PNG
            )
            .unwrap()
        );
        assert_eq!(fs::read_to_string(&entry).unwrap(), other);
    }

    #[test]
    fn refresh_keeps_manual_edits_to_the_entry() {
        let dir = TempDir::new().unwrap();
        let entry = dir.path().join("applications").join(APPIMAGE_DESKTOP_ID);
        let icon = appimage_icon_path(dir.path());
        let edited = "[Desktop Entry]\nType=Application\nName=My Mail\nComment=Personal comment\nExec=\"/opt/MailX.AppImage\" %U\nIcon=com.mailxapp.desktop\nStartupWMClass=mailx-desktop\nMimeType=x-scheme-handler/mailto;\nCategories=Network;Email;\nTerminal=false\nKeywords=mail;email;\nX-Custom=kept\n";
        write_atomic(&entry, edited.as_bytes()).unwrap();

        // Managed lines are current: only the missing icon is written, the entry is untouched.
        assert!(
            refresh_appimage_entry(
                dir.path(),
                "/opt/MailX.AppImage",
                "mailx-desktop",
                APPIMAGE_ICON_PNG
            )
            .unwrap()
        );
        assert_eq!(fs::read_to_string(&entry).unwrap(), edited);
        assert_eq!(fs::read(&icon).unwrap(), APPIMAGE_ICON_PNG);
        assert!(
            !refresh_appimage_entry(
                dir.path(),
                "/opt/MailX.AppImage",
                "mailx-desktop",
                APPIMAGE_ICON_PNG
            )
            .unwrap()
        );
        assert_eq!(fs::read_to_string(&entry).unwrap(), edited);

        // Missing managed lines on an edited entry: only those lines are added.
        let missing = edited
            .replace("Icon=com.mailxapp.desktop\n", "")
            .replace("StartupWMClass=mailx-desktop\n", "");
        write_atomic(&entry, missing.as_bytes()).unwrap();
        assert!(
            refresh_appimage_entry(
                dir.path(),
                "/opt/MailX.AppImage",
                "mailx-desktop",
                APPIMAGE_ICON_PNG
            )
            .unwrap()
        );
        let patched = fs::read_to_string(&entry).unwrap();
        assert!(appimage_entry_fields_current(&patched, "mailx-desktop"));
        for kept in [
            "Name=My Mail",
            "Comment=Personal comment",
            "Keywords=mail;email;",
            "X-Custom=kept",
        ] {
            assert!(patched.lines().any(|line| line == kept), "lost {kept}");
        }

        // Stale values on the managed lines are corrected without touching the rest.
        let stale = edited
            .replace("Icon=com.mailxapp.desktop", "Icon=utilities-mail")
            .replace("StartupWMClass=mailx-desktop", "StartupWMClass=MailX");
        write_atomic(&entry, stale.as_bytes()).unwrap();
        assert!(
            refresh_appimage_entry(
                dir.path(),
                "/opt/MailX.AppImage",
                "mailx-desktop",
                APPIMAGE_ICON_PNG
            )
            .unwrap()
        );
        let patched = fs::read_to_string(&entry).unwrap();
        assert!(
            patched
                .lines()
                .any(|line| line == "Icon=com.mailxapp.desktop")
        );
        assert!(
            patched
                .lines()
                .any(|line| line == "StartupWMClass=mailx-desktop")
        );
        for kept in [
            "Name=My Mail",
            "Comment=Personal comment",
            "Keywords=mail;email;",
            "X-Custom=kept",
        ] {
            assert!(patched.lines().any(|line| line == kept), "lost {kept}");
        }
    }

    #[test]
    fn patch_adds_missing_lines_to_the_desktop_entry_group_only() {
        let entry = "[Desktop Entry]\nType=Application\nExec=\"/opt/MailX.AppImage\" %U\nMimeType=x-scheme-handler/mailto;\n\n[Desktop Action compose]\nName=New Message\nExec=\"/opt/MailX.AppImage\" --compose\n";
        let patched = patch_appimage_entry(entry, "mailx-desktop");
        assert_eq!(
            patched,
            "[Desktop Entry]\nType=Application\nExec=\"/opt/MailX.AppImage\" %U\nMimeType=x-scheme-handler/mailto;\nIcon=com.mailxapp.desktop\nStartupWMClass=mailx-desktop\n\n[Desktop Action compose]\nName=New Message\nExec=\"/opt/MailX.AppImage\" --compose\n"
        );
        assert!(appimage_entry_fields_current(&patched, "mailx-desktop"));
    }

    #[test]
    fn managed_fields_ignore_other_groups_and_extra_whitespace() {
        let entry = "[Desktop Entry]\nType=Application\nExec=\"/opt/MailX.AppImage\" %U\nMimeType=x-scheme-handler/mailto;\nIcon= com.mailxapp.desktop\n";
        assert!(!appimage_entry_fields_current(entry, "mailx-desktop"));
        let action_only = "[Desktop Entry]\nType=Application\nExec=\"/opt/MailX.AppImage\" %U\nMimeType=x-scheme-handler/mailto;\n\n[Desktop Action compose]\nIcon=com.mailxapp.desktop\nStartupWMClass=mailx-desktop\n";
        assert!(!appimage_entry_fields_current(action_only, "mailx-desktop"));
        let padded = "[Desktop Entry]\nType=Application\nExec=\"/opt/MailX.AppImage\" %U\nMimeType=x-scheme-handler/mailto;\n  Icon=com.mailxapp.desktop  \n  StartupWMClass=mailx-desktop  \n";
        assert!(appimage_entry_fields_current(padded, "mailx-desktop"));
        let patched = patch_appimage_entry(action_only, "mailx-desktop");
        assert_eq!(
            patched,
            "[Desktop Entry]\nType=Application\nExec=\"/opt/MailX.AppImage\" %U\nMimeType=x-scheme-handler/mailto;\nIcon=com.mailxapp.desktop\nStartupWMClass=mailx-desktop\n\n[Desktop Action compose]\nIcon=com.mailxapp.desktop\nStartupWMClass=mailx-desktop\n"
        );
    }

    /// Writes the icon into a temporary data home and backdates the theme
    /// directory, returning it with its old modification time.
    #[cfg(target_os = "linux")]
    fn icon_theme_with_old_mtime(data_home: &Path) -> (PathBuf, std::time::SystemTime) {
        write_atomic(&appimage_icon_path(data_home), APPIMAGE_ICON_PNG).unwrap();
        let theme = data_home.join(ICON_THEME_DIR);
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::open(&theme).unwrap().set_modified(old).unwrap();
        (theme, old)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn icon_refresh_never_creates_an_icon_cache() {
        let dir = TempDir::new().unwrap();
        let (theme, old) = icon_theme_with_old_mtime(dir.path());

        refresh_icon_cache(dir.path());

        assert!(!theme.join("icon-theme.cache").exists());
        assert!(fs::metadata(&theme).unwrap().modified().unwrap() > old);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn icon_refresh_keeps_an_existing_cache_from_hiding_the_icon() {
        let dir = TempDir::new().unwrap();
        let (theme, old) = icon_theme_with_old_mtime(dir.path());
        let cache = theme.join("icon-theme.cache");
        fs::write(&cache, b"cache without the new icon").unwrap();
        fs::File::open(&theme).unwrap().set_modified(old).unwrap();

        refresh_icon_cache(dir.path());

        // gtk-update-icon-cache rewrote the cache, or the theme directory was
        // touched so GTK stops trusting the old one; either way it changes.
        assert!(cache.exists());
        assert!(fs::metadata(&theme).unwrap().modified().unwrap() > old);
    }
}
