//! Per-browser display choices are process-local. Only the matching SSE connection
//! sees a random ID. The same claim cannot be used by another session or origin.
use super::{
    Notifications, Source,
    policy::{Arrival, Batch},
    scheduler::Target,
    verification::Verifier,
};
use crate::auth::{
    AuthStore, ValidatedSession,
    web_push::{PushGrant, VerificationMode},
};
use chrono::Utc;
use mailx_core::MailxCore;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::Instant;
use uuid::Uuid;

const FOCUS: Duration = Duration::from_millis(500);
const CLAIM_LIFETIME: Duration = Duration::from_secs(10);
const MAX_NOTICES: usize = 512;
const MAX_FALLBACK: usize = 16;
const MAX_IDS: usize = 4096;
pub(super) const LIFETIME: Duration = Duration::from_secs(300);

pub(super) struct Display {
    pub id: Uuid,
    pub grant_id: String,
    pub revision: u32,
    session: String,
    origin: String,
    pub deadline: Instant,
    pub expires_ms: i64,
    pub mode: VerificationMode,
    pub focus_until: Instant,
    focused: AtomicBool,
}

impl Display {
    pub fn new(grant: &PushGrant, wait: bool, mode: VerificationMode, start: Instant) -> Arc<Self> {
        let now_ms = Utc::now().timestamp_millis();
        let expires_ms = grant.expires_at.min(now_ms + LIFETIME.as_millis() as i64);
        let deadline =
            start + Duration::from_millis(expires_ms.saturating_sub(now_ms).max(0) as u64);
        Arc::new(Self {
            id: Uuid::new_v4(),
            grant_id: grant.id.clone(),
            revision: grant.revision,
            session: grant.session_hash.clone(),
            origin: grant.origin.clone(),
            deadline,
            expires_ms,
            mode,
            focus_until: if wait {
                (start + FOCUS).min(deadline)
            } else {
                start
            },
            focused: AtomicBool::new(false),
        })
    }

    fn belongs_to(&self, session: &ValidatedSession, origin: &str) -> bool {
        self.session == session.session_hash && self.origin == origin
    }

    pub fn current(&self, grants: &[PushGrant]) -> bool {
        self.live()
            && grants
                .iter()
                .any(|grant| grant.id == self.grant_id && grant.revision == self.revision)
    }

    // Auth verifies the live revision. Check that the exact source is still
    // allowed the same preview when opening the sealed subscription record.
    pub fn authorized(&self, grant: &PushGrant, source: &Source) -> bool {
        grant.origin == self.origin
            && grant.session_hash == self.session
            && grant.sources.iter().any(|binding| {
                binding.account_id == source.account_id
                    && binding.mailbox_source_id == source.mailbox_source_id
                    && binding.verification_mode == self.mode
                    && binding.verification_grant >= self.mode
            })
    }

    pub fn live(&self) -> bool {
        !self.focused.load(Ordering::Acquire)
            && Instant::now() < self.deadline
            && Utc::now().timestamp_millis() < self.expires_ms
    }

    fn acknowledge(&self, now: Instant) -> bool {
        now < self.focus_until && !self.focused.swap(true, Ordering::AcqRel)
    }

    pub fn ttl(&self, current_expiry: i64) -> u32 {
        let wall = current_expiry.min(self.expires_ms) - Utc::now().timestamp_millis();
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        remaining.as_secs().min((wall.max(0) / 1000) as u64) as u32
    }
}

#[derive(Clone)]
pub(crate) struct Routes {
    // A missing snapshot suppresses the legacy preview for all sessions.
    source: Option<Source>,
    grants: Arc<Vec<PushGrant>>,
    displays: Vec<Arc<Display>>,
    fallback: bool,
}

impl std::fmt::Debug for Routes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Routes").finish_non_exhaustive()
    }
}

impl Routes {
    pub(crate) fn silent() -> Self {
        Self {
            source: None,
            grants: Arc::default(),
            displays: vec![],
            fallback: false,
        }
    }

    pub(super) fn new(source: Source, grants: Arc<Vec<PushGrant>>) -> Self {
        Self {
            source: Some(source),
            grants,
            displays: vec![],
            fallback: false,
        }
    }

