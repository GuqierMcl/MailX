//! Data directory inspection, atomic startup migration, and whitelist cleanup.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use mailx_core::{AppError, ErrorCode};
use uuid::Uuid;

use super::{
    BOOTSTRAP_FILE_NAME, INCOMPLETE_MARKER, PendingMigration, SPACE_HEADROOM_BYTES,
    StorageMigrationPhase, StorageMigrationProgress, StorageTargetAction,
};

/// Top-level files copied besides `mailx.sqlite3` (which is exported via `VACUUM INTO`).
pub(super) const MIGRATED_FILES: &[&str] = &["settings.json", "settings.json.bak"];

/// Top-level directories recursively copied during migration.
pub(super) const MIGRATED_DIRS: &[&str] = &["blobs", "image-cache", "updater", "sync-backups"];

/// Complete whitelist of MailX-owned files eligible for old-directory cleanup.
/// `storage-location.json` is intentionally excluded so cleanup of the default
/// directory never destroys the bootstrap pointer.
pub(super) const CLEANUP_WHITELIST_FILES: &[&str] = &[
    "mailx.sqlite3",
    "mailx.sqlite3-wal",
    "mailx.sqlite3-shm",
    "mailx.sqlite3-journal",
    "settings.json",
    "settings.json.bak",
    INCOMPLETE_MARKER,
];

/// Complete whitelist of MailX-owned subdirectories eligible for cleanup.
pub(super) const CLEANUP_WHITELIST_DIRS: &[&str] = &[
    "blobs",
    "image-cache",
    "ai-cache",
    "opened-attachments",
    "logs",
    "updater",
    "mcp",
    "sync-backups",
];

const COPY_CHUNK_BYTES: usize = 256 * 1024;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(80);
const SOURCE_LOCK_RETRY_ATTEMPTS: usize = 40;
const SOURCE_LOCK_RETRY_INTERVAL: Duration = Duration::from_millis(100);

/// Returns true for symbolic links and (on Windows) any NTFS reparse point
/// such as directory junctions (`IO_REPARSE_TAG_MOUNT_POINT`).
pub(super) fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(super) fn field_error(code: ErrorCode, field: &str) -> AppError {
    AppError {
        field: Some(field.to_owned()),
        ..AppError::new(code)
    }
}

pub(super) fn field_error_with_message(code: ErrorCode, field: &str, message: String) -> AppError {
    AppError {
        field: Some(field.to_owned()),
        message,
        ..AppError::new(code)
    }
}

/// Normalizes a path for safe containment/equality comparisons by resolving
/// symlinks on the deepest existing ancestor and preserving any non-existent
/// trailing components.
pub(super) fn normalize_for_compare(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut cursor = path;
    loop {
        if cursor.exists() {
            let mut base = dunce::canonicalize(cursor)
                .unwrap_or_else(|_| dunce::simplified(cursor).to_path_buf());
            for part in missing.into_iter().rev() {
                base.push(part);
            }
            return lexical_normalize(&base);
        }
        match (cursor.file_name(), cursor.parent()) {
            (Some(name), Some(parent)) if !parent.as_os_str().is_empty() => {
                missing.push(name.to_os_string());
                cursor = parent;
            }
            _ => return lexical_normalize(dunce::simplified(path)),
        }
    }
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn component_eq(a: Component<'_>, b: Component<'_>) -> bool {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        a.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        a == b
    }
}

pub(super) fn paths_equal(a: &Path, b: &Path) -> bool {
    let na = normalize_for_compare(a);
    let nb = normalize_for_compare(b);
    let ca: Vec<_> = na.components().collect();
    let cb: Vec<_> = nb.components().collect();
    ca.len() == cb.len() && ca.into_iter().zip(cb).all(|(x, y)| component_eq(x, y))
}

/// Returns true when `candidate` is equal to or strictly inside `ancestor`.
pub(super) fn is_same_or_inside(candidate: &Path, ancestor: &Path) -> bool {
    let nc = normalize_for_compare(candidate);
    let na = normalize_for_compare(ancestor);
    let cc: Vec<_> = nc.components().collect();
    let ca: Vec<_> = na.components().collect();
    if ca.is_empty() || cc.len() < ca.len() {
        return false;
    }
    ca.into_iter()
        .zip(cc)
        .all(|(expected, actual)| component_eq(expected, actual))
}

