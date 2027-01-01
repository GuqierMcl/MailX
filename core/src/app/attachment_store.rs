//! Temporary local copies created when the user opens an attachment with the
//! system default program or copies an attachment to the OS clipboard.
//!
//! Copies live only inside MailX's own data directory — never in the user's
//! download folder — under one folder per message and part so attachments that
//! share a file name never overwrite each other:
//!
//! ```text
//! opened-attachments/
//! ├── index.json                 last successful open or copy, per entry
//! ├── <email id>/
//! │   ├── p2/                    part 2 of the stored message (opened, read-only)
//! │   │   └── report.pdf
//! │   ├── cp2/                   part 2 of the stored message (copied, writable)
//! │   │   └── report.pdf
//! │   ├── d1/                    attachment 1 of a decrypted OpenPGP message (opened, read-only)
//! │   │   └── report.pdf
//! │   └── dc1/                   attachment 1 of a decrypted OpenPGP message (copied, writable)
//! │       └── report.pdf
//! ```
//!
//! A local Sent copy (`local-sent:<outbox id>`) uses `local-sent-<outbox id>` as
//! its `<email id>` folder, because `:` is not valid in a Windows file name.
//!
//! Regular attachments and decrypted OpenPGP attachments use separate prefixes
//! (`p`/`cp` and `d`/`dc`) because their indexes come from different MIME
//! entities and opened copies stay read-only while clipboard copies stay
//! writable (`0600` on Unix) so pasted files do not inherit a read-only flag.
//! Decrypted copies are plaintext files on disk and therefore use a much
//! shorter retention window ([`DECRYPTED_RETENTION_DAYS`]) than regular ones
//! ([`REGULAR_RETENTION_DAYS`]). Because decrypted folders always start with
//! `d`, orphan cleanup applies the 24-hour window even if `index.json` is lost.
//! Retention is always measured from the last successful open or copy recorded
//! in `index.json`, never from file timestamps.
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{AppError, ErrorCode, mail::LOCAL_SENT_PREFIX};

/// Folder inside the host data directory that holds temporary opened copies.
pub const OPENED_ATTACHMENTS_DIR: &str = "opened-attachments";

/// Regular opened copies are removed after this many days without being opened.
pub const REGULAR_RETENTION_DAYS: u32 = 30;

/// Decrypted OpenPGP copies are plaintext and are removed after 24 hours.
pub const DECRYPTED_RETENTION_DAYS: u32 = 1;

const INDEX_FILE_NAME: &str = "index.json";
const INDEX_VERSION: u32 = 1;
const MAX_EMAIL_BYTES: usize = 128;
/// Folder-name form of [`LOCAL_SENT_PREFIX`].
const LOCAL_SENT_DIR_PREFIX: &str = "local-sent-";
const MAX_FILE_NAME_BYTES: usize = 200;
const MAX_COLLISION_ATTEMPTS: usize = 100;
const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

fn storage_error() -> AppError {
    AppError::new(ErrorCode::StorageUnavailable)
}

fn internal_error() -> AppError {
    AppError::new(ErrorCode::Internal)
}

/// Unix seconds used to measure copy retention.
pub fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Which attachment a temporary opened copy belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentCopyKey {
    email: String,
    part: String,
    decrypted: bool,
}

impl AttachmentCopyKey {
    /// An attachment of the stored message, by the part index in its id.
    pub fn regular(email_id: &str, part_index: u32) -> Result<Self, AppError> {
        Self::new(email_id, format!("p{part_index}"), false)
    }

    /// An attachment of a decrypted OpenPGP message.
    pub fn decrypted(email_id: &str, index: u32) -> Result<Self, AppError> {
        Self::new(email_id, format!("d{index}"), true)
    }

    /// A writable local copy of a stored attachment staged for clipboard copy.
    /// Uses its own folder (`cp`) so it never collides with a read-only opened copy.
    pub fn regular_copy(email_id: &str, part_index: u32) -> Result<Self, AppError> {
        Self::new(email_id, format!("cp{part_index}"), false)
    }

