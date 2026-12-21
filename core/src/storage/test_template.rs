//! Test builds only: one fully migrated, empty database per test process.
//!
//! Most tests start from an empty profile directory, and replaying every
//! schema migration for each of them was most of their database work. The
//! bundled SQLite keeps its page cache and allocation statistics process-wide
//! behind global mutexes, so that work also serialized tests running in
//! parallel. The first store opened in a test process now migrates a scratch
//! database with the real manifest; later empty directories start from a copy
//! of that file, which `Storage::open` then verifies like any existing
//! profile (history, checksums and required tables) before its usual startup
//! steps. Tests of the migrations themselves build their databases directly
//! and never come here.

use std::path::Path;
use std::sync::OnceLock;

use rusqlite::Connection;

use super::migrations;

const DATABASE: &str = "mailx.sqlite3";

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

fn template() -> Option<&'static [u8]> {
    static TEMPLATE: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    TEMPLATE.get_or_init(build).as_deref()
}

/// Migrates an empty database the way `Storage::open` does and returns the
/// checkpointed file.
fn build() -> Option<Vec<u8>> {
    let directory = tempfile::TempDir::new().ok()?;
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
