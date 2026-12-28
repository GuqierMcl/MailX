use super::{AppError, Connection, ErrorCode, Path, bound_database_name};
use percent_encoding::{NON_ALPHANUMERIC, percent_encode};
use rusqlite::OpenFlags;
use std::{fs, io};
use uuid::Uuid;

/// Check a normal profile before a host creates diagnostics or other files.
/// The locked writer repeats the check and inspects the live SQLite snapshot.
pub fn validate_profile_directory(directory: &Path) -> Result<(), AppError> {
    check_layout(directory, None)
}

/// Check host ownership for a pointer update or maintenance of an incomplete
/// profile. Opening a database always requires the stricter layout check.
pub fn validate_profile_maintenance(directory: &Path) -> Result<(), AppError> {
    inspect_directory(directory, None, Inspection::Maintenance)
}

#[derive(Clone, Copy, PartialEq)]
enum Inspection {
    Open,
    Maintenance,
}

fn incompatible() -> AppError {
    AppError::new(ErrorCode::StorageIncompatible)
}

fn unavailable(_: io::Error) -> AppError {
    AppError::new(ErrorCode::StorageUnavailable)
}

pub(super) fn check_layout(directory: &Path, binding: Option<Uuid>) -> Result<(), AppError> {
    inspect_directory(directory, binding, Inspection::Open)
}

fn inspect_directory(
    directory: &Path,
    binding: Option<Uuid>,
    inspection: Inspection,
) -> Result<(), AppError> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound && binding.is_none() => return Ok(()),
        Err(error) => return Err(unavailable(error)),
    };
    let expected = binding.map(bound_database_name);
    let mut found = false;
    let mut ordinary = None;
    let mut ordinary_journal = false;
    for entry in entries {
        let entry = entry.map_err(unavailable)?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        // A new instance already has a vault before it has a mailbox database.
        if binding.is_none()
            && (matches!(name.as_str(), "vault.enc" | "instance.sqlite3")
                || (name == "auth"
                    && entry
                        .path()
                        .join("instance.sqlite3")
                        .try_exists()
                        .map_err(unavailable)?))
        {
            return Err(incompatible());
        }
        let Some((stem, suffix)) = name.rsplit_once('.') else {
            continue;
        };
        if !matches!(
            suffix,
            "sqlite3" | "sqlite3-shm" | "sqlite3-wal" | "sqlite3-journal"
        ) {
            continue;
        }
        if stem == "mailx" {
            if binding.is_some() {
                return Err(incompatible());
            }
            if suffix == "sqlite3" {
                if ordinary.is_some() {
                    return Err(incompatible());
                }
                ordinary = Some(directory.join("mailx.sqlite3"));
            } else {
                ordinary_journal = true;
            }
        } else if let Some(id) = stem
            .strip_prefix("mailx-")
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            if Some(id) != binding {
                return Err(incompatible());
            }
            found |= expected.as_deref() == Some(&name);
        }
    }
    if binding.is_some() && !found {
        return Err(incompatible());
    }
    // Finish checking all host markers before SQLite can map a WAL index.
    if let Some(path) = ordinary {
        // Use the writer's exact path even on case-sensitive volumes.
        if !path.try_exists().map_err(unavailable)? {
            return Err(incompatible());
        }
        check_base_file(&path, inspection)?;
    } else if ordinary_journal && inspection == Inspection::Open {
        return Err(incompatible());
    }
    Ok(())
}

// Bound databases are published with the binding in the base file. Immutable
// access avoids creating SQLite sidecars in a mistakenly selected directory.
pub(super) fn immutable_uri(path: &Path) -> String {
    // Encode the native path as data, including both leading UNC separators.
    // SQLite rejects network names in a file URI's authority component.
    let encoded = percent_encode(path.as_os_str().as_encoded_bytes(), NON_ALPHANUMERIC);
    format!("file:{encoded}?immutable=1")
}