/// Returns true when `a` and `b` are strictly nested (one contains the other,
/// excluding exact equality).
pub(super) fn is_strictly_nested(a: &Path, b: &Path) -> bool {
    !paths_equal(a, b) && (is_same_or_inside(a, b) || is_same_or_inside(b, a))
}

/// Probes write access inside `dir` (or its nearest existing ancestor when `dir`
/// does not exist yet so cancelling never leaves behind empty directories).
pub(super) fn probe_writable(dir: &Path) -> Result<(), AppError> {
    let display = dir.to_string_lossy().into_owned();
    let probe_dir = dir
        .ancestors()
        .find(|candidate| candidate.exists())
        .ok_or_else(|| {
            field_error_with_message(
                ErrorCode::StorageUnavailable,
                "storageUnwritableDirectory",
                display.clone(),
            )
        })?;
    if !probe_dir.is_dir() {
        return Err(field_error_with_message(
            ErrorCode::StorageUnavailable,
            "storageUnwritableDirectory",
            display,
        ));
    }
    validate_migration_target(probe_dir)?;
    let probe = probe_dir.join(format!(".mailx-probe-{}", Uuid::new_v4()));
    let result = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .and_then(|mut file| file.write_all(b"ok"));
    let _ = fs::remove_file(&probe);
    result.map_err(|_| {
        field_error_with_message(
            ErrorCode::StorageUnavailable,
            "storageUnwritableDirectory",
            display,
        )
    })
}

/// Probes write access directly inside a portable `<exe_dir>/data` directory,
/// cleaning up the probe file and any newly created empty `data/` directory on failure.
pub(super) fn probe_portable_data_dir(data_dir: &Path) -> Result<(), AppError> {
    mailx_core::validate_profile_directory(data_dir)?;
    let existed = data_dir.exists();
    if !existed && fs::create_dir_all(data_dir).is_err() {
        return Err(field_error(
            ErrorCode::StorageUnavailable,
            "portableUnwritableDir",
        ));
    }
    if !data_dir.is_dir() {
        return Err(field_error(
            ErrorCode::StorageUnavailable,
            "portableUnwritableDir",
        ));
    }
    let probe = data_dir.join(format!(".mailx-probe-{}", Uuid::new_v4()));
    let write_res = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .and_then(|mut file| file.write_all(b"ok"));
    let _ = fs::remove_file(&probe);
    if write_res.is_err() {
        if !existed {
            let _ = fs::remove_dir(data_dir);
        }
        return Err(field_error(
            ErrorCode::StorageUnavailable,
            "portableUnwritableDir",
        ));
    }
    Ok(())
}

/// Advisory check for directories inside common real-time cloud-sync folders
/// (whose background file locks and conflict copies can corrupt SQLite WAL).
/// Never blocks the user's choice; surfaced only as a warning in confirmation UI.
pub(crate) fn is_likely_cloud_sync_path(path: &Path) -> bool {
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Some(root) = std::env::var_os(var)
            && !root.is_empty()
        {
            let env_path = PathBuf::from(root);
            if env_path.is_absolute() && is_same_or_inside(path, &env_path) {
                return true;
            }
        }
    }
    for component in path.components() {
        let Component::Normal(segment) = component else {
            continue;
        };
        let Some(raw) = segment.to_str() else {
            continue;
        };
        for part in raw.split(['/', '\\']) {
            let lower = part.trim().to_ascii_lowercase();
            if lower.is_empty() {
                continue;
            }
            let matched = matches!(
                lower.as_str(),
                "onedrive"
                    | "dropbox"
                    | "icloud drive"
                    | "com~apple~clouddocs"
                    | "cloudstorage"
                    | "google drive"
                    | "googledrive"
                    | "box"
                    | "box sync"
                    | "nutstore"
                    | "我的坚果云"
                    | "坚果云"
                    | "baidunetdisk"
                    | "百度网盘"
                    | "baidusyncdisk"
                    | "百度同步盘"
                    | "nextcloud"
                    | "owncloud"
                    | "synologydrive"
                    | "synology drive"
                    | "megasync"
                    | "pcloud"
                    | "aliyundrive"
                    | "阿里云盘"
                    | "夸克网盘"
            ) || lower.starts_with("onedrive -")
                || lower.starts_with("onedrive-")
                || lower.starts_with("dropbox (")
                || lower.starts_with("google drive -")
                || lower.starts_with("googledrive-");
            if matched {
                return true;
            }
        }
    }
    false
}

