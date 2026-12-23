//! One-time background re-derivation of stored inbox categories after the
//! sender classification rules changed.
//!
//! Only the sender address is re-evaluated: the subject and header signatures
//! were classified when the message arrived, and headers such as `List-Id`,
//! `Precedence` or `Auto-Submitted` were never persisted for cached rows. A
//! row can therefore only move out of `personal` and is never downgraded.
use rusqlite::params;

use super::Storage;
use crate::AppError;
use crate::mail::MailCategory;
use crate::mail::category::classify_sender_hint;

pub(crate) const BATCH: usize = 200;

impl Storage {
    /// Re-derives one batch of cached rows with the current sender rules and
    /// returns whether the pass is finished. Resumable through
    /// `category_backfill_state`.
    pub(crate) fn category_backfill_step(&mut self, batch: usize) -> Result<bool, AppError> {
        let (done, cursor): (bool, String) = self.db.query_row(
            "SELECT done, cursor FROM category_backfill_state WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if done {
            return Ok(true);
        }
        let tx = self.db.transaction()?;
        let rows: Vec<(String, String, String)> = {
            let mut statement = tx.prepare(
                "SELECT id, from_address, detected_category FROM messages
                 WHERE remote_state = 'present' AND id > ?1
                 ORDER BY id LIMIT ?2",
            )?;
            statement
                .query_map(params![cursor, batch as i64], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let Some(last) = rows.last().map(|row| row.0.clone()) else {
            tx.execute(
                "UPDATE category_backfill_state SET done = 1 WHERE id = 1",
                [],
            )?;
            tx.commit()?;
            return Ok(true);
        };
        for (id, from_address, current) in &rows {
            if current != "personal" {
                continue;
            }
            let derived = classify_sender_hint(from_address);
            if derived != MailCategory::Personal {
                tx.execute(
                    "UPDATE messages SET detected_category = ?1
                     WHERE id = ?2 AND detected_category = 'personal'",
                    params![derived.as_db_str(), id],
                )?;
            }
        }
        tx.execute(
            "UPDATE category_backfill_state SET cursor = ?1 WHERE id = 1",
            [&last],
        )?;
        tx.commit()?;
        Ok(false)
    }
}
