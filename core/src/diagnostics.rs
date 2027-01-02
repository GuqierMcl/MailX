//! Host-supplied diagnostics containing only typed events and aggregate data.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::SyncFailureCode;

/// The opaque, per-launch number an account goes by in the log, for events the
/// host records itself.
pub use crate::sync::diagnostics::account_alias;

/// The host owns persistence. Callbacks run inline and should return quickly.
pub type DiagnosticSink = Arc<dyn Fn(DiagnosticEvent) + Send + Sync>;

/// Process-local diagnostic sink cell shared across the primary writer
/// [`crate::AccountService`] and its pooled read-only WAL snapshot siblings.
#[derive(Clone, Default)]
pub(crate) struct SharedDiagnosticSink(std::sync::Arc<std::sync::RwLock<Option<DiagnosticSink>>>);

impl SharedDiagnosticSink {
    pub(crate) fn get(&self) -> Option<DiagnosticSink> {
        self.0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(crate) fn set(&self, sink: Option<DiagnosticSink>) {
        *self
            .0
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = sink;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyFetchMode {
    Foreground,
    Refresh,
    Prefetch,
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyFetchOutcome {
    CacheHit,
    Rebuilt,
    Downloaded,
    PartialDownloaded,
    Failed,
    Stale,
    Skipped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyFetchStage {
    Plan,
    Connect,
    Fetch,
    Render,
    Store,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum E2eeDiagnosticBackend {
    Webdav,
    S3,
    GithubGist,
    Gitee,
    Gitea,
    Gitlab,
    Cnb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum E2eeSyncOperation {
    TestConnection,
    SetupOrUnlock,
    ManualSync,
    ScheduledSync,
    Probe,
    RestoreFromRemote,
    ChangePassphrase,
    ResetPassphrase,
    ClearRemoteSecrets,
    BackupImport,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticBackend {
    Imap,
    Exchange,
    Pop3,
    Graph,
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

/// Which of an account's IMAP connections was signing in. Each opens its own,
/// so one can be refused while the others keep working.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImapLoginChannel {
    /// The regular round that reads folders and headers.
    Sync,
    /// Older history, read after a round.
    Backfill,
    /// The connection that waits for the server to announce new mail.
    Push,
    Body,
    Preview,
    WriteBack,
    SentCopy,
    /// Reading a verification code for a notification.
    VerificationCode,
}

/// How far an IMAP sign-in got before it failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImapLoginStage {
    /// Preparing the credential, which for OAuth may ask for a new token.
    Credential,
    /// Reaching the server, including the proxy and TLS.
    Connect,
    /// Waiting for the server's first line.
    Greeting,
    Login,
    /// The questions asked right after the login was accepted.
    Capabilities,
}

/// Why an IMAP sign-in failed: a fixed reason, never the server's own text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImapLoginReason {
    Network,
    Proxy,
    Tls,
    Certificate,
    Timeout,
    /// The connection was made, then closed or reset before the sign-in ended.
    Disconnected,
    /// The server sent something the client could not use.
    UnusableReply,
    Unsupported,
    ProviderPolicy,
    // Response codes of a refused login (RFC 3501, RFC 5530).
    AuthenticationFailed,
    AuthorizationFailed,
    Expired,
    PrivacyRequired,
    NoPermission,
    ContactAdmin,
    Alert,
    Unavailable,
    ServerBug,
    InUse,
    Limit,
    OverQuota,
    /// Wording that says too many connections are open, with or without a code.
    ConnectionLimit,
    /// A response code outside this list.
    OtherCode,
    /// No listed code, but wording servers are known to use for throttling.
    BusyWording,
    /// Refused without a response code or known wording.
    NoCode,
    /// Refused with `BAD` and nothing more specific.
    BadCommand,
    /// Turned away with `BYE` instead of a greeting.
    Goodbye,
    // The OAuth token could not be prepared.
    SignInRequired,
    TokenRateLimited,
    TokenServerUnavailable,
    TokenInvalidResponse,
    TokenOther,
}

/// How well server push currently covers an account's inbox. Without it new
/// mail waits for the next regular round.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PushState {
    Starting,
    Live,
    Reconnecting,
    Unsupported,
    Disabled,
}

/// What became of a new-mail notice the core asked the host to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NewMailNoticeOutcome {
    /// Handed to the system, which may still hide it (Focus, permissions).
    Submitted,
    /// The system did not take it.
    Refused,
    /// Notifications are off.
    Off,
    AccountMuted,
    /// Every sender is muted or outside the chosen notification scope.
    Filtered,
    /// The main window was in front.
    WindowInFront,
    /// The account was removed, or its settings became unreadable, meanwhile.
    Outdated,
}

/// The IMAP command of a deletion write-back that failed, as the client built
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImapDeletionCommand {
    Select,
    UidMove,
    UidCopy,
    /// `UID STORE +FLAGS.SILENT (\Deleted)`.
    UidStore,
    UidExpunge,
}

/// Why deletions were given back without asking the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImapDeletionGiveBack {
    /// The server lacks what the deletion needs: `UIDPLUS`, or for Trash
    /// either `MOVE` or `UIDPLUS`.
    Unsupported,
    /// The folder's UIDVALIDITY changed since the deletion was scheduled.
    UidValidityChanged,
    /// An earlier copy into Trash went out without an answer and is not sent
    /// again.
    CopyUnconfirmed,
}

/// How far the main window's page got. A page that never reaches `Finished`
/// never rendered; one that never reaches [`DiagnosticEvent::UiBoot`] did not
/// run the interface at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowLoadStage {
    Started,
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowReleaseStage {
    Hidden,
    Confirmed,
    DestroyQueued,
    Destroyed,
    Cancelled,
    DestroyFailed,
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

/// Stage of an OAuth sign-in or reauthorization flow where a failure occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuthDiagnosticStage {
    Begin,
    Finish,
    InitialMailboxProof,
    ConfirmMailbox,
    Create,
    ReauthorizeBegin,
    ReauthorizeFinish,
    TokenVerify,
    TokenCreate,
    TokenReauthorize,
}

/// Stage of creating a draft or opening a composer window where a failure occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposeDiagnosticStage {
    CreateDraft,
    CreateDraftFrom,
    OpenWindow,
}

/// User-initiated remote folder management operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderOperation {
    Create,
    Rename,
    Delete,
    Empty,
}

/// Fixed stage identifier where local storage/core startup failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupFailureStage {
    CheckLayout,
    CreateDir,
    LockProfile,
    OpenDatabase,
    ConfigureDatabase,
    SchemaMigrations,
    OpenBlobStore,
    MigrateOutboxSnapshots,
    BackfillOutboxFields,
    RecoverInflightBodies,
    RecoverBlobs,
    EnsureSearchIndex,
    EnsureCategoryBackfill,
    ReconcileSentCopies,
    RecoverAccountJournals,
    EnsurePop3Containers,
    OpenSettings,
    OpenReadPool,
    OpenImageCache,
    LoadAccounts,
}

