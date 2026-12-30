//! Local-only snooze, watch-for-reply, and unified reminder operations,
//! including precise restoration receipts.
use chrono::{Duration, SecondsFormat, Utc};

use super::AccountService;
use super::messages::normalized_time;
use crate::error::AppError;
use crate::mail::RemindersSnapshot;
use crate::storage::archives::ArchiveEffects;
use crate::storage::reply_watches::{
    DismissRemindersCapture, ReplyWatchChange, ReplyWatchEntry, ToolReminderKindRow,
    ToolRemindersResult,
};
use crate::storage::set_aside::{SetAsideChange, SetAsideEntry};
use crate::storage::snoozes::{AwakenedSnooze, SnoozeChange, SnoozeEntry};

const MAX_REMINDER_DAYS: i64 = 366;

fn now_utc() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn max_reminder_utc() -> String {
    (Utc::now() + Duration::days(MAX_REMINDER_DAYS)).to_rfc3339_opts(SecondsFormat::Millis, true)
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

    pub(crate) fn change_set_aside(
        &mut self,
        ids: &[String],
        set_aside: bool,
        partial: bool,
    ) -> Result<SetAsideChange, AppError> {
        let now = now_utc();
        self.storage.change_set_aside(ids, set_aside, partial, &now)
    }

    pub(crate) fn restore_set_aside(
        &mut self,
        entries: &[SetAsideEntry],
    ) -> Result<ArchiveEffects, AppError> {
        self.storage.restore_set_aside(entries)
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

    pub(crate) fn change_reply_watch(
        &mut self,
        ids: &[String],
        due_at: Option<&str>,
        partial: bool,
    ) -> Result<ReplyWatchChange, AppError> {
        let now = now_utc();
        let max_due = max_reminder_utc();
        let until = match due_at {
            Some(raw) => {
                let normalized = normalized_time(raw, "dueAt")?;
                if normalized <= now || normalized > max_due {
                    return Err(AppError::validation("dueAt"));
                }
                Some(normalized)
            }
            None => None,
        };
        self.storage
            .change_reply_watch(ids, until.as_deref(), partial, &now)
    }

    pub(crate) fn restore_reply_watch(
        &mut self,
        entries: &[ReplyWatchEntry],
    ) -> Result<ArchiveEffects, AppError> {
        self.storage.restore_reply_watch(entries)
    }

    pub(crate) fn reminders_snapshot(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<RemindersSnapshot, AppError> {
        self.storage.reminders_snapshot(account_ids)
    }

    pub(crate) fn dismiss_reminders(
        &mut self,
        reminder_ids: &[String],
        email_ids: &[String],
    ) -> Result<ArchiveEffects, AppError> {
        self.storage.dismiss_reminders(reminder_ids, email_ids)
    }

    pub(crate) fn snooze_reminder_by_id(
        &mut self,
        reminder_id: &str,
        due_at: &str,
    ) -> Result<ArchiveEffects, AppError> {
        let now = now_utc();
        let max_due = max_reminder_utc();
        let normalized = normalized_time(due_at, "dueAt")?;
        if normalized <= now || normalized > max_due {
            return Err(AppError::validation("dueAt"));
        }
        self.storage
            .snooze_reminder_by_id(reminder_id, &normalized, &now)
    }

    pub(crate) fn badge_extra_due_reminder_count(
        &self,
        excluded_accounts: &[String],
        main_list_only: bool,
    ) -> Result<u32, AppError> {
        self.storage
            .badge_extra_due_reminder_count(excluded_accounts, main_list_only)
    }

    #[allow(dead_code)]
    pub(crate) fn next_snooze_due(&self) -> Result<Option<String>, AppError> {
        self.storage.next_snooze_due()
    }

    #[allow(dead_code)]
    pub(crate) fn wake_due_snoozes(&mut self, now: &str) -> Result<Vec<AwakenedSnooze>, AppError> {
        self.storage.wake_due_snoozes(now)
    }

    pub(crate) fn has_due_reminders(&self, now: &str) -> Result<bool, AppError> {
        self.storage.has_due_reminders(now)
    }

    pub(crate) fn next_reminder_due(&self, now: &str) -> Result<Option<String>, AppError> {
        self.storage.next_reminder_due(now)
    }

    pub(crate) fn wake_and_collect_due_reminders(
        &mut self,
        now: &str,
    ) -> Result<crate::storage::reply_watches::WakeRemindersOutcome, AppError> {
        self.storage.wake_and_collect_due_reminders(now)
    }

    pub(crate) fn list_tool_reminders(
        &self,
        account_ids: Option<&[String]>,
        kind: Option<ToolReminderKindRow>,
        state_due: Option<bool>,
        limit: usize,
    ) -> Result<ToolRemindersResult, AppError> {
        let now_dt = Utc::now();
        let now = now_dt.to_rfc3339_opts(SecondsFormat::Millis, true);
        let since_14d = (now_dt - Duration::days(14)).to_rfc3339_opts(SecondsFormat::Millis, true);
        self.storage
            .list_tool_reminders(account_ids, kind, state_due, limit, &now, &since_14d)
    }

    pub(crate) fn watchable_email_account_id(
        &self,
        email_id: &str,
    ) -> Result<(String, Option<String>), AppError> {
        self.storage.watchable_email_account_id(email_id)
    }

    pub(crate) fn resolve_tool_reminder_subject(
        &self,
        reminder_id: &str,
    ) -> Result<Option<(String, String)>, AppError> {
        self.storage.resolve_tool_reminder_subject(reminder_id)
    }

    pub(crate) fn dismiss_reminders_capturing_undo(
        &mut self,
        reminder_ids: &[String],
        email_ids: &[String],
    ) -> Result<DismissRemindersCapture, AppError> {
        let now = now_utc();
        self.storage
            .dismiss_reminders_capturing_undo(reminder_ids, email_ids, &now)
    }
}
