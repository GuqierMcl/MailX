//! Guarded body metadata and content-addressed raw MIME storage.
//!
//! Clone `BlobStore` before releasing the service lock. All filesystem work and
//! MIME rendering run without that lock; only the methods on `Storage` use its
//! short database transactions. Task-generation checks belong to BodyManager,
//! which must hold its generation guard across each guarded database mutation.
use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use chrono::{SecondsFormat, TimeDelta, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{Storage, decode, encode, messages::LOCAL_COPIES};
use crate::{
    AppError, ErrorCode,
    mail::{
        BodyFailureCode, BodyRetention, LOCAL_SENT_PREFIX, SyncLinkState,
        render::{MAX_MESSAGE_BYTES, Rendered, RenderedPart, SANITIZER_VERSION, preview},
    },
};

pub(super) fn prepare_unsubscribe_post_backfill_sql() -> &'static str {
    "SELECT m.id, m.body_state, m.list_unsubscribe, up.one_click,
            b.raw_sha256, b.raw_size
     FROM messages m
     LEFT JOIN message_unsubscribe_post up ON up.message_id = m.id
     LEFT JOIN message_bodies b ON b.message_id = m.id
     WHERE m.id > ?1
     ORDER BY m.id ASC
     LIMIT ?2"
}

/// Durable identity captured before I/O. This type contains no credentials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BodyIdentity {
    pub message_id: String,
    pub account_id: String,
    pub mailbox_source_id: String,
    pub account_revision: u32,
    pub position_version: i64,
    pub content_version: i64,
    pub folder_id: String,
    pub remote_name: String,
    pub uid_validity: u32,
    pub uid: u32,
    pub size: Option<u64>,
    pub has_attachment: bool,
}

impl BodyIdentity {
    pub(crate) fn same_message(&self, other: &Self) -> bool {
        self.message_id == other.message_id
            && self.account_id == other.account_id
            && self.mailbox_source_id == other.mailbox_source_id
            && self.account_revision == other.account_revision
            && self.position_version == other.position_version
            && self.content_version == other.content_version
            && self.folder_id == other.folder_id
            && self.remote_name == other.remote_name
            && self.uid_validity == other.uid_validity
            && self.uid == other.uid
        // SIZE is a budget hint, not identity; header sync can fill it in later.
    }
}

/// Constructed after a complete, synchronized blob write or a guarded DB read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredBlob {
    pub sha256: String,
    pub size: u64,
}

