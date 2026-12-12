//! Bounded pool of read-only SQLite WAL snapshot services.
//!
//! SQLite WAL allows concurrent readers alongside a single active `BEGIN IMMEDIATE`
//! writer as long as readers use independent `rusqlite::Connection` handles.
//! Each slot in [`ReadServicePool`] owns a `PRAGMA query_only = ON` connection to
//! `mailx.sqlite3` while sharing the immutable [`BlobStore`], [`SecretStore`],
//! diagnostic sink, and once-per-message anomaly deduplication set with the
//! primary writer [`AccountService`].

use std::ops::Deref;
use std::path::Path;
use std::sync::{Condvar, Mutex};

use super::AccountService;
use crate::AppError;

/// Default number of read-only WAL snapshot connections per [`crate::MailxCore`].
/// Four slots cover concurrent list/search, folder/badge, detail, and overview
/// queries without multiplying file-descriptor pressure.
pub(crate) const DEFAULT_READ_POOL_SIZE: usize = 4;

pub(crate) struct ReadServicePool {
    slots: Mutex<Vec<AccountService>>,
    available: Condvar,
}

impl ReadServicePool {
    pub(crate) fn open(
        path: &Path,
        primary: &AccountService,
        size: usize,
    ) -> Result<Self, AppError> {
        let capacity = size.max(1);
        let mut slots = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            slots.push(AccountService::open_read_only_sibling(path, primary)?);
        }
        Ok(Self {
            slots: Mutex::new(slots),
            available: Condvar::new(),
        })
    }

    pub(crate) fn checkout(&self) -> ReadServiceGuard<'_> {
        let mut guard = self.slots.lock().unwrap_or_else(|poisoned| {
            self.slots.clear_poison();
            poisoned.into_inner()
        });
        let service = loop {
            if let Some(service) = guard.pop() {
                break service;
            }
            guard = self.available.wait(guard).unwrap_or_else(|poisoned| {
                self.slots.clear_poison();
                poisoned.into_inner()
            });
        };
        drop(guard);
        ReadServiceGuard {
            pool: self,
            service: Some(service),
        }
    }
}

pub(crate) struct ReadServiceGuard<'a> {
    pool: &'a ReadServicePool,
    service: Option<AccountService>,
}

impl Deref for ReadServiceGuard<'_> {
    type Target = AccountService;

    fn deref(&self) -> &Self::Target {
        self.service.as_ref().expect("checked-out read service")
    }
}

impl Drop for ReadServiceGuard<'_> {
    fn drop(&mut self) {
        if let Some(service) = self.service.take() {
            service.storage().end_interrupted_transaction();
            let mut guard = self.pool.slots.lock().unwrap_or_else(|poisoned| {
                self.pool.slots.clear_poison();
                poisoned.into_inner()
            });
            guard.push(service);
            drop(guard);
            self.pool.available.notify_one();
        }
    }
}
