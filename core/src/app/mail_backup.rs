//! The server owns one loop per ready instance. All durable transitions take
//! the service writer briefly. A network wait has its own cancellable demand.
use super::MailxCore;
use crate::{
    AppError, ErrorCode,
    storage::backup::{
        runs::{self, Claim},
        scheduler,
    },
    sync::bodies::FullBodyFetchOutcome,
};
use std::time::Duration;
use tokio::sync::watch;

impl MailxCore {
    pub fn update_reading_cache_window(
        &self,
        account: &str,
        source: &str,
        expected: Option<crate::OfflineWindow>,
        window: Option<crate::OfflineWindow>,
    ) -> Result<(), AppError> {
        self.accounts()?
            .update_reading_window(account, source, expected, window)?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::ACCOUNT_OFFLINE,
            account,
            false,
        );
        self.bodies.set_account_offline_window(account, window)?;
        self.backup_notify.notify_one();
        Ok(())
    }

    pub async fn reading_cache_status(
        &self,
        account: String,
    ) -> Result<crate::OfflineFolderMetrics, AppError> {
        self.bodies.reading_cache_status(account).await
    }

    pub async fn mail_backup_delay(&self) -> Result<Duration, AppError> {
        self.run_transfer_blocking(|core| scheduler::delay(&core.read_accounts()?.storage().db))
            .await
    }

    pub async fn mail_backup_notified(&self) {
        self.backup_notify.notified().await;
    }

    pub fn recover_mail_backups(&self) -> Result<(), AppError> {
        let mut service = self.accounts()?;
        let tx = service.storage_mut().db.transaction()?;
        tx.execute(
            "UPDATE mail_backup_items SET state='queued',lease=lease+1 WHERE state='working'",
            [],
        )?;
        tx.execute("UPDATE mail_backup_review_cursor SET due_at='' WHERE generation=-1 AND uid=-1 AND due_at<>''",[])?;
        tx.commit()?;
        Ok(())
    }

    pub async fn step_mail_backups(&self, stop: watch::Receiver<bool>) -> Result<bool, AppError> {
        let shutdown = stop.clone();
        let (progress, claim) = self
            .run_transfer_blocking(move |core| {
                if !*shutdown.borrow() && core.step_backup_cleanup(&shutdown)? {
                    return Ok((true, None));
                }
                let mut service = core.accounts()?;
                if *shutdown.borrow() {
                    return Ok((false, None));
                }
                let db = &mut service.storage_mut().db;
                if scheduler::writes_paused(db)? {
                    return Ok((false, None));
                }
                let registering = runs::register(db)?;
                // Do not starve periodic reconciliation behind a steady
                // stream of new mail. A scope scan already visits these rows.
                let reviewed = !registering && scheduler::review(db)?;
                let (item, advanced) = runs::claim_step(db)?;
                if let Some(work) = &item
                    && work.wait_for_position(db)?
                {
                    return Ok((true, None));
                }
                let progress = registering
                    || reviewed
                    || advanced
                    || item.is_some()
                    || scheduler::compact(db)?;
                Ok((progress, item))
            })
            .await?;
        let Some(item) = claim else {
            return if progress || self.bodies.step_window(stop.clone()).await? {
                Ok(true)
            } else {
                self.run_transfer_blocking(move |core| {
                    if *stop.borrow()
                        || scheduler::writes_paused(&core.read_accounts()?.storage().db)?
                    {
                        return Ok(false);
                    }
                    core.step_backup_index(&stop)
                })
                .await
            };
        };
        let result = self.backup_item(item.clone(), stop.clone()).await;
        if let Err(error) = result {
            self.run_transfer_blocking(move |core| {
                let service = core.accounts()?;
                let db = &service.storage().db;
                if !item.valid(db)? || *stop.borrow() {
                    return Ok(());
                }
                if item.wait_for_position(db)? {
                    return Ok(());
                }
                if matches!(error.code,ErrorCode::StorageUnavailable|ErrorCode::ServerBusy|ErrorCode::Network|ErrorCode::Authentication){
                    return item.defer(db, match error.code { ErrorCode::Network=>"network",ErrorCode::Authentication=>"authentication",_=>"storage" },chrono::Utc::now());
                }
                let failure: Option<String> = if error.code == ErrorCode::BodyNotCached {
                    db.query_row("SELECT (SELECT body_failure FROM messages WHERE id=?1 AND account_id=?2 AND mailbox_source_id=?3)",
                        [&item.current, &item.account, &item.mailbox], |r|r.get(0))?
                } else { None };
                let reason = match error.code {
                    ErrorCode::NotFound => "missingOriginal",
                    ErrorCode::Conflict => "changed",
                    ErrorCode::BodyNotCached => failure.as_deref().unwrap_or("unavailable"),
                    ErrorCode::StorageCorrupt => "corrupt",
                    _ => "storage",
                };
                item.settle(db, "failed", Some(reason), None)
            })
            .await?;
        }
        Ok(true)
    }

    async fn backup_item(
        &self,
        item: Claim,
        mut stop: watch::Receiver<bool>,
    ) -> Result<(), AppError> {
        let check = item.clone();
        let shutdown = stop.clone();
        if self
            .run_transfer_blocking(move |core| check.reusable(core, &shutdown))
            .await?
        {
            return Ok(());
        }
        let mut fetched = false;
        loop {
            if *stop.borrow() {
                return Ok(());
            }
            let work = item.clone();
            let prepared = self
                .run_transfer_blocking(move |core| {
                    let reader = core.read_accounts()?;
                    let storage = reader.storage();
                    match work.prepare(storage) {
                        Ok(prepared) => Ok(Some(prepared)),
                        // A read failure on a single file does not imply a full
                        // volume. Keep unrelated accounts and batches running.
                        Err(e) if e.code == ErrorCode::StorageUnavailable => {
                            drop(reader);
                            work.defer(
                                &core.accounts()?.storage().db,
                                "fileUnavailable",
                                chrono::Utc::now(),
                            )?;
                            Ok(None)
                        }
                        Err(e)
                            if !fetched
                                && matches!(
                                    e.code,
                                    ErrorCode::BodyNotCached | ErrorCode::StorageCorrupt
                                ) =>
                        {
                            let id = storage.body_identity(&work.current)?;
                            if id.account_id != work.account
                                || id.mailbox_source_id != work.mailbox
                                || id.position_version != work.position
                                || id.content_version != work.content
                                || !(if e.code == ErrorCode::StorageCorrupt {
                                    storage.body_can_refetch_remote(&id)?
                                } else {
                                    storage.body_can_fetch_remote(&id)?
                                })
                            {
                                return Err(e);
                            }
                            Ok(None)
                        }
                        Err(e) => Err(e),
                    }
                })
                .await?;
            if let Some(prepared) = prepared {
                return self
                    .run_transfer_blocking(move |core| {
                        let mut service = core.accounts()?;
                        if *stop.borrow() {
                            return Ok(());
                        }
                        item.commit(service.storage_mut(), prepared)
                    })
                    .await;
            }
            let check = item.clone();
            if self
                .run_transfer_blocking(move |core| {
                    let service = core.accounts()?;
                    let db = &service.storage().db;
                    if !check.valid(db)? || check.wait_for_position(db)? {
                        return Ok(true);
                    }
                    check.wait_if_limited(db)
                })
                .await?
            {
                return Ok(());
            }
            fetched = true;
            let outcome = {
                let download = self.bodies.backup_original(item.current.clone());
                tokio::pin!(download);
                loop {
                    tokio::select! {
                        biased;
                        _=stop.changed()=>break None,
                        result=&mut download=>break Some(result),
                        _=tokio::time::sleep(Duration::from_millis(150))=>{
                            let check=item.clone();
                            if !self.run_transfer_blocking(move |core|check.needs_download(&core.read_accounts()?.storage().db)).await?{break None}
                        }
                    }
                }
            };
            match outcome {
                None => {
                    self.bodies.abort_unshared_flight(item.current).await;
                    return Ok(());
                }
                Some(Err(e)) if e.code == ErrorCode::Conflict => {
                    return self
                        .run_transfer_blocking(move |core| {
                            item.yield_to_reader(&core.accounts()?.storage().db)
                        })
                        .await;
                }
                Some(Err(e)) => return Err(e),
                Some(Ok(FullBodyFetchOutcome::Ready)) => continue,
                Some(Ok(FullBodyFetchOutcome::TransientFailure(code, revision))) => {
                    return self
                        .run_transfer_blocking(move |core| {
                            let service = core.accounts()?;
                            if *stop.borrow() {
                                return Ok(());
                            }
                            item.defer_download(
                                &service.storage().db,
                                code.as_db_str(),
                                revision,
                                chrono::Utc::now(),
                            )
                        })
                        .await;
                }
                // After a complete but malformed download only the job hold
                // can supply bytes. The next pass may not download again.
                Some(Ok(FullBodyFetchOutcome::PermanentFailure(
                    crate::mail::BodyFailureCode::Parse,
                ))) => continue,
                Some(Ok(FullBodyFetchOutcome::PermanentFailure(code))) => {
                    return self
                        .run_transfer_blocking(move |core| {
                            let service = core.accounts()?;
                            let db = &service.storage().db;
                            if *stop.borrow() || !item.valid(db)? || item.wait_for_position(db)? {
                                return Ok(());
                            }
                            item.settle(db, "failed", Some(code.as_db_str()), None)
                        })
                        .await;
                }
            }
        }
    }
}
