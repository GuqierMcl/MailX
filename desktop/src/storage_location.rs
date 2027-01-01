//! Where MailX keeps its data and secrets, custom storage directory migration,
//! and compile-time portable mode.
//!
//! Priority order:
//! 1. `MAILX_DATA_DIR` environment override (dev/smoke profiles, isolated secrets).
//! 2. Compile-time portable build (`PORTABLE_BUILD == true`): `<exe_dir>/data`,
//!    isolated `MailX.portable` secrets, and `<exe_dir>/data/webview`.
//! 3. Installed custom directory via `<default_dir>/storage-location.json`
//!    (`secret_service` stays `"MailX"` so existing credentials survive).
//! 4. Installed default directory (`<app_data_dir.parent()>/MailX`, `"MailX"`).
//!    When `storage-location.json` does not exist, zero extra files are created
//!    and startup is byte-for-byte identical to the stock default path.

mod migration;
pub(crate) mod window_state;

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use mailx_core::{ApiResult, AppError, ErrorCode, OutboxState};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, EventTarget, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use uuid::Uuid;

use crate::commands::{EmptyArgs, authorize, parse, respond};
use crate::state::DesktopState;
use crate::window_chrome::MAIN_WINDOW;

use self::migration::{
    StartupMigrationOutcome, cleanup_whitelisted_items, compute_cleanup_bytes,
    compute_migrated_bytes, field_error, field_error_with_message, inspect_target_directory,
    is_reparse_or_symlink, is_same_or_inside, is_strictly_nested, paths_equal,
    probe_portable_data_dir, run_startup_migration,
};

/// Folder under the platform's application data location (the parent of Tauri's
/// `app_data_dir()`: Application Support on macOS, `%APPDATA%` on Windows,
/// `~/.local/share` on Linux).
pub(crate) const DATA_DIR_NAME: &str = "MailX";

/// Subdirectory beside the executable used by compile-time portable builds.
pub(crate) const PORTABLE_DATA_DIR_NAME: &str = "data";

/// Subdirectory inside the portable data directory holding WebView2 user data.
pub(crate) const PORTABLE_WEBVIEW_DIR_NAME: &str = "webview";

/// Service name of every credential in the system store for normal installed builds.
pub(crate) const SECRET_SERVICE: &str = "MailX";

/// Isolated credential service name for compile-time portable builds so a
/// portable copy can never touch an installed MailX's passwords on the same PC.
pub(crate) const PORTABLE_SECRET_SERVICE: &str = "MailX.portable";

/// Names an alternative user-data-dir. Smoke tests and throwaway profiles set it
/// so they never touch the real data or the real credentials.
pub(crate) const DATA_DIR_OVERRIDE: &str = "MAILX_DATA_DIR";

/// Fixed bootstrap pointer file inside the default MailX data directory.
pub(crate) const BOOTSTRAP_FILE_NAME: &str = "storage-location.json";

/// Marker written inside a target directory while a startup migration is copying.
pub(crate) const INCOMPLETE_MARKER: &str = ".mailx-migration-incomplete";

/// Minimum extra free space required on the target filesystem beyond source bytes.
pub(crate) const SPACE_HEADROOM_BYTES: u64 = 64 * 1024 * 1024;

/// Event name emitted to the main window during startup data migration.
pub(crate) const MIGRATION_EVENT: &str = "mailx://storage-migration";

/// True only when compiled with `--features portable` or `MAILX_PORTABLE=1`.
/// Standard installer builds always compile this to `false`.
pub(crate) const PORTABLE_BUILD: bool = cfg!(mailx_portable);