/// Validates a path selected by the user and resolves it to either an existing
/// MailX database directory (`SwitchToExisting`) or a clean target directory
/// (`MigrateToEmpty`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ValidatedTarget {
    pub(super) selected_dir: PathBuf,
    pub(super) resolved_dir: PathBuf,
    pub(super) action: StorageTargetAction,
    pub(super) source_bytes: u64,
    pub(super) available_bytes: Option<u64>,
    pub(super) existing_database: bool,
    pub(super) cloud_sync_warning: bool,
}

pub(super) fn inspect_target_directory(
    selected: &Path,
    current_dir: &Path,
    default_dir: &Path,
    exe_dir: Option<&Path>,
    temp_dir: &Path,
    require_space_for_source: bool,
) -> Result<ValidatedTarget, AppError> {
    if !selected.is_absolute() {
        return Err(field_error_with_message(
            ErrorCode::Validation,
            "storageUnwritableDirectory",
            selected.to_string_lossy().into_owned(),
        ));
    }
    let selected_clean = dunce::simplified(selected).to_path_buf();

    // 1. Normalize: detect existing database vs auto-nesting under `MailX`.
    let (resolved_dir, existing_database) = if check_existing_database(&selected_clean)? {
        (selected_clean.clone(), true)
    } else if selected_clean
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(super::DATA_DIR_NAME))
    {
        (selected_clean.clone(), false)
    } else {
        let nested = selected_clean.join(super::DATA_DIR_NAME);
        let has_db = check_existing_database(&nested)?;
        (nested, has_db)
    };

    let resolved_display = resolved_dir.to_string_lossy().into_owned();

    if resolved_dir.file_name().is_none() {
        return Err(field_error_with_message(
            ErrorCode::Validation,
            "storageUnwritableDirectory",
            resolved_display,
        ));
    }

    // 2. Reject dangerous or self-referential locations.
    if paths_equal(&resolved_dir, current_dir) {
        return Err(field_error_with_message(
            ErrorCode::Validation,
            "storageSameDirectory",
            resolved_display,
        ));
    }
    if is_strictly_nested(&resolved_dir, current_dir) {
        return Err(field_error_with_message(
            ErrorCode::Validation,
            "storageNestedDirectory",
            resolved_display,
        ));
    }
    if is_strictly_nested(&resolved_dir, default_dir) {
        return Err(field_error_with_message(
            ErrorCode::Validation,
            "storageNestedDirectory",
            resolved_display,
        ));
    }
    if let Some(exe) = exe_dir
        && is_same_or_inside(&resolved_dir, exe)
    {
        return Err(field_error_with_message(
            ErrorCode::Validation,
            "storageInsideAppDirectory",
            resolved_display,
        ));
    }
    if is_same_or_inside(&resolved_dir, temp_dir) {
        return Err(field_error_with_message(
            ErrorCode::Validation,
            "storageInsideTempDirectory",
            resolved_display,
        ));
    }

    let action = if existing_database {
        StorageTargetAction::SwitchToExisting
    } else {
        StorageTargetAction::MigrateToEmpty
    };

    // 3. When migrating into an existing directory, refuse unrelated user files.
    // Ignore `storage-location.json` when targeting `default_dir`, and allow
    // directories marked with `.mailx-migration-incomplete` from a prior crashed attempt.
    if action == StorageTargetAction::MigrateToEmpty && resolved_dir.exists() {
        if !resolved_dir.is_dir() {
            return Err(field_error_with_message(
                ErrorCode::Validation,
                "storageDirectoryNotEmpty",
                resolved_display,
            ));
        }
        let is_default = paths_equal(&resolved_dir, default_dir);
        let has_incomplete = resolved_dir.join(INCOMPLETE_MARKER).is_file();
        if !has_incomplete && !is_dir_effectively_empty(&resolved_dir, is_default)? {
            return Err(field_error_with_message(
                ErrorCode::Validation,
                "storageDirectoryNotEmpty",
                resolved_display,
            ));
        }
    }

    // 4. Write permission probe (without creating junk directories).
    probe_writable(&resolved_dir)?;

    // 5. Disk space check for migration.
    let available_bytes = mailx_core::available_disk_space(&resolved_dir).ok();
    let source_bytes = if action == StorageTargetAction::MigrateToEmpty && require_space_for_source
    {
        compute_migrated_bytes(current_dir)
    } else {
        0
    };
    if action == StorageTargetAction::MigrateToEmpty
        && require_space_for_source
        && let Some(available) = available_bytes
        && available < source_bytes.saturating_add(SPACE_HEADROOM_BYTES)
    {
        return Err(field_error_with_message(
            ErrorCode::StorageUnavailable,
            "storageInsufficientSpace",
            resolved_display,
        ));
    }

    let cloud_sync_warning = is_likely_cloud_sync_path(&resolved_dir);

    Ok(ValidatedTarget {
        selected_dir: selected_clean,
        resolved_dir,
        action,
        source_bytes,
        available_bytes,
        existing_database,
        cloud_sync_warning,
    })
}

