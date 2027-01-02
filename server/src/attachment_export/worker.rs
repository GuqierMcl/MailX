//! One consumer per instance. Only a short DB transaction spans each state change.
mod cancellation;
mod reuse;
mod schedule;
use super::{
    jobs::{self, Input},
    locations::Location,
    storage::{Pending, Writing},
    *,
};
use crate::instance_runtime::InstanceRuntime;
use cancellation::Interrupt;
use directory::OpenDir;
use mailx_core::{AppError, AttachmentSink, ErrorCode};
use rusqlite::{OptionalExtension, params};
use schedule::Next;
use sha2::Digest;
use std::{
    io::Write,
    os::unix::fs::MetadataExt,
    pin::Pin,
    sync::{
        Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex, Notify};

#[derive(Default)]
pub(super) struct Worker {
    pub wake: Notify,
    // Wait for the batch to release its runtime and instance database, including
    // the gaps between files when other operations may take the exclusive lock.
    batch: Arc<Mutex<()>>,
    pub exclusive: Arc<Mutex<()>>,
    // Cleanup must keep its eligibility stable across NAS I/O. Ordinary exports
    // must still allow cancellation and unrelated settings edits.
    pub cleanup: Arc<tokio::sync::RwLock<()>>,
    cancellations: AtomicU64,
    stop: AtomicBool,
}
impl Service {
    pub(crate) fn start(&self, state: Weak<AppState>) {
        if !self.available
            || self.config.export_dir.is_none()
            || tokio::runtime::Handle::try_current().is_err()
        {
            return;
        }
        let worker = self.worker.clone();
        tokio::spawn(async move {
            let mut retry = None;
            loop {
                // Notify keeps a permit if a job arrived as the previous batch ended.
                if let Some(delay) = retry {
                    let _ = tokio::time::timeout(delay, worker.wake.notified()).await;
                } else {
                    worker.wake.notified().await;
                }
                let batch = worker.batch.clone().lock_owned().await;
                if worker.stop.load(Ordering::Acquire) {
                    break;
                }
                let Some(app) = state.upgrade() else { break };
                let service = app.exports.clone();
                let runtime = app.ready_runtime();
                drop(app);
                // Core awaits its own blocking work while streaming. Run the
                // synchronous sink on a dedicated thread, never in that pool.
                let (send, done) = tokio::sync::oneshot::channel();
                let handle = tokio::runtime::Handle::current();
                let _thread = std::thread::Builder::new()
                    .name("attachment-export".into())
                    .spawn(move || {
                        let _context = handle.enter();
                        let result = service.process_batch(runtime);
                        drop(service);
                        drop(batch);
                        let _ = send.send(result);
                    });
                retry = match done.await {
                    Ok(Ok(delay)) => delay,
                    _ => {
                        eprintln!("[mailx-server] attachment export worker paused");
                        Some(Duration::from_secs(15))
                    }
                };
            }
        });
    }
    fn process_batch(&self, runtime: Option<Arc<InstanceRuntime>>) -> Result<Option<Duration>> {
        if let Some(runtime) = &runtime {
            while !self.worker.stop.load(Ordering::Acquire) {
                let _guard = self.worker.exclusive.blocking_lock();
                if !self.process(runtime)? {
                    break;
                }
            }
        }
        let pending = self.db(has_work)?;
        Ok(pending.then_some(Duration::from_secs(if runtime.is_some() { 15 } else { 1 })))
    }
    pub(crate) fn stop(&self) {
        self.worker.stop.store(true, Ordering::Release);
        self.worker.wake.notify_one();
    }
    pub(crate) async fn drain(&self) {
        let _batch = self.worker.batch.lock().await;
        let _guard = self.worker.exclusive.lock().await;
    }
    fn process(&self, runtime: &InstanceRuntime) -> Result<bool> {
        self.process_with_probe(runtime, |folder| self.directory(folder))
    }
    fn process_with_probe(
        &self,
        runtime: &InstanceRuntime,
        probe: impl Fn(&str) -> Result<OpenDir>,
    ) -> Result<bool> {
        if self.worker.stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        let mut interrupt = Interrupt::new(self);
        let Some(next) = self.db(Next::select)? else {
            return Ok(false);
        };
        let target = probe(&next.folder);
        if matches!(target, Err(Failure::Offline)) {
            return self.pause(&next.folder, runtime);
        }
        if target.is_ok()
            && let Some(source) = &next.source
            && matches!(probe(source), Err(Failure::Offline))
        {
            return self.pause(source, runtime);
        }
        let Some(item) = self.claim_after_probe(&next)? else {
            return Ok(!self.worker.stop.load(Ordering::Acquire));
        };
        runtime.emit_sse("attachment-export", json!({}));
        if item.cancelling {
            item.cancel(self, target)?;
            runtime.emit_sse("attachment-export", json!({}));
            return Ok(true);
        }
        let mut result = target
            .and_then(|dir| item.run(self, runtime, &mut interrupt, dir))
            .and_then(|outcome| item.confirmed(self, outcome));
        // Leave interrupted work in its restartable state. In particular, do
        // not turn shutdown into a failed export or discard a rename journal.
        if result.is_err() && self.worker.stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        if result.is_err()
            && let Err(error) = item.discard_failed_write(self)
        {
            result = Err(error);
        }
        let saved = result.is_ok();
        self.db(|db| item.complete(db, result))?;
        runtime.emit_sse("attachment-export", json!({"files":saved}));
        Ok(true)
    }
}
// A write may be discarded. A publication must first be reconciled.
#[derive(Deserialize)]
#[serde(untagged)]
enum Journal {
    Publish(Pending),
    Writing(Writing),
}
struct Item {
    id: i64,
    job: String,
    input: Input,
    pending: Option<Journal>,
    backup: Option<mailx_core::BackupCopyRef>,
    cancelling: bool,
}
enum Outcome {
    New(Pending),
    Existing(Location),
}
impl Item {
    #[cfg(test)]
    fn claim(db: &Connection) -> Result<Option<Self>> {
        match Next::select(db)? {
            Some(next) => next.take(db),
            None => Ok(None),
        }
    }
    fn take(db: &Connection, id: i64) -> Result<Option<Self>> {
        let sql="UPDATE attachment_export_items SET status=CASE WHEN status='cancelling' THEN status ELSE 'running' END,error=NULL
          WHERE id=? AND status IN ('queued','running','waiting','cancelling') AND wake<=unixepoch()
          RETURNING id,job,account,email,attachment,base,folder,follow_default,independent,source,pending,status='cancelling',original";
        let row = db
            .query_row(sql, [id], |r| {
                Ok((
                    Self {
                        id: r.get(0)?,
                        job: r.get(1)?,
                        input: Input {
                            account: r.get(2)?,
                            email: r.get(3)?,
                            attachment: r.get(4)?,
                            base: r.get(5)?,
                            original: r.get(12)?,
                            folder: r.get(6)?,
                            follow: r.get(7)?,
                            independent: r.get(8)?,
                            source: r.get(9)?,
                        },
                        pending: None,
                        backup: None,
                        cancelling: r.get(11)?,
                    },
                    r.get::<_, Option<String>>(10)?,
                ))
            })
            .optional()?;
        let Some((mut item, raw)) = row else {
            return Ok(None);
        };
        item.pending = raw
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|_| Failure::Storage)?;
        item.backup = db
            .query_row(
                "SELECT copy_ref FROM attachment_export_backups WHERE job=?1",
                [&item.job],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(|raw| serde_json::from_str(&raw))
            .transpose()
            .map_err(|_| Failure::Storage)?;
        Ok(Some(item))
    }
    // The open handle may still be usable after somebody moved the folder.
    // Resolve the registered path again immediately before publishing and after
    // the rename (or reuse) before recording any location as saved.
    fn try_reserve(&self, service: &Service, pending: &Pending) -> Result<bool> {
        service.worker.check_stop()?;
        // The same file-operation lock covers reservations, deletes and restores.
        if service.db(|db| Location::reserved(db, &pending.parent, &pending.name, Some(self.id)))? {
            return Ok(false);
        }
        service.directory(&self.input.folder)?;
        self.record(service, pending)?;
        Ok(true)
    }
    fn confirmed(&self, service: &Service, outcome: Outcome) -> Result<Outcome> {
        if let Err(error) = service.directory(&self.input.folder) {
            return Err(match outcome {
                Outcome::New(_) => Failure::Unverified,
                Outcome::Existing(_) => error,
            });
        }
        Ok(outcome)
    }
    fn record(&self, service: &Service, pending: &impl Serialize) -> Result<()> {
        let raw = serde_json::to_string(pending).map_err(|_| Failure::Storage)?;
        service.db(|db| {
            let updated = db.execute(
                "UPDATE attachment_export_items SET pending=? WHERE id=? AND status='running'",
                params![raw, self.id],
            )?;
            if updated == 0 {
                return Err(Failure::Conflict);
            }
            Ok(())
        })
    }
    fn complete(&self, db: &Connection, result: Result<Outcome>) -> Result<()> {
        let tx = immediate(db)?;
        let status: String = tx.query_row(
            "SELECT status FROM attachment_export_items WHERE id=?",
            [self.id],
            |r| r.get(0),
        )?;
        if status != "running" {
            return Ok(());
        }
        match result {
            Ok(outcome) => {
                let (id, name, kind) = match outcome {
                    Outcome::New(p) => (Location::insert(&tx, &self.input, &p)?, p.name, p.kind),
                    Outcome::Existing(l) => {
                        if !self.input.follow {
                            tx.execute("UPDATE attachment_export_locations SET follow_default=0 WHERE id=?",[l.id])?;
                        }
                        (l.id, l.name, "existing".to_string())
                    }
                };
                tx.execute("UPDATE attachment_export_items SET status='done',pending=NULL,location=?,name=?,kind=? WHERE id=?",params![id,name,kind,self.id])?;
            }
            Err(Failure::Offline) => {
                // Cleanup clears the journal only after it verifies the temporary
                // name is gone. All remaining journals still need reconciliation.
                tx.execute("UPDATE attachment_export_items SET status='waiting',wake=unixepoch()+15 WHERE id=?", [self.id])?;
            }
            Err(error) => {
                let code = serde_json::to_value(error).map_err(|_| Failure::Storage)?;
                tx.execute(
                    "UPDATE attachment_export_items SET status='failed',error=? WHERE id=?",
                    params![code.as_str(), self.id],
                )?;
            }
        }
        jobs::finish(&tx, &self.job)?;
        tx.commit()?;
        Ok(())
    }
    fn stream(
        &self,
        runtime: &InstanceRuntime,
        file: &mut (dyn Write + Send),
        interrupt: &mut Interrupt<'_>,
    ) -> Result<()> {
        let mut sink = Sink {
            file,
            error: None,
            check: &mut || interrupt.check(self.id),
        };
        let input = &self.input;
        if let Some(copy) = &self.backup {
            let index = input
                .attachment
                .strip_prefix("backup:")
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or(Failure::Changed)?;
            let (part, _) = runtime
                .core
                .backup_attachment(copy, index, false)
                .map_err(|_| self.check_backup(runtime).err().unwrap_or(Failure::Source))?;
            if part.info.file_name != input.base {
                return Err(Failure::Changed);
            }
            for chunk in part.bytes.chunks(64 * 1024) {
                tokio::runtime::Handle::current()
                    .block_on(sink.on_chunk(chunk))
                    .map_err(|_| sink.error.unwrap_or(Failure::Source))?;
            }
            runtime
                .core
                .check_mail_backup_access(copy)
                .map_err(|_| Failure::Changed)?;
            return Ok(());
        }
        let info = tokio::runtime::Handle::current()
            .block_on(runtime.core.attachment_content_streaming(
                input.email.clone(),
                input.attachment.clone(),
                &mut sink,
            ))
            .map_err(|_| sink.error.unwrap_or(Failure::Source))?;
        if info.file_name != input.base {
            return Err(Failure::Changed);
        }
        Ok(())
    }
    fn check_backup(&self, runtime: &InstanceRuntime) -> Result<()> {
        if let Some(copy) = &self.backup {
            if self.input.account != format!("backup:{}", copy.source_id)
                || self.input.email != copy.copy_id
            {
                return Err(Failure::Changed);
            }
            runtime
                .core
                .check_mail_backup_access(copy)
                .map_err(|_| Failure::Changed)?;
        }
        Ok(())
    }
    fn run(
        &self,
        service: &Service,
        runtime: &InstanceRuntime,
        interrupt: &mut Interrupt<'_>,
        target: OpenDir,
    ) -> Result<Outcome> {
        let input = &self.input;
        if let Some(Journal::Writing(record)) = &self.pending {
            target
                .discard_partial(record)
                .map_err(|_| Failure::Unverified)?;
        }
        // Both fresh and resumed writes enter this callback only after the
        // temporary file was verified, once per attempted destination name.
        let mut expired = false;
        let mut reserve = |p: &Pending| {
            if let Err(error) = self.check_backup(runtime) {
                expired = true;
                return Err(error);
            }
            self.try_reserve(service, p)
        };
        if let Some(Journal::Publish(pending)) = &self.pending {
            if target.identity()? != pending.parent {
                return Err(Failure::Unverified);
            }
            let resumed = target.resume(&input.base, pending, &mut reserve);
            if expired {
                // Retire the publication journal before allowing identity-checked
                // cleanup. Missing temp + verified final never enters reserve.
                self.record(service, &pending.writing())
                    .map_err(|_| Failure::Unverified)?;
                return Err(Failure::Changed);
            }
            return resumed.map(Outcome::New).map_err(|_| Failure::Unverified);
        }
        let source = self.source(service)?;
        let mut fresh = None;
        let digest = match &source {
            Some((l, _)) => l.stamp.digest.clone(),
            None => {
                if self.backup.is_some() {
                    self.check_backup(runtime)?;
                } else {
                    if input.account.starts_with("backup:") {
                        return Err(Failure::Changed);
                    }
                    let detail = runtime
                        .core
                        .get_email(&input.email)
                        .map_err(|_| Failure::Missing)?;
                    if detail.summary.account_id != input.account
                        || !detail
                            .attachments
                            .iter()
                            .any(|a| !a.is_inline && a.id == input.attachment)
                    {
                        return Err(Failure::Changed);
                    }
                }
                if service.db(|db| Location::has_reusable(db, input))? {
                    // Hash the current Core payload without allocating another full NAS
                    // copy. Only read it again if no verified candidate survives.
                    let mut hash = sha2::Sha256::new();
                    self.stream(runtime, &mut hash, interrupt)?;
                    hex::encode(hash.finalize())
                } else {
                    let mut file = target.stage()?;
                    self.record(service, &file.writing())?;
                    self.stream(runtime, &mut file, interrupt)?;
                    let digest = file.digest();
                    fresh = Some(file);
                    digest
                }
            }
        };
        let stage = match self.choose(service, &target, source, &digest)? {
            reuse::Choice::Existing(location) => return Ok(Outcome::Existing(location)),
            reuse::Choice::From(l, dir) => {
                drop(fresh);
                target.duplicate(
                    &dir,
                    &l.name,
                    &l.stamp,
                    input.independent,
                    |p| self.record(service, p),
                    || interrupt.check(self.id),
                )?
            }
            reuse::Choice::Fresh => match fresh {
                Some(file) => file,
                None => {
                    let mut file = target.stage()?;
                    self.record(service, &file.writing())?;
                    self.stream(runtime, &mut file, interrupt)?;
                    if file.digest() != digest {
                        return Err(Failure::Changed);
                    }
                    file
                }
            },
        };
        interrupt.check(self.id)?;
        stage
            .publish(&input.base, reserve, |w| self.record(service, w))
            .map(Outcome::New)
    }
}
struct Sink<'a> {
    file: &'a mut (dyn Write + Send),
    error: Option<Failure>,
    check: &'a mut (dyn FnMut() -> Result<()> + Send),
}
impl AttachmentSink for Sink<'_> {
    fn on_chunk<'a>(
        &'a mut self,
        chunk: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = std::result::Result<(), AppError>> + Send + 'a>> {
        // Core may deliver the entire local attachment in one callback.
        let result = chunk
            .chunks(64 * 1024)
            .try_for_each(|part| {
                (self.check)()?;
                self.file.write_all(part).map_err(Failure::from)
            })
            .map_err(|e| {
                self.error = Some(e);
                AppError::new(ErrorCode::StorageUnavailable)
            });
        Box::pin(std::future::ready(result))
    }
}

#[cfg(test)]
mod tests;