fn check_base_file(path: &Path, inspection: Inspection) -> Result<(), AppError> {
    let path = std::path::absolute(path).map_err(unavailable)?;
    let db = Connection::open_with_flags(
        immutable_uri(&path),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    match has_binding(&db) {
        Ok(true) => Err(incompatible()),
        Ok(false) => Ok(()),
        // A checkpoint interrupted while copying schema pages can leave the
        // main file unreadable in isolation. Only a committed WAL snapshot
        // can resolve that error. Never override a positive binding match.
        Err(_) if has_wal_data(&path)? => {
            let live = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            require_unbound(&live)
        }
        // A crashed snapshot may leave a truncated ordinary file. Only the
        // metadata path can proceed, and only for known format errors.
        Err(error)
            if inspection == Inspection::Maintenance
                && matches!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
                ) =>
        {
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn has_wal_data(path: &Path) -> Result<bool, AppError> {
    match path.with_extension("sqlite3-wal").metadata() {
        Ok(meta) if meta.is_file() => Ok(meta.len() > 0),
        Ok(_) => Err(incompatible()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(unavailable(error)),
    }
}

fn has_binding(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'host_binding' COLLATE NOCASE)",
        [],
        |row| row.get::<_, bool>(0),
    )
}

pub(super) fn require_unbound(db: &Connection) -> Result<(), AppError> {
    if has_binding(db)? {
        return Err(incompatible());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orphaned_journals_cannot_initialize_an_empty_profile() {
        for suffix in ["wal", "shm", "journal"] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("mailx.sqlite3");
            fs::write(db.with_extension(format!("sqlite3-{suffix}")), []).unwrap();
            assert!(validate_profile_directory(dir.path()).is_err());
            super::super::try_lock_data_dir(dir.path())
                .unwrap()
                .unlock_and_remove();
            assert!(super::super::Storage::open(dir.path()).is_err());
            assert!(!db.exists());
        }
    }

    #[test]
    fn differently_cased_files_cannot_mask_a_missing_or_bound_database() {
        let dir = super::super::bound_test_dir();
        let path = dir.path().join("mailx.sqlite3");
        let uppercase = dir.path().join("MAILX.SQLITE3");
        fs::write(&uppercase, []).unwrap();
        if path.exists() {
            // On case-insensitive volumes the writer opens this same file.
            validate_profile_directory(dir.path()).unwrap();
            return;
        }
        let wal = path.with_extension("sqlite3-wal");
        fs::write(&wal, []).unwrap();
        assert!(super::super::Storage::open(dir.path()).is_err());
        assert!(!path.exists());
        fs::remove_file(wal).unwrap();
        fs::write(&path, []).unwrap();
        super::super::initialize_bound_database(&path, Uuid::new_v4()).unwrap();
        fs::write(uppercase, b"truncated").unwrap();
        assert!(super::super::try_lock_data_dir(dir.path()).is_err());
    }

    #[test]
    fn maintenance_tolerates_an_incomplete_copy_but_rejects_bound_storage() {
        let dir = super::super::bound_test_dir();
        let path = dir.path().join("mailx.sqlite3");
        fs::write(&path, b"truncated").unwrap();
        validate_profile_maintenance(dir.path()).unwrap();
        assert!(validate_profile_directory(dir.path()).is_err());
        fs::write(&path, []).unwrap();
        super::super::initialize_bound_database(&path, Uuid::new_v4()).unwrap();
        assert!(validate_profile_maintenance(dir.path()).is_err());
        fs::remove_file(&path).unwrap();
        fs::write(dir.path().join("vault.enc"), []).unwrap();
        assert!(validate_profile_maintenance(dir.path()).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn unc_path_round_trips_without_a_uri_authority() {
        let path = Path::new(r"\\nas\mail share\#100%\mailx.sqlite3");
        assert!(path.is_absolute());
        let uri = immutable_uri(path);
        let encoded = uri
            .strip_prefix("file:")
            .unwrap()
            .strip_suffix("?immutable=1")
            .unwrap();
        assert!(!encoded.starts_with("//"));
        assert_eq!(
            percent_encoding::percent_decode_str(encoded)
                .decode_utf8()
                .unwrap(),
            path.to_str().unwrap()
        );
    }

    #[test]
    fn interrupted_checkpoint_uses_committed_wal_schema() {
        let source = tempfile::tempdir().unwrap();
        let path = source.path().join("mailx.sqlite3");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE ordinary(id INTEGER);")
            .unwrap();
        let restored = tempfile::tempdir().unwrap();
        let copy = restored.path().join("mailx.sqlite3");
        let mut bytes = fs::read(&path).unwrap();
        // The committed WAL contains the intact page one.
        bytes[100] = 0;
        fs::write(&copy, bytes).unwrap();
        fs::copy(
            path.with_extension("sqlite3-wal"),
            copy.with_extension("sqlite3-wal"),
        )
        .unwrap();
        let vault = restored.path().join("vault.enc");
        fs::write(&vault, b"bound").unwrap();
        assert!(validate_profile_directory(restored.path()).is_err());
        assert!(!copy.with_extension("sqlite3-shm").exists());
        fs::remove_file(vault).unwrap();
        validate_profile_directory(restored.path()).unwrap();
        assert!(
            Connection::open(&copy)
                .unwrap()
                .table_exists(None, "ordinary")
                .unwrap()
        );
    }
}
