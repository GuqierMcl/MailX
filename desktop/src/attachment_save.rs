//! Saves an attachment to a user-approved destination: either the native save
//! dialog or the host-configured default download directory.
//! The webview never supplies a path: it names an attachment (and optionally
//! asks to show the dialog) and nothing else.
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use mailx_core::{AppError, ErrorCode};
use uuid::Uuid;

const MAX_REVEAL_TOKENS: usize = 64;
const MAX_COLLISION_ATTEMPTS: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SaveOutcome {
    Saved,
    /// The user closed the dialog.
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum AttachmentSaveOutcome {
    Saved {
        #[serde(rename = "revealToken", skip_serializing_if = "Option::is_none")]
        reveal_token: Option<String>,
        #[serde(rename = "usedDefaultDirectory")]
        used_default_directory: bool,
        #[serde(rename = "fallbackFromMissingDirectory")]
        fallback_from_missing_directory: bool,
    },
    Cancelled,
}

/// Keeps a bounded map of opaque reveal tokens to recently saved local paths so
/// the webview can ask the host to reveal a saved file without passing a path.
#[derive(Default)]
pub(crate) struct RevealStore {
    inner: Mutex<RevealState>,
}

#[derive(Default)]
struct RevealState {
    order: VecDeque<String>,
    paths: HashMap<String, PathBuf>,
}

impl RevealStore {
    pub(crate) fn register(&self, path: PathBuf) -> String {
        let token = Uuid::new_v4().to_string();
        if let Ok(mut state) = self.inner.lock() {
            while state.order.len() >= MAX_REVEAL_TOKENS {
                if let Some(oldest) = state.order.pop_front() {
                    state.paths.remove(&oldest);
                }
            }
            state.order.push_back(token.clone());
            state.paths.insert(token.clone(), path);
        }
        token
    }

    pub(crate) fn resolve(&self, token: &str) -> Option<PathBuf> {
        self.inner
            .lock()
            .ok()
            .and_then(|state| state.paths.get(token).cloned())
    }
}

/// Appends `.{extension}` when the name the user picked carries none, so a
/// renamed export still opens with the right program. A name that already has
/// an extension, whatever it is, is left exactly as typed.
pub(crate) fn with_extension_if_missing(path: PathBuf, extension: &str) -> PathBuf {
    let has_extension = path
        .extension()
        .is_some_and(|existing| !existing.is_empty());
    if has_extension {
        path
    } else {
        path.with_extension(extension)
    }
}

pub(crate) fn usable_directory(raw: Option<&str>) -> Option<PathBuf> {
    let text = raw?.trim();
    if text.is_empty() || text.contains('\0') {
        return None;
    }
    let path = PathBuf::from(text);
    if !path.is_absolute() {
        return None;
    }
    fs::metadata(&path)
        .ok()
        .filter(|metadata| metadata.is_dir())
        .map(|_| path)
}

fn storage_error() -> AppError {
    AppError::new(ErrorCode::StorageUnavailable)
}

fn valid_single_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
}

fn split_stem_ext(file_name: &str) -> (&str, &str) {
    match file_name.rfind('.') {
        Some(index) if index > 0 => (&file_name[..index], &file_name[index..]),
        _ => (file_name, ""),
    }
}

fn candidate_name(file_name: &str, attempt: usize) -> String {
    if attempt == 0 {
        return file_name.to_owned();
    }
    let (stem, ext) = split_stem_ext(file_name);
    format!("{stem} ({attempt}){ext}")
}

/// Writes `bytes` into `directory` under `file_name` without ever overwriting
/// an existing file, directory, or symbolic link. Collisions automatically get
/// a numeric suffix (`report (1).pdf`, `report (2).pdf`, ...).
pub(crate) fn write_unique_in_dir(
    directory: &Path,
    file_name: &str,
    bytes: &[u8],
) -> Result<PathBuf, AppError> {
    if !valid_single_file_name(file_name) {
        return Err(storage_error());
    }
    if !fs::metadata(directory).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(storage_error());
    }
    let temporary: PathBuf = directory.join(format!(".{}.{}.part", file_name, Uuid::new_v4()));
    let write_temp = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if write_temp.is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(storage_error());
    }
    let outcome = link_or_create_unique(directory, file_name, &temporary, bytes);
    let _ = fs::remove_file(&temporary);
    outcome.map_err(|_| storage_error())
}

