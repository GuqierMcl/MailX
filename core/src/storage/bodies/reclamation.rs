//! Bounded recovery of content-addressed mail. Callers own the service writer.
//! The final check shares that lock with publication, and the file lock with
//! writes still preparing a durable reference. Never infer ownership by age.
use super::*;
use std::collections::HashSet;

const PAGE: usize = 128;

// Query only hashes in the current page, including files held by a frozen
// position before its worker has created an independent copy.
pub(in crate::storage) const OWNERS: &str = "SELECT h.value,
    EXISTS(SELECT 1 FROM message_bodies WHERE raw_sha256=h.value)
    OR EXISTS(SELECT 1 FROM draft_attachments WHERE blob_hash=h.value)
    OR EXISTS(SELECT 1 FROM signature_images WHERE blob_hash=h.value)
    OR EXISTS(SELECT 1 FROM template_files WHERE blob_hash=h.value)
    OR EXISTS(SELECT 1 FROM outbox WHERE snapshot_hash=h.value)
    OR EXISTS(SELECT 1 FROM accounts WHERE icon_blob_hash=h.value),
    EXISTS(SELECT 1 FROM blob_retirements WHERE raw_sha256=h.value AND retired_at>?2),
    EXISTS(SELECT 1 FROM mail_backup_copies WHERE raw_sha256=h.value)
    OR EXISTS(SELECT 1 FROM mail_backup_blob_holds WHERE raw_sha256=h.value)
    FROM json_each(?1) h";

pub(in crate::storage) const TICKETS: &str = "SELECT retired_at,raw_sha256,reason
    FROM blob_retirements INDEXED BY blob_retirements_by_time
    WHERE (retired_at,raw_sha256,reason)>(?1,?2,?3) AND retired_at<=?4
    ORDER BY retired_at,raw_sha256,reason LIMIT ?5";

#[derive(Default)]
struct References {
    live: HashSet<String>,
    backup: HashSet<String>,
    deferred: HashSet<String>,
}

fn references(db: &Connection, hashes: &[String], cutoff: &str) -> Result<References, AppError> {
    let mut result = References::default();
    if hashes.is_empty() {
        return Ok(result);
    }
    let mut stmt = db.prepare_cached(OWNERS)?;
    let mut rows = stmt.query(params![encode(&hashes)?, cutoff])?;
    while let Some(row) = rows.next()? {
        let backup = row.get::<_, bool>(3)?;
        if backup {
            result.backup.insert(row.get(0)?);
        }
        if backup || row.get::<_, bool>(1)? {
            result.live.insert(row.get(0)?);
        } else if row.get::<_, bool>(2)? {
            result.deferred.insert(row.get(0)?);
        }
    }
    Ok(result)
}

/// Attribute a removal only to the batch that gave up the last reference.
/// Publication may reclaim ownership before physical retirement.
pub(in crate::storage) fn track_release(
    db: &Connection,
    hash: String,
    batch: &str,
) -> Result<(), AppError> {
    if references(db, std::slice::from_ref(&hash), "9999")?
        .live
        .is_empty()
    {
        db.prepare_cached(
            "INSERT OR REPLACE INTO mail_backup_reclaims(raw_sha256,batch_id) VALUES(?1,?2)",
        )?
        .execute(params![hash, batch])?;
    }
    Ok(())
}

#[derive(Default)]
struct Retired {
    settled: usize,
    freed: u64,
    files: usize,
    more: bool,
}

impl Storage {
    /// Missing files settle retirement records but release no bytes.
    pub(crate) fn prune_retired_blob_stats(
        &mut self,
        min_age_secs: i64,
        limit: usize,
    ) -> Result<(usize, u64), AppError> {
        let Some(cutoff) = TimeDelta::try_seconds(min_age_secs.max(0))
            .and_then(|age| Utc::now().checked_sub_signed(age))
        else {
            return Ok((0, 0));
        };
        let result = self.retire_page(cutoff, limit.min(PAGE), false)?;
        Ok((result.settled, result.freed))
    }

