//! How one account's connections share its server's patience.
//!
//! Every connection signs in by itself. When the server says it is limiting
//! sign-ins, one connection learning that is enough: the others wait with it
//! instead of each finding out, which is what keeps such a limit in place.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::{MutexGuard, watch};
use tokio::time::Instant;

use crate::diagnostics::ImapLoginReason;
use crate::imap::ImapError;

/// The first pause is short enough to end before the interface starts to
/// mention the failure; each further one doubles, up to the longest.
const FIRST_PAUSE: Duration = Duration::from_secs(20);
const LONGEST_PAUSE: Duration = Duration::from_secs(5 * 60);
/// How long connections are kept to a minimum after the server refused one
/// for having too many open.
const CROWDED_FOR: Duration = Duration::from_secs(10 * 60);

/// Up to 25% extra, so accounts do not retry in lockstep. The clock's
/// sub-second part is random enough for that.
pub(super) fn with_jitter(base: Duration) -> Duration {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.subsec_nanos());
    base + base.mul_f64(f64::from(nanos % 1000) / 4000.0)
}

/// Who is waiting for a sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SignInFor {
    /// Someone asked for it and is looking at the result: always tried.
    User,
    Background,
}

#[derive(Clone, Copy, Debug, Default)]
struct State {
    /// Pauses since the last successful sign-in.
    pauses: u32,
    /// When the pause ends. Stays set after that until a sign-in succeeds:
    /// meanwhile background sign-ins are tried one at a time.
    until: Option<Instant>,
    crowded_until: Option<Instant>,
}

impl State {
    fn paused(&self) -> bool {
        self.until.is_some_and(|until| until > Instant::now())
    }

    fn crowded(&self) -> bool {
        self.crowded_until
            .is_some_and(|until| until > Instant::now())
    }
}

/// The pause shared by one account's connections.
#[derive(Debug)]
pub(crate) struct SignInGate {
    state: watch::Sender<State>,
    trial: tokio::sync::Mutex<()>,
}

/// Permission for one sign-in; kept until its result is recorded.
pub(crate) struct Turn<'a> {
    _trial: Option<MutexGuard<'a, ()>>,
}

impl Default for SignInGate {
    fn default() -> Self {
        Self {
            state: watch::channel(State::default()).0,
            trial: tokio::sync::Mutex::new(()),
        }
    }
}

impl SignInGate {
    /// Asks to sign in. `None` means the server would only refuse again: the
    /// caller treats it as [`ImapError::ServerBusy`] and stays off the network.
    pub(crate) async fn enter(&self, who: SignInFor) -> Option<Turn<'_>> {
        if who == SignInFor::User || self.state.borrow().until.is_none() {
            return Some(Turn { _trial: None });
        }
        if self.paused() {
            return None;
        }
        // The pause is over but unproven. One connection tries; the others
        // wait here for how it went.
        let trial = self.trial.lock().await;
        let state = *self.state.borrow();
        (!state.paused()).then(|| Turn {
            _trial: state.until.is_some().then_some(trial),
        })
    }

    /// Learns from a sign-in that was really made.
    pub(crate) fn record(&self, failure: Option<(&ImapError, ImapLoginReason)>) {
        match failure {
            None => {
                self.state.send_if_modified(|state| {
                    let changed = state.until.take().is_some();
                    state.pauses = 0;
                    changed
                });
            }
            // Not a pause for everyone: whoever is connected can stay so, and
            // the refused connection waits by itself.
            Some((ImapError::ServerBusy, ImapLoginReason::ConnectionLimit)) => {
                self.state.send_modify(|state| {
                    state.crowded_until = Some(Instant::now() + CROWDED_FOR);
                });
            }
            Some((ImapError::ServerBusy, _)) => {
                self.state.send_if_modified(|state| {
                    // Several connections refused together are one refusal.
                    if state.paused() {
                        return false;
                    }
                    let pause = FIRST_PAUSE
                        .saturating_mul(1u32 << state.pauses.min(4))
                        .min(LONGEST_PAUSE);
                    state.pauses = state.pauses.saturating_add(1);
                    state.until = Some(Instant::now() + with_jitter(pause));
                    true
                });
            }
            Some(_) => {}
        }
    }

    pub(crate) fn paused(&self) -> bool {
        self.state.borrow().paused()
    }

    /// Completes once the pause is over, whether it ran out, was lifted or a
    /// sign-in succeeded meanwhile.
    pub(crate) async fn opened(&self) {
        let mut state = self.state.subscribe();
        loop {
            let current = *state.borrow_and_update();
            let Some(until) = current.until.filter(|_| current.paused()) else {
                return;
            };
            tokio::select! {
                () = tokio::time::sleep_until(until) => {}
                changed = state.changed() => if changed.is_err() { return },
            }
        }
    }

    /// Someone asked for an attempt now, or changed what could be the cause.
    /// If the server refuses again, the pause is as long as this one was.
    pub(crate) fn allow_now(&self) {
        self.state.send_if_modified(|state| {
            let paused = state.paused();
            if paused {
                state.until = Some(Instant::now());
                state.pauses = state.pauses.saturating_sub(1);
            }
            paused
        });
    }

    /// Whether the server lately refused a connection for having too many.
    pub(crate) fn crowded(&self) -> bool {
        self.state.borrow().crowded()
    }

    /// Completes when the server refuses a connection for having too many.
    pub(crate) async fn until_crowded(&self) {
        let mut state = self.state.subscribe();
        // The sender lives as long as `self`, so this only ends with a value.
        let _ = state.wait_for(State::crowded).await;
    }
}

