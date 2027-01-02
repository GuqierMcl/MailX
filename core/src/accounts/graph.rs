//! Local Microsoft Graph identity & cursor access; network I/O lives in the
//! protocol and sync modules.
use super::AccountService;
use super::sync_plan::{GraphPlan, PlanError};
use crate::{
    AppError, ErrorCode,
    storage::{
        bodies::BodyIdentity,
        graph::{GraphFolderCursor, GraphItemRecord},
        messages::SyncTarget,
    },
};

impl AccountService {
    pub(crate) fn graph_observed<'a>(
        &mut self,
        target: &SyncTarget,
        items: impl ExactSizeIterator<
            Item = (
                &'a String,
                &'a Option<String>,
                crate::storage::exchange::Observation<'a>,
            ),
        >,
    ) -> Result<Option<Vec<GraphItemRecord>>, AppError> {
        self.storage.graph_observed(
            target,
            items.map(|(id, key, content)| (id, key, Some(content))),
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn graph_assign(
        &mut self,
        target: &SyncTarget,
        items: &[(String, Option<String>)],
    ) -> Result<Option<Vec<GraphItemRecord>>, AppError> {
        self.storage.graph_assign(target, items)
    }

    pub(crate) fn graph_item(
        &self,
        target: &SyncTarget,
        uid: u32,
    ) -> Result<Option<GraphItemRecord>, AppError> {
        self.storage.graph_item(target, uid)
    }

    pub(crate) fn graph_uids_for_remote_ids(
        &self,
        target: &SyncTarget,
        remote_ids: &[String],
    ) -> Result<Vec<u32>, AppError> {
        self.storage.graph_uids_for_remote_ids(target, remote_ids)
    }

    pub(crate) fn graph_message_id(
        &self,
        target: &SyncTarget,
        uid: u32,
    ) -> Result<Option<String>, AppError> {
        self.storage.graph_message_id(target, uid)
    }

    pub(crate) fn graph_folder_cursor(
        &self,
        target: &SyncTarget,
    ) -> Result<Option<GraphFolderCursor>, AppError> {
        self.storage.graph_folder_cursor(target)
    }

    pub(crate) fn set_graph_folder_cursor(
        &mut self,
        target: &SyncTarget,
        cursor: &GraphFolderCursor,
        updated_at: &str,
    ) -> Result<bool, AppError> {
        self.storage
            .set_graph_folder_cursor(target, cursor, updated_at)
    }

    pub(crate) fn clear_graph_folder_delta(
        &mut self,
        target: &SyncTarget,
        updated_at: &str,
    ) -> Result<bool, AppError> {
        self.storage.clear_graph_folder_delta(target, updated_at)
    }

    /// Prepare an on-demand Graph MIME read without letting a missing mapping
    /// fall through to IMAP.
    pub(crate) fn graph_read_plan(
        &self,
        identity: &BodyIdentity,
    ) -> Result<Option<(GraphPlan, GraphItemRecord)>, PlanError> {
        let Some(plan) = self.graph_plan(&identity.account_id)? else {
            return Ok(None);
        };
        if plan.mailbox_source_id != identity.mailbox_source_id || !self.body_current(identity)? {
            return Err(AppError::new(ErrorCode::NotFound).into());
        }
        let target = SyncTarget {
            account_id: identity.account_id.clone(),
            mailbox_source_id: identity.mailbox_source_id.clone(),
            folder_id: identity.folder_id.clone(),
            uid_validity: identity.uid_validity,
        };
        let item = self
            .graph_item(&target, identity.uid)?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        Ok(Some((plan, item)))
    }
}