    fn retire_page(
        &mut self,
        cutoff: chrono::DateTime<Utc>,
        limit: usize,
        startup: bool,
    ) -> Result<Retired, AppError> {
        if limit == 0 {
            return Ok(Retired::default());
        }
        let until = if startup {
            "9999".into()
        } else {
            cutoff.to_rfc3339_opts(SecondsFormat::Millis, true)
        };
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let cursor: Option<(String, String, String)> = tx
            .query_row(
                "SELECT retired_at,raw_sha256,reason FROM blob_retirement_cursor WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let had_cursor = cursor.is_some();
        let (time, hash, reason) = cursor.unwrap_or_default();
        let mut tickets = tx
            .prepare_cached(TICKETS)?
            .query_map(
                params![time, hash, reason, until, (limit + 1) as i64],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = tickets.len() > limit;
        tickets.truncate(limit);
        let mut hashes: Vec<_> = tickets
            .iter()
            .filter(|(_, h, _)| valid_hash(h))
            .map(|(_, h, _)| h.clone())
            .collect();
        hashes.sort_unstable();
        hashes.dedup();
        let refs = references(&tx, &hashes, &until)?;
        hashes.retain(|h| !refs.live.contains(h) && !refs.deferred.contains(h));
        let removed = if hashes.is_empty() {
            Vec::new()
        } else {
            self.blobs.remove_retired_batch(&hashes, cutoff.into())?
        };
        let mut files = 0;
        let mut freed = 0u64;
        let settled = removed.len();
        let mut finished = HashSet::new();
        for (hash, bytes) in removed {
            if let Some(size) = bytes {
                files += 1;
                freed = freed.saturating_add(size);
                tx.prepare_cached("UPDATE mail_backup_cleanups SET released_bytes=released_bytes+?2 WHERE id=(SELECT batch_id FROM mail_backup_reclaims WHERE raw_sha256=?1)")?.execute(params![hash,size as i64])?;
            }
            finished.insert(hash);
        }
        if !finished.is_empty() || !refs.live.is_empty() {
            let release = finished.iter().chain(&refs.live).collect::<Vec<_>>();
            tx.execute("DELETE FROM mail_backup_reclaims WHERE raw_sha256 IN (SELECT value FROM json_each(?1))",[encode(&release)?])?;
        }
        // At startup an existing durable owner is conclusive. Its eventual
        // release issues a fresh ticket. Never consume an unvisited ticket.
        if startup {
            finished.extend(refs.live);
        } else {
            // Both copies and frozen holds issue a new ticket on release
            // (0095). Other runtime owners may still be preparing a write.
            finished.extend(refs.backup);
        }
        if !finished.is_empty() {
            let mut delete = tx.prepare_cached(
                "DELETE FROM blob_retirements WHERE raw_sha256=?1 AND reason=?2 AND retired_at=?3",
            )?;
            for (time, hash, reason) in &tickets {
                if finished.contains(hash) {
                    delete.execute(params![hash, reason, time])?;
                }
            }
        }
        if let Some((time, hash, reason)) = tickets.last().filter(|_| more) {
            tx.execute(
                "INSERT OR REPLACE INTO blob_retirement_cursor VALUES(1,?1,?2,?3)",
                params![time, hash, reason],
            )?;
        } else if had_cursor {
            tx.execute("DELETE FROM blob_retirement_cursor WHERE id=1", [])?;
        }
        tx.commit()?;
        Ok(Retired {
            settled,
            freed,
            files,
            more,
        })
    }
}

/// Resume a partially visited directory without rescanning its prefix on
/// every batch. After a restart, a fresh pass rechecks files against the DB.
struct Walk {
    root: fs::ReadDir,
    child: Option<(String, fs::ReadDir)>,
}

impl Walk {
    fn open(path: &Path) -> Result<Self, AppError> {
        check_directory(path)?;
        Ok(Self {
            root: fs::read_dir(path).map_err(|_| storage_error())?,
            child: None,
        })
    }

    fn page(
        &mut self,
        day: Option<chrono::NaiveDate>,
        budget: &mut usize,
        files: &mut Vec<PathBuf>,
    ) -> Result<bool, AppError> {
        while *budget > 0 {
            *budget -= 1;
            let (entry, parent) = if let Some((parent, items)) = &mut self.child {
                let Some(entry) = items.next() else {
                    self.child = None;
                    continue;
                };
                (entry, Some(parent.as_str()))
            } else {
                let Some(entry) = self.root.next() else {
                    return Ok(true);
                };
                (entry, None)
            };
            let entry = entry.map_err(|_| storage_error())?;
            let kind = entry.file_type().map_err(|_| storage_error())?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if kind.is_dir() && parent.is_none() {
                let visit = match day {
                    Some(today) => parse_quarantine_date(&name).is_some_and(|date| {
                        today.signed_duration_since(date).num_days()
                            >= ORPHAN_QUARANTINE_RETENTION_DAYS
                    }),
                    None => valid_shard(&name),
                };
                if visit {
                    self.child = Some((
                        name,
                        fs::read_dir(entry.path()).map_err(|_| storage_error())?,
                    ));
                }
            } else if kind.is_file()
                && ((day.is_none() && owned_temporary(&name))
                    || (valid_hash(&name)
                        && parent.is_some_and(|p| day.is_some() || name.starts_with(p))))
            {
                files.push(entry.path());
            }
        }
        Ok(false)
    }
}

pub(in crate::storage) struct Recovery {
    shards: Option<Walk>,
    quarantine: Option<Walk>,
    cutoff: SystemTime,
    today: chrono::NaiveDate,
    populated: bool,
    more_tickets: bool,
}

impl Recovery {
    fn new(root: &Path, today: chrono::NaiveDate, populated: bool) -> Result<Self, AppError> {
        Ok(Self {
            shards: Some(Walk::open(root)?),
            quarantine: None,
            cutoff: SystemTime::now(),
            today,
            populated,
            more_tickets: false,
        })
    }

    fn pending(&self) -> bool {
        self.shards.is_some() || self.quarantine.is_some() || self.more_tickets
    }

    fn page(
        &mut self,
        store: &BlobStore,
        lookup: impl FnOnce(&[String]) -> Result<References, AppError>,
    ) -> Result<BlobRecoveryReport, AppError> {
        let _files = store.files.lock().map_err(|_| storage_error())?;
        let root = store.root.as_path();
        check_directory(root)?;
        let orphans = root.join("orphans");
        let mut budget = PAGE;
        let mut files = Vec::new();
        if let Some(walk) = &mut self.shards {
            let done = walk.page(None, &mut budget, &mut files)?;
            self.populated |= files.iter().any(|p| {
                p.file_name()
                    .and_then(|v| v.to_str())
                    .is_some_and(valid_hash)
            });
            if done {
                self.shards = None;
                if self.populated && fs::symlink_metadata(&orphans).is_ok_and(|m| m.is_dir()) {
                    self.quarantine = Some(Walk::open(&orphans)?);
                }
            }
        }
        if let Some(walk) = &mut self.quarantine {
            check_directory(&orphans)?;
            if walk.page(Some(self.today), &mut budget, &mut files)? {
                self.quarantine = None;
            }
        }
        let hashes = files
            .iter()
            .filter_map(|p| {
                p.file_name()?
                    .to_str()
                    .filter(|s| valid_hash(s))
                    .map(String::from)
            })
            .collect::<Vec<_>>();
        let refs = lookup(&hashes)?;
        let mut report = BlobRecoveryReport::default();
        let mut changed = BTreeSet::new();
        for path in files {
            let parent = path.parent().ok_or_else(storage_error)?;
            let hash = path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(storage_error)?;
            if refs.live.contains(hash) || refs.deferred.contains(hash) {
                continue;
            }
            check_directory(parent)?;
            let meta = match fs::symlink_metadata(&path) {
                Ok(m) if m.is_file() => m,
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(storage_error()),
            };
            // A producer may have refreshed or replaced this file after the
            // scan started. It must be allowed to finish publication first.
            if path.starts_with(&orphans) {
                fs::remove_file(&path).map_err(|_| storage_error())?;
                report.pruned_quarantine_files += 1;
            } else if !meta.modified().is_ok_and(|m| m <= self.cutoff) {
                continue;
            } else if owned_temporary(hash) {
                fs::remove_file(&path).map_err(|_| storage_error())?;
                report.removed_temporaries += 1;
            } else {
                create_directory(&orphans)?;
                let day = orphans.join(self.today.format("%Y%m%d").to_string());
                create_directory(&day)?;
                let destination = day.join(hash);
                match fs::symlink_metadata(&destination) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Ok(_) => continue,
                    Err(_) => return Err(storage_error()),
                }
                fs::rename(&path, destination).map_err(|_| storage_error())?;
                changed.insert(day);
                changed.insert(orphans.clone());
                changed.insert(root.to_owned());
                report.quarantined_orphans += 1;
            }
            changed.insert(parent.to_owned());
        }
        for directory in changed.iter().rev() {
            sync_directory(directory)?;
        }
        Ok(report)
    }
}

impl Storage {
    pub(crate) fn recover_blobs_at(
        &mut self,
        now: chrono::DateTime<Utc>,
    ) -> Result<BlobRecoveryReport, AppError> {
        let populated: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_bodies)
            OR EXISTS(SELECT 1 FROM draft_attachments) OR EXISTS(SELECT 1 FROM signature_images)
            OR EXISTS(SELECT 1 FROM template_files) OR EXISTS(SELECT 1 FROM outbox WHERE snapshot_hash IS NOT NULL)
            OR EXISTS(SELECT 1 FROM accounts WHERE icon_blob_hash IS NOT NULL)
            OR EXISTS(SELECT 1 FROM mail_backup_copies) OR EXISTS(SELECT 1 FROM mail_backup_blob_holds)
            OR EXISTS(SELECT 1 FROM blob_retirements)",
            [], |r|r.get(0),
        )?;
        let mut recovery = Recovery::new(&self.blobs.root, now.date_naive(), populated)?;
        let retired = self.retire_page(Utc::now(), PAGE, true)?;
        recovery.more_tickets = retired.more;
        self.blob_recovery = Some(recovery);
        let mut report = self.recovery_page()?;
        report.removed_retired = retired.files;
        Ok(report)
    }

    fn recovery_page(&mut self) -> Result<BlobRecoveryReport, AppError> {
        let Some(recovery) = &mut self.blob_recovery else {
            return Ok(BlobRecoveryReport::default());
        };
        let report = recovery.page(&self.blobs, |hashes| references(&self.db, hashes, ""))?;
        if !recovery.pending() {
            self.blob_recovery = None;
        }
        if report.quarantined_orphans > 0 {
            let event = crate::diagnostics::DiagnosticEvent::OrphanBlobsQuarantined {
                count: report.quarantined_orphans,
            };
            if let Some(sink) = self.diagnostics.get() {
                sink(event)
            } else {
                self.startup_diagnostics.push(event)
            }
        }
        Ok(report)
    }

    /// Shared maintenance yields the writer between pages. Once the
    /// backlog is gone it goes back to the normal idle interval.
    pub(crate) fn maintain_blobs(&mut self, periodic: bool) -> Result<bool, AppError> {
        if periodic || self.blob_recovery.as_ref().is_some_and(|r| r.more_tickets) {
            let result = self.retire_page(Utc::now() - TimeDelta::seconds(300), PAGE, false)?;
            if let Some(recovery) = &mut self.blob_recovery {
                recovery.more_tickets = result.more;
            } else if result.more {
                self.blob_recovery = Some(Recovery {
                    shards: None,
                    quarantine: None,
                    more_tickets: true,
                    cutoff: SystemTime::now(),
                    populated: true,
                    today: Utc::now().date_naive(),
                });
            }
        }
        self.recovery_page()?;
        Ok(self.blob_recovery.is_some())
    }
}

#[cfg(test)]
impl BlobStore {
    pub(crate) fn cleanup(&self, referenced: &HashSet<String>) -> Result<usize, AppError> {
        let mut recovery = Recovery::new(&self.root, Utc::now().date_naive(), true)?;
        let mut total = 0;
        while recovery.pending() {
            let report = recovery.page(self, |_| {
                Ok(References {
                    live: referenced.clone(),
                    ..Default::default()
                })
            })?;
            total += report.removed_temporaries + report.quarantined_orphans;
        }
        Ok(total)
    }
}