const BOOTSTRAP_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StorageMode {
    Default,
    Custom,
    Portable,
    EnvOverride,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StorageTargetAction {
    MigrateToEmpty,
    SwitchToExisting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RestoreDefaultMode {
    Migrate,
    SwitchOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RevealStorageTarget {
    Current,
    PendingCleanup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StorageMigrationPhase {
    Idle,
    Copying,
    Verifying,
    Switching,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageMigrationProgress {
    pub(crate) phase: StorageMigrationPhase,
    pub(crate) source_dir: String,
    pub(crate) target_dir: String,
    pub(crate) copied_bytes: u64,
    pub(crate) total_bytes: u64,
    pub(crate) copied_files: u64,
    pub(crate) total_files: u64,
    pub(crate) error: Option<AppError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingStorageCleanup {
    pub(crate) path: String,
    pub(crate) bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageTargetInspection {
    pub(crate) pick_token: String,
    pub(crate) selected_dir: String,
    pub(crate) resolved_dir: String,
    pub(crate) action: StorageTargetAction,
    pub(crate) source_bytes: u64,
    pub(crate) available_bytes: Option<u64>,
    pub(crate) existing_database: bool,
    pub(crate) cloud_sync_warning: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageLocationSnapshot {
    pub(crate) mode: StorageMode,
    pub(crate) current_dir: String,
    pub(crate) default_dir: String,
    pub(crate) default_dir_has_database: bool,
    pub(crate) can_change: bool,
    pub(crate) can_restore_default: bool,
    pub(crate) pending_cleanup: Option<PendingStorageCleanup>,
    pub(crate) migration: Option<StorageMigrationProgress>,
    pub(crate) last_migration_error: Option<AppError>,
    pub(crate) mcp_agents_need_refresh: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingMigration {
    pub(crate) source_dir: String,
    pub(crate) target_dir: String,
    #[serde(default)]
    pub(crate) clean_target_first: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BootstrapFile {
    pub(crate) version: u32,
    #[serde(default)]
    pub(crate) custom_data_dir: Option<String>,
    #[serde(default)]
    pub(crate) pending_cleanup_dir: Option<String>,
    #[serde(default)]
    pub(crate) pending_migration: Option<PendingMigration>,
}

impl BootstrapFile {
    fn is_empty(&self) -> bool {
        self.custom_data_dir.is_none()
            && self.pending_cleanup_dir.is_none()
            && self.pending_migration.is_none()
    }
}

/// Complete startup resolution result. Even when `data_dir` is `Err` (e.g.
/// unplugged external drive or portable run inside `%TEMP%`), metadata stays
/// populated so the startup error screen can guide recovery.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedStorage {
    pub(crate) mode: StorageMode,
    pub(crate) data_dir: Result<PathBuf, AppError>,
    pub(crate) display_dir: PathBuf,
    pub(crate) default_data_dir: PathBuf,
    pub(crate) bootstrap_path: Option<PathBuf>,
    pub(crate) secret_service: String,
    pub(crate) webview_data_dir: Option<PathBuf>,
    pub(crate) pending_cleanup_dir: Option<PathBuf>,
    pub(crate) pending_migration: Option<PendingMigration>,
    pub(crate) corrupt_bootstrap: bool,
}

/// Resolves storage for the running desktop process.
pub(crate) fn resolve_current(app_data_dir: Result<PathBuf, AppError>) -> ResolvedStorage {
    let exe_path = std::env::current_exe().ok();
    let temp_dir = std::env::temp_dir();
    let override_dir = std::env::var_os(DATA_DIR_OVERRIDE);
    resolve_storage(
        PORTABLE_BUILD,
        app_data_dir.as_deref(),
        exe_path.as_deref(),
        &temp_dir,
        override_dir.as_deref(),
    )
}

/// Pure, testable four-tier storage resolver.
pub(crate) fn resolve_storage(
    portable_build: bool,
    app_data_dir: Result<&Path, &AppError>,
    exe_path: Option<&Path>,
    temp_dir: &Path,
    override_dir: Option<&OsStr>,
) -> ResolvedStorage {
    resolve_location(
        portable_build,
        app_data_dir.ok().and_then(Path::parent),
        exe_path,
        temp_dir,
        override_dir,
        false,
    )
}

/// 图形库初始化前仅定位配置，避免提前打开数据库或创建数据目录。
/// 返回 `None` 表示存在待处理迁移（保留当前继承环境）；否则返回已解析的偏好（缺失或损坏按默认处理）。
#[cfg(target_os = "linux")]
pub(crate) fn linux_startup_graphics_compatibility() -> Option<bool> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")));
    let storage = resolve_location(
        PORTABLE_BUILD,
        base.as_deref(),
        std::env::current_exe().ok().as_deref(),
        &std::env::temp_dir(),
        std::env::var_os(DATA_DIR_OVERRIDE).as_deref(),
        true,
    );
    if storage.pending_migration.is_some() {
        return None;
    }
    Some(
        storage
            .data_dir
            .ok()
            .and_then(|dir| mailx_core::SettingsStore::startup_general(&dir))
            .is_some_and(|general| general.linux_graphics_compatibility),
    )
}

fn resolve_location(
    portable_build: bool,
    data_root: Option<&Path>,
    exe_path: Option<&Path>,
    temp_dir: &Path,
    override_dir: Option<&OsStr>,
    read_only_precheck: bool,
) -> ResolvedStorage {
    let unavailable = || AppError::new(ErrorCode::StorageUnavailable);
    let profile = |dir: &Path| {
        if read_only_precheck {
            Ok(dir.to_owned())
        } else {
            checked_profile(dir)
        }
    };

    // Tier 1: Explicit environment variable override (dev / isolated smoke profiles).
    if let Some(dir) = override_dir.filter(|dir| !dir.is_empty()) {
        let data_dir = PathBuf::from(dir);
        let valid = data_dir
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|_| data_dir.is_absolute())
            .map(str::to_owned);
        return match valid {
            Some(name) => ResolvedStorage {
                mode: StorageMode::EnvOverride,
                data_dir: profile(&data_dir),
                display_dir: data_dir.clone(),
                default_data_dir: data_dir,
                bootstrap_path: None,
                secret_service: format!("{SECRET_SERVICE}.{name}"),
                webview_data_dir: None,
                pending_cleanup_dir: None,
                pending_migration: None,
                corrupt_bootstrap: false,
            },
            None => ResolvedStorage {
                mode: StorageMode::EnvOverride,
                data_dir: Err(unavailable()),
                display_dir: data_dir.clone(),
                default_data_dir: data_dir,
                bootstrap_path: None,
                secret_service: SECRET_SERVICE.to_owned(),
                webview_data_dir: None,
                pending_cleanup_dir: None,
                pending_migration: None,
                corrupt_bootstrap: false,
            },
        };
    }

    // Tier 2: Compile-time portable build (`PORTABLE_BUILD == true`).
    if portable_build {
        let Some(exe_dir) = exe_path
            .and_then(|p| p.parent())
            .filter(|p| !p.as_os_str().is_empty())
        else {
            return ResolvedStorage {
                mode: StorageMode::Portable,
                data_dir: Err(unavailable()),
                display_dir: PathBuf::new(),
                default_data_dir: PathBuf::new(),
                bootstrap_path: None,
                secret_service: PORTABLE_SECRET_SERVICE.to_owned(),
                webview_data_dir: None,
                pending_cleanup_dir: None,
                pending_migration: None,
                corrupt_bootstrap: false,
            };
        };
        let exe_dir_clean = dunce::simplified(exe_dir).to_path_buf();
        let data_dir = exe_dir_clean.join(PORTABLE_DATA_DIR_NAME);

        // Guard A: Refuse running directly from an archive preview under %TEMP%.
        if is_same_or_inside(&exe_dir_clean, temp_dir) {
            return ResolvedStorage {
                mode: StorageMode::Portable,
                data_dir: Err(field_error_with_message(
                    ErrorCode::StorageUnavailable,
                    "portableTempDir",
                    exe_dir_clean.to_string_lossy().into_owned(),
                )),
                display_dir: data_dir.clone(),
                default_data_dir: data_dir,
                bootstrap_path: None,
                secret_service: PORTABLE_SECRET_SERVICE.to_owned(),
                webview_data_dir: None,
                pending_cleanup_dir: None,
                pending_migration: None,
                corrupt_bootstrap: false,
            };
        }

        // Guard B: Verify `<exe_dir>/data` is writable (reject Program Files, read-only media).
        // Startup precheck stays read-only so it never creates directories, writes probes, or opens SQLite.
        if read_only_precheck {
            let readable = fs::symlink_metadata(&data_dir)
                .ok()
                .is_some_and(|meta| meta.is_dir() && !is_reparse_or_symlink(&meta));
            if !readable {
                return ResolvedStorage {
                    mode: StorageMode::Portable,
                    data_dir: Err(unavailable()),
                    display_dir: data_dir.clone(),
                    default_data_dir: data_dir,
                    bootstrap_path: None,
                    secret_service: PORTABLE_SECRET_SERVICE.to_owned(),
                    webview_data_dir: None,
                    pending_cleanup_dir: None,
                    pending_migration: None,
                    corrupt_bootstrap: false,
                };
            }
        } else if let Err(err) = probe_portable_data_dir(&data_dir) {
            let error = if matches!(
                err.code,
                ErrorCode::StorageIncompatible | ErrorCode::StorageCorrupt
            ) {
                err
            } else {
                field_error_with_message(
                    err.code,
                    "portableUnwritableDir",
                    exe_dir_clean.to_string_lossy().into_owned(),
                )
            };
            return ResolvedStorage {
                mode: StorageMode::Portable,
                data_dir: Err(error),
                display_dir: data_dir.clone(),
                default_data_dir: data_dir,
                bootstrap_path: None,
                secret_service: PORTABLE_SECRET_SERVICE.to_owned(),
                webview_data_dir: None,
                pending_cleanup_dir: None,
                pending_migration: None,
                corrupt_bootstrap: false,
            };
        }

        let webview_dir = data_dir.join(PORTABLE_WEBVIEW_DIR_NAME);
        return ResolvedStorage {
            mode: StorageMode::Portable,
            data_dir: Ok(data_dir.clone()),
            display_dir: data_dir.clone(),
            default_data_dir: data_dir,
            bootstrap_path: None,
            secret_service: PORTABLE_SECRET_SERVICE.to_owned(),
            webview_data_dir: Some(webview_dir),
            pending_cleanup_dir: None,
            pending_migration: None,
            corrupt_bootstrap: false,
        };
    }

    // Tier 3 & 4: Normal installed build.
    let default_data_dir = match data_root {
        Some(base) if !base.as_os_str().is_empty() => base.join(DATA_DIR_NAME),
        _ => {
            return ResolvedStorage {
                mode: StorageMode::Default,
                data_dir: Err(unavailable()),
                display_dir: PathBuf::new(),
                default_data_dir: PathBuf::new(),
                bootstrap_path: None,
                secret_service: SECRET_SERVICE.to_owned(),
                webview_data_dir: None,
                pending_cleanup_dir: None,
                pending_migration: None,
                corrupt_bootstrap: false,
            };
        }
    };
    let bootstrap_path = default_data_dir.join(BOOTSTRAP_FILE_NAME);

    // If default_data_dir exists as a non-directory or reparse point/symlink, report corrupt.
    if let Ok(meta) = fs::symlink_metadata(&default_data_dir)
        && (!meta.is_dir() || is_reparse_or_symlink(&meta))
    {
        return ResolvedStorage {
            mode: StorageMode::Default,
            data_dir: Err(field_error_with_message(
                ErrorCode::StorageUnavailable,
                "customStorageCorrupt",
                default_data_dir.to_string_lossy().into_owned(),
            )),
            display_dir: default_data_dir.clone(),
            default_data_dir,
            bootstrap_path: Some(bootstrap_path),
            secret_service: SECRET_SERVICE.to_owned(),
            webview_data_dir: None,
            pending_cleanup_dir: None,
            pending_migration: None,
            corrupt_bootstrap: true,
        };
    }

    // Check the selected profile before diagnostics can create its log directory.
    let bootstrap = match read_bootstrap(&bootstrap_path) {
        Ok(None) => {
            return ResolvedStorage {
                mode: StorageMode::Default,
                data_dir: profile(&default_data_dir),
                display_dir: default_data_dir.clone(),
                default_data_dir,
                bootstrap_path: Some(bootstrap_path),
                secret_service: SECRET_SERVICE.to_owned(),
                webview_data_dir: None,
                pending_cleanup_dir: None,
                pending_migration: None,
                corrupt_bootstrap: false,
            };
        }
        Ok(Some(file)) => file,
        Err(()) => {
            return ResolvedStorage {
                mode: StorageMode::Custom,
                data_dir: Err(field_error_with_message(
                    ErrorCode::StorageUnavailable,
                    "customStorageCorrupt",
                    bootstrap_path.to_string_lossy().into_owned(),
                )),
                display_dir: default_data_dir.clone(),
                default_data_dir,
                bootstrap_path: Some(bootstrap_path),
                secret_service: SECRET_SERVICE.to_owned(),
                webview_data_dir: None,
                pending_cleanup_dir: None,
                pending_migration: None,
                corrupt_bootstrap: true,
            };
        }
    };

    let pending_cleanup_dir = bootstrap
        .pending_cleanup_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.file_name().is_some());

    // Validate pending migration if present.
    let pending_migration = match bootstrap.pending_migration {
        Some(plan) => {
            let src = PathBuf::from(plan.source_dir.trim());
            let dst = PathBuf::from(plan.target_dir.trim());
            if !src.is_absolute()
                || !dst.is_absolute()
                || src.file_name().is_none()
                || dst.file_name().is_none()
                || paths_equal(&src, &dst)
                || is_strictly_nested(&src, &dst)
            {
                return ResolvedStorage {
                    mode: StorageMode::Custom,
                    data_dir: Err(field_error_with_message(
                        ErrorCode::StorageUnavailable,
                        "customStorageCorrupt",
                        bootstrap_path.to_string_lossy().into_owned(),
                    )),
                    display_dir: default_data_dir.clone(),
                    default_data_dir,
                    bootstrap_path: Some(bootstrap_path),
                    secret_service: SECRET_SERVICE.to_owned(),
                    webview_data_dir: None,
                    pending_cleanup_dir,
                    pending_migration: None,
                    corrupt_bootstrap: true,
                };
            }
            Some(PendingMigration {
                source_dir: src.to_string_lossy().into_owned(),
                target_dir: dst.to_string_lossy().into_owned(),
                clean_target_first: plan.clean_target_first,
            })
        }
        None => None,
    };

    // Validate customDataDir when specified.
    let custom_dir = bootstrap
        .custom_data_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    match custom_dir {
        Some(custom) if !paths_equal(&custom, &default_data_dir) => {
            if !custom.is_absolute()
                || custom.file_name().is_none()
                || is_strictly_nested(&custom, &default_data_dir)
            {
                return ResolvedStorage {
                    mode: StorageMode::Custom,
                    data_dir: Err(field_error_with_message(
                        ErrorCode::StorageUnavailable,
                        "customStorageCorrupt",
                        custom.to_string_lossy().into_owned(),
                    )),
                    display_dir: custom,
                    default_data_dir,
                    bootstrap_path: Some(bootstrap_path),
                    secret_service: SECRET_SERVICE.to_owned(),
                    webview_data_dir: None,
                    pending_cleanup_dir,
                    pending_migration: None,
                    corrupt_bootstrap: true,
                };
            }
            let missing = pending_migration.is_none()
                && (!custom.is_dir() || custom.join(INCOMPLETE_MARKER).exists());
            if missing {
                return ResolvedStorage {
                    mode: StorageMode::Custom,
                    data_dir: Err(field_error_with_message(
                        ErrorCode::StorageUnavailable,
                        "customStorageMissing",
                        custom.to_string_lossy().into_owned(),
                    )),
                    display_dir: custom,
                    default_data_dir,
                    bootstrap_path: Some(bootstrap_path),
                    secret_service: SECRET_SERVICE.to_owned(),
                    webview_data_dir: None,
                    pending_cleanup_dir,
                    pending_migration: None,
                    corrupt_bootstrap: false,
                };
            }
            ResolvedStorage {
                mode: StorageMode::Custom,
                data_dir: profile(&custom),
                display_dir: custom,
                default_data_dir,
                bootstrap_path: Some(bootstrap_path),
                secret_service: SECRET_SERVICE.to_owned(),
                webview_data_dir: None,
                pending_cleanup_dir,
                pending_migration,
                corrupt_bootstrap: false,
            }
        }
        _ => ResolvedStorage {
            mode: StorageMode::Default,
            data_dir: profile(&default_data_dir),
            display_dir: default_data_dir.clone(),
            default_data_dir,
            bootstrap_path: Some(bootstrap_path),
            secret_service: SECRET_SERVICE.to_owned(),
            webview_data_dir: None,
            pending_cleanup_dir,
            pending_migration,
            corrupt_bootstrap: false,
        },
    }
}

fn checked_profile(dir: &Path) -> Result<PathBuf, AppError> {
    mailx_core::validate_profile_directory(dir)?;
    Ok(dir.to_owned())
}

fn read_bootstrap(path: &Path) -> Result<Option<BootstrapFile>, ()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if is_reparse_or_symlink(&meta) || !meta.is_file() {
        return Err(());
    }
    let bytes = fs::read(path).map_err(|_| ())?;
    let parsed: BootstrapFile = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if parsed.version != BOOTSTRAP_VERSION {
        return Err(());
    }
    Ok(Some(parsed))
}

pub(crate) fn write_bootstrap(path: &Path, file: &BootstrapFile) -> Result<(), AppError> {
    if let Some(parent) = path.parent() {
        mailx_core::validate_profile_maintenance(parent)?;
    }
    if file.is_empty() {
        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(AppError::new(ErrorCode::StorageUnavailable)),
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    }
    let bytes = serde_json::to_vec_pretty(file).map_err(|_| AppError::new(ErrorCode::Internal))?;
    let tmp = path.with_file_name(format!("{BOOTSTRAP_FILE_NAME}.{}.tmp", Uuid::new_v4()));
    let mut handle =
        File::create(&tmp).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    if handle.write_all(&bytes).is_err() || handle.sync_all().is_err() {
        drop(handle);
        let _ = fs::remove_file(&tmp);
        return Err(AppError::new(ErrorCode::StorageUnavailable));
    }
    drop(handle);
    if fs::rename(&tmp, path).is_err() {
        // Windows rename over an existing file can fail with AlreadyExists.
        #[cfg(windows)]
        {
            let backup =
                path.with_file_name(format!("{BOOTSTRAP_FILE_NAME}.{}.bak", Uuid::new_v4()));
            let moved_old = fs::rename(path, &backup).is_ok();
            if fs::rename(&tmp, path).is_ok() {
                if moved_old {
                    let _ = fs::remove_file(&backup);
                }
                return Ok(());
            }
            if moved_old {
                let _ = fs::rename(&backup, path);
            }
        }
        let _ = fs::remove_file(&tmp);
        return Err(AppError::new(ErrorCode::StorageUnavailable));
    }
    Ok(())
}

#[derive(Clone, Debug)]
struct StagedPick {
    token: String,
    resolved_dir: PathBuf,
    action: StorageTargetAction,
}

#[derive(Clone, Debug)]
enum ArmedTransition {
    SwitchToExisting {
        target_dir: PathBuf,
    },
    SwitchToFreshEmpty {
        target_dir: PathBuf,
    },
    MigrateToTarget {
        source_dir: PathBuf,
        target_dir: PathBuf,
        clean_target_first: bool,
    },
    RestoreDefaultSwitchOnly,
}

struct Inner {
    mode: StorageMode,
    current_dir: PathBuf,
    default_dir: PathBuf,
    bootstrap_path: Option<PathBuf>,
    webview_data_dir: Option<PathBuf>,
    pending_cleanup_dir: Option<PathBuf>,
    pending_migration: Option<PendingMigration>,
    corrupt_bootstrap: bool,
    data_dir_ready: bool,
    staged_pick: Option<StagedPick>,
    armed_transition: Option<ArmedTransition>,
    migration_progress: Option<StorageMigrationProgress>,
    last_migration_error: Option<AppError>,
}

/// Managed host state for storage location queries, inspection, two-phase
/// exit-commit transitions, startup migration, and whitelist cleanup.
#[derive(Clone)]
pub(crate) struct StorageLocationState {
    inner: Arc<Mutex<Inner>>,
    cancel_migration: Arc<AtomicBool>,
    apply_lock: Arc<tokio::sync::Mutex<()>>,
}

impl StorageLocationState {
    pub(crate) fn new(resolved: &ResolvedStorage) -> Self {
        let initial_progress =
            resolved
                .pending_migration
                .as_ref()
                .map(|plan| StorageMigrationProgress {
                    phase: StorageMigrationPhase::Copying,
                    source_dir: plan.source_dir.clone(),
                    target_dir: plan.target_dir.clone(),
                    copied_bytes: 0,
                    total_bytes: 0,
                    copied_files: 0,
                    total_files: 0,
                    error: None,
                });
        Self {
            inner: Arc::new(Mutex::new(Inner {
                mode: resolved.mode,
                current_dir: resolved.display_dir.clone(),
                default_dir: resolved.default_data_dir.clone(),
                bootstrap_path: resolved.bootstrap_path.clone(),
                webview_data_dir: resolved.webview_data_dir.clone(),
                pending_cleanup_dir: resolved.pending_cleanup_dir.clone(),
                pending_migration: resolved.pending_migration.clone(),
                corrupt_bootstrap: resolved.corrupt_bootstrap,
                data_dir_ready: resolved.data_dir.is_ok() && resolved.pending_migration.is_none(),
                staged_pick: None,
                armed_transition: None,
                migration_progress: initial_progress,
                last_migration_error: None,
            })),
            cancel_migration: Arc::new(AtomicBool::new(false)),
            apply_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn webview_data_dir(&self) -> Option<PathBuf> {
        self.lock().webview_data_dir.clone()
    }

    pub(crate) fn has_pending_migration(&self) -> bool {
        self.lock().pending_migration.is_some()
    }

    /// Returns the portable window-state directory only when running a
    /// portable build whose `<exe_dir>/data` directory is validated & writable.
    pub(crate) fn portable_window_state_dir(&self) -> Option<PathBuf> {
        let inner = self.lock();
        (PORTABLE_BUILD && inner.data_dir_ready).then(|| inner.current_dir.clone())
    }

    pub(crate) fn resolve_for_retry(
        &self,
        app_data_dir: Result<PathBuf, AppError>,
    ) -> ResolvedStorage {
        // The credential service was selected at startup. Retry the same override
        // even if the environment has changed since then.
        let original = {
            let inner = self.lock();
            (inner.mode == StorageMode::EnvOverride).then(|| inner.current_dir.clone())
        };
        if let Some(path) = original {
            return resolve_storage(
                PORTABLE_BUILD,
                app_data_dir.as_deref(),
                None,
                &std::env::temp_dir(),
                Some(path.as_os_str()),
            );
        }
        resolve_current(app_data_dir)
    }

    pub(crate) fn apply_resolved(&self, resolved: &ResolvedStorage) {
        let mut inner = self.lock();
        inner.mode = resolved.mode;
        inner.current_dir = resolved.display_dir.clone();
        inner.default_dir = resolved.default_data_dir.clone();
        inner.bootstrap_path = resolved.bootstrap_path.clone();
        inner.webview_data_dir = resolved.webview_data_dir.clone();
        inner.pending_cleanup_dir = resolved.pending_cleanup_dir.clone();
        inner.pending_migration = resolved.pending_migration.clone();
        inner.corrupt_bootstrap = resolved.corrupt_bootstrap;
        inner.data_dir_ready = resolved.data_dir.is_ok() && resolved.pending_migration.is_none();
        inner.migration_progress =
            resolved
                .pending_migration
                .as_ref()
                .map(|plan| StorageMigrationProgress {
                    phase: StorageMigrationPhase::Copying,
                    source_dir: plan.source_dir.clone(),
                    target_dir: plan.target_dir.clone(),
                    copied_bytes: 0,
                    total_bytes: 0,
                    copied_files: 0,
                    total_files: 0,
                    error: None,
                });
    }

    /// Executes any `pending_migration` recorded in `storage-location.json`
    /// right before `MailxCore::open_with_progress` in the freshly relaunched process.
    /// Returns the final directory that `DesktopState` should open.
    pub(crate) fn execute_pending_migration_if_any(
        &self,
        app: Option<&AppHandle>,
    ) -> Result<Option<PathBuf>, AppError> {
        let (plan, default_dir, bootstrap_path, previous_mode, previous_cleanup) = {
            let inner = self.lock();
            let Some(plan) = inner.pending_migration.clone() else {
                return Ok(None);
            };
            (
                plan,
                inner.default_dir.clone(),
                inner.bootstrap_path.clone(),
                inner.mode,
                inner.pending_cleanup_dir.clone(),
            )
        };

        mailx_core::validate_profile_directory(Path::new(&plan.source_dir))?;
        // Do NOT clear `cancel_migration` before `run_startup_migration`: an
        // early Cancel click from `StartupLoadingScreen` may already have set it.
        let outcome =
            run_startup_migration(&plan, &default_dir, &self.cancel_migration, |progress| {
                {
                    let mut inner = self.lock();
                    inner.migration_progress = Some(progress.clone());
                }
                if let Some(handle) = app {
                    let _ = handle.emit_to(
                        EventTarget::webview_window(MAIN_WINDOW),
                        MIGRATION_EVENT,
                        progress,
                    );
                }
            });
        self.cancel_migration.store(false, Ordering::Release);

        let source_dir = PathBuf::from(&plan.source_dir);
        let target_dir = PathBuf::from(&plan.target_dir);

        match outcome {
            StartupMigrationOutcome::Completed => {
                let target_is_default = paths_equal(&target_dir, &default_dir);
                let next_mode = if target_is_default {
                    StorageMode::Default
                } else {
                    StorageMode::Custom
                };
                let next_custom = if target_is_default {
                    None
                } else {
                    Some(target_dir.to_string_lossy().into_owned())
                };
                let next_cleanup = Some(source_dir.to_string_lossy().into_owned());
                if let Some(ref bp) = bootstrap_path {
                    write_bootstrap(
                        bp,
                        &BootstrapFile {
                            version: BOOTSTRAP_VERSION,
                            custom_data_dir: next_custom,
                            pending_cleanup_dir: next_cleanup,
                            pending_migration: None,
                        },
                    )?;
                }
                let final_progress = StorageMigrationProgress {
                    phase: StorageMigrationPhase::Completed,
                    source_dir: plan.source_dir,
                    target_dir: plan.target_dir,
                    copied_bytes: 0,
                    total_bytes: 0,
                    copied_files: 0,
                    total_files: 0,
                    error: None,
                };
                {
                    let mut inner = self.lock();
                    inner.mode = next_mode;
                    inner.current_dir = target_dir.clone();
                    inner.pending_cleanup_dir = Some(source_dir);
                    inner.pending_migration = None;
                    inner.migration_progress = None;
                    inner.last_migration_error = None;
                    inner.data_dir_ready = true;
                }
                if let Some(handle) = app {
                    let _ = handle.emit_to(
                        EventTarget::webview_window(MAIN_WINDOW),
                        MIGRATION_EVENT,
                        final_progress,
                    );
                }
                Ok(Some(target_dir))
            }
            StartupMigrationOutcome::Cancelled => {
                let keep_custom = if previous_mode == StorageMode::Custom {
                    Some(source_dir.to_string_lossy().into_owned())
                } else {
                    None
                };
                if let Some(ref bp) = bootstrap_path {
                    write_bootstrap(
                        bp,
                        &BootstrapFile {
                            version: BOOTSTRAP_VERSION,
                            custom_data_dir: keep_custom,
                            pending_cleanup_dir: previous_cleanup
                                .as_ref()
                                .map(|p| p.to_string_lossy().into_owned()),
                            pending_migration: None,
                        },
                    )?;
                }
                {
                    let mut inner = self.lock();
                    inner.current_dir = source_dir.clone();
                    inner.pending_migration = None;
                    inner.migration_progress = None;
                    inner.data_dir_ready = source_dir.is_dir();
                }
                if !source_dir.is_dir() {
                    let missing_err = if previous_mode == StorageMode::Custom {
                        field_error_with_message(
                            ErrorCode::StorageUnavailable,
                            "customStorageMissing",
                            source_dir.to_string_lossy().into_owned(),
                        )
                    } else {
                        AppError::new(ErrorCode::StorageUnavailable)
                    };
                    return Err(missing_err);
                }
                Ok(Some(source_dir))
            }
            StartupMigrationOutcome::Failed(err) => {
                let keep_custom = if previous_mode == StorageMode::Custom {
                    Some(source_dir.to_string_lossy().into_owned())
                } else {
                    None
                };
                if let Some(ref bp) = bootstrap_path {
                    // A protected default directory can also own the pointer.
                    // Surface a failed rollback instead of reporting it cleared.
                    write_bootstrap(
                        bp,
                        &BootstrapFile {
                            version: BOOTSTRAP_VERSION,
                            custom_data_dir: keep_custom,
                            pending_cleanup_dir: previous_cleanup
                                .as_ref()
                                .map(|p| p.to_string_lossy().into_owned()),
                            pending_migration: None,
                        },
                    )?;
                }
                let failure = err.clone();
                let source_exists = source_dir.is_dir();
                {
                    let mut inner = self.lock();
                    inner.current_dir = source_dir.clone();
                    inner.pending_migration = None;
                    inner.migration_progress = None;
                    inner.last_migration_error = Some(failure);
                    inner.data_dir_ready = source_exists;
                }
                if !source_exists {
                    let surfaced = if previous_mode == StorageMode::Custom {
                        field_error_with_message(
                            ErrorCode::StorageUnavailable,
                            "customStorageMissing",
                            source_dir.to_string_lossy().into_owned(),
                        )
                    } else {
                        err
                    };
                    return Err(surfaced);
                }
                Ok(Some(source_dir))
            }
        }
    }

    pub(crate) fn snapshot(&self, core_ready: bool) -> StorageLocationSnapshot {
        let (
            mode,
            current_dir,
            default_dir,
            pending_cleanup_dir,
            corrupt_bootstrap,
            migration,
            last_migration_error,
        ) = {
            let inner = self.lock();
            (
                inner.mode,
                inner.current_dir.clone(),
                inner.default_dir.clone(),
                inner.pending_cleanup_dir.clone(),
                inner.corrupt_bootstrap,
                inner.migration_progress.clone(),
                inner.last_migration_error.clone(),
            )
        };

        let pending_cleanup = if core_ready {
            pending_cleanup_dir.and_then(|dir| {
                if paths_equal(&dir, &current_dir) || !dir.exists() {
                    return None;
                }
                let bytes = compute_cleanup_bytes(&dir);
                (bytes > 0).then(|| PendingStorageCleanup {
                    path: dir.to_string_lossy().into_owned(),
                    bytes,
                })
            })
        } else {
            None
        };

        let default_dir_has_database = default_dir.join("mailx.sqlite3").is_file()
            && !default_dir.join(INCOMPLETE_MARKER).exists();
        let can_change = matches!(mode, StorageMode::Default | StorageMode::Custom);
        let can_restore_default = mode == StorageMode::Custom || corrupt_bootstrap;
        let mcp_agents_need_refresh =
            core_ready && crate::mcp_clients::any_agent_needs_refresh(&current_dir);

        StorageLocationSnapshot {
            mode,
            current_dir: current_dir.to_string_lossy().into_owned(),
            default_dir: default_dir.to_string_lossy().into_owned(),
            default_dir_has_database,
            can_change,
            can_restore_default,
            pending_cleanup,
            migration,
            last_migration_error,
            mcp_agents_need_refresh,
        }
    }

    fn commit_transition_to_disk(&self, transition: ArmedTransition) -> Result<(), AppError> {
        let (bootstrap_path, current_mode, current_dir, default_dir, existing_cleanup) = {
            let inner = self.lock();
            (
                inner
                    .bootstrap_path
                    .clone()
                    .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?,
                inner.mode,
                inner.current_dir.clone(),
                inner.default_dir.clone(),
                inner.pending_cleanup_dir.clone(),
            )
        };

        let next_file = match transition {
            ArmedTransition::SwitchToExisting { target_dir } => {
                let is_default = paths_equal(&target_dir, &default_dir);
                // Preserve any unrelated prior cleanup prompt, but never mark
                // the previous directory or the newly active target for deletion.
                let preserved_cleanup = existing_cleanup
                    .filter(|dir| !paths_equal(dir, &target_dir))
                    .map(|p| p.to_string_lossy().into_owned());
                BootstrapFile {
                    version: BOOTSTRAP_VERSION,
                    custom_data_dir: (!is_default)
                        .then(|| target_dir.to_string_lossy().into_owned()),
                    pending_cleanup_dir: preserved_cleanup,
                    pending_migration: None,
                }
            }
            ArmedTransition::SwitchToFreshEmpty { target_dir } => {
                migration::validate_migration_target(&target_dir)?;
                if target_dir.join(INCOMPLETE_MARKER).exists() {
                    cleanup_whitelisted_items(&target_dir, &default_dir, false)?;
                    mailx_core::validate_profile_directory(&target_dir)?;
                }
                fs::create_dir_all(&target_dir).map_err(|_| {
                    field_error(ErrorCode::StorageUnavailable, "storageUnwritableDirectory")
                })?;
                let is_default = paths_equal(&target_dir, &default_dir);
                let preserved_cleanup = existing_cleanup
                    .filter(|dir| !paths_equal(dir, &target_dir))
                    .map(|p| p.to_string_lossy().into_owned());
                BootstrapFile {
                    version: BOOTSTRAP_VERSION,
                    custom_data_dir: (!is_default)
                        .then(|| target_dir.to_string_lossy().into_owned()),
                    pending_cleanup_dir: preserved_cleanup,
                    pending_migration: None,
                }
            }
            ArmedTransition::MigrateToTarget {
                source_dir,
                target_dir,
                clean_target_first,
            } => {
                // Keep customDataDir pointing at the current working source until
                // the startup migration completes and verifies the target!
                let keep_custom = if current_mode == StorageMode::Custom {
                    Some(current_dir.to_string_lossy().into_owned())
                } else {
                    None
                };
                BootstrapFile {
                    version: BOOTSTRAP_VERSION,
                    custom_data_dir: keep_custom,
                    pending_cleanup_dir: existing_cleanup.map(|p| p.to_string_lossy().into_owned()),
                    pending_migration: Some(PendingMigration {
                        source_dir: source_dir.to_string_lossy().into_owned(),
                        target_dir: target_dir.to_string_lossy().into_owned(),
                        clean_target_first,
                    }),
                }
            }
            ArmedTransition::RestoreDefaultSwitchOnly => {
                let preserved_cleanup = existing_cleanup
                    .filter(|dir| !paths_equal(dir, &default_dir))
                    .map(|p| p.to_string_lossy().into_owned());
                BootstrapFile {
                    version: BOOTSTRAP_VERSION,
                    custom_data_dir: None,
                    pending_cleanup_dir: preserved_cleanup,
                    pending_migration: None,
                }
            }
        };
        write_bootstrap(&bootstrap_path, &next_file)
    }
}

/// Whether an explicit storage switch/migration restart has been armed for the
/// current graceful quit sequence.
pub(crate) fn is_transition_armed(app: &AppHandle) -> bool {
    app.try_state::<StorageLocationState>()
        .is_some_and(|state| state.lock().armed_transition.is_some())
}

/// Called from `compose::close_cancelled` when a graceful quit is aborted or
/// times out: clears any in-memory armed storage transition so nothing is ever
/// written to disk on a cancelled quit.
pub(crate) fn cancel_armed_transition(app: &AppHandle) {
    if let Some(state) = app.try_state::<StorageLocationState>() {
        state.lock().armed_transition = None;
    }
}

/// Called inside `RunEvent::Exit` AFTER all windows have closed and MCP +
/// diagnostics have shut down. Atomically commits any armed transition to
/// `storage-location.json` and returns true when the process should relaunch.
pub(crate) fn commit_exit_transition_and_should_relaunch(app: &AppHandle) -> bool {
    let Some(state) = app.try_state::<StorageLocationState>() else {
        return false;
    };
    let armed = state.lock().armed_transition.take();
    if let Some(transition) = armed {
        return state.commit_transition_to_disk(transition).is_ok();
    }
    false
}

fn current_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
}

async fn ensure_ready_preconditions(
    app: &AppHandle,
    desktop: &DesktopState,
) -> Result<(), AppError> {
    if !crate::compose::composer_windows(app).is_empty() {
        return Err(field_error(ErrorCode::Validation, "storageCloseComposers"));
    }
    let sending = desktop
        .run(|core| core.list_outbox(None, true))
        .await
        .map(|items| items.iter().any(|item| item.state == OutboxState::Sending))
        .unwrap_or(false);
    if sending {
        return Err(AppError::new(ErrorCode::AlreadySending));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApplyLocationArgs {
    pick_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RestoreDefaultArgs {
    mode: RestoreDefaultMode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CleanupPreviousArgs {
    dismiss_only: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RevealDirectoryArgs {
    target: RevealStorageTarget,
}

#[tauri::command]
pub(crate) async fn storage_get_location(
    window: WebviewWindow,
    storage: State<'_, StorageLocationState>,
    desktop: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<StorageLocationSnapshot>, ()> {
    let args =
        authorize(&window, "storage_get_location").and_then(|_| parse::<EmptyArgs>(request.body()));
    let result = match args {
        Err(error) => Err(error),
        Ok(_) => {
            let storage = storage.inner().clone();
            let core_ready = desktop.core().is_ok();
            tauri::async_runtime::spawn_blocking(move || Ok(storage.snapshot(core_ready)))
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))
                .and_then(|r| r)
        }
    };
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn storage_pick_directory(
    window: WebviewWindow,
    storage: State<'_, StorageLocationState>,
    desktop: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Option<StorageTargetInspection>>, ()> {
    let args = authorize(&window, "storage_pick_directory")
        .and_then(|_| parse::<EmptyArgs>(request.body()));
    let result = match args {
        Err(error) => Err(error),
        Ok(_) => {
            let (mode, current_dir, default_dir) = {
                let inner = storage.lock();
                (
                    inner.mode,
                    inner.current_dir.clone(),
                    inner.default_dir.clone(),
                )
            };
            if !matches!(mode, StorageMode::Default | StorageMode::Custom) {
                Err(AppError::new(ErrorCode::Unsupported))
            } else {
                let dialog_window = window.clone();
                let start_dir = if current_dir.is_dir() {
                    current_dir.parent().map(Path::to_path_buf)
                } else {
                    default_dir.parent().map(Path::to_path_buf)
                };
                let picked = tauri::async_runtime::spawn_blocking(move || {
                    let mut picker = dialog_window.dialog().file();
                    if let Some(dir) = start_dir.filter(|d| d.is_dir()) {
                        picker = picker.set_directory(dir);
                    }
                    picker.blocking_pick_folder()
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal));

                match picked {
                    Err(err) => Err(err),
                    Ok(None) => Ok(None),
                    Ok(Some(file_path)) => {
                        let Ok(selected) = file_path.into_path() else {
                            return Ok(respond(Err(field_error_with_message(
                                ErrorCode::Validation,
                                "storageUnwritableDirectory",
                                String::new(),
                            ))));
                        };
                        let core_ready = desktop.core().is_ok();
                        let storage_state = storage.inner().clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            let exe_dir = current_exe_dir();
                            let temp_dir = std::env::temp_dir();
                            let validated = inspect_target_directory(
                                &selected,
                                &current_dir,
                                &default_dir,
                                exe_dir.as_deref(),
                                &temp_dir,
                                core_ready,
                            )?;
                            // When recovering from a StartupFailureScreen (core not ready),
                            // we cannot copy an unreachable source directory; only switching
                            // to an existing database or an empty replacement directory is valid.
                            let token = Uuid::new_v4().to_string();
                            storage_state.lock().staged_pick = Some(StagedPick {
                                token: token.clone(),
                                resolved_dir: validated.resolved_dir.clone(),
                                action: validated.action,
                            });
                            Ok(Some(StorageTargetInspection {
                                pick_token: token,
                                selected_dir: validated.selected_dir.to_string_lossy().into_owned(),
                                resolved_dir: validated.resolved_dir.to_string_lossy().into_owned(),
                                action: validated.action,
                                source_bytes: validated.source_bytes,
                                available_bytes: validated.available_bytes,
                                existing_database: validated.existing_database,
                                cloud_sync_warning: validated.cloud_sync_warning,
                            }))
                        })
                        .await
                        .map_err(|_| AppError::new(ErrorCode::Internal))
                        .and_then(|r| r)
                    }
                }
            }
        }
    };
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn storage_apply_location(
    window: WebviewWindow,
    storage: State<'_, StorageLocationState>,
    desktop: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "storage_apply_location")
        .and_then(|_| parse::<ApplyLocationArgs>(request.body()));
    let result = async {
        let args = args?;
        let _guard = storage.apply_lock.lock().await;

        let (mode, current_dir, default_dir, staged) = {
            let inner = storage.lock();
            (
                inner.mode,
                inner.current_dir.clone(),
                inner.default_dir.clone(),
                inner.staged_pick.clone(),
            )
        };
        if !matches!(mode, StorageMode::Default | StorageMode::Custom) {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let Some(staged) = staged.filter(|pick| pick.token == args.pick_token) else {
            return Err(AppError::validation("pickToken"));
        };

        let core_ready = desktop.core().is_ok();
        if core_ready {
            ensure_ready_preconditions(window.app_handle(), &desktop).await?;
        }

        // Re-validate the chosen directory right before arming to defeat TOCTOU swaps.
        let recheck_dir = staged.resolved_dir.clone();
        let recheck_current = current_dir.clone();
        let recheck_default = default_dir.clone();
        let validated = tauri::async_runtime::spawn_blocking(move || {
            mailx_core::validate_profile_maintenance(&recheck_default)?;
            let exe_dir = current_exe_dir();
            let temp_dir = std::env::temp_dir();
            inspect_target_directory(
                &recheck_dir,
                &recheck_current,
                &recheck_default,
                exe_dir.as_deref(),
                &temp_dir,
                core_ready,
            )
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;

        if !paths_equal(&validated.resolved_dir, &staged.resolved_dir)
            || validated.action != staged.action
        {
            return Err(AppError::validation("targetChanged"));
        }

        let transition = match validated.action {
            StorageTargetAction::SwitchToExisting => ArmedTransition::SwitchToExisting {
                target_dir: validated.resolved_dir.clone(),
            },
            StorageTargetAction::MigrateToEmpty if core_ready => ArmedTransition::MigrateToTarget {
                source_dir: current_dir,
                target_dir: validated.resolved_dir.clone(),
                clean_target_first: false,
            },
            // Recovery from StartupFailureScreen into a fresh empty folder:
            // defer directory creation & any incomplete-marker cleanup until
            // `RunEvent::Exit` so cancelling quit leaves zero filesystem side effects.
            StorageTargetAction::MigrateToEmpty => ArmedTransition::SwitchToFreshEmpty {
                target_dir: validated.resolved_dir.clone(),
            },
        };

        // Arm in memory and trigger standard graceful quit for both Ready and
        // StartupFailureScreen recovery. `storage-location.json` is written ONLY
        // inside `RunEvent::Exit` once quit completes without cancellation.
        storage.lock().staged_pick = None;
        storage.lock().armed_transition = Some(transition);
        if !crate::compose::try_request_quit(window.app_handle()) {
            storage.lock().armed_transition = None;
            return Err(AppError::new(ErrorCode::Conflict));
        }
        Ok(())
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn storage_cancel_migration(
    window: WebviewWindow,
    storage: State<'_, StorageLocationState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "storage_cancel_migration")
        .and_then(|_| parse::<EmptyArgs>(request.body()));
    let result = match args {
        Err(error) => Err(error),
        Ok(_) => {
            storage.cancel_migration.store(true, Ordering::Release);
            Ok(())
        }
    };
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn storage_restore_default(
    window: WebviewWindow,
    storage: State<'_, StorageLocationState>,
    desktop: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "storage_restore_default")
        .and_then(|_| parse::<RestoreDefaultArgs>(request.body()));
    let result = async {
        let args = args?;
        let _guard = storage.apply_lock.lock().await;

        let (mode, current_dir, default_dir, corrupt_bootstrap) = {
            let inner = storage.lock();
            (
                inner.mode,
                inner.current_dir.clone(),
                inner.default_dir.clone(),
                inner.corrupt_bootstrap,
            )
        };
        if mode != StorageMode::Custom && !corrupt_bootstrap {
            return Err(AppError::new(ErrorCode::Unsupported));
        }

        let core_ready = desktop.core().is_ok();
        if core_ready {
            ensure_ready_preconditions(window.app_handle(), &desktop).await?;
        }

        let transition = match args.mode {
            RestoreDefaultMode::SwitchOnly => {
                tauri::async_runtime::spawn_blocking(move || {
                    mailx_core::validate_profile_directory(&default_dir)
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))??;
                ArmedTransition::RestoreDefaultSwitchOnly
            }
            RestoreDefaultMode::Migrate => {
                if !core_ready {
                    return Err(AppError::new(ErrorCode::CoreNotReady));
                }
                let src = current_dir.clone();
                let dst = default_dir.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    migration::probe_writable(&dst)?;
                    let needed = compute_migrated_bytes(&src).saturating_add(SPACE_HEADROOM_BYTES);
                    if let Ok(available) = mailx_core::available_disk_space(&dst)
                        && available < needed
                    {
                        return Err(field_error(
                            ErrorCode::StorageUnavailable,
                            "storageInsufficientSpace",
                        ));
                    }
                    Ok::<_, AppError>(())
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))??;
                ArmedTransition::MigrateToTarget {
                    source_dir: current_dir,
                    target_dir: default_dir,
                    clean_target_first: true,
                }
            }
        };

        storage.lock().armed_transition = Some(transition);
        if !crate::compose::try_request_quit(window.app_handle()) {
            storage.lock().armed_transition = None;
            return Err(AppError::new(ErrorCode::Conflict));
        }
        Ok(())
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn storage_cleanup_previous(
    window: WebviewWindow,
    storage: State<'_, StorageLocationState>,
    desktop: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<StorageLocationSnapshot>, ()> {
    let args = authorize(&window, "storage_cleanup_previous")
        .and_then(|_| parse::<CleanupPreviousArgs>(request.body()));
    let result = async {
        let args = args?;
        let _guard = storage.apply_lock.lock().await;
        // Never allow deleting old data before the new active directory is Ready!
        let _ = desktop.core()?;

        let storage_state = storage.inner().clone();
        tauri::async_runtime::spawn_blocking(move || {
            let (mode, current_dir, default_dir, bootstrap_path, pending_dir) = {
                let inner = storage_state.lock();
                (
                    inner.mode,
                    inner.current_dir.clone(),
                    inner.default_dir.clone(),
                    inner.bootstrap_path.clone(),
                    inner.pending_cleanup_dir.clone(),
                )
            };
            if let Some(pending_dir) = pending_dir {
                if !args.dismiss_only {
                    if paths_equal(&pending_dir, &current_dir) {
                        return Err(AppError::validation("pendingCleanup"));
                    }
                    cleanup_whitelisted_items(&pending_dir, &default_dir, true)?;
                }
                if let Some(ref bp) = bootstrap_path {
                    write_bootstrap(
                        bp,
                        &BootstrapFile {
                            version: BOOTSTRAP_VERSION,
                            custom_data_dir: (mode == StorageMode::Custom)
                                .then(|| current_dir.to_string_lossy().into_owned()),
                            pending_cleanup_dir: None,
                            pending_migration: None,
                        },
                    )?;
                }
                storage_state.lock().pending_cleanup_dir = None;
            }
            Ok(storage_state.snapshot(true))
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn storage_repair_database(
    window: WebviewWindow,
    storage: State<'_, StorageLocationState>,
    desktop: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<mailx_core::DatabaseRepairReport>, ()> {
    let args = authorize(&window, "storage_repair_database")
        .and_then(|_| parse::<EmptyArgs>(request.body()));
    let result = async {
        let _ = args?;
        let _guard = storage.apply_lock.lock().await;
        let Some(maint_guard) = desktop.try_lock_startup_maintenance() else {
            return Err(AppError::new(ErrorCode::Conflict));
        };
        if !matches!(
            desktop.startup_status(),
            crate::state::StartupStatus::Failed { ref error, .. }
                if error.code == ErrorCode::StorageCorrupt
        ) {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if storage.has_pending_migration() {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let (target_dir, corrupt_bootstrap, has_armed_transition) = {
            let inner = storage.lock();
            (
                inner.current_dir.clone(),
                inner.corrupt_bootstrap,
                inner.armed_transition.is_some(),
            )
        };
        if has_armed_transition {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if corrupt_bootstrap || !target_dir.is_dir() {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let sink = desktop.diagnostics_sink();
        let repaired = tauri::async_runtime::spawn_blocking(move || {
            mailx_core::repair_profile_database(&target_dir, sink.as_ref())
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))
        .and_then(|r| r);
        if repaired.is_ok() {
            maint_guard.finish_and_retry_startup();
        } else {
            drop(maint_guard);
        }
        repaired
    }
    .await;
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn storage_reveal_directory(
    window: WebviewWindow,
    storage: State<'_, StorageLocationState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<()>, ()> {
    let args = authorize(&window, "storage_reveal_directory")
        .and_then(|_| parse::<RevealDirectoryArgs>(request.body()));
    let result = match args {
        Err(error) => Err(error),
        Ok(args) => {
            let path = {
                let inner = storage.lock();
                match args.target {
                    RevealStorageTarget::Current => Some(inner.current_dir.clone()),
                    RevealStorageTarget::PendingCleanup => inner.pending_cleanup_dir.clone(),
                }
            };
            match path.filter(|p| p.is_dir()) {
                Some(dir) => window
                    .opener()
                    .open_path(dir.to_string_lossy().into_owned(), None::<&str>)
                    .map_err(|_| AppError::new(ErrorCode::StorageUnavailable)),
                None => Err(AppError::new(ErrorCode::StorageUnavailable)),
            }
        }
    };
    Ok(respond(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use tauri::Manager;

    fn default_for(identifier_dir: &str) -> ResolvedStorage {
        resolve_storage(
            false,
            Ok(Path::new(identifier_dir)),
            None,
            Path::new("/tmp"),
            None,
        )
    }

    #[test]
    fn the_folder_is_named_after_the_product_whatever_the_identifier_is() {
        let old = default_for("/base/dev.mailx.desktop");
        let new = default_for("/base/com.mailxapp.desktop");
        assert_eq!(old.mode, StorageMode::Default);
        assert_eq!(old.data_dir.as_ref().unwrap(), Path::new("/base/MailX"));
        assert_eq!(
            new.data_dir.as_ref().unwrap(),
            old.data_dir.as_ref().unwrap()
        );
        assert_eq!(new.secret_service, "MailX");
        assert_eq!(new.webview_data_dir, None);
    }

    #[test]
    fn a_path_without_a_parent_directory_is_refused() {
        for path in ["", "/", "identifier"] {
            let resolved = default_for(path);
            let error = resolved.data_dir.unwrap_err();
            assert_eq!(error.code, ErrorCode::StorageUnavailable, "{path:?}");
        }
    }

    #[test]
    fn it_sits_next_to_the_directory_tauri_would_have_used() {
        let app = tauri::test::mock_app();
        let tauri_dir = app.path().app_data_dir().unwrap();
        let ours = resolve_storage(false, Ok(&tauri_dir), None, &std::env::temp_dir(), None);
        let dir = ours.data_dir.unwrap();
        assert_eq!(dir.parent(), tauri_dir.parent());
        assert_eq!(dir.file_name().unwrap(), DATA_DIR_NAME);
    }

    #[test]
    fn an_override_replaces_the_directory_and_separates_the_credentials() {
        let base = std::env::temp_dir().join("mailx-smoke");
        let chosen = resolve_storage(
            false,
            Ok(Path::new("/base/x")),
            None,
            &std::env::temp_dir(),
            Some(base.as_os_str()),
        );
        assert_eq!(chosen.mode, StorageMode::EnvOverride);
        assert_eq!(chosen.data_dir.unwrap(), base);
        assert_eq!(chosen.secret_service, "MailX.mailx-smoke");
        assert_ne!(chosen.secret_service, SECRET_SERVICE);
    }

    #[test]
    fn retry_rechecks_the_original_override_before_starting_profile_services() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("isolated");
        fs::write(&path, []).unwrap();
        let first = resolve_storage(
            false,
            Ok(root.path()),
            None,
            root.path(),
            Some(path.as_os_str()),
        );
        assert_eq!(
            first.data_dir.as_ref().unwrap_err().code,
            ErrorCode::StorageUnavailable
        );
        let storage = StorageLocationState::new(&first);
        let retry = || storage.resolve_for_retry(Ok(root.path().join("default")));
        assert!(retry().data_dir.is_err());
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("vault.enc"), []).unwrap();
        assert_eq!(
            retry().data_dir.unwrap_err().code,
            ErrorCode::StorageIncompatible
        );
        fs::remove_file(path.join("vault.enc")).unwrap();
        let recovered = retry();
        storage.apply_resolved(&recovered);
        assert_eq!(recovered.mode, StorageMode::EnvOverride);
        assert_eq!(recovered.secret_service, first.secret_service);
        assert_eq!(recovered.data_dir.unwrap(), path);
        assert!(storage.lock().data_dir_ready);
    }

    #[test]
    fn an_empty_override_is_ignored_but_a_relative_or_nameless_one_is_refused() {
        let ignored = resolve_storage(
            false,
            Ok(Path::new("/base/x")),
            None,
            Path::new("/tmp"),
            Some(OsStr::new("")),
        );
        assert_eq!(ignored.data_dir.unwrap(), Path::new("/base/MailX"));
        for bad in ["relative/dir", "smoke", "/"] {
            let error = resolve_storage(
                false,
                Ok(Path::new("/base/x")),
                None,
                Path::new("/tmp"),
                Some(OsStr::new(bad)),
            )
            .data_dir
            .unwrap_err();
            assert_eq!(error.code, ErrorCode::StorageUnavailable, "{bad:?}");
        }
    }

    #[test]
    fn default_fast_path_creates_zero_files_on_disk() {
        let root = tempfile::tempdir().unwrap();
        let tauri_dir = root.path().join("com.mailxapp.desktop");
        let resolved = resolve_storage(false, Ok(&tauri_dir), None, &std::env::temp_dir(), None);
        assert_eq!(resolved.mode, StorageMode::Default);
        let expected = root.path().join("MailX");
        assert_eq!(resolved.data_dir.unwrap(), expected);
        assert!(!expected.exists());
        assert!(!expected.join(BOOTSTRAP_FILE_NAME).exists());
    }

    #[test]
    fn custom_bootstrap_uses_shared_secret_service_and_fails_when_drive_missing() {
        let root = tempfile::tempdir().unwrap();
        let tauri_dir = root.path().join("com.mailxapp.desktop");
        let default_dir = root.path().join("MailX");
        let custom_dir = root.path().join("ExternalDrive").join("MailX");
        fs::create_dir_all(&custom_dir).unwrap();
        write_bootstrap(
            &default_dir.join(BOOTSTRAP_FILE_NAME),
            &BootstrapFile {
                version: BOOTSTRAP_VERSION,
                custom_data_dir: Some(custom_dir.to_string_lossy().into_owned()),
                pending_cleanup_dir: None,
                pending_migration: None,
            },
        )
        .unwrap();

        let ok = resolve_storage(false, Ok(&tauri_dir), None, &std::env::temp_dir(), None);
        assert_eq!(ok.mode, StorageMode::Custom);
        assert_eq!(ok.data_dir.unwrap(), custom_dir);
        assert_eq!(ok.secret_service, SECRET_SERVICE);
        assert_eq!(ok.webview_data_dir, None);

        // Simulate unplugged external drive: must NOT silently fall back to default!
        fs::remove_dir(&custom_dir).unwrap();
        let missing = resolve_storage(false, Ok(&tauri_dir), None, &std::env::temp_dir(), None);
        assert_eq!(missing.mode, StorageMode::Custom);
        let err = missing.data_dir.unwrap_err();
        assert_eq!(err.code, ErrorCode::StorageUnavailable);
        assert_eq!(err.field.as_deref(), Some("customStorageMissing"));
    }

    fn create_valid_mailx_db(dir: &Path) {
        struct NoopSecrets;
        impl mailx_core::secrets::SecretStore for NoopSecrets {
            fn get(
                &self,
                _key: &str,
            ) -> Result<
                Option<mailx_core::secrets::SecretValue>,
                mailx_core::secrets::SecretStoreError,
            > {
                Ok(None)
            }
            fn set(
                &self,
                _key: &str,
                _value: &mailx_core::secrets::SecretValue,
            ) -> Result<(), mailx_core::secrets::SecretStoreError> {
                Ok(())
            }
            fn delete(&self, _key: &str) -> Result<(), mailx_core::secrets::SecretStoreError> {
                Ok(())
            }
        }
        let tauri::async_runtime::RuntimeHandle::Tokio(runtime) = tauri::async_runtime::handle();
        let core = mailx_core::MailxCore::open_with_progress(
            dir,
            Arc::new(NoopSecrets),
            runtime,
            Arc::new(|_: &mailx_core::CoreEvent| {}),
            None,
        )
        .unwrap();
        drop(core);
    }

    #[test]
    fn corrupt_or_nested_bootstrap_fails_safely_without_falling_back() {
        let root = tempfile::tempdir().unwrap();
        let tauri_dir = root.path().join("com.mailxapp.desktop");
        let default_dir = root.path().join("MailX");
        fs::create_dir_all(&default_dir).unwrap();
        fs::write(default_dir.join(BOOTSTRAP_FILE_NAME), b"{ not json").unwrap();

        let corrupt = resolve_storage(false, Ok(&tauri_dir), None, &std::env::temp_dir(), None);
        assert!(corrupt.corrupt_bootstrap);
        assert_eq!(corrupt.display_dir, default_dir);
        assert_eq!(
            corrupt.data_dir.unwrap_err().field.as_deref(),
            Some("customStorageCorrupt")
        );

        // Nested customDataDir inside default_dir is also rejected.
        let nested = default_dir.join("nested");
        fs::create_dir_all(&nested).unwrap();
        write_bootstrap(
            &default_dir.join(BOOTSTRAP_FILE_NAME),
            &BootstrapFile {
                version: BOOTSTRAP_VERSION,
                custom_data_dir: Some(nested.to_string_lossy().into_owned()),
                pending_cleanup_dir: None,
                pending_migration: None,
            },
        )
        .unwrap();
        let nested_res = resolve_storage(false, Ok(&tauri_dir), None, &std::env::temp_dir(), None);
        assert_eq!(
            nested_res.data_dir.unwrap_err().field.as_deref(),
            Some("customStorageCorrupt")
        );
    }

    #[test]
    fn migration_reports_when_its_bootstrap_directory_is_now_bound() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("other").join("MailX");
        let target = root.path().join("MailX");
        fs::create_dir_all(&source).unwrap();
        let pointer = target.join(BOOTSTRAP_FILE_NAME);
        write_bootstrap(
            &pointer,
            &BootstrapFile {
                version: BOOTSTRAP_VERSION,
                custom_data_dir: Some(source.to_string_lossy().into_owned()),
                pending_cleanup_dir: None,
                pending_migration: Some(PendingMigration {
                    source_dir: source.to_string_lossy().into_owned(),
                    target_dir: target.to_string_lossy().into_owned(),
                    clean_target_first: false,
                }),
            },
        )
        .unwrap();
        let previous = fs::read(&pointer).unwrap();
        fs::write(target.join("vault.enc"), b"vault").unwrap();
        let app = root.path().join("com.mailxapp.desktop");
        let resolved = resolve_storage(false, Ok(&app), None, &root.path().join("Temp"), None);
        let state = StorageLocationState::new(&resolved);
        assert_eq!(
            state
                .execute_pending_migration_if_any(None)
                .unwrap_err()
                .code,
            ErrorCode::StorageIncompatible
        );
        assert!(state.has_pending_migration());
        assert_eq!(fs::read(&pointer).unwrap(), previous);
    }

    #[test]
    fn migration_rejects_a_replaced_target_and_returns_to_the_source() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("MailX");
        let target = root.path().join("other").join("MailX");
        fs::create_dir(&source).unwrap();
        fs::create_dir_all(&target).unwrap();
        create_valid_mailx_db(&source);
        let file = BootstrapFile {
            version: BOOTSTRAP_VERSION,
            custom_data_dir: None,
            pending_cleanup_dir: None,
            pending_migration: Some(PendingMigration {
                source_dir: source.to_string_lossy().into_owned(),
                target_dir: target.to_string_lossy().into_owned(),
                clean_target_first: true,
            }),
        };
        let pointer = source.join(BOOTSTRAP_FILE_NAME);
        write_bootstrap(&pointer, &file).unwrap();
        let app = root.path().join("com.mailxapp.desktop");
        let temp = root.path().join("temp");
        let resolved = resolve_storage(false, Ok(&app), None, &temp, None);
        let state = StorageLocationState::new(&resolved);
        fs::write(target.join("vault.enc"), b"vault").unwrap();
        assert_eq!(
            state
                .execute_pending_migration_if_any(None)
                .unwrap()
                .as_ref(),
            Some(&source)
        );
        assert!(!state.has_pending_migration());
        assert!(!pointer.exists());
        assert!(write_bootstrap(&target.join(BOOTSTRAP_FILE_NAME), &file).is_err());
        assert!(
            inspect_target_directory(
                target.parent().unwrap(),
                &source,
                &source,
                None,
                &temp,
                false
            )
            .is_err()
        );
        assert_eq!(fs::read_dir(target).unwrap().count(), 1);
    }

    #[test]
    fn bound_directories_are_rejected_before_diagnostics_and_portable_setup() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let mail = base.join("MailX");
        fs::create_dir(&mail).unwrap();
        fs::write(mail.join("vault.enc"), b"registered separately").unwrap();
        let app = base.join("com.mailxapp.desktop");
        let temp = base.join("Temp");
        for selected in [None, Some(mail.as_os_str())] {
            let result = resolve_storage(false, Ok(&app), None, &temp, selected);
            assert_eq!(
                result.data_dir.unwrap_err().code,
                ErrorCode::StorageIncompatible
            );
        }
        assert!(
            inspect_target_directory(&mail, &base.join("other"), &mail, None, &temp, false)
                .is_err()
        );
        let portable = base.join(PORTABLE_DATA_DIR_NAME);
        fs::rename(&mail, &portable).unwrap();
        let exe = base.join("MailX.exe");
        let result = resolve_storage(true, Ok(&app), Some(&exe), &temp, None);
        let error = result.data_dir.unwrap_err();
        assert_eq!(error.code, ErrorCode::StorageIncompatible);
        assert!(error.field.is_none());
        assert!(result.webview_data_dir.is_none());
        assert_eq!(fs::read_dir(&portable).unwrap().count(), 1);
    }

    #[test]
    fn stale_default_files_allow_pointer_updates_and_cleanup_retries() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("MailX");
        fs::create_dir(&dir).unwrap();
        let pointer = dir.join(BOOTSTRAP_FILE_NAME);
        let file = BootstrapFile {
            version: BOOTSTRAP_VERSION,
            custom_data_dir: Some(root.path().join("current").to_string_lossy().into_owned()),
            pending_cleanup_dir: None,
            pending_migration: None,
        };
        for name in [
            "mailx.sqlite3",
            "mailx.sqlite3-wal",
            "mailx.sqlite3-journal",
        ] {
            let stale = dir.join(name);
            fs::write(&stale, b"partial").unwrap();
            write_bootstrap(&pointer, &file).unwrap();
            assert_eq!(fs::read(&stale).unwrap(), b"partial");
            cleanup_whitelisted_items(&dir, &dir, true).unwrap();
            assert!(!stale.exists());
            assert!(pointer.is_file());
        }
    }

    #[test]
    fn interrupted_snapshot_allows_retry_only_on_an_ordinary_target() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let target = root.path().join("MailX");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        create_valid_mailx_db(&source);
        let temp = root.path().join("temp");
        let inspect = || inspect_target_directory(&target, &source, &source, None, &temp, true);
        let db = target.join("mailx.sqlite3");
        fs::write(&db, b"partial").unwrap();
        assert!(inspect().is_err());
        fs::write(target.join(INCOMPLETE_MARKER), b"migrating\n").unwrap();
        let plan = PendingMigration {
            source_dir: source.to_string_lossy().into_owned(),
            target_dir: target.to_string_lossy().into_owned(),
            clean_target_first: false,
        };
        let retry = || run_startup_migration(&plan, &source, &AtomicBool::new(false), |_| {});
        let vault = target.join("vault.enc");
        fs::write(&vault, []).unwrap();
        assert!(inspect().is_err());
        assert!(matches!(retry(), StartupMigrationOutcome::Failed(_)));
        assert_eq!(fs::read(&db).unwrap(), b"partial");
        fs::remove_file(vault).unwrap();
        fs::write(target.join("mailx.sqlite3-journal"), []).unwrap();
        fs::write(target.join("mailx.sqlite3-wal"), []).unwrap();
        assert_eq!(
            inspect().unwrap().action,
            StorageTargetAction::MigrateToEmpty
        );
        assert!(matches!(retry(), StartupMigrationOutcome::Completed));
        mailx_core::verify_database_integrity(&db).unwrap();
    }

    #[test]
    fn portable_mode_isolates_paths_and_blocks_temp_directory_execution() {
        let root = tempfile::tempdir().unwrap();
        let fake_temp = root.path().join("Temp");
        let archive_preview = fake_temp.join("Temp1_MailX.zip");
        fs::create_dir_all(&archive_preview).unwrap();
        let temp_exe = archive_preview.join("MailX.exe");

        let blocked = resolve_storage(
            true,
            Ok(&root.path().join("com.mailxapp.desktop")),
            Some(&temp_exe),
            &fake_temp,
            None,
        );
        assert_eq!(blocked.mode, StorageMode::Portable);
        assert_eq!(
            blocked.data_dir.unwrap_err().field.as_deref(),
            Some("portableTempDir")
        );
        assert!(!archive_preview.join("data").exists());

        // Normal extracted folder outside temp works and keeps webview inside data/.
        let extracted = root.path().join("Apps").join("MailXPortable");
        fs::create_dir_all(&extracted).unwrap();
        let ok = resolve_storage(
            true,
            Ok(&root.path().join("com.mailxapp.desktop")),
            Some(&extracted.join("MailX.exe")),
            &fake_temp,
            None,
        );
        assert_eq!(ok.mode, StorageMode::Portable);
        assert_eq!(ok.secret_service, PORTABLE_SECRET_SERVICE);
        assert_eq!(ok.data_dir.unwrap(), extracted.join("data"));
        assert_eq!(
            ok.webview_data_dir.unwrap(),
            extracted.join("data").join("webview")
        );
    }

    #[test]
    fn target_inspection_normalizes_subfolders_detects_existing_db_and_rejects_hazards() {
        let root = tempfile::tempdir().unwrap();
        let current = root.path().join("Current").join("MailX");
        let default = root.path().join("Default").join("MailX");
        let exe_dir = root.path().join("ProgramFiles").join("MailX");
        let temp_dir = root.path().join("Temp");
        fs::create_dir_all(&current).unwrap();
        fs::create_dir_all(&default).unwrap();
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(&temp_dir).unwrap();

        // Picking a generic folder `D:\Data` auto-normalizes to `D:\Data\MailX`.
        let generic = root.path().join("Data");
        fs::create_dir_all(&generic).unwrap();
        fs::write(generic.join("unrelated.txt"), b"keep").unwrap();
        let res = inspect_target_directory(
            &generic,
            &current,
            &default,
            Some(&exe_dir),
            &temp_dir,
            false,
        )
        .unwrap();
        assert_eq!(res.resolved_dir, generic.join("MailX"));
        assert_eq!(res.action, StorageTargetAction::MigrateToEmpty);
        assert!(
            !generic.join("MailX").exists(),
            "probe must not create empty target dir"
        );

        // Picking a folder with a corrupt/non-SQLite mailx.sqlite3 is rejected.
        let corrupt = root.path().join("CorruptDb");
        fs::create_dir_all(&corrupt).unwrap();
        fs::write(corrupt.join("mailx.sqlite3"), b"sqlite").unwrap();
        assert_eq!(
            inspect_target_directory(
                &corrupt,
                &current,
                &default,
                Some(&exe_dir),
                &temp_dir,
                false,
            )
            .unwrap_err()
            .field
            .as_deref(),
            Some("storageInvalidDatabase")
        );

        // Picking a folder with a valid existing MailX database switches without overwriting.
        let existing = root.path().join("Recovered");
        fs::create_dir_all(&existing).unwrap();
        create_valid_mailx_db(&existing);
        let sw = inspect_target_directory(
            &existing,
            &current,
            &default,
            Some(&exe_dir),
            &temp_dir,
            false,
        )
        .unwrap();
        assert_eq!(sw.resolved_dir, existing);
        assert_eq!(sw.action, StorageTargetAction::SwitchToExisting);
        assert!(sw.existing_database);

        // Hazards are rejected with specific field codes.
        assert_eq!(
            inspect_target_directory(
                &current,
                &current,
                &default,
                Some(&exe_dir),
                &temp_dir,
                false
            )
            .unwrap_err()
            .field
            .as_deref(),
            Some("storageSameDirectory")
        );
        assert_eq!(
            inspect_target_directory(
                &current.join("sub"),
                &current,
                &default,
                Some(&exe_dir),
                &temp_dir,
                false
            )
            .unwrap_err()
            .field
            .as_deref(),
            Some("storageNestedDirectory")
        );
        assert_eq!(
            inspect_target_directory(
                &exe_dir,
                &current,
                &default,
                Some(&exe_dir),
                &temp_dir,
                false
            )
            .unwrap_err()
            .field
            .as_deref(),
            Some("storageInsideAppDirectory")
        );
        assert_eq!(
            inspect_target_directory(
                &temp_dir,
                &current,
                &default,
                Some(&exe_dir),
                &temp_dir,
                false
            )
            .unwrap_err()
            .field
            .as_deref(),
            Some("storageInsideTempDirectory")
        );
    }

    #[test]
    fn startup_migration_copies_verifies_and_whitelist_cleanup_preserves_bootstrap_and_user_files()
    {
        let root = tempfile::tempdir().unwrap();
        let default_dir = root.path().join("AppData").join("MailX");
        let target_dir = root.path().join("DriveD").join("MailX");
        fs::create_dir_all(default_dir.join("blobs")).unwrap();
        fs::create_dir_all(default_dir.join("sync-backups")).unwrap();

        // Create a real SQLite DB in default_dir.
        {
            let db = rusqlite::Connection::open(default_dir.join("mailx.sqlite3")).unwrap();
            db.execute("CREATE TABLE t (x TEXT)", []).unwrap();
            db.execute("INSERT INTO t (x) VALUES ('persisted')", [])
                .unwrap();
        }
        fs::write(default_dir.join("settings.json"), b"{\"a\":1}").unwrap();
        fs::write(default_dir.join("settings.json.bak"), b"{\"a\":0}").unwrap();
        fs::write(default_dir.join("blobs").join("b1.eml"), b"raw-email").unwrap();
        fs::write(default_dir.join("sync-backups").join("pre.json"), b"backup").unwrap();
        // Unrelated user file in default_dir must NEVER be deleted by cleanup.
        fs::write(default_dir.join("my-notes.txt"), b"keep-me").unwrap();

        let plan = PendingMigration {
            source_dir: default_dir.to_string_lossy().into_owned(),
            target_dir: target_dir.to_string_lossy().into_owned(),
            clean_target_first: false,
        };
        let cancel = AtomicBool::new(false);
        let outcome = run_startup_migration(&plan, &default_dir, &cancel, |_| {});
        assert!(matches!(outcome, StartupMigrationOutcome::Completed));
        assert!(!target_dir.join(INCOMPLETE_MARKER).exists());
        assert_eq!(
            fs::read(target_dir.join("blobs").join("b1.eml")).unwrap(),
            b"raw-email"
        );
        assert_eq!(
            fs::read(target_dir.join("sync-backups").join("pre.json")).unwrap(),
            b"backup"
        );
        assert_eq!(
            fs::read(target_dir.join("settings.json.bak")).unwrap(),
            b"{\"a\":0}"
        );
        mailx_core::verify_database_integrity(&target_dir.join("mailx.sqlite3")).unwrap();

        // Commit pointer and verify whitelist cleanup removes MailX files while
        // preserving `storage-location.json` and `my-notes.txt`.
        write_bootstrap(
            &default_dir.join(BOOTSTRAP_FILE_NAME),
            &BootstrapFile {
                version: BOOTSTRAP_VERSION,
                custom_data_dir: Some(target_dir.to_string_lossy().into_owned()),
                pending_cleanup_dir: Some(default_dir.to_string_lossy().into_owned()),
                pending_migration: None,
            },
        )
        .unwrap();
        cleanup_whitelisted_items(&default_dir, &default_dir, true).unwrap();
        assert!(!default_dir.join("mailx.sqlite3").exists());
        assert!(!default_dir.join("blobs").exists());
        assert!(!default_dir.join("sync-backups").exists());
        assert!(!default_dir.join("settings.json.bak").exists());
        assert!(default_dir.join(BOOTSTRAP_FILE_NAME).is_file());
        assert_eq!(
            fs::read(default_dir.join("my-notes.txt")).unwrap(),
            b"keep-me"
        );
    }

    #[test]
    fn cancelled_startup_migration_rolls_back_target_and_keeps_source_intact() {
        let root = tempfile::tempdir().unwrap();
        let source_dir = root.path().join("Source").join("MailX");
        let target_dir = root.path().join("Target").join("MailX");
        fs::create_dir_all(&source_dir).unwrap();
        {
            let db = rusqlite::Connection::open(source_dir.join("mailx.sqlite3")).unwrap();
            db.execute("CREATE TABLE t (x INT)", []).unwrap();
        }
        let plan = PendingMigration {
            source_dir: source_dir.to_string_lossy().into_owned(),
            target_dir: target_dir.to_string_lossy().into_owned(),
            clean_target_first: false,
        };
        let cancel = AtomicBool::new(true);
        let outcome = run_startup_migration(&plan, &source_dir, &cancel, |_| {});
        assert!(matches!(outcome, StartupMigrationOutcome::Cancelled));
        assert!(!target_dir.exists());
        assert!(source_dir.join("mailx.sqlite3").is_file());
    }

    #[test]
    fn cloud_sync_path_detector_flags_known_sync_folders_without_false_positives() {
        assert!(migration::is_likely_cloud_sync_path(Path::new(
            r"C:\Users\Alice\OneDrive\MailX"
        )));
        assert!(migration::is_likely_cloud_sync_path(Path::new(
            r"C:\Users\Alice\OneDrive - Contoso\MailX"
        )));
        assert!(migration::is_likely_cloud_sync_path(Path::new(
            r"D:\Dropbox\Apps\MailX"
        )));
        assert!(migration::is_likely_cloud_sync_path(Path::new(
            r"D:\坚果云\MailX"
        )));
        assert!(migration::is_likely_cloud_sync_path(Path::new(
            r"E:\百度网盘\MailX"
        )));
        assert!(migration::is_likely_cloud_sync_path(Path::new(
            r"E:\Box Sync\MailX"
        )));
        assert!(migration::is_likely_cloud_sync_path(Path::new(
            r"/Users/alice/Library/CloudStorage/GoogleDrive-alice@example.com/MailX"
        )));
        assert!(migration::is_likely_cloud_sync_path(Path::new(
            r"E:\阿里云盘\MailX"
        )));
        assert!(migration::is_likely_cloud_sync_path(Path::new(
            "/Users/alice/OneDrive/MailX"
        )));
        assert!(migration::is_likely_cloud_sync_path(Path::new(
            "/Users/alice/Dropbox/Apps/MailX"
        )));
        // Generic local folder names like "MailX Box" must not be false-positived as Box Inc.
        assert!(!migration::is_likely_cloud_sync_path(Path::new(
            r"J:\MailX Box\MailX"
        )));
        assert!(!migration::is_likely_cloud_sync_path(Path::new(
            "/Volumes/Data/MailX Box/MailX"
        )));
        assert!(!migration::is_likely_cloud_sync_path(Path::new(
            r"D:\Data\MailX"
        )));
    }

    #[test]
    fn rejected_corrupt_pick_carries_rejected_path_in_error_message() {
        let root = tempfile::tempdir().unwrap();
        let current = root.path().join("Current").join("MailX");
        let corrupt = root.path().join("CorruptPick").join("MailX");
        fs::create_dir_all(&current).unwrap();
        fs::create_dir_all(&corrupt).unwrap();
        fs::write(corrupt.join("mailx.sqlite3"), b"not sqlite").unwrap();
        let err = inspect_target_directory(
            &corrupt,
            &current,
            &current,
            None,
            &root.path().join("Temp"),
            false,
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Validation);
        assert_eq!(err.field.as_deref(), Some("storageInvalidDatabase"));
        assert_eq!(
            PathBuf::from(&err.message),
            dunce::simplified(&corrupt).to_path_buf()
        );
    }

    #[test]
    fn read_only_portable_precheck_never_creates_data_dir_or_probe_files() {
        let root = tempfile::tempdir().unwrap();
        let exe_dir = root.path().join("PortableApp");
        fs::create_dir_all(&exe_dir).unwrap();
        let exe = exe_dir.join("mailx");
        let data_dir = exe_dir.join(PORTABLE_DATA_DIR_NAME);
        let temp_dir = root.path().join("Temp");

        let missing = resolve_location(true, None, Some(&exe), &temp_dir, None, true);
        assert!(missing.data_dir.is_err());
        assert!(!data_dir.exists());

        fs::create_dir_all(&data_dir).unwrap();
        let existing = resolve_location(true, None, Some(&exe), &temp_dir, None, true);
        assert_eq!(
            existing.data_dir.unwrap(),
            dunce::simplified(&data_dir).to_path_buf()
        );
        assert_eq!(fs::read_dir(&data_dir).unwrap().count(), 0);
    }
}
