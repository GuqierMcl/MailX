//! Local-only snooze application service, undo receipts, and background wakeup worker.
use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat, Utc};
use tokio::runtime::Handle;
use tokio::sync::Notify;

use super::MailxCore;
use crate::accounts::AccountService;
use crate::events::{
    CoreEvent, Events, MailChangeSource, MailStateChangeKind, MailStateChanged, RemindersDue,
};
use crate::mail::{ReminderItem, RemindersSnapshot};
use crate::storage::archives::ArchiveKey;
use crate::storage::reply_watches::{ReplyWatchEntry, ToolReminderKindRow, ToolRemindersResult};
use crate::storage::set_aside::SetAsideEntry;
use crate::storage::snoozes::SnoozeEntry;
use crate::{AppError, ErrorCode};

const UNDO_LIFETIME: Duration = Duration::from_secs(10 * 60);
const MAX_UNDO_RECEIPTS: usize = 100;
/// Poll ceiling so system sleep/wake or clock jumps are caught promptly without
/// relying solely on long tokio timers.
const MAX_SLEEP: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct SnoozeOutcome {
    pub processed_count: u32,
    pub changed_count: u32,
    /// For the trusted host UI only.
    pub undo_token: Option<String>,
    /// Ids a `partial` request skipped, in input order; always empty otherwise.
    pub skipped_ids: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DismissRemindersOutcome {
    pub changed_count: u32,
    pub email_ids: Vec<String>,
    pub snooze_undo_token: Option<String>,
    pub watch_reply_undo_token: Option<String>,
    pub awaiting_reply_email_ids: Vec<String>,
}

#[derive(Clone, Debug, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct SetAsideOutcome {
    pub processed_count: u32,
    pub changed_count: u32,
    /// For the trusted host UI only. Tool results must not expose this token.
    pub undo_token: Option<String>,
    /// Ids a `partial` request skipped, in input order; always empty otherwise.
    pub skipped_ids: Vec<String>,
}

struct SetAsideUndoReceipt {
    token: String,
    expires_at: Instant,
    keys: BTreeSet<ArchiveKey>,
    entries: Vec<SetAsideEntry>,
}

#[derive(Default)]
pub(super) struct SetAsideUndoRegistry {
    receipts: VecDeque<SetAsideUndoReceipt>,
}

impl SetAsideUndoRegistry {
    fn prune(&mut self) {
        let now = Instant::now();
        self.receipts.retain(|r| r.expires_at > now);
    }

    pub(super) fn invalidate(&mut self, keys: &BTreeSet<ArchiveKey>) {
        self.prune();
        self.receipts.retain(|r| r.keys.is_disjoint(keys));
    }

    fn add(&mut self, entries: Vec<SetAsideEntry>) -> String {
        while self.receipts.len() >= MAX_UNDO_RECEIPTS {
            self.receipts.pop_front();
        }
        let token = uuid::Uuid::new_v4().to_string();
        self.receipts.push_back(SetAsideUndoReceipt {
            token: token.clone(),
            expires_at: Instant::now() + UNDO_LIFETIME,
            keys: entries.iter().map(|entry| entry.key.clone()).collect(),
            entries,
        });
        token
    }
}

struct SnoozeUndoReceipt {
    token: String,
    expires_at: Instant,
    keys: BTreeSet<ArchiveKey>,
    entries: Vec<SnoozeEntry>,
}

#[derive(Default)]
pub(super) struct SnoozeUndoRegistry {
    receipts: VecDeque<SnoozeUndoReceipt>,
}

struct WatchReplyUndoReceipt {
    token: String,
    expires_at: Instant,
    keys: BTreeSet<ArchiveKey>,
    entries: Vec<ReplyWatchEntry>,
}

#[derive(Default)]
pub(super) struct WatchReplyUndoRegistry {
    receipts: VecDeque<WatchReplyUndoReceipt>,
}

impl WatchReplyUndoRegistry {
    fn prune(&mut self) {
        let now = Instant::now();
        self.receipts.retain(|r| r.expires_at > now);
    }

