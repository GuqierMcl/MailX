//! Everything the core tells its host without being asked, through one sink.
//!
//! A host implements [`EventSink`] once and decides where each event goes: the
//! desktop forwards sync and write-back events to its window and turns new mail
//! into system notifications; a server host could post the same new-mail event
//! to a webhook. Delivery is a hint, never a source of truth: a missed event
//! only means a missed refresh or notice, so sinks must return quickly and may
//! drop what they cannot deliver.
use std::collections::HashSet;
use std::sync::Arc;

use serde::Serialize;
use ts_rs::TS;

use crate::mail::{MailAddress, PreviewState};
use crate::send::types::{DraftChanged, OutboxChanged};
use crate::settings::NotificationSettings;
use crate::sync::backfill::AccountBackfillTask;
use crate::sync::manager::{AccountSyncState, FlagWriteBack, MessagesDeleted, MessagesMoved};

/// Maximum message details used in the ordinary notification summary.
pub const NEW_MAIL_DETAILS: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "data", rename_all = "camelCase")]
pub enum CoreEvent {
    /// A local account and its data were removed; every account picker refetches.
    AccountRemoved(crate::accounts::types::AccountRemoval),
    /// An account's sync state changed; readers refetch on new revisions.
    Sync(AccountSyncState),
    /// Historical backfill task list changed (started, progressed, paused, failed, or finished).
    Backfill(Vec<AccountBackfillTask>),
    /// A read / starred write-back round finished.
    FlagWriteBack(FlagWriteBack),
    /// Local flags or archive state changed; all mailbox views refetch.
    MailStateChanged(MailStateChanged),
    /// A write-back round deleted messages on the server or gave deletions
    /// back; lists of the account refetch.
    Deletions(MessagesDeleted),
    /// A write-back round moved messages to another folder on the server or
    /// gave moves back; lists of the account refetch.
    Moves(MessagesMoved),
    /// List previews arrived (or were given up on) for rows on screen.
    Previews(EmailPreviews),
    /// Throttled byte progress of an active foreground or full body download.
    BodyDownloadProgress(BodyDownloadProgress),
    /// Unread mail arrived in an inbox since the last completed sync round.
    NewMail(NewMail),
    /// One or more snoozed inbox messages reached their reminder time and woke back into Inbox.
    SnoozeDue(SnoozeDue),
    /// One or more persistent reminders (snoozes, reply watches, etc.) became due or overdue.
    RemindersDue(RemindersDue),
    /// A send queue item changed state (queued, sending, accepted, ...).
    Outbox(OutboxChanged),
    /// A draft was locked, unlocked or deleted by the send queue.
    DraftChanged(DraftChanged),
    /// An account's local sent copies changed (a copy was removed from this
    /// device); lists showing its Sent folder refetch.
    SentCopies(SentCopiesChanged),
    /// Progress of a built-in assistant run: state changes, streamed text and
    /// tool activity. `seq` increases per run; a missed event is recovered
    /// from `Assistant::snapshot`.
    Assistant(crate::assistant::AssistantEvent),
    /// Saved assistant conversations changed (a turn was saved, one was
    /// deleted, or an account's were removed); the history list refetches.
    AssistantConversationsChanged(crate::assistant::ConversationsChanged),
    /// E2EE configuration sync phase, status, or applied remote changes updated.
    E2eeSync(Box<crate::e2ee_sync::model::E2eeSyncChanged>),
    /// Throttled progress of per-folder offline body downloads.
    OfflineDownload(crate::mail::OfflineDownload),
    /// Progress of a folder `.mbox` export or backup-to-local transfer.
    FolderTransfer(crate::mail::FolderTransferProgress),
}

