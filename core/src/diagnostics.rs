//! Host-supplied diagnostics containing only typed events and aggregate data.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::SyncFailureCode;

/// The host owns persistence. Callbacks run inline and should return quickly.
pub type DiagnosticSink = Arc<dyn Fn(DiagnosticEvent) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticBackend {
    Imap,
    Exchange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct DiagnosticContext {
    /// An opaque, process-local account identifier.
    pub account: u64,
    pub round: u64,
    pub backend: DiagnosticBackend,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImapSearchKind {
    Since,
    Flagged,
    History,
    Unseen,
    Uids,
    /// Finding a moved message in its new folder by `Message-ID`.
    Moved,
    /// Checking whether a previous APPEND already saved the message.
    SentCopy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImapFlagsPhase {
    Initial,
    Retry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImapDiagnosticOutcome {
    Complete,
    Incomplete,
    EmptyFromSelection,
    /// SEARCH completed with only a tagged OK in a folder not known to be
    /// empty; read as no matches.
    EmptyWithoutData,
    MissingEnumeration,
    InvalidEnumeration,
    UnrequestedUids,
    Rejected,
    Mailbox,
    Transport,
    Timeout,
    Protocol,
    Policy,
    Authentication,
    Unsupported,
    TooLarge,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum DiagnosticEvent {
    Startup,
    StartupReady,
    StartupFailure {
        code: crate::ErrorCode,
    },
    SyncFailure {
        context: DiagnosticContext,
        code: SyncFailureCode,
        will_retry: bool,
    },
    SyncRetry {
        context: DiagnosticContext,
        delay_ms: u64,
    },
    SyncRecovery {
        context: DiagnosticContext,
    },
    ImapSearch {
        context: DiagnosticContext,
        kind: ImapSearchKind,
        outcome: ImapDiagnosticOutcome,
        requested: Option<usize>,
        matches: usize,
        selected_empty: Option<bool>,
        exists_changed: bool,
        uid_validity_changed: bool,
        esearch_advertised: bool,
        imap4rev2_advertised: bool,
    },
    ImapFlags {
        context: DiagnosticContext,
        phase: ImapFlagsPhase,
        outcome: ImapDiagnosticOutcome,
        requested: usize,
        returned: usize,
    },
    /// A panic anywhere in the process, including ones an add-on caught and
    /// recovered from. Only the source location: the message can quote mail.
    Panic {
        location: String,
    },
    /// A part of the interface failed to render and was replaced by its fallback.
    UiFailure {
        area: UiArea,
    },
    /// An optional automatic clipboard operation failed. No code or mail data.
    VerificationCodeCopyFailure {
        code: crate::ErrorCode,
    },
    ReceivedAsFailure {
        code: crate::ErrorCode,
    },
}

/// Interface areas that report their own render failures. Names only, so a
/// report never carries mail content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub enum UiArea {
    App,
    ReadingPane,
    Summary,
    ActionItems,
    VerificationCode,
    Translation,
    ImageStatus,
    ProviderHelp,
    Assistant,
}

/// Runs an optional add-on of reading (quote folding, date detection, calendar
/// invites, ...). A panic inside it yields `fallback()` instead, so the email
/// still shows without the add-on. The host's panic hook records where it was.
pub fn addon<T>(run: impl FnOnce() -> T, fallback: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|_| fallback())
}

/// `file:line:column` relative to the crate, without the build machine's paths.
pub fn panic_location(file: &str, line: u32, column: u32) -> String {
    let file = file.replace('\\', "/");
    let relative = match file.rfind("/src/") {
        Some(src) if file.starts_with('/') || file.contains(':') => {
            let start = file[..src].rfind('/').map_or(0, |slash| slash + 1);
            &file[start..]
        }
        _ => file.as_str(),
    };
    format!("{relative}:{line}:{column}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addon_failures_fall_back() {
        assert_eq!(addon(|| 1, || 0), 1);
        assert_eq!(addon(|| -> i32 { panic!("addon bug") }, || 0), 0);
    }

    #[test]
    fn panic_locations_drop_machine_paths() {
        assert_eq!(
            panic_location("core/src/mail/calendar.rs", 105, 20),
            "core/src/mail/calendar.rs:105:20"
        );
        assert_eq!(
            panic_location(
                "/Users/someone/.cargo/registry/src/index/mail-parser-0.11.9/src/parsers/mime.rs",
                3,
                1
            ),
            "mail-parser-0.11.9/src/parsers/mime.rs:3:1"
        );
        assert_eq!(
            panic_location("C:\\Users\\someone\\MailX\\core\\src\\app.rs", 7, 2),
            "core/src/app.rs:7:2"
        );
    }
}
