//! MailxCore facade for L0 `.ics` items, per-item user states, L1 context,
//! and validated `.ics` / task text generation.
use std::collections::HashMap;

use crate::{
    AppError, CoreEvent, ErrorCode, MailChangeSource, MailStateChangeKind, MailStateChanged,
    MailxCore,
    mail::{
        action_items::{
            ActionItemExportInput, ActionItemStatus, DetectedActionItem, format_task_text,
        },
        calendar,
    },
    storage::action_items::{
        ActionItemStatusRestoreRow, CalendarItemsQueryOutcome, CalendarQueryParams,
    },
};

impl MailxCore {
    pub async fn email_calendar_items(
        &self,
        email_id: String,
    ) -> Result<Vec<DetectedActionItem>, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || core.accounts()?.email_calendar_items(&email_id))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    pub async fn set_action_item_status(
        &self,
        email_id: String,
        item_id: String,
        status: ActionItemStatus,
    ) -> Result<(), AppError> {
        if email_id.trim().is_empty() || item_id.trim().is_empty() || item_id.len() > 128 {
            return Err(AppError::validation("actionItem.id"));
        }
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            core.accounts()?
                .action_state_set(&email_id, &item_id, status)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    pub async fn email_action_states(
        &self,
        email_id: String,
    ) -> Result<HashMap<String, ActionItemStatus>, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || core.accounts()?.action_states_for_message(&email_id))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    pub async fn email_l1_context(
        &self,
        email_id: String,
    ) -> Result<(String, Option<String>), AppError> {
        let core = self.clone();
        // Served on every body document request: a read-only snapshot keeps
        // opening a message from waiting behind a synchronization write.
        tokio::task::spawn_blocking(move || core.read_accounts()?.email_l1_context(&email_id))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// Re-validates a user-edited action item and generates a safe RFC 5545
    /// `.ics` document (`METHOD:PUBLISH`, no attendees/alarms).
    pub fn generate_action_item_ics(input: &ActionItemExportInput) -> Result<String, AppError> {
        calendar::generate_ics(input)
    }

    /// Formats a user-edited task as clean plain text for clipboard copying.
    pub fn format_action_item_task_text(input: &ActionItemExportInput) -> Result<String, AppError> {
        let text = format_task_text(input);
        if text.trim().is_empty() {
            return Err(AppError::validation("actionItem.title"));
        }
        Ok(text)
    }

    pub(crate) fn query_calendar_items(
        &self,
        params: &CalendarQueryParams,
    ) -> Result<CalendarItemsQueryOutcome, AppError> {
        self.read_accounts()?.query_calendar_items(params)
    }

    pub(crate) fn set_action_items_status_with_restores(
        &self,
        items: &[(String, String)],
        status: ActionItemStatus,
        account_ids: Vec<String>,
        source: MailChangeSource,
    ) -> Result<(u32, u32, Vec<ActionItemStatusRestoreRow>), AppError> {
        let (processed_count, changed_count, restores) = self
            .accounts()?
            .set_action_items_status_with_restores(items, status)?;
        if changed_count > 0 {
            let mut email_ids: Vec<String> = Vec::new();
            for row in &restores {
                if !email_ids.contains(&row.email_id) {
                    email_ids.push(row.email_id.clone());
                }
            }
            self.events
                .emit(&CoreEvent::MailStateChanged(MailStateChanged {
                    account_ids,
                    email_ids,
                    source,
                    kind: MailStateChangeKind::ActionItems,
                    changed_count,
                    undo_token: None,
                }));
        }
        Ok((processed_count, changed_count, restores))
    }
}