    pub(super) fn invalidate(&mut self, keys: &BTreeSet<ArchiveKey>) {
        self.prune();
        self.receipts.retain(|r| r.keys.is_disjoint(keys));
    }

    fn add(&mut self, entries: Vec<ReplyWatchEntry>) -> String {
        while self.receipts.len() >= MAX_UNDO_RECEIPTS {
            self.receipts.pop_front();
        }
        let token = uuid::Uuid::new_v4().to_string();
        self.receipts.push_back(WatchReplyUndoReceipt {
            token: token.clone(),
            expires_at: Instant::now() + UNDO_LIFETIME,
            keys: entries.iter().map(|entry| entry.key.clone()).collect(),
            entries,
        });
        token
    }
}

impl SnoozeUndoRegistry {
    fn prune(&mut self) {
        let now = Instant::now();
        self.receipts.retain(|r| r.expires_at > now);
    }

    pub(super) fn invalidate(&mut self, keys: &BTreeSet<ArchiveKey>) {
        self.prune();
        self.receipts.retain(|r| r.keys.is_disjoint(keys));
    }

    fn add(&mut self, entries: Vec<SnoozeEntry>) -> String {
        while self.receipts.len() >= MAX_UNDO_RECEIPTS {
            self.receipts.pop_front();
        }
        let token = uuid::Uuid::new_v4().to_string();
        self.receipts.push_back(SnoozeUndoReceipt {
            token: token.clone(),
            expires_at: Instant::now() + UNDO_LIFETIME,
            keys: entries.iter().map(|entry| entry.key.clone()).collect(),
            entries,
        });
        token
    }
}

/// Background worker that wakes snoozed messages when their `snoozed_until`
/// arrives — including overdue messages that came due while MailX was closed.
pub(super) struct SnoozeManager {
    notify: Arc<Notify>,
    stop: Arc<AtomicBool>,
    task: tokio::task::AbortHandle,
}

impl SnoozeManager {
    pub(super) fn new(
        service: &Arc<Mutex<AccountService>>,
        maintenance: Arc<Notify>,
        readers: Option<&Arc<crate::accounts::ReadServicePool>>,
        runtime: Handle,
        events: Events,
    ) -> Self {
        let weak: Weak<Mutex<AccountService>> = Arc::downgrade(service);
        let weak_readers: Option<Weak<crate::accounts::ReadServicePool>> =
            readers.map(Arc::downgrade);
        let notify = Arc::new(Notify::new());
        let stop = Arc::new(AtomicBool::new(false));
        let loop_notify = notify.clone();
        let loop_stop = stop.clone();
        let task = runtime
            .spawn(async move {
                loop {
                    if loop_stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let Some(service) = weak.upgrade() else {
                        return;
                    };
                    let readers = weak_readers.as_ref().and_then(Weak::upgrade);
                    let next_due =
                        wake_and_next_due(service, readers, events.clone(), &maintenance).await;
                    if loop_stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let wait = next_wait(next_due.as_deref());
                    tokio::select! {
                        _ = loop_notify.notified() => {}
                        _ = tokio::time::sleep(wait) => {}
                    }
                }
            })
            .abort_handle();
        Self { notify, stop, task }
    }

    pub(super) fn wake(&self) {
        self.notify.notify_one();
    }

    pub(super) fn shutdown(&self) -> Vec<tokio::task::AbortHandle> {
        self.stop.store(true, Ordering::Relaxed);
        self.notify.notify_waiters();
        self.task.abort();
        vec![self.task.clone()]
    }
}

fn next_wait(next_due: Option<&str>) -> Duration {
    let Some(due_str) = next_due else {
        return MAX_SLEEP;
    };
    let Ok(due) = DateTime::parse_from_rfc3339(due_str) else {
        return MAX_SLEEP;
    };
    let delta = due.with_timezone(&Utc) - Utc::now();
    match delta.to_std() {
        Ok(d) => d.min(MAX_SLEEP).max(Duration::from_millis(50)),
        Err(_) => Duration::from_millis(50),
    }
}

type ReminderWakeResult = (Vec<ReminderItem>, Vec<String>, Vec<String>, Option<String>);

