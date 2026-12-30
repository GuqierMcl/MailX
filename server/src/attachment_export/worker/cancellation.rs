//! A cancellation that owns a temporary name is durable until cleanup succeeds.
use super::*;

impl Worker {
    pub(in super::super) fn check_stop(&self) -> Result<()> {
        if self.stop.load(Ordering::Acquire) {
            return Err(Failure::Busy);
        }
        Ok(())
    }
    pub(in super::super) fn interrupt(&self) {
        self.cancellations.fetch_add(1, Ordering::Release);
        self.wake.notify_one();
    }
}

/// Sample before claiming work so a concurrent cancellation cannot be missed.
/// A chunk only needs to query SQLite if someone requested cancellation.
pub(super) struct Interrupt<'a> {
    service: &'a Service,
    generation: u64,
}
impl<'a> Interrupt<'a> {
    pub(super) fn new(service: &'a Service) -> Self {
        Self {
            service,
            generation: service.worker.cancellations.load(Ordering::Acquire),
        }
    }
    pub(super) fn check(&mut self, id: i64) -> Result<()> {
        self.service.worker.check_stop()?;
        let generation = self.service.worker.cancellations.load(Ordering::Acquire);
        if generation != self.generation {
            let running: bool = self.service.db(|db| {
                Ok(db.query_row(
                    "SELECT status='running' FROM attachment_export_items WHERE id=?",
                    [id],
                    |r| r.get(0),
                )?)
            })?;
            if !running {
                return Err(Failure::Conflict);
            }
            self.generation = generation;
        }
        Ok(())
    }
}
impl Item {
    pub(super) fn cancel(&self, service: &Service, target: Result<OpenDir>) -> Result<()> {
        let Some(Journal::Writing(writing)) = &self.pending else {
            return Err(Failure::Storage);
        };
        let replaced = matches!(target, Err(Failure::Changed));
        let result = target.and_then(|dir| dir.discard_partial(writing));
        service.db(|db| {
            let tx = immediate(db)?;
            if replaced {
                // Never retry a cancelled export as a new write. Retain the
                // original directory binding for explicit cleanup after recovery.
                tx.execute(
                    "UPDATE attachment_export_items SET status='failed',error='changed',
                    pending=json_set(pending,'$.cancel',1) WHERE id=? AND status='cancelling'",
                    [self.id],
                )?;
                jobs::finish(&tx, &self.job)?;
            } else if let Err(error) = result {
                let code = serde_json::to_value(error).map_err(|_| Failure::Storage)?;
                tx.execute(
                    "UPDATE attachment_export_items SET error=?,wake=unixepoch()+15
                    WHERE id=? AND status='cancelling'",
                    params![code.as_str(), self.id],
                )?;
            } else {
                tx.execute(
                    "UPDATE attachment_export_items SET status='cancelled',error=NULL,pending=NULL
                    WHERE id=? AND status='cancelling'",
                    [self.id],
                )?;
                jobs::finish(&tx, &self.job)?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    // Drop is best effort. Keep an unconfirmed cleanup journal for a future retry.
    pub(super) fn discard_failed_write(&self, service: &Service) -> Result<()> {
        let sql = "SELECT pending FROM attachment_export_items WHERE id=? AND status='running'
                   AND json_type(pending,'$.writing') IS 'text'";
        let raw: Option<String> =
            service.db(|db| Ok(db.query_row(sql, [self.id], |r| r.get(0)).optional()?))?;
        if let Some(raw) = raw {
            let writing: Writing = serde_json::from_str(&raw).map_err(|_| Failure::Storage)?;
            service
                .directory(&self.input.folder)?
                .discard_partial(&writing)?;
            service.db(|db| {
                let clear = "UPDATE attachment_export_items SET pending=NULL
                             WHERE id=? AND status='running' AND pending=?";
                db.execute(clear, params![self.id, raw])?;
                Ok(())
            })?;
        }
        Ok(())
    }
}
