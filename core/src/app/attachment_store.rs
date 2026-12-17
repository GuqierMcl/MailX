//! The local copies MailX creates when an attachment is opened with the system
//! default program.
//!
//! Everything here is host-neutral filesystem work, so it can be tested without
//! a window. The copy lives in MailX's own data directory — never in the user's
//! download folder — under a folder per attachment, so two attachments that
//! share a file name cannot overwrite each other:
//!
//! ```text
//! opened-attachments/
//! ├── index.json                 last successful open, per copy
//! ├── <email id>/
//! │   ├── p2/                    part 2 of the stored message
//! │   │   └── report.pdf
//! │   └── d1/                    attachment 1 of the decrypted message
//! │       └── report.pdf
//! ```
//!
//! A regular attachment and a decrypted one keep separate keys (`p` and `d`)
//! because their indexes come from different MIME entities and would otherwise
//! collide. The copies are plaintext files, including decrypted ones, so the
//! retention window in [`crate::settings::AttachmentStorageSettings`] applies to
//! all of them, and the retention is measured from the last successful open —
//! never from a file timestamp, which any other program can change.
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{AppError, ErrorCode};

/// Folder inside the data directory that holds every opened copy.
pub const OPENED_ATTACHMENTS_DIR: &str = "opened-attachments";

const INDEX_FILE_NAME: &str = "index.json";
const INDEX_VERSION: u32 = 1;
const MAX_EMAIL_BYTES: usize = 128;
const MAX_FILE_NAME_BYTES: usize = 180;
const MAX_COLLISION_ATTEMPTS: usize = 100;
const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

fn storage_error() -> AppError {
    AppError::new(ErrorCode::StorageUnavailable)
}

fn internal_error() -> AppError {
    AppError::new(ErrorCode::Internal)
}

/// Unix seconds, the clock the retention window is measured with.
pub fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Which attachment a copy belongs to.
///
/// The directory components are built here and validated, never taken from the
/// webview: the caller names an attachment through the core, and the parts of
/// the identity that reach the filesystem only accept the characters an email
/// id and a part number can contain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentCopyKey {
    email: String,
    part: String,
}

impl AttachmentCopyKey {
    /// An attachment of the stored message, by the part index in its id.
    pub fn regular(email_id: &str, part_index: u32) -> Result<Self, AppError> {
        Self::new(email_id, format!("p{part_index}"))
    }

    /// An attachment of an OpenPGP-encrypted message, by the index the decrypted
    /// message lists. Kept apart from [`Self::regular`] on purpose.
    pub fn decrypted(email_id: &str, index: u32) -> Result<Self, AppError> {
        Self::new(email_id, format!("d{index}"))
    }

    fn new(email_id: &str, part: String) -> Result<Self, AppError> {
        let email = email_component(email_id).ok_or_else(storage_error)?;
        Ok(Self {
            email: email.to_owned(),
            part,
        })
    }

    /// `<email id>/<part>` below the store root.
    pub fn relative_dir(&self) -> String {
        format!("{}/{}", self.email, self.part)
    }

    fn directory(&self, root: &Path) -> PathBuf {
        root.join(&self.email).join(&self.part)
    }
}

/// An email id is a single path component: letters, digits, `-` and `_` only.
fn email_component(email_id: &str) -> Option<&str> {
    let bytes = email_id.as_bytes();
    let valid = !bytes.is_empty()
        && bytes.len() <= MAX_EMAIL_BYTES
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-' || *byte == b'_');
    valid.then_some(email_id)
}

/// A file name that stays inside its own folder.
fn valid_file_name(file_name: &str) -> bool {
    !file_name.is_empty()
        && file_name != "."
        && file_name != ".."
        && file_name.len() <= MAX_FILE_NAME_BYTES
        && !file_name.contains('/')
        && !file_name.contains('\\')
        && !file_name.contains('\0')
}

