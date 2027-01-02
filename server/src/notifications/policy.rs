//! Snapshot only the inputs to core's existing per-message filter. A skipped
//! settings revision can hide a mute followed by an unmute, so it breaks continuity.
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use mailx_core::{NewMail, NewMailMessage, NotificationSettings, mail::MailAddress};
use tokio::time::Instant;
use uuid::Uuid;

use super::MAX_MESSAGES;
use crate::auth::notifications::Source;

const MAX_BYTES: usize = 128 * 1024;
const HISTORY: usize = 32;

#[derive(Default)]
pub(super) struct Policy {
    revisions: VecDeque<(u64, Arc<NotificationSettings>)>,
    generation: u64,
    invalidated: VecDeque<(u64, String)>,
}

#[derive(Clone)]
pub(super) struct Snapshot {
    pub revision: u64,
    generation: u64,
    preferences: Arc<NotificationSettings>,
}

#[derive(Debug)]
pub(super) enum CaptureError {
    Ineligible,
    OverBudget,
}

pub(super) struct Arrival {
    pub source: Source,
    pub received: Instant,
    pub candidates: HashMap<String, i64>,
    snapshot: Snapshot,
    messages: Vec<NewMailMessage>,
}

pub(super) struct Batch {
    pub recognized: tokio::sync::OnceCell<HashMap<String, Uuid>>,
    pub event_id: Uuid,
    pub arrival: Arrival,
    pub ids: Vec<String>,
}

impl Policy {
    pub fn preview_allowed(&self, arrival: &Arrival) -> bool {
        self.revisions
            .front()
            .is_some_and(|(first, _)| *first <= arrival.snapshot.revision)
            && self
                .revisions
                .iter()
                .filter(|(revision, _)| *revision >= arrival.snapshot.revision)
                .all(|(_, prefs)| prefs.show_preview)
    }

    pub fn publish(&mut self, revision: u64, preferences: NotificationSettings) {
        if let Some((last, _)) = self.revisions.back() {
            if revision <= *last {
                return;
            }
            if revision - last > 1 {
                self.revisions.clear();
            }
        }
        self.revisions.push_back((revision, Arc::new(preferences)));
        if self.revisions.len() > HISTORY {
            self.revisions.pop_front();
        }
    }

    pub fn snapshot(&self, revision: u64) -> Option<Snapshot> {
        let (current, preferences) = self.revisions.back()?;
        (*current == revision).then(|| Snapshot {
            revision,
            generation: self.generation,
            preferences: preferences.clone(),
        })
    }

    pub fn invalidate(&mut self, account: &str) {
        self.generation += 1;
        self.invalidated
            .push_back((self.generation, account.to_owned()));
        if self.invalidated.len() > HISTORY {
            self.invalidated.pop_front();
        }
    }

    pub fn changes_since(&self, arrival: &Arrival) -> Option<Vec<Arc<NotificationSettings>>> {
        let start = &arrival.snapshot;
        if self.generation - start.generation > HISTORY as u64
            || self.invalidated.iter().any(|(generation, account)| {
                *generation > start.generation
                    && (account.is_empty() || *account == arrival.source.account_id)
            })
            || self
                .revisions
                .front()
                .is_none_or(|(first, _)| *first > start.revision)
        {
            return None;
        }
        Some(
            self.revisions
                .iter()
                .filter(|(revision, _)| *revision > start.revision)
                .map(|(_, prefs)| prefs.clone())
                .collect(),
        )
    }
}

impl Arrival {
    /// Keep just this message's inputs for the short-lived copy action. Never
    /// retain the rest of a potentially large, filtered-out batch.
    pub fn for_copy(&self, email: &str) -> Option<Self> {
        let message = self
            .messages
            .iter()
            .find(|msg| msg.email_id == email && self.allowed(msg, &self.snapshot.preferences))?;
        Some(Self {
            source: self.source.clone(),
            received: self.received,
            candidates: HashMap::new(),
            snapshot: self.snapshot.clone(),
            messages: vec![message.clone()],
        })
    }

    pub fn retain_eligible(
        &self,
        changes: &[Arc<NotificationSettings>],
        ids: &mut Vec<String>,
    ) -> bool {
        if changes.is_empty() {
            return !ids.is_empty();
        }
        let messages: HashMap<_, _> = self.messages.iter().map(|m| (&m.email_id, m)).collect();
        for prefs in changes {
            ids.retain(|id| messages.get(id).is_some_and(|msg| self.allowed(msg, prefs)));
        }
        !ids.is_empty()
    }

    pub fn when_focused(&self) -> bool {
        self.snapshot.preferences.when_focused
    }

    pub fn select_candidates(&mut self, mail: &NewMail) {
        if !self.snapshot.preferences.show_preview {
            return;
        }
        for msg in &mail.messages {
            if msg.email_id.len() <= 256
                && mailx_core::mail::verification_code::is_candidate_subject(&msg.subject)
                && let Some(end) =
                    mailx_core::MailxCore::notification_verification_deadline(&msg.received_at)
            {
                self.candidates
                    .insert(msg.email_id.clone(), end.timestamp_millis());
            }
        }
    }

    pub fn capture(
        mail: &NewMail,
        source: Source,
        snapshot: Snapshot,
        verified: impl Fn(&str) -> bool,
    ) -> Result<Self, CaptureError> {
        if !snapshot.preferences.enabled {
            return Err(CaptureError::Ineligible);
        }
        if mail.messages.len() > MAX_MESSAGES {
            return Err(CaptureError::OverBudget);
        }
        let mut bytes = source.account_id.len() + source.mailbox_source_id.len();
        let mut messages = Vec::new();
        for message in &mail.messages {
            if message.email_id.len() > 256 || !verified(&message.email_id) {
                continue;
            }
            bytes += message.email_id.len() + message.from.address.len();
            if bytes > MAX_BYTES {
                return Err(CaptureError::OverBudget);
            }
            messages.push(NewMailMessage {
                email_id: message.email_id.clone(),
                from: MailAddress {
                    name: None,
                    address: message.from.address.clone(),
                },
                is_priority: message.is_priority,
                in_main_list: message.in_main_list,
                subject: String::new(),
                received_at: String::new(),
            });
        }
        if messages.is_empty() {
            return Err(CaptureError::Ineligible);
        }
        Ok(Self {
            source,
            candidates: HashMap::new(),
            snapshot,
            messages,
            received: Instant::now(),
        })
    }

    fn allowed(&self, message: &NewMailMessage, settings: &NotificationSettings) -> bool {
        // Keep the local ID independently of the presentation returned by for_delivery.
        NewMail {
            account_id: self.source.account_id.clone(),
            account_name: String::new(),
            count: 1,
            messages: vec![message.clone()],
        }
        .for_delivery(settings)
        .is_some()
    }

    pub fn filtered_ids(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.messages
            .iter()
            .filter(|m| self.allowed(m, &self.snapshot.preferences) && seen.insert(&m.email_id))
            .map(|m| m.email_id.clone())
            .collect()
    }

    pub fn filter(self) -> Option<Batch> {
        let ids = self.filtered_ids();
        if ids.is_empty() {
            return None;
        }
        Some(Batch {
            recognized: Default::default(),
            event_id: Uuid::new_v4(),
            arrival: self,
            ids,
        })
    }
}