/// Redacted classification of a lower-level SQLite or filesystem failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageDiagnosticCause {
    SqliteCorrupt,
    SqliteBusy,
    SqliteIo,
    SqliteFull,
    SqliteConstraint,
    SqliteOther,
    IoNotFound,
    IoPermissionDenied,
    IoAlreadyExists,
    IoStorageFull,
    IoLockContended,
    IoOther,
    IncompatibleLayout,
    SecretStore,
    Other,
}

impl StorageDiagnosticCause {
    /// Classifies a `rusqlite::Error` into a fixed cause tag plus optional numeric
    /// SQLite extended error code, without leaking SQL text or filesystem paths.
    pub fn from_rusqlite(error: &rusqlite::Error) -> (Self, Option<i32>) {
        let extended = error.sqlite_error().map(|e| e.extended_code);
        let cause = match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase) => {
                Self::SqliteCorrupt
            }
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
                Self::SqliteBusy
            }
            Some(
                rusqlite::ErrorCode::SystemIoFailure
                | rusqlite::ErrorCode::CannotOpen
                | rusqlite::ErrorCode::ReadOnly,
            ) => Self::SqliteIo,
            Some(rusqlite::ErrorCode::DiskFull) => Self::SqliteFull,
            Some(rusqlite::ErrorCode::ConstraintViolation) => Self::SqliteConstraint,
            _ => Self::SqliteOther,
        };
        (cause, extended)
    }

    /// Classifies an `std::io::Error` into a fixed cause tag without leaking paths.
    pub fn from_io(error: &std::io::Error) -> Self {
        use std::io::ErrorKind;
        match error.kind() {
            ErrorKind::NotFound => Self::IoNotFound,
            ErrorKind::PermissionDenied => Self::IoPermissionDenied,
            ErrorKind::AlreadyExists => Self::IoAlreadyExists,
            ErrorKind::StorageFull => Self::IoStorageFull,
            _ => Self::IoOther,
        }
    }

    /// Classifies a higher-level `AppError` when the raw lower-level error is unavailable.
    pub fn from_app_error(error: &crate::AppError) -> Self {
        match error.code {
            crate::ErrorCode::StorageCorrupt => Self::SqliteCorrupt,
            crate::ErrorCode::StorageIncompatible => Self::IncompatibleLayout,
            crate::ErrorCode::AlreadyOpen => Self::IoLockContended,
            crate::ErrorCode::SecretStoreLocked
            | crate::ErrorCode::SecretStoreUnavailable
            | crate::ErrorCode::SecretMissing => Self::SecretStore,
            _ => Self::Other,
        }
    }
}