fn split_stem_ext(file_name: &str) -> (&str, &str) {
    match file_name.rfind('.') {
        Some(index) if index > 0 => (&file_name[..index], &file_name[index..]),
        _ => (file_name, ""),
    }
}

/// What the store remembers about one copy. Only what the retention window
/// and protected reuse need: where it is, when it was last opened, how big it
/// was, what type it claimed, and whether it is protected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyRecord {
    file_name: String,
    last_opened_at: i64,
    size: u64,
    read_only: bool,
    #[serde(default)]
    mime_type: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct IndexFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, CopyRecord>,
}

/// What a stage request needs to know.
pub struct StageRequest<'a> {
    pub key: &'a AttachmentCopyKey,
    pub file_name: &'a str,
    pub mime_type: &'a str,
    pub bytes: &'a [u8],
    /// Mark the copy read-only once it is written.
    pub read_only: bool,
    /// Unix seconds to record as the last successful open.
    pub opened_at: i64,
}

/// Where the attachment now is, and whether an existing copy was reused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedCopy {
    pub path: PathBuf,
    pub reused: bool,
}

/// An existing local copy whose read-only protection is still in effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtectedCopy {
    pub path: PathBuf,
    pub file_name: String,
    pub mime_type: String,
    pub size: u64,
}

/// What one cleanup pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CleanupReport {
    pub removed: u64,
    pub freed_bytes: u64,
    /// Copies that could not be removed, usually because another program still
    /// has them open. They are retried on the next pass.
    pub skipped: u64,
}

/// Space the copies take, as recorded by the index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageUsage {
    pub file_count: u64,
    pub total_bytes: u64,
}

/// What moving the copies to another folder did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelocateReport {
    pub moved: u64,
    /// Copies another program still holds open; they stay where they were.
    pub skipped: u64,
}

/// The copies under one data directory.
pub struct OpenedAttachmentStore {
    root: PathBuf,
    index: Mutex<Option<IndexFile>>,
}