async fn wake_and_next_due(
    service: Arc<Mutex<AccountService>>,
    readers: Option<Arc<crate::accounts::ReadServicePool>>,
    events: Events,
    maintenance: &Notify,
) -> Option<String> {
    let step = tokio::task::spawn_blocking(move || -> Result<ReminderWakeResult, AppError> {
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        if let Some(readers) = readers {
            let reader = readers.checkout()?;
            if !reader.has_due_reminders(&now)? {
                let next_due = reader.next_reminder_due(&now)?;
                return Ok((Vec::new(), Vec::new(), Vec::new(), next_due));
            }
        }
        let mut guard = crate::accounts::lock_service(&service);
        let (due_items, account_ids, email_ids) = guard.wake_and_collect_due_reminders(&now)?;
        let next_due = guard.next_reminder_due(&now)?;
        Ok((due_items, account_ids, email_ids, next_due))
    })
    .await;

    let Ok(Ok((mut due_items, mut account_ids, email_ids, next_due))) = step else {
        return None;
    };

    if !account_ids.is_empty() || !due_items.is_empty() {
        maintenance.notify_one();
        account_ids.sort();
        account_ids.dedup();
        let state_count = u32::try_from(due_items.len().max(email_ids.len())).unwrap_or(u32::MAX);
        events.emit(&CoreEvent::MailStateChanged(MailStateChanged {
            account_ids,
            email_ids,
            source: MailChangeSource::User,
            kind: MailStateChangeKind::ReminderDue,
            changed_count: state_count,
            undo_token: None,
        }));
        if !due_items.is_empty() {
            let count = u32::try_from(due_items.len()).unwrap_or(u32::MAX);
            due_items.truncate(500);
            events.emit(&CoreEvent::RemindersDue(RemindersDue {
                count,
                items: due_items,
            }));
        }
    }

    next_due
}

impl MailxCore {
    pub fn change_email_snooze(
        &self,
        email_ids: &[String],
        snoozed_until: Option<&str>,
        source: MailChangeSource,
    ) -> Result<SnoozeOutcome, AppError> {
        self.change_email_snooze_partial(email_ids, snoozed_until, false, source)
    }

    /// Snoozes (`snoozed_until = Some(...)`) or unsnoozes (`None`) visible inbox
    /// messages atomically. Lock order is always `service` -> `archive_undo` -> `snooze_undo` -> `set_aside_undo`.
    pub fn change_email_snooze_partial(
        &self,
        email_ids: &[String],
        snoozed_until: Option<&str>,
        partial: bool,
        source: MailChangeSource,
    ) -> Result<SnoozeOutcome, AppError> {
        let mut service = self.accounts()?;
        let mut archive_registry = self
            .archive_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut snooze_registry = self
            .snooze_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut set_aside_registry = self
            .set_aside_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let changed = service.change_snooze(email_ids, snoozed_until, partial)?;
        archive_registry.invalidate(&changed.touched_keys);
        snooze_registry.invalidate(&changed.touched_keys);
        set_aside_registry.invalidate(&changed.touched_keys);
        let undo_token = if !changed.entries.is_empty() {
            Some(snooze_registry.add(changed.entries))
        } else {
            None
        };
        let outcome = SnoozeOutcome {
            processed_count: changed.processed_count,
            changed_count: changed.effects.changed_count,
            undo_token: undo_token.clone(),
            skipped_ids: changed.skipped_ids,
        };
        drop(set_aside_registry);
        drop(snooze_registry);
        drop(archive_registry);
        drop(service);
        self.snooze.wake();
        self.emit_mail_state(
            changed.effects,
            source,
            if snoozed_until.is_some() {
                MailStateChangeKind::Snooze
            } else {
                MailStateChangeKind::Unsnooze
            },
            undo_token,
        );
        Ok(outcome)
    }

