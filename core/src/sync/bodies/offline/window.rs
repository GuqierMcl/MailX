//! Server reading-cache work is derived only when a backup slot is idle.
//! There is no queue to recover or folder-level pin request.
use super::*;
use crate::storage::{backup::scheduler, offline::NetworkScope};

#[derive(Default)]
pub(in crate::sync::bodies) struct WindowSlot {
    hints: std::collections::VecDeque<(String, String, String)>,
    // The slot is serial. Keep at most two suspect messages until a
    // success or a third distinct protocol error establishes an outage.
    source: String,
    protocol: Vec<String>,
}
impl WindowSlot {
    fn protocol_failure(&mut self, source: &str, id: &str) -> bool {
        if self.source != source {
            self.protocol.clear();
            self.source = source.to_owned();
        }
        if !self.protocol.iter().any(|v| v == id) {
            self.protocol.push(id.to_owned())
        }
        self.protocol.len() >= 3
    }
}

impl BodyManager {
    pub(crate) async fn reading_cache_status(
        &self,
        account: String,
    ) -> Result<OfflineFolderMetrics, AppError> {
        if !self.shared.managed_storage {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let snapshot = self.offline_runtime_snapshot(Some(&account));
        let cutoff = snapshot
            .effective_window(&account)
            .cutoff_rfc3339(chrono::Utc::now());
        self.spawn_read(move |service| {
            let mut total = OfflineFolderMetrics::default();
            if !service
                .storage()
                .account_backend(&account)?
                .capabilities
                .supports_on_demand_body
            {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            let Some(cutoff) = cutoff else {
                return Ok(total);
            };
            let mut network = NetworkScope::default();
            for spec in service.offline_window_folders(Some(&account), cutoff.as_deref())? {
                let mut metrics = service.offline_folder_metrics_scoped(&spec)?;
                let quarantine = snapshot.quarantined.get(&account);
                if let Some(entries) = quarantine {
                    for (id, (folder, _)) in entries {
                        if folder == &spec.folder_id
                            && service
                                .offline_pending_message_size_in(&spec, id)?
                                .is_some()
                        {
                            metrics.failed += 1;
                        }
                    }
                }
                network.count(
                    &service.storage().db,
                    &spec.folder_id,
                    spec.cutoff_after(),
                    &mut metrics,
                    |id| quarantine.is_some_and(|q| q.contains_key(id)),
                )?;
                total.done += metrics.done;
                total.total += metrics.total;
                total.failed += metrics.failed;
                total.bytes += metrics.bytes;
                total.estimated_bytes += metrics.estimated_bytes;
                total.network_requests += metrics.network_requests;
                total.fetch_positions += metrics.fetch_positions;
                total.unknown_size_requests += metrics.unknown_size_requests;
                total.failure_reasons.extend(metrics.failure_reasons);
            }
            Ok(total)
        })
        .await
    }

    pub(crate) async fn step_window(
        &self,
        mut stop: watch::Receiver<bool>,
    ) -> Result<bool, AppError> {
        if !self.shared.managed_storage || *stop.borrow() {
            return Ok(false);
        }
        let Ok(mut slot) = self.shared.window_slot.try_lock() else {
            return Ok(false);
        };
        let snapshot = self.offline_runtime_snapshot(None);
        if !snapshot.global_window.is_enabled()
            && !snapshot.account_windows.values().any(|w| w.is_enabled())
        {
            return Ok(false);
        }
        // Keep up to one page of ids as a scan hint only. Every pick must
        // still pass the current source, window, suspension and message checks.
        let mut pending = std::mem::take(&mut slot.hints);
        let (next, rest) = self
            .spawn_read(move |service| {
                let db = &service.storage().db;
                if scheduler::writes_paused(db)? {
                    return Ok((None, Default::default()));
                }
                let mut stmt = db.prepare_cached(
                    "SELECT a.id,a.mailbox_source_id FROM accounts a WHERE NOT EXISTS (
                    SELECT 1 FROM mail_backup_items i INDEXED BY mail_backup_active_slot
                    CROSS JOIN mail_backup_runs r ON r.id=i.run_id
                    JOIN mail_backup_sources src ON src.id=r.source_id
                    WHERE i.state='working' AND src.account_id=a.id) ORDER BY a.id",
                )?;
                let rows =
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                let now = chrono::Utc::now();
                for row in rows {
                    let (account, source) = row?;
                    let Some(cutoff) = snapshot.effective_window(&account).cutoff_rfc3339(now)
                    else {
                        continue;
                    };
                    if scheduler::blocked(db, &account, &source)?.is_some() {
                        continue;
                    }
                    let skip = snapshot.quarantined.get(&account);
                    for spec in service.offline_window_folders(Some(&account), cutoff.as_deref())? {
                        if pending
                            .front()
                            .is_some_and(|(s, f, _)| s == &source && f == &spec.folder_id)
                        {
                            while let Some((_, _, id)) = pending.pop_front() {
                                if !skip.is_some_and(|q| q.contains_key(&id))
                                    && service
                                        .offline_pending_message_size_in(&spec, &id)?
                                        .is_some()
                                {
                                    return Ok((Some((account, source, spec, id)), pending));
                                }
                            }
                        }
                        let limit = 50 + skip.map_or(0, |q| q.len() as u32);
                        let mut ids = service
                            .offline_pending_candidates_scoped(&spec, limit)?
                            .into_iter()
                            .filter(|id| !skip.is_some_and(|q| q.contains_key(id)));
                        if let Some(id) = ids.next() {
                            let rest = ids
                                .take(49)
                                .map(|id| (source.clone(), spec.folder_id.clone(), id))
                                .collect();
                            return Ok((Some((account, source, spec, id)), rest));
                        }
                    }
                }
                Ok((None, Default::default()))
            })
            .await?;
        slot.hints = rest;
        let Some((account, source, spec, id)) = next else {
            return Ok(false);
        };
        if *stop.borrow() {
            return Ok(false);
        }
        let outcome = tokio::select! {biased;
            _=stop.changed()=>None,
            result=self.offline_download_one(&account,&spec,&id)=>Some(result),
        };
        match outcome {
            None => {
                self.abort_unshared_flight(id).await;
                return Ok(false);
            }
            Some(OfflineDownloadOutcome::Transient(code, revision)) => {
                if code == BodyFailureCode::Protocol {
                    if !slot.protocol_failure(&source, &id)
                        && self.record_offline_quarantined(&account, &spec.folder_id, &id, code)
                    {
                        return Ok(true);
                    }
                    // A3 already exhausted the per-download retries. A real
                    // provider outage should not quarantine the whole folder.
                    for message in slot.protocol.drain(..) {
                        clear_offline_quarantined_for_message(&self.shared, &account, &message);
                    }
                } else {
                    slot.protocol.clear();
                }
                let service = self.shared.service.upgrade().ok_or_else(internal)?;
                self.runtime
                    .spawn_blocking(move || -> Result<(), AppError> {
                        let s = crate::accounts::lock_service(&service);
                        scheduler::record_window_failure(
                            &s.storage().db,
                            &account,
                            &source,
                            code,
                            revision,
                        )
                    })
                    .await
                    .map_err(|_| internal())??;
            }
            Some(OfflineDownloadOutcome::Quarantined(code)) => {
                return Ok(self.record_offline_quarantined(&account, &spec.folder_id, &id, code));
            }
            Some(OfflineDownloadOutcome::Skipped) => return Ok(!slot.hints.is_empty()),
            Some(OfflineDownloadOutcome::Preempted) => {
                return Ok(false);
            }
            Some(OfflineDownloadOutcome::Permanent | OfflineDownloadOutcome::Ready) => {
                slot.protocol.clear()
            }
        }
        Ok(true)
    }
}

#[test]
fn fix3_distinguish_protocol_outage_from_one_message() {
    let mut slot = WindowSlot::default();
    for id in ["1", "1", "2"] {
        assert!(!slot.protocol_failure("a", id))
    }
    assert!(slot.protocol_failure("a", "3"));
    assert!(!slot.protocol_failure("b", "4"));
}
