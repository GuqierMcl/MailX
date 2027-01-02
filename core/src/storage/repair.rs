//! Pure-Rust local SQLite self-heal for ordinary desktop profiles.
//!
//! Never modifies the user's original `mailx.sqlite3` in place before a verified
//! replacement is ready, always archives the original database and sidecars
//! under `<data_dir>/backups/corrupt-<timestamp>-<id>/`, and refuses to silently
//! replace an unreadable/non-SQLite header with an empty database.

pub(super) mod moves;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::Utc;
use rusqlite::config::DbConfig;
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params, params_from_iter};
use serde::Serialize;
use ts_rs::TS;
use uuid::Uuid;

use super::{
    AppError, ErrorCode, available_disk_space, lock_profile, migrations, profile,
    validate_candidate_database,
};
use crate::diagnostics::{
    DatabaseRepairMode, DatabaseRepairOutcome, DiagnosticEvent, DiagnosticSink,
};

/// Minimum free space required before attempting a database repair.
const MIN_REPAIR_HEADROOM_BYTES: u64 = 64 * 1024 * 1024;
/// Databases larger than this skip Tier 1 staging copy and go straight to Tier 2
/// clean-room table salvage (bypassing bloated corrupt `search_fts_data` trees).
const TIER1_MAX_DB_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum recursion depth for rowid range bisection around corrupt leaf pages.
const MAX_BISECT_DEPTH: u32 = 32;
/// Maximum passes for foreign-key orphan cleanup after resilient row salvage.
const MAX_FK_CLEANUP_PASSES: usize = 8;

/// Summary returned to the host after a successful database repair.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseRepairReport {
    /// Directory where the original database files were archived (empty when
    /// the database was already healthy and no swap occurred).
    pub backup_dir: String,
    /// Number of user/state rows copied during clean-room salvage (0 for Tier 1
    /// in-place reindex or already-healthy checks).
    #[ts(type = "number")]
    pub salvaged_rows: u64,
    /// Number of business tables that encountered mid-table corruption and fell
    /// back to partial row salvage.
    pub skipped_corrupt_tables: u32,
}

fn unrecoverable_error() -> AppError {
    AppError {
        field: Some("storageRepairUnrecoverable".to_owned()),
        ..AppError::new(ErrorCode::StorageCorrupt)
    }
}

fn insufficient_space_error() -> AppError {
    AppError {
        field: Some("storageInsufficientSpace".to_owned()),
        ..AppError::new(ErrorCode::StorageUnavailable)
    }
}

fn emit(sink: Option<&DiagnosticSink>, event: DiagnosticEvent) {
    if let Some(sink) = sink {
        sink(event);
    }
}

struct StagingGuard {
    dir: PathBuf,
}

impl StagingGuard {
    fn create(parent: &Path) -> Result<Self, AppError> {
        let dir = parent.join(format!(".mailx-repair-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        Ok(Self { dir })
    }

    fn reset(&self) -> Result<(), AppError> {
        if self.dir.exists() {
            fs::remove_dir_all(&self.dir)
                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        }
        fs::create_dir_all(&self.dir).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        Ok(())
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Attempts to repair a damaged `mailx.sqlite3` inside `directory` while
/// archiving all original database files under `<directory>/backups/`.
pub fn repair_profile_database(
    directory: &Path,
    diagnostics: Option<&DiagnosticSink>,
) -> Result<DatabaseRepairReport, AppError> {
    let started = Instant::now();
    emit(diagnostics, DiagnosticEvent::DatabaseRepairStarted);

    let result = repair_profile_database_inner(directory, diagnostics, started);
    if let Err(ref err) = result {
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let outcome = if err.code == ErrorCode::AlreadyOpen {
            DatabaseRepairOutcome::Busy
        } else if err.field.as_deref() == Some("storageInsufficientSpace") {
            DatabaseRepairOutcome::InsufficientSpace
        } else if err.field.as_deref() == Some("storageRepairUnrecoverable") {
            DatabaseRepairOutcome::Unrecoverable
        } else {
            DatabaseRepairOutcome::Failed
        };
        emit(
            diagnostics,
            DiagnosticEvent::DatabaseRepairFinished {
                outcome,
                mode: None,
                elapsed_ms,
                skipped_corrupt_tables: 0,
            },
        );
    }
    result
}

fn repair_profile_database_inner(
    directory: &Path,
    diagnostics: Option<&DiagnosticSink>,
    started: Instant,
) -> Result<DatabaseRepairReport, AppError> {
    // Reject host-bound server profiles while tolerating corrupt ordinary DBs.
    profile::validate_profile_maintenance(directory)?;
    let _lock = lock_profile(directory)?;

    let db_path = directory.join("mailx.sqlite3");
    let meta = match fs::symlink_metadata(&db_path) {
        Ok(meta) => meta,
        Err(_) => return Err(unrecoverable_error()),
    };
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() == 0 {
        return Err(unrecoverable_error());
    }

    let wal_bytes = fs::metadata(directory.join("mailx.sqlite3-wal"))
        .map(|m| m.len())
        .unwrap_or(0);
    let db_plus_wal_bytes = meta.len().saturating_add(wal_bytes);

    let available_bytes = available_disk_space(directory).ok();
    if let Some(avail) = available_bytes
        && avail < MIN_REPAIR_HEADROOM_BYTES
    {
        return Err(insufficient_space_error());
    }

    let latest_version = migrations::MIGRATIONS
        .last()
        .map(|m| m.version)
        .unwrap_or(0);

    // Probe schema readability before touching anything. Never overwrite an
    // unreadable/non-SQLite header or unrelated database with an empty one.
    let source_version = {
        let probe =
            open_source_readonly(&db_path, SourceRead::Probe).map_err(|_| unrecoverable_error())?;
        let has_binding: bool = probe
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'host_binding' COLLATE NOCASE)",
                [],
                |row| row.get(0),
            )
            .map_err(|_| unrecoverable_error())?;
        if has_binding {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        }
        let user_version: u32 = probe
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|_| unrecoverable_error())?;
        if user_version > latest_version {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        }
        let has_known_table: bool = if user_version == 0 {
            probe
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'schema_migrations')",
                    [],
                    |row| row.get(0),
                )
                .map_err(|_| unrecoverable_error())?
        } else {
            probe
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name IN ('accounts', 'folders', 'messages', 'schema_migrations'))",
                    [],
                    |row| row.get(0),
                )
                .map_err(|_| unrecoverable_error())?
        };
        if !has_known_table {
            return Err(unrecoverable_error());
        }
        user_version
    };

    // Fast path: if the database already passes full integrity + schema checks,
    // do not touch or swap it.
    if is_database_completely_healthy(&db_path) {
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        emit(
            diagnostics,
            DiagnosticEvent::DatabaseRepairFinished {
                outcome: DatabaseRepairOutcome::AlreadyHealthy,
                mode: None,
                elapsed_ms,
                skipped_corrupt_tables: 0,
            },
        );
        return Ok(DatabaseRepairReport {
            backup_dir: String::new(),
            salvaged_rows: 0,
            skipped_corrupt_tables: 0,
        });
    }

    let staging = StagingGuard::create(directory)?;
    let staged_db = staging.dir.join("mailx.sqlite3");

    // Tier 1: Fast lossless reindex / FTS rebuild on a staging copy when the
    // database is modest in size and disk headroom covers a full copy.
    let allow_tier1 = db_plus_wal_bytes <= TIER1_MAX_DB_BYTES
        && available_bytes.is_none_or(|avail| {
            avail >= db_plus_wal_bytes.saturating_add(MIN_REPAIR_HEADROOM_BYTES)
        });

    if allow_tier1 && try_tier1_reindex(directory, &staged_db, latest_version).is_ok() {
        let backup_dir = backup_and_swap(directory, &staged_db)?;
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        emit(
            diagnostics,
            DiagnosticEvent::DatabaseRepairFinished {
                outcome: DatabaseRepairOutcome::Repaired,
                mode: Some(DatabaseRepairMode::Reindex),
                elapsed_ms,
                skipped_corrupt_tables: 0,
            },
        );
        return Ok(DatabaseRepairReport {
            backup_dir: backup_dir.to_string_lossy().into_owned(),
            salvaged_rows: 0,
            skipped_corrupt_tables: 0,
        });
    }

    // Tier 2: Clean-room latest schema rebuild & resilient table salvage.
    // Bypasses corrupt `search_fts*` and `search_docs` trees completely and
    // bisects around corrupt leaf pages in business tables when needed.
    staging.reset()?;
    let (salvaged_rows, skipped_corrupt_tables) =
        run_tier2_clean_rebuild(&db_path, &staged_db, source_version)?;
    let backup_dir = backup_and_swap(directory, &staged_db)?;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    emit(
        diagnostics,
        DiagnosticEvent::DatabaseRepairFinished {
            outcome: DatabaseRepairOutcome::Repaired,
            mode: Some(DatabaseRepairMode::CleanRebuild),
            elapsed_ms,
            skipped_corrupt_tables,
        },
    );
    Ok(DatabaseRepairReport {
        backup_dir: backup_dir.to_string_lossy().into_owned(),
        salvaged_rows,
        skipped_corrupt_tables,
    })
}