/// Only a marked, interrupted snapshot can be treated as a partial copy.
pub(super) fn validate_migration_target(dir: &Path) -> Result<(), AppError> {
    if dir.join(INCOMPLETE_MARKER).is_file() {
        mailx_core::validate_profile_maintenance(dir)
    } else {
        mailx_core::validate_profile_directory(dir)
    }
}

/// Checks whether `dir` holds a valid, schema-compatible existing MailX
/// database. An interrupted migration directory (with `.mailx-migration-incomplete`)
/// is treated as `Ok(false)` (`MigrateToEmpty`); a corrupt, empty, or
/// incompatible `mailx.sqlite3` returns `storageInvalidDatabase`.
fn check_existing_database(dir: &Path) -> Result<bool, AppError> {
    let display = dir.to_string_lossy().into_owned();
    validate_migration_target(dir).map_err(|_| {
        field_error_with_message(
            ErrorCode::Validation,
            "storageInvalidDatabase",
            display.clone(),
        )
    })?;
    if dir.join(INCOMPLETE_MARKER).exists() {
        return Ok(false);
    }
    let db_path = dir.join("mailx.sqlite3");
    let meta = match fs::symlink_metadata(&db_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => {
            return Err(field_error_with_message(
                ErrorCode::Validation,
                "storageInvalidDatabase",
                display,
            ));
        }
    };
    if !meta.is_file() || is_reparse_or_symlink(&meta) {
        return Err(field_error_with_message(
            ErrorCode::Validation,
            "storageInvalidDatabase",
            display,
        ));
    }
    mailx_core::validate_candidate_database(&db_path).map_err(|_| {
        field_error_with_message(ErrorCode::Validation, "storageInvalidDatabase", display)
    })?;
    Ok(true)
}

fn is_dir_effectively_empty(dir: &Path, ignore_bootstrap_file: bool) -> Result<bool, AppError> {
    let display = dir.to_string_lossy().into_owned();
    let entries = fs::read_dir(dir).map_err(|_| {
        field_error_with_message(
            ErrorCode::StorageUnavailable,
            "storageUnwritableDirectory",
            display.clone(),
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|_| {
            field_error_with_message(
                ErrorCode::StorageUnavailable,
                "storageUnwritableDirectory",
                display.clone(),
            )
        })?;
        let name = entry.file_name();
        if ignore_bootstrap_file && name == BOOTSTRAP_FILE_NAME {
            continue;
        }
        return Ok(false);
    }
    Ok(true)
}

/// Computes total bytes of MailX data items that will be copied during migration.
pub(super) fn compute_migrated_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    for name in ["mailx.sqlite3", "mailx.sqlite3-wal"]
        .into_iter()
        .chain(MIGRATED_FILES.iter().copied())
    {
        if let Ok(meta) = fs::symlink_metadata(dir.join(name))
            && meta.is_file()
        {
            total = total.saturating_add(meta.len());
        }
    }
    for sub in MIGRATED_DIRS {
        total = total.saturating_add(dir_regular_bytes(&dir.join(sub)));
    }
    total
}

/// Computes total bytes of whitelisted MailX items eligible for cleanup in `dir`.
pub(super) fn compute_cleanup_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    for name in CLEANUP_WHITELIST_FILES {
        if let Ok(meta) = fs::symlink_metadata(dir.join(name))
            && meta.is_file()
        {
            total = total.saturating_add(meta.len());
        }
    }
    for sub in CLEANUP_WHITELIST_DIRS {
        total = total.saturating_add(dir_regular_bytes(&dir.join(sub)));
    }
    total
}

fn dir_regular_bytes(root: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(root) else {
        return 0;
    };
    if is_reparse_or_symlink(&meta) || !meta.is_dir() {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(m) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_reparse_or_symlink(&m) {
                continue;
            }
            if m.is_dir() {
                stack.push(path);
            } else if m.is_file() {
                total = total.saturating_add(m.len());
            }
        }
    }
    total
}

