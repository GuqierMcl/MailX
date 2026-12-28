//! Test builds only: one fully migrated, empty database shared across test
//! processes and threads.
//!
//! Most tests start from an empty profile directory, and replaying every
//! schema migration for each of them was most of their database work. The
//! bundled SQLite keeps its page cache and allocation statistics process-wide
//! behind global mutexes, so that work serialized parallel `cargo test`
//! threads; under `cargo nextest` (one OS process per test), every process
//! repeated all migrations and `synchronous = FULL` flushes from scratch.
//!
//! We now key a migrated, checkpointed empty template file in
//! `std::env::temp_dir()` by the SQLite version and a SHA-256 digest of
//! `migrations::MIGRATIONS`. The first test process migrates a scratch
//! database and atomically publishes the template file; every later thread and
//! `nextest` process copies those bytes into its empty directory, after which
//! `Storage::open` still verifies migration history, checksums and required
//! tables before its usual startup steps. Tests of the migrations themselves
//! build their databases directly and never come here.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rusqlite::Connection;
use sha2::{Digest, Sha256};

use super::migrations;

const DATABASE: &str = "mailx.sqlite3";
const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";
const MIN_SQLITE_BYTES: usize = 4096;

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new() -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("mailx-tpl-build-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Copies the template into `directory` unless it already holds any trace of
/// a database. Any failure leaves the directory as it was, so `Storage::open`
/// then migrates from scratch exactly as before.
pub(super) fn seed(directory: &Path) {
    let present = [DATABASE, "mailx.sqlite3-wal", "mailx.sqlite3-journal"]
        .iter()
        .any(|name| directory.join(name).try_exists().unwrap_or(true));
    if present {
        return;
    }
    let Some(template) = template() else {
        return;
    };
    let staging = directory.join("mailx.sqlite3.template");
    let copied = std::fs::write(&staging, template)
        .and_then(|()| std::fs::rename(&staging, directory.join(DATABASE)));
    if copied.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
}

pub(super) fn template() -> Option<&'static [u8]> {
    static TEMPLATE: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    TEMPLATE.get_or_init(load_or_build).as_deref()
}

fn is_valid_sqlite_file(bytes: &[u8]) -> bool {
    if bytes.len() < MIN_SQLITE_BYTES || !bytes.starts_with(SQLITE_HEADER) {
        return false;
    }
    let raw_page_size = u16::from_be_bytes([bytes[16], bytes[17]]);
    let page_size = if raw_page_size == 1 {
        65_536usize
    } else {
        usize::from(raw_page_size)
    };
    let page_count = u32::from_be_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]) as usize;
    page_size >= 512
        && page_size.is_power_of_two()
        && page_count > 0
        && page_size.checked_mul(page_count) == Some(bytes.len())
}

fn cache_dir() -> PathBuf {
    let raw_user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default();
    let user: String = raw_user
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .take(32)
        .collect();
    let folder = if user.is_empty() {
        "mailx-test-cache".to_owned()
    } else {
        format!("mailx-test-cache-{user}")
    };
    std::env::temp_dir().join(folder)
}

fn cache_file_path() -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(b"mailx-test-template:v1\0");
    hasher.update(rusqlite::version_number().to_le_bytes());
    for migration in migrations::MIGRATIONS {
        hasher.update(migration.version.to_le_bytes());
        hasher.update(migration.description.as_bytes());
        hasher.update([0]);
        for table in migration.required_tables {
            hasher.update(table.as_bytes());
            hasher.update([0]);
        }
        hasher.update((migration.sql.len() as u64).to_le_bytes());
        hasher.update(migration.sql.as_bytes());
    }
    let digest = hex::encode(&hasher.finalize()[..16]);
    cache_dir().join(format!("mailx-test-template-{digest}.sqlite3"))
}

/// Loads the cross-process template from `temp_dir()` when present, or
/// migrates a fresh empty database the way `Storage::open` does and publishes
/// it atomically for sibling test processes (e.g. `cargo nextest`).
fn load_or_build() -> Option<Vec<u8>> {
    let cache_path = cache_file_path();
    if let Ok(bytes) = std::fs::read(&cache_path)
        && is_valid_sqlite_file(&bytes)
    {
        return Some(bytes);
    }

    let bytes = build()?;
    if !is_valid_sqlite_file(&bytes) {
        return None;
    }

    if let Some(parent) = cache_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = cache_path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    if std::fs::write(&tmp, &bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &cache_path);
    }
    let _ = std::fs::remove_file(&tmp);

    Some(bytes)
}

/// Migrates an empty database the way `Storage::open` does and returns the
/// checkpointed file.
fn build() -> Option<Vec<u8>> {
    let directory = ScratchDir::new().ok()?;
    let path = directory.path().join(DATABASE);
    {
        let mut db = Connection::open(&path).ok()?;
        db.pragma_update(None, "foreign_keys", true).ok()?;
        migrations::apply(&mut db, migrations::MIGRATIONS).ok()?;
        // Move everything into the main file; closing the last connection
        // then removes the empty WAL.
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .ok()?;
    }
    if directory.path().join("mailx.sqlite3-wal").exists() {
        return None;
    }
    std::fs::read(&path).ok()
}