impl CoreEvent {
    /// The transport event name for this event.
    ///
    /// Hosts deliver the same events over different transports — Tauri IPC for
    /// the desktop, SSE for the web host — but the name is part of the shared
    /// contract: the frontend's `HOST_EVENTS` table and both hosts' listeners
    /// must agree. Keeping it here means a new variant fails to compile until
    /// a name is chosen, instead of silently going unnamed in one host.
    pub fn wire_name(&self) -> &'static str {
        match self {
            Self::AccountRemoved(_) => "mailx://account-removed",
            Self::Sync(_) => "mailx://sync-state",
            Self::Backfill(_) => "mailx://backfill",
            Self::FlagWriteBack(_) => "mailx://flags",
            Self::MailStateChanged(_) => "mailx://mail-state-changed",
            Self::Deletions(_) => "mailx://deletions",
            Self::Moves(_) => "mailx://moves",
            Self::Previews(_) => "mailx://email-previews",
            Self::BodyDownloadProgress(_) => "mailx://body-download-progress",
            Self::NewMail(_) => "mailx://new-mail",
            Self::SnoozeDue(_) => "mailx://snooze-due",
            Self::RemindersDue(_) => "mailx://reminders-due",
            Self::Outbox(_) => "mailx://outbox",
            Self::DraftChanged(_) => "mailx://drafts",
            Self::SentCopies(_) => "mailx://sent-copies",
            Self::Assistant(_) => "mailx://assistant",
            Self::AssistantConversationsChanged(_) => "mailx://assistant-conversations",
            Self::E2eeSync(_) => "mailx://e2ee-sync",
            Self::OfflineDownload(_) => "mailx://offline-download",
            Self::FolderTransfer(_) => "mailx://folder-transfer",
        }
    }
}

/// Origin is selected by the trusted caller, never from mail content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum MailChangeSource {
    User,
    Mcp,
    Ai,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum MailStateChangeKind {
    Flags,
    Archive,
    Unarchive,
    UndoArchive,
    SetAside,
    UnsetAside,
    UndoSetAside,
    Snooze,
    Unsnooze,
    UndoSnooze,
    SnoozeAwakened,
    WatchReply,
    UnwatchReply,
    UndoWatchReply,
    ReminderDue,
    ReminderDismissed,
    SenderRule,
    Tags,
    Categories,
    Rules,
    ActionItems,
}

/// Local change hints. Email IDs are bounded to 500; invalidate the account's
/// lists and any open detail even if its ID was not included in the hints.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailStateChanged {
    pub account_ids: Vec<String>,
    pub email_ids: Vec<String>,
    pub source: MailChangeSource,
    pub kind: MailStateChangeKind,
    pub changed_count: u32,
    /// A short-lived, one-use capability delivered only to the trusted UI.
    pub undo_token: Option<String>,
}

/// Throttled byte-level progress of an active foreground or full body download.
/// Background inbox prefetch never emits this event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BodyDownloadProgress {
    pub email_id: String,
    #[ts(type = "number")]
    pub downloaded_bytes: u64,
    /// Total wire bytes expected (`Some` from the IMAP literal declaration or
    /// known `RFC822.SIZE`; `None` only when neither is known).
    #[ts(type = "number | null")]
    pub total_bytes: Option<u64>,
    pub done: bool,
}

/// Which account's local sent copies changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SentCopiesChanged {
    pub account_id: String,
}

/// Local to the receiving operation. Hosts must compare this source to the
/// one the user authorized, even if the account ID still matches.
pub struct NewMailEvidence<'a> {
    pub mailbox_source_id: &'a str,
    pub(crate) checks: &'a NotificationChecks,
}

impl NewMailEvidence<'_> {
    /// For a message in this callback, was the incremental arrival fully checked?
    pub fn is_verified(&self, email_id: &str) -> bool {
        !self.mailbox_source_id.is_empty() && !email_id.is_empty() && self.checks.verified(email_id)
    }
}

/// Host notifications retain their existing fallbacks. Automatic delivery
/// additionally requires successful filtering of the individual message.
#[derive(Clone, Debug, Default)]
pub(crate) struct NotificationChecks {
    /// None when no rules applied to this mailbox. Some(empty) means every
    /// candidate was skipped, e.g. its organization key was already handled.
    pub evaluated: Option<HashSet<String>>,
    pub suppressed: HashSet<String>,
    pub unverified: HashSet<String>,
    pub incomplete: bool,
}

impl NotificationChecks {
    fn verified(&self, id: &str) -> bool {
        !self.incomplete
            && !self.unverified.contains(id)
            && self.evaluated.as_ref().is_none_or(|ids| ids.contains(id))
    }

    pub(crate) fn merge_batch(&mut self, batch: Self, arrivals: &[NewMailMessage]) {
        // Each IMAP batch can see a different set of rules.
        self.unverified.extend(
            arrivals
                .iter()
                .filter(|m| !batch.verified(&m.email_id))
                .map(|m| m.email_id.clone()),
        );
        self.suppressed.extend(batch.suppressed);
    }
}