/// Deletes ONLY MailX's whitelisted data items inside `dir`.
/// Never removes `storage-location.json` or any non-MailX user file.
pub(super) fn cleanup_whitelisted_items(
    dir: &Path,
    default_dir: &Path,
    acquire_lock: bool,
) -> Result<(), AppError> {
    if !dir.exists() {
        return Ok(());
    }
    let lock = if acquire_lock {
        Some(mailx_core::try_lock_data_dir(dir)?)
    } else {
        None
    };

    for name in CLEANUP_WHITELIST_FILES {
        let path = dir.join(name);
        if let Ok(meta) = fs::symlink_metadata(&path)
            && !is_reparse_or_symlink(&meta)
            && !meta.is_dir()
        {
            fs::remove_file(&path).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        }
    }
    for sub in CLEANUP_WHITELIST_DIRS {
        let path = dir.join(sub);
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if is_reparse_or_symlink(&meta) {
                continue;
            }
            if meta.is_dir() {
                fs::remove_dir_all(&path)
                    .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
            }
        }
    }

    if let Some(lock) = lock {
        lock.unlock_and_remove();
    } else {
        let _ = fs::remove_file(dir.join("mailx.lock"));
    }

    // Only attempt a non-recursive remove_dir on non-default custom directories;
    // this safely no-ops if any unrelated user file remains.
    if !paths_equal(dir, default_dir) {
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

/// Collects regular files to copy (relative path, size) under `source_dir`.
fn collect_copy_manifest(source_dir: &Path) -> Result<Vec<(PathBuf, u64)>, AppError> {
    let mut files = Vec::new();
    for name in MIGRATED_FILES {
        let path = source_dir.join(name);
        if let Ok(meta) = fs::symlink_metadata(&path)
            && !is_reparse_or_symlink(&meta)
            && meta.is_file()
        {
            files.push((PathBuf::from(name), meta.len()));
        }
    }
    for sub in MIGRATED_DIRS {
        let root = source_dir.join(sub);
        let Ok(meta) = fs::symlink_metadata(&root) else {
            continue;
        };
        if is_reparse_or_symlink(&meta) || !meta.is_dir() {
            continue;
        }
        let mut stack = vec![PathBuf::from(sub)];
        while let Some(rel_dir) = stack.pop() {
            let abs_dir = source_dir.join(&rel_dir);
            let entries =
                fs::read_dir(&abs_dir).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
            for entry in entries {
                let entry = entry.map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
                let abs_path = entry.path();
                let meta = fs::symlink_metadata(&abs_path)
                    .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
                if is_reparse_or_symlink(&meta) {
                    continue;
                }
                let rel_path = rel_dir.join(entry.file_name());
                if meta.is_dir() {
                    stack.push(rel_path);
                } else if meta.is_file() {
                    files.push((rel_path, meta.len()));
                }
            }
        }
    }
    Ok(files)
}

fn try_lock_source_with_retry(
    source_dir: &Path,
    cancel: &AtomicBool,
) -> Result<Option<mailx_core::DataDirLock>, AppError> {
    for attempt in 0..SOURCE_LOCK_RETRY_ATTEMPTS {
        if cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        match mailx_core::try_lock_data_dir(source_dir) {
            Ok(lock) => return Ok(Some(lock)),
            Err(err)
                if err.code == ErrorCode::AlreadyOpen
                    && attempt + 1 < SOURCE_LOCK_RETRY_ATTEMPTS =>
            {
                std::thread::sleep(SOURCE_LOCK_RETRY_INTERVAL);
            }
            Err(err) => return Err(err),
        }
    }
    Err(AppError::new(ErrorCode::AlreadyOpen))
}

#[derive(Debug)]
pub(super) enum StartupMigrationOutcome {
    Completed,
    Cancelled,
    Failed(AppError),
}

/// Runs the post-exit startup migration from `plan.source_dir` to `plan.target_dir`.
/// The previous process has already terminated, so `source_dir/mailx.lock` can
/// be acquired exclusively with zero lingering in-process core handles.
pub(super) fn run_startup_migration(
    plan: &PendingMigration,
    default_dir: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(StorageMigrationProgress),
) -> StartupMigrationOutcome {
    let source_dir = PathBuf::from(&plan.source_dir);
    let target_dir = PathBuf::from(&plan.target_dir);
    if let Err(error) = validate_migration_target(&target_dir) {
        return StartupMigrationOutcome::Failed(error);
    }
    let source_display = source_dir.to_string_lossy().into_owned();
    let target_display = target_dir.to_string_lossy().into_owned();

    let report = |phase: StorageMigrationPhase,
                  copied_bytes: u64,
                  total_bytes: u64,
                  copied_files: u64,
                  total_files: u64,
                  error: Option<&AppError>,
                  cb: &mut dyn FnMut(StorageMigrationProgress)| {
        cb(StorageMigrationProgress {
            phase,
            source_dir: source_display.clone(),
            target_dir: target_display.clone(),
            copied_bytes,
            total_bytes,
            copied_files,
            total_files,
            error: error.cloned(),
        });
    };

    if !source_dir.is_dir() || !source_dir.join("mailx.sqlite3").is_file() {
        let err = AppError::new(ErrorCode::StorageUnavailable);
        report(
            StorageMigrationPhase::Failed,
            0,
            0,
            0,
            0,
            Some(&err),
            &mut on_progress,
        );
        return StartupMigrationOutcome::Failed(err);
    }

    // 1. Lock source directory exclusively (with bounded retry in case the
    // exiting parent process is still finishing OS handle teardown).
    let source_lock = match try_lock_source_with_retry(&source_dir, cancel) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            report(
                StorageMigrationPhase::Cancelled,
                0,
                0,
                0,
                0,
                None,
                &mut on_progress,
            );
            return StartupMigrationOutcome::Cancelled;
        }
        Err(err) => {
            report(
                StorageMigrationPhase::Failed,
                0,
                0,
                0,
                0,
                Some(&err),
                &mut on_progress,
            );
            return StartupMigrationOutcome::Failed(err);
        }
    };

    // 2. Gather manifest & re-verify free disk space.
    let db_bytes = fs::metadata(source_dir.join("mailx.sqlite3"))
        .map(|m| m.len())
        .unwrap_or(0)
        .saturating_add(
            fs::metadata(source_dir.join("mailx.sqlite3-wal"))
                .map(|m| m.len())
                .unwrap_or(0),
        );
    let manifest = match collect_copy_manifest(&source_dir) {
        Ok(m) => m,
        Err(err) => {
            drop(source_lock);
            report(
                StorageMigrationPhase::Failed,
                0,
                0,
                0,
                0,
                Some(&err),
                &mut on_progress,
            );
            return StartupMigrationOutcome::Failed(err);
        }
    };
    let manifest_bytes: u64 = manifest.iter().map(|(_, len)| *len).sum();
    let total_bytes = db_bytes.saturating_add(manifest_bytes);
    let total_files = (manifest.len() as u64).saturating_add(1);

    if let Ok(available) = mailx_core::available_disk_space(&target_dir)
        && available < total_bytes.saturating_add(SPACE_HEADROOM_BYTES)
    {
        let err = field_error(ErrorCode::StorageUnavailable, "storageInsufficientSpace");
        drop(source_lock);
        report(
            StorageMigrationPhase::Failed,
            0,
            total_bytes,
            0,
            total_files,
            Some(&err),
            &mut on_progress,
        );
        return StartupMigrationOutcome::Failed(err);
    }

    if cancel.load(Ordering::Acquire) {
        drop(source_lock);
        report(
            StorageMigrationPhase::Cancelled,
            0,
            total_bytes,
            0,
            total_files,
            None,
            &mut on_progress,
        );
        return StartupMigrationOutcome::Cancelled;
    }

    report(
        StorageMigrationPhase::Copying,
        0,
        total_bytes,
        0,
        total_files,
        None,
        &mut on_progress,
    );

    let target_existed_before = target_dir.exists();
    let had_incomplete_before = target_dir.join(INCOMPLETE_MARKER).exists();
    let mut created_files: Vec<PathBuf> = Vec::new();
    let mut created_dirs: Vec<PathBuf> = Vec::new();

    let rollback = |created_files: &[PathBuf], created_dirs: &[PathBuf], marker: &Path| {
        for file in created_files.iter().rev() {
            let _ = fs::remove_file(file);
        }
        let _ = fs::remove_file(marker);
        for dir in created_dirs.iter().rev() {
            let _ = fs::remove_dir(dir);
        }
        if !target_existed_before {
            let _ = fs::remove_dir(&target_dir);
        }
    };

    // 3. Prepare target directory and write incomplete marker.
    if !target_existed_before && fs::create_dir_all(&target_dir).is_err() {
        let err = field_error(ErrorCode::StorageUnavailable, "storageUnwritableDirectory");
        drop(source_lock);
        report(
            StorageMigrationPhase::Failed,
            0,
            total_bytes,
            0,
            total_files,
            Some(&err),
            &mut on_progress,
        );
        return StartupMigrationOutcome::Failed(err);
    }

    if plan.clean_target_first || had_incomplete_before {
        if let Err(err) = cleanup_whitelisted_items(&target_dir, default_dir, false)
            .and_then(|()| mailx_core::validate_profile_directory(&target_dir))
        {
            drop(source_lock);
            report(
                StorageMigrationPhase::Failed,
                0,
                total_bytes,
                0,
                total_files,
                Some(&err),
                &mut on_progress,
            );
            return StartupMigrationOutcome::Failed(err);
        }
        if !target_dir.exists() && fs::create_dir_all(&target_dir).is_err() {
            let err = field_error(ErrorCode::StorageUnavailable, "storageUnwritableDirectory");
            drop(source_lock);
            report(
                StorageMigrationPhase::Failed,
                0,
                total_bytes,
                0,
                total_files,
                Some(&err),
                &mut on_progress,
            );
            return StartupMigrationOutcome::Failed(err);
        }
    }

    let marker_path = target_dir.join(INCOMPLETE_MARKER);
    if fs::write(&marker_path, b"migrating\n").is_err() {
        let err = field_error(ErrorCode::StorageUnavailable, "storageUnwritableDirectory");
        rollback(&created_files, &created_dirs, &marker_path);
        drop(source_lock);
        report(
            StorageMigrationPhase::Failed,
            0,
            total_bytes,
            0,
            total_files,
            Some(&err),
            &mut on_progress,
        );
        return StartupMigrationOutcome::Failed(err);
    }

    // 4. Export consistent SQLite snapshot via VACUUM INTO + quick_check(1).
    let target_db = target_dir.join("mailx.sqlite3");
    created_files.push(target_db.clone());
    if let Err(err) = mailx_core::export_database_snapshot(&source_dir, &target_db) {
        rollback(&created_files, &created_dirs, &marker_path);
        drop(source_lock);
        report(
            StorageMigrationPhase::Failed,
            0,
            total_bytes,
            0,
            total_files,
            Some(&err),
            &mut on_progress,
        );
        return StartupMigrationOutcome::Failed(err);
    }

    let mut copied_bytes = db_bytes;
    let mut copied_files = 1u64;
    report(
        StorageMigrationPhase::Copying,
        copied_bytes,
        total_bytes,
        copied_files,
        total_files,
        None,
        &mut on_progress,
    );

    // 5. Copy remaining regular files chunk-by-chunk with cancellation checks.
    let mut buffer = vec![0u8; COPY_CHUNK_BYTES];
    let mut last_emit = Instant::now();
    for (rel_path, expected_len) in &manifest {
        if cancel.load(Ordering::Acquire) {
            rollback(&created_files, &created_dirs, &marker_path);
            drop(source_lock);
            report(
                StorageMigrationPhase::Cancelled,
                copied_bytes,
                total_bytes,
                copied_files,
                total_files,
                None,
                &mut on_progress,
            );
            return StartupMigrationOutcome::Cancelled;
        }
        let src_file_path = source_dir.join(rel_path);
        let dst_file_path = target_dir.join(rel_path);
        if let Some(parent) = dst_file_path.parent()
            && !parent.exists()
            && let Err(err) = create_dirs_tracked(parent, &target_dir, &mut created_dirs)
        {
            rollback(&created_files, &created_dirs, &marker_path);
            drop(source_lock);
            report(
                StorageMigrationPhase::Failed,
                copied_bytes,
                total_bytes,
                copied_files,
                total_files,
                Some(&err),
                &mut on_progress,
            );
            return StartupMigrationOutcome::Failed(err);
        }
        created_files.push(dst_file_path.clone());
        match copy_file_chunked(
            &src_file_path,
            &dst_file_path,
            &mut buffer,
            cancel,
            |delta| {
                copied_bytes = copied_bytes.saturating_add(delta);
                if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                    last_emit = Instant::now();
                    report(
                        StorageMigrationPhase::Copying,
                        copied_bytes.min(total_bytes),
                        total_bytes,
                        copied_files,
                        total_files,
                        None,
                        &mut on_progress,
                    );
                }
            },
        ) {
            Ok(CopyStatus::Done(written)) => {
                if written != *expected_len {
                    let err = AppError::new(ErrorCode::StorageUnavailable);
                    rollback(&created_files, &created_dirs, &marker_path);
                    drop(source_lock);
                    report(
                        StorageMigrationPhase::Failed,
                        copied_bytes,
                        total_bytes,
                        copied_files,
                        total_files,
                        Some(&err),
                        &mut on_progress,
                    );
                    return StartupMigrationOutcome::Failed(err);
                }
                copied_files = copied_files.saturating_add(1);
                if copied_files == total_files || last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                    last_emit = Instant::now();
                    report(
                        StorageMigrationPhase::Copying,
                        copied_bytes.min(total_bytes),
                        total_bytes,
                        copied_files,
                        total_files,
                        None,
                        &mut on_progress,
                    );
                }
            }
            Ok(CopyStatus::Cancelled) => {
                rollback(&created_files, &created_dirs, &marker_path);
                drop(source_lock);
                report(
                    StorageMigrationPhase::Cancelled,
                    copied_bytes,
                    total_bytes,
                    copied_files,
                    total_files,
                    None,
                    &mut on_progress,
                );
                return StartupMigrationOutcome::Cancelled;
            }
            Err(err) => {
                rollback(&created_files, &created_dirs, &marker_path);
                drop(source_lock);
                report(
                    StorageMigrationPhase::Failed,
                    copied_bytes,
                    total_bytes,
                    copied_files,
                    total_files,
                    Some(&err),
                    &mut on_progress,
                );
                return StartupMigrationOutcome::Failed(err);
            }
        }
    }

    // 6. Final verification.
    report(
        StorageMigrationPhase::Verifying,
        total_bytes,
        total_bytes,
        total_files,
        total_files,
        None,
        &mut on_progress,
    );
    if let Err(err) = mailx_core::verify_database_integrity(&target_db) {
        rollback(&created_files, &created_dirs, &marker_path);
        drop(source_lock);
        report(
            StorageMigrationPhase::Failed,
            total_bytes,
            total_bytes,
            total_files,
            total_files,
            Some(&err),
            &mut on_progress,
        );
        return StartupMigrationOutcome::Failed(err);
    }
    for (rel_path, expected_len) in &manifest {
        let actual = fs::metadata(target_dir.join(rel_path)).map(|m| m.len());
        if actual.ok() != Some(*expected_len) {
            let err = AppError::new(ErrorCode::StorageUnavailable);
            rollback(&created_files, &created_dirs, &marker_path);
            drop(source_lock);
            report(
                StorageMigrationPhase::Failed,
                total_bytes,
                total_bytes,
                total_files,
                total_files,
                Some(&err),
                &mut on_progress,
            );
            return StartupMigrationOutcome::Failed(err);
        }
    }

    // 7. Remove incomplete marker & release source lock.
    let _ = fs::remove_file(&marker_path);
    drop(source_lock);

    report(
        StorageMigrationPhase::Switching,
        total_bytes,
        total_bytes,
        total_files,
        total_files,
        None,
        &mut on_progress,
    );
    StartupMigrationOutcome::Completed
}

