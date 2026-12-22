//! Folder `.mbox` streaming export and whole-folder backup into the local
//! container, with complete-body backfill, progress reporting, and cancellation.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::sync::watch;

use super::MailxCore;
use super::local_files::{append_mboxrd_entry, safe_mbox_filename};
use crate::accounts::validate_uuid;
use crate::error::{AppError, ErrorCode};
use crate::events::{CoreEvent, MailChangeSource, MailStateChangeKind, MailStateChanged};
use crate::mail::{
    BodyFailureCode, FolderBackupOutcome, FolderBackupStatus, FolderExportOutcome,
    FolderExportStatus, FolderTransferKind, FolderTransferPhase, FolderTransferProgress,
    OfflineFailureCount,
};
use crate::storage::bodies::StoredBlob;
use crate::storage::import_export::FolderExportCandidate;
use crate::sync::bodies::FullBodyFetchOutcome;

const BACKUP_BATCH_SIZE: usize = 50;
const MAX_CANCEL_TOMBSTONES: usize = 64;
#[cfg(not(test))]
const TRANSFER_EMIT_INTERVAL: Duration = Duration::from_millis(120);
#[cfg(test)]
const TRANSFER_EMIT_INTERVAL: Duration = Duration::ZERO;

#[derive(Default)]
struct RegistryState {
    active: HashMap<String, watch::Sender<bool>>,
    cancelled_before_start: VecDeque<String>,
}

/// Tracks active folder transfer jobs so any host caller can cancel an
/// in-flight export or backup by its canonical UUID job ID.
#[derive(Default)]
pub(super) struct FolderTransferRegistry {
    state: Mutex<RegistryState>,
}

struct JobGuard<'a> {
    registry: &'a FolderTransferRegistry,
    job_id: String,
    active: bool,
}

impl Drop for JobGuard<'_> {
    fn drop(&mut self) {
        if self.active
            && let Ok(mut state) = self.registry.state.lock()
        {
            state.active.remove(&self.job_id);
        }
    }
}

impl FolderTransferRegistry {
    fn register(&self, job_id: String) -> Result<(watch::Receiver<bool>, JobGuard<'_>), AppError> {
        let (tx, rx) = watch::channel(false);
        let mut guard = JobGuard {
            registry: self,
            job_id: job_id.clone(),
            active: false,
        };
        if let Ok(mut state) = self.state.lock() {
            if state.active.contains_key(&job_id) {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            if let Some(pos) = state
                .cancelled_before_start
                .iter()
                .position(|id| id == &job_id)
            {
                state.cancelled_before_start.remove(pos);
                let _ = tx.send(true);
            } else {
                state.active.insert(job_id, tx);
                guard.active = true;
            }
        }
        Ok((rx, guard))
    }

    fn cancel(&self, job_id: &str) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if let Some(tx) = state.active.get(job_id) {
            let _ = tx.send(true);
            return true;
        }
        if !state.cancelled_before_start.iter().any(|id| id == job_id) {
            while state.cancelled_before_start.len() >= MAX_CANCEL_TOMBSTONES {
                state.cancelled_before_start.pop_front();
            }
            state.cancelled_before_start.push_back(job_id.to_owned());
        }
        false
    }

    fn consume_cancel_tombstone(&self, job_id: &str) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if let Some(pos) = state
            .cancelled_before_start
            .iter()
            .position(|id| id == job_id)
        {
            state.cancelled_before_start.remove(pos);
            return true;
        }
        state.active.get(job_id).is_some_and(|tx| *tx.borrow())
    }
}

fn failure_code_sort_key(code: BodyFailureCode) -> &'static str {
    code.as_db_str()
}

fn record_failure(
    counts: &mut BTreeMap<&'static str, (BodyFailureCode, u32)>,
    code: BodyFailureCode,
) {
    counts
        .entry(failure_code_sort_key(code))
        .and_modify(|(_, count)| *count = count.saturating_add(1))
        .or_insert((code, 1));
}

fn finish_failure_reasons(
    counts: BTreeMap<&'static str, (BodyFailureCode, u32)>,
) -> Vec<OfflineFailureCount> {
    counts
        .into_values()
        .map(|(code, count)| OfflineFailureCount { code, count })
        .collect()
}