/// Receives every event. Called on the core's worker threads.
pub trait EventSink: Send + Sync {
    fn emit(&self, event: &CoreEvent);

    /// Called once in place of emitting NewMail directly. Evidence is never
    /// serialized into the shared event or forwarded to UI listeners.
    fn on_new_mail(&self, mail: NewMail, _evidence: NewMailEvidence<'_>) {
        self.emit(&CoreEvent::NewMail(mail));
    }

    /// A sync or restore committed a category, sender rule or incoming rule.
    /// Called under the account service lock, before sync bookkeeping can fail.
    /// Only invalidate pending notifications here. Do not re-enter the core.
    fn on_synced_notification_rules_changed(&self) {}

    /// Newly arrived non-blocked unread inbox mail, before category or
    /// incoming-rule notification mutes. Hosts that run opt-in new-mail
    /// automation independent of notification delivery (such as desktop
    /// verification-code auto-copy) override this; `CoreEvent::NewMail`
    /// remains strictly notification-filtered.
    fn on_inbox_arrivals(&self, _mail: &NewMail) {}

    /// Optional host diagnostics, kept separate from UI event payloads.
    fn diagnostics(&self) -> Option<crate::diagnostics::DiagnosticSink> {
        None
    }
}

impl<F: Fn(&CoreEvent) + Send + Sync> EventSink for F {
    fn emit(&self, event: &CoreEvent) {
        self(event)
    }
}

pub type Events = Arc<dyn EventSink>;

/// A batch of finished partial fetches. Not an authoritative record: the list
/// merges it into rows it already shows, and a reload returns the same data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailPreviews {
    pub items: Vec<EmailPreviewItem>,
}

/// One message's outcome: `ready` carries the excerpt, `failed` an empty text
/// that will not be retried until the full body is downloaded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmailPreviewItem {
    pub email_id: String,
    pub preview: String,
    pub preview_state: PreviewState,
}

/// New unread mail in one account's inbox, found by one sync round. Mail that
/// was already there (a first sync, a rebuilt folder, older mail filled in
/// later) is never reported, and neither is mail read elsewhere meanwhile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NewMail {
    pub account_id: String,
    pub account_name: String,
    /// Every new message, including those not described below.
    #[ts(type = "number")]
    pub count: u32,
    /// All arrivals in this sync round, newest first, so a host can identify
    /// verification mail before grouping. Empty when previews are turned off.
    pub messages: Vec<NewMailMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NewMailMessage {
    pub email_id: String,
    pub from: MailAddress,
    pub subject: String,
    /// RFC 3339 timestamp.
    pub received_at: String,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub is_priority: bool,
    #[ts(as = "Option<bool>", optional)]
    pub in_main_list: bool,
}

/// One snoozed inbox message whose reminder time has arrived.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SnoozeDueItem {
    pub email_id: String,
    pub account_id: String,
    pub account_name: String,
    pub from: MailAddress,
    pub subject: String,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub is_priority: bool,
}

/// One or more snoozed messages woke back into Inbox together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SnoozeDue {
    #[ts(type = "number")]
    pub count: u32,
    pub items: Vec<SnoozeDueItem>,
}

impl SnoozeDue {
    /// Filters items under the user's notification settings for desktop delivery.
    /// Returns `None` when notifications are disabled or every item is suppressed
    /// by muted accounts, muted senders, or `priority_only`.
    pub fn for_delivery(&self, settings: &NotificationSettings) -> Option<SnoozeDue> {
        if !settings.enabled || self.count == 0 {
            return None;
        }
        let priority_only = settings.effective_scope() == crate::NotificationScope::PriorityOnly;
        let mut items: Vec<SnoozeDueItem> = self
            .items
            .iter()
            .filter(|item| {
                !settings.muted_accounts.contains(&item.account_id)
                    && !settings.is_sender_muted(&item.from.address)
                    && (!priority_only || item.is_priority)
            })
            .cloned()
            .collect();
        if items.is_empty() {
            return None;
        }
        let count = u32::try_from(items.len()).unwrap_or(u32::MAX);
        if !settings.show_preview {
            for item in &mut items {
                item.email_id.clear();
                item.from.name = None;
                item.from.address.clear();
                item.subject.clear();
            }
        }
        Some(SnoozeDue { count, items })
    }