/// Repair strategy that succeeded during database self-heal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseRepairMode {
    Reindex,
    CleanRebuild,
}

/// Terminal outcome of a user-initiated database repair attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseRepairOutcome {
    Repaired,
    AlreadyHealthy,
    Unrecoverable,
    Busy,
    InsufficientSpace,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum DiagnosticEvent {
    Startup,
    StartupReady,
    StartupFailure {
        code: crate::ErrorCode,
    },
    /// Informational companion to [`DiagnosticEvent::StartupFailure`] naming the
    /// exact startup step and redacted SQLite/IO cause without leaking paths or SQL.
    StartupStageFailure {
        stage: StartupFailureStage,
        code: crate::ErrorCode,
        #[serde(skip_serializing_if = "Option::is_none")]
        cause: Option<StorageDiagnosticCause>,
        #[serde(skip_serializing_if = "Option::is_none")]
        sqlite_extended_code: Option<i32>,
    },
    /// Pending schema migrations began upgrading an existing user database
    /// (`from_version > 0`). Emitted before opening the migration transaction
    /// so an interrupted or slow upgrade still leaves its version range in the log.
    MigrationStarted {
        from_version: u32,
        to_version: u32,
    },
    /// Pending schema migrations committed cleanly on an existing database.
    MigrationFinished {
        from_version: u32,
        to_version: u32,
        elapsed_ms: u64,
    },
    /// A schema migration step failed and rolled back the pending upgrade batch
    /// (including fresh database initialization when `from_version == 0`).
    /// `failed_version` names the step whose execution failed, or `to_version`
    /// if committing the batch failed.
    MigrationFailed {
        from_version: u32,
        to_version: u32,
        failed_version: u32,
        elapsed_ms: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        cause: Option<StorageDiagnosticCause>,
        #[serde(skip_serializing_if = "Option::is_none")]
        sqlite_extended_code: Option<i32>,
    },
    /// The deferred organization or category pass retained its last committed cursor.
    CategoryBackfillFailure {
        code: crate::ErrorCode,
        retrying: bool,
    },
    /// User-initiated database self-heal began.
    DatabaseRepairStarted,
    /// User-initiated database self-heal finished.
    DatabaseRepairFinished {
        outcome: DatabaseRepairOutcome,
        #[serde(skip_serializing_if = "Option::is_none")]
        mode: Option<DatabaseRepairMode>,
        elapsed_ms: u64,
        skipped_corrupt_tables: u32,
    },
    /// The main window's WebView was created. `elapsed_ms` counts from the
    /// moment the host asked for the window, so a large value means WebView2
    /// itself was slow rather than the page.
    WindowBuild {
        elapsed_ms: u64,
    },
    /// The main window's document began or finished loading. Missing events
    /// tell a blank window apart from a broken page. `elapsed_ms` counts from
    /// the same moment as [`DiagnosticEvent::WindowBuild`].
    WindowLoad {
        stage: WindowLoadStage,
        elapsed_ms: u64,
    },
    /// 后台释放的本次编号仅在当前进程内有效。
    WindowRelease {
        generation: u64,
        stage: WindowReleaseStage,
    },
    /// The main window's WebView could not be built at all.
    WindowBuildFailed {
        code: crate::ErrorCode,
    },
    /// An E2EE sync or encrypted backup operation failed. Contains only fixed
    /// enum tags and elapsed duration — never URLs, buckets, paths, emails,
    /// certificates, or ETags.
    E2eeSyncFailure {
        #[serde(skip_serializing_if = "Option::is_none")]
        backend: Option<E2eeDiagnosticBackend>,
        operation: E2eeSyncOperation,
        code: crate::ErrorCode,
        elapsed_ms: u64,
    },
    /// E2EE sync succeeded after a previously recorded failure.
    E2eeSyncRecovery {
        backend: E2eeDiagnosticBackend,
        operation: E2eeSyncOperation,
        applied_records: u32,
        elapsed_ms: u64,
    },
    /// The document never began loading within the grace period, so the window
    /// is rebuilt from scratch; `attempt` counts rebuilds already made.
    WindowLoadStalled {
        attempt: u32,
    },
    /// Rebuilding a stalled window did not help and no further attempt is made.
    WindowLoadFailed {
        attempt: u32,
    },
    /// The main thread ran a task queued when the window was created. A large
    /// `elapsed_ms` means the host thread was blocked, not WebView2.
    UiThreadReady {
        elapsed_ms: u64,
    },
    /// The interface made its first call into the host, so its document was
    /// running. A blank window has no such event.
    UiBoot,
    /// A close arrived while the interface had never reported itself ready, so
    /// the window was closed without asking it. Only a blank window does this.
    CloseWithoutUi,
    SyncFailure {
        context: DiagnosticContext,
        code: SyncFailureCode,
        will_retry: bool,
    },
    /// One folder's command failed. `folder` is an opaque, process-local alias
    /// and `command` is the IMAP verb built by the client, never a folder name
    /// or any server text.
    SyncFolderFailure {
        context: DiagnosticContext,
        folder: u64,
        code: SyncFailureCode,
        command: Option<String>,
    },
    SyncRetry {
        context: DiagnosticContext,
        delay_ms: u64,
    },
    SyncRecovery {
        context: DiagnosticContext,
    },
    /// One of an account's IMAP connections could not sign in.
    ImapLoginFailure {
        account: u64,
        channel: ImapLoginChannel,
        stage: ImapLoginStage,
        reason: ImapLoginReason,
    },
    PushState {
        account: u64,
        backend: DiagnosticBackend,
        state: PushState,
    },
    /// One pass over a folder stored mail it did not have. The counts say how
    /// much of it was announced and what kept the rest quiet; every stored
    /// message is in exactly one of the counts after `stored`, or in none of
    /// them when `baseline` is set.
    NewMail {
        account: u64,
        backend: DiagnosticBackend,
        folder: u64,
        /// Mail anywhere but the inbox is never announced.
        inbox: bool,
        /// A first sync or a rebuilt folder: there is nothing to compare with,
        /// so all of its mail counts as already there.
        baseline: bool,
        stored: usize,
        /// Not above the newest message known before, so taken for older mail.
        not_newer: usize,
        already_read: usize,
        /// Received too long ago to be news.
        too_old: usize,
        /// Outside the inbox, or moved or marked by a rule or by the user.
        other: usize,
        /// From a blocked sender, or read before it could be announced.
        withheld: usize,
        /// Muted by a rule or by its category.
        muted: usize,
        /// Handed to the host, which applies the notification settings.
        announced: usize,
    },
    NewMailNotice {
        account: u64,
        messages: u32,
        outcome: NewMailNoticeOutcome,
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
    /// A command of a deletion write-back failed. `messages` is how many the
    /// command carried and `attempt` the try number of the most-tried among
    /// them. No folder names, UIDs or server text.
    ImapDeletionFailure {
        context: DiagnosticContext,
        command: ImapDeletionCommand,
        outcome: ImapDiagnosticOutcome,
        messages: usize,
        attempt: u32,
        move_advertised: bool,
        uidplus_advertised: bool,
    },
    /// Deletions shown again without the server being asked to carry them out.
    ImapDeletionGivenBack {
        context: DiagnosticContext,
        reason: ImapDeletionGiveBack,
        messages: usize,
        move_advertised: bool,
        uidplus_advertised: bool,
    },
    /// A user-initiated remote folder operation failed. Records only the fixed
    /// backend, operation, error code, and optional client-built IMAP command
    /// verb — never folder names, UIDs, or server text.
    FolderOperationFailure {
        backend: DiagnosticBackend,
        operation: FolderOperation,
        code: crate::ErrorCode,
        #[serde(skip_serializing_if = "Option::is_none")]
        command: Option<String>,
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
    /// Automatic incoming mail rule evaluation failed and was skipped so sync
    /// and basic reading continue unaffected. No rule names, senders or subjects.
    MailRuleExecutionFailure {
        code: crate::ErrorCode,
    },
    /// A remote image in the reader could not be loaded. Only the fixed reason
    /// code, presentation role and allowlisted response media type — never a
    /// URL, raw response header, sender or mail text.
    RemoteImageFailure {
        code: crate::net::images::ImageFetchError,
        role: crate::mail::render::RemoteImageRole,
        #[serde(skip_serializing_if = "Option::is_none")]
        content_type: Option<crate::net::images::RemoteImageContentType>,
    },
    /// The reader could not check a message for embedded images that are too
    /// large to show, so it leaves their places as they are.
    OversizedImageFailure {
        code: crate::ErrorCode,
    },
    /// An optional inbox download failed; records only the fixed reason code.
    InboxPrefetchFailure {
        code: crate::mail::BodyFailureCode,
    },
    ReceivedAsFailure {
        code: crate::ErrorCode,
    },
    /// An optional post-send contact auto-save failed; never blocks delivery.
    AutoSaveContactsFailure {
        code: crate::ErrorCode,
    },
    /// Unretired orphan blobs found at startup and moved into `blobs/orphans/<YYYYMMDD>/`.
    OrphanBlobsQuarantined {
        count: usize,
    },
    /// A `local_only` message row was observed without a `ready` body.
    LocalBodyUnavailable,
    /// An `authoritative` message's raw MIME blob was missing or failed SHA-256 verification.
    AuthoritativeBodyCorrupt,
    /// On-demand or background message body fetch / rebuild metrics. No message text or ids.
    BodyFetch {
        account: u64,
        message: u64,
        backend: DiagnosticBackend,
        mode: BodyFetchMode,
        outcome: BodyFetchOutcome,
        #[serde(skip_serializing_if = "Option::is_none")]
        stage: Option<BodyFetchStage>,
        elapsed_ms: u64,
        queue_wait_ms: u64,
        connect_ms: u64,
        transfer_ms: u64,
        process_ms: u64,
        bytes_received: u64,
        session_reused: bool,
        attempts: u32,
        failure: Option<crate::mail::BodyFailureCode>,
    },
    /// A Windows unread indicator could not be painted after having been
    /// painted once, so the number the interface shows and the one on the icon
    /// may disagree. Only the surface name: the count stays out of the log.
    UnreadIndicatorFailed {
        surface: UnreadSurface,
    },
    /// An OAuth sign-in or reauthorization step failed, or the mail server
    /// refused the initial mailbox hint from `id_token`. Fixed stage and code
    /// only — never URLs, addresses, account IDs, tokens or server text.
    #[serde(rename = "oauth_sign_in_failure")]
    OAuthSignInFailure {
        stage: OAuthDiagnosticStage,
        code: crate::ErrorCode,
    },
    /// Windows WebView2 runtime lacks `ICoreWebView2_22` (subframe custom
    /// protocol subresource filtering); only the numeric major version is logged.
    LegacyWebViewRuntime {
        #[serde(skip_serializing_if = "Option::is_none")]
        major_version: Option<u32>,
    },
    /// Creating a draft or opening a composer window failed. Fixed stage and
    /// error code only — never addresses, subjects, draft IDs or mail text.
    ComposeOpenFailure {
        stage: ComposeDiagnosticStage,
        code: crate::ErrorCode,
    },
    /// User-triggered RFC 8058 One-Click unsubscribe outcome. Fixed enum and
    /// optional HTTP status code only — never URLs, tokens, domains, senders or
    /// remote response text.
    UnsubscribeOneClick {
        outcome: UnsubscribeDiagnosticOutcome,
        #[serde(skip_serializing_if = "Option::is_none")]
        http_status: Option<u16>,
    },
}

/// Sanitized outcome recorded when the user triggers RFC 8058 One-Click unsubscribe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnsubscribeDiagnosticOutcome {
    Completed,
    RequiresBrowserFallback,
    NotSupported,
    TargetBlocked,
    Dns,
    Connect,
    Proxy,
    Tls,
    HttpStatus,
    TooManyRedirects,
    Timeout,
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
    ContactCard,
    /// The email context & participants side inspector in the reader.
    ContextInspector,
    E2eeSync,
    /// The OpenPGP decryption panel in the reader.
    OpenPgp,
}

/// The Windows surfaces that carry the unread number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnreadSurface {
    /// The dot and tooltip on the notification-area icon.
    Tray,
    /// The number drawn over the main window's taskbar button.
    TaskbarOverlay,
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
    fn window_events_stay_typed_and_named() {
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::WindowRelease {
                generation: 7,
                stage: WindowReleaseStage::DestroyQueued,
            })
            .unwrap(),
            serde_json::json!({"event": "window_release", "stage": "destroy_queued", "generation": 7})
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::WindowBuild { elapsed_ms: 12 }).unwrap(),
            serde_json::json!({"event": "window_build", "elapsed_ms": 12})
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::WindowLoad {
                stage: WindowLoadStage::Started,
                elapsed_ms: 3,
            })
            .unwrap(),
            serde_json::json!({"event": "window_load", "stage": "started", "elapsed_ms": 3})
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::WindowLoad {
                stage: WindowLoadStage::Finished,
                elapsed_ms: 4,
            })
            .unwrap(),
            serde_json::json!({"event": "window_load", "stage": "finished", "elapsed_ms": 4})
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::WindowLoadStalled { attempt: 1 }).unwrap(),
            serde_json::json!({"event": "window_load_stalled", "attempt": 1})
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::WindowLoadFailed { attempt: 2 }).unwrap(),
            serde_json::json!({"event": "window_load_failed", "attempt": 2})
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::UiThreadReady { elapsed_ms: 900 }).unwrap(),
            serde_json::json!({"event": "ui_thread_ready", "elapsed_ms": 900})
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::UiBoot).unwrap(),
            serde_json::json!({"event": "ui_boot"})
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::WindowBuildFailed {
                code: crate::ErrorCode::Internal
            })
            .unwrap(),
            serde_json::json!({"event": "window_build_failed", "code": "internal"})
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::MigrationStarted {
                from_version: 74,
                to_version: 77,
            })
            .unwrap(),
            serde_json::json!({
                "event": "migration_started",
                "from_version": 74,
                "to_version": 77,
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::MigrationFinished {
                from_version: 74,
                to_version: 77,
                elapsed_ms: 42,
            })
            .unwrap(),
            serde_json::json!({
                "event": "migration_finished",
                "from_version": 74,
                "to_version": 77,
                "elapsed_ms": 42,
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::MigrationFailed {
                from_version: 74,
                to_version: 77,
                failed_version: 76,
                elapsed_ms: 15,
                cause: Some(StorageDiagnosticCause::SqliteCorrupt),
                sqlite_extended_code: Some(11),
            })
            .unwrap(),
            serde_json::json!({
                "event": "migration_failed",
                "from_version": 74,
                "to_version": 77,
                "failed_version": 76,
                "elapsed_ms": 15,
                "cause": "sqlite_corrupt",
                "sqlite_extended_code": 11,
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::StartupStageFailure {
                stage: StartupFailureStage::RecoverBlobs,
                code: crate::ErrorCode::StorageCorrupt,
                cause: Some(StorageDiagnosticCause::SqliteCorrupt),
                sqlite_extended_code: Some(11),
            })
            .unwrap(),
            serde_json::json!({
                "event": "startup_stage_failure",
                "stage": "recover_blobs",
                "code": "storageCorrupt",
                "cause": "sqlite_corrupt",
                "sqlite_extended_code": 11,
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::DatabaseRepairFinished {
                outcome: DatabaseRepairOutcome::Repaired,
                mode: Some(DatabaseRepairMode::CleanRebuild),
                elapsed_ms: 420,
                skipped_corrupt_tables: 0,
            })
            .unwrap(),
            serde_json::json!({
                "event": "database_repair_finished",
                "outcome": "repaired",
                "mode": "clean_rebuild",
                "elapsed_ms": 420,
                "skipped_corrupt_tables": 0,
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::BodyFetch {
                account: 42,
                message: 99,
                backend: DiagnosticBackend::Imap,
                mode: BodyFetchMode::Foreground,
                outcome: BodyFetchOutcome::Downloaded,
                stage: None,
                elapsed_ms: 100,
                queue_wait_ms: 10,
                connect_ms: 30,
                transfer_ms: 40,
                process_ms: 20,
                bytes_received: 2048,
                session_reused: false,
                attempts: 1,
                failure: None,
            })
            .unwrap(),
            serde_json::json!({
                "event": "body_fetch",
                "account": 42,
                "message": 99,
                "backend": "imap",
                "mode": "foreground",
                "outcome": "downloaded",
                "elapsed_ms": 100,
                "queue_wait_ms": 10,
                "connect_ms": 30,
                "transfer_ms": 40,
                "process_ms": 20,
                "bytes_received": 2048,
                "session_reused": false,
                "attempts": 1,
                "failure": null,
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::BodyFetch {
                account: 42,
                message: 99,
                backend: DiagnosticBackend::Imap,
                mode: BodyFetchMode::Offline,
                outcome: BodyFetchOutcome::Failed,
                stage: Some(BodyFetchStage::Render),
                elapsed_ms: 50,
                queue_wait_ms: 0,
                connect_ms: 10,
                transfer_ms: 30,
                process_ms: 10,
                bytes_received: 4134,
                session_reused: true,
                attempts: 1,
                failure: Some(crate::mail::BodyFailureCode::Parse),
            })
            .unwrap(),
            serde_json::json!({
                "event": "body_fetch",
                "account": 42,
                "message": 99,
                "backend": "imap",
                "mode": "offline",
                "outcome": "failed",
                "stage": "render",
                "elapsed_ms": 50,
                "queue_wait_ms": 0,
                "connect_ms": 10,
                "transfer_ms": 30,
                "process_ms": 10,
                "bytes_received": 4134,
                "session_reused": true,
                "attempts": 1,
                "failure": "parse",
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::OAuthSignInFailure {
                stage: OAuthDiagnosticStage::InitialMailboxProof,
                code: crate::ErrorCode::OAuthMailboxRefused,
            })
            .unwrap(),
            serde_json::json!({
                "event": "oauth_sign_in_failure",
                "stage": "initial_mailbox_proof",
                "code": "oauthMailboxRefused",
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::LegacyWebViewRuntime {
                major_version: Some(120),
            })
            .unwrap(),
            serde_json::json!({
                "event": "legacy_web_view_runtime",
                "major_version": 120,
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::MailRuleExecutionFailure {
                code: crate::ErrorCode::StorageIncompatible,
            })
            .unwrap(),
            serde_json::json!({
                "event": "mail_rule_execution_failure",
                "code": "storageIncompatible",
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::FolderOperationFailure {
                backend: DiagnosticBackend::Imap,
                operation: FolderOperation::Empty,
                code: crate::ErrorCode::Protocol,
                command: Some("UID EXPUNGE".into()),
            })
            .unwrap(),
            serde_json::json!({
                "event": "folder_operation_failure",
                "backend": "imap",
                "operation": "empty",
                "code": "protocol",
                "command": "UID EXPUNGE",
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::E2eeSyncFailure {
                backend: Some(E2eeDiagnosticBackend::Webdav),
                operation: E2eeSyncOperation::ChangePassphrase,
                code: crate::ErrorCode::SyncRateLimited,
                elapsed_ms: 142,
            })
            .unwrap(),
            serde_json::json!({
                "event": "e2ee_sync_failure",
                "backend": "webdav",
                "operation": "change_passphrase",
                "code": "syncRateLimited",
                "elapsed_ms": 142,
            })
        );
        assert_eq!(
            serde_json::to_value(DiagnosticEvent::E2eeSyncRecovery {
                backend: E2eeDiagnosticBackend::Cnb,
                operation: E2eeSyncOperation::ManualSync,
                applied_records: 3,
                elapsed_ms: 88,
            })
            .unwrap(),
            serde_json::json!({
                "event": "e2ee_sync_recovery",
                "backend": "cnb",
                "operation": "manual_sync",
                "applied_records": 3,
                "elapsed_ms": 88,
            })
        );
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