enum SourceRead {
    Probe,
    Rebuild,
}

fn open_source_readonly(db_path: &Path, mode: SourceRead) -> rusqlite::Result<Connection> {
    // 1. Prefer READ_WRITE + query_only = ON (with NO_CKPT_ON_CLOSE) when no
    //    hot rollback journal exists so SQLite can map/create `-shm` and read
    //    committed frames from an uncheckpointed `-wal` without rolling back
    //    a hot `-journal` in place before backup.
    let has_hot_journal = db_path.with_extension("sqlite3-journal").exists();
    if !has_hot_journal {
        let rw_flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if let Ok(conn) = Connection::open_with_flags(db_path, rw_flags) {
            let _ = conn.set_db_config(
                rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
                true,
            );
            let _ = conn.busy_timeout(Duration::from_secs(2));
            if conn.pragma_update(None, "query_only", true).is_ok()
                && conn
                    .query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .is_ok()
            {
                return Ok(conn);
            }
        }
    }
    // 2. Fall back to READ_ONLY when the directory or file is not writable.
    let ro_flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if let Ok(conn) = Connection::open_with_flags(db_path, ro_flags) {
        let _ = conn.busy_timeout(Duration::from_secs(2));
        if conn
            .query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
                row.get::<_, i64>(0)
            })
            .is_ok()
        {
            return Ok(conn);
        }
    }
    open_immutable(db_path, mode)
}

fn open_immutable(db_path: &Path, mode: SourceRead) -> rusqlite::Result<Connection> {
    // Only probing may ignore journals: Tier 1 can still replay them on a
    // copy. Never salvage a stale snapshot of an already executed command.
    if matches!(mode, SourceRead::Rebuild) {
        for ext in ["sqlite3-wal", "sqlite3-journal"] {
            match fs::metadata(db_path.with_extension(ext)) {
                Ok(meta) if meta.len() == 0 => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(rusqlite::Error::InvalidQuery),
            }
        }
    }
    let abs = std::path::absolute(db_path).unwrap_or_else(|_| db_path.to_path_buf());
    let conn = Connection::open_with_flags(
        profile::immutable_uri(&abs),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let _ = conn.busy_timeout(Duration::from_secs(2));
    Ok(conn)
}

fn is_database_completely_healthy(db_path: &Path) -> bool {
    if validate_candidate_database(db_path).is_err() {
        return false;
    }
    let rw_flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let ro_flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let has_hot_journal = db_path.with_extension("sqlite3-journal").exists();
    let Ok(conn) = (if has_hot_journal {
        Connection::open_with_flags(db_path, ro_flags)
    } else {
        Connection::open_with_flags(db_path, rw_flags)
            .or_else(|_| Connection::open_with_flags(db_path, ro_flags))
    }) else {
        return false;
    };
    let _ = conn.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    );
    let _ = conn.busy_timeout(Duration::from_secs(2));
    if conn.pragma_update(None, "query_only", true).is_err() {
        return false;
    }
    let integrity_ok = conn
        .query_row("PRAGMA integrity_check(1)", [], |row| {
            row.get::<_, String>(0)
        })
        .is_ok_and(|res| res.eq_ignore_ascii_case("ok"));
    if !integrity_ok {
        return false;
    }
    let Ok(mut fk_stmt) = conn.prepare("PRAGMA foreign_key_check") else {
        return false;
    };
    fk_stmt
        .query_map([], |_| Ok(()))
        .is_ok_and(|mut rows| rows.next().is_none())
}

fn rebuild_search_fts_and_reindex(conn: &Connection) {
    let _ = conn.execute_batch(
        "DROP TABLE IF EXISTS search_fts;
         CREATE VIRTUAL TABLE search_fts USING fts5(
             subject, people, preview, body, attachments,
             tokenize = 'trigram case_sensitive 0 remove_diacritics 1'
         );
         DELETE FROM search_docs;
         INSERT OR REPLACE INTO search_index_state
             (id, version, backfill_done, messages_cursor, local_done)
         VALUES (1, 0, 0, '', 0);
         REINDEX;",
    );
}

fn try_tier1_reindex(
    source_dir: &Path,
    staged_db: &Path,
    latest_version: u32,
) -> Result<(), AppError> {
    fs::copy(source_dir.join("mailx.sqlite3"), staged_db)
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    for sidecar in ["sqlite3-wal", "sqlite3-journal"] {
        let src = source_dir.join(format!("mailx.{sidecar}"));
        if src.is_file() {
            fs::copy(&src, staged_db.with_extension(sidecar))
                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        }
    }
    {
        let mut conn = Connection::open(staged_db)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let current_version: u32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap_or(0);

        // Repair corrupt secondary indexes and `search_fts` BEFORE running
        // pending migrations so migration DML/triggers do not hit corrupt trees.
        let _ = conn.execute_batch("REINDEX;");
        let mut ok = conn
            .query_row("PRAGMA integrity_check(1)", [], |row| {
                row.get::<_, String>(0)
            })
            .is_ok_and(|res| res.eq_ignore_ascii_case("ok"));
        if !ok && current_version >= 19 {
            rebuild_search_fts_and_reindex(&conn);
            ok = conn
                .query_row("PRAGMA integrity_check(1)", [], |row| {
                    row.get::<_, String>(0)
                })
                .is_ok_and(|res| res.eq_ignore_ascii_case("ok"));
        }
        if !ok {
            return Err(AppError::new(ErrorCode::StorageCorrupt));
        }

        if current_version > 0 && current_version < latest_version {
            migrations::apply_with(&mut conn, migrations::MIGRATIONS, None, None)?;
            ok = conn
                .query_row("PRAGMA integrity_check(1)", [], |row| {
                    row.get::<_, String>(0)
                })
                .is_ok_and(|res| res.eq_ignore_ascii_case("ok"));
            if !ok {
                let _ = conn.execute_batch("REINDEX;");
                ok = conn
                    .query_row("PRAGMA integrity_check(1)", [], |row| {
                        row.get::<_, String>(0)
                    })
                    .is_ok_and(|res| res.eq_ignore_ascii_case("ok"));
            }
            if !ok {
                return Err(AppError::new(ErrorCode::StorageCorrupt));
            }
        }
        let fk_errors: usize = {
            let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
            stmt.query_map([], |_| Ok(()))?.count()
        };
        if fk_errors > 0 {
            return Err(AppError::new(ErrorCode::StorageCorrupt));
        }
        finalize_repaired_connection(&conn)?;
    }
    cleanup_verified_sidecars(staged_db)?;
    validate_candidate_database(staged_db)?;
    if !is_database_completely_healthy(staged_db) {
        return Err(AppError::new(ErrorCode::StorageCorrupt));
    }
    Ok(())
}

