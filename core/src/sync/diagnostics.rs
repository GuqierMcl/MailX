use std::hash::{BuildHasher, RandomState};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::diagnostics::{DiagnosticBackend, DiagnosticContext, DiagnosticEvent, DiagnosticSink};
use crate::imap::Session;
use crate::sync::manager::{SyncFailure, SyncFailureCode, WorkerToken};

pub(super) struct RoundDiagnostics {
    sink: DiagnosticSink,
    context: DiagnosticContext,
}

pub(crate) fn account_alias(account_id: &str) -> u64 {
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

impl RoundDiagnostics {
    pub(super) fn new(sink: DiagnosticSink, token: &WorkerToken) -> Self {
        let backend = if token.is_ews() {
            DiagnosticBackend::Exchange
        } else if token.is_graph() {
            DiagnosticBackend::Graph
        } else {
            DiagnosticBackend::Imap
        };
        Self {
            sink,
            context: round_context(&token.account_id, backend),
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
