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

/// The extension of a suggested file name, keeping `tar.gz`-style pairs whole.
/// Text after a dot that is not a plain extension (`Invoice No. 12`) is none.
fn suggested_extension(file_name: &str) -> Option<&str> {
    let (stem, dotted) = split_stem_ext(file_name);
    let extension = dotted.strip_prefix('.')?;
    if extension.is_empty() || !extension.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let (_, inner) = split_stem_ext(stem);
    if inner.eq_ignore_ascii_case(".tar") {
        return Some(&file_name[stem.len() - inner.len() + 1..]);
    }
    Some(extension)
}

/// Where an attachment goes once the save dialog closes: the picked path, plus
/// the suggested name's extension when the user typed a name without one. The
/// dialog only asked about replacing the name as typed, so a completed name
/// that is already taken gets a number instead of replacing that file.
pub(crate) fn picked_destination(picked: PathBuf, suggested_name: &str) -> PathBuf {
    let Some(extension) = suggested_extension(suggested_name) else {
        return picked;
    };
    let completed = with_extension_if_missing(picked.clone(), extension);
    if completed == picked {
        return picked;
    }
    let Some(name) = completed.file_name().and_then(|name| name.to_str()) else {
        return picked;
    };
    (0..=MAX_COLLISION_ATTEMPTS)
        .map(|attempt| completed.with_file_name(candidate_name(name, attempt)))
        .find(|candidate| {
            fs::symlink_metadata(candidate).is_err_and(|error| error.kind() == ErrorKind::NotFound)
        })
        .unwrap_or(picked)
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
    write_atomically_with_mode(destination, false, |file| file.write_all(bytes))
}

/// Like [`write_atomically`], for streaming writes that avoid buffering the
/// full payload in memory before saving.
pub(crate) fn write_atomically_with(
    destination: &Path,
    write: impl FnOnce(&mut fs::File) -> std::io::Result<()>,
) -> Result<(), AppError> {
    write_atomically_with_mode(destination, false, write)
}

/// Like [`write_atomically`], for files that hold a secret in readable form
/// (a recovery phrase): on Unix the file is created owner-only, since the
/// default umask would otherwise leave it group- and world-readable.
pub(crate) fn write_atomically_private(destination: &Path, bytes: &[u8]) -> Result<(), AppError> {
    write_atomically_with_mode(destination, true, |file| file.write_all(bytes))
}

fn write_atomically_with_mode(
    destination: &Path,
    owner_only: bool,
    write: impl FnOnce(&mut fs::File) -> std::io::Result<()>,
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
        write(&mut file)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|_| storage_error())
}

/// Streams chunks into a temporary `.part` file next to `destination`, refusing
/// symlinks and directories. Dropping without calling [`Self::commit`] removes
/// the temporary file so cancelled or failed exports leave no partial output.
pub(crate) struct StreamTempFile {
    destination: PathBuf,
    temporary: PathBuf,
    writer: Option<std::io::BufWriter<fs::File>>,
    committed: bool,
}

impl StreamTempFile {
    pub(crate) fn create(destination: PathBuf) -> Result<Self, AppError> {
        let directory = destination.parent().ok_or_else(storage_error)?;
        let name = destination.file_name().ok_or_else(storage_error)?;
        match fs::symlink_metadata(&destination) {
            Ok(metadata) if metadata.file_type().is_symlink() || metadata.is_dir() => {
                return Err(storage_error());
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(storage_error()),
        }
        let temporary = directory.join(format!(
            ".{}.{}.part",
            name.to_string_lossy(),
            Uuid::new_v4()
        ));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|_| storage_error())?;
        Ok(Self {
            destination,
            temporary,
            writer: Some(std::io::BufWriter::new(file)),
            committed: false,
        })
    }

    pub(crate) fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), AppError> {
        let writer = self.writer.as_mut().ok_or_else(storage_error)?;
        writer.write_all(bytes).map_err(|_| storage_error())
    }

    pub(crate) fn commit(mut self) -> Result<(), AppError> {
        let mut writer = self.writer.take().ok_or_else(storage_error)?;
        let result = (|| -> std::io::Result<()> {
            writer.flush()?;
            let file = writer.into_inner().map_err(|err| err.into_error())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&self.temporary, &self.destination)
        })();
        if result.is_ok() {
            self.committed = true;
            Ok(())
        } else {
            let _ = fs::remove_file(&self.temporary);
            Err(storage_error())
        }
    }
}

