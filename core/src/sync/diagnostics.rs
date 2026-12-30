use std::hash::{BuildHasher, RandomState};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::accounts::sync_plan::SyncPlan;
use crate::diagnostics::{
    DiagnosticBackend, DiagnosticContext, DiagnosticEvent, DiagnosticSink, ImapLoginChannel,
    PushState,
};
use crate::events::NewMail;
use crate::imap::{self, ImapError, LoginTrace, Session};
use crate::sync::headers::MessageRecord;
use crate::sync::idle::IdleHealth;
use crate::sync::manager::{SyncFailure, SyncFailureCode, WorkerToken};
use crate::sync::sign_in::SignInFor;

pub(super) struct RoundDiagnostics {
    sink: DiagnosticSink,
    context: DiagnosticContext,
}

pub fn account_alias(account_id: &str) -> u64 {
    // A new random key on every launch keeps these aliases local to this process.
    static ALIASES: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    ALIASES.hash_one(account_id)
}

/// The same opaque, per-launch treatment for folders: enough to tell two
/// failing folders apart within one run without recording their names.
pub(crate) fn folder_alias(folder_id: &str) -> u64 {
    static ALIASES: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    ALIASES.hash_one(folder_id)
}

/// The same opaque, per-launch treatment for messages: enough to correlate
/// repeated retries of the same message within one run without recording UIDs,
/// message IDs, subjects, or addresses.
pub(crate) fn message_alias(message_id: &str) -> u64 {
    static ALIASES: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    ALIASES.hash_one(message_id)
}

/// A fresh context for one sync or write-back round of `account_id`. Rounds
/// share one counter, so a write-back round never reuses a sync round's number.
pub(crate) fn round_context(account_id: &str, backend: DiagnosticBackend) -> DiagnosticContext {
    static NEXT_ROUND: AtomicU64 = AtomicU64::new(1);
    DiagnosticContext {
        account: account_alias(account_id),
        round: NEXT_ROUND.fetch_add(1, Ordering::Relaxed),
        backend,
    }
}

pub(super) fn token_backend(token: &WorkerToken) -> DiagnosticBackend {
    if token.is_ews() {
        DiagnosticBackend::Exchange
    } else if token.is_graph() {
        DiagnosticBackend::Graph
    } else {
        DiagnosticBackend::Imap
    }
}

/// Signs in for one of the account's background connections, unless the server
/// is limiting sign-ins right now. A failure leaves its stage and a fixed
/// reason in the log, whichever connection it was.
pub(crate) async fn open_session(
    plan: &SyncPlan,
    channel: ImapLoginChannel,
    sink: Option<DiagnosticSink>,
) -> Result<Session, ImapError> {
    sign_in(plan, SignInFor::Background, channel, sink, async |trace| {
        imap::open_session_traced(&plan.route, &plan.login, trace).await
    })
    .await
}

/// [`open_session`] for a dedicated body connection.
pub(crate) async fn open_body_session(
    plan: &SyncPlan,
    who: SignInFor,
    channel: ImapLoginChannel,
    sink: Option<DiagnosticSink>,
) -> Result<Session, ImapError> {
    sign_in(plan, who, channel, sink, async |trace| {
        imap::open_body_session_traced(&plan.route, &plan.login, trace).await
    })
    .await
}

async fn sign_in(
    plan: &SyncPlan,
    who: SignInFor,
    channel: ImapLoginChannel,
    sink: Option<DiagnosticSink>,
    attempt: impl AsyncFnOnce(&LoginTrace) -> Result<Session, ImapError>,
) -> Result<Session, ImapError> {
    // Not logged: nothing was tried, and the refusal behind the pause was.
    let Some(_turn) = plan.sign_in.enter(who).await else {
        return Err(ImapError::ServerBusy);
    };
    let trace = LoginTrace::default();
    let result = attempt(&trace).await;
    let failure = result.as_ref().err().map(|error| {
        let (stage, reason) = trace.failure(error);
        if let Some(sink) = sink {
            sink(DiagnosticEvent::ImapLoginFailure {
                account: account_alias(&plan.account_id),
                channel,
                stage,
                reason,
            });
        }
        (error, reason)
    });
    plan.sign_in.record(failure);
    result
}

/// Logs how well push covers one account.
pub(super) struct PushDiagnostics {
    sink: DiagnosticSink,
    account: u64,
    backend: DiagnosticBackend,
}

impl PushDiagnostics {
    pub(super) fn new(sink: DiagnosticSink, token: &WorkerToken) -> Self {
        Self {
            sink,
            account: account_alias(&token.account_id),
            backend: token_backend(token),
        }
    }

    pub(super) fn state(&self, health: IdleHealth) {
        (self.sink)(DiagnosticEvent::PushState {
            account: self.account,
            backend: self.backend,
            state: match health {
                IdleHealth::Starting => PushState::Starting,
                IdleHealth::Live => PushState::Live,
                IdleHealth::Reconnecting => PushState::Reconnecting,
                IdleHealth::Unsupported => PushState::Unsupported,
                IdleHealth::Disabled => PushState::Disabled,
            },
        });
    }
}

