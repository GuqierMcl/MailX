//! The sync worker's connection between two rounds.
//!
//! Rounds follow each other within seconds or a few minutes, so signing in for
//! each one costs far more than it reads and is what servers limit first. The
//! connection is only kept where that is safe: see [`HeldSession::reusable`].

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use super::sign_in::SignInGate;
use crate::imap::Session;
use crate::net::{ProxyRoute, same_proxy};

/// Shorter than the five minutes after which home routers and proxies forget
/// an idle connection, so none needs to be kept alive with extra commands.
pub(super) const HOLD_LIMIT: Duration = Duration::from_secs(4 * 60);
/// A live connection answers within a moment; a dead one never does.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(3);

pub(super) struct HeldSession {
    pub session: Session,
    /// How the server was reached; a changed system proxy ends the connection.
    proxy: Option<ProxyRoute>,
}

impl HeldSession {
    pub(super) fn new(session: Session, proxy: Option<ProxyRoute>) -> Self {
        Self { session, proxy }
    }

    /// Whether another round may use the connection. The mailbox read last is
    /// still open, and a server may answer `STATUS` for it from the view it had
    /// then, hiding new mail. `UNSELECT` leaves it; `CLOSE` would delete mail.
    fn reusable(&self) -> bool {
        self.session.supports("UNSELECT")
    }

    /// Leaves the mailbox before the wait instead of after it: some servers
    /// refuse to rename or delete a folder that a connection has open.
    async fn settle(&mut self) -> bool {
        let left = tokio::time::timeout(ANSWER_TIMEOUT, self.session.leave_mailbox()).await;
        matches!(left, Ok(Ok(_)))
    }

    async fn log_out(self) {
        let _ = tokio::time::timeout(LOGOUT_TIMEOUT, self.session.logout()).await;
    }
}

/// The held connection, checked and ready for another round. `None` when there
/// is none or it no longer serves: the caller signs in as if for the first
/// time, and nothing is reported.
pub(super) async fn resume(
    held: &mut Option<HeldSession>,
    proxy: Option<&ProxyRoute>,
) -> Option<Session> {
    let mut held = held.take()?;
    if !held.reusable() || !same_proxy(held.proxy.as_ref(), proxy) {
        held.log_out().await;
        return None;
    }
    let ready = tokio::time::timeout(ANSWER_TIMEOUT, held.session.resume()).await;
    ready.ok()?.ok()?;
    // A failed identity extension probe disables it only for the current round.
    held.session.identity_disabled = false;
    Some(held.session)
}

/// Runs `wait` with the connection kept open, but no mailbox, for as long as
/// that helps, then logs out and goes on waiting. `soon` tells whether the next
/// round is due before [`HOLD_LIMIT`]. A server that finds too many connections
/// open gets this one back at once.
pub(super) async fn wait_with(
    held: &mut Option<HeldSession>,
    soon: bool,
    gate: Option<Arc<SignInGate>>,
    wait: impl Future<Output = bool>,
) -> bool {
    let crowded = gate.as_ref().is_some_and(|gate| gate.crowded());
    let Some(kept) = held.as_mut() else {
        return wait.await;
    };
    let mut wait = std::pin::pin!(wait);
    if soon && !crowded && kept.reusable() && kept.settle().await {
        tokio::select! {
            biased;
            go_on = &mut wait => return go_on,
            () = tokio::time::sleep(HOLD_LIMIT) => {}
            () = async {
                match &gate {
                    Some(gate) => gate.until_crowded().await,
                    None => std::future::pending().await,
                }
            } => {}
        }
    }
    if let Some(kept) = held.take() {
        kept.log_out().await;
    }
    wait.await
}

#[cfg(test)]
mod tests {
    use tokio::task::JoinHandle;
    use tokio::time::Instant;

    use super::*;
    use crate::accounts::types::ProxyKind;
    use crate::imap::scripted_session;

    fn proxy(port: u16) -> ProxyRoute {
        ProxyRoute {
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port,
            auth: None,
        }
    }

    /// A connection whose server expects nothing but a goodbye, and when.
    async fn leaves(capabilities: &str) -> (Option<HeldSession>, JoinHandle<Duration>) {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let started = Instant::now();
        let (session, _) = scripted_session(capabilities, move |mut peer| async move {
            peer.logout().await;
            let _ = sender.send(started.elapsed());
        })
        .await;
        (
            Some(HeldSession::new(session, None)),
            tokio::spawn(async move { receiver.await.expect("a goodbye") }),
        )
    }

    async fn round_after(wait: Duration) -> bool {
        tokio::time::sleep(wait).await;
        true
    }

    const UNSELECT: &str = "IMAP4rev1 UNSELECT";
    const MINUTE: Duration = Duration::from_secs(60);

