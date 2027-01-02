//! One-time background re-derivation of stored header data: inbox categories
//! after the sender classification rules changed, and display names after the
//! name decoding changed.
//!
//! Only the sender address and `In-Reply-To` presence are re-evaluated: the
//! subject and header signatures were classified when the message arrived, and
//! headers such as `List-Id`, `Precedence` or `Auto-Submitted` were never
//! persisted for cached rows. A row can therefore only move out of `personal`
//! and is never downgraded, and replies with a non-blank `In-Reply-To` stay
//! `personal` for bulk-sending subdomains just like on live ingestion.
//!
//! Names are repaired from the stored text itself: an encoded word the parser
//! did not recognize was stored as sent, so nothing has to be fetched again.
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};

use super::{Storage, encode};
use crate::AppError;
use crate::mail::MailAddress;
use crate::mail::category::{ClassificationInput, classify_message};
use crate::mail::encoded_word::decode_display_name;

pub(crate) const BATCH: usize = 200;

/// Repairing a name rewrites the search entry of its message, body included, so
/// a batch full of such rows ends early to keep the writer lock short.
const NAME_REPAIR_BUDGET: Duration = Duration::from_millis(10);

/// Bump when the sender word lists in `mail::category` or the decoding of
/// display names change: the startup check resets `done` / `cursor` so the
/// background pass re-derives cached rows again, without adding a SQL migration
/// for every tweak.
///
/// 2: encoded words glued to plain text in display names (#993).
pub(crate) const VERSION: i64 = 2;

/// One page of cached rows in id order. The last column marks rows with a name
/// that may hold an undecoded word, so the address lists are read only for them.
pub(super) const PAGE_SQL: &str =
    "SELECT id, account_id, from_address, detected_category, in_reply_to,
            COALESCE(instr(from_name, '=?'), 0) > 0 OR instr(to_addresses, '=?') > 0
                OR instr(cc_addresses, '=?') > 0 OR instr(reply_to_addresses, '=?') > 0
     FROM messages
     WHERE remote_state = 'present' AND id > ?1
       AND id NOT IN (SELECT message_id FROM message_move_resolutions)
     ORDER BY id LIMIT ?2";

/// One batch of the background category pass.
pub(crate) struct CategoryBackfillStep {
    /// Whether the pass has reached the end of the table.
    pub(crate) finished: bool,
    /// Rows whose stored category or names were actually rewritten.
    pub(crate) updated: usize,
    /// Contact aggregation rules moved or deduplicated during this batch.
    pub(crate) rules_rekeyed: usize,
    /// Accounts owning those rows, deduplicated and sorted.
    pub(crate) account_ids: Vec<String>,
}

/// An address list with its names decoded, or `None` when nothing changes. A
/// list that cannot be read is left alone: it must not end the whole pass.
fn repaired_list(json: &str) -> Result<Option<String>, AppError> {
    if !json.contains("=?") {
        return Ok(None);
    }
    let Ok(mut addresses) = serde_json::from_str::<Vec<MailAddress>>(json) else {
        return Ok(None);
    };
    let mut changed = false;
    for address in &mut addresses {
        let decoded = address.name.as_deref().and_then(decode_display_name);
        if decoded != address.name {
            address.name = decoded;
            changed = true;
        }
    }
    changed.then(|| encode(&addresses)).transpose()
}

