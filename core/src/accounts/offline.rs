//! Account-service facade for per-folder offline body downloads.

use crate::{
    AppError,
    mail::{BodyFailureCode, Folder, FolderOfflineEstimate, OfflineStorageSummary},
    storage::{bodies::BodyIdentity, offline::OfflineFolderMetrics, offline::OfflineFolderSpec},
};

use super::AccountService;

impl AccountService {
    pub(crate) fn offline_folder_spec(
        &self,
        folder_id: &str,
    ) -> Result<Option<OfflineFolderSpec>, AppError> {
        self.storage.offline_folder_spec(folder_id)
    }

    pub(crate) fn offline_keep_folders(
        &self,
        account_id: Option<&str>,
    ) -> Result<Vec<OfflineFolderSpec>, AppError> {
        self.storage.offline_keep_folders(account_id)
    }

    pub(crate) fn offline_window_folders(
        &self,
        account_id: Option<&str>,
        cutoff_after: Option<&str>,
    ) -> Result<Vec<OfflineFolderSpec>, AppError> {
        self.storage
            .offline_window_folders(account_id, cutoff_after)
    }

    pub(crate) fn offline_window_active_metrics(
        &self,
        account_id: Option<&str>,
        cutoff_after: Option<&str>,
    ) -> Result<Vec<(OfflineFolderSpec, OfflineFolderMetrics)>, AppError> {
        self.storage
            .offline_window_active_metrics(account_id, cutoff_after)
    }

    pub(crate) fn offline_visible_folders(
        &self,
        account_id: Option<&str>,
    ) -> Result<Vec<OfflineFolderSpec>, AppError> {
        self.storage.offline_visible_folders(account_id)
    }

    pub(crate) fn offline_accounts_with_keep_folders(&self) -> Result<Vec<String>, AppError> {
        self.storage.offline_accounts_with_keep_folders()
    }

    pub(crate) fn offline_accounts_with_pinned(&self) -> Result<Vec<String>, AppError> {
        self.storage.offline_accounts_with_pinned()
    }

    pub(crate) fn offline_folder_metrics_scoped(
        &self,
        spec: &OfflineFolderSpec,
    ) -> Result<OfflineFolderMetrics, AppError> {
        self.storage.offline_folder_metrics_scoped(spec)
    }

    pub(crate) fn offline_pending_candidates_scoped(
        &self,
        spec: &OfflineFolderSpec,
        limit: u32,
    ) -> Result<Vec<String>, AppError> {
        self.storage.offline_pending_candidates_scoped(spec, limit)
    }

    pub(crate) fn offline_verify_window_complete(
        &self,
        message_id: &str,
    ) -> Result<bool, AppError> {
        self.storage.offline_verify_window_complete(message_id)
    }

    pub(crate) fn offline_pending_message_size_in(
        &self,
        spec: &OfflineFolderSpec,
        message_id: &str,
    ) -> Result<Option<u64>, AppError> {
        self.storage
            .offline_pending_message_size_in(spec, message_id)
    }

    pub(crate) fn offline_estimate(
        &self,
        folder_id: &str,
    ) -> Result<FolderOfflineEstimate, AppError> {
        self.storage
            .offline_estimate(folder_id, self.storage.available_disk_space())
    }

    pub(crate) fn offline_storage_summary(&self) -> Result<OfflineStorageSummary, AppError> {
        self.storage.offline_storage_summary()
    }

    pub(crate) fn offline_mark_pinned(&mut self, message_id: &str) -> Result<bool, AppError> {
        self.storage.offline_mark_pinned(message_id)
    }

    pub(crate) fn body_offline_skip(
        &mut self,
        identity: &BodyIdentity,
        code: BodyFailureCode,
    ) -> Result<bool, AppError> {
        self.storage.body_offline_skip(identity, code)
    }

    pub(crate) fn body_reset_with_offline_skip(
        &mut self,
        identity: &BodyIdentity,
        code: BodyFailureCode,
    ) -> Result<bool, AppError> {
        self.storage.body_reset_with_offline_skip(identity, code)
    }

    pub(crate) fn offline_clear_folder(&mut self, folder_id: &str) -> Result<Folder, AppError> {
        self.storage.offline_clear_folder(folder_id)
    }

    pub(crate) fn offline_clear_all(&mut self) -> Result<(u64, u32), AppError> {
        self.storage.offline_clear_all()
    }

    pub(crate) fn reset_enabled_account_offline_windows(&self) -> Result<Vec<String>, AppError> {
        self.storage
            .reset_enabled_account_offline_windows(&super::now())
    }
}