    fn binding<'a>(
        &self,
        grants: &'a [PushGrant],
        session: &ValidatedSession,
        origin: &str,
    ) -> Option<&'a PushGrant> {
        let source = self.source.as_ref()?;
        grants.iter().find(|g| {
            g.session_hash == session.session_hash
                && g.origin == origin
                && g.sources.iter().any(|s| s.account_id == source.account_id)
        })
    }

    /// None exclusively means that the original page event can be delivered.
    pub(crate) fn notice(
        &self,
        service: &Notifications,
        session: &ValidatedSession,
        origin: &str,
    ) -> Option<Value> {
        let silent = || Some(json!({"version":1,"decision":"silent"}));
        let Some(current) = service.auth.push_grants() else {
            return silent();
        };
        if self.source.is_none() || origin.is_empty() {
            return silent();
        }
        let before = self.binding(&self.grants, session, origin);
        let after = self.binding(&current, session, origin);
        if before.is_none() && after.is_none() {
            return None;
        }
        let Some(display) = self.displays.iter().find(|d| d.belongs_to(session, origin)) else {
            return silent();
        };
        if before != after || !display.current(&current) {
            return silent();
        }
        if self.fallback
            && !service
                .registry
                .try_lock()
                .is_ok_and(|registry| registry.pending_claim(display.id).is_some())
        {
            return silent();
        }
        Some(
            json!({"version":1,"decision":if self.fallback {"countOnly"} else {"push"},"displayId":display.id}),
        )
    }

    pub(super) fn allocate(
        &mut self,
        registry: &mut Registry,
        arrival: &Arrival,
        fallback: Option<Arc<Arrival>>,
        targets: &mut Vec<Target>,
    ) {
        registry.prune();
        self.fallback = fallback.is_some();
        for grant in self.grants.iter() {
            if registry.entries.len() >= MAX_NOTICES {
                break;
            }
            if self.fallback
                && registry
                    .entries
                    .values()
                    .filter(|e| e.fallback.is_some())
                    .count()
                    >= MAX_FALLBACK
            {
                break;
            }
            let Some(binding) = grant.sources.iter().find(|s| {
                s.account_id == arrival.source.account_id
                    && s.mailbox_source_id == arrival.source.mailbox_source_id
            }) else {
                continue;
            };
            let display = Display::new(
                grant,
                !arrival.when_focused(),
                binding.verification_mode.min(binding.verification_grant),
                arrival.received,
            );
            if !display.live() {
                continue;
            }
            registry.entries.insert(
                display.id,
                Entry {
                    display: display.clone(),
                    fallback: fallback.clone(),
                    click: None,
                    copy: None,
                },
            );
            if !self.fallback {
                targets.push(Target::push(display.clone()));
            }
            self.displays.push(display);
        }
    }
}

struct Entry {
    display: Arc<Display>,
    fallback: Option<Arc<Arrival>>,
    click: Option<(Source, String)>,
    copy: Option<CopyAction>,
}

pub(crate) enum CopyPreparation {
    Pending { expires_at: i64 },
    Ready { email: String, recognition: Uuid },
}

struct CopyAction {
    binding: Arc<CopyBinding>,
    ready: bool,
}

struct CopyBinding {
    recognition: Uuid,
    arrival: Arrival,
}

struct Seen {
    grant: String,
    reader: Option<(Uuid, Uuid)>,
    source: Source,
    expires: Instant,
    ids: Vec<String>,
}

#[derive(Default)]
pub(super) struct Registry {
    entries: HashMap<Uuid, Entry>,
    seen: VecDeque<Seen>,
}

impl Registry {
    fn pending_claim(&self, id: Uuid) -> Option<&Arc<Arrival>> {
        self.entries
            .get(&id)?
            .fallback
            .as_ref()
            .filter(|arrival| Instant::now() < arrival.received + CLAIM_LIFETIME)
    }

    fn prune(&mut self) {
        let now = Instant::now();
        self.entries.retain(|_, entry| {
            entry.display.live()
                && entry
                    .fallback
                    .as_ref()
                    .is_none_or(|a| now < a.received + CLAIM_LIFETIME)
        });
        self.seen.retain(|seen| seen.expires > now);
    }

    /// Count claims and push workers share one reservation per subscription.
    pub fn reserve(
        &mut self,
        display: &Display,
        source: &Source,
        ids: &mut Vec<String>,
        event: Option<Uuid>,
    ) -> bool {
        self.prune();
        let mut total = 0;
        for seen in self.seen.iter().filter(|s| s.grant == display.grant_id) {
            total += seen.ids.len();
            if &seen.source == source {
                ids.retain(|id| !seen.ids.contains(id));
            }
        }
        if ids.is_empty() || total + ids.len() > MAX_IDS || self.seen.len() >= MAX_NOTICES {
            return false;
        }
        self.seen.push_back(Seen {
            grant: display.grant_id.clone(),
            reader: event
                .filter(|_| display.mode != VerificationMode::Off)
                .map(|event| (event, display.id)),
            source: source.clone(),
            expires: Instant::now() + LIFETIME,
            ids: ids.clone(),
        });
        true
    }