impl OpenedAttachmentStore {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            index: Mutex::new(None),
        }
    }

    /// The folder the copies live in, for the settings page.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Writes the attachment where its copy belongs and remembers the open.
    ///
    /// An intact copy of the same size is reused instead of rewritten, so a
    /// file another program already has open is not touched. A copy that is
    /// missing, truncated or of a different size is replaced atomically; when
    /// the existing file cannot be replaced (Windows refuses to replace a file
    /// that is open), a numbered sibling is written instead of deleting it.
    pub fn stage(&self, request: StageRequest<'_>) -> Result<StagedCopy, AppError> {
        if !valid_file_name(request.file_name) {
            return Err(storage_error());
        }
        let directory = request.key.directory(&self.root);
        fs::create_dir_all(&directory).map_err(|_| storage_error())?;
        if !real_directory(&self.root) || !real_directory(&directory) {
            return Err(storage_error());
        }
        let destination = directory.join(request.file_name);
        let mut guard = self.index.lock().map_err(|_| internal_error())?;
        let index = self.load(&mut guard);
        let entry_key = request.key.relative_dir();
        // A copy that was meant to be protected but is no longer read-only may
        // have been changed while unprotected, so fresh bytes replace it.
        let reusable = index.entries.get(&entry_key).is_some_and(|record| {
            is_intact(&destination, record, request.bytes.len())
                && (!request.read_only || (record.read_only && reusable_read_only(&destination)))
        });
        let path = if reusable {
            destination
        } else {
            match write_copy(
                &directory,
                request.file_name,
                request.bytes,
                request.read_only,
            ) {
                Ok(path) => path,
                Err(error) => return Err(error),
            }
        };
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(storage_error)?
            .to_owned();
        index.entries.insert(
            entry_key,
            CopyRecord {
                file_name,
                last_opened_at: request.opened_at,
                size: request.bytes.len() as u64,
                read_only: reusable_read_only(&path),
                mime_type: request.mime_type.to_owned(),
            },
        );
        if let Err(error) = self.save(&index) {
            // The open did not happen yet: leave nothing behind that the
            // retention window would not know about.
            if !reusable {
                let _ = remove_copy(&path);
            }
            return Err(error);
        }
        Ok(StagedCopy {
            path,
            reused: reusable,
        })
    }

    /// An existing copy that still has its read-only protection in effect and
    /// matches the recorded size. Opening it can skip downloading the attachment
    /// again; when protection was cleared or the file changed, returns `None`
    /// so the caller fetches fresh bytes and restores protection.
    pub fn protected_copy(&self, key: &AttachmentCopyKey) -> Option<ProtectedCopy> {
        let mut guard = self.index.lock().ok()?;
        let index = self.load(&mut guard);
        let record = index.entries.get(&key.relative_dir())?;
        if !record.read_only {
            return None;
        }
        let path = key.directory(&self.root).join(&record.file_name);
        let metadata = fs::symlink_metadata(&path).ok()?;
        if !metadata.file_type().is_file()
            || metadata.len() != record.size
            || !reusable_read_only(&path)
        {
            return None;
        }
        Some(ProtectedCopy {
            path,
            file_name: record.file_name.clone(),
            mime_type: if record.mime_type.is_empty() {
                "application/octet-stream".to_owned()
            } else {
                record.mime_type.clone()
            },
            size: record.size,
        })
    }

    /// Moves the retention deadline forward after an existing copy was opened.
    pub fn mark_opened(&self, key: &AttachmentCopyKey, opened_at: i64) -> Result<(), AppError> {
        let mut guard = self.index.lock().map_err(|_| internal_error())?;
        let index = self.load(&mut guard);
        let Some(record) = index.entries.get_mut(&key.relative_dir()) else {
            return Ok(());
        };
        record.last_opened_at = opened_at;
        self.save(index)
    }

    /// Removes every copy whose retention window passed, plus stale duplicates
    /// left by a replace that had to fall back to a numbered name. Files another
    /// program still holds open are skipped and retried next time.
    pub fn cleanup(&self, retention_days: u32, now: i64) -> CleanupReport {
        let mut report = CleanupReport::default();
        let mut guard = match self.index.lock() {
            Ok(guard) => guard,
            Err(_) => return report,
        };
        let index = self.load(&mut guard);
        let cutoff = now.saturating_sub(i64::from(retention_days) * SECONDS_PER_DAY);
        let keys: Vec<String> = index.entries.keys().cloned().collect();
        for key in keys {
            let Some(record) = index.entries.get(&key).cloned() else {
                continue;
            };
            let directory = self.root.join(&key);
            let path = directory.join(&record.file_name);
            if record.last_opened_at > cutoff {
                remove_stale_copies(&directory, &record.file_name, &mut report);
                continue;
            }
            if !path.exists() {
                // Already gone: only the record is left.
                index.entries.remove(&key);
                remove_empty_dirs(&directory, &self.root);
                continue;
            }
            if !remove_copy(&path) {
                report.skipped += 1;
                continue;
            }
            report.removed += 1;
            report.freed_bytes += record.size;
            // A replace that had to fall back to a numbered name may have left
            // another copy behind in the same folder.
            remove_stale_copies(&directory, "", &mut report);
            index.entries.remove(&key);
            remove_empty_dirs(&directory, &self.root);
        }
        remove_legacy_directories(&self.root, retention_days, &mut report);
        let _ = self.save(&index);
        report
    }

    /// Copies on disk, as the index knows them.
    pub fn usage(&self) -> StorageUsage {
        let mut usage = StorageUsage::default();
        let Ok(mut guard) = self.index.lock() else {
            return usage;
        };
        let index = self.load(&mut guard);
        for (key, record) in &index.entries {
            let path = self.root.join(key).join(&record.file_name);
            if let Ok(metadata) = fs::symlink_metadata(&path)
                && metadata.file_type().is_file()
            {
                usage.file_count += 1;
                usage.total_bytes += metadata.len();
            }
        }
        usage
    }

    /// Applies the read-only setting to every copy already on disk, including
    /// ones written before the setting existed. Reports a failure instead of
    /// claiming success: a copy that could not be protected is named by count,
    /// and the user is told the change did not fully apply.
    pub fn apply_read_only(&self, read_only: bool) -> Result<u64, AppError> {
        let mut guard = self.index.lock().map_err(|_| internal_error())?;
        let index = self.load(&mut guard);
        let mut applied = 0u64;
        let mut failed = 0u64;
        let mut changed = false;
        for (key, record) in index.entries.iter_mut() {
            let path = self.root.join(key).join(&record.file_name);
            match set_read_only(&path, read_only) {
                Ok(true) => {
                    applied += 1;
                    if record.read_only != read_only {
                        record.read_only = read_only;
                        changed = true;
                    }
                }
                Ok(false) => {}
                Err(_) => failed += 1,
            }
        }
        if changed {
            self.save(index)?;
        }
        if failed > 0 {
            return Err(storage_error());
        }
        Ok(applied)
    }

    /// Moves every tracked copy into `new_root`, keeping the same layout, so
    /// changing the storage folder does not leave managed plaintext behind. A
    /// copy another program holds open stays where it was and is reported as
    /// skipped; the next pass after it is closed moves nothing automatically.
    pub fn relocate_to(&self, new_root: &Path) -> Result<RelocateReport, AppError> {
        let mut report = RelocateReport::default();
        let mut guard = self.index.lock().map_err(|_| internal_error())?;
        let index = self.load(&mut guard);
        let target = OpenedAttachmentStore::new(new_root.to_path_buf());
        let mut moved_entries = BTreeMap::new();
        let keys: Vec<String> = index.entries.keys().cloned().collect();
        for key in keys {
            let Some(record) = index.entries.get(&key).cloned() else {
                continue;
            };
            let source = self.root.join(&key).join(&record.file_name);
            if !source.exists() {
                index.entries.remove(&key);
                continue;
            }
            let directory = new_root.join(&key);
            let destination = directory.join(&record.file_name);
            let moved = fs::create_dir_all(&directory).is_ok()
                && move_file(&source, &destination)
                && set_read_only(&destination, record.read_only).is_ok();
            if !moved {
                report.skipped += 1;
                continue;
            }
            report.moved += 1;
            moved_entries.insert(key.clone(), record);
            index.entries.remove(&key);
            remove_empty_dirs(&self.root.join(&key), &self.root);
        }
        let target_index = IndexFile {
            version: INDEX_VERSION,
            entries: moved_entries,
        };
        target.save(&target_index)?;
        self.save(index)?;
        Ok(report)
    }

    fn load<'a>(&self, slot: &'a mut Option<IndexFile>) -> &'a mut IndexFile {
        let index = slot.get_or_insert_with(|| self.read_index());
        index.version = INDEX_VERSION;
        index
    }

    fn read_index(&self) -> IndexFile {
        fs::read(self.root.join(INDEX_FILE_NAME))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<IndexFile>(&bytes).ok())
            .filter(|index| index.version == INDEX_VERSION)
            .unwrap_or_default()
    }

    fn save(&self, index: &IndexFile) -> Result<(), AppError> {
        fs::create_dir_all(&self.root).map_err(|_| storage_error())?;
        let mut text = serde_json::to_vec(index).map_err(|_| internal_error())?;
        text.push(b'\n');
        let temporary = self
            .root
            .join(format!(".{INDEX_FILE_NAME}.{}.tmp", Uuid::new_v4()));
        let result = (|| -> std::io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            file.write_all(&text)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, self.root.join(INDEX_FILE_NAME))
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result.map_err(|_| storage_error())
    }
}