/// Decodes stored names. The caller refreshes search after all row changes.
pub(super) fn repair_names(tx: &Connection, id: &str) -> Result<bool, AppError> {
    let (from_name, to, cc, reply_to): (Option<String>, String, String, String) = tx
        .prepare_cached(
            "SELECT from_name, to_addresses, cc_addresses, reply_to_addresses
             FROM messages WHERE id = ?1",
        )?
        .query_row([id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
    if ![
        from_name.as_deref().unwrap_or_default(),
        &to,
        &cc,
        &reply_to,
    ]
    .iter()
    .any(|value| value.contains("=?"))
    {
        return Ok(false);
    }
    let decoded = from_name.as_deref().and_then(decode_display_name);
    let lists = (
        repaired_list(&to)?,
        repaired_list(&cc)?,
        repaired_list(&reply_to)?,
    );
    if decoded == from_name && lists.0.is_none() && lists.1.is_none() && lists.2.is_none() {
        return Ok(false);
    }
    tx.prepare_cached(
        "UPDATE messages SET from_name = ?2, to_addresses = COALESCE(?3, to_addresses),
                cc_addresses = COALESCE(?4, cc_addresses),
                reply_to_addresses = COALESCE(?5, reply_to_addresses)
         WHERE id = ?1",
    )?
    .execute(params![id, decoded, lists.0, lists.1, lists.2])?;
    Ok(true)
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

    fn mark_rekeyed_aggregations_e2ee_dirty(&self, rekeyed: &[(String, String, Option<String>)]) {
        if rekeyed.is_empty() {
            return;
        }
        let Some(st) = self.load_e2ee_sync_state().ok().flatten() else {
            return;
        };
        if st.config.backend.is_none() || !st.config.categories.contacts {
            return;
        }
        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let kind = crate::e2ee_sync::model::record_kinds::CONTACT_AGGREGATION;
        for (addr, old_key, new_key) in rekeyed {
            let addr_lower = addr.to_ascii_lowercase();
            let old_eff = format!("raw:{addr_lower}\n{old_key}");
            let _ = self.mark_e2ee_record_dirty(kind, &old_eff, true, now_ms);
            let _ = self.delete_e2ee_pending(&format!("{kind}:{old_eff}"));
            if let Some(nk) = new_key {
                let new_eff = format!("raw:{addr_lower}\n{nk}");
                let _ = self.mark_e2ee_record_dirty(kind, &new_eff, false, now_ms);
                let _ = self.delete_e2ee_pending(&format!("{kind}:{new_eff}"));
            }
        }
    }

    /// Re-derives one batch of cached rows with the current sender rules and
    /// name decoding. The first batch also moves grouping rules to the decoded
    /// names, so they keep matching both repaired and newly arrived mail.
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
                rules_rekeyed: 0,
                account_ids: Vec::new(),
            });
        }
        let started = Instant::now();
        let tx = self.db.transaction()?;
        let rekeyed = if cursor.is_empty() {
            super::contacts::rekey_undecoded_sender_names(&tx)?
        } else {
            Vec::new()
        };
        let rules_rekeyed = rekeyed.len();
        type PageRow = (String, String, String, String, Option<String>, bool);
        let rows: Vec<PageRow> = {
            let mut statement = tx.prepare(PAGE_SQL)?;
            statement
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
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let Some(mut last) = rows.last().map(|row| row.0.clone()) else {
            tx.execute(
                "UPDATE category_backfill_state SET done = 1 WHERE id = 1",
                [],
            )?;
            tx.commit()?;
            self.mark_rekeyed_aggregations_e2ee_dirty(&rekeyed);
            return Ok(CategoryBackfillStep {
                finished: true,
                updated: 0,
                rules_rekeyed,
                account_ids: Vec::new(),
            });
        };
        let mut updated = 0usize;
        let mut account_ids = BTreeSet::new();
        for (id, account_id, from_address, current, in_reply_to, undecoded) in &rows {
            let mut changed = false;
            if current == "personal" {
                let in_reply_to_present = in_reply_to
                    .as_deref()
                    .is_some_and(|value| !value.trim().is_empty());
                let (derived, _) = classify_message(ClassificationInput {
                    from_address,
                    in_reply_to_present,
                    ..Default::default()
                });
                if !derived.is_personal() {
                    changed = tx.execute(
                        "UPDATE messages SET detected_category = ?1
                         WHERE id = ?2 AND detected_category = 'personal'",
                        params![derived.as_db_str(), id],
                    )? > 0;
                }
            }
            if *undecoded && repair_names(&tx, id)? {
                super::search_index::refresh_message(&tx, id)?;
                changed = true;
            }
            if changed {
                updated += 1;
                account_ids.insert(account_id.clone());
            }
            if *undecoded && started.elapsed() >= NAME_REPAIR_BUDGET {
                last.clone_from(id);
                break;
            }
        }
        tx.execute(
            "UPDATE category_backfill_state SET cursor = ?1 WHERE id = 1",
            [&last],
        )?;
        tx.commit()?;
        self.mark_rekeyed_aggregations_e2ee_dirty(&rekeyed);
        Ok(CategoryBackfillStep {
            finished: false,
            updated,
            rules_rekeyed,
            account_ids: account_ids.into_iter().collect(),
        })
    }
}