/// Folder that stages one attachment's copy. Attachment ids are
/// `<emailId>:<part>`, so the key is stable for one attachment and never
/// shared with a different attachment that happens to use the same file name.
/// A name outside the allowed character set is rejected instead of sanitized
/// into a folder another attachment might already use.
pub(crate) fn scratch_folder_name(email_id: &str, attachment_id: &str) -> Option<String> {
    if email_id.is_empty() || attachment_id.is_empty() {
        return None;
    }
    let mut key = String::with_capacity(email_id.len() + attachment_id.len() + 1);
    for byte in email_id.bytes().chain([b'-']).chain(attachment_id.bytes()) {
        let mapped = match byte {
            b':' => b'-',
            byte if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' => byte,
            _ => return None,
        };
        key.push(mapped as char);
    }
    (key.len() <= 200 && key.contains('-')).then_some(key)
}

/// Extensions the system would run as a program rather than show. Opening one
/// of these asks the user first, because the default program may execute it.
const RISKY_EXTENSIONS: &[&str] = &[
    "app", "appimage", "bat", "cmd", "com", "command", "deb", "dmg", "desktop", "exe", "hta",
    "jar", "js", "jse", "msi", "msix", "pkg", "ps1", "rpm", "scr", "sh", "vbe", "vbs", "wsf",
    "wsh",
];

pub(crate) fn is_risky_attachment(file_name: &str) -> bool {
    let Some((_, extension)) = file_name.rsplit_once('.') else {
        return false;
    };
    RISKY_EXTENSIONS
        .iter()
        .any(|risky| extension.eq_ignore_ascii_case(risky))
}