fn is_skipped_derived_table(name: &str) -> bool {
    name == "schema_migrations"
        || name == "search_fts"
        || name.starts_with("search_fts_")
        || name == "search_docs"
        || name == "search_index_state"
        || name == "body_inflight"
        || name == "storage_perf_state"
}

fn keeps_seeded_rows(name: &str) -> bool {
    matches!(
        name,
        "mail_categories" | "address_books" | "threading_state" | "category_backfill_state"
    )
}

fn quote_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

fn table_columns(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let sql = format!("PRAGMA table_info({})", quote_ident(table));
    let mut stmt = conn.prepare(&sql)?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(cols)
}

fn value_from_ref(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(v) => Value::Integer(v),
        ValueRef::Real(v) => Value::Real(v),
        ValueRef::Text(v) => Value::Text(String::from_utf8_lossy(v).into_owned()),
        ValueRef::Blob(v) => Value::Blob(v.to_vec()),
    }
}

fn run_tier2_clean_rebuild(
    source_db: &Path,
    staged_db: &Path,
    source_version: u32,
) -> Result<(u64, u32), AppError> {
    let mut salvaged_rows = 0u64;
    let mut skipped_corrupt_tables = 0u32;
    let mut message_thread_refs_corrupt = false;
    {
        let mut target = Connection::open(staged_db)?;
        target.busy_timeout(Duration::from_secs(5))?;
        target.pragma_update(None, "foreign_keys", true)?;

        // Pin the verified history and all salvaged rows to one snapshot. The
        // new target has a valid history even if the original did not.
        let mut source_db = open_source_readonly(source_db, SourceRead::Rebuild)
            .map_err(|_| unrecoverable_error())?;
        let source = source_db.transaction()?;
        if migrations::verify_existing_history(&source)? != source_version {
            return Err(unrecoverable_error());
        }
        let requirements = moves::CopyRequirements::for_source(&source, source_version)?;
        let base_migrations = &migrations::MIGRATIONS[..source_version as usize];
        migrations::apply_with(&mut target, base_migrations, None, None)?;

        let target_tables: Vec<String> = {
            let mut stmt = target.prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )?;
            stmt.query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        let source_tables: HashSet<String> = {
            let mut stmt = source.prepare(
                "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            )?;
            stmt.query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<HashSet<_>>>()?
        };

        // Import snapshots without firing business transitions. On error
        // this private connection closes with the discarded staging database.
        if source_version >= 94
            && target.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?
        {
            return Err(unrecoverable_error());
        }
        target.pragma_update(None, "foreign_keys", false)?;
        let tx = target.transaction()?;

        let mut intact_deletions = None;

        for tbl in &target_tables {
            if is_skipped_derived_table(tbl) {
                continue;
            }
            let required = requirements.requires_complete_copy(tbl);
            if !source_tables.contains(tbl) {
                if required {
                    return Err(unrecoverable_error());
                }
                continue;
            }
            let target_cols = table_columns(&tx, tbl)?;
            let Ok(source_cols) = table_columns(&source, tbl) else {
                if required {
                    return Err(unrecoverable_error());
                }
                skipped_corrupt_tables += 1;
                if tbl == "message_thread_refs" {
                    message_thread_refs_corrupt = true;
                }
                continue;
            };
            let complete_schema = source_cols == target_cols;
            if required && !complete_schema {
                return Err(unrecoverable_error());
            }
            let source_col_set: HashSet<&str> = source_cols.iter().map(String::as_str).collect();
            let common_cols: Vec<String> = target_cols
                .into_iter()
                .filter(|col| source_col_set.contains(col.as_str()))
                .collect();
            if common_cols.is_empty() {
                continue;
            }

            let keep_seeds = keeps_seeded_rows(tbl);
            if !keep_seeds {
                let delete_sql = format!("DELETE FROM {}", quote_ident(tbl));
                tx.execute(&delete_sql, [])?;
            }
            let insert_verb = if keep_seeds {
                "INSERT OR REPLACE"
            } else {
                "INSERT OR IGNORE"
            };

            let (copied, had_corruption) =
                copy_table_resilient(&source, &tx, tbl, &common_cols, insert_verb, required)?;
            if tbl == "message_deletions" && complete_schema && !had_corruption {
                intact_deletions = Some(copied);
            }
            salvaged_rows = salvaged_rows.saturating_add(copied);
            if had_corruption {
                skipped_corrupt_tables += 1;
                if tbl == "message_thread_refs" {
                    message_thread_refs_corrupt = true;
                }
            }
        }

        reconcile_foreign_keys(&tx, &requirements)?;
        tx.commit().map_err(map_target_sqlite_err)?;
        drop(source);

        if source_version >= 94
            && !target.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, true)?
        {
            return Err(unrecoverable_error());
        }
        if !target.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, true)? {
            return Err(unrecoverable_error());
        }
        if source_version >= 94 {
            // A lost selection can leave readable label holds behind. Release
            // them with their count trigger active, never as new selections.
            target.execute(
                "DELETE FROM message_deletions WHERE selected_id IS NOT NULL
                 AND selected_id NOT IN (SELECT message_id FROM message_deletions)",
                [],
            )?;
        }
        let remaining_fk_errors: usize = {
            let mut stmt = target.prepare("PRAGMA foreign_key_check")?;
            stmt.query_map([], |_| Ok(()))?.count()
        };
        if remaining_fk_errors > 0 {
            return Err(AppError::new(ErrorCode::StorageCorrupt));
        }

        // Upgrade salvaged older-schema data cleanly to the latest version.
        if base_migrations.len() < migrations::MIGRATIONS.len() {
            migrations::apply_with(&mut target, migrations::MIGRATIONS, None, None)?;
        }

        let tx = target.transaction()?;
        let deletions: i64 = tx.query_row("SELECT count(*) FROM message_deletions", [], |row| {
            row.get(0)
        })?;
        super::deletions::give_back_after_rebuild(&tx, intact_deletions != Some(deletions as u64))?;
        moves::validate(&tx)?;
        tx.commit().map_err(map_target_sqlite_err)?;

        // Reset derived background-rebuilt states so MailX cleanly rebuilds
        // full-text search, sweeps legacy fetching rows, and backfills thread refs.
        target.execute_batch(
            "DELETE FROM search_fts;
             DELETE FROM search_docs;
             INSERT OR REPLACE INTO search_index_state
                 (id, version, backfill_done, messages_cursor, local_done)
             VALUES (1, 0, 0, '', 0);
             UPDATE storage_perf_state SET legacy_fetching_swept = 0 WHERE id = 1;",
        )?;
        if message_thread_refs_corrupt {
            let _ = target.execute(
                "UPDATE threading_state
                 SET refs_version = 0, refs_backfill_done = 0, refs_cursor_id = ''
                 WHERE id = 1",
                [],
            );
        }

        let post_upgrade_fk_errors: usize = {
            let mut stmt = target.prepare("PRAGMA foreign_key_check")?;
            stmt.query_map([], |_| Ok(()))?.count()
        };
        if post_upgrade_fk_errors > 0 {
            return Err(AppError::new(ErrorCode::StorageCorrupt));
        }
        let check: String = target.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
        if !check.eq_ignore_ascii_case("ok") {
            return Err(AppError::new(ErrorCode::StorageCorrupt));
        }
        finalize_repaired_connection(&target)?;
    }

    cleanup_verified_sidecars(staged_db)?;
    validate_candidate_database(staged_db)?;
    Ok((salvaged_rows, skipped_corrupt_tables))
}

