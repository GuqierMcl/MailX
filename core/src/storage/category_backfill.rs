//! One-time background re-derivation of stored inbox categories after the
//! sender classification rules changed.
//!
//! Only the sender address and `In-Reply-To` presence are re-evaluated: the
//! subject and header signatures were classified when the message arrived, and
//! headers such as `List-Id`, `Precedence` or `Auto-Submitted` were never
//! persisted for cached rows. A row can therefore only move out of `personal`
//! and is never downgraded, and replies with a non-blank `In-Reply-To` stay
//! `personal` for bulk-sending subdomains just like on live ingestion.
use std::collections::BTreeSet;

use rusqlite::params;

use super::Storage;
use crate::AppError;
use crate::mail::MailCategory;
use crate::mail::category::{ClassificationInput, classify_message};

pub(crate) const BATCH: usize = 200;

/// Bump when the sender word lists in `mail::category` change: the startup
/// check resets `done` / `cursor` so the background pass re-derives cached rows
/// again, without adding a SQL migration for every word list tweak.
pub(crate) const VERSION: i64 = 1;

/// One batch of the background category pass.
pub(crate) struct CategoryBackfillStep {
    /// Whether the pass has reached the end of the table.
    pub(crate) finished: bool,
    /// Rows whose stored `detected_category` was actually rewritten.
    pub(crate) updated: usize,
    /// Accounts owning those rows, deduplicated and sorted.
    pub(crate) account_ids: Vec<String>,
}

impl Storage {
    /// Restarts the pass when the word list in this binary is newer than the
    /// one the stored state was written for. Cheap: one single-row read.
    pub(crate) fn ensure_category_backfill_version(&mut self) -> Result<(), AppError> {
        let stored: i64 = self.db.query_row(
            "SELECT version FROM category_backfill_state WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        if stored == VERSION {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE category_backfill_state SET version = ?1, done = 0, cursor = '' WHERE id = 1",
            [VERSION],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Re-derives one batch of cached rows with the current sender rules.
    /// Resumable through `category_backfill_state`.
    pub(crate) fn category_backfill_step(
        &mut self,
        batch: usize,
    ) -> Result<CategoryBackfillStep, AppError> {
        let (done, cursor): (bool, String) = self.db.query_row(
            "SELECT done, cursor FROM category_backfill_state WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if done {
            return Ok(CategoryBackfillStep {
                finished: true,
                updated: 0,
                account_ids: Vec::new(),
            });
        }
        let tx = self.db.transaction()?;
        let rows: Vec<(String, String, String, String, Option<String>)> = {
            let mut statement = tx.prepare(
                "SELECT id, account_id, from_address, detected_category, in_reply_to FROM messages
                 WHERE remote_state = 'present' AND id > ?1
                 ORDER BY id LIMIT ?2",
            )?;
            statement
                .query_map(params![cursor, batch as i64], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let Some(last) = rows.last().map(|row| row.0.clone()) else {
            tx.execute(
                "UPDATE category_backfill_state SET done = 1 WHERE id = 1",
                [],
            )?;
            tx.commit()?;
            return Ok(CategoryBackfillStep {
                finished: true,
                updated: 0,
                account_ids: Vec::new(),
            });
        };
        let mut updated = 0usize;
        let mut account_ids = BTreeSet::new();
        for (id, account_id, from_address, current, in_reply_to) in &rows {
            if current != "personal" {
                continue;
            }
            let in_reply_to_present = in_reply_to
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty());
            let (derived, _) = classify_message(ClassificationInput {
                from_address,
                in_reply_to_present,
                ..Default::default()
            });
            if derived != MailCategory::Personal {
                let changed = tx.execute(
                    "UPDATE messages SET detected_category = ?1
                     WHERE id = ?2 AND detected_category = 'personal'",
                    params![derived.as_db_str(), id],
                )?;
                if changed > 0 {
                    updated += 1;
                    account_ids.insert(account_id.clone());
                }
            }
        }
        tx.execute(
            "UPDATE category_backfill_state SET cursor = ?1 WHERE id = 1",
            [&last],
        )?;
        tx.commit()?;
        Ok(CategoryBackfillStep {
            finished: false,
            updated,
            account_ids: account_ids.into_iter().collect(),
        })
    }
}