/// Keeps staged attachment copies bounded: folders untouched for longer than
/// `max_age` go first, then the oldest beyond `keep` entries. Only folders
/// shaped like [`scratch_folder_name`] output are removed, so unrelated files
/// inside the data directory are never touched.
pub(crate) fn prune_scratch_dirs(root: &Path, keep: usize, max_age: std::time::Duration) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut staged = Vec::new();
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !metadata.is_dir() || !is_scratch_folder(&name) {
            continue;
        }
        staged.push((metadata.modified().ok(), entry.path()));
    }
    let now = std::time::SystemTime::now();
    staged.sort_by(|a, b| b.0.cmp(&a.0));
    for (index, (touched, path)) in staged.into_iter().enumerate() {
        let expired = touched
            .and_then(|touched| now.duration_since(touched).ok())
            .is_some_and(|age| age > max_age);
        if expired || index >= keep {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn is_scratch_folder(name: &str) -> bool {
    name.len() <= 200
        && name.contains('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Overwrites the same file for the same attachment name, so opening an
/// attachment repeatedly reuses one stable copy instead of piling up
/// numbered duplicates. The replacement is atomic: the destination never
/// contains a half-written file, and an open file handle elsewhere keeps
/// reading the copy it opened.
pub(crate) fn write_replacing_in_dir(
    directory: &Path,
    file_name: &str,
    bytes: &[u8],
) -> Result<PathBuf, AppError> {
    if !valid_single_file_name(file_name) {
        return Err(storage_error());
    }
    if !fs::metadata(directory).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(storage_error());
    }
    let destination = directory.join(file_name);
    write_atomically(&destination, bytes)?;
    Ok(destination)
}

fn link_or_create_unique(
    directory: &Path,
    file_name: &str,
    temporary: &Path,
    bytes: &[u8],
) -> std::io::Result<PathBuf> {
    let mut hard_link_supported = true;
    for attempt in 0..=MAX_COLLISION_ATTEMPTS {
        let candidate = directory.join(candidate_name(file_name, attempt));
        if hard_link_supported {
            match fs::hard_link(temporary, &candidate) {
                Ok(()) => return Ok(candidate),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::Unsupported | ErrorKind::PermissionDenied
                    ) =>
                {
                    hard_link_supported = false;
                }
                Err(error) => return Err(error),
            }
        }
        match write_create_new(&candidate, bytes) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    let (stem, ext) = split_stem_ext(file_name);
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let fallback = directory.join(format!("{stem} ({suffix}){ext}"));
    if hard_link_supported && fs::hard_link(temporary, &fallback).is_ok() {
        return Ok(fallback);
    }
    write_create_new(&fallback, bytes)?;
    Ok(fallback)
}

fn write_create_new(destination: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    Ok(())
}

/// Writes `bytes` to `destination`, replacing a regular file the user chose to
/// overwrite. A symbolic link at the destination is refused rather than
/// followed: the dialog shows the link's name, not where it leads.
pub(crate) fn write_atomically(destination: &Path, bytes: &[u8]) -> Result<(), AppError> {
    write_atomically_with_mode(destination, bytes, false)
}

/// Like [`write_atomically`], for files that hold a secret in readable form
/// (a recovery phrase): on Unix the file is created owner-only, since the
/// default umask would otherwise leave it group- and world-readable.
pub(crate) fn write_atomically_private(destination: &Path, bytes: &[u8]) -> Result<(), AppError> {
    write_atomically_with_mode(destination, bytes, true)
}

fn write_atomically_with_mode(
    destination: &Path,
    bytes: &[u8],
    owner_only: bool,
) -> Result<(), AppError> {
    let directory = destination.parent().ok_or_else(storage_error)?;
    let name = destination.file_name().ok_or_else(storage_error)?;
    match fs::symlink_metadata(destination) {
        Ok(metadata) if metadata.file_type().is_symlink() || metadata.is_dir() => {
            return Err(storage_error());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(storage_error()),
    }
    let temporary: PathBuf = directory.join(format!(
        ".{}.{}.part",
        name.to_string_lossy(),
        Uuid::new_v4()
    ));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        // A recovery phrase is a password in readable form; the default umask
        // would leave the file readable by other users on the same machine.
        #[cfg(unix)]
        if owner_only {
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        }
        // Windows has no equivalent mode on creation: ACLs inherit from the
        // destination folder, so there is nothing to tighten here.
        #[cfg(not(unix))]
        let _ = owner_only;
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|_| storage_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn names(directory: &Path) -> Vec<String> {
        let mut found: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        found.sort();
        found
    }

    #[test]
    fn writes_a_new_file_and_leaves_no_temporary_behind() {
        let directory = TempDir::new().unwrap();
        let destination = directory.path().join("报告.pdf");
        write_atomically(&destination, b"contents").unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"contents");
        assert_eq!(names(directory.path()), ["报告.pdf"]);
    }

    #[test]
    fn replaces_an_existing_regular_file_the_user_agreed_to_overwrite() {
        let directory = TempDir::new().unwrap();
        let destination = directory.path().join("a.txt");
        fs::write(&destination, b"old").unwrap();
        write_atomically(&destination, b"new").unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"new");
        assert_eq!(names(directory.path()), ["a.txt"]);
    }

    #[test]
    fn refuses_directories_and_missing_folders_without_leaving_files() {
        let directory = TempDir::new().unwrap();
        let folder = directory.path().join("taken");
        fs::create_dir(&folder).unwrap();
        assert!(write_atomically(&folder, b"x").is_err());
        assert!(write_atomically(&directory.path().join("no-such").join("a.txt"), b"x").is_err());
        assert!(write_atomically(Path::new("/"), b"x").is_err());
        assert_eq!(names(directory.path()), ["taken"]);
    }

    #[cfg(unix)]
    #[test]
    fn never_writes_through_a_symbolic_link() {
        let directory = TempDir::new().unwrap();
        let target = directory.path().join("precious.txt");
        fs::write(&target, b"keep").unwrap();
        let link = directory.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(write_atomically(&link, b"overwritten").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        let dangling = directory.path().join("dangling.txt");
        std::os::unix::fs::symlink(directory.path().join("absent"), &dangling).unwrap();
        assert!(write_atomically(&dangling, b"x").is_err());
        assert!(!directory.path().join("absent").exists());
    }

    #[test]
    fn write_unique_auto_numbers_collisions_without_overwriting() {
        let directory = TempDir::new().unwrap();
        let first = write_unique_in_dir(directory.path(), "报告.pdf", b"one").unwrap();
        let second = write_unique_in_dir(directory.path(), "报告.pdf", b"two").unwrap();
        let third = write_unique_in_dir(directory.path(), "报告.pdf", b"three").unwrap();
        assert_eq!(first.file_name().unwrap(), "报告.pdf");
        assert_eq!(second.file_name().unwrap(), "报告 (1).pdf");
        assert_eq!(third.file_name().unwrap(), "报告 (2).pdf");
        assert_eq!(fs::read(&first).unwrap(), b"one");
        assert_eq!(fs::read(&second).unwrap(), b"two");
        assert_eq!(fs::read(&third).unwrap(), b"three");
        assert_eq!(
            names(directory.path()),
            ["报告 (1).pdf", "报告 (2).pdf", "报告.pdf"]
        );
    }

    #[test]
    fn write_unique_handles_dot_and_extensionless_names() {
        let directory = TempDir::new().unwrap();
        let first = write_unique_in_dir(directory.path(), "notes", b"a").unwrap();
        let second = write_unique_in_dir(directory.path(), "notes", b"b").unwrap();
        let dot_first = write_unique_in_dir(directory.path(), ".env", b"c").unwrap();
        let dot_second = write_unique_in_dir(directory.path(), ".env", b"d").unwrap();
        assert_eq!(first.file_name().unwrap(), "notes");
        assert_eq!(second.file_name().unwrap(), "notes (1)");
        assert_eq!(dot_first.file_name().unwrap(), ".env");
        assert_eq!(dot_second.file_name().unwrap(), ".env (1)");
    }

    #[test]
    fn a_picked_name_without_an_extension_gets_the_one_being_saved() {
        let directory = TempDir::new().unwrap();
        let named = |name: &str, extension: &str| {
            with_extension_if_missing(directory.path().join(name), extension)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(named("测试邮件", "eml"), "测试邮件.eml");
        assert_eq!(named("测试邮件.eml", "eml"), "测试邮件.eml");
        assert_eq!(named("测试邮件.EML", "eml"), "测试邮件.EML");
        assert_eq!(named("报告.backup", "eml"), "报告.backup");
        assert_eq!(named("报告.2026", "eml"), "报告.2026");
    }

    #[cfg(unix)]
    #[test]
    fn write_unique_never_overwrites_or_follows_symlinks() {
        let directory = TempDir::new().unwrap();
        let target = directory.path().join("keep.txt");
        fs::write(&target, b"precious").unwrap();
        let link = directory.path().join("doc.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let saved = write_unique_in_dir(directory.path(), "doc.txt", b"new").unwrap();
        assert_eq!(saved.file_name().unwrap(), "doc (1).txt");
        assert_eq!(fs::read(&target).unwrap(), b"precious");
        assert_eq!(fs::read(&saved).unwrap(), b"new");
    }

    #[test]
    fn write_unique_rejects_traversal_and_missing_directories() {
        let directory = TempDir::new().unwrap();
        assert!(write_unique_in_dir(directory.path(), "../escape.txt", b"x").is_err());
        assert!(write_unique_in_dir(directory.path(), "a/b.txt", b"x").is_err());
        assert!(write_unique_in_dir(directory.path(), "..", b"x").is_err());
        assert!(write_unique_in_dir(&directory.path().join("missing"), "a.txt", b"x").is_err());
    }

    #[test]
    fn reveal_store_evicts_oldest_tokens_when_full() {
        let store = RevealStore::default();
        let first = store.register(PathBuf::from("/tmp/0"));
        for index in 1..=MAX_REVEAL_TOKENS {
            store.register(PathBuf::from(format!("/tmp/{index}")));
        }
        assert_eq!(store.resolve(&first), None);
    }

    #[test]
    fn a_scratch_folder_is_stable_per_attachment_and_rejects_odd_ids() {
        let one = scratch_folder_name("8d3a", "8d3a:2").unwrap();
        assert_eq!(one, "8d3a-8d3a-2");
        assert_eq!(scratch_folder_name("8d3a", "8d3a:2").unwrap(), one);
        assert_ne!(
            scratch_folder_name("8d3a", "8d3a:2").unwrap(),
            scratch_folder_name("8d3a", "8d3a:3").unwrap()
        );
        assert!(scratch_folder_name("8d3a", "../../etc").is_none());
        assert!(scratch_folder_name("8d3a", "8d3a:2/..").is_none());
        assert!(scratch_folder_name("", ":2").is_none());
    }

    #[test]
    fn executable_attachments_are_recognized_case_insensitively() {
        assert!(is_risky_attachment("setup.exe"));
        assert!(is_risky_attachment("Install.EXE"));
        assert!(is_risky_attachment("deploy.command"));
        assert!(is_risky_attachment("script.sh"));
        assert!(!is_risky_attachment("report.pdf"));
        assert!(!is_risky_attachment("notes"));
        assert!(!is_risky_attachment("archive.tar.gz"));
    }

    #[test]
    fn prune_keeps_recent_scratch_folders_and_leaves_other_files_alone() {
        let root = TempDir::new().unwrap();
        for index in 0..25 {
            let folder = root.path().join(format!("email-{index}"));
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("报告.pdf"), b"x").unwrap();
        }
        fs::write(root.path().join("keep.txt"), b"x").unwrap();
        prune_scratch_dirs(root.path(), 20, std::time::Duration::from_secs(3600));
        let remaining = names(root.path());
        assert!(remaining.contains(&"keep.txt".to_string()));
        assert_eq!(
            remaining.iter().filter(|name| name.contains('-')).count(),
            20
        );
    }

    #[test]
    fn prune_drops_folders_older_than_the_retention_window() {
        let root = TempDir::new().unwrap();
        let stale = root.path().join("email-old");
        fs::create_dir(&stale).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        prune_scratch_dirs(root.path(), 20, std::time::Duration::from_millis(1));
        assert!(!stale.exists());
    }
}