    /// Restores the snooze (and any cleared archive/set-aside) state changed by a prior snooze receipt.
    pub fn undo_email_snooze(&self, token: &str) -> Result<(), AppError> {
        if uuid::Uuid::parse_str(token).is_err() {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let mut service = self.accounts()?;
        let mut archive_registry = self
            .archive_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut snooze_registry = self
            .snooze_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut set_aside_registry = self
            .set_aside_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        snooze_registry.prune();
        let receipt = snooze_registry
            .receipts
            .iter()
            .find(|r| r.token == token)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let affected = service.restore_snooze(&receipt.entries)?;
        let keys = receipt.keys.clone();
        archive_registry.invalidate(&keys);
        snooze_registry.invalidate(&keys);
        set_aside_registry.invalidate(&keys);
        drop(set_aside_registry);
        drop(snooze_registry);
        drop(archive_registry);
        drop(service);
        self.snooze.wake();
        self.emit_mail_state(
            affected,
            MailChangeSource::User,
            MailStateChangeKind::UndoSnooze,
            None,
        );
        Ok(())
    }

    pub fn change_email_set_aside(
        &self,
        email_ids: &[String],
        set_aside: bool,
        source: MailChangeSource,
    ) -> Result<SetAsideOutcome, AppError> {
        self.change_email_set_aside_partial(email_ids, set_aside, false, source)
    }

    /// Sets aside (`set_aside = true`) or returns to Inbox (`false`) visible inbox
    /// messages atomically. Lock order is always `service` -> `archive_undo` -> `snooze_undo` -> `set_aside_undo`.
    pub fn change_email_set_aside_partial(
        &self,
        email_ids: &[String],
        set_aside: bool,
        partial: bool,
        source: MailChangeSource,
    ) -> Result<SetAsideOutcome, AppError> {
        let mut service = self.accounts()?;
        let mut archive_registry = self
            .archive_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut snooze_registry = self
            .snooze_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut set_aside_registry = self
            .set_aside_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let changed = service.change_set_aside(email_ids, set_aside, partial)?;
        archive_registry.invalidate(&changed.touched_keys);
        snooze_registry.invalidate(&changed.touched_keys);
        set_aside_registry.invalidate(&changed.touched_keys);
        let undo_token = if !changed.entries.is_empty() {
            Some(set_aside_registry.add(changed.entries))
        } else {
            None
        };
        let outcome = SetAsideOutcome {
            processed_count: changed.processed_count,
            changed_count: changed.effects.changed_count,
            undo_token: undo_token.clone(),
            skipped_ids: changed.skipped_ids,
        };
        drop(set_aside_registry);
        drop(snooze_registry);
        drop(archive_registry);
        drop(service);
        self.snooze.wake();
        self.emit_mail_state(
            changed.effects,
            source,
            if set_aside {
                MailStateChangeKind::SetAside
            } else {
                MailStateChangeKind::UnsetAside
            },
            undo_token,
        );
        Ok(outcome)
    }

    /// Restores the set-aside (and any cleared archive/snooze) state changed by a prior receipt.
    pub fn undo_email_set_aside(&self, token: &str) -> Result<(), AppError> {
        if uuid::Uuid::parse_str(token).is_err() {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let mut service = self.accounts()?;
        let mut archive_registry = self
            .archive_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut snooze_registry = self
            .snooze_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut set_aside_registry = self
            .set_aside_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        set_aside_registry.prune();
        let receipt = set_aside_registry
            .receipts
            .iter()
            .find(|r| r.token == token)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let affected = service.restore_set_aside(&receipt.entries)?;
        let keys = receipt.keys.clone();
        archive_registry.invalidate(&keys);
        snooze_registry.invalidate(&keys);
        set_aside_registry.invalidate(&keys);
        drop(set_aside_registry);
        drop(snooze_registry);
        drop(archive_registry);
        drop(service);
        self.snooze.wake();
        self.emit_mail_state(
            affected,
            MailChangeSource::User,
            MailStateChangeKind::UndoSetAside,
            None,
        );
        Ok(())
    }

    /// Dismisses the pending-reminder cue on awakened inbox messages while
    /// preserving `awakened_at` so they stay in Today's Inbox without jumping.
    pub fn acknowledge_email_snooze(&self, email_ids: &[String]) -> Result<(), AppError> {
        let mut seen = std::collections::HashSet::with_capacity(email_ids.len());
        let unique: Vec<String> = email_ids
            .iter()
            .filter(|id| seen.insert(id.as_str()))
            .cloned()
            .collect();
        if unique.is_empty() || unique.len() > crate::mail::MAX_SELECTION as usize {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let mut service = self.accounts()?;
        let affected = service.acknowledge_snooze_by_ids(&unique)?;
        drop(service);
        self.emit_mail_state(
            affected,
            MailChangeSource::User,
            MailStateChangeKind::SnoozeAwakened,
            None,
        );
        Ok(())
    }

    /// Marks or clears local "Awaiting reply" dismissals for the given inbox emails.
    pub fn set_email_reply_dismissed(
        &self,
        email_ids: &[String],
        dismissed: bool,
    ) -> Result<(), AppError> {
        let mut seen = std::collections::HashSet::with_capacity(email_ids.len());
        let unique: Vec<String> = email_ids
            .iter()
            .filter(|id| seen.insert(id.as_str()))
            .cloned()
            .collect();
        if unique.is_empty() || unique.len() > crate::mail::MAX_SELECTION as usize {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let mut service = self.accounts()?;
        let affected = service.set_reply_dismissed(&unique, dismissed)?;
        drop(service);
        self.emit_mail_state(
            affected,
            MailChangeSource::User,
            MailStateChangeKind::Flags,
            None,
        );
        Ok(())
    }

    /// Enables (`due_at = Some(...)`) or clears (`None`) Watch-for-Reply tracking
    /// on sent/own-sent messages (`messages.id` or `local-sent:<outbox_id>`).
    pub fn change_email_watch_reply_partial(
        &self,
        email_ids: &[String],
        due_at: Option<&str>,
        partial: bool,
        source: MailChangeSource,
    ) -> Result<SnoozeOutcome, AppError> {
        let mut service = self.accounts()?;
        let mut watch_registry = self
            .watch_reply_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let changed = service.change_reply_watch(email_ids, due_at, partial)?;
        watch_registry.invalidate(&changed.touched_keys);
        let undo_token = if !changed.entries.is_empty() {
            Some(watch_registry.add(changed.entries))
        } else {
            None
        };
        let outcome = SnoozeOutcome {
            processed_count: changed.processed_count,
            changed_count: changed.effects.changed_count,
            undo_token: undo_token.clone(),
            skipped_ids: changed.skipped_ids,
        };
        drop(watch_registry);
        drop(service);
        self.snooze.wake();
        self.emit_mail_state(
            changed.effects,
            source,
            if due_at.is_some() {
                MailStateChangeKind::WatchReply
            } else {
                MailStateChangeKind::UnwatchReply
            },
            undo_token,
        );
        Ok(outcome)
    }

    /// Restores the Watch-for-Reply state changed by a prior receipt.
    pub fn undo_email_watch_reply(&self, token: &str) -> Result<(), AppError> {
        if uuid::Uuid::parse_str(token).is_err() {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let mut service = self.accounts()?;
        let mut watch_registry = self
            .watch_reply_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        watch_registry.prune();
        let receipt = watch_registry
            .receipts
            .iter()
            .find(|r| r.token == token)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let affected = service.restore_reply_watch(&receipt.entries)?;
        let keys = receipt.keys.clone();
        watch_registry.invalidate(&keys);
        drop(watch_registry);
        drop(service);
        self.snooze.wake();
        self.emit_mail_state(
            affected,
            MailChangeSource::User,
            MailStateChangeKind::UndoWatchReply,
            None,
        );
        Ok(())
    }

    /// Returns currently due reminders and upcoming reminder counts across the
    /// requested accounts (or all accounts when `account_ids` is `None`).
    pub fn list_reminders(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<RemindersSnapshot, AppError> {
        if let Some(ids) = account_ids {
            for id in ids {
                if uuid::Uuid::parse_str(id).is_err() {
                    return Err(AppError::validation("accountIds"));
                }
            }
        }
        self.read_accounts()?.reminders_snapshot(account_ids)
    }

    /// Unified reminder dismissal ("已知悉 / 结束关注") for snooze and watch-reply items.
    pub fn dismiss_reminders(
        &self,
        reminder_ids: &[String],
        email_ids: &[String],
    ) -> Result<(), AppError> {
        if (reminder_ids.is_empty() && email_ids.is_empty())
            || reminder_ids.len() + email_ids.len() > crate::mail::MAX_SELECTION as usize
        {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let mut service = self.accounts()?;
        let affected = service.dismiss_reminders(reminder_ids, email_ids)?;
        drop(service);
        self.snooze.wake();
        self.emit_mail_state(
            affected,
            MailChangeSource::User,
            MailStateChangeKind::ReminderDismissed,
            None,
        );
        Ok(())
    }

    /// Reschedules any due or upcoming reminder (`snooze:...` or `watchReply:...`).
    pub fn snooze_reminder(&self, reminder_id: &str, due_at: &str) -> Result<(), AppError> {
        let mut service = self.accounts()?;
        let affected = service.snooze_reminder_by_id(reminder_id, due_at)?;
        drop(service);
        self.snooze.wake();
        self.emit_mail_state(
            affected,
            MailChangeSource::User,
            MailStateChangeKind::Snooze,
            None,
        );
        Ok(())
    }

    pub(crate) fn list_tool_reminders(
        &self,
        account_ids: Option<&[String]>,
        kind: Option<ToolReminderKindRow>,
        state_due: Option<bool>,
        limit: usize,
    ) -> Result<ToolRemindersResult, AppError> {
        self.read_accounts()?
            .list_tool_reminders(account_ids, kind, state_due, limit)
    }

    pub(crate) fn watchable_email_account_id(
        &self,
        email_id: &str,
    ) -> Result<(String, Option<String>), AppError> {
        self.read_accounts()?.watchable_email_account_id(email_id)
    }

    pub(crate) fn resolve_tool_reminder_subject(
        &self,
        reminder_id: &str,
    ) -> Result<Option<(String, String)>, AppError> {
        self.read_accounts()?
            .resolve_tool_reminder_subject(reminder_id)
    }

    /// Dismisses explicit reminders and/or passive awaiting-reply reminders,
    /// registering undo tokens in the existing registries (lock order:
    /// `service` -> `archive_undo` -> `snooze_undo` -> `set_aside_undo` -> `watch_reply_undo`).
    pub(crate) fn dismiss_reminders_with_undo(
        &self,
        reminder_ids: &[String],
        email_ids: &[String],
        source: MailChangeSource,
    ) -> Result<DismissRemindersOutcome, AppError> {
        let mut service = self.accounts()?;
        let mut archive_registry = self
            .archive_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut snooze_registry = self
            .snooze_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut set_aside_registry = self
            .set_aside_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut watch_registry = self
            .watch_reply_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let captured = service.dismiss_reminders_capturing_undo(reminder_ids, email_ids)?;
        if !captured.touched_snooze_keys.is_empty() {
            archive_registry.invalidate(&captured.touched_snooze_keys);
            snooze_registry.invalidate(&captured.touched_snooze_keys);
            set_aside_registry.invalidate(&captured.touched_snooze_keys);
        }
        if !captured.touched_watch_keys.is_empty() {
            watch_registry.invalidate(&captured.touched_watch_keys);
        }
        let snooze_undo_token = if !captured.snooze_entries.is_empty() {
            Some(snooze_registry.add(captured.snooze_entries))
        } else {
            None
        };
        let watch_reply_undo_token = if !captured.watch_entries.is_empty() {
            Some(watch_registry.add(captured.watch_entries))
        } else {
            None
        };
        let email_ids_out = captured.effects.email_ids.clone();
        drop(watch_registry);
        drop(set_aside_registry);
        drop(snooze_registry);
        drop(archive_registry);
        drop(service);
        self.snooze.wake();
        self.emit_mail_state(
            captured.effects,
            source,
            MailStateChangeKind::ReminderDismissed,
            None,
        );
        Ok(DismissRemindersOutcome {
            changed_count: captured.changed_count,
            email_ids: email_ids_out,
            snooze_undo_token,
            watch_reply_undo_token,
            awaiting_reply_email_ids: captured.awaiting_reply_email_ids,
        })
    }
}
