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

    pub(crate) fn change_archive_with(
        &mut self,
        ids: &[String],
        archive: bool,
        partial: bool,
        mark_read: bool,
    ) -> Result<ArchiveChange, AppError> {
        self.storage
            .change_archive_with(ids, archive, partial, mark_read)
    }

    pub(crate) fn archive_inbox_category(
        &mut self,
        request: &crate::mail::ArchiveInboxCategoryRequest,
        mark_read: bool,
    ) -> Result<ArchiveChange, AppError> {
        if let Some(account_id) = &request.account_id {
            super::validate_uuid(account_id, "accountId")?;
        }
        for account_id in request.account_ids.iter().flatten() {
            super::validate_uuid(account_id, "accountIds")?;
        }
        self.storage.archive_inbox_category(request, mark_read)
    }

    pub(crate) fn restore_archive(
        &mut self,
        entries: &[ArchiveEntry],
    ) -> Result<ArchiveEffects, AppError> {
        self.storage.restore_archive(entries)
    }
}
