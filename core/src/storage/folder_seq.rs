//! Monotonic per-folder local UID allocator (`folder_seq`) shared by non-UID
//! remote protocols (EWS, POP3) and local folders.
//!
//! `highest_uid` never decreases, even when a folder is emptied, preventing
//! local `(folder_id, uid_validity, uid)` collisions with historical tombstones.

use rusqlite::{Connection, OptionalExtension, params};

use super::Storage;
use crate::{AppError, ErrorCode, mail::Generation};

pub(crate) fn read_highest(
    conn: &Connection,
    folder_id: &str,
    expected_generation: Generation,
) -> Result<u32, AppError> {
    let existing: Option<(u32, u32)> = conn
        .query_row(
            "SELECT generation, highest_uid FROM folder_seq WHERE folder_id = ?1",
            [folder_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match existing {
        Some((generation, highest)) if generation == expected_generation.get() => Ok(highest),
        Some(_) => Err(AppError::new(ErrorCode::StorageIncompatible)),
        None => Ok(0),
    }
}

pub(crate) fn write_highest(
    conn: &Connection,
    folder_id: &str,
    generation: Generation,
    highest_uid: u32,
) -> Result<(), AppError> {
    let changed = conn.execute(
        "INSERT INTO folder_seq (folder_id, generation, highest_uid)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(folder_id) DO UPDATE SET highest_uid = excluded.highest_uid
         WHERE folder_seq.generation = excluded.generation
           AND excluded.highest_uid >= folder_seq.highest_uid",
        params![folder_id, generation.get(), highest_uid],
    )?;
    if changed != 1 {
        return Err(AppError::new(ErrorCode::StorageIncompatible));
    }
    Ok(())
}

/// Allocates the next monotonic UID in `folder_seq` for `folder_id`.
///
/// When seeding `folder_seq` for a folder that already holds rows in `messages`
/// (such as pre-existing test fixtures), starts past `MAX(messages.uid)` so a
/// minted UID can never collide.
pub(crate) fn allocate_next(
    conn: &Connection,
    folder_id: &str,
    generation: Generation,
) -> Result<u32, AppError> {
    let stored = read_highest(conn, folder_id, generation)?;
    let base = if stored == 0 {
        let max_existing: u32 = conn.query_row(
            "SELECT COALESCE(MAX(uid), 0) FROM messages
             WHERE folder_id = ?1 AND uid_validity = ?2",
            params![folder_id, generation.get()],
            |row| row.get(0),
        )?;
        stored.max(max_existing)
    } else {
        stored
    };
    let next = base
        .checked_add(1)
        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
    write_highest(conn, folder_id, generation, next)?;
    Ok(next)
}

impl Storage {
    pub(crate) fn folder_seq_highest_uid(
        &self,
        folder_id: &str,
        generation: Generation,
    ) -> Result<u32, AppError> {
        read_highest(&self.db, folder_id, generation)
    }
}