    // Only reservations that passed both focus and per-device deduplication
    // may keep a shared candidate read alive after its initiator leaves.
    pub fn readers(&self, event: Uuid, email: &str) -> Vec<Arc<Display>> {
        self.seen
            .iter()
            .filter_map(|seen| {
                let (batch, display) = seen.reader?;
                if event != batch || !seen.ids.iter().any(|id| id == email) {
                    return None;
                }
                Some(self.entries.get(&display)?.display.clone())
            })
            .collect()
    }

    pub fn sent(
        &mut self,
        display: &Display,
        batch: &Batch,
        ids: &[String],
        mode: VerificationMode,
    ) {
        if let [id] = ids
            && let Some(entry) = self.entries.get_mut(&display.id)
        {
            entry.click = Some((batch.arrival.source.clone(), id.clone()));
            // Only the actual v2 payload may be pending. Keep the same binding
            // across retries and withhold its IDs until the final result.
            if mode == VerificationMode::Code
                && entry.copy.is_none()
                && let [email] = batch.ids.as_slice()
                && email == id
                && let Some(recognition) = batch.recognized.get().and_then(|hits| hits.get(id))
                && let Some(arrival) = batch.arrival.for_copy(id)
            {
                entry.copy = Some(CopyAction {
                    binding: Arc::new(CopyBinding {
                        recognition: *recognition,
                        arrival,
                    }),
                    ready: false,
                });
            }
        }
    }
}

impl Notifications {
    pub(super) fn enable_copy(&self, display: &Display) {
        if display.live()
            && let Ok(mut registry) = self.registry.lock()
            && let Some(entry) = registry.entries.get_mut(&display.id)
            && let Some(action) = &mut entry.copy
        {
            action.ready = true;
        }
    }

    /// No notification can arrive for this display. Keep deduplication entries
    /// separate so overlapping batches cannot resurrect an earlier decision.
    pub(super) fn release_display(&self, target: &Target) {
        if let Some(display) = &target.browser
            && let Ok(mut registry) = self.registry.lock()
        {
            registry.entries.remove(&display.id);
        }
    }

    fn display(&self, id: Uuid, session: &ValidatedSession, origin: &str) -> Option<Arc<Display>> {
        let display = self.registry.lock().ok()?.entries.get(&id)?.display.clone();
        if !display.belongs_to(session, origin) || !display.live() {
            return None;
        }
        Some(display)
    }

    pub(crate) fn focus(
        &self,
        auth: &AuthStore,
        id: Uuid,
        session: &ValidatedSession,
        origin: &str,
    ) -> bool {
        let Some(display) = self.display(id, session, origin) else {
            return false;
        };
        auth.with_push_delivery(
            &display.grant_id,
            display.revision,
            Some(session),
            None,
            |_| display.acknowledge(Instant::now()),
        )
        .unwrap_or(false)
    }

    pub(crate) async fn wait_for_focus(&self, id: Uuid, session: &ValidatedSession, origin: &str) {
        if let Some(display) = self.display(id, session, origin)
            && display.focus_until > Instant::now()
        {
            tokio::time::sleep_until(display.focus_until).await;
        }
    }

    pub(crate) fn claim(
        &self,
        auth: &AuthStore,
        core: &MailxCore,
        id: Uuid,
        session: &ValidatedSession,
        origin: &str,
    ) -> Option<usize> {
        let display = self.display(id, session, origin)?;
        if Instant::now() < display.focus_until || !display.live() {
            return None;
        }
        let arrival = {
            let mut registry = self.registry.lock().ok()?;
            let arrival = registry.pending_claim(id)?.clone();
            registry.entries.remove(&id);
            arrival
        };
        let mut ids = arrival.filtered_ids();
        if !super::recheck(core, &arrival.source, &mut ids) {
            return None;
        }
        auth.with_push_delivery(
            &display.grant_id,
            display.revision,
            Some(session),
            Some(&arrival.source),
            |_| {
                if !display.live()
                    || !self.retain_eligible(&arrival, &mut ids)
                    || Instant::now() >= arrival.received + CLAIM_LIFETIME
                {
                    return None;
                }
                self.registry
                    .lock()
                    .ok()?
                    .reserve(&display, &arrival.source, &mut ids, None)
                    .then_some(ids.len())
            },
        )
        .ok()?
    }

