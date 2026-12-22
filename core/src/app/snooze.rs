//! Local-only snooze application service, undo receipts, and background wakeup worker.
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat, Utc};
use tokio::runtime::Handle;
use tokio::sync::Notify;

use super::MailxCore;
use crate::accounts::AccountService;
use crate::events::{
    CoreEvent, Events, MailChangeSource, MailStateChangeKind, MailStateChanged, SnoozeDue,
    SnoozeDueItem,
};
use crate::storage::archives::ArchiveKey;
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
        runtime: Handle,
        events: Events,
    ) -> Self {
        let weak: Weak<Mutex<AccountService>> = Arc::downgrade(service);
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
                    let next_due = wake_and_next_due(service, events.clone()).await;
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

type SnoozeWakeResult = (Vec<(SnoozeDueItem, bool)>, Option<String>);

async fn wake_and_next_due(service: Arc<Mutex<AccountService>>, events: Events) -> Option<String> {
    let step = tokio::task::spawn_blocking(move || -> Result<SnoozeWakeResult, AppError> {
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut guard = crate::accounts::lock_service(&service);
        let awakened = guard.wake_due_snoozes(&now)?;
        let items = if awakened.is_empty() {
            Vec::new()
        } else {
            let names: HashMap<String, String> = guard
                .identities()
                .unwrap_or_default()
                .into_iter()
                .map(|id| {
                    let label = if id.display_name.trim().is_empty() {
                        id.email_address
                    } else {
                        id.display_name
                    };
                    (id.id, label)
                })
                .collect();
            let addresses: Vec<String> = awakened
                .iter()
                .map(|item| item.from.address.clone())
                .collect();
            let rules = guard
                .sender_rules_for_addresses(&addresses)
                .unwrap_or_default();
            awakened
                .into_iter()
                .map(|item| {
                    let account_name = names.get(&item.account_id).cloned().unwrap_or_default();
                    let rule = rules
                        .get(&item.from.address.trim().to_ascii_lowercase())
                        .copied()
                        .unwrap_or_default();
                    (
                        SnoozeDueItem {
                            email_id: item.email_id,
                            account_id: item.account_id,
                            account_name,
                            from: item.from,
                            subject: item.subject,
                            is_priority: rule.is_priority,
                        },
                        rule.is_blocked,
                    )
                })
                .collect::<Vec<_>>()
        };
        let next_due = guard.next_snooze_due()?;
        Ok((items, next_due))
    })
    .await;

    let Ok(Ok((awakened_items, next_due))) = step else {
        return None;
    };

    if !awakened_items.is_empty() {
        let mut account_ids: Vec<String> = awakened_items
            .iter()
            .filter(|(_, blocked)| !*blocked)
            .map(|(item, _)| item.account_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if account_ids.is_empty() {
            // Even when every awakened message came from a blocked sender, still
            // emit MailStateChanged without SnoozeDue so internal views refresh.
            account_ids = awakened_items
                .iter()
                .map(|(item, _)| item.account_id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        account_ids.sort();
        let email_ids: Vec<String> = awakened_items
            .iter()
            .take(500)
            .map(|(item, _)| item.email_id.clone())
            .collect();
        let state_count = u32::try_from(awakened_items.len()).unwrap_or(u32::MAX);
        events.emit(&CoreEvent::MailStateChanged(MailStateChanged {
            account_ids,
            email_ids,
            source: MailChangeSource::User,
            kind: MailStateChangeKind::SnoozeAwakened,
            changed_count: state_count,
            undo_token: None,
        }));
        let mut items: Vec<SnoozeDueItem> = awakened_items
            .into_iter()
            .filter_map(|(item, blocked)| (!blocked).then_some(item))
            .collect();
        if !items.is_empty() {
            let count = u32::try_from(items.len()).unwrap_or(u32::MAX);
            items.truncate(500);
            events.emit(&CoreEvent::SnoozeDue(SnoozeDue { count, items }));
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
    /// messages atomically. Lock order is always `service` -> `archive_undo` -> `snooze_undo`.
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
        let changed = service.change_snooze(email_ids, snoozed_until, partial)?;
        archive_registry.invalidate(&changed.touched_keys);
        snooze_registry.invalidate(&changed.touched_keys);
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

    /// Restores the snooze (and any cleared archive) state changed by a prior snooze receipt.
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
}