/// Internal only: HTML and raw MIME references must never become IPC DTOs.
#[derive(Clone)]
pub(crate) struct CachedBody {
    pub raw: StoredBlob,
    pub rendered: Rendered,
    pub sanitizer_version: u32,
    pub authoritative: bool,
    pub is_partial: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct BlobRecoveryReport {
    pub removed_temporaries: usize,
    pub removed_retired: usize,
    pub quarantined_orphans: usize,
    pub pruned_quarantine_files: usize,
}

/// Days an unregistered orphan blob stays in `blobs/orphans/<YYYYMMDD>/` before pruning.
pub(crate) const ORPHAN_QUARANTINE_RETENTION_DAYS: i64 = 30;

#[derive(Clone)]
pub(crate) struct BlobStore {
    root: Arc<PathBuf>,
    // A clone shares this lock. It serializes short atomic file operations, not
    // network requests or MIME parsing. Never acquire the service lock while holding it.
    files: Arc<Mutex<()>>,
    #[cfg(test)]
    fault: Arc<Mutex<Option<&'static str>>>,
}

fn storage_error() -> AppError {
    AppError::new(ErrorCode::StorageUnavailable)
}

/// Retries short-lived Windows handle locks from real-time antivirus / indexers
/// (`ERROR_ACCESS_DENIED = 5`, `ERROR_SHARING_VIOLATION = 32`) while never
/// retrying deterministic virus rejections (`ERROR_VIRUS_INFECTED = 225`).
#[cfg(windows)]
fn is_transient_fs_lock(error: &std::io::Error) -> bool {
    if error.raw_os_error() == Some(225) {
        return false;
    }
    error.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(error.raw_os_error(), Some(5 | 32))
}

#[cfg(not(windows))]
fn is_transient_fs_lock(_error: &std::io::Error) -> bool {
    false
}

fn with_transient_fs_retry<T>(mut op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    const BACKOFF_MS: [u64; 4] = [10, 25, 50, 100];
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(value) => return Ok(value),
            Err(error) if attempt < BACKOFF_MS.len() && is_transient_fs_lock(&error) => {
                std::thread::sleep(std::time::Duration::from_millis(BACKOFF_MS[attempt]));
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Refreshes the mtime of an already-verified reused blob so retired-blob
/// pruning keeps its grace window. Returns `true` when the file was touched or
/// is already fresh enough (`< 60s`), and `false` when an older file could not
/// be opened for write (letting `BlobStore::put` replace it atomically).
fn touch_reused_blob(path: &Path, metadata: &fs::Metadata) -> bool {
    if !metadata.permissions().readonly() {
        let touched = with_transient_fs_retry(|| {
            let file = OpenOptions::new().write(true).open(path)?;
            file.set_modified(SystemTime::now())
        });
        if touched.is_ok() {
            return true;
        }
    }
    metadata
        .modified()
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age < std::time::Duration::from_secs(60))
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_shard(value: &str) -> bool {
    value.len() == 2
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn parse_quarantine_date(value: &str) -> Option<chrono::NaiveDate> {
    if value.len() != 8 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    chrono::NaiveDate::parse_from_str(value, "%Y%m%d").ok()
}

fn owned_temporary(value: &str) -> bool {
    value
        .strip_prefix(".mailx-blob-")
        .and_then(|value| value.strip_suffix(".tmp"))
        .is_some_and(|value| {
            Uuid::parse_str(value).is_ok_and(|id| id.hyphenated().to_string() == value)
        })
}

fn check_directory(path: &Path) -> Result<(), AppError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| storage_error())?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        Ok(())
    } else {
        Err(storage_error())
    }
}

fn create_directory(path: &Path) -> Result<(), AppError> {
    match fs::create_dir(path) {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                sync_directory(parent)?;
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(storage_error()),
    }
    check_directory(path)
}

/// Unix supports fsync on directory handles. Windows std does not expose a
/// supported directory flush; file sync + same-volume atomic rename is used
/// there. Do not pretend a rejected Windows directory flush succeeded.
#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), AppError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| storage_error())
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> Result<(), AppError> {
    Ok(())
}

impl BlobStore {
    pub(crate) fn open(data_directory: &Path) -> Result<Self, AppError> {
        let root = data_directory.join("blobs");
        create_directory(&root)?;
        Ok(Self {
            root: Arc::new(root),
            files: Arc::new(Mutex::new(())),
            #[cfg(test)]
            fault: Default::default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn inject_failure(&self, step: &'static str) {
        *self.fault.lock().unwrap() = Some(step);
    }
    #[cfg(test)]
    fn check_fault(&self, step: &str) -> Result<(), AppError> {
        let mut fault = self.fault.lock().unwrap();
        if *fault == Some(step) {
            *fault = None;
            return Err(storage_error());
        }
        Ok(())
    }

    pub(crate) fn root_path(&self) -> &Path {
        self.root.as_path()
    }

    /// Put first; only after this returns may a DB transaction reference it.
    pub(crate) fn put(&self, raw: &[u8]) -> Result<StoredBlob, AppError> {
        self.put_download(raw, None)
    }

    /// Repair only a previously verified reference after the authorized
    /// refetch returned its exact bytes. A stray file cannot grant permission.
    pub(crate) fn put_download(
        &self,
        raw: &[u8],
        expected: Option<&StoredBlob>,
    ) -> Result<StoredBlob, AppError> {
        if raw.len() > MAX_MESSAGE_BYTES {
            return Err(storage_error());
        }
        let reference = StoredBlob {
            sha256: format!("{:x}", Sha256::digest(raw)),
            size: raw.len() as u64,
        };
        if expected.is_some_and(|old| old != &reference) {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let _files = self.files.lock().map_err(|_| storage_error())?;
        check_directory(&self.root)?;
        let shard = self.root.join(&reference.sha256[..2]);
        create_directory(&shard)?;
        let destination = shard.join(&reference.sha256);
        match fs::symlink_metadata(&destination) {
            Ok(metadata) => {
                // Never reuse a corrupt or redirected file as a ready cache.
                let intact = self.verify_locked(&reference)?;
                if !intact && expected.is_none() {
                    return Err(storage_error());
                }
                if intact && touch_reused_blob(&destination, &metadata) {
                    return Ok(reference);
                }
                // Fall through to atomic `.tmp` + rename replacement so an older
                // read-only file gets a fresh mtime for retired-blob grace windows.
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(storage_error()),
        }
        let temporary = shard.join(format!(".mailx-blob-{}.tmp", Uuid::new_v4()));
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .map_err(|_| storage_error())?;
            file.write_all(raw).map_err(|_| storage_error())?;
            #[cfg(test)]
            self.check_fault("file_sync")?;
            file.sync_all().map_err(|_| storage_error())?;
            drop(file);
            #[cfg(test)]
            self.check_fault("rename")?;
            with_transient_fs_retry(|| fs::rename(&temporary, &destination))
                .map_err(|_| storage_error())?;
            #[cfg(test)]
            self.check_fault("shard_sync")?;
            sync_directory(&shard)?;
            Ok(reference)
        })();
        if result.is_err() {
            // A failed sync/rename never reaches a ready DB transaction. If the
            // rename already happened, startup GC will remove the orphan.
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    pub(crate) fn read(&self, reference: &StoredBlob) -> Result<Vec<u8>, AppError> {
        self.read_limited(reference, MAX_MESSAGE_BYTES)
    }

    pub(crate) fn read_limited(
        &self,
        reference: &StoredBlob,
        limit: usize,
    ) -> Result<Vec<u8>, AppError> {
        let _files = self.files.lock().map_err(|_| storage_error())?;
        self.read_checked(reference, limit.min(MAX_MESSAGE_BYTES))
    }

    /// Best-effort bounded read of a blob's leading bytes (for lazy header inspection
    /// without reading large attachment payloads). Returns `None` on any error.
    pub(crate) fn read_header_prefix(
        &self,
        reference: &StoredBlob,
        max_bytes: usize,
    ) -> Option<Vec<u8>> {
        if !valid_hash(&reference.sha256) || max_bytes == 0 {
            return None;
        }
        let _files = self.files.lock().ok()?;
        check_directory(&self.root).ok()?;
        let shard = self.root.join(&reference.sha256[..2]);
        check_directory(&shard).ok()?;
        let path = shard.join(&reference.sha256);
        let metadata = fs::symlink_metadata(&path).ok()?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.len() != reference.size
        {
            return None;
        }
        let limit = (max_bytes as u64).min(reference.size);
        let mut prefix = Vec::with_capacity(limit.min(65_536) as usize);
        File::open(&path)
            .ok()?
            .take(limit)
            .read_to_end(&mut prefix)
            .ok()?;
        Some(prefix)
    }

    /// Publication and retirement both hold the service writer. Only recheck
    /// liveness here. Hashing and syncing belong to the preparation step.
    pub(super) fn require_live(&self, blob: &StoredBlob) -> Result<(), AppError> {
        if !valid_hash(&blob.sha256) || blob.size > MAX_MESSAGE_BYTES as u64 {
            return Err(storage_error());
        }
        check_directory(&self.root)?;
        let shard = self.root.join(&blob.sha256[..2]);
        check_directory(&shard)?;
        let file = fs::symlink_metadata(shard.join(&blob.sha256)).map_err(|_| storage_error())?;
        if !file.is_file() || file.len() != blob.size {
            return Err(storage_error());
        }
        Ok(())
    }

    /// A cache hit about to become authoritative needs the same durability
    /// as a new file. Validate and flush before taking the writer lock.
    pub(super) fn verify_durable(&self, reference: &StoredBlob) -> Result<(), AppError> {
        let _files = self.files.lock().map_err(|_| storage_error())?;
        self.read_and_verify(reference, MAX_MESSAGE_BYTES, true)?;
        Ok(())
    }

    /// Reuse the bytes from the integrity check so GC cannot intervene between
    /// verification and a second read. Only confirmed damage permits repair.
    pub(crate) fn read_for_reuse(
        &self,
        reference: &StoredBlob,
    ) -> Result<Option<Vec<u8>>, AppError> {
        let _files = self.files.lock().map_err(|_| storage_error())?;
        self.read_repairable(reference)
    }

    /// Missing files and confirmed byte mismatches can be repaired. A locked
    /// file, unsafe path or I/O error is never permission to overwrite it.
    pub(crate) fn verify_for_use(&self, reference: &StoredBlob) -> Result<bool, AppError> {
        let _files = self.files.lock().map_err(|_| storage_error())?;
        self.verify_locked(reference)
    }

    fn verify_locked(&self, reference: &StoredBlob) -> Result<bool, AppError> {
        Ok(self.read_repairable(reference)?.is_some())
    }

    fn read_repairable(&self, reference: &StoredBlob) -> Result<Option<Vec<u8>>, AppError> {
        match self.read_and_verify(reference, MAX_MESSAGE_BYTES, false) {
            Ok(raw) => Ok(Some(raw)),
            Err(e) if e.code == ErrorCode::StorageCorrupt => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn read_checked(&self, reference: &StoredBlob, limit: usize) -> Result<Vec<u8>, AppError> {
        self.read_and_verify(reference, limit, false)
            .map_err(|_| storage_error())
    }

    fn read_and_verify(
        &self,
        reference: &StoredBlob,
        limit: usize,
        durable: bool,
    ) -> Result<Vec<u8>, AppError> {
        if !valid_hash(&reference.sha256) || reference.size > limit as u64 {
            return Err(storage_error());
        }
        check_directory(&self.root)?;
        let shard = self.root.join(&reference.sha256[..2]);
        let classify = |e: std::io::Error| {
            if e.kind() == std::io::ErrorKind::NotFound {
                AppError::new(ErrorCode::StorageCorrupt)
            } else {
                storage_error()
            }
        };
        let dir = fs::symlink_metadata(&shard).map_err(classify)?;
        if !dir.is_dir() || dir.is_symlink() {
            return Err(storage_error());
        }
        let path = shard.join(&reference.sha256);
        let metadata = fs::symlink_metadata(&path).map_err(classify)?;
        if !metadata.is_file() || metadata.is_symlink() {
            return Err(storage_error());
        }
        if metadata.len() != reference.size {
            return Err(AppError::new(ErrorCode::StorageCorrupt));
        }
        let file = with_transient_fs_retry(|| {
            // Windows FlushFileBuffers needs a writable handle.
            OpenOptions::new()
                .read(true)
                .write(durable && cfg!(windows))
                .open(&path)
        })
        .map_err(|_| storage_error())?;
        let mut raw = Vec::new();
        (&file)
            .take(limit as u64 + 1)
            .read_to_end(&mut raw)
            .map_err(|_| storage_error())?;
        if raw.len() as u64 != reference.size
            || format!("{:x}", Sha256::digest(&raw)) != reference.sha256
        {
            return Err(AppError::new(ErrorCode::StorageCorrupt));
        }
        if durable {
            #[cfg(test)]
            self.check_fault("cached_sync")?;
            file.sync_all().map_err(|_| storage_error())?;
            #[cfg(test)]
            self.check_fault("cached_dir")?;
            sync_directory(&shard)?;
            sync_directory(&self.root)?;
        }
        Ok(raw)
    }

    /// Called with the service lock held, after checking the hash and its DB references.
    /// Deletes eligible retired blobs in one batch and fsyncs each touched shard
    /// directory once at the end before the DB retirement rows are removed.
    fn remove_retired_batch(
        &self,
        hashes: &[String],
        cutoff: SystemTime,
    ) -> Result<(Vec<String>, u64), AppError> {
        let mut freed = 0u64;
        let _files = self.files.lock().map_err(|_| storage_error())?;
        check_directory(&self.root)?;
        let mut dirty_shards = BTreeSet::new();
        let mut removed = Vec::new();
        let mut batch_err = None;
        for hash in hashes {
            if !valid_hash(hash) {
                continue;
            }
            let shard = self.root.join(&hash[..2]);
            let path = shard.join(hash);
            match fs::symlink_metadata(&shard) {
                Ok(meta) if meta.is_dir() => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    removed.push(hash.clone());
                    continue;
                }
                _ => {
                    batch_err = Some(storage_error());
                    break;
                }
            }
            let size = match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() => {
                    let Ok(modified) = meta.modified() else {
                        batch_err = Some(storage_error());
                        break;
                    };
                    if modified > cutoff {
                        continue;
                    }
                    meta.len()
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    removed.push(hash.clone());
                    continue;
                }
                _ => {
                    batch_err = Some(storage_error());
                    break;
                }
            };
            match fs::remove_file(&path) {
                Ok(()) => {
                    freed = freed.saturating_add(size);
                    dirty_shards.insert(shard);
                    removed.push(hash.clone());
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    removed.push(hash.clone());
                }
                Err(_) => {
                    batch_err = Some(storage_error());
                    break;
                }
            }
        }
        for shard in dirty_shards {
            sync_directory(&shard)?;
        }
        if let Some(error) = batch_err {
            return Err(error);
        }
        Ok((removed, freed))
    }

    /// Startup only, while Storage owns the data-directory instance lock and
    /// before workers exist. Unknown names and all symlinks are left untouched.
    #[cfg(test)]
    pub(crate) fn cleanup(&self, referenced: &HashSet<String>) -> Result<usize, AppError> {
        let report = self.recover(
            referenced,
            &HashSet::new(),
            chrono::Utc::now().date_naive(),
            true,
        )?;
        Ok(report.removed_temporaries + report.removed_retired + report.quarantined_orphans)
    }

    /// Startup recovery with quarantine (`blobs/orphans/<YYYYMMDD>/`) + retirement
    /// log consumption:
    /// - Temporary `.mailx-blob-*.tmp` files are deleted immediately.
    /// - Unreferenced hashes listed in `retired` are unlinked (tolerating `NotFound`).
    /// - Unreferenced hashes NOT in `retired` are atomically moved into
    ///   `blobs/orphans/<YYYYMMDD>/<sha256>` instead of unlinked.
    /// - Quarantine date directories at least [`ORPHAN_QUARANTINE_RETENTION_DAYS`]
    ///   days old are pruned when `prune_quarantine` is true.
    pub(crate) fn recover(
        &self,
        referenced: &HashSet<String>,
        retired: &HashSet<String>,
        today: chrono::NaiveDate,
        prune_quarantine: bool,
    ) -> Result<BlobRecoveryReport, AppError> {
        let _files = self.files.lock().map_err(|_| storage_error())?;
        check_directory(&self.root)?;
        let mut report = BlobRecoveryReport::default();
        let mut root_changed = false;
        let day_folder = today.format("%Y%m%d").to_string();

        for entry in fs::read_dir(&*self.root).map_err(|_| storage_error())? {
            let entry = entry.map_err(|_| storage_error())?;
            let kind = entry.file_type().map_err(|_| storage_error())?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if kind.is_file() && owned_temporary(&name) {
                fs::remove_file(entry.path()).map_err(|_| storage_error())?;
                report.removed_temporaries += 1;
                root_changed = true;
                continue;
            }
            if !kind.is_dir() || kind.is_symlink() || !valid_shard(&name) {
                continue;
            }
            let shard = entry.path();
            let mut changed = false;
            for candidate in fs::read_dir(&shard).map_err(|_| storage_error())? {
                let candidate = candidate.map_err(|_| storage_error())?;
                let kind = candidate.file_type().map_err(|_| storage_error())?;
                if !kind.is_file() || kind.is_symlink() {
                    continue;
                }
                let Some(filename) = candidate.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if owned_temporary(&filename) {
                    fs::remove_file(candidate.path()).map_err(|_| storage_error())?;
                    report.removed_temporaries += 1;
                    changed = true;
                    continue;
                }
                let orphan = valid_hash(&filename)
                    && filename.starts_with(&name)
                    && !referenced.contains(&filename);
                if !orphan {
                    continue;
                }
                if retired.contains(&filename) {
                    match fs::remove_file(candidate.path()) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(_) => return Err(storage_error()),
                    }
                    report.removed_retired += 1;
                    changed = true;
                } else {
                    let orphans_root = self.root.join("orphans");
                    create_directory(&orphans_root)?;
                    let day_dir = orphans_root.join(&day_folder);
                    create_directory(&day_dir)?;
                    let destination = day_dir.join(&filename);
                    match fs::symlink_metadata(&destination) {
                        Ok(meta) if meta.file_type().is_symlink() || meta.is_dir() => {
                            return Err(storage_error());
                        }
                        Ok(_) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(_) => return Err(storage_error()),
                    }
                    fs::rename(candidate.path(), &destination).map_err(|_| storage_error())?;
                    sync_directory(&day_dir)?;
                    report.quarantined_orphans += 1;
                    changed = true;
                    root_changed = true;
                }
            }
            if changed {
                sync_directory(&shard)?;
            }
        }

        let orphans_root = self.root.join("orphans");
        if prune_quarantine
            && let Ok(meta) = fs::symlink_metadata(&orphans_root)
            && meta.is_dir()
            && !meta.file_type().is_symlink()
        {
            let mut orphans_changed = false;
            for entry in fs::read_dir(&orphans_root).map_err(|_| storage_error())? {
                let entry = entry.map_err(|_| storage_error())?;
                let kind = entry.file_type().map_err(|_| storage_error())?;
                if !kind.is_dir() || kind.is_symlink() {
                    continue;
                }
                let Some(dir_name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                let Some(dir_date) = parse_quarantine_date(&dir_name) else {
                    continue;
                };
                if today.signed_duration_since(dir_date).num_days()
                    < ORPHAN_QUARANTINE_RETENTION_DAYS
                {
                    continue;
                }
                let day_path = entry.path();
                for item in fs::read_dir(&day_path).map_err(|_| storage_error())? {
                    let item = item.map_err(|_| storage_error())?;
                    let item_kind = item.file_type().map_err(|_| storage_error())?;
                    if !item_kind.is_file() || item_kind.is_symlink() {
                        continue;
                    }
                    let Some(fname) = item.file_name().to_str().map(str::to_owned) else {
                        continue;
                    };
                    if valid_hash(&fname) {
                        match fs::remove_file(item.path()) {
                            Ok(()) => report.pruned_quarantine_files += 1,
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                            Err(_) => return Err(storage_error()),
                        }
                    }
                }
                if fs::remove_dir(&day_path).is_ok() {
                    orphans_changed = true;
                }
            }
            if orphans_changed {
                sync_directory(&orphans_root)?;
            }
        }

        if root_changed {
            sync_directory(&self.root)?;
        }
        Ok(report)
    }

    pub(crate) fn has_any_shard_blob(&self) -> Result<bool, AppError> {
        let _files = self.files.lock().map_err(|_| storage_error())?;
        check_directory(&self.root)?;
        for entry in fs::read_dir(&*self.root).map_err(|_| storage_error())? {
            let entry = entry.map_err(|_| storage_error())?;
            let kind = entry.file_type().map_err(|_| storage_error())?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !kind.is_dir() || kind.is_symlink() || !valid_shard(&name) {
                continue;
            }
            for candidate in fs::read_dir(entry.path()).map_err(|_| storage_error())? {
                let candidate = candidate.map_err(|_| storage_error())?;
                let kind = candidate.file_type().map_err(|_| storage_error())?;
                if !kind.is_file() || kind.is_symlink() {
                    continue;
                }
                if let Some(filename) = candidate.file_name().to_str()
                    && valid_hash(filename)
                    && filename.starts_with(&name)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

/// Records message body blob hashes into `blob_retirements` for folders matching
/// `folder_predicate` before those folders are deleted in the same transaction.
pub(super) fn retire_folder_blobs_where<P: rusqlite::Params>(
    tx: &Connection,
    folder_predicate: &str,
    params: P,
    reason: &str,
    retired_at: &str,
) -> Result<(), AppError> {
    let hashes: Vec<String> = {
        let sql = format!(
            "SELECT DISTINCT b.raw_sha256
             FROM message_bodies b
             JOIN messages m ON m.id = b.message_id
             JOIN folders f ON f.id = m.folder_id
             WHERE {folder_predicate}"
        );
        let mut stmt = tx.prepare(&sql)?;
        stmt.query_map(params, |row| row.get(0))?
            .collect::<Result<_, _>>()?
    };
    retire_blob_hashes(tx, hashes.iter().map(String::as_str), reason, retired_at)
}

pub(super) fn retire_blob_hashes<'a>(
    tx: &Connection,
    hashes: impl IntoIterator<Item = &'a str>,
    reason: &str,
    retired_at: &str,
) -> Result<(), AppError> {
    let mut stmt = tx.prepare(
        "INSERT OR IGNORE INTO blob_retirements (raw_sha256, reason, retired_at)
         VALUES (?1, ?2, ?3)",
    )?;
    for hash in hashes {
        if valid_hash(hash) {
            stmt.execute(params![hash, reason, retired_at])?;
        }
    }
    Ok(())
}

const BODY_IDENTITY: &str = "SELECT m.id, m.account_id, m.mailbox_source_id, a.revision,
    m.folder_id, f.remote_name, m.uid_validity, m.uid, m.size, m.has_attachment, coalesce(mv.position_version,0),coalesce(mv.content_version,0)
    FROM messages m LEFT JOIN message_versions mv ON mv.message_id=m.id
    JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
    JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
        AND f.mailbox_source_id = m.mailbox_source_id AND f.selectable = 1
    WHERE m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.id = ?1
        AND NOT EXISTS(SELECT 1 FROM message_deletions d WHERE d.message_id=m.id)";

/// Identity of a local Sent copy (sending.md section 9.3). It has no UID:
/// the snapshot, not the server, is the raw message.
fn read_local_identity(db: &Connection, outbox_id: &str) -> Result<Option<BodyIdentity>, AppError> {
    Ok(db
        .query_row(
            &format!(
                "SELECT o.account_id, a.mailbox_source_id, a.revision, f.id, f.remote_name, o.snapshot_size
                 {LOCAL_COPIES} AND o.id = ?1"
            ),
            [outbox_id],
            |row| {
                Ok(BodyIdentity {
                    message_id: format!("{LOCAL_SENT_PREFIX}{outbox_id}"),
                    account_id: row.get(0)?,
                    mailbox_source_id: row.get(1)?,
                    account_revision: row.get(2)?,
                    position_version: 0,
                    content_version: 0,
                    folder_id: row.get(3)?,
                    remote_name: row.get(4)?,
                    uid_validity: 0,
                    uid: 0,
                    has_attachment: false,
                    size: row
                        .get::<_, Option<i64>>(5)?
                        .and_then(|value| u64::try_from(value).ok()),
                })
            },
        )
        .optional()?)
}

pub(super) fn read_identity(
    db: &Connection,
    message_id: &str,
) -> Result<Option<BodyIdentity>, AppError> {
    if let Some(outbox_id) = message_id.strip_prefix(LOCAL_SENT_PREFIX) {
        return read_local_identity(db, outbox_id);
    }
    Ok(db
        .query_row(BODY_IDENTITY, [message_id], |row| {
            Ok(BodyIdentity {
                message_id: row.get(0)?,
                account_id: row.get(1)?,
                mailbox_source_id: row.get(2)?,
                account_revision: row.get(3)?,
                position_version: row.get(10)?,
                content_version: row.get(11)?,
                folder_id: row.get(4)?,
                remote_name: row.get(5)?,
                uid_validity: row.get(6)?,
                uid: row.get(7)?,
                has_attachment: row.get(9)?,
                size: row
                    .get::<_, Option<i64>>(8)?
                    .map(|value| {
                        u64::try_from(value)
                            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(8, value))
                    })
                    .transpose()?,
            })
        })
        .optional()?)
}

fn unsigned<T: TryFrom<i64>>(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<T> {
    let value: i64 = row.get(column)?;
    T::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, value))
}

pub(super) fn current(db: &Connection, identity: &BodyIdentity) -> Result<bool, AppError> {
    Ok(read_identity(db, &identity.message_id)?
        .is_some_and(|current| current.same_message(identity)))
}

fn failure_value(failure: BodyFailureCode) -> &'static str {
    failure.as_db_str()
}

fn mapping_available(
    conn: &Connection,
    identity: &BodyIdentity,
    backend: crate::accounts::backend::MailBackend,
) -> Result<bool, AppError> {
    use crate::accounts::backend::MailBackend;
    if !matches!(backend, MailBackend::Graph | MailBackend::Ews) {
        return Ok(true);
    }
    let positions = super::message_identity::positions(
        conn,
        &identity.account_id,
        &identity.mailbox_source_id,
        &[&identity.message_id],
        false,
    )?;
    Ok(positions
        .get(&identity.message_id)
        .is_some_and(|position| position.can_fetch))
}

fn can_fetch_remote_in(conn: &Connection, identity: &BodyIdentity) -> Result<bool, AppError> {
    if identity.message_id.starts_with(LOCAL_SENT_PREFIX) {
        return Ok(false);
    }
    let profile = match Storage::account_backend_in(conn, &identity.account_id) {
        Ok(profile) => profile,
        Err(error) if error.code == ErrorCode::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !profile.capabilities.supports_on_demand_body
        || !mapping_available(conn, identity, profile.backend)?
    {
        return Ok(false);
    }
    let row: Option<(String, Option<String>, String)> = conn
        .query_row(
            "SELECT body_state, body_failure, sync_link_state FROM messages WHERE id = ?1",
            [&identity.message_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((state, failure, link_raw)) = row else {
        return Ok(false);
    };
    let link = SyncLinkState::from_db_str(&link_raw)
        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
    if link != SyncLinkState::Linked {
        return Ok(false);
    }
    match state.as_str() {
        "missing" | "fetching" => Ok(true),
        "failed" => match failure {
            None => Ok(true),
            Some(raw) => {
                let code = BodyFailureCode::from_db_str(&raw)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                Ok(code.is_retryable())
            }
        },
        "ready" => body_is_partial_in(conn, identity),
        _ => Ok(false),
    }
}

fn can_refetch_remote_in(conn: &Connection, identity: &BodyIdentity) -> Result<bool, AppError> {
    if identity.message_id.starts_with(LOCAL_SENT_PREFIX) {
        return Ok(false);
    }
    let profile = match Storage::account_backend_in(conn, &identity.account_id) {
        Ok(profile) => profile,
        Err(error) if error.code == ErrorCode::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !profile.capabilities.supports_on_demand_body
        || !mapping_available(conn, identity, profile.backend)?
    {
        return Ok(false);
    }
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT sync_link_state, body_retention FROM messages WHERE id = ?1",
            [&identity.message_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((link_raw, retention_raw)) = row else {
        return Ok(false);
    };
    let link = SyncLinkState::from_db_str(&link_raw)
        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
    let retention = BodyRetention::from_db_str(&retention_raw)
        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
    Ok(link == SyncLinkState::Linked && retention != BodyRetention::Authoritative)
}

fn body_is_partial_in(conn: &Connection, identity: &BodyIdentity) -> Result<bool, AppError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM message_bodies b JOIN messages m ON m.id = b.message_id
         WHERE b.message_id = ?1 AND m.body_state = 'ready' AND b.is_partial = 1)",
        [&identity.message_id],
        |row| row.get(0),
    )?)
}

// Keep the small task table as the outer loop even on a freshly upgraded
// database with no planner statistics. A failed LEFT JOIN still retires the
// interrupted task, but never makes an unverified original readable again.
pub(in crate::storage) const RECOVER_INFLIGHT: &str =
    "SELECT m.id, m.body_retention, b.raw_sha256, b.raw_size
     FROM body_inflight bi CROSS JOIN messages m ON m.id = bi.message_id
     LEFT JOIN message_bodies b ON b.message_id = m.id
       AND m.body_state = 'fetching'
       AND (m.body_retention = 'authoritative' OR bi.rebuilding = 1)
       AND (m.body_retention <> 'pinned' OR (b.is_partial = 0 AND b.raw_size > 0))
       AND NOT EXISTS (SELECT 1 FROM message_content_pending WHERE message_id = m.id)";

// Before 0091 a withdrawn rendering had no task record. An intact, complete
// pinned original is still usable, but a cache-only download must be retried.
// During move isolation, Graph/EWS track changes in move_content_evidence
// until the source is revalidated, even if its old change key reappeared.
const RECOVER_LEGACY: &str =
    "SELECT m.id, m.body_retention, b.raw_sha256, b.raw_size,
            coalesce(v.position_version, 0), coalesce(v.content_version, 0)
     FROM messages m
     LEFT JOIN message_versions v ON v.message_id = m.id
     LEFT JOIN message_bodies b ON b.message_id = m.id
       AND (m.body_retention = 'authoritative'
            OR (m.body_retention = 'pinned' AND b.is_partial = 0 AND b.raw_size > 0))
       AND NOT EXISTS (SELECT 1 FROM message_content_pending WHERE message_id = m.id)
       AND NOT EXISTS (SELECT 1 FROM move_content_evidence e WHERE e.message_id = m.id
            AND (e.revision <> 0 OR e.rebound <> 0 OR e.content_version <> coalesce(v.content_version, 0)))
     WHERE m.body_state = 'fetching'
       AND NOT EXISTS (SELECT 1 FROM body_inflight WHERE message_id = m.id)";

#[derive(PartialEq, Eq)]
struct InterruptedBody {
    id: String,
    retention: String,
    raw: Option<StoredBlob>,
}

enum BodyVerification {
    Intact,
    Missing,
    Retry,
}

impl InterruptedBody {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let sha: Option<String> = row.get(2)?;
        let size: Option<i64> = row.get(3)?;
        let raw = sha.zip(size).and_then(|(sha256, size)| {
            Some(StoredBlob {
                sha256,
                size: size.try_into().ok()?,
            })
        });
        Ok(Self {
            id: row.get(0)?,
            retention: row.get(1)?,
            raw,
        })
    }

    fn verify(&self, blobs: &BlobStore) -> BodyVerification {
        let Some(blob) = &self.raw else {
            return BodyVerification::Missing;
        };
        if !valid_hash(&blob.sha256) || blob.size > MAX_MESSAGE_BYTES as u64 {
            return BodyVerification::Missing;
        }
        match blobs.verify_for_use(blob) {
            Ok(true) => BodyVerification::Intact,
            Err(_) if self.retention == "pinned" => BodyVerification::Retry,
            _ => BodyVerification::Missing,
        }
    }

    // Return None when the file is temporarily unavailable. The row stays
    // unreadable until a later maintenance pass can verify its contents.
    fn restore(
        &self,
        db: &Connection,
        result: BodyVerification,
    ) -> rusqlite::Result<Option<usize>> {
        let (state, failure) = match result {
            BodyVerification::Retry => return Ok(None),
            BodyVerification::Intact => ("ready", None),
            BodyVerification::Missing if self.retention == "authoritative" => {
                ("failed", Some("corrupt"))
            }
            BodyVerification::Missing => ("missing", None),
        };
        let changed = db
            .prepare_cached(
                "UPDATE messages SET body_state = ?2, body_failure = ?3
             WHERE id = ?1 AND body_state = 'fetching'",
            )?
            .execute(params![self.id, state, failure])?;
        Ok(Some(if failure.is_some() { changed } else { 0 }))
    }
}

#[derive(PartialEq, Eq)]
struct LegacyBody {
    body: InterruptedBody,
    position_version: i64,
    content_version: i64,
}

impl LegacyBody {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            body: InterruptedBody::read(row)?,
            position_version: row.get(4)?,
            content_version: row.get(5)?,
        })
    }
}

pub(crate) struct LegacyBodySweep(Storage);

pub(crate) struct VerifiedLegacyBodies(Vec<(LegacyBody, BodyVerification)>);

impl LegacyBodySweep {
    /// The pre-0091 search can visit every header. Run it on a query-only
    /// sibling after releasing the service lock. Close the snapshot before I/O.
    pub(crate) fn verify(self) -> Result<VerifiedLegacyBodies, AppError> {
        let reader = self.0;
        let tasks = reader
            .db
            .prepare(RECOVER_LEGACY)?
            .query_map([], LegacyBody::read)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(VerifiedLegacyBodies(
            tasks
                .into_iter()
                .map(|task| {
                    let result = task.body.verify(&reader.blobs);
                    (task, result)
                })
                .collect(),
        ))
    }
}

impl Storage {
    pub(crate) fn body_prefetch_neighbors(&self, id: &str) -> Result<Vec<String>, AppError> {
        use super::messages::VISIBLE_MESSAGES;
        let anchor: Option<(String, String)> = self
            .db
            .query_row(
                &format!(
                    "SELECT m.folder_id, m.received_at {VISIBLE_MESSAGES}
                      AND m.id = ?1 AND m.sync_link_state = 'linked'"
                ),
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((folder, received)) = anchor else {
            return Ok(Vec::new());
        };
        let mut ids = Vec::with_capacity(4);
        for (comparison, order) in [("<", "DESC"), (">", "ASC")] {
            let mut query = self.db.prepare_cached(&format!(
                "SELECT m.id, m.body_state, m.sync_link_state
                 FROM messages m INDEXED BY messages_by_folder
                 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                 WHERE m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                   AND m.folder_id = ?1
                   AND (m.received_at, m.id) {comparison} (?2, ?3)
                 ORDER BY m.received_at {order}, m.id {order} LIMIT 2"
            ))?;
            for row in query.query_map(params![folder, received, id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })? {
                let (neighbor_id, state, link_state) = row?;
                if state == "missing" && link_state == "linked" {
                    ids.push(neighbor_id);
                }
            }
        }
        Ok(ids)
    }

    /// The frozen snapshot of a local Sent copy, rendered on demand: the
    /// snapshot is the raw message and no body cache row exists for it.
    pub(super) fn local_snapshot(&self, identity: &BodyIdentity) -> Result<StoredBlob, AppError> {
        let outbox_id = identity
            .message_id
            .strip_prefix(LOCAL_SENT_PREFIX)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let (sha256, size): (String, i64) = self
            .db
            .query_row(
                "SELECT snapshot_hash, snapshot_size FROM outbox
                 WHERE id = ?1 AND snapshot_hash IS NOT NULL AND snapshot_released_at IS NULL",
                [outbox_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let size = u64::try_from(size).map_err(|_| AppError::new(ErrorCode::NotFound))?;
        if !valid_hash(&sha256) || size > MAX_MESSAGE_BYTES as u64 {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        Ok(StoredBlob { sha256, size })
    }

    pub(super) fn local_rendered(
        &self,
        identity: &BodyIdentity,
    ) -> Result<(StoredBlob, Rendered), AppError> {
        let blob = self.local_snapshot(identity)?;
        // A missing or corrupt snapshot file is a clean not-found, never a panic.
        let raw = self
            .blobs
            .read(&blob)
            .map_err(|_| AppError::new(ErrorCode::NotFound))?;
        let rendered = crate::mail::render::render(&raw, &identity.message_id)
            .map_err(|_| AppError::new(ErrorCode::NotFound))?;
        Ok((blob, rendered))
    }

    pub(crate) fn body_identity(&self, message_id: &str) -> Result<BodyIdentity, AppError> {
        read_identity(&self.db, message_id)?.ok_or_else(|| AppError::new(ErrorCode::NotFound))
    }

    pub(crate) fn body_identity_current(&self, identity: &BodyIdentity) -> Result<bool, AppError> {
        current(&self.db, identity)
    }

    /// Admission metadata only: never load a possibly large cached body merely
    /// to decide whether a notification read or copy is still eligible.
    pub(crate) fn notification_header(
        &self,
        id: &str,
    ) -> Result<Option<(String, String, bool)>, AppError> {
        let sql = format!(
            "SELECT m.subject, m.received_at, m.is_read {} AND m.id = ?1 AND f.role = 'inbox' AND {} AND NOT {} AND NOT ({})",
            super::messages::VISIBLE_MESSAGES,
            super::messages::NOT_MOVING,
            super::messages::archived_sql!(),
            super::messages::blocked_sql!()
        );
        Ok(self
            .db
            .prepare_cached(&sql)?
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional()?)
    }

    pub(crate) fn is_message_sender_blocked(&self, message_id: &str) -> Result<bool, AppError> {
        let Some(blocked) = self
            .db
            .query_row(
                &format!(
                    "SELECT CASE WHEN ({}) THEN 1 ELSE 0 END \
                     FROM messages m WHERE m.id = ?1",
                    super::messages::blocked_sql!()
                ),
                [message_id],
                |row| row.get::<_, bool>(0),
            )
            .optional()?
        else {
            return Ok(false);
        };
        Ok(blocked)
    }

    /// The UI may inspect old/read mail in any visible server folder. This
    /// projection deliberately does not materialize body text or attachments.
    pub(crate) fn verification_code_header(&self, id: &str) -> Result<Option<String>, AppError> {
        Ok(self
            .db
            .query_row(
                &format!(
                    "SELECT m.subject {} AND m.id = ?1",
                    super::messages::VISIBLE_MESSAGES
                ),
                [id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn body_can_fetch_remote(&self, identity: &BodyIdentity) -> Result<bool, AppError> {
        if identity.message_id.starts_with(LOCAL_SENT_PREFIX) {
            return Ok(false);
        }
        if !self
            .account_capabilities(&identity.account_id)?
            .supports_on_demand_body
        {
            return Ok(false);
        }
        can_fetch_remote_in(&self.db, identity)
    }

    pub(crate) fn body_can_refetch_remote(
        &self,
        identity: &BodyIdentity,
    ) -> Result<bool, AppError> {
        if identity.message_id.starts_with(LOCAL_SENT_PREFIX) {
            return Ok(false);
        }
        if !self
            .account_capabilities(&identity.account_id)?
            .supports_on_demand_body
        {
            return Ok(false);
        }
        can_refetch_remote_in(&self.db, identity)
    }

    pub(crate) fn body_begin(&mut self, identity: &BodyIdentity) -> Result<bool, AppError> {
        if !self
            .account_capabilities(&identity.account_id)?
            .supports_on_demand_body
        {
            return Ok(false);
        }
        let tx = self.db.transaction()?;
        if !current(&tx, identity)? {
            return Ok(false);
        }
        if !can_fetch_remote_in(&tx, identity)? {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE messages SET body_state = 'fetching', body_failure = NULL
             WHERE id = ?1 AND sync_link_state = 'linked'
               AND (body_state = 'missing'
                    OR (body_state = 'failed'
                        AND (body_failure IS NULL
                             OR body_failure NOT IN ('tooLarge', 'corrupt', 'stale', 'parse'))))",
            [&identity.message_id],
        )? > 0;
        if changed {
            tx.prepare_cached("INSERT OR REPLACE INTO body_inflight (message_id) VALUES (?1)")?
                .execute([&identity.message_id])?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Transitions a non-ready remote-linked message to `fetching` for a manual
    /// reload, allowing retries even after prior `stale` / `tooLarge` failures.
    pub(crate) fn body_begin_force(&mut self, identity: &BodyIdentity) -> Result<bool, AppError> {
        if !self
            .account_capabilities(&identity.account_id)?
            .supports_on_demand_body
        {
            return Ok(false);
        }
        let tx = self.db.transaction()?;
        if !current(&tx, identity)? {
            return Ok(false);
        }
        if !can_refetch_remote_in(&tx, identity)? {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE messages SET body_state = 'fetching', body_failure = NULL
             WHERE id = ?1 AND sync_link_state = 'linked'
               AND body_retention <> 'authoritative'
               AND body_state IN ('missing', 'fetching', 'failed')",
            [&identity.message_id],
        )? > 0;
        if changed {
            tx.prepare_cached("INSERT OR REPLACE INTO body_inflight (message_id) VALUES (?1)")?
                .execute([&identity.message_id])?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Withdraw the old sanitized version before rebuilding it outside the lock.
    pub(crate) fn body_rebuild(&mut self, identity: &BodyIdentity) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        if !current(&tx, identity)? {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE messages SET body_state = 'fetching', body_failure = NULL
             WHERE id = ?1 AND body_state = 'ready'",
            [&identity.message_id],
        )? > 0;
        if changed {
            tx.prepare_cached(
                "INSERT OR REPLACE INTO body_inflight (message_id,rebuilding) VALUES (?1,1)",
            )?
            .execute([&identity.message_id])?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Call only under the manager's matching task-generation guard.
    pub(crate) fn body_fail(
        &mut self,
        identity: &BodyIdentity,
        failure: BodyFailureCode,
    ) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        if !current(&tx, identity)? {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE messages SET body_state = 'failed', body_failure = ?2
             WHERE id = ?1 AND body_state = 'fetching'",
            params![identity.message_id, failure_value(failure)],
        )? > 0;
        if changed {
            tx.prepare_cached("DELETE FROM body_inflight WHERE message_id = ?1")?
                .execute([&identity.message_id])?;
        }
        tx.commit()?;
        if changed && failure == BodyFailureCode::Corrupt {
            self.emit_diagnostic(crate::diagnostics::DiagnosticEvent::AuthoritativeBodyCorrupt);
        }
        Ok(changed)
    }

    // The only non-shutdown interruption of a rebuild is an explicit
    // invalidation. Restore the same previously ready input, never promote
    // its sanitizer version. Readers must still rebuild before serving HTML.
    pub(crate) fn interrupt_body_rebuild(
        &mut self,
        identity: &BodyIdentity,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        if current(&tx, identity)?
            && tx.execute(
                "UPDATE messages SET body_state = 'ready'
             WHERE id = ?1 AND body_state = 'fetching'
             AND EXISTS (SELECT 1 FROM body_inflight WHERE message_id = ?1 AND rebuilding = 1)
             AND EXISTS (SELECT 1 FROM message_bodies WHERE message_id = ?1)
             AND NOT EXISTS (SELECT 1 FROM message_content_pending WHERE message_id = ?1)",
                [&identity.message_id],
            )? > 0
        {
            tx.execute(
                "DELETE FROM body_inflight WHERE message_id = ?1",
                [&identity.message_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// A cancelled old flight cannot overwrite a ready result. The manager must
    /// additionally exclude a newer flight under its task-generation guard.
    pub(crate) fn body_reset(&mut self, identity: &BodyIdentity) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        if !current(&tx, identity)? {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE messages SET body_state = 'missing', body_failure = NULL
             WHERE id = ?1 AND body_state = 'fetching' AND body_retention <> 'authoritative'",
            [&identity.message_id],
        )? > 0;
        if changed {
            tx.prepare_cached("DELETE FROM body_inflight WHERE message_id = ?1")?
                .execute([&identity.message_id])?;
        }
        tx.commit()?;
        Ok(changed)
    }

    pub(crate) fn body_is_partial(&self, identity: &BodyIdentity) -> Result<bool, AppError> {
        if !current(&self.db, identity)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        body_is_partial_in(&self.db, identity)
    }

    pub(crate) fn body_cache(
        &self,
        identity: &BodyIdentity,
    ) -> Result<Option<CachedBody>, AppError> {
        if !current(&self.db, identity)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        if identity.message_id.starts_with(LOCAL_SENT_PREFIX) {
            let (raw, rendered) = self.local_rendered(identity)?;
            return Ok(Some(CachedBody {
                raw,
                rendered,
                sanitizer_version: SANITIZER_VERSION,
                authoritative: true,
                is_partial: false,
            }));
        }
        let result = self
            .db
            .query_row(
                "SELECT b.raw_sha256, b.raw_size, b.plain_text, b.sanitized_html,
                b.sanitizer_version, b.links, b.remote_images_blocked, b.truncated,
                m.body_retention, b.is_partial
             FROM message_bodies b JOIN messages m ON m.id = b.message_id
             WHERE b.message_id = ?1 AND m.body_state = 'ready'",
                [&identity.message_id],
                |row| {
                    Ok((
                        StoredBlob {
                            sha256: row.get(0)?,
                            size: unsigned(row, 1)?,
                        },
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, u32>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, u32>(6)?,
                        row.get::<_, bool>(7)?,
                        row.get::<_, String>(8)?,
                        row.get::<_, bool>(9)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            raw,
            plain_text,
            sanitized_html,
            sanitizer_version,
            links,
            remote_images_blocked,
            truncated,
            retention_raw,
            is_partial,
        )) = result
        else {
            return Ok(None);
        };
        let retention = BodyRetention::from_db_str(&retention_raw)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        if !valid_hash(&raw.sha256) || raw.size > MAX_MESSAGE_BYTES as u64 {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        }
        let mut statement = self.db.prepare(
            "SELECT part_index, content_id, filename, mime_type, size, is_inline
             FROM message_parts WHERE message_id = ?1 ORDER BY part_index",
        )?;
        let parts = statement
            .query_map([&identity.message_id], |row| {
                Ok(RenderedPart {
                    part_index: unsigned(row, 0)?,
                    content_id: row.get(1)?,
                    filename: row.get(2)?,
                    mime_type: row.get(3)?,
                    size: unsigned(row, 4)?,
                    is_inline: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(CachedBody {
            raw,
            rendered: Rendered {
                plain_text,
                sanitized_html,
                links: decode(&links)?,
                remote_images_blocked,
                truncated,
                parts,
                list_unsubscribe: None,
                list_unsubscribe_post: false,
            },
            sanitizer_version,
            authoritative: retention == BodyRetention::Authoritative,
            is_partial,
        }))
    }

    /// Resource paths need only the raw reference, never a copy of the HTML.
    pub(crate) fn body_raw(&self, identity: &BodyIdentity) -> Result<Option<StoredBlob>, AppError> {
        Ok(self.body_stamp(identity)?.map(|(raw, _version)| raw))
    }

    pub(crate) fn body_stamp(
        &self,
        identity: &BodyIdentity,
    ) -> Result<Option<(StoredBlob, u32)>, AppError> {
        Ok(self
            .body_stamp_with_upgrade(identity)?
            .map(|(raw, version, _)| (raw, version)))
    }

    /// Returns `(current_raw, sanitizer_version, upgraded_from_partial_raw)`
    /// for a ready body. `upgraded_from_partial_raw` is populated only when a
    /// partial cache (`is_partial = 1`) was transparently upgraded to a full
    /// MIME cache (`is_partial = 0`) with identical sanitized HTML and links, so
    /// already-open reader bindings survive attachment downloads.
    pub(crate) fn body_stamp_with_upgrade(
        &self,
        identity: &BodyIdentity,
    ) -> Result<Option<(StoredBlob, u32, Option<StoredBlob>)>, AppError> {
        if !current(&self.db, identity)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        if identity.message_id.starts_with(LOCAL_SENT_PREFIX) {
            return Ok(Some((
                self.local_snapshot(identity)?,
                SANITIZER_VERSION,
                None,
            )));
        }
        let raw = self
            .db
            .query_row(
                "SELECT b.raw_sha256, b.raw_size, b.sanitizer_version,
                        b.upgraded_from_sha256, b.upgraded_from_size
                 FROM message_bodies b
                 JOIN messages m ON m.id = b.message_id
                 WHERE b.message_id = ?1 AND m.body_state = 'ready'",
                [&identity.message_id],
                |row| {
                    let upgraded_sha: Option<String> = row.get(3)?;
                    let upgraded_size: Option<i64> = row.get(4)?;
                    let upgraded = match (upgraded_sha, upgraded_size) {
                        (Some(sha256), Some(size)) => Some(StoredBlob {
                            sha256,
                            size: u64::try_from(size)
                                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(4, size))?,
                        }),
                        _ => None,
                    };
                    Ok((
                        StoredBlob {
                            sha256: row.get(0)?,
                            size: unsigned(row, 1)?,
                        },
                        row.get(2)?,
                        upgraded,
                    ))
                },
            )
            .optional()?;
        if raw.as_ref().is_some_and(|(raw, _version, upgraded)| {
            !valid_hash(&raw.sha256)
                || raw.size > MAX_MESSAGE_BYTES as u64
                || upgraded
                    .as_ref()
                    .is_some_and(|u| !valid_hash(&u.sha256) || u.size > MAX_MESSAGE_BYTES as u64)
        }) {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        }
        Ok(raw)
    }

    /// Duplicate CIDs resolve to the first inline entity in MIME pre-order.
    /// The selected entity is always scoped to this currently visible message.
    /// The raw message and the stored description of one listed attachment.
    pub(crate) fn body_attachment(
        &self,
        identity: &BodyIdentity,
        part_index: usize,
    ) -> Result<Option<(StoredBlob, RenderedPart)>, AppError> {
        if identity.message_id.starts_with(LOCAL_SENT_PREFIX) {
            let (raw, rendered) = self.local_rendered(identity)?;
            return Ok(rendered
                .parts
                .into_iter()
                .find(|part| part.part_index == part_index)
                .map(|part| (raw, part)));
        }
        let Some(raw) = self.body_raw(identity)? else {
            return Ok(None);
        };
        let part = self
            .db
            .query_row(
                "SELECT part_index, content_id, filename, mime_type, size, is_inline
                 FROM message_parts WHERE message_id = ?1 AND part_index = ?2",
                params![identity.message_id, part_index as i64],
                |row| {
                    Ok(RenderedPart {
                        part_index: row.get::<_, i64>(0)? as usize,
                        content_id: row.get(1)?,
                        filename: row.get(2)?,
                        mime_type: row.get(3)?,
                        size: row.get::<_, i64>(4)?.max(0) as u64,
                        is_inline: row.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        Ok(part.map(|part| (raw, part)))
    }

    /// Any part with a matching Content-ID can be referenced, including one a
    /// sender labelled as an attachment, and the comparison ignores ASCII case.
    pub(crate) fn body_part(
        &self,
        identity: &BodyIdentity,
        content_id: &str,
    ) -> Result<Option<(StoredBlob, RenderedPart)>, AppError> {
        if identity.message_id.starts_with(LOCAL_SENT_PREFIX) {
            let (raw, rendered) = self.local_rendered(identity)?;
            return Ok(rendered
                .parts
                .into_iter()
                .find(|part| {
                    part.content_id
                        .as_deref()
                        .is_some_and(|cid| cid.eq_ignore_ascii_case(content_id))
                })
                .map(|part| (raw, part)));
        }
        let Some(raw) = self.body_raw(identity)? else {
            return Ok(None);
        };
        let part = self
            .db
            .query_row(
                "SELECT part_index, content_id, filename, mime_type, size, is_inline
             FROM message_parts WHERE message_id = ?1 AND content_id COLLATE NOCASE = ?2
             ORDER BY part_index LIMIT 1",
                params![identity.message_id, content_id],
                |row| {
                    Ok(RenderedPart {
                        part_index: unsigned(row, 0)?,
                        content_id: row.get(1)?,
                        filename: row.get(2)?,
                        mime_type: row.get(3)?,
                        size: unsigned(row, 4)?,
                        is_inline: row.get(5)?,
                    })
                },
            )
            .optional()?;
        Ok(part.map(|part| (raw, part)))
    }

    pub(crate) fn body_link(
        &self,
        identity: &BodyIdentity,
        index: usize,
    ) -> Result<Option<String>, AppError> {
        Ok(self
            .body_links(identity)?
            .and_then(|links| links.get(index).cloned()))
    }

    /// Link enumeration never selects cached HTML or MIME payloads.
    pub(crate) fn body_links(
        &self,
        identity: &BodyIdentity,
    ) -> Result<Option<Vec<String>>, AppError> {
        if !current(&self.db, identity)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        if identity.message_id.starts_with(LOCAL_SENT_PREFIX) {
            return Ok(Some(self.local_rendered(identity)?.1.links));
        }
        let links = self
            .db
            .query_row(
                "SELECT b.links FROM message_bodies b JOIN messages m ON m.id = b.message_id
             WHERE b.message_id = ?1 AND m.body_state = 'ready'",
                [&identity.message_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        links.map(|links| decode(&links)).transpose()
    }

    /// `blob` has already been durably written outside the service lock. A failed
    /// identity check or transaction leaves only an unreferenced startup-GC blob.
    #[allow(dead_code)]
    pub(crate) fn body_commit(
        &mut self,
        identity: &BodyIdentity,
        blob: &StoredBlob,
        rendered: &Rendered,
    ) -> Result<bool, AppError> {
        self.body_commit_download(identity, blob, rendered, false, false)
    }

    pub(crate) fn body_commit_download(
        &mut self,
        identity: &BodyIdentity,
        blob: &StoredBlob,
        rendered: &Rendered,
        is_partial: bool,
        pin_offline: bool,
    ) -> Result<bool, AppError> {
        let links = encode(&rendered.links)?;
        let preview = preview(rendered.plain_text.as_deref());
        let tx = self.db.transaction()?;
        if !current(&tx, identity)? {
            return Ok(false);
        }
        self.blobs.require_live(blob)?;
        let eligible: bool = tx.query_row(
            "SELECT body_state IN ('fetching', 'ready') AND (id NOT IN (SELECT message_id FROM message_content_pending) OR NOT ?2) FROM messages WHERE id = ?1",
            params![identity.message_id,is_partial],
            |row| row.get(0),
        )?;
        if !eligible {
            return Ok(false);
        }
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let previous: Option<(String, i64, bool, Option<String>, String, u32)> = tx
            .query_row(
                "SELECT raw_sha256, raw_size, is_partial, sanitized_html, links, sanitizer_version
                 FROM message_bodies WHERE message_id = ?1",
                [&identity.message_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .optional()?;
        let mut preserved_partial: Option<(String, i64)> = None;
        if let Some((
            prev_sha,
            prev_size,
            prev_is_partial,
            prev_sanitized_html,
            prev_links,
            prev_sanitizer_version,
        )) = previous
            && prev_sha != blob.sha256
        {
            retire_blob_hashes(&tx, [prev_sha.as_str()], "body_replace", &now)?;
            if prev_is_partial
                && !is_partial
                && prev_sanitizer_version == SANITIZER_VERSION
                && prev_sanitized_html == rendered.sanitized_html
                && prev_links == links
            {
                preserved_partial = Some((prev_sha, prev_size));
            }
        }
        let (upgraded_from_sha256, upgraded_from_size) = match &preserved_partial {
            Some((sha, size)) => (Some(sha.as_str()), Some(*size)),
            None => (None, None),
        };
        tx.execute(
            "INSERT INTO message_bodies
                (message_id, raw_sha256, raw_size, plain_text, sanitized_html,
                 sanitizer_version, links, remote_images_blocked, truncated, fetched_at,
                 is_partial, upgraded_from_sha256, upgraded_from_size)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(message_id) DO UPDATE SET
                raw_sha256=excluded.raw_sha256, raw_size=excluded.raw_size,
                plain_text=excluded.plain_text, sanitized_html=excluded.sanitized_html,
                sanitizer_version=excluded.sanitizer_version, links=excluded.links,
                remote_images_blocked=excluded.remote_images_blocked,
                truncated=excluded.truncated, is_partial=excluded.is_partial,
                upgraded_from_sha256=excluded.upgraded_from_sha256,
                upgraded_from_size=excluded.upgraded_from_size",
            params![
                identity.message_id,
                blob.sha256,
                i64::try_from(blob.size).map_err(|_| storage_error())?,
                rendered.plain_text,
                rendered.sanitized_html,
                SANITIZER_VERSION,
                links,
                rendered.remote_images_blocked,
                rendered.truncated,
                now,
                is_partial,
                upgraded_from_sha256,
                upgraded_from_size,
            ],
        )?;
        if let Some((prev_sha, _)) = &preserved_partial {
            tx.execute(
                "UPDATE message_translations
                 SET raw_sha256 = ?2
                 WHERE message_id = ?1 AND raw_sha256 = ?3 AND sanitizer_version = ?4",
                params![
                    identity.message_id,
                    blob.sha256,
                    prev_sha,
                    SANITIZER_VERSION
                ],
            )?;
        }
        tx.execute(
            "DELETE FROM message_parts WHERE message_id = ?1",
            [&identity.message_id],
        )?;
        {
            let mut statement = tx.prepare(
                "INSERT INTO message_parts (message_id, part_index, content_id, filename, mime_type, size, is_inline)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for part in &rendered.parts {
                statement.execute(params![
                    identity.message_id,
                    i64::try_from(part.part_index).map_err(|_| storage_error())?,
                    part.content_id,
                    part.filename,
                    part.mime_type,
                    i64::try_from(part.size).map_err(|_| storage_error())?,
                    part.is_inline
                ])?;
            }
        }
        tx.prepare_cached("DELETE FROM message_content_pending WHERE message_id=?1")?
            .execute([&identity.message_id])?;
        // The header-based guess becomes the real answer: any listed non-inline part.
        let has_attachment = rendered.parts.iter().any(|part| !part.is_inline);
        // A complete body in a kept-offline folder (or a one-shot offline
        // download) is pinned so automatic cache eviction will not remove it
        // and folder cache clearing can find it. `authoritative` is never changed.
        tx.execute(
            "UPDATE messages SET preview = ?2, preview_state = 'ready', preview_version = 1, body_state = 'ready', body_failure = NULL,
                offline_failure = CASE WHEN ?5 THEN offline_failure ELSE NULL END,
                has_attachment = ?3,
                list_unsubscribe = COALESCE(?4, NULLIF(list_unsubscribe, ''), ''),
                body_retention = CASE
                    WHEN body_retention = 'authoritative' THEN 'authoritative'
                    WHEN ?6 AND NOT ?5 THEN 'pinned'
                    WHEN NOT ?5 AND EXISTS (
                        SELECT 1 FROM folder_preferences fp
                        WHERE fp.folder_id = messages.folder_id AND fp.keep_offline = 1
                    ) THEN 'pinned'
                    ELSE body_retention
                END
             WHERE id = ?1",
            params![
                identity.message_id,
                preview,
                has_attachment,
                rendered.list_unsubscribe,
                is_partial,
                pin_offline,
            ],
        )?;
        super::messages::upsert_unsubscribe_post(
            &tx,
            &identity.message_id,
            Some(rendered.list_unsubscribe_post),
        )?;
        tx.prepare_cached("DELETE FROM body_inflight WHERE message_id = ?1")?
            .execute([&identity.message_id])?;
        super::search_index::refresh_message(&tx, &identity.message_id)?;
        tx.commit()?;
        Ok(true)
    }

    /// Prunes a bounded batch while the service lock serializes DB publication.
    /// A recent file write or reuse gets the same grace period as a retirement.
    pub(crate) fn prune_retired_blobs(
        &mut self,
        min_age_secs: i64,
        limit: usize,
    ) -> Result<usize, AppError> {
        self.prune_retired_blob_stats(min_age_secs, limit)
            .map(|(count, _)| count)
    }

    /// Missing files settle retirement records but release no bytes.
    pub(crate) fn prune_retired_blob_stats(
        &mut self,
        min_age_secs: i64,
        limit: usize,
    ) -> Result<(usize, u64), AppError> {
        let Some(cutoff) = TimeDelta::try_seconds(min_age_secs.max(0))
            .and_then(|age| Utc::now().checked_sub_signed(age))
        else {
            return Ok((0, 0));
        };
        let cutoff_rfc3339 = cutoff.to_rfc3339_opts(SecondsFormat::Millis, true);
        let hashes: Vec<String> = {
            let mut candidates = self.db.prepare_cached(
                "SELECT DISTINCT r.raw_sha256
                 FROM blob_retirements r INDEXED BY blob_retirements_by_time
                 WHERE r.retired_at <= ?1
                   AND length(r.raw_sha256) = 64 AND r.raw_sha256 NOT GLOB '*[^0-9a-f]*'
                   AND NOT EXISTS (SELECT 1 FROM blob_retirements newer
                       WHERE newer.raw_sha256 = r.raw_sha256 AND newer.retired_at > ?1)
                   AND NOT EXISTS (SELECT 1 FROM message_bodies b WHERE b.raw_sha256 = r.raw_sha256)
                   AND NOT EXISTS (SELECT 1 FROM draft_attachments a WHERE a.blob_hash = r.raw_sha256)
                   AND NOT EXISTS (SELECT 1 FROM signature_images i WHERE i.blob_hash = r.raw_sha256)
                   AND NOT EXISTS (SELECT 1 FROM template_files t WHERE t.blob_hash = r.raw_sha256)
                   AND NOT EXISTS (SELECT 1 FROM outbox o WHERE o.snapshot_hash = r.raw_sha256)
                   AND NOT EXISTS (SELECT 1 FROM accounts a WHERE a.icon_blob_hash = r.raw_sha256)
                 LIMIT ?2",
            )?;
            candidates
                .query_map(
                    params![cutoff_rfc3339, i64::try_from(limit).unwrap_or(i64::MAX)],
                    |row| row.get::<_, String>(0),
                )?
                .collect::<Result<Vec<_>, _>>()?
        };
        let (removed, freed) = self.blobs.remove_retired_batch(&hashes, cutoff.into())?;
        if !removed.is_empty() {
            let tx = self.db.transaction()?;
            {
                let mut delete = tx.prepare_cached(
                    "DELETE FROM blob_retirements WHERE raw_sha256 = ?1 AND retired_at <= ?2",
                )?;
                for hash in &removed {
                    delete.execute(params![hash, cutoff_rfc3339])?;
                }
            }
            tx.commit()?;
        }
        Ok((removed.len(), freed))
    }

    /// O(1) startup recovery of interrupted in-flight body downloads tracked in
    /// `body_inflight`. Never scans `messages` or the 256-shard blob directory.
    pub(crate) fn recover_inflight_bodies(&mut self) -> Result<(), AppError> {
        let interrupted = self
            .db
            .prepare_cached(RECOVER_INFLIGHT)?
            .query_map([], InterruptedBody::read)?
            .collect::<Result<Vec<_>, _>>()?;
        if interrupted.is_empty() {
            return Ok(());
        }
        // Startup has exclusive access. Verify files before the writer transaction.
        let verified = interrupted
            .iter()
            .map(|body| body.verify(&self.blobs))
            .collect::<Vec<_>>();
        let tx = self.db.transaction()?;
        let mut corrupt_events = 0;
        let mut retry = false;
        for (body, result) in interrupted.iter().zip(verified) {
            if let Some(corrupt) = body.restore(&tx, result)? {
                corrupt_events += corrupt;
            } else {
                retry = true;
            }
        }
        tx.execute("DELETE FROM body_inflight", [])?;
        if retry {
            tx.execute(
                "UPDATE storage_perf_state SET legacy_fetching_swept = 0 WHERE id = 1",
                [],
            )?;
        }
        tx.commit()?;
        self.report_corrupt_bodies(corrupt_events);
        Ok(())
    }

    pub(crate) fn prepare_legacy_body_sweep(&self) -> Result<Option<LegacyBodySweep>, AppError> {
        let swept: bool = self
            .db
            .prepare_cached("SELECT legacy_fetching_swept FROM storage_perf_state WHERE id = 1")?
            .query_row([], |row| row.get(0))?;
        if swept {
            return Ok(None);
        }
        self.legacy_body_sweep().map(Some)
    }

    fn legacy_body_sweep(&self) -> Result<LegacyBodySweep, AppError> {
        let directory = self.blobs.root.parent().ok_or_else(storage_error)?;
        self.open_read_only_sibling(directory).map(LegacyBodySweep)
    }

    /// Re-read the same eligibility checks by primary key. A live download or
    /// completed task no longer belongs to us. A legacy task that moved or
    /// changed its reference needs a new verification outside the lock.
    pub(crate) fn finish_legacy_body_sweep(
        &mut self,
        verified: VerifiedLegacyBodies,
    ) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        let mut corrupt_events = 0;
        let mut retry = false;
        {
            let mut current = tx.prepare_cached(&format!("{RECOVER_LEGACY} AND m.id = ?1"))?;
            for (task, result) in verified.0 {
                let Some(now) = current
                    .query_row([&task.body.id], LegacyBody::read)
                    .optional()?
                else {
                    continue;
                };
                if now == task
                    && let Some(corrupt) = task.body.restore(&tx, result)?
                {
                    corrupt_events += corrupt;
                } else {
                    retry = true;
                }
            }
        }
        if !retry {
            tx.execute(
                "UPDATE storage_perf_state SET legacy_fetching_swept = 1 WHERE id = 1",
                [],
            )?;
        }
        tx.commit()?;
        self.report_corrupt_bodies(corrupt_events);
        Ok(!retry)
    }

    #[cfg(test)]
    pub(crate) fn sweep_legacy_fetching_bodies(&mut self) -> Result<bool, AppError> {
        let Some(sweep) = self.prepare_legacy_body_sweep()? else {
            return Ok(false);
        };
        self.finish_legacy_body_sweep(sweep.verify()?)
    }

    /// Reads one PK-cursor slice of candidates for zero-network lazy
    /// `list_unsubscribe_post` backfill from local MIME blob headers.
    pub(crate) fn prepare_unsubscribe_post_backfill(
        &self,
        batch: usize,
    ) -> Result<Option<UnsubscribePostBackfillBatch>, AppError> {
        let (done, cursor): (bool, String) = self
            .db
            .prepare_cached(
                "SELECT unsubscribe_post_backfill_done, unsubscribe_post_cursor_id
                 FROM storage_perf_state WHERE id = 1",
            )?
            .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        if done {
            return Ok(None);
        }
        type Row = (
            String,
            String,
            Option<String>,
            Option<i64>,
            Option<String>,
            Option<i64>,
        );
        let rows: Vec<Row> = self
            .db
            .prepare_cached(prepare_unsubscribe_post_backfill_sql())?
            .query_map(params![cursor, batch as i64], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.is_empty() {
            self.db.execute(
                "UPDATE storage_perf_state SET unsubscribe_post_backfill_done = 1 WHERE id = 1",
                [],
            )?;
            return Ok(None);
        }
        let fetched_count = rows.len();
        let scan_last_id = rows.last().unwrap().0.clone();
        let mut candidates = Vec::new();
        for (id, body_state, unsub, post, sha256, raw_size) in rows {
            if body_state == "ready"
                && unsub.as_deref().is_some_and(|s| !s.is_empty())
                && post.is_none()
            {
                let blob = sha256.zip(raw_size).and_then(|(sha, size)| {
                    u64::try_from(size)
                        .ok()
                        .map(|size| StoredBlob { sha256: sha, size })
                });
                candidates.push(UnsubscribePostCandidate { id, blob });
            }
        }
        Ok(Some(UnsubscribePostBackfillBatch {
            blobs: self.blobs.clone(),
            candidates,
            scan_last_id,
            batch_full: fetched_count >= batch,
        }))
    }

    /// Commits one completed (or budget-paused) slice of `list_unsubscribe_post`
    /// backfill results inside a short write transaction.
    pub(crate) fn commit_unsubscribe_post_backfill(
        &mut self,
        resolved: &[(String, bool)],
        cursor_id: &str,
        finished: bool,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        for (id, one_click) in resolved {
            super::messages::upsert_unsubscribe_post(&tx, id, Some(*one_click))?;
        }
        tx.execute(
            "UPDATE storage_perf_state
             SET unsubscribe_post_cursor_id = ?1, unsubscribe_post_backfill_done = ?2
             WHERE id = 1",
            params![cursor_id, i32::from(finished)],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn report_corrupt_bodies(&mut self, corrupt_events: usize) {
        for _ in 0..corrupt_events {
            let event = crate::diagnostics::DiagnosticEvent::AuthoritativeBodyCorrupt;
            if let Some(sink) = self.diagnostics.get() {
                sink(event);
            } else {
                self.startup_diagnostics.push(event);
            }
        }
    }

    /// Full body & blob recovery (kept for direct unit tests).
    #[cfg(test)]
    pub(crate) fn recover_bodies(&mut self) -> Result<(), AppError> {
        let _ = self.recover_bodies_at(chrono::Utc::now())?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn recover_bodies_at(
        &mut self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<BlobRecoveryReport, AppError> {
        self.recover_inflight_bodies()?;
        // Tests can create unregistered downloads even after the deferred sweep.
        let sweep = self.legacy_body_sweep()?;
        self.finish_legacy_body_sweep(sweep.verify()?)?;
        self.recover_blobs_at(now)
    }

    pub(crate) fn recover_blobs_at(
        &mut self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<BlobRecoveryReport, AppError> {
        // Message bodies, draft attachments and the unreleased send snapshots.
        let referenced = {
            let mut statement = self.db.prepare(
                "SELECT raw_sha256 FROM message_bodies
                 UNION SELECT blob_hash FROM draft_attachments
                 UNION SELECT blob_hash FROM signature_images
                 UNION SELECT blob_hash FROM template_files
                 UNION SELECT snapshot_hash FROM outbox WHERE snapshot_hash IS NOT NULL
                 UNION SELECT icon_blob_hash FROM accounts WHERE icon_blob_hash IS NOT NULL",
            )?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<HashSet<_>, _>>()?
        };
        let retired: HashSet<String> = {
            let mut statement = self
                .db
                .prepare("SELECT DISTINCT raw_sha256 FROM blob_retirements")?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<HashSet<_>, _>>()?
        };
        let body_rows: i64 =
            self.db
                .query_row("SELECT COUNT(*) FROM message_bodies", [], |row| row.get(0))?;
        let prune_quarantine = !(body_rows == 0
            && referenced.is_empty()
            && retired.is_empty()
            && !self.blobs.has_any_shard_blob()?);
        let report =
            self.blobs
                .recover(&referenced, &retired, now.date_naive(), prune_quarantine)?;
        if !retired.is_empty() {
            let tx = self.db.transaction()?;
            {
                let mut del = tx.prepare("DELETE FROM blob_retirements WHERE raw_sha256 = ?1")?;
                for sha256 in &retired {
                    del.execute([sha256])?;
                }
            }
            tx.commit()?;
        }
        if report.quarantined_orphans > 0 {
            let event = crate::diagnostics::DiagnosticEvent::OrphanBlobsQuarantined {
                count: report.quarantined_orphans,
            };
            if let Some(sink) = self.diagnostics.get() {
                sink(event);
            } else {
                self.startup_diagnostics.push(event);
            }
        }
        Ok(report)
    }
}

pub(crate) struct UnsubscribePostCandidate {
    id: String,
    blob: Option<StoredBlob>,
}

pub(crate) struct UnsubscribePostBackfillBatch {
    blobs: BlobStore,
    candidates: Vec<UnsubscribePostCandidate>,
    scan_last_id: String,
    batch_full: bool,
}

impl UnsubscribePostBackfillBatch {
    /// Reads up to 64 KiB header prefixes from local MIME blobs without holding
    /// the database lock, stopping after `budget` so background maintenance
    /// yields promptly to foreground traffic.
    pub(crate) fn scan(self, budget: std::time::Duration) -> (Vec<(String, bool)>, String, bool) {
        if self.candidates.is_empty() {
            return (Vec::new(), self.scan_last_id, !self.batch_full);
        }
        let started = std::time::Instant::now();
        let mut resolved = Vec::with_capacity(self.candidates.len());
        let total = self.candidates.len();
        for (idx, candidate) in self.candidates.into_iter().enumerate() {
            let one_click = candidate
                .blob
                .as_ref()
                .and_then(|blob| self.blobs.read_header_prefix(blob, 65_536))
                .is_some_and(|prefix| {
                    crate::mail::unsubscribe::extract_unsubscribe_from_header_bytes(&prefix).1
                });
            let id = candidate.id;
            resolved.push((id.clone(), one_click));
            if idx + 1 < total && started.elapsed() >= budget {
                return (resolved, id, false);
            }
        }
        (resolved, self.scan_last_id, !self.batch_full)
    }
}

#[cfg(test)]
mod tests;