fn map_target_sqlite_err(err: rusqlite::Error) -> AppError {
    if err.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
        insufficient_space_error()
    } else {
        AppError::from(err)
    }
}

/// Executes a row insert into the clean staged database:
/// - Returns `Ok(changes)` (`1` when inserted/replaced, `0` when skipped due
///   to a constraint/type violation in a damaged source record).
/// - Propagates target-side I/O or `SQLITE_FULL` errors immediately so disk
///   exhaustion never commits a silently truncated database.
fn execute_salvage_insert(
    insert_stmt: &mut rusqlite::Statement<'_>,
    values: Vec<Value>,
) -> Result<u64, AppError> {
    match insert_stmt.execute(params_from_iter(values)) {
        Ok(changes) => Ok(changes as u64),
        Err(err)
            if matches!(
                err.sqlite_error_code(),
                Some(rusqlite::ErrorCode::ConstraintViolation | rusqlite::ErrorCode::TypeMismatch)
            ) =>
        {
            Ok(0)
        }
        Err(err) => Err(map_target_sqlite_err(err)),
    }
}

fn copy_table_resilient(
    source: &Connection,
    tx: &Transaction<'_>,
    table: &str,
    cols: &[String],
    insert_verb: &str,
    required: bool,
) -> Result<(u64, bool), AppError> {
    let quoted_table = quote_ident(table);
    let quoted_cols: Vec<String> = cols.iter().map(|c| quote_ident(c)).collect();
    let col_list = quoted_cols.join(", ");
    let placeholders = vec!["?"; cols.len()].join(", ");
    let insert_sql =
        format!("{insert_verb} INTO {quoted_table} ({col_list}) VALUES ({placeholders})");
    let mut insert_stmt = tx.prepare(&insert_sql)?;

    // Fast path: full streaming scan.
    let select_sql = format!("SELECT {col_list} FROM {quoted_table} NOT INDEXED");
    let mut copied = 0u64;
    let mut full_scan_ok = false;
    let mut had_skipped_row = false;
    if let Ok(mut select_stmt) = source.prepare(&select_sql)
        && let Ok(mut rows) = select_stmt.query([])
    {
        loop {
            match rows.next() {
                Ok(Some(row)) => {
                    let Ok(values) = (0..cols.len())
                        .map(|idx| {
                            let value = row.get_ref(idx)?;
                            if required && let ValueRef::Text(bytes) = value {
                                std::str::from_utf8(bytes)?;
                            }
                            Ok(value_from_ref(value))
                        })
                        .collect::<rusqlite::Result<Vec<Value>>>()
                    else {
                        break;
                    };
                    let changes = execute_salvage_insert(&mut insert_stmt, values)?;
                    if changes == 0 {
                        had_skipped_row = true;
                    }
                    copied += changes;
                }
                Ok(None) => {
                    full_scan_ok = true;
                    break;
                }
                Err(_) => break,
            }
        }
    }
    if required && (!full_scan_ok || had_skipped_row) {
        return Err(unrecoverable_error());
    }
    if full_scan_ok {
        return Ok((copied, had_skipped_row));
    }

    // Resilient fallback when a B-tree page inside `table` is corrupt:
    // 1. If the table has an integer `rowid`, bisect readable rowid bounds and
    //    sweep in reverse order so boundary-page corruption still salvages the
    //    intact side of the B-tree.
    let rowid_probe = format!("SELECT rowid FROM {quoted_table} LIMIT 1");
    if source.prepare(&rowid_probe).is_ok() {
        let min_sql = format!("SELECT rowid FROM {quoted_table} ORDER BY rowid ASC LIMIT 1");
        let max_sql = format!("SELECT rowid FROM {quoted_table} ORDER BY rowid DESC LIMIT 1");
        let min_id = source
            .query_row(&min_sql, [], |r| r.get::<_, i64>(0))
            .optional()
            .ok()
            .flatten();
        let max_id = source
            .query_row(&max_sql, [], |r| r.get::<_, i64>(0))
            .optional()
            .ok()
            .flatten();
        let range_sql =
            format!("SELECT {col_list} FROM {quoted_table} WHERE rowid BETWEEN ?1 AND ?2");
        if let Ok(mut range_stmt) = source.prepare(&range_sql) {
            match (min_id, max_id) {
                (Some(lo), Some(hi)) => {
                    copied += bisect_rowid_range(
                        &mut range_stmt,
                        &mut insert_stmt,
                        cols.len(),
                        lo,
                        hi,
                        0,
                    )?;
                }
                (None, Some(hi)) => {
                    if hi >= 0 {
                        copied += bisect_rowid_range(
                            &mut range_stmt,
                            &mut insert_stmt,
                            cols.len(),
                            0,
                            hi,
                            0,
                        )?;
                    }
                }
                (Some(lo), None) => {
                    let hi = lo.saturating_add(1_000_000_000);
                    copied += bisect_rowid_range(
                        &mut range_stmt,
                        &mut insert_stmt,
                        cols.len(),
                        lo,
                        hi,
                        0,
                    )?;
                }
                (None, None) => {}
            }
        }
        // Also sweep in reverse rowid order in case the first leaf was corrupt
        // and some rows reside at negative rowids or outside the probed range.
        let reverse_sql = format!("SELECT {col_list} FROM {quoted_table} ORDER BY rowid DESC");
        if let Ok(mut rev_stmt) = source.prepare(&reverse_sql)
            && let Ok(mut rows) = rev_stmt.query([])
        {
            while let Ok(Some(row)) = rows.next() {
                if let Ok(values) = (0..cols.len())
                    .map(|idx| row.get_ref(idx).map(value_from_ref))
                    .collect::<rusqlite::Result<Vec<Value>>>()
                {
                    copied += execute_salvage_insert(&mut insert_stmt, values)?;
                }
            }
        }
    } else {
        // 2. For WITHOUT ROWID tables, also sweep in reverse primary-key order
        //    to salvage rows reachable from the right half of the B-tree.
        let reverse_sql = format!("SELECT {col_list} FROM {quoted_table} ORDER BY 1 DESC");
        if let Ok(mut rev_stmt) = source.prepare(&reverse_sql)
            && let Ok(mut rows) = rev_stmt.query([])
        {
            while let Ok(Some(row)) = rows.next() {
                if let Ok(values) = (0..cols.len())
                    .map(|idx| row.get_ref(idx).map(value_from_ref))
                    .collect::<rusqlite::Result<Vec<Value>>>()
                {
                    copied += execute_salvage_insert(&mut insert_stmt, values)?;
                }
            }
        }
    }

    Ok((copied, true))
}

fn bisect_rowid_range(
    range_stmt: &mut rusqlite::Statement<'_>,
    insert_stmt: &mut rusqlite::Statement<'_>,
    col_count: usize,
    lo: i64,
    hi: i64,
    depth: u32,
) -> Result<u64, AppError> {
    if lo > hi {
        return Ok(0);
    }
    let mut copied = 0u64;
    let mut ok = false;
    if let Ok(mut rows) = range_stmt.query(params![lo, hi]) {
        loop {
            match rows.next() {
                Ok(Some(row)) => {
                    if let Ok(values) = (0..col_count)
                        .map(|idx| row.get_ref(idx).map(value_from_ref))
                        .collect::<rusqlite::Result<Vec<Value>>>()
                    {
                        copied += execute_salvage_insert(insert_stmt, values)?;
                    }
                }
                Ok(None) => {
                    ok = true;
                    break;
                }
                Err(_) => break,
            }
        }
    }
    if ok || lo == hi || depth >= MAX_BISECT_DEPTH {
        return Ok(copied);
    }
    let mid = lo.midpoint(hi);
    let left = bisect_rowid_range(range_stmt, insert_stmt, col_count, lo, mid, depth + 1)?;
    let right = bisect_rowid_range(range_stmt, insert_stmt, col_count, mid + 1, hi, depth + 1)?;
    Ok(copied + left + right)
}