    /// A writable local copy of a decrypted OpenPGP attachment staged for
    /// clipboard copy. The leading `d` preserves the 24-hour decrypted
    /// retention window even during orphan cleanup.
    pub fn decrypted_copy(email_id: &str, index: u32) -> Result<Self, AppError> {
        Self::new(email_id, format!("dc{index}"), true)
    }

    fn new(email_id: &str, part: String, decrypted: bool) -> Result<Self, AppError> {
        let email = email_component(email_id).ok_or_else(storage_error)?;
        Ok(Self {
            email,
            part,
            decrypted,
        })
    }

    /// `<email folder>/<part>` relative to the store root.
    pub fn relative_dir(&self) -> String {
        format!("{}/{}", self.email, self.part)
    }

    /// Whether this copy came from a decrypted OpenPGP message.
    pub fn is_decrypted(&self) -> bool {
        self.decrypted
    }

    fn directory(&self, root: &Path) -> PathBuf {
        root.join(&self.email).join(&self.part)
    }
}

/// The folder name for an email id: a single path component of ASCII letters,
/// digits, `-` and `_`. The colon of a local Sent copy's prefix is the only
/// other character accepted, and it never reaches the file system. Synced
/// messages have UUID ids, so the two kinds of folder cannot collide.
fn email_component(email_id: &str) -> Option<String> {
    let (prefix, id) = match email_id.strip_prefix(LOCAL_SENT_PREFIX) {
        Some(outbox_id) => (LOCAL_SENT_DIR_PREFIX, outbox_id),
        None => ("", email_id),
    };
    let valid = !id.is_empty()
        && prefix.len() + id.len() <= MAX_EMAIL_BYTES
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    valid.then(|| format!("{prefix}{id}"))
}

/// A file name guaranteed to stay inside its own attachment folder.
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyRecord {
    file_name: String,
    last_opened_at: i64,
    size: u64,
    #[serde(default)]
    decrypted: bool,
    #[serde(default)]
    sha256: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct IndexFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, CopyRecord>,
}

/// Parameters for writing one temporary opened copy.
pub struct StageRequest<'a> {
    pub key: &'a AttachmentCopyKey,
    pub file_name: &'a str,
    pub bytes: &'a [u8],
    pub opened_at: i64,
}

/// Result of staging one copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedCopy {
    pub path: PathBuf,
    pub reused: bool,
}

/// Summary of one cleanup pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CleanupReport {
    pub removed: u64,
    pub freed_bytes: u64,
    pub skipped: u64,
}