/// Every account's gate, shared by all connections of the process.
#[derive(Debug, Default)]
pub(crate) struct SignInGates(Mutex<HashMap<String, (u32, Arc<SignInGate>)>>);

impl SignInGates {
    /// The gate for the account as configured at `revision`. An edited account
    /// starts afresh: another server or login says nothing about the old one.
    pub(crate) fn gate(&self, account_id: &str, revision: u32) -> Arc<SignInGate> {
        let mut gates = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((known, gate)) = gates.get(account_id)
            && *known >= revision
        {
            return gate.clone();
        }
        let gate = Arc::new(SignInGate::default());
        gates.insert(account_id.to_owned(), (revision, gate.clone()));
        gate
    }

    /// The account's gate, if anything has signed in for it yet.
    pub(crate) fn current(&self, account_id: &str) -> Option<Arc<SignInGate>> {
        let gates = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        gates.get(account_id).map(|(_, gate)| gate.clone())
    }

    /// The account's gate while it holds sign-ins back.
    pub(crate) fn paused(&self, account_id: &str) -> Option<Arc<SignInGate>> {
        self.current(account_id).filter(|gate| gate.paused())
    }

    pub(crate) fn allow_now(&self, account_id: &str) {
        if let Some(gate) = self.current(account_id) {
            gate.allow_now();
        }
    }
}

#[cfg(test)]
impl SignInGate {
    /// The state after the server refused one more sign-in.
    pub(crate) fn refuse(&self) {
        self.record(Some((&ImapError::ServerBusy, ImapLoginReason::Limit)));
    }

    pub(crate) fn refuse_for_connections(&self) {
        self.record(Some((
            &ImapError::ServerBusy,
            ImapLoginReason::ConnectionLimit,
        )));
    }

