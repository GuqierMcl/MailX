//! The account service's side of scheduled deletions; the rules live in
//! [`crate::storage::deletions`].
use chrono::{DateTime, Duration, Utc};

use super::AccountService;
use crate::error::AppError;
use crate::storage::deletions::{ScheduledDeletion, TrashCopy};

impl AccountService {
    #[cfg(test)]
    pub(crate) fn schedule_deletion(
        &mut self,
        message_ids: &[String],
        confirmed_permanent: bool,
        now: DateTime<Utc>,
        delay: Duration,
    ) -> Result<ScheduledDeletion, AppError> {
        self.schedule_deletion_with(message_ids, confirmed_permanent, false, now, delay)
    }

    #[cfg(test)]
    pub(crate) fn schedule_deletion_with(
        &mut self,
        message_ids: &[String],
        confirmed_permanent: bool,
        partial: bool,
        now: DateTime<Utc>,
        delay: Duration,
    ) -> Result<ScheduledDeletion, AppError> {
        self.storage
            .schedule_deletion_with(message_ids, confirmed_permanent, partial, now, delay)
    }

    pub(crate) fn schedule_deletion_with_mark_read(
        &mut self,
        message_ids: &[String],
        confirmed_permanent: bool,
        partial: bool,
        mark_read_on_trash: bool,
        now: DateTime<Utc>,
        delay: Duration,
    ) -> Result<ScheduledDeletion, AppError> {
        self.storage.schedule_deletion_with_mark_read(
            message_ids,
            confirmed_permanent,
            partial,
            mark_read_on_trash,
            now,
            delay,
        )
    }

    pub(crate) fn cancel_deletion(&mut self, batch_id: &str) -> Result<Vec<String>, AppError> {
        self.storage.cancel_deletion(batch_id)
    }

    pub(crate) fn cancel_deletion_for_accounts(
        &mut self,
        batch_id: &str,
        allowed: impl Fn(&str) -> bool,
    ) -> Result<(Vec<String>, Vec<String>), AppError> {
        self.storage.cancel_deletion_for_accounts(batch_id, allowed)
    }

    #[cfg(test)]
    pub(crate) fn claim_due_deletions(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(Vec<crate::storage::deletions::PendingDeletion>, u32), AppError> {
        self.storage.claim_due_deletions(account_id, now)
    }

    #[cfg(test)]
    pub(crate) fn execute_local_deletions(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
    ) -> Result<crate::storage::deletions::LocalDeletionReport, AppError> {
        self.storage.execute_local_deletions(account_id, now)
    }

    /// Records CAPA for a POP3 account. UIDL support is durable: the worker
    /// must not re-probe it every round to decide whether deleting is legal.
    pub(crate) fn record_pop3_capabilities(
        &self,
        account_id: &str,
        capabilities: crate::storage::pop3::Pop3ServerCapabilities,
    ) -> Result<(), AppError> {
        self.storage
            .record_pop3_capabilities(account_id, capabilities)
    }

    pub(crate) fn next_deletion_due(
        &self,
        account_id: &str,
    ) -> Result<Option<DateTime<Utc>>, AppError> {
        self.storage.next_deletion_due(account_id)
    }

    pub(crate) fn finish_deletions(&mut self, message_ids: &[String]) -> Result<(), AppError> {
        self.storage.finish_deletions(message_ids)
    }

    pub(crate) fn deletion_attempt_failed(
        &mut self,
        message_ids: &[String],
    ) -> Result<u32, AppError> {
        self.storage.deletion_attempt_failed(message_ids)
    }

    pub(crate) fn abandon_deletions(&mut self, message_ids: &[String]) -> Result<(), AppError> {
        self.storage.abandon_deletions(message_ids)
    }

    pub(crate) fn note_trash_copy(
        &mut self,
        message_ids: &[String],
        state: TrashCopy,
    ) -> Result<(), AppError> {
        self.storage.note_trash_copy(message_ids, state)
    }

    pub(crate) fn deletion_interrupted(&mut self, message_ids: &[String]) -> Result<(), AppError> {
        self.storage.deletion_interrupted(message_ids)
    }
}