fn map_transient_body_error(code: BodyFailureCode) -> AppError {
    let error_code = match code {
        BodyFailureCode::Authentication => ErrorCode::Authentication,
        BodyFailureCode::ProviderPolicy => ErrorCode::ProviderPolicy,
        BodyFailureCode::Network => ErrorCode::Network,
        BodyFailureCode::Storage => ErrorCode::StorageUnavailable,
        BodyFailureCode::Protocol
        | BodyFailureCode::TooLarge
        | BodyFailureCode::Corrupt
        | BodyFailureCode::Parse
        | BodyFailureCode::Stale => ErrorCode::Protocol,
    };
    AppError::new(error_code)
}

fn permanent_skip_code(
    row: &FolderExportCandidate,
    can_fetch_remote: bool,
) -> Option<BodyFailureCode> {
    if row.body_state == "ready" && !row.is_partial && row.blob.is_some() {
        return None;
    }
    if row.body_state == "failed"
        && let Some(raw) = row.body_failure.as_deref()
        && let Some(code) = BodyFailureCode::from_db_str(raw)
        && !code.is_retryable()
    {
        return Some(code);
    }
    if row.sync_link_state == "local_only" {
        return Some(BodyFailureCode::Corrupt);
    }
    if row.sync_link_state != "linked" || !can_fetch_remote {
        return Some(BodyFailureCode::Stale);
    }
    None
}

fn normalize_job_id(job_id: Option<&str>) -> Result<String, AppError> {
    match job_id {
        Some(raw) => {
            validate_uuid(raw, "jobId")?;
            Ok(raw.to_owned())
        }
        None => Ok(uuid::Uuid::new_v4().to_string()),
    }
}

struct TransferEmitter<'a> {
    core: &'a MailxCore,
    job_id: &'a str,
    folder_id: &'a str,
    kind: FolderTransferKind,
    total: u32,
    last_emit: Option<Instant>,
}

impl<'a> TransferEmitter<'a> {
    fn emit_now(&mut self, phase: FolderTransferPhase, done: u32, skipped: u32, bytes: u64) {
        self.last_emit = Some(Instant::now());
        self.core
            .events
            .emit(&CoreEvent::FolderTransfer(FolderTransferProgress {
                job_id: self.job_id.to_owned(),
                folder_id: self.folder_id.to_owned(),
                kind: self.kind,
                phase,
                done,
                total: self.total,
                skipped,
                bytes,
            }));
    }

    fn emit_throttled(&mut self, phase: FolderTransferPhase, done: u32, skipped: u32, bytes: u64) {
        if self
            .last_emit
            .is_some_and(|last| last.elapsed() < TRANSFER_EMIT_INTERVAL)
        {
            return;
        }
        self.emit_now(phase, done, skipped, bytes);
    }
}

enum CachedBlobRead {
    Bytes(Vec<u8>),
    Stale,
}