    pub fn summary_localized(
        &self,
        show_preview: bool,
        locale: crate::SupportedLocale,
    ) -> (String, String) {
        let title = locale.snooze_due_title();
        if !show_preview {
            return (title, locale.snooze_due_count(self.count));
        }
        match self.items.as_slice() {
            [item] if self.count == 1 => {
                let from = item
                    .from
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&item.from.address);
                let subject = item.subject.trim();
                let subject = if subject.is_empty() {
                    locale.no_subject()
                } else {
                    subject.to_owned()
                };
                let body = if from.is_empty() {
                    subject
                } else {
                    locale.snooze_due_single(from, &subject)
                };
                (title, body)
            }
            _ => (title, locale.snooze_due_count(self.count)),
        }
    }
}

/// One or more persistent reminders (snooze due, watch-for-reply overdue, etc.)
/// became due together and need attention.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RemindersDue {
    #[ts(type = "number")]
    pub count: u32,
    pub items: Vec<crate::mail::ReminderItem>,
}

impl RemindersDue {
    /// Filters due reminders for OS/browser notification delivery.
    ///
    /// Unlike passive `NewMail`, user-scheduled reminders bypass `priority_only`,
    /// `muted_senders`, and `muted_accounts` and are controlled by
    /// `settings.reminders_enabled`. Privacy (`show_preview`) is still honored.
    pub fn for_delivery(&self, settings: &NotificationSettings) -> Option<RemindersDue> {
        if !settings.reminders_enabled || self.count == 0 || self.items.is_empty() {
            return None;
        }
        let mut items = self.items.clone();
        let count = self
            .count
            .max(u32::try_from(items.len()).unwrap_or(u32::MAX));
        if !settings.show_preview {
            for item in &mut items {
                item.id.clear();
                item.account_name.clear();
                item.email_id.clear();
                item.conversation_id = None;
                item.counterpart.name = None;
                item.counterpart.address.clear();
                item.additional_recipients = 0;
                item.subject.clear();
            }
        }
        Some(RemindersDue { count, items })
    }

    pub fn summary_localized(
        &self,
        show_preview: bool,
        locale: crate::SupportedLocale,
    ) -> (String, String) {
        if !show_preview {
            return (
                locale.reminders_due_title(),
                locale.reminders_due_count(self.count),
            );
        }
        match self.items.as_slice() {
            [item] if self.count == 1 => {
                let counterpart = item
                    .counterpart
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&item.counterpart.address);
                let subject = item.subject.trim();
                let subject = if subject.is_empty() {
                    locale.no_subject()
                } else {
                    subject.to_owned()
                };
                match item.kind {
                    crate::mail::ReminderKind::Snooze => {
                        let title = locale.snooze_due_title();
                        let body = if counterpart.is_empty() {
                            subject
                        } else {
                            locale.snooze_due_single(counterpart, &subject)
                        };
                        (title, body)
                    }
                    crate::mail::ReminderKind::WatchReply => {
                        let title = locale.watch_reply_due_title();
                        let body = if counterpart.is_empty() {
                            subject
                        } else {
                            locale.watch_reply_due_single(counterpart, &subject)
                        };
                        (title, body)
                    }
                }
            }
            _ => (
                locale.reminders_due_title(),
                locale.reminders_due_count(self.count),
            ),
        }
    }
}

impl NewMail {
    /// What may leave the core under the user's notification settings, for
    /// every host alike: `None` when notifications are off, the account is
    /// muted, or every arrival is from a muted sender; without sender and
    /// subject when previews are off.
    pub fn for_delivery(&self, settings: &NotificationSettings) -> Option<NewMail> {
        if !settings.enabled
            || self.count == 0
            || settings.muted_accounts.contains(&self.account_id)
        {
            return None;
        }
        let scope = settings.effective_scope();
        let scoped = scope != crate::NotificationScope::All;
        let mut delivered = self.clone();
        if (!settings.muted_senders.is_empty() || scoped) && !delivered.messages.is_empty() {
            let before = delivered.messages.len();
            delivered.messages.retain(|message| {
                let scope_ok = match scope {
                    crate::NotificationScope::All => true,
                    crate::NotificationScope::MainList => message.in_main_list,
                    crate::NotificationScope::PriorityOnly => message.is_priority,
                };
                !settings.is_sender_muted(&message.from.address) && scope_ok
            });
            let filtered = before.saturating_sub(delivered.messages.len()) as u32;
            delivered.count = delivered.count.saturating_sub(filtered);
            if delivered.count == 0 || delivered.messages.is_empty() {
                return None;
            }
        } else if scoped && delivered.messages.is_empty() {
            return None;
        }
        if !settings.show_preview {
            delivered.messages.clear();
        }
        Some(delivered)
    }