    #[tokio::test(start_paused = true)]
    async fn the_connection_outlasts_a_short_wait() {
        let (session, server) = scripted_session(UNSELECT, |mut peer| async move {
            assert!(peer.line().await.is_none(), "nothing is said meanwhile");
        })
        .await;
        let mut held = Some(HeldSession::new(session, None));
        assert!(wait_with(&mut held, true, None, round_after(3 * MINUTE)).await);
        assert!(held.is_some());
        drop(held);
        server.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_long_wait_goes_on_without_the_connection() {
        let started = Instant::now();
        let (mut held, left) = leaves(UNSELECT).await;
        assert!(wait_with(&mut held, true, None, round_after(10 * MINUTE)).await);
        assert!(held.is_none());
        assert_eq!(left.await.unwrap(), HOLD_LIMIT);
        assert_eq!(started.elapsed(), 10 * MINUTE);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_cannot_serve_the_next_round_is_closed_at_once() {
        let crowded = Arc::new(SignInGate::default());
        crowded.refuse_for_connections();
        for (capabilities, soon, gate) in [
            ("IMAP4rev1", true, None),
            (UNSELECT, false, None),
            (UNSELECT, true, Some(crowded)),
        ] {
            let (mut held, left) = leaves(capabilities).await;
            assert!(wait_with(&mut held, soon, gate, round_after(MINUTE)).await);
            assert!(held.is_none());
            assert_eq!(left.await.unwrap(), Duration::ZERO);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_connection_makes_room_when_the_server_has_too_many() {
        let gate = Arc::new(SignInGate::default());
        let (mut held, left) = leaves(UNSELECT).await;
        tokio::spawn({
            let gate = gate.clone();
            async move {
                tokio::time::sleep(Duration::from_secs(7)).await;
                gate.refuse_for_connections();
            }
        });
        assert!(wait_with(&mut held, true, Some(gate), round_after(MINUTE)).await);
        assert!(held.is_none());
        assert_eq!(left.await.unwrap(), Duration::from_secs(7));
    }

    #[tokio::test(start_paused = true)]
    async fn another_proxy_or_a_server_without_unselect_needs_a_new_connection() {
        for (capabilities, opened, now) in [
            (UNSELECT, None, Some(proxy(1080))),
            (UNSELECT, Some(proxy(1080)), None),
            (UNSELECT, Some(proxy(1080)), Some(proxy(1081))),
            ("IMAP4rev1", None, None),
        ] {
            let (session, server) = scripted_session(capabilities, |mut peer| async move {
                peer.logout().await;
            })
            .await;
            let mut held = Some(HeldSession::new(session, opened));
            assert!(resume(&mut held, now.as_ref()).await.is_none());
            assert!(held.is_none());
            server.await.unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_connection_that_answers_is_used_again() {
        let (session, _server) = scripted_session(UNSELECT, |mut peer| async move {
            let tag = peer.expect("NOOP").await;
            peer.send(&format!("{tag} OK\r\n")).await;
            let _ = peer.line().await;
        })
        .await;
        let mut connection = HeldSession::new(session, Some(proxy(1080)));
        connection.session.identity_disabled = true;
        let mut held = Some(connection);
        let resumed = resume(&mut held, Some(&proxy(1080))).await.unwrap();
        assert!(!resumed.identity_disabled);
        drop(resumed);

        // A connection that died without notice costs a few seconds at most.
        let (session, _server) = scripted_session(UNSELECT, |mut peer| async move {
            peer.expect("NOOP").await;
            std::future::pending::<()>().await;
        })
        .await;
        let mut held = Some(HeldSession::new(session, None));
        let started = Instant::now();
        assert!(resume(&mut held, None).await.is_none());
        assert_eq!(started.elapsed(), ANSWER_TIMEOUT);
    }

    #[tokio::test(start_paused = true)]
    async fn no_mailbox_stays_open_during_the_wait() {
        let started = Instant::now();
        let (mut session, server) = scripted_session(UNSELECT, move |mut peer| async move {
            peer.examine().await;
            let tag = peer.expect("UNSELECT").await;
            assert_eq!(started.elapsed(), Duration::ZERO);
            peer.send(&format!("{tag} OK\r\n")).await;
            let tag = peer.expect("NOOP").await;
            assert_eq!(started.elapsed(), MINUTE);
            peer.send(&format!("{tag} OK\r\n")).await;
        })
        .await;
        session.examine("INBOX").await.unwrap();
        let mut held = Some(HeldSession::new(session, None));
        assert!(wait_with(&mut held, true, None, round_after(MINUTE)).await);
        assert!(resume(&mut held, None).await.is_some());
        server.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_cannot_leave_its_mailbox_is_given_up() {
        for refused in [true, false] {
            let (mut session, _server) = scripted_session(UNSELECT, move |mut peer| async move {
                peer.examine().await;
                let tag = peer.expect("UNSELECT").await;
                if refused {
                    peer.send(&format!("{tag} BAD unknown command\r\n")).await;
                }
                std::future::pending::<()>().await;
            })
            .await;
            session.examine("INBOX").await.unwrap();
            let mut held = Some(HeldSession::new(session, None));
            let started = Instant::now();
            let wait = async {
                tokio::time::sleep_until(started + MINUTE).await;
                true
            };
            assert!(wait_with(&mut held, true, None, wait).await);
            assert!(held.is_none());
            assert_eq!(started.elapsed(), MINUTE);
        }
    }
}
