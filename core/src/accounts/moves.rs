//! The account service's side of moves to another folder; the rules live in
//! [`crate::storage::moves`].
use chrono::{DateTime, Duration, Utc};

use super::AccountService;
use crate::error::AppError;
use crate::storage::moves::{MoveMode, PendingMove, ScheduledMove};

impl AccountService {
    pub(crate) fn schedule_move(
        &mut self,
        message_ids: &[String],
        target_folder_id: &str,
        mode: MoveMode<'_>,
        now: DateTime<Utc>,
        delay: Duration,
    ) -> Result<ScheduledMove, AppError> {
        self.storage
            .schedule_move(message_ids, target_folder_id, mode, now, delay)
    }

    pub(crate) fn cancel_move(&mut self, batch_id: &str) -> Result<String, AppError> {
        self.storage.cancel_move(batch_id)
    }

    pub(crate) fn cancel_move_for_accounts(
        &mut self,
        batch_id: &str,
        allowed: impl Fn(&str) -> bool,
    ) -> Result<(String, Vec<String>), AppError> {
        self.storage.cancel_move_for_accounts(batch_id, allowed)
    }

    pub(crate) fn claim_due_moves(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(Vec<PendingMove>, u32, u32), AppError> {
        self.storage.claim_due_moves(account_id, now)
    }

    pub(crate) fn next_move_due(
        &self,
        account_id: &str,
    ) -> Result<Option<DateTime<Utc>>, AppError> {
        self.storage.next_move_due(account_id)
    }
}