    /// The notification text, the same wherever it is shown: one message names
    /// its sender and subject, several are summed up per account.
    pub fn summary(&self) -> (String, String) {
        self.summary_localized(crate::SupportedLocale::ZhCn)
    }

    pub fn summary_localized(&self, locale: crate::SupportedLocale) -> (String, String) {
        match self.messages.as_slice() {
            [message] if self.count == 1 => {
                let from = message
                    .from
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&message.from.address)
                    .trim();
                let account = self.account_name.trim();
                let title = if from.is_empty() {
                    self.account_name.clone()
                } else if account.is_empty() || from.eq_ignore_ascii_case(account) {
                    from.to_owned()
                } else {
                    format!("{from} · {account}")
                };
                let subject = message.subject.trim();
                (
                    title,
                    if subject.is_empty() {
                        locale.no_subject()
                    } else {
                        subject.to_owned()
                    },
                )
            }
            [] => (self.account_name.clone(), locale.new_mail(self.count)),
            messages => {
                let mut senders: Vec<&str> = Vec::new();
                for message in messages.iter().take(NEW_MAIL_DETAILS) {
                    let sender = message
                        .from
                        .name
                        .as_deref()
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .unwrap_or(&message.from.address);
                    if !sender.is_empty() && !senders.contains(&sender) {
                        senders.push(sender);
                    }
                }
                let body = if senders.is_empty() {
                    locale.new_mail(self.count)
                } else {
                    locale.new_mail_from(
                        self.count,
                        &senders.join("、"),
                        self.count as usize > senders.len(),
                    )
                };
                (self.account_name.clone(), body)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrival_evidence_limits_failures_to_the_affected_batch() {
        let mut checks = NotificationChecks::default();
        let failed = NotificationChecks {
            incomplete: true,
            ..Default::default()
        };
        checks.merge_batch(failed, &[message("failed", None, "a@example.test", "test")]);
        let evidence = NewMailEvidence {
            mailbox_source_id: "source",
            checks: &checks,
        };
        assert!(!evidence.is_verified("failed"));
        assert!(evidence.is_verified("next"));
        assert!(!evidence.is_verified(""));
        let calls = std::sync::Mutex::new(Vec::new());
        let sink = |event: &CoreEvent| calls.lock().unwrap().push(event.clone());
        let original = mail(1, vec![message("next", None, "a@example.test", "test")]);
        sink.on_new_mail(original.clone(), evidence);
        assert_eq!(*calls.lock().unwrap(), [CoreEvent::NewMail(original)]);
    }

    #[test]
    fn full_arrivals_are_available_but_summary_remains_bounded() {
        let messages = (0..6)
            .map(|i| {
                message(
                    &i.to_string(),
                    Some(&format!("Sender{i}")),
                    "sender@example.test",
                    "Subject",
                )
            })
            .collect();
        let mail = mail(6, messages);
        assert_eq!(
            mail.for_delivery(&NotificationSettings::default())
                .unwrap()
                .messages
                .len(),
            6
        );
        let (_, body) = mail.summary();
        assert!(body.contains("Sender0") && body.contains("Sender2"));
        assert!(!body.contains("Sender3"));
    }

    fn message(id: &str, name: Option<&str>, address: &str, subject: &str) -> NewMailMessage {
        NewMailMessage {
            email_id: id.into(),
            from: MailAddress {
                name: name.map(Into::into),
                address: address.into(),
            },
            subject: subject.into(),
            received_at: "2026-10-22T08:00:00.000Z".into(),
            is_priority: false,
            in_main_list: true,
        }
    }

    fn mail(count: u32, messages: Vec<NewMailMessage>) -> NewMail {
        NewMail {
            account_id: "a1".into(),
            account_name: "工作".into(),
            count,
            messages,
        }
    }

    #[test]
    fn one_message_names_its_sender_and_subject() {
        let one = mail(1, vec![message("e", Some("Lin"), "lin@x.io", " 周报 ")]);
        assert_eq!(one.summary(), ("Lin · 工作".into(), "周报".into()));
        let bare = mail(1, vec![message("e", Some(" "), "lin@x.io", "")]);
        assert_eq!(
            bare.summary(),
            ("lin@x.io · 工作".into(), "（无主题）".into())
        );
        let same_as_account = mail(1, vec![message("e", Some("工作"), "lin@x.io", "周报")]);
        assert_eq!(same_as_account.summary(), ("工作".into(), "周报".into()));
        let mut no_account = mail(1, vec![message("e", Some("Lin"), "lin@x.io", "周报")]);
        no_account.account_name = " ".into();
        assert_eq!(no_account.summary(), ("Lin".into(), "周报".into()));
    }

    #[test]
    fn several_messages_are_summed_up_per_account_without_repeating_senders() {
        let many = mail(
            5,
            vec![
                message("1", Some("Lin"), "lin@x.io", "a"),
                message("2", None, "ci@github.com", "b"),
                message("3", Some("Lin"), "lin@x.io", "c"),
            ],
        );
        assert_eq!(
            many.summary(),
            (
                "工作".into(),
                "5 封新邮件，来自 Lin、ci@github.com 等".into()
            )
        );
        let exact = mail(
            2,
            vec![
                message("1", Some("A"), "a@x.io", "a"),
                message("2", Some("B"), "b@x.io", "b"),
            ],
        );
        assert_eq!(exact.summary().1, "2 封新邮件，来自 A、B");
    }

    #[test]
    fn delivery_honors_the_switch_muted_accounts_and_hidden_previews() {
        let one = mail(1, vec![message("e", Some("Lin"), "lin@x.io", "周报")]);
        let settings = NotificationSettings::default();
        assert_eq!(one.for_delivery(&settings), Some(one.clone()));

        let off = NotificationSettings {
            enabled: false,
            ..NotificationSettings::default()
        };
        assert_eq!(one.for_delivery(&off), None);

        let muted = NotificationSettings {
            muted_accounts: vec!["a1".into()],
            ..NotificationSettings::default()
        };
        assert_eq!(one.for_delivery(&muted), None);

        let private = NotificationSettings {
            show_preview: false,
            ..NotificationSettings::default()
        };
        let hidden = one.for_delivery(&private).unwrap();
        assert!(hidden.messages.is_empty());
        // Nothing about the sender or subject is left in what goes out.
        let text = serde_json::to_string(&hidden).unwrap();
        assert!(!text.contains("Lin") && !text.contains("周报"), "{text}");
        assert_eq!(hidden.summary(), ("工作".into(), "1 封新邮件".into()));
    }

    #[test]
    fn delivery_filters_muted_senders_in_single_and_mixed_batches() {
        let muted_settings = NotificationSettings {
            muted_senders: vec!["lin@x.io".into()],
            ..NotificationSettings::default()
        };
        let one_muted = mail(1, vec![message("e", Some("Lin"), "LIN@x.io", "周报")]);
        assert_eq!(one_muted.for_delivery(&muted_settings), None);

        let all_muted = mail(
            2,
            vec![
                message("1", Some("Lin"), "lin@x.io", "a"),
                message("2", Some("Lin"), "lin@x.io", "b"),
            ],
        );
        assert_eq!(all_muted.for_delivery(&muted_settings), None);

        let mixed = mail(
            3,
            vec![
                message("1", Some("Lin"), "lin@x.io", "muted"),
                message("2", Some("Bob"), "bob@x.io", "kept 1"),
                message("3", Some("Lin"), "LIN@x.io", "muted 2"),
            ],
        );
        let kept = mixed.for_delivery(&muted_settings).unwrap();
        assert_eq!(kept.count, 1);
        assert_eq!(kept.messages.len(), 1);
        assert_eq!(kept.messages[0].email_id, "2");
        assert_eq!(kept.summary(), ("Bob · 工作".into(), "kept 1".into()));

        let private_muted = NotificationSettings {
            show_preview: false,
            ..muted_settings
        };
        let private_kept = mixed.for_delivery(&private_muted).unwrap();
        assert_eq!(private_kept.count, 1);
        assert!(private_kept.messages.is_empty());
        assert_eq!(private_kept.summary(), ("工作".into(), "1 封新邮件".into()));
    }

    #[test]
    fn delivery_filters_by_priority_only_setting() {
        let priority_only = NotificationSettings {
            priority_only: true,
            muted_senders: vec!["muted-vip@x.io".into()],
            ..NotificationSettings::default()
        };
        let msg =
            |id: &str, name: Option<&str>, address: &str, subject: &str, is_priority: bool| {
                NewMailMessage {
                    is_priority,
                    ..message(id, name, address, subject)
                }
            };
        let batch = mail(
            3,
            vec![
                msg("1", Some("Regular"), "reg@x.io", "regular", false),
                msg(
                    "2",
                    Some("Muted VIP"),
                    "muted-vip@x.io",
                    "muted priority",
                    true,
                ),
                msg("3", Some("Boss"), "boss@x.io", "urgent", true),
            ],
        );
        let delivered = batch.for_delivery(&priority_only).unwrap();
        assert_eq!(delivered.count, 1);
        assert_eq!(delivered.messages.len(), 1);
        assert_eq!(delivered.messages[0].email_id, "3");
        assert_eq!(delivered.summary(), ("Boss · 工作".into(), "urgent".into()));

        let non_priority = mail(1, vec![msg("4", Some("Regular"), "reg@x.io", "fyi", false)]);
        assert_eq!(non_priority.for_delivery(&priority_only), None);

        let snooze_due = SnoozeDue {
            count: 2,
            items: vec![
                SnoozeDueItem {
                    email_id: "s1".into(),
                    account_id: "a1".into(),
                    account_name: "工作".into(),
                    from: MailAddress {
                        name: Some("Regular".into()),
                        address: "reg@x.io".into(),
                    },
                    subject: "later".into(),
                    is_priority: false,
                },
                SnoozeDueItem {
                    email_id: "s2".into(),
                    account_id: "a1".into(),
                    account_name: "工作".into(),
                    from: MailAddress {
                        name: Some("Boss".into()),
                        address: "boss@x.io".into(),
                    },
                    subject: "important".into(),
                    is_priority: true,
                },
            ],
        };
        let kept_snooze = snooze_due.for_delivery(&priority_only).unwrap();
        assert_eq!(kept_snooze.count, 1);
        assert_eq!(kept_snooze.items.len(), 1);
        assert_eq!(kept_snooze.items[0].email_id, "s2");
    }

    #[test]
    fn delivery_filters_by_main_list_scope() {
        let main_only = NotificationSettings {
            scope: crate::NotificationScope::MainList,
            ..NotificationSettings::default()
        };
        let personal = message("1", Some("Alice"), "alice@x.io", "Hi");
        let folded = NewMailMessage {
            in_main_list: false,
            ..message("2", Some("Digest"), "digest@x.io", "Weekly")
        };
        let batch = mail(2, vec![personal.clone(), folded.clone()]);
        let delivered = batch.for_delivery(&main_only).unwrap();
        assert_eq!(delivered.count, 1);
        assert_eq!(delivered.messages.len(), 1);
        assert_eq!(delivered.messages[0].email_id, "1");

        assert_eq!(mail(1, vec![folded]).for_delivery(&main_only), None);
    }

    #[test]
    fn reminders_due_bypasses_priority_only_and_muted_filters() {
        use crate::mail::{ReminderItem, ReminderKind};
        let strict = NotificationSettings {
            enabled: false,
            reminders_enabled: true,
            scope: crate::NotificationScope::PriorityOnly,
            muted_accounts: vec!["a1".into()],
            ..NotificationSettings::default()
        };
        let due = RemindersDue {
            count: 1,
            items: vec![ReminderItem {
                id: "watchReply:a1:m:x".into(),
                kind: ReminderKind::WatchReply,
                account_id: "a1".into(),
                account_name: "工作".into(),
                email_id: "e1".into(),
                counterpart: MailAddress {
                    name: Some("Bob".into()),
                    address: "bob@x.io".into(),
                },
                conversation_id: None,
                additional_recipients: 0,
                subject: "Contract".into(),
                message_at: "2026-10-21T09:00:00.000Z".into(),
                due_at: "2026-10-24T09:00:00.000Z".into(),
                is_due: true,
                is_read: true,
            }],
        };
        assert_eq!(due.for_delivery(&strict).map(|d| d.count), Some(1));

        let disabled = NotificationSettings {
            reminders_enabled: false,
            ..NotificationSettings::default()
        };
        assert_eq!(due.for_delivery(&disabled), None);
    }
}