/// True when the recorded copy is still there, unchanged in size.
fn is_intact(path: &Path, record: &CopyRecord, expected_size: usize) -> bool {
    let same_name =
        path.file_name().and_then(|name| name.to_str()) == Some(record.file_name.as_str());
    same_name
        && record.size == expected_size as u64
        && fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.file_type().is_file() && metadata.len() == record.size)
}

fn reusable_read_only(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.permissions().readonly())
        .unwrap_or(false)
}

/// Writes `bytes` as `file_name`, never through a symbolic link and never
/// destroying a copy that could not be replaced.
fn write_copy(
    directory: &Path,
    file_name: &str,
    bytes: &[u8],
    read_only: bool,
) -> Result<PathBuf, AppError> {
    let temporary = directory.join(format!(".{}.{}.part", file_name, Uuid::new_v4()));
    let written = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(storage_error());
    }
    if read_only && set_read_only(&temporary, true).is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(storage_error());
    }
    let destination = directory.join(file_name);
    // A copy this feature marked read-only must be made writable before it can
    // be replaced; the file itself is ours, so this is not a privilege change.
    if fs::symlink_metadata(&destination).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        let _ = fs::remove_file(&temporary);
        return Err(storage_error());
    }
    let _ = set_read_only(&destination, false);
    if fs::rename(&temporary, &destination).is_ok() {
        return Ok(destination);
    }
    // The existing copy is held open by another program, or the file system
    // refuses the replacement: write a numbered sibling instead of deleting it.
    let (stem, extension) = split_stem_ext(file_name);
    for attempt in 1..=MAX_COLLISION_ATTEMPTS {
        let candidate = directory.join(format!("{stem} ({attempt}){extension}"));
        if candidate.exists() {
            continue;
        }
        if fs::rename(&temporary, &candidate).is_ok() {
            return Ok(candidate);
        }
        break;
    }
    let _ = fs::remove_file(&temporary);
    Err(storage_error())
}