fn create_dirs_tracked(
    target: &Path,
    stop_at: &Path,
    created_dirs: &mut Vec<PathBuf>,
) -> Result<(), AppError> {
    let mut to_create = Vec::new();
    let mut cursor = target;
    while !cursor.exists() && !paths_equal(cursor, stop_at) {
        to_create.push(cursor.to_path_buf());
        match cursor.parent() {
            Some(parent) => cursor = parent,
            None => break,
        }
    }
    for dir in to_create.into_iter().rev() {
        fs::create_dir(&dir).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        created_dirs.push(dir);
    }
    Ok(())
}

enum CopyStatus {
    Done(u64),
    Cancelled,
}

fn copy_file_chunked(
    src: &Path,
    dst: &Path,
    buffer: &mut [u8],
    cancel: &AtomicBool,
    mut on_chunk: impl FnMut(u64),
) -> Result<CopyStatus, AppError> {
    let mut reader = File::open(src).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    let mut writer = File::create(dst).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    let mut written = 0u64;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(CopyStatus::Cancelled);
        }
        let read = reader
            .read(buffer)
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        if read == 0 {
            break;
        }
        writer
            .write_all(&buffer[..read])
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        written = written.saturating_add(read as u64);
        on_chunk(read as u64);
    }
    writer
        .sync_all()
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    Ok(CopyStatus::Done(written))
}
