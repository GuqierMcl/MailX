//! Local-only snooze operations, including precise restoration receipts.
use chrono::{SecondsFormat, Utc};

use super::AccountService;
use super::messages::normalized_time;
use crate::error::AppError;
use crate::storage::archives::ArchiveEffects;
use crate::storage::snoozes::{AwakenedSnooze, SnoozeChange, SnoozeEntry};

fn now_utc() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl AccountService {
    pub(crate) fn change_snooze(
        &mut self,
        ids: &[String],
        snoozed_until: Option<&str>,
        partial: bool,
    ) -> Result<SnoozeChange, AppError> {
        let now = now_utc();
        let until = match snoozed_until {
            Some(raw) => {
                let normalized = normalized_time(raw, "snoozedUntil")?;
                if normalized <= now {
                    return Err(AppError::validation("snoozedUntil"));
                }
                Some(normalized)
            }
            None => None,
        };
        self.storage
            .change_snooze(ids, until.as_deref(), partial, &now)
    }

    pub(crate) fn restore_snooze(
        &mut self,
        entries: &[SnoozeEntry],
    ) -> Result<ArchiveEffects, AppError> {
        self.storage.restore_snooze(entries)
    }

    pub(crate) fn acknowledge_snooze_by_ids(
        &mut self,
        ids: &[String],
    ) -> Result<ArchiveEffects, AppError> {
        self.storage.acknowledge_snooze_by_ids(ids)
    }

    pub(crate) fn set_reply_dismissed(
        &mut self,
        ids: &[String],
        dismissed: bool,
    ) -> Result<ArchiveEffects, AppError> {
        let now = now_utc();
        self.storage.set_reply_dismissed(ids, dismissed, &now)
    }

    pub(crate) fn next_snooze_due(&self) -> Result<Option<String>, AppError> {
        self.storage.next_snooze_due()
    }

    pub(crate) fn wake_due_snoozes(&mut self, now: &str) -> Result<Vec<AwakenedSnooze>, AppError> {
        self.storage.wake_due_snoozes(now)
    }
}