/// Regular files in `directory` other than `keep`, left behind by a replace
/// that had to fall back to a numbered name.
fn remove_stale_copies(directory: &Path, keep: &str, report: &mut CleanupReport) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !metadata.file_type().is_file() || entry.file_name().to_string_lossy() == keep {
            continue;
        }
        if remove_copy(&entry.path()) {
            report.removed += 1;
            report.freed_bytes += metadata.len();
        } else {
            report.skipped += 1;
        }
    }
}

/// Removes the copies an earlier version wrote as `opened-attachments/<id>/`
/// directly, which the current layout never produces. They carry no record, so
/// their folder timestamp is the only age available; that exception is limited
/// to this migration path.
fn remove_legacy_directories(root: &Path, retention_days: u32, report: &mut CleanupReport) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let max_age = std::time::Duration::from_secs(i64::from(retention_days).max(0) as u64 * 86_400);
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        // The current layout keeps only directories at this level; a folder that
        // holds a file directly was written by the earlier layout.
        let holds_file = fs::read_dir(&path).is_ok_and(|children| {
            children.flatten().any(|child| {
                fs::symlink_metadata(child.path())
                    .is_ok_and(|metadata| metadata.file_type().is_file())
            })
        });
        if !holds_file {
            continue;
        }
        let old_enough = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > max_age);
        if !old_enough {
            continue;
        }
        if fs::remove_dir_all(&path).is_ok() {
            report.removed += 1;
        } else {
            report.skipped += 1;
        }
    }
}

fn remove_empty_dirs(directory: &Path, root: &Path) {
    let _ = fs::remove_dir(directory);
    if let Some(parent) = directory.parent()
        && parent != root
    {
        let _ = fs::remove_dir(parent);
    }
}

fn real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
}

/// Marks a copy read-only, or restores ordinary write access. `Ok(false)` means
/// there was no regular file to change.
#[cfg(unix)]
fn set_read_only(path: &Path, read_only: bool) -> std::io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Ok(false);
    };
    if !metadata.file_type().is_file() {
        return Ok(false);
    }
    let mode = if read_only { 0o444 } else { 0o644 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(true)
}

