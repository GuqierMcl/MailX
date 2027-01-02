//! Local-only archive operations, including precise restoration receipts.
use super::AccountService;
use crate::error::AppError;
use crate::storage::archives::{ArchiveChange, ArchiveEffects, ArchiveEntry};

impl AccountService {
    #[cfg(test)]
    pub(crate) fn archive_messages(&mut self, message_ids: &[String]) -> Result<(), AppError> {
        self.storage.archive_messages(message_ids)
    }

    #[cfg(test)]
    pub(crate) fn unarchive_messages(&mut self, message_ids: &[String]) -> Result<(), AppError> {
        self.storage.unarchive_messages(message_ids)
    }

    #[cfg(test)]
    pub(crate) fn change_archive(
        &mut self,
        ids: &[String],
        archive: bool,
        partial: bool,
    ) -> Result<ArchiveChange, AppError> {
        self.storage.change_archive(ids, archive, partial)
    }

    pub(crate) fn change_archive_with_policy(
        &mut self,
        ids: &[String],
        archive: bool,
        partial: bool,
        mark_read: bool,
        now: chrono::DateTime<chrono::Utc>,
        move_delay: chrono::Duration,
    ) -> Result<ArchiveChange, AppError> {
        let policy = self.archive_policy();
        self.storage
            .change_archive_with_policy(ids, archive, partial, mark_read, &policy, now, move_delay)
    }

    pub(crate) fn archive_inbox_category_with_policy(
        &mut self,
        request: &crate::mail::ArchiveInboxCategoryRequest,
        mark_read: bool,
        now: chrono::DateTime<chrono::Utc>,
        move_delay: chrono::Duration,
    ) -> Result<ArchiveChange, AppError> {
        if let Some(account_id) = &request.account_id {
            super::validate_uuid(account_id, "accountId")?;
        }
        for account_id in request.account_ids.iter().flatten() {
            super::validate_uuid(account_id, "accountIds")?;
        }
        let policy = self.archive_policy();
        self.storage
            .archive_inbox_category_with_policy(request, mark_read, &policy, now, move_delay)
    }

    pub(crate) fn archive_inbox_senders_chunk_with_policy(
        &mut self,
        targets: &[(String, String)],
        mark_read: bool,
        now: chrono::DateTime<chrono::Utc>,
        move_delay: chrono::Duration,
        limit: usize,
    ) -> Result<(ArchiveChange, bool), AppError> {
        let policy = self.archive_policy();
        self.storage.archive_inbox_senders_chunk_with_policy(
            targets, mark_read, &policy, now, move_delay, limit,
        )
    }

    #[cfg(test)]
    pub(crate) fn restore_archive(
        &mut self,
        entries: &[ArchiveEntry],
    ) -> Result<ArchiveEffects, AppError> {
        self.storage.restore_archive(entries)
    }

    pub(crate) fn restore_archive_with_moves(
        &mut self,
        entries: &[ArchiveEntry],
        move_batch_ids: &[String],
    ) -> Result<(ArchiveEffects, std::collections::BTreeSet<String>), AppError> {
        self.storage
            .restore_archive_with_moves(entries, move_batch_ids)
    }

    pub(crate) fn migrate_local_archives(
        &mut self,
        account_ids: Option<&[String]>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<
        (
            crate::mail::MigrateLocalArchivesOutcome,
            ArchiveEffects,
            std::collections::BTreeSet<crate::storage::archives::ArchiveKey>,
            std::collections::BTreeSet<String>,
        ),
        AppError,
    > {
        for account_id in account_ids.into_iter().flatten() {
            super::validate_uuid(account_id, "accountIds")?;
        }
        let policy = self.archive_policy();
        self.storage
            .migrate_local_archives(account_ids, &policy, now)
    }
}