/// Manages temporary opened attachment copies inside one root directory.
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

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Writes `bytes` for `request.key` and marks the file read-only to deter
    /// accidental edits. An intact, read-only copy of the same size is reused
    /// instead of rewriting a file another program may still have open.
    pub fn stage(&self, request: StageRequest<'_>) -> Result<StagedCopy, AppError> {
        self.stage_with_mode(request, true)
    }

    /// Writes `bytes` for `request.key` as a normal writable (owner-only on Unix)
    /// copy suitable for placing on the OS clipboard as a file reference, so
    /// pasting into a file manager does not inherit a read-only flag.
    pub fn stage_copy(&self, request: StageRequest<'_>) -> Result<StagedCopy, AppError> {
        self.stage_with_mode(request, false)
    }

    fn stage_with_mode(
        &self,
        request: StageRequest<'_>,
        read_only: bool,
    ) -> Result<StagedCopy, AppError> {
        if !valid_file_name(request.file_name) {
            return Err(storage_error());
        }
        let email_dir = self.root.join(&request.key.email);
        let directory = request.key.directory(&self.root);
        ensure_private_directory(&self.root)?;
        ensure_private_directory(&email_dir)?;
        ensure_private_directory(&directory)?;
        let destination = directory.join(request.file_name);
        let digest = hex::encode(Sha256::digest(request.bytes));
        let mut guard = self.index.lock().map_err(|_| internal_error())?;
        let index = self.load(&mut guard);
        let entry_key = request.key.relative_dir();
        let reusable = index.entries.get(&entry_key).is_some_and(|record| {
            record.decrypted == request.key.is_decrypted()
                && !record.sha256.is_empty()
                && record.sha256 == digest
                && is_intact(&destination, record, request.bytes.len())
                && has_expected_mode(&destination, read_only)
                && (read_only || file_matches_bytes(&destination, request.bytes))
        });
        let path = if reusable {
            destination
        } else {
            write_copy(&directory, request.file_name, request.bytes, read_only)?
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
                decrypted: request.key.is_decrypted(),
                sha256: digest,
            },
        );
        if let Err(error) = self.save(index) {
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

    /// Removes copies whose retention window expired, plus stale numbered
    /// duplicates left when an open file could not be replaced in place.
    /// Regular copies use `regular_days`; decrypted OpenPGP copies always use
    /// the shorter `decrypted_days` window.
    pub fn cleanup(&self, regular_days: u32, decrypted_days: u32, now: i64) -> CleanupReport {
        let mut report = CleanupReport::default();
        let mut guard = match self.index.lock() {
            Ok(guard) => guard,
            Err(_) => return report,
        };
        let index = self.load(&mut guard);
        let regular_cutoff = now.saturating_sub(i64::from(regular_days) * SECONDS_PER_DAY);
        let decrypted_cutoff = now.saturating_sub(i64::from(decrypted_days) * SECONDS_PER_DAY);
        let keys: Vec<String> = index.entries.keys().cloned().collect();
        for key in keys {
            let Some(record) = index.entries.get(&key).cloned() else {
                continue;
            };
            let is_decrypted =
                record.decrypted || key.split('/').nth(1).is_some_and(|p| p.starts_with('d'));
            let cutoff = if is_decrypted {
                decrypted_cutoff
            } else {
                regular_cutoff
            };
            let directory = self.root.join(&key);
            let path = directory.join(&record.file_name);
            if record.last_opened_at > cutoff {
                remove_stale_copies(&directory, &record.file_name, &mut report);
                continue;
            }
            if fs::symlink_metadata(&path).is_err() {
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
            remove_stale_copies(&directory, "", &mut report);
            index.entries.remove(&key);
            remove_empty_dirs(&directory, &self.root);
        }
        remove_orphan_directories(
            &self.root,
            &index.entries,
            regular_cutoff,
            decrypted_cutoff,
            &mut report,
        );
        let _ = self.save(index);
        report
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

fn is_intact(path: &Path, record: &CopyRecord, expected_size: usize) -> bool {
    let same_name =
        path.file_name().and_then(|name| name.to_str()) == Some(record.file_name.as_str());
    same_name
        && record.size == expected_size as u64
        && fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.file_type().is_file() && metadata.len() == record.size)
}

#[cfg(any(not(unix), test))]
fn is_read_only(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.permissions().readonly())
        .unwrap_or(false)
}

fn has_expected_mode(path: &Path, read_only: bool) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let expected = if read_only { 0o400 } else { 0o600 };
        fs::symlink_metadata(path)
            .map(|metadata| metadata.permissions().mode() & 0o777 == expected)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        is_read_only(path) == read_only
    }
}