/// Windows has no permission bit for this: the read-only attribute is the one a
/// file association respects, and MailX clears it again before it cleans up.
#[cfg(not(unix))]
fn set_read_only(path: &Path, read_only: bool) -> std::io::Result<bool> {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Ok(false);
    };
    if !metadata.file_type().is_file() {
        return Ok(false);
    }
    let mut permissions = metadata.permissions();
    permissions.set_readonly(read_only);
    fs::set_permissions(path, permissions)?;
    Ok(true)
}

/// Renames a file, falling back to a copy when the destination is on another
/// file system.
fn move_file(source: &Path, destination: &Path) -> bool {
    if fs::rename(source, destination).is_ok() {
        return true;
    }
    if fs::copy(source, destination).is_err() {
        return false;
    }
    fs::remove_file(source).is_ok()
}

/// Removes one copy, first dropping its write protection. A file another
/// program still has open only fails here, and is retried on the next pass.
fn remove_copy(path: &Path) -> bool {
    let _ = set_read_only(path, false);
    fs::remove_file(path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const EMAIL_A: &str = "8d3a6c1f-0b7e-4d2a-9f21-7a5c0d9e4b11";
    const EMAIL_B: &str = "1f0d9c2b-7a44-4b8e-8f10-2c6d5e9a3b77";

    fn store() -> (TempDir, OpenedAttachmentStore) {
        let directory = TempDir::new().unwrap();
        let store = OpenedAttachmentStore::new(directory.path().join(OPENED_ATTACHMENTS_DIR));
        (directory, store)
    }

    fn stage_regular(
        store: &OpenedAttachmentStore,
        email: &str,
        part: u32,
        bytes: &[u8],
    ) -> StagedCopy {
        store
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(email, part).unwrap(),
                file_name: "report.pdf",
                mime_type: "application/pdf",
                bytes,
                read_only: false,
                opened_at: 1_000,
            })
            .unwrap()
    }

    #[test]
    fn two_attachments_with_the_same_name_never_share_a_copy() {
        let (_directory, store) = store();
        let first = stage_regular(&store, EMAIL_A, 1, b"one");
        let second = stage_regular(&store, EMAIL_A, 2, b"two");
        let other_mail = stage_regular(&store, EMAIL_B, 1, b"three");
        assert_ne!(first.path, second.path);
        assert_ne!(first.path, other_mail.path);
        assert_eq!(fs::read(&first.path).unwrap(), b"one");
        assert_eq!(fs::read(&second.path).unwrap(), b"two");
        assert_eq!(fs::read(&other_mail.path).unwrap(), b"three");
        assert!(first.path.ends_with(format!("{EMAIL_A}/p1/report.pdf")));
    }

    #[test]
    fn a_decrypted_attachment_never_collides_with_a_stored_one() {
        let (_directory, store) = store();
        let stored = stage_regular(&store, EMAIL_A, 1, b"stored");
        let decrypted = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::decrypted(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                mime_type: "application/pdf",
                bytes: b"decrypted",
                read_only: false,
                opened_at: 1_000,
            })
            .unwrap();
        assert_ne!(stored.path, decrypted.path);
        assert!(decrypted.path.ends_with(format!("{EMAIL_A}/d1/report.pdf")));
        assert_eq!(fs::read(&decrypted.path).unwrap(), b"decrypted");
    }

    #[test]
    fn opening_the_same_attachment_again_reuses_its_copy() {
        let (_directory, store) = store();
        let first = stage_regular(&store, EMAIL_A, 1, b"one");
        assert!(!first.reused);
        let second = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                mime_type: "application/pdf",
                bytes: b"one",
                read_only: false,
                opened_at: 2_000,
            })
            .unwrap();
        assert!(second.reused);
        assert_eq!(second.path, first.path);
        assert_eq!(store.usage().file_count, 1);
    }

    #[test]
    fn a_changed_size_replaces_the_copy_in_place() {
        let (_directory, store) = store();
        let first = stage_regular(&store, EMAIL_A, 1, b"one");
        let second = stage_regular(&store, EMAIL_A, 1, b"one and more");
        assert!(!second.reused);
        assert_eq!(second.path, first.path);
        assert_eq!(fs::read(&second.path).unwrap(), b"one and more");
    }

    #[test]
    fn an_unsafe_name_or_identity_is_refused() {
        let (_directory, store) = store();
        for name in ["../escape.pdf", "a/b.pdf", "..", "", "a\\b.pdf"] {
            assert!(
                store
                    .stage(StageRequest {
                        key: &AttachmentCopyKey::regular(EMAIL_A, 1).unwrap(),
                        file_name: name,
                        mime_type: "application/pdf",
                        bytes: b"x",
                        read_only: false,
                        opened_at: 1_000,
                    })
                    .is_err(),
                "{name}"
            );
        }
        assert!(AttachmentCopyKey::regular("../../etc", 1).is_err());
        assert!(AttachmentCopyKey::regular("", 1).is_err());
        assert!(AttachmentCopyKey::regular("a:b", 1).is_err());
        assert!(!store.root().exists() || store.usage().file_count == 0);
    }

    #[test]
    fn expired_copies_are_removed_and_recent_ones_kept() {
        let (_directory, store) = store();
        let old = stage_regular(&store, EMAIL_A, 1, b"old");
        let recent = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(EMAIL_B, 1).unwrap(),
                file_name: "report.pdf",
                mime_type: "application/pdf",
                bytes: b"recent",
                read_only: false,
                opened_at: 40 * SECONDS_PER_DAY,
            })
            .unwrap();
        let report = store.cleanup(30, 41 * SECONDS_PER_DAY);
        assert_eq!(report.removed, 1);
        assert_eq!(report.freed_bytes, 3);
        assert!(!old.path.exists());
        assert!(recent.path.exists());
        assert_eq!(store.usage().file_count, 1);
    }

    #[test]
    fn cleanup_keeps_everything_inside_the_window() {
        let (_directory, store) = store();
        let copy = stage_regular(&store, EMAIL_A, 1, b"one");
        let report = store.cleanup(7, 1_000 + 6 * SECONDS_PER_DAY);
        assert_eq!(report.removed, 0);
        assert!(copy.path.exists());
    }

    #[test]
    fn the_last_open_is_what_keeps_a_copy_alive() {
        let (_directory, store) = store();
        let copy = stage_regular(&store, EMAIL_A, 1, b"one");
        // Opening it again moves the deadline, even though the file is untouched.
        store
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                mime_type: "application/pdf",
                bytes: b"one",
                read_only: false,
                opened_at: 30 * SECONDS_PER_DAY,
            })
            .unwrap();
        let report = store.cleanup(30, 31 * SECONDS_PER_DAY);
        assert_eq!(report.removed, 0);
        assert!(copy.path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn read_only_protects_copies_and_mailx_can_still_clear_them() {
        use std::os::unix::fs::PermissionsExt;
        let (_directory, store) = store();
        let copy = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                mime_type: "application/pdf",
                bytes: b"one",
                read_only: true,
                opened_at: 1_000,
            })
            .unwrap();
        let mode = fs::metadata(&copy.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o222, 0);

        assert_eq!(store.apply_read_only(false).unwrap(), 1);
        let mode = fs::metadata(&copy.path).unwrap().permissions().mode();
        assert_ne!(mode & 0o200, 0);

        assert_eq!(store.apply_read_only(true).unwrap(), 1);
        let report = store.cleanup(30, 60 * SECONDS_PER_DAY);
        assert_eq!(report.removed, 1);
        assert_eq!(report.skipped, 0);
        assert!(!copy.path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn an_unprotected_copy_is_rewritten_when_protection_is_requested() {
        use std::os::unix::fs::PermissionsExt;
        let (_directory, store) = store();
        let copy = stage_regular(&store, EMAIL_A, 1, b"one");
        assert_ne!(
            fs::metadata(&copy.path).unwrap().permissions().mode() & 0o200,
            0
        );

        let protected = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                mime_type: "application/pdf",
                bytes: b"fresh",
                read_only: true,
                opened_at: 2_000,
            })
            .unwrap();
        assert!(!protected.reused);
        assert_eq!(fs::read(&protected.path).unwrap(), b"fresh");
        let mode = fs::metadata(&protected.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o222, 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_protected_copy_is_reused_without_fetching_new_bytes() {
        use std::os::unix::fs::PermissionsExt;
        let (_directory, store) = store();
        let staged = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                mime_type: "application/pdf",
                bytes: b"one",
                read_only: true,
                opened_at: 1_000,
            })
            .unwrap();
        let key = AttachmentCopyKey::regular(EMAIL_A, 1).unwrap();
        let existing = store.protected_copy(&key).expect("protected copy");
        assert_eq!(existing.path, staged.path);
        assert_eq!(existing.file_name, "report.pdf");
        assert_eq!(existing.mime_type, "application/pdf");
        assert_eq!(existing.size, 3);

        store.mark_opened(&key, 30 * SECONDS_PER_DAY).unwrap();
        assert_eq!(store.cleanup(30, 31 * SECONDS_PER_DAY).removed, 0);
        assert!(staged.path.exists());

        // Once the read-only bit is cleared the copy is no longer trusted.
        fs::set_permissions(&staged.path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(store.protected_copy(&key).is_none());
    }

    #[test]
    fn moving_the_store_carries_the_copies_and_their_records() {
        let (_directory, store) = store();
        let copy = stage_regular(&store, EMAIL_A, 1, b"one");
        let other = TempDir::new().unwrap();
        let moved_root = other.path().join("elsewhere");

        let report = store.relocate_to(&moved_root).unwrap();
        assert_eq!(report.moved, 1);
        assert_eq!(report.skipped, 0);
        assert!(!copy.path.exists());
        assert!(moved_root.join(format!("{EMAIL_A}/p1/report.pdf")).exists());

        // The new folder knows the copy and its retention record.
        let relocated = OpenedAttachmentStore::new(moved_root);
        assert_eq!(relocated.usage().file_count, 1);
        assert_eq!(relocated.cleanup(30, 40 * SECONDS_PER_DAY).removed, 1);
    }

    #[test]
    fn the_index_survives_a_restart() {
        let (directory, store) = store();
        stage_regular(&store, EMAIL_A, 1, b"one");
        let reopened = OpenedAttachmentStore::new(directory.path().join(OPENED_ATTACHMENTS_DIR));
        assert_eq!(reopened.usage().file_count, 1);
        assert_eq!(reopened.usage().total_bytes, 3);
        let report = reopened.cleanup(30, 60 * SECONDS_PER_DAY);
        assert_eq!(report.removed, 1);
    }

    #[test]
    fn a_corrupt_index_only_loses_the_records() {
        let (directory, store) = store();
        let copy = stage_regular(&store, EMAIL_A, 1, b"one");
        fs::write(
            directory
                .path()
                .join(OPENED_ATTACHMENTS_DIR)
                .join(INDEX_FILE_NAME),
            b"{not json",
        )
        .unwrap();
        let reopened = OpenedAttachmentStore::new(directory.path().join(OPENED_ATTACHMENTS_DIR));
        assert_eq!(reopened.usage().file_count, 0);
        // The copy is still there and can be opened again in place.
        let again = reopened
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                mime_type: "application/pdf",
                bytes: b"one",
                read_only: false,
                opened_at: 1_000,
            })
            .unwrap();
        assert_eq!(again.path, copy.path);
        assert_eq!(reopened.usage().file_count, 1);
    }
}
