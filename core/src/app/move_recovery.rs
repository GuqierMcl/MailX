//! Shared host commands. Reading a recovery entry never runs a normal body
//! fetch or infers a new remote locator from user input.
use super::MailxCore;
use crate::{
    AppError, DiscardMoveFlag, MoveBatchKey, MoveBatchPage, MoveBatchQuery, MoveDetailPage,
    MoveDetailQuery, MoveOriginal, SaveMoveOriginal,
    storage::{
        Flag,
        moves::recovery::{CopyResult, RecoveryKey},
    },
};

fn version(value: &str) -> Result<i64, AppError> {
    value
        .parse::<i64>()
        .ok()
        .filter(|&n| n > 0 && n.to_string() == value)
        .ok_or_else(|| AppError::validation("version"))
}

impl TryFrom<MoveOriginal> for RecoveryKey {
    type Error = AppError;
    fn try_from(original: MoveOriginal) -> Result<Self, Self::Error> {
        Ok(Self {
            account: original.batch.account_id,
            batch: original.batch.batch_id,
            version: version(&original.batch.version)?,
            message: original.email_id,
        })
    }
}

impl MailxCore {
    fn move_changed(&self, account: String) {
        self.rethread_notify.notify_one();
        self.events.emit(&crate::events::CoreEvent::Moves(
            crate::MessagesMoved::refresh(account),
        ));
    }

    pub fn move_batches(&self, query: MoveBatchQuery) -> Result<MoveBatchPage, AppError> {
        self.read_accounts()?.storage().move_batches(&query)
    }

    pub fn move_details(&self, query: MoveDetailQuery) -> Result<MoveDetailPage, AppError> {
        self.read_accounts()?.storage().move_details(&query)
    }

    pub fn claim_move_notice(&self, batch: MoveBatchKey) -> Result<bool, AppError> {
        let claimed = self.accounts()?.storage_mut().claim_move_notice(&batch)?;
        if claimed {
            self.move_changed(batch.account_id);
        }
        Ok(claimed)
    }

    pub fn recheck_move(&self, original: MoveOriginal) -> Result<bool, AppError> {
        let key = RecoveryKey::try_from(original)?;
        let scheduled = self.accounts()?.storage_mut().request_move_check(&key)?;
        if scheduled {
            self.sync.wake(&key.account);
        }
        Ok(scheduled)
    }

    /// An absent id indicates a committed copy that was subsequently removed.
    pub fn save_move_original(
        &self,
        request: SaveMoveOriginal,
    ) -> Result<Option<String>, AppError> {
        let key = RecoveryKey::try_from(request.original)?;
        let copy = self.read_accounts()?.storage().prepare_recovery_copy(
            key,
            &request.target_folder_id,
            &request.request_id,
        )?;
        let result = self.accounts()?.storage_mut().commit_recovery_copy(&copy)?;
        Ok(match result {
            CopyResult::Saved(id) => Some(id),
            CopyResult::Removed => None,
        })
    }

    pub fn discard_move_flag(&self, request: DiscardMoveFlag) -> Result<bool, AppError> {
        let key = RecoveryKey::try_from(request.original)?;
        let flag = Flag::parse(&request.flag).ok_or_else(|| AppError::validation("flag"))?;
        let changed = self.accounts()?.storage_mut().discard_move_flag(
            &key,
            flag,
            version(&request.operation)?,
        )?;
        if changed {
            self.move_changed(key.account);
        }
        Ok(changed)
    }

    pub fn unlink_move_action(
        &self,
        original: MoveOriginal,
        item_id: &str,
    ) -> Result<(), AppError> {
        let key = RecoveryKey::try_from(original)?;
        self.accounts()?
            .storage_mut()
            .unlink_move_action(&key, item_id)?;
        self.move_changed(key.account);
        Ok(())
    }

    pub fn clear_move_pin(&self, original: MoveOriginal) -> Result<bool, AppError> {
        let key = RecoveryKey::try_from(original)?;
        let changed = self.accounts()?.storage_mut().clear_move_pin(&key)?;
        if changed {
            self.move_changed(key.account);
        }
        Ok(changed)
    }
}