    fn pause_left(&self) -> Option<Duration> {
        let state = *self.state.borrow();
        state
            .until
            .filter(|_| state.paused())
            .map(|until| until - Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close_to(left: Option<Duration>, seconds: u64) {
        let left = left.expect("paused");
        let base = Duration::from_secs(seconds);
        assert!(
            left >= base && left <= base + base / 4,
            "{left:?} for {seconds}"
        );
    }

    async fn granted(gate: &SignInGate) -> bool {
        gate.enter(SignInFor::Background).await.is_some()
    }

    #[tokio::test(start_paused = true)]
    async fn each_refusal_after_a_pause_doubles_the_next_one() {
        let gate = SignInGate::default();
        assert!(granted(&gate).await);
        for seconds in [20, 40, 80, 160, 300, 300] {
            gate.refuse();
            close_to(gate.pause_left(), seconds);
            assert!(!granted(&gate).await);
            gate.opened().await;
            assert!(!gate.paused());
            assert!(granted(&gate).await);
        }
        gate.record(None);
        gate.refuse();
        close_to(gate.pause_left(), 20);
    }

    #[tokio::test(start_paused = true)]
    async fn connections_refused_together_count_once() {
        let gate = SignInGate::default();
        gate.refuse();
        let left = gate.pause_left();
        gate.refuse();
        gate.refuse();
        assert_eq!(gate.pause_left(), left);
        gate.opened().await;
        gate.refuse();
        close_to(gate.pause_left(), 40);
    }

    #[tokio::test(start_paused = true)]
    async fn other_failures_neither_pause_nor_end_a_pause() {
        let gate = SignInGate::default();
        gate.record(Some((&ImapError::Timeout, ImapLoginReason::Timeout)));
        assert!(!gate.paused());
        gate.refuse();
        gate.record(Some((&ImapError::Timeout, ImapLoginReason::Timeout)));
        assert!(gate.paused());
    }

    #[tokio::test(start_paused = true)]
    async fn the_user_is_never_held_back_and_a_success_ends_the_pause() {
        let gate = Arc::new(SignInGate::default());
        gate.refuse();
        let waiting = tokio::spawn({
            let gate = gate.clone();
            async move {
                let started = Instant::now();
                gate.opened().await;
                started.elapsed()
            }
        });
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(gate.enter(SignInFor::User).await.is_some());
        gate.record(None);
        assert_eq!(waiting.await.unwrap(), Duration::from_secs(3));
        assert!(granted(&gate).await);
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_pause_one_connection_tries_and_the_others_follow_its_result() {
        for succeeds in [true, false] {
            let gate = Arc::new(SignInGate::default());
            gate.refuse();
            gate.opened().await;
            let first = gate.enter(SignInFor::Background).await.expect("one tries");
            let others: Vec<_> = (0..3)
                .map(|_| {
                    let gate = gate.clone();
                    tokio::spawn(async move { granted(&gate).await })
                })
                .collect();
            tokio::time::sleep(Duration::from_secs(1)).await;
            assert!(others.iter().all(|other| !other.is_finished()));
            if succeeds {
                gate.record(None);
            } else {
                gate.refuse();
            }
            drop(first);
            for other in others {
                assert_eq!(other.await.unwrap(), succeeds);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn asking_again_lifts_the_pause_without_making_the_next_one_longer() {
        let gate = SignInGate::default();
        gate.refuse();
        gate.opened().await;
        gate.refuse();
        close_to(gate.pause_left(), 40);
        gate.allow_now();
        assert!(!gate.paused());
        gate.refuse();
        close_to(gate.pause_left(), 40);
        // Nothing to lift: a later refusal still counts.
        gate.opened().await;
        gate.allow_now();
        gate.refuse();
        close_to(gate.pause_left(), 80);
    }

    #[tokio::test(start_paused = true)]
    async fn too_many_connections_is_remembered_without_a_pause() {
        let gate = Arc::new(SignInGate::default());
        assert!(!gate.crowded());
        let waiting = tokio::spawn({
            let gate = gate.clone();
            async move { gate.until_crowded().await }
        });
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!waiting.is_finished());
        gate.refuse_for_connections();
        waiting.await.unwrap();
        assert!(gate.crowded());
        assert!(!gate.paused());
        assert!(granted(&gate).await);
        gate.record(None);
        assert!(gate.crowded());
        tokio::time::sleep(CROWDED_FOR).await;
        assert!(!gate.crowded());
    }

    #[test]
    fn an_edited_account_starts_with_a_fresh_gate() {
        let gates = SignInGates::default();
        assert!(gates.current("a").is_none());
        let first = gates.gate("a", 1);
        first.refuse();
        assert!(Arc::ptr_eq(&first, &gates.gate("a", 1)));
        assert!(gates.paused("a").is_some());
        assert!(gates.paused("b").is_none());
        let second = gates.gate("a", 2);
        assert!(!second.paused());
        // A connection still starting for the old settings changes nothing.
        assert!(Arc::ptr_eq(&second, &gates.gate("a", 1)));
    }
}