impl StreamTempFile {
    /// Creates a temporary file in `directory` for a save whose final name is
    /// chosen when it commits (collision numbering avoids overwriting).
    pub(crate) fn create_in(directory: &Path) -> Result<Self, AppError> {
        if !fs::metadata(directory).is_ok_and(|metadata| metadata.is_dir()) {
            return Err(storage_error());
        }
        let temporary = directory.join(format!(".mailx-{}.part", Uuid::new_v4().simple()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|_| storage_error())?;
        Ok(Self {
            destination: PathBuf::new(),
            temporary,
            writer: Some(std::io::BufWriter::new(file)),
            committed: false,
        })
    }

    /// Writes the temporary file into `directory` under `file_name`, numbering
    /// collisions like [`write_unique_in_dir`] and never overwriting an
    /// existing file.
    pub(crate) fn commit_unique(
        mut self,
        directory: &Path,
        file_name: &str,
    ) -> Result<PathBuf, AppError> {
        if !valid_single_file_name(file_name) {
            return Err(storage_error());
        }
        let mut writer = self.writer.take().ok_or_else(storage_error)?;
        let flushed = (|| -> std::io::Result<()> {
            writer.flush()?;
            let file = writer.into_inner().map_err(|error| error.into_error())?;
            file.sync_all()
        })();
        if flushed.is_err() {
            let _ = fs::remove_file(&self.temporary);
            return Err(storage_error());
        }
        let outcome = link_or_create_unique_streaming(directory, file_name, &self.temporary);
        let _ = fs::remove_file(&self.temporary);
        self.committed = true;
        outcome.map_err(|_| storage_error())
    }
}

/// Like [`link_or_create_unique`], for content that already sits in
/// `temporary` and must not be copied into memory first.
fn link_or_create_unique_streaming(
    directory: &Path,
    file_name: &str,
    temporary: &Path,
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
        match copy_create_new(temporary, &candidate) {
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
    copy_create_new(temporary, &fallback)?;
    Ok(fallback)
}

fn copy_create_new(temporary: &Path, destination: &Path) -> std::io::Result<()> {
    let mut source = fs::File::open(temporary)?;
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    let copied = std::io::copy(&mut source, &mut target).and_then(|_| target.sync_all());
    drop(target);
    drop(source);
    if let Err(error) = copied {
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    Ok(())
}

impl Drop for StreamTempFile {
    fn drop(&mut self) {
        self.writer.take();
        if !self.committed {
            let _ = fs::remove_file(&self.temporary);
        }
    }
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

    #[test]
    fn a_renamed_attachment_keeps_its_original_extension() {
        let directory = TempDir::new().unwrap();
        let saved_as = |typed: &str, suggested: &str| {
            picked_destination(directory.path().join(typed), suggested)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(saved_as("合同", "报价单.pdf"), "合同.pdf");
        assert_eq!(saved_as("合同", "报价单.PDF"), "合同.PDF");
        assert_eq!(saved_as("备份", "logs.tar.gz"), "备份.tar.gz");
        // A name the user gave an extension is left as typed.
        assert_eq!(saved_as("报价单.pdf", "报价单.pdf"), "报价单.pdf");
        assert_eq!(saved_as("合同.txt", "报价单.pdf"), "合同.txt");
        // Nothing to add when the attachment has no real extension.
        for suggested in [
            "README",
            ".env",
            "Invoice No. 12",
            "a.b/c",
            "a.b\\c",
            "end.",
        ] {
            assert_eq!(saved_as("合同", suggested), "合同", "{suggested}");
        }
    }

    #[test]
    fn a_completed_attachment_name_never_replaces_an_unconfirmed_file() {
        let directory = TempDir::new().unwrap();
        let existing = directory.path().join("合同.pdf");
        fs::write(&existing, b"precious").unwrap();

        let destination = picked_destination(directory.path().join("合同"), "报价单.pdf");
        assert_eq!(destination, directory.path().join("合同 (1).pdf"));
        write_atomically(&destination, b"new").unwrap();
        assert_eq!(fs::read(&existing).unwrap(), b"precious");

        // The dialog already confirmed replacing a name typed in full.
        assert_eq!(picked_destination(existing.clone(), "报价单.pdf"), existing);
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
    fn stream_temp_file_commits_atomically_and_cleans_up_on_drop() {
        let directory = TempDir::new().unwrap();
        let committed = directory.path().join("archive.mbox");
        let mut writer = StreamTempFile::create(committed.clone()).unwrap();
        writer.write_chunk(b"From a@example.test\n").unwrap();
        writer.write_chunk(b"Subject: One\n\nBody\n").unwrap();
        writer.commit().unwrap();
        assert_eq!(
            fs::read(&committed).unwrap(),
            b"From a@example.test\nSubject: One\n\nBody\n"
        );
        assert_eq!(names(directory.path()), ["archive.mbox"]);

        let cancelled = directory.path().join("cancelled.mbox");
        let mut aborted = StreamTempFile::create(cancelled.clone()).unwrap();
        aborted.write_chunk(b"partial data").unwrap();
        drop(aborted);
        assert!(!cancelled.exists());
        assert_eq!(names(directory.path()), ["archive.mbox"]);
    }

    #[cfg(unix)]
    #[test]
    fn stream_temp_file_refuses_symlinks_and_directories() {
        let directory = TempDir::new().unwrap();
        let target = directory.path().join("keep.mbox");
        fs::write(&target, b"keep").unwrap();
        let link = directory.path().join("link.mbox");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(StreamTempFile::create(link).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep");

        let sub = directory.path().join("subdir");
        fs::create_dir(&sub).unwrap();
        assert!(StreamTempFile::create(sub).is_err());
    }
}