/// The mail one pass over a folder stored, sorted by why it is or is not news.
/// Only for the log: what is announced is decided by the store.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct StoredMail {
    pub baseline: bool,
    pub total: usize,
    pub not_newer: usize,
    pub already_read: usize,
    pub too_old: usize,
}

impl StoredMail {
    /// `newer` tells whether each message lies above the newest one known
    /// before this pass; `None` when the folder had nothing to compare with.
    pub(super) fn count(
        records: &[MessageRecord],
        newer: Option<impl Fn(&MessageRecord) -> bool>,
        since: &str,
    ) -> Self {
        let mut mail = Self {
            total: records.len(),
            ..Self::default()
        };
        let Some(newer) = newer else {
            mail.baseline = !records.is_empty();
            return mail;
        };
        for record in records {
            if !newer(record) {
                mail.not_newer += 1;
            } else if record.is_read {
                mail.already_read += 1;
            } else if record.received_at.as_str() < since {
                mail.too_old += 1;
            }
        }
        mail
    }

    pub(super) fn add(&mut self, batch: Self) {
        self.baseline |= batch.baseline;
        self.total += batch.total;
        self.not_newer += batch.not_newer;
        self.already_read += batch.already_read;
        self.too_old += batch.too_old;
    }
}

/// How the arrivals of one pass fared before they reached the host.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct AnnouncedMail {
    /// Stored and worth a notice.
    pub arrivals: usize,
    /// Of those, still unread and not from a blocked sender.
    pub visible: usize,
    /// Of those, not muted by a rule or category.
    pub announced: usize,
}

impl AnnouncedMail {
    pub(super) fn new(
        arrivals: usize,
        inbox: Option<&NewMail>,
        notification: Option<&NewMail>,
    ) -> Self {
        let count = |mail: Option<&NewMail>| mail.map_or(0, |mail| mail.messages.len());
        Self {
            arrivals,
            visible: count(inbox),
            announced: count(notification),
        }
    }
}

pub(super) fn log_new_mail(
    sink: &DiagnosticSink,
    account_id: &str,
    backend: DiagnosticBackend,
    folder: u64,
    inbox: bool,
    stored: StoredMail,
    mail: AnnouncedMail,
) {
    let explained = stored.not_newer + stored.already_read + stored.too_old + mail.arrivals;
    sink(DiagnosticEvent::NewMail {
        account: account_alias(account_id),
        backend,
        folder,
        inbox,
        baseline: stored.baseline,
        stored: stored.total,
        not_newer: stored.not_newer,
        already_read: stored.already_read,
        too_old: stored.too_old,
        other: if stored.baseline {
            0
        } else {
            stored.total.saturating_sub(explained)
        },
        withheld: mail.arrivals.saturating_sub(mail.visible),
        muted: mail.visible.saturating_sub(mail.announced),
        announced: mail.announced,
    });
}

impl RoundDiagnostics {
    pub(super) fn new(sink: DiagnosticSink, token: &WorkerToken) -> Self {
        Self {
            sink,
            context: round_context(&token.account_id, token_backend(token)),
        }
    }

    pub(super) fn attach(&self, session: &mut Session) {
        session.set_diagnostics(self.sink.clone(), self.context);
    }

    pub(super) fn failure(&self, failure: &SyncFailure) {
        (self.sink)(DiagnosticEvent::SyncFailure {
            context: self.context,
            code: failure.code,
            will_retry: failure.will_retry,
        });
    }

    /// Attributes a failure to one folder. The folder travels as its alias and
    /// the command as its verb, so the log never carries a folder name.
    pub(super) fn folder_failure(
        &self,
        folder: u64,
        code: SyncFailureCode,
        command: Option<String>,
    ) {
        (self.sink)(DiagnosticEvent::SyncFolderFailure {
            context: self.context,
            folder,
            code,
            command,
        });
    }

    pub(super) fn retry(&self, delay: Duration) {
        (self.sink)(DiagnosticEvent::SyncRetry {
            context: self.context,
            delay_ms: u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
        });
    }

    pub(super) fn recovered(&self) {
        (self.sink)(DiagnosticEvent::SyncRecovery {
            context: self.context,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_mail_is_fully_accounted_for() {
        let records = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let written = records.clone();
        let sink: DiagnosticSink =
            std::sync::Arc::new(move |event| written.lock().unwrap().push(event));
        log_new_mail(
            &sink,
            "account",
            DiagnosticBackend::Exchange,
            7,
            true,
            StoredMail {
                total: 9,
                not_newer: 1,
                already_read: 2,
                too_old: 1,
                ..StoredMail::default()
            },
            AnnouncedMail {
                arrivals: 4,
                visible: 3,
                announced: 1,
            },
        );
        assert_eq!(
            *records.lock().unwrap(),
            [DiagnosticEvent::NewMail {
                account: account_alias("account"),
                backend: DiagnosticBackend::Exchange,
                folder: 7,
                inbox: true,
                baseline: false,
                stored: 9,
                not_newer: 1,
                already_read: 2,
                too_old: 1,
                other: 1,
                withheld: 1,
                muted: 2,
                announced: 1,
            }]
        );
    }
}
