//! Bounded pool of read-only SQLite WAL snapshot services.
//!
//! SQLite WAL allows concurrent readers alongside a single active `BEGIN IMMEDIATE`
//! writer as long as readers use independent `rusqlite::Connection` handles.
//! Each slot in [`ReadServicePool`] owns a `PRAGMA query_only = ON` connection to
//! the same database while sharing the immutable [`BlobStore`], [`SecretStore`],
//! diagnostic sink, and once-per-message anomaly deduplication set with the
//! primary writer [`AccountService`].

use std::ops::Deref;
use std::path::Path;
use std::sync::{Condvar, Mutex};

use super::AccountService;
use crate::AppError;

/// Default number of read-only WAL snapshot connections per [`crate::MailxCore`].
/// Six slots cover concurrent list/search, folder/badge, detail, and overview
/// UI queries alongside background offline status/candidate reads without
/// multiplying file-descriptor pressure.
pub(crate) const DEFAULT_READ_POOL_SIZE: usize = 6;

#[cfg(debug_assertions)]
std::thread_local! {
    static ACTIVE_POOLS: std::cell::RefCell<Vec<usize>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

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

    pub(crate) fn checkout(&self) -> Result<ReadServiceGuard<'_>, AppError> {
        #[cfg(debug_assertions)]
        {
            let addr = std::ptr::from_ref(self) as usize;
            ACTIVE_POOLS.with(|pools| {
                assert!(
                    !pools.borrow().contains(&addr),
                    "nested ReadServicePool::checkout on the same thread risks pool-exhaustion deadlock"
                );
            });
        }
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
        if let Err(error) = service.storage().begin_read_snapshot() {
            service.storage().end_interrupted_transaction();
            let mut guard = self.slots.lock().unwrap_or_else(|poisoned| {
                self.slots.clear_poison();
                poisoned.into_inner()
            });
            guard.push(service);
            drop(guard);
            self.available.notify_one();
            return Err(error);
        }
        #[cfg(debug_assertions)]
        {
            let addr = std::ptr::from_ref(self) as usize;
            ACTIVE_POOLS.with(|pools| pools.borrow_mut().push(addr));
        }
        Ok(ReadServiceGuard {
            pool: self,
            service: Some(service),
        })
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
            #[cfg(debug_assertions)]
            {
                let addr = std::ptr::from_ref(self.pool) as usize;
                ACTIVE_POOLS.with(|pools| {
                    let mut pools = pools.borrow_mut();
                    if let Some(pos) = pools.iter().rposition(|&p| p == addr) {
                        pools.remove(pos);
                    }
                });
            }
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