    pub(crate) fn click(
        &self,
        auth: &AuthStore,
        core: &MailxCore,
        id: Uuid,
        session: &ValidatedSession,
        origin: &str,
    ) -> Option<(String, String)> {
        let display = self.display(id, session, origin)?;
        let (source, email) = self.registry.lock().ok()?.entries.get(&id)?.click.clone()?;
        if !super::recheck(core, &source, &mut vec![email.clone()]) {
            return None;
        }
        auth.with_push_delivery(
            &display.grant_id,
            display.revision,
            Some(session),
            Some(&source),
            |_| (source.account_id.clone(), email),
        )
        .ok()
    }

    pub(crate) fn prepare_copy(
        &self,
        auth: &AuthStore,
        core: &MailxCore,
        id: Uuid,
        session: &ValidatedSession,
        origin: &str,
    ) -> Option<CopyPreparation> {
        self.check_copy(auth, core, id, session, origin, None)
    }

    pub(crate) fn consume_copy(
        &self,
        auth: &AuthStore,
        core: &MailxCore,
        id: Uuid,
        session: &ValidatedSession,
        origin: &str,
        recognition: Uuid,
    ) -> Option<String> {
        match self.check_copy(auth, core, id, session, origin, Some(recognition))? {
            CopyPreparation::Ready { email, .. } => Some(email),
            CopyPreparation::Pending { .. } => None,
        }
    }

    fn check_copy(
        &self,
        auth: &AuthStore,
        core: &MailxCore,
        id: Uuid,
        session: &ValidatedSession,
        origin: &str,
        consume: Option<Uuid>,
    ) -> Option<CopyPreparation> {
        let display = self.display(id, session, origin)?;
        let (binding, email) = {
            let registry = self.registry.lock().ok()?;
            let entry = registry.entries.get(&id)?;
            let action = entry.copy.as_ref()?;
            if consume.is_some() && !action.ready {
                return None;
            }
            (action.binding.clone(), entry.click.as_ref()?.1.clone())
        };
        let arrival = &binding.arrival;
        let mut ids = vec![email.clone()];
        if display.mode != VerificationMode::Code
            || consume.is_some_and(|expected| expected != binding.recognition)
            || !super::recheck(core, &arrival.source, &mut ids)
            || core
                .current(&arrival.source, &email, binding.recognition)
                .is_none()
        {
            return None;
        }
        auth.with_push_delivery(
            &display.grant_id,
            display.revision,
            Some(session),
            Some(&arrival.source),
            |config| {
                if !display.authorized(&config.grant, &arrival.source)
                    || !self.retain_eligible(arrival, &mut ids)
                    || !self.preview_allowed(arrival)
                {
                    return None;
                }
                // The clipboard may fail or another tab may finish first. Only
                // a successful matching confirmation consumes this display.
                let mut registry = self.registry.lock().ok()?;
                let entry = registry.entries.get_mut(&id)?;
                let action = entry.copy.as_ref()?;
                if self.stopped.load(Ordering::Acquire)
                    || !display.live()
                    || !Arc::ptr_eq(&action.binding, &binding)
                {
                    return None;
                }
                if !action.ready {
                    return Some(CopyPreparation::Pending {
                        expires_at: display.expires_ms,
                    });
                }
                if consume.is_some() {
                    entry.copy = None;
                }
                Some(CopyPreparation::Ready {
                    email,
                    recognition: binding.recognition,
                })
            },
        )
        .ok()?
    }
}

#[test]
fn focus_confirmation_requires_an_open_window_and_cannot_reopen_it() {
    let now = Instant::now();
    let grant = PushGrant {
        id: "sample".into(),
        revision: 1,
        session_hash: "session".into(),
        origin: "https://test.example".into(),
        expires_at: Utc::now().timestamp_millis() + 60_000,
        sources: Vec::new(),
    };
    for ms in [499, 500, 501] {
        let display = Display::new(&grant, true, VerificationMode::Off, now);
        assert_eq!(
            display.acknowledge(now + Duration::from_millis(ms)),
            ms < 500
        );
        assert!(!display.acknowledge(now + FOCUS));
    }
    let silent = Display::new(&grant, true, VerificationMode::Off, now);
    assert!(silent.acknowledge(now));
    assert!(!silent.acknowledge(now));
    let immediate = Display::new(&grant, false, VerificationMode::Off, now);
    assert!(!immediate.acknowledge(now));
    assert_eq!(immediate.ttl(Utc::now().timestamp_millis() + 999), 0);
}