/// Compares `path` against `expected` in fixed-size chunks so reusing a large
/// writable copy never allocates a second full copy in memory.
fn file_matches_bytes(path: &Path, expected: &[u8]) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 32 * 1024];
    let mut offset = 0usize;
    loop {
        match file.read(&mut buf) {
            Ok(0) => return offset == expected.len(),
            Ok(n) => {
                let Some(slice) = expected.get(offset..offset + n) else {
                    return false;
                };
                if &buf[..n] != slice {
                    return false;
                }
                offset += n;
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
}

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
    if set_read_only(&temporary, read_only).is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(storage_error());
    }
    let destination = directory.join(file_name);
    if fs::symlink_metadata(&destination).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        let _ = fs::remove_file(&temporary);
        return Err(storage_error());
    }
    let _ = set_read_only(&destination, false);
    if fs::rename(&temporary, &destination).is_ok() {
        return Ok(destination);
    }
    // Existing copy is locked by another program: write a numbered sibling.
    let (stem, extension) = split_stem_ext(file_name);
    for attempt in 1..=MAX_COLLISION_ATTEMPTS {
        let candidate = directory.join(format!("{stem} ({attempt}){extension}"));
        if fs::symlink_metadata(&candidate).is_ok() {
            continue;
        }
        if fs::rename(&temporary, &candidate).is_ok() {
            return Ok(candidate);
        }
    }
    let _ = fs::remove_file(&temporary);
    Err(storage_error())
}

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

fn remove_empty_dirs(directory: &Path, root: &Path) {
    let _ = fs::remove_dir(directory);
    if let Some(parent) = directory.parent()
        && parent != root
    {
        let _ = fs::remove_dir(parent);
    }
}

fn remove_orphan_directories(
    root: &Path,
    entries: &BTreeMap<String, CopyRecord>,
    regular_cutoff: i64,
    decrypted_cutoff: i64,
    report: &mut CleanupReport,
) {
    let Ok(emails) = fs::read_dir(root) else {
        return;
    };
    for email_entry in emails.flatten() {
        let email_path = email_entry.path();
        if !real_directory(&email_path) {
            continue;
        }
        let email_name = email_entry.file_name().to_string_lossy().into_owned();
        let Ok(parts) = fs::read_dir(&email_path) else {
            continue;
        };
        for part_entry in parts.flatten() {
            let part_path = part_entry.path();
            if !real_directory(&part_path) {
                continue;
            }
            let part_name = part_entry.file_name().to_string_lossy().into_owned();
            let key = format!("{email_name}/{part_name}");
            if entries.contains_key(&key) {
                continue;
            }
            let cutoff = if part_name.starts_with('d') {
                decrypted_cutoff
            } else {
                regular_cutoff
            };
            let modified = fs::symlink_metadata(&part_path)
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|dur| dur.as_secs() as i64)
                .unwrap_or(0);
            if modified <= cutoff {
                remove_stale_copies(&part_path, "", report);
                remove_empty_dirs(&part_path, root);
            }
        }
    }
}

fn ensure_private_directory(path: &Path) -> Result<(), AppError> {
    if fs::symlink_metadata(path).is_err() {
        fs::create_dir(path).map_err(|_| storage_error())?;
    }
    if !real_directory(path) {
        return Err(storage_error());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| storage_error())?;
    }
    Ok(())
}

fn real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
}