impl MailxCore {
    async fn run_transfer_blocking<T, F>(&self, op: F) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(&MailxCore) -> Result<T, AppError> + Send + 'static,
    {
        let core = self.clone();
        tokio::task::spawn_blocking(move || op(&core))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// Requests cancellation of an in-flight folder export or backup job.
    /// Safe to call before the job registers its watcher or after it finishes.
    pub fn cancel_folder_transfer(&self, job_id: &str) -> Result<bool, AppError> {
        validate_uuid(job_id, "jobId")?;
        Ok(self.folder_transfers.cancel(job_id))
    }

    /// Checks whether `job_id` was already cancelled before starting and
    /// consumes its pre-start tombstone if present.
    pub fn consume_folder_transfer_cancel(&self, job_id: &str) -> bool {
        self.folder_transfers.consume_cancel_tombstone(job_id)
    }

    /// Emits a terminal `FolderTransferProgress` event (used by desktop host
    /// after atomic `.part` commit completes or fails).
    pub fn emit_folder_export_final(
        &self,
        job_id: &str,
        folder_id: &str,
        phase: FolderTransferPhase,
        outcome: &FolderExportOutcome,
    ) {
        self.events
            .emit(&CoreEvent::FolderTransfer(FolderTransferProgress {
                job_id: job_id.to_owned(),
                folder_id: folder_id.to_owned(),
                kind: FolderTransferKind::Export,
                phase,
                done: outcome.exported_count,
                total: outcome.total_count,
                skipped: outcome.skipped_count,
                bytes: outcome.bytes_written,
            }));
    }

    /// Ensures every fetchable message in a folder (local or remote) has a
    /// complete RFC 5322 body cached locally, emitting progress events.
    /// Used by the shared `host-rpc` `folders_export_mbox` path on web/mobile
    /// hosts before streaming `/api/v1/folders/{id}/export`.
    pub async fn prepare_and_fetch_folder_export(
        &self,
        folder_id: &str,
        job_id: Option<&str>,
    ) -> Result<FolderExportOutcome, AppError> {
        self.run_folder_export(
            folder_id,
            job_id,
            FolderExportStatus::Ready,
            false,
            |_chunk| async { Ok(()) },
        )
        .await
    }

    /// Streams every complete message in a folder (local or remote) as mboxrd
    /// chunks into `write_chunk`, automatically fetching missing or partial
    /// bodies first via the shared `BodyManager` pipeline. Only one message is
    /// buffered in memory at a time.
    pub async fn export_folder_mbox_streaming<F, Fut>(
        &self,
        folder_id: &str,
        job_id: Option<&str>,
        write_chunk: F,
    ) -> Result<FolderExportOutcome, AppError>
    where
        F: FnMut(Vec<u8>) -> Fut,
        Fut: Future<Output = Result<(), AppError>>,
    {
        self.run_folder_export(
            folder_id,
            job_id,
            FolderExportStatus::Saved,
            false,
            write_chunk,
        )
        .await
    }

    /// Same as [`MailxCore::export_folder_mbox_streaming`], but defers the
    /// final `Complete` progress event so the host can emit it strictly after
    /// flushing and atomically renaming its temp file.
    pub async fn export_folder_mbox_streaming_deferred<F, Fut>(
        &self,
        folder_id: &str,
        job_id: Option<&str>,
        write_chunk: F,
    ) -> Result<FolderExportOutcome, AppError>
    where
        F: FnMut(Vec<u8>) -> Fut,
        Fut: Future<Output = Result<(), AppError>>,
    {
        self.run_folder_export(
            folder_id,
            job_id,
            FolderExportStatus::Saved,
            true,
            write_chunk,
        )
        .await
    }

    async fn fetch_full_cancellable(
        &self,
        message_id: String,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> Result<Option<FullBodyFetchOutcome>, AppError> {
        let result = {
            let fetch = self.bodies.fetch_full_outcome(message_id.clone());
            tokio::pin!(fetch);
            loop {
                if *cancel_rx.borrow() {
                    break None;
                }
                tokio::select! {
                    biased;
                    changed = cancel_rx.changed() => {
                        if changed.is_err() || *cancel_rx.borrow() {
                            break None;
                        }
                    }
                    outcome = &mut fetch => {
                        break Some(match outcome {
                            Ok(outcome) => Ok(outcome),
                            Err(err) if err.code == ErrorCode::NotFound => {
                                Ok(FullBodyFetchOutcome::PermanentFailure(BodyFailureCode::Stale))
                            }
                            Err(err) => Err(err),
                        });
                    }
                }
            }
        };
        if result.is_none() {
            // Our `watch::Receiver` is dropped above; abort the underlying
            // `ReadMode::Full` flight if no other waiter shares it so the
            // account semaphore is released immediately.
            self.bodies.abort_unshared_flight(message_id).await;
            return Ok(None);
        }
        result.unwrap().map(Some)
    }

    async fn read_export_blob_if_current(
        &self,
        message_id: String,
    ) -> Result<CachedBlobRead, AppError> {
        self.run_transfer_blocking(move |core| {
            let blob = {
                let service = core.read_accounts()?;
                match service.export_message_blob(&message_id) {
                    Ok(blob) => blob,
                    Err(err)
                        if matches!(err.code, ErrorCode::NotFound | ErrorCode::BodyNotCached) =>
                    {
                        return Ok(CachedBlobRead::Stale);
                    }
                    Err(err) => return Err(err),
                }
            };
            match core.read_accounts()?.read_export_blob(&blob) {
                Ok(raw) => Ok(CachedBlobRead::Bytes(raw)),
                Err(err) => {
                    let check = core
                        .read_accounts()
                        .and_then(|service| service.export_message_blob(&message_id));
                    if matches!(
                        check,
                        Err(ref e) if matches!(e.code, ErrorCode::NotFound | ErrorCode::BodyNotCached)
                    ) {
                        Ok(CachedBlobRead::Stale)
                    } else {
                        Err(err)
                    }
                }
            }
        })
        .await
    }

    async fn resolve_export_blob(
        &self,
        message_id: String,
    ) -> Result<Option<StoredBlob>, AppError> {
        self.run_transfer_blocking(move |core| {
            let service = core.read_accounts()?;
            match service.export_message_blob(&message_id) {
                Ok(blob) => Ok(Some(blob)),
                Err(err) if matches!(err.code, ErrorCode::NotFound | ErrorCode::BodyNotCached) => {
                    Ok(None)
                }
                Err(err) => Err(err),
            }
        })
        .await
    }

    async fn run_folder_export<F, Fut>(
        &self,
        folder_id: &str,
        job_id: Option<&str>,
        success_status: FolderExportStatus,
        defer_complete: bool,
        mut write_chunk: F,
    ) -> Result<FolderExportOutcome, AppError>
    where
        F: FnMut(Vec<u8>) -> Fut,
        Fut: Future<Output = Result<(), AppError>>,
    {
        let job_id = normalize_job_id(job_id)?;
        let (mut cancel_rx, _guard) = self.folder_transfers.register(job_id.clone())?;
        let folder_id_owned = folder_id.to_owned();
        let data = self
            .run_transfer_blocking(move |core| {
                core.read_accounts()?
                    .prepare_folder_export_data(&folder_id_owned)
            })
            .await?;
        let filename = safe_mbox_filename(&data.name);
        let total = u32::try_from(data.rows.len()).unwrap_or(u32::MAX);
        let mut emitter = TransferEmitter {
            core: self,
            job_id: &job_id,
            folder_id: &data.folder_id,
            kind: FolderTransferKind::Export,
            total,
            last_emit: None,
        };
        emitter.emit_now(FolderTransferPhase::Preparing, 0, 0, 0);

        let mut exported = 0u32;
        let mut skipped = 0u32;
        let mut bytes_written = 0u64;
        let mut reasons: BTreeMap<&'static str, (BodyFailureCode, u32)> = BTreeMap::new();
        let streaming_to_sink = success_status == FolderExportStatus::Saved;

        for row in &data.rows {
            if *cancel_rx.borrow() {
                emitter.emit_now(
                    FolderTransferPhase::Cancelled,
                    exported,
                    skipped,
                    bytes_written,
                );
                return Ok(FolderExportOutcome {
                    status: FolderExportStatus::Cancelled,
                    filename,
                    total_count: total,
                    exported_count: exported,
                    skipped_count: skipped,
                    bytes_written,
                    failure_reasons: finish_failure_reasons(reasons),
                });
            }

            let needs_fetch = !(row.body_state == "ready" && !row.is_partial && row.blob.is_some());
            if needs_fetch {
                if let Some(code) = permanent_skip_code(row, data.can_fetch_remote) {
                    skipped = skipped.saturating_add(1);
                    record_failure(&mut reasons, code);
                    emitter.emit_throttled(
                        FolderTransferPhase::Downloading,
                        exported,
                        skipped,
                        bytes_written,
                    );
                    continue;
                }
                emitter.emit_throttled(
                    FolderTransferPhase::Downloading,
                    exported,
                    skipped,
                    bytes_written,
                );
                match self
                    .fetch_full_cancellable(row.message_id.clone(), &mut cancel_rx)
                    .await
                {
                    Ok(None) => {
                        emitter.emit_now(
                            FolderTransferPhase::Cancelled,
                            exported,
                            skipped,
                            bytes_written,
                        );
                        return Ok(FolderExportOutcome {
                            status: FolderExportStatus::Cancelled,
                            filename,
                            total_count: total,
                            exported_count: exported,
                            skipped_count: skipped,
                            bytes_written,
                            failure_reasons: finish_failure_reasons(reasons),
                        });
                    }
                    Ok(Some(FullBodyFetchOutcome::Ready)) => {}
                    Ok(Some(FullBodyFetchOutcome::PermanentFailure(code))) => {
                        skipped = skipped.saturating_add(1);
                        record_failure(&mut reasons, code);
                        emitter.emit_throttled(
                            FolderTransferPhase::Downloading,
                            exported,
                            skipped,
                            bytes_written,
                        );
                        continue;
                    }
                    Ok(Some(FullBodyFetchOutcome::TransientFailure(code))) => {
                        emitter.emit_now(
                            FolderTransferPhase::Failed,
                            exported,
                            skipped,
                            bytes_written,
                        );
                        return Err(map_transient_body_error(code));
                    }
                    Err(err) => {
                        emitter.emit_now(
                            FolderTransferPhase::Failed,
                            exported,
                            skipped,
                            bytes_written,
                        );
                        return Err(err);
                    }
                }
            }

            if *cancel_rx.borrow() {
                emitter.emit_now(
                    FolderTransferPhase::Cancelled,
                    exported,
                    skipped,
                    bytes_written,
                );
                return Ok(FolderExportOutcome {
                    status: FolderExportStatus::Cancelled,
                    filename,
                    total_count: total,
                    exported_count: exported,
                    skipped_count: skipped,
                    bytes_written,
                    failure_reasons: finish_failure_reasons(reasons),
                });
            }

            if streaming_to_sink {
                let raw = match self
                    .read_export_blob_if_current(row.message_id.clone())
                    .await
                {
                    Ok(CachedBlobRead::Bytes(bytes)) => bytes,
                    Ok(CachedBlobRead::Stale) => {
                        skipped = skipped.saturating_add(1);
                        record_failure(&mut reasons, BodyFailureCode::Stale);
                        emitter.emit_throttled(
                            FolderTransferPhase::Writing,
                            exported,
                            skipped,
                            bytes_written,
                        );
                        continue;
                    }
                    Err(err) => {
                        emitter.emit_now(
                            FolderTransferPhase::Failed,
                            exported,
                            skipped,
                            bytes_written,
                        );
                        return Err(err);
                    }
                };
                let mut chunk = Vec::with_capacity(raw.len() + 96);
                append_mboxrd_entry(&mut chunk, &row.from_address, &row.received_at, &raw);
                drop(raw);
                let chunk_len = u64::try_from(chunk.len()).unwrap_or(0);
                if let Err(err) = write_chunk(chunk).await {
                    emitter.emit_now(
                        FolderTransferPhase::Failed,
                        exported,
                        skipped,
                        bytes_written,
                    );
                    return Err(err);
                }
                bytes_written = bytes_written.saturating_add(chunk_len);
                exported = exported.saturating_add(1);
                emitter.emit_throttled(
                    FolderTransferPhase::Writing,
                    exported,
                    skipped,
                    bytes_written,
                );
            } else {
                let blob = match self.resolve_export_blob(row.message_id.clone()).await {
                    Ok(Some(blob)) => blob,
                    Ok(None) => {
                        skipped = skipped.saturating_add(1);
                        record_failure(&mut reasons, BodyFailureCode::Stale);
                        continue;
                    }
                    Err(err) => {
                        emitter.emit_now(
                            FolderTransferPhase::Failed,
                            exported,
                            skipped,
                            bytes_written,
                        );
                        return Err(err);
                    }
                };
                bytes_written = bytes_written.saturating_add(blob.size);
                exported = exported.saturating_add(1);
                emitter.emit_throttled(
                    FolderTransferPhase::Downloading,
                    exported,
                    skipped,
                    bytes_written,
                );
            }
        }

        if !defer_complete {
            emitter.emit_now(
                FolderTransferPhase::Complete,
                exported,
                skipped,
                bytes_written,
            );
        }
        Ok(FolderExportOutcome {
            status: success_status,
            filename,
            total_count: total,
            exported_count: exported,
            skipped_count: skipped,
            bytes_written,
            failure_reasons: finish_failure_reasons(reasons),
        })
    }

    /// Backs up a remote folder into a newly created top-level local folder
    /// (handling duplicate names). Missing or partial bodies are fetched whole
    /// first; copies are committed in batches as `local_only` + `authoritative`
    /// reusing the source's raw MIME blob, leaving the originals untouched.
    pub async fn backup_folder_to_local(
        &self,
        folder_id: &str,
        job_id: Option<&str>,
    ) -> Result<FolderBackupOutcome, AppError> {
        let job_id = normalize_job_id(job_id)?;
        let (mut cancel_rx, _guard) = self.folder_transfers.register(job_id.clone())?;
        let folder_id_owned = folder_id.to_owned();
        let data = self
            .run_transfer_blocking(move |core| {
                core.read_accounts()?
                    .prepare_folder_backup_data(&folder_id_owned)
            })
            .await?;
        let total = u32::try_from(data.rows.len()).unwrap_or(u32::MAX);
        let mut emitter = TransferEmitter {
            core: self,
            job_id: &job_id,
            folder_id: &data.folder_id,
            kind: FolderTransferKind::Backup,
            total,
            last_emit: None,
        };
        emitter.emit_now(FolderTransferPhase::Preparing, 0, 0, 0);

        if *cancel_rx.borrow() {
            emitter.emit_now(FolderTransferPhase::Cancelled, 0, 0, 0);
            return Ok(FolderBackupOutcome {
                status: FolderBackupStatus::Cancelled,
                target_folder: None,
                total_count: total,
                backed_up_count: 0,
                skipped_count: 0,
                failure_reasons: Vec::new(),
            });
        }

        if data.rows.is_empty() {
            let name = data.name.clone();
            let target = self
                .run_transfer_blocking(move |core| {
                    core.accounts()?.create_backup_local_folder(&name)
                })
                .await?;
            self.sync.notify_folders_changed(&target.account_id, false);
            self.emit_folder_backup_mail_state(&target.account_id);
            emitter.emit_now(FolderTransferPhase::Complete, 0, 0, 0);
            return Ok(FolderBackupOutcome {
                status: FolderBackupStatus::Complete,
                target_folder: Some(target),
                total_count: 0,
                backed_up_count: 0,
                skipped_count: 0,
                failure_reasons: Vec::new(),
            });
        }

        let mut target_folder: Option<crate::mail::Folder> = None;
        let mut backed_up = 0u32;
        let mut skipped = 0u32;
        let mut reasons: BTreeMap<&'static str, (BodyFailureCode, u32)> = BTreeMap::new();

        for batch in data.rows.chunks(BACKUP_BATCH_SIZE) {
            let mut ready_ids: Vec<String> = Vec::with_capacity(batch.len());
            for row in batch {
                if *cancel_rx.borrow() {
                    if let Some(target) = target_folder.as_ref() {
                        self.sync.notify_folders_changed(&target.account_id, false);
                        self.emit_folder_backup_mail_state(&target.account_id);
                    }
                    emitter.emit_now(FolderTransferPhase::Cancelled, backed_up, skipped, 0);
                    return Ok(FolderBackupOutcome {
                        status: FolderBackupStatus::Cancelled,
                        target_folder,
                        total_count: total,
                        backed_up_count: backed_up,
                        skipped_count: skipped,
                        failure_reasons: finish_failure_reasons(reasons),
                    });
                }

                if row.body_state == "ready" && !row.is_partial && row.blob.is_some() {
                    ready_ids.push(row.message_id.clone());
                    continue;
                }
                if let Some(code) = permanent_skip_code(row, data.can_fetch_remote) {
                    skipped = skipped.saturating_add(1);
                    record_failure(&mut reasons, code);
                    emitter.emit_throttled(FolderTransferPhase::Downloading, backed_up, skipped, 0);
                    continue;
                }
                emitter.emit_throttled(FolderTransferPhase::Downloading, backed_up, skipped, 0);
                match self
                    .fetch_full_cancellable(row.message_id.clone(), &mut cancel_rx)
                    .await
                {
                    Ok(None) => {
                        if let Some(target) = target_folder.as_ref() {
                            self.sync.notify_folders_changed(&target.account_id, false);
                            self.emit_folder_backup_mail_state(&target.account_id);
                        }
                        emitter.emit_now(FolderTransferPhase::Cancelled, backed_up, skipped, 0);
                        return Ok(FolderBackupOutcome {
                            status: FolderBackupStatus::Cancelled,
                            target_folder,
                            total_count: total,
                            backed_up_count: backed_up,
                            skipped_count: skipped,
                            failure_reasons: finish_failure_reasons(reasons),
                        });
                    }
                    Ok(Some(FullBodyFetchOutcome::Ready)) => {
                        ready_ids.push(row.message_id.clone());
                    }
                    Ok(Some(FullBodyFetchOutcome::PermanentFailure(code))) => {
                        skipped = skipped.saturating_add(1);
                        record_failure(&mut reasons, code);
                        emitter.emit_throttled(
                            FolderTransferPhase::Downloading,
                            backed_up,
                            skipped,
                            0,
                        );
                    }
                    Ok(Some(FullBodyFetchOutcome::TransientFailure(code))) => {
                        if let Some(target) = target_folder.as_ref() {
                            self.sync.notify_folders_changed(&target.account_id, false);
                            self.emit_folder_backup_mail_state(&target.account_id);
                        }
                        emitter.emit_now(FolderTransferPhase::Failed, backed_up, skipped, 0);
                        return Err(map_transient_body_error(code));
                    }
                    Err(err) => {
                        if let Some(target) = target_folder.as_ref() {
                            self.sync.notify_folders_changed(&target.account_id, false);
                            self.emit_folder_backup_mail_state(&target.account_id);
                        }
                        emitter.emit_now(FolderTransferPhase::Failed, backed_up, skipped, 0);
                        return Err(err);
                    }
                }
            }

            if *cancel_rx.borrow() {
                if let Some(target) = target_folder.as_ref() {
                    self.sync.notify_folders_changed(&target.account_id, false);
                    self.emit_folder_backup_mail_state(&target.account_id);
                }
                emitter.emit_now(FolderTransferPhase::Cancelled, backed_up, skipped, 0);
                return Ok(FolderBackupOutcome {
                    status: FolderBackupStatus::Cancelled,
                    target_folder,
                    total_count: total,
                    backed_up_count: backed_up,
                    skipped_count: skipped,
                    failure_reasons: finish_failure_reasons(reasons),
                });
            }

            if ready_ids.is_empty() {
                continue;
            }

            let target = match target_folder.as_ref() {
                Some(existing) => existing.clone(),
                None => {
                    let name = data.name.clone();
                    let created = self
                        .run_transfer_blocking(move |core| {
                            core.accounts()?.create_backup_local_folder(&name)
                        })
                        .await?;
                    target_folder = Some(created.clone());
                    created
                }
            };
            emitter.emit_throttled(FolderTransferPhase::Writing, backed_up, skipped, 0);
            let target_id = target.id.clone();
            let (copied, batch_skips) = match self
                .run_transfer_blocking(move |core| {
                    core.accounts()?
                        .copy_messages_batch_to_local(&target_id, &ready_ids)
                })
                .await
            {
                Ok(result) => result,
                Err(err) => {
                    self.sync.notify_folders_changed(&target.account_id, false);
                    self.emit_folder_backup_mail_state(&target.account_id);
                    emitter.emit_now(FolderTransferPhase::Failed, backed_up, skipped, 0);
                    return Err(err);
                }
            };
            backed_up = backed_up.saturating_add(copied);
            for code in batch_skips {
                skipped = skipped.saturating_add(1);
                record_failure(&mut reasons, code);
            }
            emitter.emit_throttled(FolderTransferPhase::Writing, backed_up, skipped, 0);
        }

        let target = match target_folder {
            Some(existing) => existing,
            None => {
                let name = data.name.clone();
                self.run_transfer_blocking(move |core| {
                    core.accounts()?.create_backup_local_folder(&name)
                })
                .await?
            }
        };
        let target_account_id = target.account_id.clone();
        let target_id = target.id.clone();
        let refreshed_target = self
            .run_transfer_blocking(move |core| {
                Ok(core
                    .read_accounts()?
                    .mail_folders(&target_account_id)?
                    .into_iter()
                    .find(|folder| folder.id == target_id))
            })
            .await?
            .unwrap_or(target);
        self.sync
            .notify_folders_changed(&refreshed_target.account_id, false);
        self.emit_folder_backup_mail_state(&refreshed_target.account_id);
        emitter.emit_now(FolderTransferPhase::Complete, backed_up, skipped, 0);
        Ok(FolderBackupOutcome {
            status: FolderBackupStatus::Complete,
            target_folder: Some(refreshed_target),
            total_count: total,
            backed_up_count: backed_up,
            skipped_count: skipped,
            failure_reasons: finish_failure_reasons(reasons),
        })
    }

    fn emit_folder_backup_mail_state(&self, account_id: &str) {
        self.events
            .emit(&CoreEvent::MailStateChanged(MailStateChanged {
                account_ids: vec![account_id.to_owned()],
                email_ids: Vec::new(),
                source: MailChangeSource::User,
                kind: MailStateChangeKind::Flags,
                changed_count: 1,
                undo_token: None,
            }));
    }
}

#[cfg(test)]
mod tests;