struct ForeignKeyDef {
    parent_table: String,
    from_cols: Vec<String>,
    to_cols: Vec<String>,
    on_delete_set_null: bool,
}

fn primary_key_columns(tx: &Transaction<'_>, table: &str) -> rusqlite::Result<Vec<String>> {
    let sql = format!("PRAGMA table_info({})", quote_ident(table));
    let mut stmt = tx.prepare(&sql)?;
    let mut pks: Vec<(i64, String)> = stmt
        .query_map([], |row| {
            Ok((row.get::<_, i64>(5)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter(|(pk_idx, _)| *pk_idx > 0)
        .collect();
    pks.sort_by_key(|(pk_idx, _)| *pk_idx);
    Ok(pks.into_iter().map(|(_, name)| name).collect())
}

fn lookup_foreign_key(
    tx: &Transaction<'_>,
    child_table: &str,
    fk_id: i64,
) -> rusqlite::Result<Option<ForeignKeyDef>> {
    let pragma_sql = format!("PRAGMA foreign_key_list({})", quote_ident(child_table));
    let mut raw: Vec<(i64, String, String, Option<String>, String)> = Vec::new();
    {
        let mut stmt = tx.prepare(&pragma_sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if id == fk_id {
                let seq: i64 = row.get(1)?;
                let parent_table: String = row.get(2)?;
                let from_col: String = row.get(3)?;
                let to_col: Option<String> = row.get(4)?;
                let on_delete: String = row.get(6)?;
                raw.push((seq, parent_table, from_col, to_col, on_delete));
            }
        }
    }
    let Some((_, parent_table, _, _, on_delete)) = raw.first().cloned() else {
        return Ok(None);
    };
    raw.sort_by_key(|(seq, _, _, _, _)| *seq);
    let parent_pks = if raw.iter().any(|(_, _, _, to, _)| to.is_none()) {
        primary_key_columns(tx, &parent_table)?
    } else {
        Vec::new()
    };
    let mut from_cols = Vec::with_capacity(raw.len());
    let mut to_cols = Vec::with_capacity(raw.len());
    for (idx, (_, _, from_col, to_col, _)) in raw.into_iter().enumerate() {
        let resolved_to = to_col
            .or_else(|| parent_pks.get(idx).cloned())
            .unwrap_or_else(|| from_col.clone());
        from_cols.push(from_col);
        to_cols.push(resolved_to);
    }
    Ok(Some(ForeignKeyDef {
        parent_table,
        from_cols,
        to_cols,
        on_delete_set_null: on_delete.eq_ignore_ascii_case("SET NULL"),
    }))
}

fn reconcile_foreign_keys(
    tx: &Transaction<'_>,
    requirements: &moves::CopyRequirements,
) -> Result<(), AppError> {
    for _ in 0..MAX_FK_CLEANUP_PASSES {
        let violations: Vec<(String, Option<i64>, String, i64)> = {
            // Orphaned label holds need the normal release trigger. They are
            // cleared after re-enabling triggers, before full FK validation.
            let mut stmt = tx.prepare(
                "SELECT [table],rowid,parent,fkid FROM pragma_foreign_key_check
                 WHERE [table]<>'message_deletions' OR parent<>'message_deletions'",
            )?;
            stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if violations.is_empty() {
            return Ok(());
        }
        let mut fk_cache: std::collections::HashMap<(String, i64), Option<ForeignKeyDef>> =
            std::collections::HashMap::new();
        let mut without_rowid_fks: HashSet<(String, i64)> = HashSet::new();
        for (table, rowid, _parent, fk_id) in violations {
            // An unsalvageable message may lose its versions, but losing
            // an outstanding operation or its evidence must stop the swap.
            if table != "message_versions" && requirements.requires_complete_copy(&table) {
                return Err(unrecoverable_error());
            }
            if let Some(rowid) = rowid {
                let fk_def = match fk_cache.entry((table.clone(), fk_id)) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(lookup_foreign_key(tx, &table, fk_id)?)
                    }
                };
                if let Some(def) = fk_def
                    && def.on_delete_set_null
                    && !def.from_cols.is_empty()
                {
                    // Preserve user rows (drafts, imported messages, mail rules, etc.)
                    // whose nullable FK specifies `ON DELETE SET NULL`.
                    let assignments: Vec<String> = def
                        .from_cols
                        .iter()
                        .map(|col| format!("{} = NULL", quote_ident(col)))
                        .collect();
                    let sql = format!(
                        "UPDATE {} SET {} WHERE rowid = ?1",
                        quote_ident(&table),
                        assignments.join(", "),
                    );
                    tx.execute(&sql, [rowid])?;
                } else {
                    let sql = format!("DELETE FROM {} WHERE rowid = ?1", quote_ident(&table));
                    tx.execute(&sql, [rowid])?;
                }
            } else {
                without_rowid_fks.insert((table, fk_id));
            }
        }
        for (child_table, fk_id) in without_rowid_fks {
            let Some(def) = lookup_foreign_key(tx, &child_table, fk_id)? else {
                continue;
            };
            let quoted_child = quote_ident(&child_table);
            let not_null_guards: Vec<String> = def
                .from_cols
                .iter()
                .map(|from| format!("{quoted_child}.{} IS NOT NULL", quote_ident(from)))
                .collect();
            let join_preds: Vec<String> = def
                .from_cols
                .iter()
                .zip(def.to_cols.iter())
                .map(|(from, to)| {
                    format!(
                        "p.{} = {quoted_child}.{}",
                        quote_ident(to),
                        quote_ident(from)
                    )
                })
                .collect();
            if def.on_delete_set_null && !def.from_cols.is_empty() {
                let assignments: Vec<String> = def
                    .from_cols
                    .iter()
                    .map(|col| format!("{} = NULL", quote_ident(col)))
                    .collect();
                let update_sql = format!(
                    "UPDATE {quoted_child} SET {} WHERE {} AND NOT EXISTS (SELECT 1 FROM {} AS p WHERE {})",
                    assignments.join(", "),
                    not_null_guards.join(" AND "),
                    quote_ident(&def.parent_table),
                    join_preds.join(" AND "),
                );
                tx.execute(&update_sql, [])?;
            } else {
                let delete_sql = format!(
                    "DELETE FROM {quoted_child} WHERE {} AND NOT EXISTS (SELECT 1 FROM {} AS p WHERE {})",
                    not_null_guards.join(" AND "),
                    quote_ident(&def.parent_table),
                    join_preds.join(" AND "),
                );
                tx.execute(&delete_sql, [])?;
            }
        }
    }
    Ok(())
}

fn finalize_repaired_connection(conn: &Connection) -> Result<(), AppError> {
    conn.pragma_update(None, "synchronous", "FULL")
        .map_err(map_target_sqlite_err)?;
    let (busy, _, _): (i64, i64, i64) = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(map_target_sqlite_err)?;
    if busy != 0 {
        return Err(AppError::new(ErrorCode::StorageUnavailable));
    }
    let delete_mode: String = conn
        .query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))
        .map_err(map_target_sqlite_err)?;
    if !delete_mode.eq_ignore_ascii_case("delete") {
        return Err(AppError::new(ErrorCode::StorageUnavailable));
    }
    let wal_mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
        .map_err(map_target_sqlite_err)?;
    if !wal_mode.eq_ignore_ascii_case("wal") {
        return Err(AppError::new(ErrorCode::StorageUnavailable));
    }
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(map_target_sqlite_err)?;
    Ok(())
}

fn cleanup_verified_sidecars(db_path: &Path) -> Result<(), AppError> {
    for ext in ["sqlite3-wal", "sqlite3-journal"] {
        let sidecar = db_path.with_extension(ext);
        if let Ok(meta) = fs::symlink_metadata(&sidecar)
            && meta.len() > 0
        {
            return Err(AppError::new(ErrorCode::StorageUnavailable));
        }
    }
    for ext in ["sqlite3-wal", "sqlite3-shm", "sqlite3-journal"] {
        let _ = fs::remove_file(db_path.with_extension(ext));
    }
    Ok(())
}

fn backup_and_swap(directory: &Path, staged_db: &Path) -> Result<PathBuf, AppError> {
    let stamp = Utc::now().format("%Y%m%d-%H%M%S");
    let short_id = &Uuid::new_v4().simple().to_string()[..8];
    let backup_dir = directory
        .join("backups")
        .join(format!("corrupt-{stamp}-{short_id}"));
    fs::create_dir_all(&backup_dir).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;

    let names = [
        "mailx.sqlite3",
        "mailx.sqlite3-wal",
        "mailx.sqlite3-shm",
        "mailx.sqlite3-journal",
    ];
    let mut moved: Vec<&str> = Vec::new();
    for name in names {
        let src = directory.join(name);
        if src.symlink_metadata().is_err() {
            continue;
        }
        let dst = backup_dir.join(name);
        if fs::rename(&src, &dst).is_err() {
            // Roll back any already-moved files on failure.
            for prev in moved.into_iter().rev() {
                let _ = fs::rename(backup_dir.join(prev), directory.join(prev));
            }
            let _ = fs::remove_dir(&backup_dir);
            return Err(AppError::new(ErrorCode::StorageUnavailable));
        }
        moved.push(name);
    }

    let final_db = directory.join("mailx.sqlite3");
    if fs::rename(staged_db, &final_db).is_err() {
        for prev in moved.into_iter().rev() {
            let _ = fs::rename(backup_dir.join(prev), directory.join(prev));
        }
        let _ = fs::remove_dir(&backup_dir);
        return Err(AppError::new(ErrorCode::StorageUnavailable));
    }

    Ok(backup_dir)
}

#[cfg(test)]
mod tests {
    mod deletions;
    mod moves;

    use super::*;
    use crate::storage::Storage;
    use std::io::{Seek, SeekFrom, Write};
    use std::sync::{Arc, Mutex};
    use tempfile::TempDir;

    fn seed_sample_profile(dir: &Path) -> (String, String) {
        let mut storage = Storage::open(dir).unwrap();
        let account_id = Uuid::new_v4().to_string();
        let source_id = Uuid::new_v4().to_string();
        let folder_id = Uuid::new_v4().to_string();
        let msg_id = Uuid::new_v4().to_string();
        let now = "2026-12-28T10:00:00.000Z";
        storage
            .db
            .execute(
                "INSERT INTO accounts (id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
                 VALUES (?1, 1, 'Alice', 'alice@example.test', ?2, ?3, ?3)",
                params![account_id, source_id, now],
            )
            .unwrap();
        storage
            .db
            .execute(
                "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, name, role, selectable, attributes, unread_count, total_count, synced_at)
                 VALUES (?1, ?2, ?3, 'INBOX', 'Inbox', 'inbox', 1, '[]', 1, 1, ?4)",
                params![folder_id, account_id, source_id, now],
            )
            .unwrap();
        let blob = storage.blobs.put(b"From: bob@example.test\r\nSubject: Invoice 2026\r\n\r\nImportant payment receipt body.").unwrap();
        storage
            .db
            .execute(
                "INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity, uid, subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at, is_read, is_flagged, flags, has_attachment, remote_state, preview, body_state, body_retention, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 1, 1, 'Invoice 2026', 'bob@example.test', '[]', '[]', '[]', ?5, 0, 1, '[]', 0, 'present', 'Important payment receipt', 'ready', 'cache', ?5)",
                params![msg_id, account_id, source_id, folder_id, now],
            )
            .unwrap();
        storage
            .db
            .execute(
                "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, plain_text, sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at, is_partial)
                 VALUES (?1, ?2, ?3, 'Important payment receipt body.', '<p>Important payment receipt body.</p>', 1, '[]', 0, 0, ?4, 0)",
                params![msg_id, blob.sha256, blob.size as i64, now],
            )
            .unwrap();
        // Populate FTS5 index so `search_fts_data` allocates real B-tree pages.
        while !storage.search_index_backfill_step(50).unwrap() {}
        // Fold WAL cleanly so the base `mailx.sqlite3` file holds all pages.
        storage.checkpoint_for_shutdown();
        let _ = storage.db.pragma_update(None, "journal_mode", "DELETE");
        (account_id, msg_id)
    }

    fn corrupt_table_rootpage(db_path: &Path, table_name: &str) {
        let (page_size, rootpage): (u64, u64) = {
            let conn = Connection::open(db_path).unwrap();
            let ps: i64 = conn
                .pragma_query_value(None, "page_size", |r| r.get(0))
                .unwrap();
            let rp: i64 = conn
                .query_row(
                    "SELECT rootpage FROM sqlite_master WHERE name = ?1",
                    [table_name],
                    |r| r.get(0),
                )
                .unwrap();
            (ps as u64, rp as u64)
        };
        assert!(rootpage > 1);
        let offset = (rootpage - 1) * page_size;
        let mut file = fs::OpenOptions::new().write(true).open(db_path).unwrap();
        file.seek(SeekFrom::Start(offset)).unwrap();
        // Overwrite B-tree page header with invalid bytes so `btreeInitPage()` returns SQLITE_CORRUPT (11).
        file.write_all(&[0xFFu8; 64]).unwrap();
        file.sync_all().unwrap();
    }

    #[test]
    fn repairs_corrupt_search_fts_data_without_losing_business_data() {
        let dir = TempDir::new().unwrap();
        let (account_id, msg_id) = seed_sample_profile(dir.path());
        let db_path = dir.path().join("mailx.sqlite3");
        corrupt_table_rootpage(&db_path, "search_fts_data");

        // Verify `PRAGMA quick_check(1)` fails with corruption just like the real incident.
        assert_eq!(
            crate::storage::verify_database_integrity(&db_path)
                .unwrap_err()
                .code,
            ErrorCode::StorageCorrupt
        );

        let events = Arc::new(Mutex::new(Vec::<DiagnosticEvent>::new()));
        let recorded = events.clone();
        let sink: DiagnosticSink = Arc::new(move |ev| recorded.lock().unwrap().push(ev));

        let report = repair_profile_database(dir.path(), Some(&sink)).unwrap();
        assert!(!report.backup_dir.is_empty());
        assert!(
            Path::new(&report.backup_dir)
                .join("mailx.sqlite3")
                .is_file()
        );

        // Reopen normally and verify every business row & blob survived, and FTS rebuilds cleanly.
        let mut reopened = Storage::open(dir.path()).unwrap();
        let count: i64 = reopened
            .db
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE id = ?1 AND account_id = ?2 AND subject = 'Invoice 2026'",
                params![msg_id, account_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        let body_count: i64 = reopened
            .db
            .query_row(
                "SELECT COUNT(*) FROM message_bodies WHERE message_id = ?1",
                [&msg_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(body_count, 1);

        // Background backfill rebuilds search_fts from the intact messages & message_bodies.
        while !reopened.search_index_backfill_step(50).unwrap() {}
        let fts_hits: i64 = reopened
            .db
            .query_row(
                "SELECT COUNT(*) FROM search_fts WHERE search_fts MATCH '\"Invoice\"'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts_hits, 1);

        let recorded_events = events.lock().unwrap();
        assert!(
            recorded_events
                .iter()
                .any(|ev| matches!(ev, DiagnosticEvent::DatabaseRepairStarted))
        );
        assert!(recorded_events.iter().any(|ev| matches!(
            ev,
            DiagnosticEvent::DatabaseRepairFinished {
                outcome: DatabaseRepairOutcome::Repaired,
                ..
            }
        )));
    }

    #[test]
    fn repairs_corrupt_secondary_index_losslessly() {
        let dir = TempDir::new().unwrap();
        let (_account_id, msg_id) = seed_sample_profile(dir.path());
        let db_path = dir.path().join("mailx.sqlite3");
        corrupt_table_rootpage(&db_path, "messages_by_folder");

        assert_eq!(
            crate::storage::verify_database_integrity(&db_path)
                .unwrap_err()
                .code,
            ErrorCode::StorageCorrupt
        );

        let report = repair_profile_database(dir.path(), None).unwrap();
        assert!(!report.backup_dir.is_empty());
        assert!(
            Path::new(&report.backup_dir)
                .join("mailx.sqlite3")
                .is_file()
        );

        let reopened = Storage::open(dir.path()).unwrap();
        let subject: String = reopened
            .db
            .query_row(
                "SELECT subject FROM messages WHERE id = ?1",
                [&msg_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(subject, "Invoice 2026");
    }

    #[test]
    fn refuses_unreadable_non_sqlite_header_without_wiping_file() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("mailx.sqlite3");
        fs::write(&db_path, b"not a sqlite database at all").unwrap();

        assert_eq!(
            Storage::open(dir.path()).err().unwrap().code,
            ErrorCode::StorageCorrupt
        );

        let err = repair_profile_database(dir.path(), None).unwrap_err();
        assert_eq!(err.code, ErrorCode::StorageCorrupt);
        assert_eq!(err.field.as_deref(), Some("storageRepairUnrecoverable"));
        // Original bytes remain completely untouched.
        assert_eq!(fs::read(&db_path).unwrap(), b"not a sqlite database at all");
    }

    #[test]
    fn rejects_locked_and_host_bound_profiles() {
        let dir = TempDir::new().unwrap();
        let _ = seed_sample_profile(dir.path());
        let lock = crate::storage::try_lock_data_dir(dir.path()).unwrap();
        assert_eq!(
            repair_profile_database(dir.path(), None).unwrap_err().code,
            ErrorCode::AlreadyOpen
        );
        lock.unlock_and_remove();

        let bound_dir = TempDir::new().unwrap();
        fs::write(bound_dir.path().join("vault.enc"), b"bound").unwrap();
        fs::write(bound_dir.path().join("mailx.sqlite3"), b"corrupt").unwrap();
        assert_eq!(
            repair_profile_database(bound_dir.path(), None)
                .unwrap_err()
                .code,
            ErrorCode::StorageIncompatible
        );
    }

    #[test]
    fn shutdown_checkpoint_truncates_wal_cleanly() {
        let dir = TempDir::new().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        storage
            .db
            .execute(
                "INSERT INTO contact_suggestion_suppressions (address, created_at) VALUES ('a@b.test', '2026-12-28T00:00:00.000Z')",
                [],
            )
            .unwrap();
        storage.checkpoint_for_shutdown();
        let wal = dir.path().join("mailx.sqlite3-wal");
        let wal_len = fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
        assert_eq!(wal_len, 0);
    }

    #[test]
    fn refuses_foreign_sqlite_database_with_nonzero_user_version() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("mailx.sqlite3");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute("CREATE TABLE unrelated (id INTEGER PRIMARY KEY)", [])
                .unwrap();
            conn.pragma_update(None, "user_version", 12).unwrap();
        }
        let err = repair_profile_database(dir.path(), None).unwrap_err();
        assert_eq!(err.code, ErrorCode::StorageCorrupt);
        assert_eq!(err.field.as_deref(), Some("storageRepairUnrecoverable"));
    }

    #[test]
    fn rebuild_rejects_unversioned_and_other_development_histories_without_swapping() {
        for versioned in [false, true] {
            let dir = TempDir::new().unwrap();
            let path = dir.path().join("mailx.sqlite3");
            let mut db = Connection::open(&path).unwrap();
            if versioned {
                // Run a separate development manifest, without editing history rows.
                let mut manifest = migrations::MIGRATIONS[..94].to_vec();
                manifest[93].sql = concat!(
                    include_str!("migrations/0094_mail_identity_and_content.sql"),
                    "CREATE TABLE development_only(id INTEGER PRIMARY KEY);"
                );
                migrations::apply(&mut db, &manifest).unwrap();
            } else {
                db.execute_batch(
                    "CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, checksum TEXT);",
                )
                .unwrap();
            }
            drop(db);
            let before = fs::read(&path).unwrap();
            let err = repair_profile_database(dir.path(), None).unwrap_err();
            assert_eq!(err.code, ErrorCode::StorageIncompatible);
            assert!(fs::read(&path).unwrap() == before);
            assert!(!dir.path().join("backups").exists());
        }
    }

    #[test]
    fn immutable_probe_never_authorizes_salvage_around_a_journal() {
        for ext in ["sqlite3-wal", "sqlite3-journal"] {
            let dir = TempDir::new().unwrap();
            seed_sample_profile(dir.path());
            let path = dir.path().join("mailx.sqlite3");
            fs::write(path.with_extension(ext), b"unreadable journal").unwrap();
            assert!(open_immutable(&path, SourceRead::Probe).is_ok());
            assert!(open_immutable(&path, SourceRead::Rebuild).is_err());
        }
    }

    #[test]
    fn staged_write_failure_never_becomes_partial_salvage() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "PRAGMA page_size=512; CREATE TABLE copies(value BLOB); PRAGMA max_page_count=2;",
        )
        .unwrap();
        let tx = db.transaction().unwrap();
        let mut insert = tx
            .prepare("INSERT OR IGNORE INTO copies VALUES (?1)")
            .unwrap();
        let err =
            execute_salvage_insert(&mut insert, vec![Value::Blob(vec![0; 4096])]).unwrap_err();
        assert_eq!(err.field.as_deref(), Some("storageInsufficientSpace"));
    }

    #[test]
    fn tier2_preserves_uncheckpointed_wal_frames_and_on_delete_set_null_rows() {
        let dir = TempDir::new().unwrap();
        let (account_id, msg_id) = seed_sample_profile(dir.path());
        let db_path = dir.path().join("mailx.sqlite3");
        let draft_id = Uuid::new_v4().to_string();
        let now = "2026-12-28T11:00:00.000Z";
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.set_db_config(
                rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
                true,
            )
            .unwrap();
            conn.pragma_update(None, "journal_mode", "WAL").unwrap();
            conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
            // Insert a draft referencing a missing source_email_id (nullable ON DELETE SET NULL FK)
            // directly into the uncheckpointed WAL, then drop the connection without checkpointing.
            conn.pragma_update(None, "foreign_keys", false).unwrap();
            let mutation_id = Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO drafts (id, account_id, kind, source_email_id, to_addresses, cc_addresses, bcc_addresses, subject, body_text, body_html, created_at, updated_at, revision, client_mutation_id, create_canonical)
                 VALUES (?1, ?2, 'reply', 'missing-source-msg', '[]', '[]', '[]', 'Unsent draft', 'Keep me!', '<p>Keep me!</p>', ?3, ?3, 1, ?4, '{}')",
                params![draft_id, account_id, now, mutation_id],
            )
            .unwrap();
        }
        // Delete `-shm` (simulating a copied WAL-mode directory) so READ_ONLY would fail to map WAL.
        let _ = fs::remove_file(dir.path().join("mailx.sqlite3-shm"));
        assert!(dir.path().join("mailx.sqlite3-wal").is_file());

        let staged_dir = TempDir::new().unwrap();
        let staged_db = staged_dir.path().join("mailx.sqlite3");
        let latest = migrations::MIGRATIONS.last().unwrap().version;
        let (salvaged, _) = run_tier2_clean_rebuild(&db_path, &staged_db, latest).unwrap();
        assert!(salvaged > 0);

        let check_conn = Connection::open(&staged_db).unwrap();
        let (subject, source_email_id): (String, Option<String>) = check_conn
            .query_row(
                "SELECT subject, source_email_id FROM drafts WHERE id = ?1",
                [&draft_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(subject, "Unsent draft");
        assert_eq!(source_email_id, None);
        let msg_exists: i64 = check_conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE id = ?1",
                [&msg_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(msg_exists, 1);
    }

    #[test]
    fn tier2_preserves_backup_collections_on_rebuild() {
        let dir = TempDir::new().unwrap();
        let source = dir.path().join("mailx.sqlite3");
        let staged = dir.path().join("rebuilt.sqlite3");
        let version = migrations::MIGRATIONS.last().unwrap().version;
        let mut db = Connection::open(&source).unwrap();
        migrations::apply(&mut db, migrations::MIGRATIONS).unwrap();
        db.execute("INSERT INTO mail_backup_collections VALUES('kept','t')", [])
            .unwrap();
        drop(db);
        run_tier2_clean_rebuild(&source, &staged, version).unwrap();
        let db = Connection::open(staged).unwrap();
        migrations::verify_existing_schema(&db).unwrap();
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap(),
            version
        );
        assert_eq!(
            db.query_row("SELECT id FROM mail_backup_collections", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "kept"
        );
    }

    #[test]
    fn tier2_upgrades_older_schema_without_dropping_migrated_rows() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("mailx.sqlite3");
        let account_id = Uuid::new_v4().to_string();
        let source_id = Uuid::new_v4().to_string();
        let sig_id = Uuid::new_v4().to_string();
        let now = "2026-12-28T10:00:00.000Z";
        // Build a v40 database (before migration 41 added NOT NULL `mode` to `account_signatures`).
        let v40_split = migrations::MIGRATIONS.partition_point(|m| m.version <= 40);
        {
            let mut conn = Connection::open(&db_path).unwrap();
            conn.pragma_update(None, "foreign_keys", true).unwrap();
            migrations::apply_with(&mut conn, &migrations::MIGRATIONS[..v40_split], None, None)
                .unwrap();
            conn.execute(
                "INSERT INTO accounts (id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
                 VALUES (?1, 1, 'Alice', 'alice@example.test', ?2, ?3, ?3)",
                params![account_id, source_id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO signatures (id, name, body_html, body_text, sort_order, created_at, updated_at)
                 VALUES (?1, 'Work', '<p>Best</p>', 'Best', 0, ?2, ?2)",
                params![sig_id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO account_signatures (account_id, signature_id)
                 VALUES (?1, ?2)",
                params![account_id, sig_id],
            )
            .unwrap();
        }

        let staged_dir = TempDir::new().unwrap();
        let staged_db = staged_dir.path().join("mailx.sqlite3");
        run_tier2_clean_rebuild(&db_path, &staged_db, 40).unwrap();

        let check_conn = Connection::open(&staged_db).unwrap();
        let latest = migrations::MIGRATIONS.last().unwrap().version;
        let version: u32 = check_conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, latest);
        let (mode, saved_sig_id): (String, Option<String>) = check_conn
            .query_row(
                "SELECT mode, signature_id FROM account_signatures WHERE account_id = ?1",
                [&account_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(mode, "specific");
        assert_eq!(saved_sig_id.as_deref(), Some(sig_id.as_str()));
    }

    #[test]
    fn already_healthy_fast_path_does_not_checkpoint_or_unlink_live_wal() {
        let dir = TempDir::new().unwrap();
        let _ = seed_sample_profile(dir.path());
        let db_path = dir.path().join("mailx.sqlite3");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.set_db_config(
                rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
                true,
            )
            .unwrap();
            conn.pragma_update(None, "journal_mode", "WAL").unwrap();
            conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
            conn.execute(
                "INSERT INTO contact_suggestion_suppressions (address, created_at) VALUES ('keep-wal@example.test', '2026-12-28T12:00:00.000Z')",
                [],
            )
            .unwrap();
        }
        let wal_path = dir.path().join("mailx.sqlite3-wal");
        let wal_before = fs::metadata(&wal_path).unwrap().len();
        assert!(wal_before > 0);

        let report = repair_profile_database(dir.path(), None).unwrap();
        assert!(report.backup_dir.is_empty());
        let wal_after = fs::metadata(&wal_path).unwrap().len();
        assert_eq!(wal_after, wal_before);
    }

    #[test]
    fn tier2_corrupt_message_thread_refs_resets_cursor_for_full_rebuild() {
        let dir = TempDir::new().unwrap();
        let (account_id, msg_id) = seed_sample_profile(dir.path());
        let db_path = dir.path().join("mailx.sqlite3");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute(
                "INSERT INTO message_thread_refs (account_id, ref_message_id, message_id) VALUES (?1, '<root@example.test>', ?2)",
                params![account_id, msg_id],
            )
            .unwrap();
            conn.execute(
                "UPDATE threading_state SET refs_version = 1, refs_backfill_done = 1, refs_cursor_id = 'zzzz-end' WHERE id = 1",
                [],
            )
            .unwrap();
        }
        corrupt_table_rootpage(&db_path, "message_thread_refs");
        corrupt_table_rootpage(&db_path, "message_thread_refs_by_message");

        let staged_dir = TempDir::new().unwrap();
        let staged_db = staged_dir.path().join("mailx.sqlite3");
        let latest = migrations::MIGRATIONS.last().unwrap().version;
        let (_salvaged, skipped) = run_tier2_clean_rebuild(&db_path, &staged_db, latest).unwrap();
        assert!(skipped >= 1);

        let check_conn = Connection::open(&staged_db).unwrap();
        let (refs_version, refs_backfill_done, refs_cursor_id): (i64, i64, String) = check_conn
            .query_row(
                "SELECT refs_version, refs_backfill_done, refs_cursor_id FROM threading_state WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (refs_version, refs_backfill_done, refs_cursor_id.as_str()),
            (0, 0, "")
        );
    }

    #[test]
    fn tier2_counts_constraint_rejected_corrupt_rows_as_partial_recovery() {
        let dir = TempDir::new().unwrap();
        let (account_id, valid_msg_id) = seed_sample_profile(dir.path());
        let db_path = dir.path().join("mailx.sqlite3");
        let corrupt_msg_id = Uuid::new_v4().to_string();
        let now = "2026-12-28T13:00:00.000Z";
        {
            let conn = Connection::open(&db_path).unwrap();
            let (source_id, folder_id): (String, String) = conn
                .query_row(
                    "SELECT mailbox_source_id, folder_id FROM messages WHERE id = ?1",
                    [&valid_msg_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            conn.pragma_update(None, "ignore_check_constraints", true)
                .unwrap();
            // Simulate a bit-flipped record whose B-tree structure is intact
            // but whose value violates `CHECK (is_read IN (0, 1))`.
            conn.execute(
                "INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity, uid, subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at, is_read, is_flagged, flags, has_attachment, remote_state, preview, body_state, body_retention, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 1, 2, 'Bit-flipped', 'bob@example.test', '[]', '[]', '[]', ?5, 7, 0, '[]', 0, 'present', 'Corrupt row', 'none', 'cache', ?5)",
                params![corrupt_msg_id, account_id, source_id, folder_id, now],
            )
            .unwrap();
        }

        let staged_dir = TempDir::new().unwrap();
        let staged_db = staged_dir.path().join("mailx.sqlite3");
        let latest = migrations::MIGRATIONS.last().unwrap().version;
        let (_salvaged, skipped) = run_tier2_clean_rebuild(&db_path, &staged_db, latest).unwrap();
        assert_eq!(skipped, 1);

        let check_conn = Connection::open(&staged_db).unwrap();
        let kept_valid: i64 = check_conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE id = ?1",
                [&valid_msg_id],
                |r| r.get(0),
            )
            .unwrap();
        let dropped_bad: i64 = check_conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE id = ?1",
                [&corrupt_msg_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept_valid, 1);
        assert_eq!(dropped_bad, 0);
    }
}