#[cfg(unix)]
fn set_read_only(path: &Path, read_only: bool) -> std::io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Ok(false);
    };
    if !metadata.file_type().is_file() {
        return Ok(false);
    }
    let mode = if read_only { 0o400 } else { 0o600 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(true)
}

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
        let dir = TempDir::new().unwrap();
        let store = OpenedAttachmentStore::new(dir.path().join(OPENED_ATTACHMENTS_DIR));
        (dir, store)
    }

    #[test]
    fn regular_and_decrypted_same_name_files_do_not_collide() {
        let (_dir, store) = store();
        let reg_a = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                bytes: b"regular-a",
                opened_at: 100,
            })
            .unwrap();
        let dec_a = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::decrypted(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                bytes: b"decrypted-a",
                opened_at: 100,
            })
            .unwrap();
        let reg_b = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(EMAIL_B, 1).unwrap(),
                file_name: "report.pdf",
                bytes: b"regular-b",
                opened_at: 100,
            })
            .unwrap();
        assert_ne!(reg_a.path, dec_a.path);
        assert_ne!(reg_a.path, reg_b.path);
        assert_eq!(fs::read(&reg_a.path).unwrap(), b"regular-a");
        assert_eq!(fs::read(&dec_a.path).unwrap(), b"decrypted-a");
        assert_eq!(fs::read(&reg_b.path).unwrap(), b"regular-b");
        assert!(is_read_only(&reg_a.path));
        assert!(is_read_only(&dec_a.path));
    }

    #[test]
    fn intact_read_only_copy_is_reused_and_modified_copy_is_replaced() {
        let (_dir, store) = store();
        let key = AttachmentCopyKey::regular(EMAIL_A, 2).unwrap();
        let first = store
            .stage(StageRequest {
                key: &key,
                file_name: "notes.txt",
                bytes: b"hello",
                opened_at: 100,
            })
            .unwrap();
        assert!(!first.reused);

        let second = store
            .stage(StageRequest {
                key: &key,
                file_name: "notes.txt",
                bytes: b"hello",
                opened_at: 200,
            })
            .unwrap();
        assert!(second.reused);
        assert_eq!(first.path, second.path);

        // Removing read-only protection causes fresh bytes to replace it.
        set_read_only(&first.path, false).unwrap();
        fs::write(&first.path, b"dirty").unwrap();
        let third = store
            .stage(StageRequest {
                key: &key,
                file_name: "notes.txt",
                bytes: b"hello",
                opened_at: 300,
            })
            .unwrap();
        assert!(!third.reused);
        assert_eq!(fs::read(&third.path).unwrap(), b"hello");
        assert!(is_read_only(&third.path));
    }

    #[test]
    fn cleanup_uses_shorter_window_for_decrypted_copies() {
        let (_dir, store) = store();
        let reg = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(EMAIL_A, 1).unwrap(),
                file_name: "regular.pdf",
                bytes: b"reg",
                opened_at: 1_000,
            })
            .unwrap();
        let dec = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::decrypted(EMAIL_A, 1).unwrap(),
                file_name: "secret.pdf",
                bytes: b"sec",
                opened_at: 1_000,
            })
            .unwrap();
        // After 2 days: decrypted copy (1 day) is removed, regular copy (30 days) remains.
        let report = store.cleanup(
            REGULAR_RETENTION_DAYS,
            DECRYPTED_RETENTION_DAYS,
            1_000 + 2 * SECONDS_PER_DAY,
        );
        assert_eq!(report.removed, 1);
        assert!(!dec.path.exists());
        assert!(reg.path.exists());
        // After 31 days: regular copy is removed as well.
        let report = store.cleanup(
            REGULAR_RETENTION_DAYS,
            DECRYPTED_RETENTION_DAYS,
            1_000 + 31 * SECONDS_PER_DAY,
        );
        assert_eq!(report.removed, 1);
        assert!(!reg.path.exists());
    }

    #[test]
    fn local_sent_copies_are_staged_reused_and_cleaned_up() {
        let (_dir, store) = store();
        // The same UUID as a synced message still gets its own folder.
        let local = format!("{LOCAL_SENT_PREFIX}{EMAIL_A}");
        let folder = store.root().join(format!("local-sent-{EMAIL_A}"));
        let request = |key| StageRequest {
            key,
            file_name: "report.docx",
            bytes: b"sent",
            opened_at: 1_000,
        };
        let open_key = AttachmentCopyKey::regular(&local, 1).unwrap();
        let opened = store.stage(request(&open_key)).unwrap();
        assert_eq!(opened.path, folder.join("p1").join("report.docx"));
        assert_eq!(fs::read(&opened.path).unwrap(), b"sent");
        assert!(store.stage(request(&open_key)).unwrap().reused);

        let copy_key = AttachmentCopyKey::regular_copy(&local, 1).unwrap();
        let copied = store.stage_copy(request(&copy_key)).unwrap();
        assert_eq!(copied.path, folder.join("cp1").join("report.docx"));
        let decrypted_key = AttachmentCopyKey::decrypted(&local, 1).unwrap();
        let decrypted = store.stage(request(&decrypted_key)).unwrap();
        assert_eq!(decrypted.path, folder.join("d1").join("report.docx"));
        let decrypted_copy_key = AttachmentCopyKey::decrypted_copy(&local, 1).unwrap();
        let decrypted_copy = store.stage_copy(request(&decrypted_copy_key)).unwrap();
        assert_eq!(decrypted_copy.path, folder.join("dc1").join("report.docx"));
        let synced_key = AttachmentCopyKey::regular(EMAIL_A, 1).unwrap();
        let synced = store.stage(request(&synced_key)).unwrap();
        assert_ne!(synced.path, opened.path);

        // A restarted app finds the copies through index.json and applies both
        // retention windows.
        let store = OpenedAttachmentStore::new(store.root().to_path_buf());
        let cleanup = |days: i64| {
            store.cleanup(
                REGULAR_RETENTION_DAYS,
                DECRYPTED_RETENTION_DAYS,
                1_000 + days * SECONDS_PER_DAY,
            )
        };
        assert_eq!(cleanup(2).removed, 2);
        assert!(!decrypted.path.exists() && !decrypted_copy.path.exists());
        assert!(opened.path.exists() && copied.path.exists());
        assert_eq!(cleanup(31).removed, 3);
        assert!(!folder.exists());
    }

    #[test]
    fn invalid_ids_and_file_names_are_rejected() {
        assert!(AttachmentCopyKey::regular("../etc", 1).is_err());
        assert!(AttachmentCopyKey::regular("a/b", 1).is_err());
        assert!(AttachmentCopyKey::regular("", 1).is_err());
        for id in [
            "a:b",
            "other:x",
            "local-sent:",
            "local-sent:a/b",
            "local-sent:a\\b",
            "local-sent:../etc",
            "local-sent:local-sent:x",
        ] {
            assert!(AttachmentCopyKey::regular(id, 1).is_err(), "{id}");
        }
        let (_dir, store) = store();
        let key = AttachmentCopyKey::regular(EMAIL_A, 1).unwrap();
        for name in ["", ".", "..", "a/b.txt", "a\\b.txt"] {
            assert!(
                store
                    .stage(StageRequest {
                        key: &key,
                        file_name: name,
                        bytes: b"x",
                        opened_at: 1,
                    })
                    .is_err()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuses_to_overwrite_a_symlink() {
        let (_dir, store) = store();
        let key = AttachmentCopyKey::regular(EMAIL_A, 3).unwrap();
        let dir = key.directory(store.root());
        fs::create_dir_all(&dir).unwrap();
        let victim = _dir.path().join("victim.txt");
        fs::write(&victim, b"keep").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("report.pdf")).unwrap();
        assert!(
            store
                .stage(StageRequest {
                    key: &key,
                    file_name: "report.pdf",
                    bytes: b"overwrite",
                    opened_at: 1,
                })
                .is_err()
        );
        assert_eq!(fs::read(&victim).unwrap(), b"keep");
    }

    #[test]
    fn stage_copy_writes_writable_isolated_copies_with_expected_retention() {
        let (_dir, store) = store();
        let opened = store
            .stage(StageRequest {
                key: &AttachmentCopyKey::regular(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                bytes: b"payload",
                opened_at: 1_000,
            })
            .unwrap();
        let copied_reg = store
            .stage_copy(StageRequest {
                key: &AttachmentCopyKey::regular_copy(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                bytes: b"payload",
                opened_at: 1_000,
            })
            .unwrap();
        let copied_dec = store
            .stage_copy(StageRequest {
                key: &AttachmentCopyKey::decrypted_copy(EMAIL_A, 1).unwrap(),
                file_name: "secret.pdf",
                bytes: b"secret",
                opened_at: 1_000,
            })
            .unwrap();

        assert_ne!(opened.path, copied_reg.path);
        assert_ne!(copied_reg.path, copied_dec.path);
        assert!(is_read_only(&opened.path));
        assert!(!is_read_only(&copied_reg.path));
        assert!(!is_read_only(&copied_dec.path));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&copied_reg.path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(&copied_dec.path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        // Exact-byte reuse when untouched; replaced if modified on disk.
        let reused = store
            .stage_copy(StageRequest {
                key: &AttachmentCopyKey::regular_copy(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                bytes: b"payload",
                opened_at: 1_100,
            })
            .unwrap();
        assert!(reused.reused);
        assert_eq!(reused.path, copied_reg.path);

        fs::write(&copied_reg.path, b"tamperd").unwrap();
        let refreshed = store
            .stage_copy(StageRequest {
                key: &AttachmentCopyKey::regular_copy(EMAIL_A, 1).unwrap(),
                file_name: "report.pdf",
                bytes: b"payload",
                opened_at: 1_200,
            })
            .unwrap();
        assert!(!refreshed.reused);
        assert_eq!(fs::read(&refreshed.path).unwrap(), b"payload");
        assert!(!is_read_only(&refreshed.path));

        // Cleanup expires decrypted clipboard copy after 24h while keeping regular copy.
        let report = store.cleanup(
            REGULAR_RETENTION_DAYS,
            DECRYPTED_RETENTION_DAYS,
            1_000 + 2 * SECONDS_PER_DAY,
        );
        assert_eq!(report.removed, 1);
        assert!(!copied_dec.path.exists());
        assert!(copied_reg.path.exists());
        assert!(opened.path.exists());
    }

    #[test]
    fn orphan_cleanup_applies_shorter_window_to_decrypted_clipboard_copies() {
        let (_dir, store) = store();
        let copied_reg = store
            .stage_copy(StageRequest {
                key: &AttachmentCopyKey::regular_copy(EMAIL_A, 2).unwrap(),
                file_name: "regular.pdf",
                bytes: b"regular",
                opened_at: 1_000,
            })
            .unwrap();
        let copied_dec = store
            .stage_copy(StageRequest {
                key: &AttachmentCopyKey::decrypted_copy(EMAIL_A, 2).unwrap(),
                file_name: "secret.pdf",
                bytes: b"secret",
                opened_at: 1_000,
            })
            .unwrap();

        // Drop the index so both directories become orphans classified only by folder prefix.
        fs::remove_file(store.root().join(INDEX_FILE_NAME)).unwrap();
        *store.index.lock().unwrap() = None;

        // `unix_now()` is close to the directory mtime; advancing `now` by 2 days
        // expires `dc2` (1 day window) while keeping `cp2` (30 day window).
        let now = unix_now();
        let report = store.cleanup(
            REGULAR_RETENTION_DAYS,
            DECRYPTED_RETENTION_DAYS,
            now + 2 * SECONDS_PER_DAY,
        );
        assert_eq!(report.removed, 1);
        assert!(!copied_dec.path.exists());
        assert!(copied_reg.path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn stage_copy_refuses_to_overwrite_a_symlink() {
        let (_dir, store) = store();
        let key = AttachmentCopyKey::regular_copy(EMAIL_A, 4).unwrap();
        let dir = key.directory(store.root());
        fs::create_dir_all(&dir).unwrap();
        let victim = _dir.path().join("victim-copy.txt");
        fs::write(&victim, b"keep").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("report.pdf")).unwrap();
        assert!(
            store
                .stage_copy(StageRequest {
                    key: &key,
                    file_name: "report.pdf",
                    bytes: b"overwrite",
                    opened_at: 1,
                })
                .is_err()
        );
        assert_eq!(fs::read(&victim).unwrap(), b"keep");
    }
}
