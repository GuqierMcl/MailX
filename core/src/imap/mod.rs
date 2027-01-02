//! IMAP sessions for synchronization, message reads and mailbox writes.

mod append;
mod esearch;
pub(crate) use append::SentCopySearch;
mod body;
pub(crate) use body::{
    BodyProgress, BodyProgressSink, ContentFetchError, FetchedBody, SectionStreamError,
    prefer_partial,
};
mod identity;
mod idle;
mod login;
pub(crate) mod moves;
#[cfg(test)]
mod peer;
mod policy;
mod preview;
pub(crate) mod utf7;
#[cfg(test)]
pub(crate) use body::test_body_session;
pub(crate) use body::{open_body_session, open_body_session_traced};
pub(crate) use idle::{IdleSession, IdleWake};
pub(crate) use login::LoginTrace;
#[cfg(test)]
pub(crate) use peer::{TestPeer, scripted_session};
#[cfg(test)]
pub(crate) use preview::PREVIEW_BYTES;
pub(crate) use preview::{
    PREVIEW_BATCH, PREVIEW_BATCH_BYTES, PREVIEW_FALLBACK_BYTES, PartialFetch,
};

use std::collections::HashSet;
use std::fmt;
use std::future::Future;
use std::time::Duration;

use async_imap::Client;
use async_imap::error::Error as ImapProtocolError;
use async_imap::imap_proto::{
    AttributeValue, Capability, MailboxDatum, MessageSection, Response, ResponseCode, SectionPath,
    Status, StatusAttribute,
};
use async_imap::types::{Flag, NameAttribute};
use chrono::{DateTime, FixedOffset, NaiveDate};
use tokio::time::timeout;

use crate::accounts::types::TlsMode;
use crate::diagnostics::{
    DiagnosticContext, DiagnosticEvent, DiagnosticSink, ImapDiagnosticOutcome, ImapFlagsPhase,
    ImapLoginReason, ImapLoginStage, ImapSearchKind,
};
use crate::mail::compatibility::ProviderCompatibility;
use crate::net::{self, BoxedStream, NetError, NetRoute};
#[cfg(test)]
use crate::secrets::SecretValue;

/// Upper bound for one command round trip (docs/architecture/mail-sync.md §2);
/// a server that stalls longer is treated as gone.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) use crate::auth::credential::ProtocolCredential;

/// Server and credentials for one IMAP login.
#[derive(Clone, Debug)]
pub(crate) struct ImapLogin {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    pub username: String,
    pub credential: ProtocolCredential,
    /// The one certificate the user trusted for this endpoint, if any.
    pub trusted_certificate: Option<crate::net::CertificatePin>,
}

/// A folder as the server lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteFolder {
    /// Name exactly as sent by the server (modified UTF-7); used to address it.
    pub name: String,
    pub delimiter: Option<String>,
    /// LIST attributes such as `\Noselect` or `\Sent`, as the server wrote them.
    pub attributes: Vec<String>,
    /// LIST discovery does not fetch counts; STATUS is queried per folder.
    pub status: Option<FolderStatus>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FolderStatus {
    pub messages: u32,
    pub unseen: u32,
    pub uid_next: Option<u32>,
    pub uid_validity: Option<u32>,
    /// RFC 7162 `HIGHESTMODSEQ` when the server supports `CONDSTORE`.
    /// Any remote flag change (`\Seen`, `\Flagged`, etc.) advances this value
    /// even when `MESSAGES` and `UNSEEN` stay unchanged.
    pub highest_modseq: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ImapError {
    Net(NetError),
    /// The server rejected the username or password.
    Authentication(String),
    /// An OAuth mailbox grant can no longer be refreshed silently and needs
    /// the user to sign in again.
    SignInRequired,
    /// The mail server refused an OAuth login (`NO` / `BAD`) while the grant
    /// itself has not reported reauthorization required (can happen transiently
    /// on backend routing glitches).
    OAuthRejected,
    /// The server turned the login away for now: it throttles sign-ins, has too
    /// many connections open or is briefly unavailable. The credentials are not
    /// in question and a later attempt can succeed. Never contains server text.
    ServerBusy,
    /// A recognized provider security policy rejected access. Never contains server text.
    ProviderPolicy,
    /// The server does not support a required step, such as STARTTLS.
    Unsupported(String),
    /// The server answered with something the client could not use.
    Protocol(String),
    /// A completed tagged NO/BAD, with all response data consumed.
    Rejected,
    /// A completed tagged NO `[ALREADYEXISTS]` on folder creation or rename.
    AlreadyExists,
    /// A completed command whose mailbox data is unusable; connection is healthy.
    Mailbox(String),
    /// A reconciliation round still lacks flags for some requested messages.
    /// A declared or received body exceeds the bounded message budget.
    TooLarge,
    Timeout,
}

impl fmt::Display for ImapError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Net(error) => error.fmt(formatter),
            Self::Authentication(reason) => write!(formatter, "login rejected: {reason}"),
            Self::SignInRequired => formatter.write_str("mailbox sign-in needs to be renewed"),
            Self::OAuthRejected => formatter.write_str("mailbox server rejected OAuth login"),
            Self::ServerBusy => formatter.write_str("mail server is limiting sign-ins for now"),
            Self::ProviderPolicy => formatter.write_str("provider security policy rejected access"),
            Self::Unsupported(reason) => write!(formatter, "unsupported by server: {reason}"),
            Self::Protocol(reason) => write!(formatter, "protocol error: {reason}"),
            Self::Rejected => formatter.write_str("protocol error: IMAP command failed"),
            Self::AlreadyExists => formatter.write_str("mailbox already exists"),
            Self::Mailbox(reason) => write!(formatter, "mailbox response error: {reason}"),
            Self::TooLarge => formatter.write_str("message exceeds size limit"),
            Self::Timeout => formatter.write_str("server stopped responding"),
        }
    }
}

impl ImapError {
    pub(crate) fn session_usable(&self) -> bool {
        matches!(
            self,
            Self::Rejected | Self::AlreadyExists | Self::Mailbox(_)
        )
    }

    pub(crate) fn diagnostic_outcome(&self) -> ImapDiagnosticOutcome {
        match self {
            Self::Net(NetError::Timeout) | Self::Timeout => ImapDiagnosticOutcome::Timeout,
            Self::Net(_) => ImapDiagnosticOutcome::Transport,
            Self::Authentication(_) | Self::SignInRequired | Self::OAuthRejected => {
                ImapDiagnosticOutcome::Authentication
            }
            Self::ProviderPolicy => ImapDiagnosticOutcome::Policy,
            Self::Unsupported(_) => ImapDiagnosticOutcome::Unsupported,
            Self::Protocol(_) => ImapDiagnosticOutcome::Protocol,
            Self::Rejected | Self::AlreadyExists | Self::ServerBusy => {
                ImapDiagnosticOutcome::Rejected
            }
            Self::Mailbox(_) => ImapDiagnosticOutcome::Mailbox,
            Self::TooLarge => ImapDiagnosticOutcome::TooLarge,
        }
    }
}

impl From<NetError> for ImapError {
    fn from(error: NetError) -> Self {
        Self::Net(error)
    }
}

impl From<ImapProtocolError> for ImapError {
    fn from(error: ImapProtocolError) -> Self {
        if policy::library_rejection(&error) {
            return Self::ProviderPolicy;
        }
        // NO/BAD, parser errors and I/O wrappers may contain server-controlled
        // header or credential data. Never forward their Display/Debug output.
        match error {
            ImapProtocolError::ConnectionLost => Self::Net(NetError::Connect(
                CONNECTION_CLOSED_BEFORE_COMPLETION.into(),
            )),
            ImapProtocolError::Io(io_err) => match io_err.kind() {
                std::io::ErrorKind::TimedOut => Self::Timeout,
                std::io::ErrorKind::Other
                | std::io::ErrorKind::InvalidData
                | std::io::ErrorKind::OutOfMemory => Self::Protocol("IMAP command failed".into()),
                _ => Self::Net(NetError::Connect("IMAP connection reset or closed".into())),
            },
            _ => Self::Protocol("IMAP command failed".into()),
        }
    }
}

/// The reason of a connection closed mid-command (EOF or untagged `BYE`).
pub(in crate::imap) const CONNECTION_CLOSED_BEFORE_COMPLETION: &str =
    "IMAP connection closed before completion";

/// The reason of a connection that ended before the sign-in finished. The
/// server was reached, so it differs from one that could not be opened.
const LOGIN_DISCONNECTED: &str = "connection closed before sign-in finished";

fn login_disconnected() -> ImapError {
    ImapError::Net(NetError::Connect(LOGIN_DISCONNECTED.into()))
}

/// Names the failing command and a coarse cause without forwarding any
/// server-controlled text: the library's parse errors embed the raw response.
fn read_failure(command: &str, error: &std::io::Error) -> ImapError {
    use std::io::ErrorKind;
    let format_cause = |cause: &str| match command_verb(command) {
        Some(verb) => format!("{verb}: {cause}"),
        None => cause.into(),
    };
    match error.kind() {
        // The library reports undecodable responses as `io::ErrorKind::Other`.
        ErrorKind::Other => {
            ImapError::Protocol(format_cause("server response could not be parsed"))
        }
        ErrorKind::InvalidData => {
            ImapError::Protocol(format_cause("invalid data in the connection stream"))
        }
        ErrorKind::OutOfMemory => {
            ImapError::Protocol(format_cause("response exceeded the buffer limit"))
        }
        ErrorKind::TimedOut => ImapError::Timeout,
        ErrorKind::UnexpectedEof => ImapError::Net(NetError::Connect(format_cause(
            "connection ended in the middle of a response",
        ))),
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe => {
            ImapError::Net(NetError::Connect(format_cause(
                "connection was reset by the server or network",
            )))
        }
        _ => ImapError::Net(NetError::Connect(format_cause(
            "network error while reading response",
        ))),
    }
}

/// The leading upper-case verb(s) of a command, such as `STATUS` or
/// `UID SEARCH`. Command strings are built by this module, so the result names
/// the operation without quoting any server response.
fn command_verb(command: &str) -> Option<String> {
    let verb = command
        .split_whitespace()
        .take(2)
        .filter(|word| word.chars().all(|c| c.is_ascii_uppercase()))
        .collect::<Vec<_>>()
        .join(" ");
    (!verb.is_empty()).then_some(verb)
}

async fn step<T, E: Into<ImapError>>(
    future: impl Future<Output = Result<T, E>>,
) -> Result<T, ImapError> {
    timeout(COMMAND_TIMEOUT, future)
        .await
        .map_err(|_| ImapError::Timeout)?
        .map_err(Into::into)
}

/// An authenticated connection; every network operation has a bounded timeout.
pub(crate) struct Session {
    inner: async_imap::Session<BoxedStream>,
    body_guard: Option<body::ReceiveGuard>,
    body_tag: u32,
    body_poisoned: bool,
    /// The response code that ended the last checked command.
    completion: Option<ResponseCodeKind>,
    /// The `COPYUID` code of the last checked command, tagged or untagged.
    copy_uid: Option<CopyUid>,
    /// Capability atoms the server announced after login, upper-cased.
    capabilities: Vec<String>,
    compatibility: &'static dyn ProviderCompatibility,
    /// True when the endpoint declares `!supports_compound_uid_sets()` or has
    /// been observed to silently ignore comma-separated UID sets / emit invalid
    /// negative EXPUNGE sequence numbers.
    compound_uid_sets_broken: bool,
    /// True if a server that advertised `CONDSTORE` rejected `HIGHESTMODSEQ`
    /// in `STATUS`, so subsequent calls on this connection skip requesting it.
    condstore_status_unsupported: bool,
    pub(crate) identity_disabled: bool,
    /// Mailbox and `UIDVALIDITY` currently opened via `SELECT` in read-write
    /// mode, so recovery after an invalid `* -<n> EXPUNGE` can refresh server
    /// sequence state without crossing a mailbox generation boundary.
    selected_mailbox: Option<(String, u32)>,
    /// Whether a mailbox is open in either mode, as far as the server said.
    mailbox_open: bool,
    diagnostics: Option<(DiagnosticSink, DiagnosticContext)>,
    /// Verb of the last command the server completed with NO/BAD, so a failure
    /// can be attributed without forwarding any server text.
    last_rejected_command: Option<String>,
    /// Verb of the last command that failed for any other reason (an
    /// unreadable or unusable response). Recorded so a folder failure can name
    /// the operation instead of staying anonymous.
    last_failed_command: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResponseCodeKind {
    ReadOnly,
    ReadWrite,
    UidValidity(u32),
    Other,
}

/// Where a `UID COPY` or `UID MOVE` put each message (RFC 4315 `COPYUID`):
/// pairs of (source UID, destination UID) in the destination generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CopyUid {
    pub uid_validity: u32,
    pub pairs: Vec<(u32, u32)>,
}

/// UID sets in a `COPYUID` are expanded; a larger answer is ignored rather
/// than allocated.
const MAX_COPY_UIDS: usize = 10_000;

impl CopyUid {
    /// `None` when the two sets do not pair up one to one.
    pub(crate) fn parse(
        uid_validity: u32,
        source: &[async_imap::imap_proto::rfc4315::UidSetMember],
        destination: &[async_imap::imap_proto::rfc4315::UidSetMember],
    ) -> Option<Self> {
        let source = expand_uid_set(source)?;
        let destination = expand_uid_set(destination)?;
        (source.len() == destination.len()).then(|| Self {
            uid_validity,
            pairs: source.into_iter().zip(destination).collect(),
        })
    }

    #[cfg(test)]
    /// The destination UID of `source`, if the server reported one.
    pub(crate) fn destination(&self, source: u32) -> Option<u32> {
        self.pairs
            .iter()
            .find_map(|(from, to)| (*from == source).then_some(*to))
    }
}

/// Lists a UID set in order. RFC 4315 pairs the nth source UID with the nth
/// destination UID, and a range `a:b` covers the same UIDs whichever end is
/// written first, so ranges are walked upwards.
fn expand_uid_set(set: &[async_imap::imap_proto::rfc4315::UidSetMember]) -> Option<Vec<u32>> {
    let mut uids = Vec::new();
    for member in set {
        match member {
            async_imap::imap_proto::rfc4315::UidSetMember::Uid(uid) => uids.push(*uid),
            async_imap::imap_proto::rfc4315::UidSetMember::UidRange(range) => {
                let (low, high) = if range.start() <= range.end() {
                    (*range.start(), *range.end())
                } else {
                    (*range.end(), *range.start())
                };
                if (high - low) as usize >= MAX_COPY_UIDS {
                    return None;
                }
                uids.extend(low..=high);
            }
        }
        if uids.len() > MAX_COPY_UIDS {
            return None;
        }
    }
    (!uids.contains(&0)).then_some(uids)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MailboxInfo {
    pub uid_validity: u32,
    pub uid_next: Option<u32>,
    /// Missing EXISTS must not be mistaken for an empty mailbox.
    pub exists: Option<u32>,
    /// RFC 7162 `HIGHESTMODSEQ` reported on `EXAMINE`, if present.
    pub highest_modseq: Option<u64>,
}

/// Selection and `UID SEARCH UNSEEN` results already read when `STATUS` fell
/// back to `EXAMINE`, so folder sync can reuse both without repeating commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExaminedMailbox {
    pub mailbox: MailboxInfo,
    pub unseen_uids: Vec<u32>,
}

/// A folder opened for writing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WritableMailbox {
    pub uid_validity: u32,
    /// Flags the server will keep (`PERMANENTFLAGS`). `\\*` lets clients make up
    /// keywords but says nothing about `\\Flagged`, so it is kept as written.
    pub permanent_flags: Vec<String>,
    pub read_only: bool,
    /// Message count reported by `SELECT` (`EXISTS`), when present.
    pub exists: Option<u32>,
}

impl WritableMailbox {
    /// Whether `flag` (e.g. `\\Flagged`, `\\Answered`, or a custom keyword like
    /// `$Forwarded`) can be stored here. Per RFC 3501 section 7.1, `\\*` in
    /// `PERMANENTFLAGS` permits creating keywords (non-system flags not
    /// starting with `\\`), whereas system flags must appear explicitly.
    /// A server that sends no `PERMANENTFLAGS` at all makes no promise, which
    /// reads as "unknown" rather than "no".
    pub(crate) fn keeps(&self, flag: &str) -> Option<bool> {
        if self.permanent_flags.is_empty() {
            return None;
        }
        let is_keyword = !flag.starts_with('\\');
        Some(
            self.permanent_flags
                .iter()
                .any(|kept| kept.eq_ignore_ascii_case(flag) || (is_keyword && kept == "\\*")),
        )
    }
}

#[derive(Clone)]
pub(crate) struct RemoteHeader {
    pub provider_identity: Option<crate::mail::compatibility::ProviderIdentity>,
    pub uid: u32,
    pub flags: Vec<String>,
    pub internal_date: Option<DateTime<FixedOffset>>,
    pub size: Option<u32>,
    pub header: Vec<u8>,
}

/// Connects only along the account route. Credentials are sent after TLS.
pub(crate) async fn open_session(
    route: &NetRoute,
    login: &ImapLogin,
) -> Result<Session, ImapError> {
    open_session_traced(route, login, &LoginTrace::default()).await
}

/// [`open_session`], recording in `trace` how far the sign-in got.
pub(crate) async fn open_session_traced(
    route: &NetRoute,
    login: &ImapLogin,
    trace: &LoginTrace,
) -> Result<Session, ImapError> {
    with_resolved_login(route, login, trace, |login| async move {
        let guard = body::ReceiveGuard::default();
        let result = async {
            let (client, gate) = connect_client(route, &login, &guard, trace).await?;
            let result = authenticate(client, &login, trace).await;
            // Header synchronization has its own command collectors; keep the
            // stream in chunked, literal-aware normalize-only mode for the rest
            // of the session so `* -<n> EXPUNGE` is normalized continuously
            // without toggling a frame gate beneath async-imap's buffer.
            gate.normalize_only();
            result
        }
        .await;
        guard.check_login(result)
    })
    .await
}

/// Resolves the credential and runs one connection attempt. When the server
/// refuses an OAuth bearer that is still fresh locally, that bearer is dropped
/// from the token cache and the attempt is repeated once with a refreshed token.
pub(super) async fn with_resolved_login<T, F, Fut>(
    route: &NetRoute,
    login: &ImapLogin,
    trace: &LoginTrace,
    attempt: F,
) -> Result<T, ImapError>
where
    F: Fn(ImapLogin) -> Fut,
    Fut: std::future::Future<Output = Result<T, ImapError>>,
{
    let resolved = resolve_login(route, login, trace).await?;
    let credential = resolved.credential.clone();
    match attempt(resolved).await {
        Err(ImapError::OAuthRejected) if credential.reject() => {
            attempt(resolve_login(route, login, trace).await?).await
        }
        other => other,
    }
}

async fn resolve_login(
    route: &NetRoute,
    login: &ImapLogin,
    trace: &LoginTrace,
) -> Result<ImapLogin, ImapError> {
    trace.enter(ImapLoginStage::Credential);
    let mut resolved = login.clone();
    resolved.credential = login
        .credential
        .resolve(route)
        .await
        .map_err(|error| match error {
            crate::auth::OAuthError::ReauthenticationRequired
            | crate::auth::OAuthError::AuthorizationDenied => ImapError::SignInRequired,
            // Keep route failures distinct so sync reports the real cause,
            // matching the SMTP mapping. Messages never contain peer text.
            crate::auth::OAuthError::Timeout => ImapError::Timeout,
            crate::auth::OAuthError::Proxy => ImapError::Net(NetError::Proxy(
                "could not reach the email provider's sign-in service".into(),
            )),
            crate::auth::OAuthError::Tls => ImapError::Net(NetError::Tls(
                "could not open a secure connection to the email provider's sign-in service".into(),
            )),
            crate::auth::OAuthError::Network => ImapError::Net(NetError::Connect(
                "could not reach the email provider's sign-in service".into(),
            )),
            // The sign-in service answered but cannot issue a token right now.
            error @ (crate::auth::OAuthError::RateLimited
            | crate::auth::OAuthError::ServerUnavailable) => {
                trace.note(login::token_reason(error));
                ImapError::ServerBusy
            }
            error => {
                trace.note(login::token_reason(error));
                ImapError::Protocol("OAuth credential preparation failed".into())
            }
        })?;
    Ok(resolved)
}
/// Proves that `mailbox` can be opened with a freshly issued OAuth bearer:
/// connects along `route`, signs in with XOAUTH2 as `mailbox` and logs out.
/// The caller passes only a reviewed server; the bearer never leaves that
/// connection. A refused login is [`crate::auth::OAuthError::MailboxRefused`].
pub(crate) async fn prove_mailbox_access(
    route: &NetRoute,
    host: &str,
    port: u16,
    tls: TlsMode,
    mailbox: &str,
    bearer: &crate::secrets::SecretValue,
) -> Result<(), crate::auth::OAuthError> {
    let login = ImapLogin {
        host: host.to_owned(),
        port,
        tls,
        username: mailbox.to_owned(),
        credential: ProtocolCredential::OAuth2(bearer.clone()),
        trusted_certificate: None,
    };
    let session = run_mailbox_proof(|| open_session(route, &login)).await?;
    // The login already succeeded; a failed goodbye proves nothing more.
    let _ = session.logout().await;
    Ok(())
}

/// Exchange Online occasionally rejects or drops the very first XOAUTH2 proof
/// on a fresh token or cold backend route (`NO [UNAVAILABLE]`, greeting reset,
/// or `BAD User is authenticated but not connected`). Retry once after a short
/// pause; a server that could not be reached, proxy, TLS, timeout and policy
/// failures fail immediately.
fn should_retry_mailbox_proof(error: &ImapError) -> bool {
    match error {
        ImapError::Protocol(_) | ImapError::OAuthRejected | ImapError::ServerBusy => true,
        ImapError::Net(NetError::Connect(reason)) => reason == LOGIN_DISCONNECTED,
        _ => false,
    }
}

async fn run_mailbox_proof<T, F, Fut>(mut attempt: F) -> Result<T, crate::auth::OAuthError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, ImapError>>,
{
    const RETRY_DELAY: Duration = if cfg!(test) {
        Duration::from_millis(10)
    } else {
        Duration::from_millis(400)
    };
    match attempt().await {
        Ok(value) => Ok(value),
        Err(first) if should_retry_mailbox_proof(&first) => {
            tokio::time::sleep(RETRY_DELAY).await;
            attempt().await.map_err(proof_error)
        }
        Err(first) => Err(proof_error(first)),
    }
}

/// A refused login means the mailbox rejected this bearer; everything else
/// keeps its network meaning so the user can tell "wrong mailbox" from "offline".
fn proof_error(error: ImapError) -> crate::auth::OAuthError {
    use crate::auth::OAuthError;
    match error {
        ImapError::SignInRequired
        | ImapError::OAuthRejected
        | ImapError::Authentication(_)
        | ImapError::ProviderPolicy => OAuthError::MailboxRefused,
        ImapError::Net(NetError::Proxy(_)) => OAuthError::Proxy,
        ImapError::Net(NetError::Tls(_) | NetError::Certificate(_)) => OAuthError::Tls,
        ImapError::Net(NetError::Timeout) | ImapError::Timeout => OAuthError::Timeout,
        ImapError::Net(NetError::Connect(_)) => OAuthError::Network,
        _ => OAuthError::ServerUnavailable,
    }
}

enum ImapTlsSource {
    Platform,
    #[cfg(test)]
    Test(std::sync::Arc<rustls::ClientConfig>),
}

impl ImapTlsSource {
    async fn upgrade(
        &self,
        stream: BoxedStream,
        login: &ImapLogin,
        stack: net::TlsStack,
    ) -> Result<BoxedStream, NetError> {
        match self {
            Self::Platform => {
                net::upgrade_tls_on(
                    stream,
                    &login.host,
                    stack,
                    login.trusted_certificate.clone(),
                )
                .await
            }
            #[cfg(test)]
            Self::Test(config) => net::upgrade_tls_with(stream, &login.host, config.clone()).await,
        }
    }
}

/// Transport setup shared with the dedicated body connection. Every plaintext
/// authentication phase is bounded, including unsolicited policy rejections.
/// A server that shares no TLS parameters with rustls is retried once on the
/// platform TLS stack along the same route (see `net::with_tls_fallback`).
async fn connect_client(
    route: &NetRoute,
    login: &ImapLogin,
    guard: &body::ReceiveGuard,
    trace: &LoginTrace,
) -> Result<(Client<BoxedStream>, body::PlaintextGate), ImapError> {
    connect_client_with_tls(route, login, guard, &ImapTlsSource::Platform, trace).await
}

async fn connect_client_with_tls(
    route: &NetRoute,
    login: &ImapLogin,
    guard: &body::ReceiveGuard,
    tls: &ImapTlsSource,
    trace: &LoginTrace,
) -> Result<(Client<BoxedStream>, body::PlaintextGate), ImapError> {
    net::with_tls_fallback(
        &login.host,
        login.port,
        |stack| connect_client_on(route, login, guard, tls, stack, trace),
        |error| match error {
            ImapError::Net(error) => error.tls_fallback_step(),
            _ => None,
        },
    )
    .await
}

async fn connect_client_on(
    route: &NetRoute,
    login: &ImapLogin,
    guard: &body::ReceiveGuard,
    tls: &ImapTlsSource,
    stack: net::TlsStack,
    trace: &LoginTrace,
) -> Result<(Client<BoxedStream>, body::PlaintextGate), ImapError> {
    trace.enter(ImapLoginStage::Connect);
    let stream = net::connect(route, &login.host, login.port).await?;
    match login.tls {
        TlsMode::Implicit => {
            let stream = tls.upgrade(stream, login, stack).await?;
            let (stream, gate) = guard.wrap(stream);
            Ok((greet(stream, trace).await?, gate))
        }
        TlsMode::StartTls => {
            let (stream, plaintext) = guard.wrap(stream);
            let mut client = greet(stream, trace).await?;
            trace.enter(ImapLoginStage::Connect);
            step(client.run_command_and_check_ok("STARTTLS", None))
                .await
                .map_err(|error| match error {
                    ImapError::Timeout | ImapError::ProviderPolicy => error,
                    // Losing the connection says nothing about STARTTLS support.
                    _ if guard.ended() => login_disconnected(),
                    _ => ImapError::Unsupported("STARTTLS".into()),
                })?;
            plaintext.disable();
            let stream = tls.upgrade(client.into_inner(), login, stack).await?;
            let (stream, gate) = guard.wrap(stream);
            // STARTTLS continues inside TLS without another greeting.
            Ok((Client::new(stream), gate))
        }
        // The user explicitly chose no encryption for this server.
        TlsMode::Plaintext => {
            let (stream, gate) = guard.wrap(stream);
            Ok((greet(stream, trace).await?, gate))
        }
    }
}

#[cfg(test)]
pub(crate) async fn test_network_session(
    route: &NetRoute,
    login: &ImapLogin,
    tls: std::sync::Arc<rustls::ClientConfig>,
) -> Result<Session, ImapError> {
    with_resolved_login(route, login, &LoginTrace::default(), |login| {
        let tls = tls.clone();
        async move {
            let stream = net::connect(route, &login.host, login.port).await?;
            let stream = net::upgrade_tls_with(stream, &login.host, tls).await?;
            test_session(stream, &login).await
        }
    })
    .await
}

/// The production connection entry remains `open_session`; tests can supply an
/// in-memory peer while exercising the same greeting and authentication flow.
#[cfg(test)]
pub(crate) async fn test_session(
    stream: BoxedStream,
    login: &ImapLogin,
) -> Result<Session, ImapError> {
    test_session_traced(stream, login, &LoginTrace::default()).await
}

#[cfg(test)]
pub(crate) async fn test_session_traced(
    stream: BoxedStream,
    login: &ImapLogin,
    trace: &LoginTrace,
) -> Result<Session, ImapError> {
    let guard = body::ReceiveGuard::default();
    let (stream, gate) = guard.wrap(stream);
    let result = async { authenticate(greet(stream, trace).await?, login, trace).await }.await;
    gate.normalize_only();
    guard.check_login(result)
}

/// A session over an in-memory peer that may SELECT and STORE, for the write-back
/// tests in other modules. The read-only `test_session` peers forbid both.
#[cfg(test)]
pub(crate) async fn test_writable_session(
    commands: Vec<(String, String)>,
) -> (Session, tokio::task::JoinHandle<()>) {
    tests::writable_session(commands).await
}

/// Like [`test_writable_session`], for a server announcing `capabilities`.
#[cfg(test)]
pub(crate) async fn test_writable_session_with(
    capabilities: &str,
    commands: Vec<(String, String)>,
) -> (Session, tokio::task::JoinHandle<()>) {
    tests::writable_session_with(capabilities, commands).await
}

/// Compatibility wrapper for callers that only need a folder snapshot.
#[expect(
    dead_code,
    reason = "Retained folder-only entry point; workers share sessions across folders."
)]
pub(crate) async fn fetch_folders(
    route: &NetRoute,
    login: &ImapLogin,
) -> Result<Vec<RemoteFolder>, ImapError> {
    let mut session = open_session(route, login).await?;
    let folders = session.mail_folders().await;
    let _ = session.logout().await;
    folders
}

/// Reads the server greeting that opens every IMAP connection. A `BYE` in its
/// place turns the client away before it signs in (RFC 3501 section 7.1.5),
/// which servers do when they have too many connections.
async fn greet(stream: BoxedStream, trace: &LoginTrace) -> Result<Client<BoxedStream>, ImapError> {
    trace.enter(ImapLoginStage::Greeting);
    let mut client = Client::new(stream);
    let greeting = step(async {
        client
            .read_response()
            .await
            .map_err(|_| ImapError::Protocol("failed to read IMAP greeting".into()))
    })
    .await?;
    match greeting {
        Some(response) if policy::response(response.parsed()) => Err(ImapError::ProviderPolicy),
        Some(response) => match response.parsed() {
            Response::Data {
                status: Status::Bye,
                outcome,
            } => {
                let text = format!(
                    "code: {:?}, info: {:?}",
                    outcome.code,
                    outcome.information.as_deref()
                );
                trace.note(login::refusal_reason(
                    &text,
                    response_code(&text).as_deref(),
                    ImapLoginReason::Goodbye,
                ));
                Err(ImapError::ServerBusy)
            }
            _ => Ok(client),
        },
        None => Err(ImapError::Protocol(
            "connection closed before the greeting".into(),
        )),
    }
}

/// The bracketed response code atom (`[AUTHENTICATIONFAILED]`) from the text
/// async-imap builds for a NO/BAD. Only the atom is returned, never the human
/// readable part, and only when it is short upper-case ASCII.
fn response_code(text: &str) -> Option<String> {
    let rest = &text[text.find("info: Some(\"[")? + "info: Some(\"[".len()..];
    let atom: String = rest
        .chars()
        .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '-')
        .collect();
    let next = rest[atom.len()..].chars().next();
    (!atom.is_empty() && atom.len() <= 32 && matches!(next, Some(']' | ' '))).then_some(atom)
}

fn is_transient_auth_code(code: Option<&str>) -> bool {
    matches!(
        code,
        Some("UNAVAILABLE" | "SERVERBUG" | "INUSE" | "LIMIT" | "OVERQUOTA")
    )
}

fn is_permanent_auth_code(code: Option<&str>) -> bool {
    matches!(
        code,
        Some(
            "AUTHENTICATIONFAILED"
                | "AUTHORIZATIONFAILED"
                | "EXPIRED"
                | "PRIVACYREQUIRED"
                | "NOPERM"
        )
    )
}

/// Detects well-known transient / rate-limit login refusals when the server
/// omits an RFC 5530 response code (such as Yahoo `#MBR1212` or Dovecot /
/// Courier temporary failures). Bounded scan; server text is never retained.
fn is_transient_login_info(text: &str) -> bool {
    const NEEDLES: &[&[u8]] = &[
        b"temporary error",
        b"temporary failure",
        b"temporary authentication failure",
        b"temporary system error",
        b"temporary system problem",
        b"temporary internal error",
        b"temporarily unavailable",
        b"system error",
        b"try again later",
        b"exceeded command or bandwidth",
        b"bandwidth limit",
        b"quota exceeded",
        b"rate limit",
        b"throttled",
        b"server unavailable",
        b"service unavailable",
        b"server busy",
        b"#mbr1212",
    ];
    refusal_mentions(text, NEEDLES) || is_connection_limit_info(text)
}

/// Whether a refused login says that too many connections are open already.
fn is_connection_limit_info(text: &str) -> bool {
    const NEEDLES: &[&[u8]] = &[
        b"too many simultaneous",
        b"too many connections",
        b"maximum number of connections",
        b"connection limit",
    ];
    refusal_mentions(text, NEEDLES)
}

/// Bounded search for known wording, unless the text also blames the login.
fn refusal_mentions(text: &str, needles: &[&[u8]]) -> bool {
    const MAX_SCAN_BYTES: usize = 4096;
    const DISQUALIFIERS: &[&[u8]] = &[
        b"invalid",
        b"incorrect",
        b"wrong password",
        b"bad password",
        b"bad credentials",
        b"failed login",
        b"login failed",
        b"authentication failed",
        b"account locked",
        b"locked out",
        b"lockout",
        b"suspended",
        b"disabled",
        b"expired",
    ];
    let bytes = text.as_bytes();
    let window = &bytes[..bytes.len().min(MAX_SCAN_BYTES)];
    let contains = |needle: &[u8]| {
        window
            .windows(needle.len())
            .any(|chunk| chunk.eq_ignore_ascii_case(needle))
    };
    if DISQUALIFIERS.iter().any(|needle| contains(needle)) {
        return false;
    }
    needles.iter().any(|needle| contains(needle))
}

/// Whether the server refused a login only for the moment. An explicit
/// permanent code wins over any wording around it.
fn is_temporary_refusal(code: Option<&str>, text: &str) -> bool {
    is_transient_auth_code(code) || (!is_permanent_auth_code(code) && is_transient_login_info(text))
}

async fn authenticate(
    client: Client<BoxedStream>,
    login: &ImapLogin,
    trace: &LoginTrace,
) -> Result<Session, ImapError> {
    trace.enter(ImapLoginStage::Login);
    let secret = login
        .credential
        .secret()
        .map_err(|_| ImapError::SignInRequired)?;
    struct Xoauth2<'a> {
        username: &'a str,
        token: &'a str,
        sent: bool,
    }
    impl async_imap::Authenticator for Xoauth2<'_> {
        type Response = String;
        fn process(&mut self, _challenge: &[u8]) -> String {
            if self.sent {
                // XOAUTH2 error challenges require an empty response before
                // the server sends the final tagged authentication failure.
                String::new()
            } else {
                self.sent = true;
                format!(
                    "user={}\x01auth=Bearer {}\x01\x01",
                    self.username, self.token
                )
            }
        }
    }
    let result = timeout(COMMAND_TIMEOUT, async {
        match &login.credential {
            ProtocolCredential::ManagedOAuth2(_) => Err((
                ImapProtocolError::No("OAuth credential unresolved".into()),
                client,
            )),
            ProtocolCredential::Password(_) => {
                client.login(&login.username, secret.expose_secret()).await
            }
            ProtocolCredential::OAuth2(_) | ProtocolCredential::OAuth2Guarded(_, _) => {
                client
                    .authenticate(
                        "XOAUTH2",
                        Xoauth2 {
                            username: &login.username,
                            token: secret.expose_secret(),
                            sent: false,
                        },
                    )
                    .await
            }
        }
    })
    .await
    .map_err(|_| ImapError::Timeout)?;
    let inner = result.map_err(|(error, _)| {
        if login.credential.is_oauth() {
            // All library error payloads are untrusted, including malformed
            // challenges. Preserve transport/protocol failures as retryable.
            return match error {
                ImapProtocolError::No(ref text) | ImapProtocolError::Bad(ref text) => {
                    let code = response_code(text);
                    trace.note(login::refusal_reason(
                        text,
                        code.as_deref(),
                        if matches!(error, ImapProtocolError::Bad(_)) {
                            ImapLoginReason::BadCommand
                        } else {
                            ImapLoginReason::NoCode
                        },
                    ));
                    if login
                        .credential
                        .classify_rejection(&crate::auth::MailRejection {
                            protocol: crate::auth::MailProtocol::Imap,
                            smtp_code: None,
                            enhanced_status: None,
                            imap_code: code.as_deref(),
                        })
                        == Some(crate::auth::RejectionKind::ProtocolDisabledByAdministrator)
                    {
                        ImapError::ProviderPolicy
                    } else if is_temporary_refusal(code.as_deref(), text) {
                        ImapError::ServerBusy
                    } else {
                        ImapError::OAuthRejected
                    }
                }
                _ => ImapError::Protocol("OAuth authentication exchange failed".into()),
            };
        }
        match error {
            error if policy::library_rejection(&error) => ImapError::ProviderPolicy,
            ImapProtocolError::No(ref text) => {
                let code = response_code(text);
                trace.note(login::refusal_reason(
                    text,
                    code.as_deref(),
                    ImapLoginReason::NoCode,
                ));
                if is_temporary_refusal(code.as_deref(), text) {
                    ImapError::ServerBusy
                } else {
                    ImapError::Authentication("credentials were rejected".into())
                }
            }
            ImapProtocolError::Bad(ref text) => {
                let code = response_code(text);
                trace.note(login::refusal_reason(
                    text,
                    code.as_deref(),
                    ImapLoginReason::BadCommand,
                ));
                if is_temporary_refusal(code.as_deref(), text) {
                    ImapError::ServerBusy
                } else {
                    ImapError::Protocol("IMAP server rejected LOGIN command".into())
                }
            }
            other => ImapError::from(other),
        }
    })?;

    let compatibility = crate::providers::for_imap_host(&login.host);
    let mut session = Session {
        inner,
        body_guard: None,
        body_tag: 0,
        body_poisoned: false,
        completion: None,
        copy_uid: None,
        capabilities: Vec::new(),
        compatibility,
        compound_uid_sets_broken: !compatibility.supports_compound_uid_sets(),
        condstore_status_unsupported: false,
        identity_disabled: false,
        selected_mailbox: None,
        mailbox_open: false,
        diagnostics: None,
        last_rejected_command: None,
        last_failed_command: None,
    };
    trace.enter(ImapLoginStage::Capabilities);
    // The library collector drops tagged NO/BAD. Use the same checked
    // completion boundary as mailbox commands so policy refusals cannot vanish.
    let capabilities = session
        .checked_command("CAPABILITY", |response, _| {
            Ok(match response {
                Response::Capabilities(values) => Some(
                    values
                        .iter()
                        .filter_map(|value| match value {
                            Capability::Atom(name) => Some(name.to_ascii_uppercase()),
                            _ => None,
                        })
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
        })
        .await?;
    session.capabilities = capabilities.into_iter().flatten().collect();
    if session.supports("ID") {
        // Identification is optional, but timeout/EOF cannot leave a partially
        // consumed response on the connection used for mailbox commands.
        let command = format!(
            "ID (\"name\" \"MailX\" \"version\" \"{}\")",
            env!("CARGO_PKG_VERSION")
        );
        match session
            .checked_command::<()>(&command, |_, _| Ok(None))
            .await
        {
            Ok(_) | Err(ImapError::Rejected) => {
                session.last_rejected_command = None;
                session.last_failed_command = None;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(session)
}

impl Session {
    pub(crate) fn set_diagnostics(&mut self, sink: DiagnosticSink, context: DiagnosticContext) {
        self.diagnostics = Some((sink, context));
    }

    pub(crate) fn compatibility(&self) -> &'static dyn ProviderCompatibility {
        self.compatibility
    }

    /// The verb of the command the server last completed with NO/BAD, if any.
    /// Reading it clears it so each rejection is attributed once.
    pub(crate) fn take_rejected_command(&mut self) -> Option<String> {
        self.last_rejected_command.take()
    }

    pub(crate) fn restore_rejected_command(&mut self, command: Option<String>) {
        self.last_rejected_command = command;
    }

    /// The verb of the command that last failed with an unusable response, if
    /// any. Reading it clears it so each failure is attributed once.
    pub(crate) fn take_failed_command(&mut self) -> Option<String> {
        self.last_failed_command.take()
    }

    /// Whether the server announced a capability atom such as `MOVE`.
    pub(crate) fn supports(&self, capability: &str) -> bool {
        self.capabilities
            .iter()
            .any(|known| known.eq_ignore_ascii_case(capability))
    }

    async fn uid_move_set(
        &mut self,
        set: &str,
        quoted_target: &str,
    ) -> Result<(usize, bool, Option<CopyUid>), ImapError> {
        let command = format!("UID MOVE {set} {quoted_target}");
        let mut expunged = 0usize;
        let mut saw_invalid = false;
        self.checked_command::<()>(&command, |response, _| {
            if let Response::Expunge(seq) = response {
                if *seq == 0 {
                    saw_invalid = true;
                } else {
                    expunged += 1;
                }
            }
            Ok(None)
        })
        .await?;
        Ok((expunged, saw_invalid, self.copy_uid.take()))
    }

    async fn uid_move_each_uid(
        &mut self,
        uids: &[u32],
        quoted_target: &str,
    ) -> Result<Vec<Option<CopyUid>>, ImapError> {
        let mut results = Vec::with_capacity(uids.len());
        let mut reselected = false;
        for &uid in uids {
            let set = uid.to_string();
            let (_expunged, saw_invalid, copy) = self.uid_move_set(&set, quoted_target).await?;
            if saw_invalid && !reselected && self.reselect_writable_verified().await? {
                reselected = true;
                let (_, _, retry_copy) = self.uid_move_set(&set, quoted_target).await?;
                results.push(retry_copy.or(copy));
            } else {
                results.push(copy);
            }
        }
        Ok(results)
    }

    /// Moves messages of the selected folder into `target` (RFC 6851). Only
    /// call this when the server announced `MOVE`. Returns where the messages
    /// went when the server says so (`COPYUID`, sent with `UIDPLUS`).
    pub(crate) async fn uid_move(
        &mut self,
        uids: &[u32],
        target: &str,
    ) -> Result<Option<CopyUid>, ImapError> {
        let runs = contiguous_uid_runs(uids)?;
        let quoted_target = quoted_mailbox(target)?;
        if self.compound_uid_sets_broken {
            let mut results = Vec::with_capacity(runs.len());
            for run in &runs {
                let (expunged, saw_invalid, copy) =
                    self.uid_move_set(&uid_set(run), &quoted_target).await?;
                let partial_run = run.len() > 1
                    && ((expunged > 0 && expunged < run.len())
                        || copy.as_ref().is_some_and(|c| c.pairs.len() < run.len()));
                results.push(copy);
                if (saw_invalid || partial_run)
                    && let Some(remaining) = self.search_existing_uids_quiet(run).await?
                    && !remaining.is_empty()
                {
                    results.extend(self.uid_move_each_uid(&remaining, &quoted_target).await?);
                }
            }
            return Ok(merge_copy_uids(results));
        }
        let unique_total: usize = runs.iter().map(Vec::len).sum();
        let (expunged, saw_invalid, first_copy) = self
            .uid_move_set(&nonempty_uid_set(uids)?, &quoted_target)
            .await?;
        let all_confirmed = !saw_invalid
            && (expunged >= unique_total
                || first_copy
                    .as_ref()
                    .is_some_and(|copy| copy.pairs.len() >= unique_total));
        let partial_single_range = runs.len() == 1
            && unique_total > 1
            && ((expunged > 0 && expunged < unique_total)
                || first_copy
                    .as_ref()
                    .is_some_and(|copy| copy.pairs.len() < unique_total));
        if ((runs.len() > 1 && !all_confirmed) || saw_invalid || partial_single_range)
            && let Some(remaining) = self.search_existing_uids_quiet(uids).await?
            && !remaining.is_empty()
        {
            self.compound_uid_sets_broken = true;
            let mut results = vec![first_copy];
            if runs.len() == 1 || saw_invalid {
                results.extend(self.uid_move_each_uid(&remaining, &quoted_target).await?);
            } else {
                for run in contiguous_uid_runs(&remaining)? {
                    let (run_expunged, run_invalid, run_copy) =
                        self.uid_move_set(&uid_set(&run), &quoted_target).await?;
                    let run_partial = run.len() > 1
                        && ((run_expunged > 0 && run_expunged < run.len())
                            || run_copy.as_ref().is_some_and(|c| c.pairs.len() < run.len()));
                    results.push(run_copy);
                    if (run_invalid || run_partial)
                        && let Some(still) = self.search_existing_uids_quiet(&run).await?
                        && !still.is_empty()
                    {
                        results.extend(self.uid_move_each_uid(&still, &quoted_target).await?);
                    }
                }
            }
            return Ok(merge_copy_uids(results));
        }
        Ok(first_copy)
    }

    /// Copies messages of the selected folder into `target`; like
    /// [`Session::uid_move`] it returns the server's `COPYUID`, if any.
    pub(crate) async fn uid_copy(
        &mut self,
        uids: &[u32],
        target: &str,
    ) -> Result<Option<CopyUid>, ImapError> {
        let runs = contiguous_uid_runs(uids)?;
        let quoted_target = quoted_mailbox(target)?;
        if self.compound_uid_sets_broken && runs.len() > 1 {
            let mut results = Vec::with_capacity(runs.len());
            for run in &runs {
                let command = format!("UID COPY {} {quoted_target}", uid_set(run));
                self.checked_command::<()>(&command, |_, _| Ok(None))
                    .await?;
                results.push(self.copy_uid.take());
            }
            return Ok(merge_copy_uids(results));
        }
        let unique_total: usize = runs.iter().map(Vec::len).sum();
        let command = format!("UID COPY {} {quoted_target}", nonempty_uid_set(uids)?);
        self.checked_command::<()>(&command, |_, _| Ok(None))
            .await?;
        let first_copy = self.copy_uid.take();
        if runs.len() > 1
            && let Some(ref copy) = first_copy
            && copy.pairs.len() < unique_total
        {
            let copied: HashSet<u32> = copy.pairs.iter().map(|(src, _)| *src).collect();
            let missing: Vec<u32> = runs
                .iter()
                .flatten()
                .copied()
                .filter(|uid| !copied.contains(uid))
                .collect();
            if !missing.is_empty() {
                let mut results = vec![first_copy];
                let mut retried_any = false;
                for run in contiguous_uid_runs(&missing)? {
                    let run_cmd = format!("UID COPY {} {quoted_target}", uid_set(&run));
                    self.checked_command::<()>(&run_cmd, |_, _| Ok(None))
                        .await?;
                    let run_copy = self.copy_uid.take();
                    if run_copy.as_ref().is_some_and(|c| !c.pairs.is_empty()) {
                        retried_any = true;
                    }
                    results.push(run_copy);
                }
                if retried_any {
                    self.compound_uid_sets_broken = true;
                }
                return Ok(merge_copy_uids(results));
            }
        }
        Ok(first_copy)
    }

    /// UIDs from `from` upwards in the examined folder whose `Message-ID`
    /// header is `message_id`: finds a moved message again when the server
    /// gave no `COPYUID`. `None` when the header cannot be sent as an IMAP
    /// quoted string.
    pub(crate) async fn search_moved(
        &mut self,
        from: u32,
        message_id: &str,
        mailbox: MailboxInfo,
    ) -> Result<Option<Vec<u32>>, ImapError> {
        if from == 0
            || message_id.is_empty()
            || !message_id
                .bytes()
                .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        {
            return Ok(None);
        }
        let quoted = message_id.replace('\\', "\\\\").replace('"', "\\\"");
        let query = format!("UID SEARCH UID {from}:* HEADER Message-ID \"{quoted}\"");
        let mut mailbox = mailbox;
        let uids = self
            .search(&query, Some(&mut mailbox), None, ImapSearchKind::Moved)
            .await?;
        // `n:*` also matches the highest UID when it is below `n`.
        Ok(Some(uids.into_iter().filter(|uid| *uid >= from).collect()))
    }

    async fn mark_deleted_set(&mut self, set: &str) -> Result<(), ImapError> {
        let command = format!("UID STORE {set} +FLAGS.SILENT (\\Deleted)");
        self.checked_command::<()>(&command, |_, _| Ok(None))
            .await?;
        Ok(())
    }

    async fn uid_expunge_set(&mut self, set: &str) -> Result<(usize, bool), ImapError> {
        let command = format!("UID EXPUNGE {set}");
        let mut valid = 0usize;
        let mut saw_invalid = false;
        self.checked_command::<()>(&command, |response, _| {
            if let Response::Expunge(seq) = response {
                if *seq == 0 {
                    saw_invalid = true;
                } else {
                    valid += 1;
                }
            }
            Ok(None)
        })
        .await?;
        Ok((valid, saw_invalid))
    }

    async fn reselect_writable_verified(&mut self) -> Result<bool, ImapError> {
        let Some((mailbox, expected_uid_validity)) = self.selected_mailbox.clone() else {
            return Ok(false);
        };
        let reopened = self.select(&mailbox).await?;
        if reopened.read_only || reopened.uid_validity != expected_uid_validity {
            self.selected_mailbox = None;
            return Err(ImapError::Mailbox(
                "mailbox generation or mode changed during recovery".into(),
            ));
        }
        Ok(true)
    }

    async fn purge_each_uid(&mut self, uids: &[u32]) -> Result<(), ImapError> {
        let mut reselected = false;
        for &uid in uids {
            let set = uid.to_string();
            self.mark_deleted_set(&set).await?;
            let (_valid, saw_invalid) = self.uid_expunge_set(&set).await?;
            if saw_invalid && !reselected && self.reselect_writable_verified().await? {
                reselected = true;
                self.mark_deleted_set(&set).await?;
                let _ = self.uid_expunge_set(&set).await?;
            }
        }
        Ok(())
    }

    async fn search_existing_uids_quiet(
        &mut self,
        uids: &[u32],
    ) -> Result<Option<Vec<u32>>, ImapError> {
        let mut found = Vec::new();
        for run in contiguous_uid_runs(uids)? {
            let query = format!("UID SEARCH UID {}", uid_set(&run));
            match self
                .checked_command(&query, |response, _| {
                    Ok(match response {
                        Response::MailboxData(MailboxDatum::Search(matches)) => {
                            Some(matches.clone())
                        }
                        _ => None,
                    })
                })
                .await
            {
                Ok(batches) => {
                    found.extend(
                        batches
                            .into_iter()
                            .flatten()
                            .filter(|uid| *uid != 0 && run.contains(uid)),
                    );
                }
                Err(error) if error.session_usable() => return Ok(None),
                Err(error) => return Err(error),
            }
        }
        found.sort_unstable();
        found.dedup();
        Ok(Some(found))
    }

    /// Marks messages of the selected folder `\Deleted`. They stay until an
    /// expunge, so pair this with [`Session::uid_expunge`].
    pub(crate) async fn mark_deleted(&mut self, uids: &[u32]) -> Result<(), ImapError> {
        let runs = contiguous_uid_runs(uids)?;
        if self.compound_uid_sets_broken && runs.len() > 1 {
            for run in &runs {
                self.mark_deleted_set(&uid_set(run)).await?;
            }
            return Ok(());
        }
        self.mark_deleted_set(&nonempty_uid_set(uids)?).await
    }

    /// Expunges exactly these UIDs (RFC 4315). A plain EXPUNGE would also
    /// remove anything another client marked `\Deleted`, so only call this
    /// when the server announced `UIDPLUS`.
    pub(crate) async fn uid_expunge(&mut self, uids: &[u32]) -> Result<(), ImapError> {
        let runs = contiguous_uid_runs(uids)?;
        if self.compound_uid_sets_broken {
            for run in &runs {
                let (valid, saw_invalid) = self.uid_expunge_set(&uid_set(run)).await?;
                if (saw_invalid || (run.len() > 1 && valid < run.len()))
                    && let Some(remaining) = self.search_existing_uids_quiet(run).await?
                    && !remaining.is_empty()
                {
                    self.purge_each_uid(&remaining).await?;
                }
            }
            return Ok(());
        }
        let unique_total: usize = runs.iter().map(Vec::len).sum();
        let (valid, saw_invalid) = self.uid_expunge_set(&nonempty_uid_set(uids)?).await?;
        if saw_invalid {
            self.compound_uid_sets_broken = true;
            let all_sorted: Vec<u32> = runs.into_iter().flatten().collect();
            if all_sorted.len() > 1 {
                self.purge_each_uid(&all_sorted).await?;
            }
            return Ok(());
        }
        let partial_single_range =
            runs.len() == 1 && unique_total > 1 && valid > 0 && valid < unique_total;
        if ((runs.len() > 1 && valid < unique_total) || partial_single_range)
            && let Some(remaining) = self.search_existing_uids_quiet(uids).await?
            && !remaining.is_empty()
        {
            self.compound_uid_sets_broken = true;
            if partial_single_range {
                self.purge_each_uid(&remaining).await?;
            } else {
                for run in contiguous_uid_runs(&remaining)? {
                    let set = uid_set(&run);
                    self.mark_deleted_set(&set).await?;
                    let (run_valid, run_invalid) = self.uid_expunge_set(&set).await?;
                    if run.len() > 1 && (run_invalid || (run_valid > 0 && run_valid < run.len())) {
                        self.purge_each_uid(&run).await?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Authentication diagnostics never select a mailbox or fetch message data.
    pub(crate) async fn verify_noop(&mut self) -> Result<(), ImapError> {
        self.checked_command::<()>("NOOP", |_, _| Ok(None)).await?;
        Ok(())
    }

    /// Leaves the open mailbox and returns whether there was one to leave.
    /// Only for servers with `UNSELECT`.
    pub(crate) async fn leave_mailbox(&mut self) -> Result<bool, ImapError> {
        if !self.mailbox_open {
            return Ok(false);
        }
        self.selected_mailbox = None;
        self.checked_command::<()>("UNSELECT", |_, _| Ok(None))
            .await?;
        self.mailbox_open = false;
        Ok(true)
    }

    /// Readies a connection for another round: no mailbox is open, and the
    /// server has just answered. Only for servers with `UNSELECT`.
    pub(crate) async fn resume(&mut self) -> Result<(), ImapError> {
        self.last_rejected_command = None;
        self.last_failed_command = None;
        if !self.leave_mailbox().await? {
            self.verify_noop().await?;
        }
        Ok(())
    }

    pub(crate) async fn mail_folders(&mut self) -> Result<Vec<RemoteFolder>, ImapError> {
        // async-imap 0.12's LIST stream drops tagged NO/BAD. Wait for an
        // explicit OK ourselves before allowing folder deletion reconciliation.
        let folders = self
            .checked_command("LIST \"\" *", |response, raw| {
                Ok(match response {
                    Response::MailboxData(MailboxDatum::List(name)) => Some(RemoteFolder {
                        name: mailbox_text(&name.name, raw),
                        delimiter: name
                            .delimiter
                            .as_ref()
                            .map(|delimiter| mailbox_text(delimiter, raw)),
                        attributes: name.name_attributes.iter().map(attribute_name).collect(),
                        status: None,
                    }),
                    _ => None,
                })
            })
            .await?;
        Ok(folders)
    }

    /// Queries the server's hierarchy delimiter via RFC 3501 `LIST "" ""`.
    pub(crate) async fn hierarchy_delimiter(&mut self) -> Result<Option<String>, ImapError> {
        let delimiters = self
            .checked_command("LIST \"\" \"\"", |response, raw| {
                Ok(match response {
                    Response::MailboxData(MailboxDatum::List(name)) => Some(
                        name.delimiter
                            .as_ref()
                            .map(|delimiter| mailbox_text(delimiter, raw))
                            .filter(|delimiter| !delimiter.is_empty()),
                    ),
                    _ => None,
                })
            })
            .await?;
        Ok(delimiters.into_iter().flatten().next())
    }

    /// Creates a new mailbox on the server (`CREATE`). `name` must already be
    /// encoded in IMAP modified UTF-7.
    pub(crate) async fn create_mailbox(&mut self, name: &str) -> Result<(), ImapError> {
        let command = format!("CREATE {}", quoted_mailbox(name)?);
        self.checked_command::<()>(&command, |_, _| Ok(None))
            .await?;
        Ok(())
    }

    /// Renames a mailbox on the server (`RENAME`). Both names must already be
    /// encoded in IMAP modified UTF-7.
    pub(crate) async fn rename_mailbox(&mut self, from: &str, to: &str) -> Result<(), ImapError> {
        let command = format!("RENAME {} {}", quoted_mailbox(from)?, quoted_mailbox(to)?);
        self.checked_command::<()>(&command, |_, _| Ok(None))
            .await?;
        Ok(())
    }

    /// Deletes a mailbox on the server (`DELETE`). `name` must already be
    /// encoded in IMAP modified UTF-7.
    pub(crate) async fn delete_mailbox(&mut self, name: &str) -> Result<(), ImapError> {
        let command = format!("DELETE {}", quoted_mailbox(name)?);
        self.checked_command::<()>(&command, |_, _| Ok(None))
            .await?;
        Ok(())
    }

    /// Best-effort `SUBSCRIBE` so clients relying on `LSUB` also see a folder
    /// created or renamed by MailX. Non-fatal rejections are ignored.
    pub(crate) async fn subscribe_mailbox(&mut self, name: &str) {
        if let Ok(quoted) = quoted_mailbox(name) {
            let command = format!("SUBSCRIBE {quoted}");
            let _ = self.checked_command::<()>(&command, |_, _| Ok(None)).await;
            self.last_rejected_command = None;
            self.last_failed_command = None;
        }
    }

    /// Best-effort `UNSUBSCRIBE` paired with `RENAME` / `DELETE`.
    pub(crate) async fn unsubscribe_mailbox(&mut self, name: &str) {
        if let Ok(quoted) = quoted_mailbox(name) {
            let command = format!("UNSUBSCRIBE {quoted}");
            let _ = self.checked_command::<()>(&command, |_, _| Ok(None)).await;
            self.last_rejected_command = None;
            self.last_failed_command = None;
        }
    }

    /// Deselects the currently selected mailbox without ever issuing `CLOSE`
    /// (which silently expunges `\Deleted` messages). Uses `UNSELECT` (RFC 3691)
    /// when advertised, otherwise switches to read-only `EXAMINE "INBOX"`.
    pub(crate) async fn deselect_mailbox(&mut self) -> Result<(), ImapError> {
        self.selected_mailbox = None;
        if self.supports("UNSELECT") {
            match self
                .checked_command::<()>("UNSELECT", |_, _| Ok(None))
                .await
            {
                Ok(_) => {
                    self.mailbox_open = false;
                    return Ok(());
                }
                Err(ImapError::Rejected) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        match self.examine("INBOX").await {
            Ok(_) | Err(ImapError::Rejected | ImapError::Mailbox(_)) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Lists every UID currently in the selected writable mailbox.
    pub(crate) async fn search_all_uids(
        &mut self,
        mailbox: &WritableMailbox,
    ) -> Result<Vec<u32>, ImapError> {
        if mailbox.exists == Some(0) {
            return Ok(Vec::new());
        }
        let mut info = MailboxInfo {
            uid_validity: mailbox.uid_validity,
            uid_next: None,
            exists: mailbox.exists,
            highest_modseq: None,
        };
        self.search(
            "UID SEARCH ALL",
            Some(&mut info),
            None,
            ImapSearchKind::Uids,
        )
        .await
    }

    /// Call before EXAMINE: STATUS is not intended for the selected mailbox.
    pub(crate) async fn status(&mut self, name: &str) -> Result<FolderStatus, ImapError> {
        let ask_modseq = self.supports("CONDSTORE") && !self.condstore_status_unsupported;
        if ask_modseq {
            match self.status_with_modseq(name, true).await {
                Ok(status) => return Ok(status),
                // Some servers advertise CONDSTORE in CAPABILITY yet reject
                // HIGHESTMODSEQ inside STATUS; fall back cleanly on the same
                // healthy connection and remember not to ask again. Missing
                // STATUS data (`Mailbox`) or transport errors must not poison
                // CONDSTORE for other folders in the session.
                Err(ImapError::Rejected) => {
                    self.condstore_status_unsupported = true;
                }
                Err(error) => return Err(error),
            }
        }
        self.status_with_modseq(name, false).await
    }

    async fn status_with_modseq(
        &mut self,
        name: &str,
        include_modseq: bool,
    ) -> Result<FolderStatus, ImapError> {
        let attrs = if include_modseq {
            "MESSAGES UNSEEN UIDNEXT UIDVALIDITY HIGHESTMODSEQ"
        } else {
            "MESSAGES UNSEEN UIDNEXT UIDVALIDITY"
        };
        let command = format!("STATUS {} ({attrs})", quoted_mailbox(name)?);
        let statuses = self
            .checked_command(&command, |response, raw| {
                let Response::MailboxData(MailboxDatum::Status { mailbox, status }) = response
                else {
                    return Ok(None);
                };
                let mailbox = mailbox_text(mailbox, raw);
                if mailbox != name
                    && !(mailbox.eq_ignore_ascii_case("INBOX")
                        && name.eq_ignore_ascii_case("INBOX"))
                {
                    return Ok(None);
                }
                let mut result = FolderStatus::default();
                let mut has_messages = false;
                let mut has_unseen = false;
                for attribute in status {
                    match attribute {
                        StatusAttribute::Messages(value) => {
                            result.messages = *value;
                            has_messages = true;
                        }
                        StatusAttribute::Unseen(value) => {
                            result.unseen = *value;
                            has_unseen = true;
                        }
                        StatusAttribute::UidNext(value) => result.uid_next = Some(*value),
                        StatusAttribute::UidValidity(value) => result.uid_validity = Some(*value),
                        StatusAttribute::HighestModSeq(value) => {
                            result.highest_modseq = Some(*value);
                        }
                        _ => {}
                    }
                }
                if !has_messages || !has_unseen {
                    return Err(ImapError::Protocol(
                        "STATUS omitted requested counts".into(),
                    ));
                }
                Ok(Some(result))
            })
            .await?;
        statuses
            .into_iter()
            .next()
            .ok_or_else(|| ImapError::Mailbox("STATUS did not return mailbox data".into()))
    }

    /// Some servers return lossy names such as `???` in STATUS while LIST and
    /// EXAMINE still accept the original modified UTF-7 name. Never guess which
    /// folder that row belongs to: read counts from the explicitly opened folder.
    /// Return its selection and unread UIDs so a full sync can reuse both.
    pub(crate) async fn status_or_examine(
        &mut self,
        name: &str,
    ) -> Result<(FolderStatus, Option<ExaminedMailbox>), ImapError> {
        // A server that echoes the requested name back without quoting it
        // answers `* STATUS Deleted Messages (MESSAGES 0 ...)`, which no client
        // can read back: the bare name and the attribute list cannot be told
        // apart. Such a folder always looks like a broken reply, so it is never
        // asked for its status and is opened instead.
        if !atom_safe_mailbox(name) {
            let (status, examined) = self.examine_status(name).await?;
            return Ok((status, Some(examined)));
        }
        match self.status(name).await {
            Ok(status) => return Ok((status, None)),
            // Only a completed OK with unusable data, or a completed NO/BAD, is
            // eligible. Some servers refuse STATUS for particular folders while
            // still allowing them to be opened, so read those directly. Broken
            // or incomplete connections retain their normal failure paths.
            Err(ImapError::Mailbox(_) | ImapError::Rejected) => {}
            Err(error) => return Err(error),
        }
        let (status, examined) = self.examine_status(name).await?;
        Ok((status, Some(examined)))
    }

    /// Reads one folder with EXAMINE: the message count comes from EXISTS, the
    /// unread count from an explicit UNSEEN search.
    async fn examine_status(
        &mut self,
        name: &str,
    ) -> Result<(FolderStatus, ExaminedMailbox), ImapError> {
        let mut mailbox = self.examine(name).await?;
        let messages = mailbox
            .exists
            .ok_or_else(|| ImapError::Mailbox("EXAMINE did not return a message count".into()))?;
        // This is the whole folder, not the fixed header window. EXAMINE's
        // [UNSEEN n] is a sequence number, not an unread count.
        let unseen_uids = self
            .search(
                "UID SEARCH UNSEEN",
                Some(&mut mailbox),
                None,
                ImapSearchKind::Unseen,
            )
            .await?;
        let unseen = u32::try_from(unseen_uids.len())
            .map_err(|_| ImapError::Mailbox("unread count exceeds the supported range".into()))?;
        Ok((
            FolderStatus {
                messages,
                unseen,
                uid_next: mailbox.uid_next,
                uid_validity: Some(mailbox.uid_validity),
                highest_modseq: mailbox.highest_modseq,
            },
            ExaminedMailbox {
                mailbox,
                unseen_uids,
            },
        ))
    }

    pub(crate) async fn examine(&mut self, name: &str) -> Result<MailboxInfo, ImapError> {
        self.selected_mailbox = None;
        if let Some(guard) = &self.body_guard {
            guard.reset_budget();
            self.body_poisoned = true;
        }
        let command = format!("EXAMINE {}", quoted_mailbox(name)?);
        let mut result = MailboxInfo {
            uid_validity: 0,
            uid_next: None,
            exists: None,
            highest_modseq: None,
        };
        let opened = self
            .checked_command::<()>(&command, |response, _| {
                match response {
                    Response::MailboxData(MailboxDatum::Exists(value)) => {
                        result.exists = Some(*value)
                    }
                    Response::Data {
                        status: Status::Ok,
                        outcome,
                    } => match outcome.code {
                        Some(ResponseCode::UidValidity(value)) => result.uid_validity = value,
                        Some(ResponseCode::UidNext(value)) => result.uid_next = Some(value),
                        Some(ResponseCode::HighestModSeq(value)) => {
                            result.highest_modseq = Some(value)
                        }
                        _ => {}
                    },
                    _ => {}
                }
                Ok(None)
            })
            .await;
        // A refused command leaves no mailbox open (RFC 3501 section 6.3.1).
        self.mailbox_open = !matches!(opened, Err(ImapError::Rejected));
        opened?;
        if self
            .body_guard
            .as_ref()
            .is_none_or(body::ReceiveGuard::is_clean)
        {
            self.body_poisoned = false;
        }
        // RFC 3501 requires a non-zero UIDVALIDITY, but some servers send 0
        // or none at all (Sina's category folders report 0 in STATUS and
        // omit it from EXAMINE). Like Thunderbird, both mean generation 0:
        // an ordinary generation whose later change still resets the cache.
        Ok(result)
    }

    /// Opens a folder for writing. Only the flag write-back uses this, on its own
    /// connection: the header sync stays on read-only `EXAMINE`.
    pub(crate) async fn select(&mut self, name: &str) -> Result<WritableMailbox, ImapError> {
        self.selected_mailbox = None;
        let command = format!("SELECT {}", quoted_mailbox(name)?);
        let mut mailbox = WritableMailbox {
            uid_validity: 0,
            permanent_flags: Vec::new(),
            read_only: false,
            exists: None,
        };
        let opened = self
            .checked_command::<()>(&command, |response, _| {
                match response {
                    Response::MailboxData(MailboxDatum::Exists(value)) => {
                        mailbox.exists = Some(*value)
                    }
                    Response::Data {
                        status: Status::Ok,
                        outcome,
                    } => match outcome.code {
                        Some(ResponseCode::UidValidity(value)) => mailbox.uid_validity = value,
                        Some(ResponseCode::PermanentFlags(ref flags)) => {
                            mailbox.permanent_flags =
                                flags.iter().map(|flag| flag.to_string()).collect();
                        }
                        Some(ResponseCode::ReadOnly) => mailbox.read_only = true,
                        _ => {}
                    },
                    _ => {}
                }
                Ok(None)
            })
            .await;
        // A refused command leaves no mailbox open (RFC 3501 section 6.3.1).
        self.mailbox_open = !matches!(opened, Err(ImapError::Rejected));
        opened?;
        // The server states the mode in the tagged OK, not in an untagged line.
        mailbox.read_only |= self.completion == Some(ResponseCodeKind::ReadOnly);
        self.selected_mailbox =
            (!mailbox.read_only).then(|| (name.to_owned(), mailbox.uid_validity));
        // A zero or missing UIDVALIDITY is generation 0, as in `examine`.
        Ok(mailbox)
    }

    /// Sets or clears one flag on one message of the selected folder and returns
    /// the flags the server reports for it afterwards. `Rejected` (a tagged NO or
    /// BAD) is an answer, not a transport failure: the connection stays usable.
    pub(crate) async fn store_flag(
        &mut self,
        uid: u32,
        flag: &str,
        set: bool,
    ) -> Result<Vec<String>, ImapError> {
        validate_uids(&[uid])?;
        // Only the two flags this client manages are ever sent, and never built
        // from anything the server said.
        if !matches!(flag, "\\Seen" | "\\Flagged" | "\\Answered" | "$Forwarded") {
            return Err(ImapError::Protocol("unsupported flag".into()));
        }
        let command = format!(
            "UID STORE {uid} {}FLAGS ({flag})",
            if set { "+" } else { "-" }
        );
        let results = self
            .checked_command(&command, |response, _| match response {
                Response::Fetch(_, attributes) => fetch_identity(attributes, &[uid]),
                _ => Ok(None),
            })
            .await?;
        // RFC 3501 only says a server SHOULD send the new flags. Outlook and
        // others stay silent when nothing changed (the flag was already there,
        // set by another client). Ask once: what the server holds now is the
        // answer. No answer at all means the message is gone, so nothing is
        // confirmed.
        let flags = match results.into_iter().find(|(fetched, _)| *fetched == uid) {
            Some((_, flags)) => flags,
            None => {
                let query = format!("UID FETCH {uid} (UID FLAGS)");
                self.checked_command(&query, |response, _| match response {
                    Response::Fetch(_, attributes) => fetch_identity(attributes, &[uid]),
                    _ => Ok(None),
                })
                .await?
                .into_iter()
                .find(|(fetched, _)| *fetched == uid)
                .map(|(_, flags)| flags)
                .ok_or_else(|| ImapError::Mailbox("STORE was not confirmed".into()))?
            }
        };
        let present = flags.iter().any(|kept| kept.eq_ignore_ascii_case(flag));
        if present != set {
            return Err(ImapError::Mailbox(
                "the server did not apply the flag".into(),
            ));
        }
        Ok(flags)
    }

    /// Sets or clears one flag across a batch of UIDs in the selected folder,
    /// returning the subset of requested UIDs confirmed to now hold `set`.
    /// Any UID the server omitted from its `STORE` response is queried once in
    /// a single `UID FETCH ... (UID FLAGS)` round trip.
    pub(crate) async fn store_flags(
        &mut self,
        uids: &[u32],
        flag: &str,
        set: bool,
    ) -> Result<HashSet<u32>, ImapError> {
        if !matches!(flag, "\\Seen" | "\\Flagged" | "\\Answered" | "$Forwarded") {
            return Err(ImapError::Protocol("unsupported flag".into()));
        }
        let runs = contiguous_uid_runs(uids)?;
        if self.compound_uid_sets_broken && runs.len() > 1 {
            let mut confirmed = HashSet::new();
            for run in &runs {
                let (run_confirmed, _) = self.store_flags_set(run, flag, set).await?;
                confirmed.extend(run_confirmed);
            }
            return Ok(confirmed);
        }
        let (mut confirmed, seen_uids) = self.store_flags_set(uids, flag, set).await?;
        let unique_total: usize = runs.iter().map(Vec::len).sum();
        if !self.compound_uid_sets_broken && runs.len() > 1 && confirmed.len() < unique_total {
            let missing: Vec<u32> = runs
                .iter()
                .flatten()
                .copied()
                .filter(|uid| !confirmed.contains(uid))
                .collect();
            if !missing.is_empty() {
                let mut retried_any = false;
                for run in contiguous_uid_runs(&missing)? {
                    let (run_confirmed, run_seen) = self.store_flags_set(&run, flag, set).await?;
                    retried_any |= !run_confirmed.is_empty()
                        || (seen_uids.len() < unique_total && !run_seen.is_empty());
                    confirmed.extend(run_confirmed);
                }
                if retried_any {
                    self.compound_uid_sets_broken = true;
                }
            }
        }
        Ok(confirmed)
    }

    async fn store_flags_set(
        &mut self,
        uids: &[u32],
        flag: &str,
        set: bool,
    ) -> Result<(HashSet<u32>, HashSet<u32>), ImapError> {
        let set_str = nonempty_uid_set(uids)?;
        let command = format!(
            "UID STORE {set_str} {}FLAGS ({flag})",
            if set { "+" } else { "-" }
        );
        let mut by_uid: std::collections::HashMap<u32, Vec<String>> = self
            .checked_command(&command, |response, _| match response {
                Response::Fetch(_, attributes) => fetch_identity(attributes, uids),
                _ => Ok(None),
            })
            .await?
            .into_iter()
            .collect();
        let missing: Vec<u32> = uids
            .iter()
            .copied()
            .filter(|uid| !by_uid.contains_key(uid))
            .collect();
        if !missing.is_empty() {
            let query = format!("UID FETCH {} (UID FLAGS)", nonempty_uid_set(&missing)?);
            let fetched = self
                .checked_command(&query, |response, _| match response {
                    Response::Fetch(_, attributes) => fetch_identity(attributes, &missing),
                    _ => Ok(None),
                })
                .await?;
            by_uid.extend(fetched);
        }
        let seen_uids: HashSet<u32> = by_uid.keys().copied().collect();
        let confirmed = uids
            .iter()
            .copied()
            .filter(|uid| {
                by_uid.get(uid).is_some_and(|flags| {
                    flags.iter().any(|kept| kept.eq_ignore_ascii_case(flag)) == set
                })
            })
            .collect();
        Ok((confirmed, seen_uids))
    }

    pub(crate) async fn search_since(
        &mut self,
        date: NaiveDate,
        mut mailbox: MailboxInfo,
    ) -> Result<Vec<u32>, ImapError> {
        // Chrono's default %b is locale-independent English. No external input
        // may be interpolated into async-imap's unescaped SEARCH expression.
        let query = format!("UID SEARCH SINCE {}", date.format("%d-%b-%Y"));
        self.search(&query, Some(&mut mailbox), None, ImapSearchKind::Since)
            .await
    }

    pub(crate) async fn search_flagged(
        &mut self,
        mut mailbox: MailboxInfo,
    ) -> Result<Vec<u32>, ImapError> {
        self.search(
            "UID SEARCH FLAGGED",
            Some(&mut mailbox),
            None,
            ImapSearchKind::Flagged,
        )
        .await
    }

    pub(crate) async fn search_unseen(
        &mut self,
        mut mailbox: MailboxInfo,
    ) -> Result<Vec<u32>, ImapError> {
        self.search(
            "UID SEARCH UNSEEN",
            Some(&mut mailbox),
            None,
            ImapSearchKind::Unseen,
        )
        .await
    }

    pub(crate) async fn search_history(
        &mut self,
        since: Option<NaiveDate>,
        before: NaiveDate,
        mut mailbox: MailboxInfo,
    ) -> Result<Vec<u32>, ImapError> {
        let query = match since {
            Some(since) => format!(
                "UID SEARCH SINCE {} BEFORE {}",
                since.format("%d-%b-%Y"),
                before.format("%d-%b-%Y")
            ),
            None => format!("UID SEARCH BEFORE {}", before.format("%d-%b-%Y")),
        };
        self.search(&query, Some(&mut mailbox), None, ImapSearchKind::History)
            .await
    }

    pub(crate) async fn search_uids(
        &mut self,
        requested: &[u32],
        uid_validity: u32,
    ) -> Result<Vec<u32>, ImapError> {
        let runs = contiguous_uid_runs(requested)?;
        if self.compound_uid_sets_broken && runs.len() > 1 {
            let mut found = Vec::new();
            for run in &runs {
                let query = format!("UID SEARCH UID {}", uid_set(run));
                let mut mailbox = MailboxInfo {
                    uid_validity,
                    uid_next: None,
                    exists: None,
                    highest_modseq: None,
                };
                found.extend(
                    self.search(&query, Some(&mut mailbox), Some(run), ImapSearchKind::Uids)
                        .await?,
                );
            }
            found.sort_unstable();
            found.dedup();
            return Ok(found);
        }
        let query = format!("UID SEARCH UID {}", nonempty_uid_set(requested)?);
        let mut mailbox = MailboxInfo {
            uid_validity,
            uid_next: None,
            exists: None,
            highest_modseq: None,
        };
        self.search(
            &query,
            Some(&mut mailbox),
            Some(requested),
            ImapSearchKind::Uids,
        )
        .await
    }

    async fn search(
        &mut self,
        query: &str,
        mailbox: Option<&mut MailboxInfo>,
        requested: Option<&[u32]>,
        kind: ImapSearchKind,
    ) -> Result<Vec<u32>, ImapError> {
        // A selection confirmed empty marks a bare OK as an expected empty
        // result in diagnostics; other bare OKs are accepted below.
        let selected_empty = mailbox
            .as_ref()
            .and_then(|mailbox| mailbox.exists)
            .map(|count| count == 0);
        let selected_generation = mailbox.as_ref().map(|mailbox| mailbox.uid_validity);
        let mut exists_changed = false;
        let mut uid_validity_changed = false;
        let batches = self
            .checked_command(query, |response, _| {
                Ok(match response {
                    Response::MailboxData(MailboxDatum::Search(uids)) => Some(uids.clone()),
                    Response::MailboxData(MailboxDatum::Exists(count)) => {
                        exists_changed |= selected_empty == Some(true) && *count != 0;
                        None
                    }
                    Response::Data { outcome, .. } => {
                        if let Some(ResponseCode::UidValidity(value)) = outcome.code {
                            uid_validity_changed |=
                                selected_generation.is_some_and(|known| known != value);
                        }
                        None
                    }
                    _ => None,
                })
            })
            .await;
        if batches.is_ok()
            && let Some(ResponseCodeKind::UidValidity(value)) = self.completion
        {
            uid_validity_changed |= selected_generation.is_some_and(|known| known != value);
        }
        let emit = |outcome, matches| {
            if (outcome != ImapDiagnosticOutcome::Complete || kind == ImapSearchKind::Uids)
                && let Some((sink, context)) = &self.diagnostics
            {
                sink(DiagnosticEvent::ImapSearch {
                    context: *context,
                    kind,
                    outcome,
                    requested: requested.map(<[u32]>::len),
                    matches,
                    selected_empty,
                    exists_changed,
                    uid_validity_changed,
                    esearch_advertised: self.supports("ESEARCH"),
                    imap4rev2_advertised: self.supports("IMAP4rev2"),
                });
            }
        };
        let batches = batches.inspect_err(|error| emit(error.diagnostic_outcome(), 0))?;
        let confirmed_empty =
            selected_empty == Some(true) && !exists_changed && !uid_validity_changed;
        // The STATUS fallback can reuse this selection for a second SEARCH.
        if let Some(mailbox) = mailbox
            && selected_empty == Some(true)
            && (!confirmed_empty || batches.iter().any(|row| !row.is_empty()))
        {
            mailbox.exists = None;
        }
        // RFC 3501 requires an untagged SEARCH even for no matches, but some
        // servers (iCloud) send only the tagged OK then. Read that as no
        // matches unless the folder was replaced during the command, when
        // the reply may describe a different generation.
        if kind == ImapSearchKind::SentCopy
            && (uid_validity_changed || (batches.is_empty() && !confirmed_empty))
        {
            emit(ImapDiagnosticOutcome::MissingEnumeration, 0);
            return Err(ImapError::Protocol(
                "inconclusive APPEND identity search".into(),
            ));
        }
        if kind == ImapSearchKind::Uids && uid_validity_changed {
            emit(ImapDiagnosticOutcome::MissingEnumeration, 0);
            return Err(ImapError::Mailbox(
                "UIDVALIDITY changed during UID search".into(),
            ));
        }
        if batches.is_empty() && !confirmed_empty && uid_validity_changed {
            emit(ImapDiagnosticOutcome::MissingEnumeration, 0);
            return Err(ImapError::Mailbox(
                "SEARCH did not return enumeration data".into(),
            ));
        }
        let empty_without_data = batches.is_empty();
        let mut uids: Vec<_> = batches.into_iter().flatten().collect();
        validate_uids(&uids)
            .inspect_err(|_| emit(ImapDiagnosticOutcome::InvalidEnumeration, uids.len()))?;
        uids.sort_unstable();
        uids.dedup();
        if requested.is_some_and(|requested| uids.iter().any(|uid| !requested.contains(uid))) {
            emit(ImapDiagnosticOutcome::UnrequestedUids, uids.len());
            return Err(ImapError::Mailbox(
                "SEARCH returned unrequested UIDs".into(),
            ));
        }
        let outcome = if empty_without_data && confirmed_empty {
            ImapDiagnosticOutcome::EmptyFromSelection
        } else if empty_without_data {
            ImapDiagnosticOutcome::EmptyWithoutData
        } else {
            ImapDiagnosticOutcome::Complete
        };
        emit(outcome, uids.len());
        Ok(uids)
    }

    pub(crate) async fn fetch_headers(
        &mut self,
        uids: &[u32],
    ) -> Result<Vec<RemoteHeader>, ImapError> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        validate_uids(uids)?;
        if uids.len() > 200 {
            return Err(ImapError::Protocol("header batch exceeds 200 UIDs".into()));
        }
        let runs = contiguous_uid_runs(uids)?;
        let mut headers = if self.compound_uid_sets_broken && runs.len() > 1 {
            let mut out = Vec::new();
            for run in &runs {
                out.extend(self.fetch_headers_set(run).await?);
            }
            out
        } else {
            self.fetch_headers_set(uids).await?
        };
        let unique_total: usize = runs.iter().map(Vec::len).sum();
        if !self.compound_uid_sets_broken && runs.len() > 1 && headers.len() < unique_total {
            let got: HashSet<u32> = headers.iter().map(|header| header.uid).collect();
            let missing: Vec<u32> = runs
                .iter()
                .flatten()
                .copied()
                .filter(|uid| !got.contains(uid))
                .collect();
            if !missing.is_empty()
                && let Some(present) = self.search_existing_uids_quiet(&missing).await?
                && !present.is_empty()
            {
                self.compound_uid_sets_broken = true;
                for run in contiguous_uid_runs(&present)? {
                    headers.extend(self.fetch_headers_set(&run).await?);
                }
            }
        }
        // Reconciliation must never choose between conflicting identities for
        // one UID. Reject the complete batch before any caller can persist it.
        let mut seen = HashSet::with_capacity(headers.len());
        if headers.iter().any(|header| !seen.insert(header.uid)) {
            return Err(ImapError::Protocol("header response repeated a UID".into()));
        }
        Ok(headers)
    }

    async fn fetch_headers_set(&mut self, uids: &[u32]) -> Result<Vec<RemoteHeader>, ImapError> {
        let capability = self.identity_capability();
        let result = self.header_request(uids, capability).await;
        if capability.is_some()
            && let Err(error) = &result
            && self.disable_broken_identity(error)
            && error.session_usable()
        {
            return self.header_request(uids, None).await;
        }
        result
    }

    async fn header_request(
        &mut self,
        uids: &[u32],
        capability: Option<crate::mail::compatibility::IdentityCapability>,
    ) -> Result<Vec<RemoteHeader>, ImapError> {
        let attr = capability.map(identity::attribute).unwrap_or_default();
        // BODYSTRUCTURE is deliberately not requested: some servers (2925) write
        // Content-Disposition types as bare atoms, which the response parser
        // rejects, and one such message would fail every retry of its batch.
        // Attachments are inferred from CONTENT-TYPE / CONTENT-DISPOSITION.
        let mut fields =
            "DATE SUBJECT FROM TO CC REPLY-TO MESSAGE-ID CONTENT-TYPE CONTENT-DISPOSITION IN-REPLY-TO REFERENCES LIST-UNSUBSCRIBE LIST-UNSUBSCRIBE-POST LIST-ID PRECEDENCE AUTO-SUBMITTED X-AUTO-RESPONSE-SUPPRESS"
                .to_owned();
        for field in self.compatibility.extra_header_fields() {
            fields.push(' ');
            fields.push_str(field);
        }
        let query = format!(
            "UID FETCH {} (UID FLAGS INTERNALDATE RFC822.SIZE{attr} BODY.PEEK[HEADER.FIELDS ({fields})])",
            uid_set(uids)
        );
        self.checked_command(&query, |response, _| {
            let Response::Fetch(_, attributes) = response else {
                return Ok(None);
            };
            if flags_notification(attributes) {
                // Even a requested UID can receive an unsolicited flags-only
                // update. The driver verifies that all requested headers arrive.
                return Ok(None);
            }
            let Some((uid, flags)) = fetch_identity(attributes, uids)? else {
                return Ok(None);
            };
            let mut result = RemoteHeader {
                provider_identity: capability.and_then(|cap| identity::extract(cap, attributes)),
                uid,
                flags,
                internal_date: None,
                size: None,
                header: Vec::new(),
            };
            let mut found_header = false;
            for attribute in attributes {
                match attribute {
                    AttributeValue::InternalDate(value) => {
                        result.internal_date =
                            DateTime::parse_from_str(value, "%d-%b-%Y %H:%M:%S %z").ok();
                    }
                    AttributeValue::Rfc822Size(value) => result.size = Some(*value),
                    AttributeValue::BodySection {
                        section: Some(SectionPath::Full(MessageSection::Header)),
                        data: Some(value),
                        ..
                    } => {
                        result.header = value.to_vec();
                        found_header = true;
                    }
                    _ => {}
                }
            }
            if !found_header {
                return Err(ImapError::Protocol(
                    "header response did not contain header data".into(),
                ));
            }
            Ok(Some(result))
        })
        .await
    }

    pub(crate) async fn fetch_flags(
        &mut self,
        uids: &[u32],
    ) -> Result<Vec<(u32, Vec<String>)>, ImapError> {
        self.fetch_flags_with_phase(uids, ImapFlagsPhase::Initial)
            .await
    }

    pub(crate) async fn retry_flags(
        &mut self,
        uids: &[u32],
    ) -> Result<Vec<(u32, Vec<String>)>, ImapError> {
        self.fetch_flags_with_phase(uids, ImapFlagsPhase::Retry)
            .await
    }

    async fn fetch_flags_set(
        &mut self,
        subset: &[u32],
    ) -> Result<Vec<(u32, Vec<String>)>, ImapError> {
        let query = format!("UID FETCH {} (UID FLAGS)", uid_set(subset));
        self.checked_command(&query, |response, _| match response {
            Response::Fetch(_, attributes) => fetch_identity(attributes, subset),
            _ => Ok(None),
        })
        .await
    }

    async fn fetch_flags_runs(
        &mut self,
        runs: &[Vec<u32>],
    ) -> Result<Vec<(u32, Vec<String>)>, ImapError> {
        let mut out = Vec::new();
        for run in runs {
            out.extend(self.fetch_flags_set(run).await?);
        }
        Ok(out)
    }

    async fn fetch_flags_with_phase(
        &mut self,
        uids: &[u32],
        phase: ImapFlagsPhase,
    ) -> Result<Vec<(u32, Vec<String>)>, ImapError> {
        validate_uids(uids)?;
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let mut flags = Vec::new();
        for chunk in uids.chunks(500) {
            let runs = contiguous_uid_runs(chunk)?;
            let mut fetched = if self.compound_uid_sets_broken && runs.len() > 1 {
                self.fetch_flags_runs(&runs).await
            } else {
                self.fetch_flags_set(chunk).await
            };
            let unique_total: usize = runs.iter().map(Vec::len).sum();
            if phase == ImapFlagsPhase::Retry
                && !self.compound_uid_sets_broken
                && runs.len() > 1
                && let Ok(rows) = &fetched
            {
                let got: HashSet<u32> = rows.iter().map(|(uid, _)| *uid).collect();
                if got.len() < unique_total {
                    let missing: Vec<u32> = runs
                        .iter()
                        .flatten()
                        .copied()
                        .filter(|uid| !got.contains(uid))
                        .collect();
                    if !missing.is_empty() {
                        let missing_runs = contiguous_uid_runs(&missing)?;
                        match self.fetch_flags_runs(&missing_runs).await {
                            Ok(retried) if !retried.is_empty() => {
                                self.compound_uid_sets_broken = true;
                                if let Ok(existing) = &mut fetched {
                                    existing.extend(retried);
                                }
                            }
                            Ok(_) => {}
                            Err(error) => fetched = Err(error),
                        }
                    }
                }
            }
            if let Some((sink, context)) = &self.diagnostics {
                let (outcome, returned) = match &fetched {
                    Ok(flags) => {
                        let returned = flags
                            .iter()
                            .map(|(uid, _)| uid)
                            .collect::<HashSet<_>>()
                            .len();
                        let outcome = if returned == unique_total {
                            ImapDiagnosticOutcome::Complete
                        } else {
                            ImapDiagnosticOutcome::Incomplete
                        };
                        (outcome, returned)
                    }
                    Err(error) => (error.diagnostic_outcome(), 0),
                };
                if outcome != ImapDiagnosticOutcome::Complete || phase == ImapFlagsPhase::Retry {
                    sink(DiagnosticEvent::ImapFlags {
                        context: *context,
                        phase,
                        outcome,
                        requested: unique_total,
                        returned,
                    });
                }
            }
            flags.extend(fetched?);
        }
        Ok(flags)
    }

    /// The library's FETCH, SEARCH and LIST collectors ignore tagged NO/BAD;
    /// STATUS and EXAMINE also accept EOF after partial data. Retain completion
    /// status ourselves so no partial response can look like a full snapshot.
    async fn checked_command<T>(
        &mut self,
        command: &str,
        collect: impl FnMut(&Response<'_>, &[u8]) -> Result<Option<T>, ImapError>,
    ) -> Result<Vec<T>, ImapError> {
        self.command_with_receipts(command, collect, |_| {}).await
    }

    async fn command_with_receipts<T>(
        &mut self,
        command: &str,
        mut collect: impl FnMut(&Response<'_>, &[u8]) -> Result<Option<T>, ImapError>,
        mut on_copy: impl FnMut(Option<&CopyUid>),
    ) -> Result<Vec<T>, ImapError> {
        self.copy_uid = None;
        let result = step(async {
            let tag = self.inner.run_command(command).await?;
            let mut results = Vec::new();
            let mut collection_failed = false;
            let mut budget = body::Budget::default();
            loop {
                let (frame, parsed, library);
                let (raw, response): (&[u8], &Response<'_>) = if command == "CAPABILITY"
                    || (self.body_guard.is_some() && command.starts_with("UID SEARCH "))
                {
                    // At login and on a dedicated copy session the receive gate stops
                    // at frame boundaries. Decode rev2-only CAPABILITY and ESEARCH
                    // here, since imap-proto only understands rev1.
                    frame = body::read_response(
                        &mut tokio::io::BufReader::new(self.inner.get_mut()),
                        &mut budget,
                        body::Limits::default(),
                    )
                    .await?;
                    parsed = esearch::parse_response(&frame, &tag)?;
                    (&frame, &parsed)
                } else {
                    library = self
                        .inner
                        .read_response()
                        .await
                        .map_err(|error| read_failure(command, &error))?
                        .ok_or_else(|| {
                            ImapError::Net(NetError::Connect(
                                CONNECTION_CLOSED_BEFORE_COMPLETION.into(),
                            ))
                        })?;
                    (library.borrow_owner(), library.parsed())
                };
                if policy::response(response) {
                    return Err(ImapError::ProviderPolicy);
                }
                match response {
                    Response::Done {
                        tag: response_tag,
                        status,
                        outcome,
                    } if response_tag == &tag => {
                        if let Some(ResponseCode::CopyUid(validity, source, destination)) =
                            &outcome.code
                        {
                            self.copy_uid = CopyUid::parse(*validity, source, destination);
                            on_copy(self.copy_uid.as_ref());
                        }
                        self.completion = Some(match outcome.code {
                            Some(ResponseCode::ReadOnly) => ResponseCodeKind::ReadOnly,
                            Some(ResponseCode::ReadWrite) => ResponseCodeKind::ReadWrite,
                            Some(ResponseCode::UidValidity(value)) => {
                                ResponseCodeKind::UidValidity(value)
                            }
                            _ => ResponseCodeKind::Other,
                        });
                        return match status {
                            Status::Ok if collection_failed => Err(ImapError::Mailbox(
                                "command returned invalid mailbox data".into(),
                            )),
                            Status::Ok => {
                                // A clean completion ends any earlier rejection
                                // or failure attribution.
                                self.last_rejected_command = None;
                                self.last_failed_command = None;
                                Ok(results)
                            }
                            Status::No | Status::Bad => {
                                self.last_rejected_command = command_verb(command);
                                if *status == Status::No && response_has_code(raw, b"ALREADYEXISTS")
                                {
                                    Err(ImapError::AlreadyExists)
                                } else {
                                    Err(ImapError::Rejected)
                                }
                            }
                            _ => Err(ImapError::Protocol("unexpected completion status".into())),
                        };
                    }
                    Response::Data {
                        status: Status::Bye,
                        ..
                    } => {
                        return Err(ImapError::Net(NetError::Connect(
                            CONNECTION_CLOSED_BEFORE_COMPLETION.into(),
                        )));
                    }
                    Response::Done { .. } => {
                        return Err(ImapError::Protocol(
                            "unexpected command completion tag".into(),
                        ));
                    }
                    response => {
                        // RFC 6851 sends a MOVE's COPYUID in an untagged OK.
                        if let Response::Data {
                            status: Status::Ok,
                            outcome,
                        } = response
                            && let Some(ResponseCode::CopyUid(validity, source, destination)) =
                                &outcome.code
                        {
                            self.copy_uid = CopyUid::parse(*validity, source, destination);
                            on_copy(self.copy_uid.as_ref());
                        }
                        // Drain to the tagged completion even if one parsed row is
                        // invalid, so a healthy connection can serve later folders.
                        match collect(response, raw) {
                            Ok(Some(result)) => results.push(result),
                            Ok(None) => {}
                            Err(_) => collection_failed = true,
                        }
                    }
                }
            }
        })
        .await;
        if result.is_err() {
            // Name the operation that failed so a folder failure can be
            // attributed without forwarding any server text.
            self.last_failed_command = command_verb(command);
        }
        match &self.body_guard {
            Some(guard) => guard.check(result),
            None => result,
        }
    }

    pub(crate) async fn logout(mut self) -> Result<(), ImapError> {
        step(self.inner.logout()).await
    }
}

/// imap-proto 0.17 retains escapes in quoted strings. Its borrowed mailbox
/// slice still points into the parsed response, so identify quoted versus
/// literal representation without reparsing IMAP or altering literal bytes.
fn mailbox_text(name: &str, response: &[u8]) -> String {
    let offset = (name.as_ptr() as usize).checked_sub(response.as_ptr() as usize);
    let quoted = offset.is_some_and(|offset| {
        offset > 0
            && response.get(offset - 1) == Some(&b'"')
            && response.get(offset + name.len()) == Some(&b'"')
    });
    if !quoted {
        return name.to_owned();
    }
    let mut chars = name.chars();
    let mut decoded = String::with_capacity(name.len());
    while let Some(character) = chars.next() {
        if character == '\\' {
            if let Some(escaped) = chars.next() {
                decoded.push(escaped);
            }
        } else {
            decoded.push(character);
        }
    }
    decoded
}

fn response_has_code(raw: &[u8], code: &[u8]) -> bool {
    let Some(open) = raw.iter().position(|&b| b == b'[') else {
        return false;
    };
    let rest = &raw[open + 1..];
    if rest.len() <= code.len() {
        return false;
    }
    rest[..code.len()].eq_ignore_ascii_case(code)
        && matches!(rest.get(code.len()), Some(b']' | b' '))
}

/// Splits a UID slice into chunks that stay within RFC 2683's command-line
/// length budget (`<= 100` UIDs and `<= 800` ASCII bytes per command).
pub(crate) fn uid_chunks(uids: &[u32]) -> Vec<&[u32]> {
    const MAX_UIDS: usize = 100;
    const MAX_BYTES: usize = 800;
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut bytes = 0usize;
    for (index, uid) in uids.iter().enumerate() {
        let digits = uid.to_string().len();
        let separator = usize::from(index > start);
        if index > start && (index - start >= MAX_UIDS || bytes + digits + separator > MAX_BYTES) {
            chunks.push(&uids[start..index]);
            start = index;
            bytes = digits;
        } else {
            bytes += digits + separator;
        }
    }
    if start < uids.len() {
        chunks.push(&uids[start..]);
    }
    chunks
}

/// Whether a mailbox name can travel as a single atom. A name with a space or
/// another special character comes back either quoted (readable) or bare
/// (unreadable, because the bare name and the attribute list that follows it
/// cannot be told apart), and which one it is depends on the server.
pub(crate) fn atom_safe_mailbox(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| !(byte <= 0x20 || byte == 0x7f || b"(){%*\"\\]".contains(&byte)))
}

fn quoted_mailbox(name: &str) -> Result<String, ImapError> {
    if name.contains(['\r', '\n', '\0']) {
        return Err(ImapError::Protocol("invalid mailbox name".into()));
    }
    Ok(format!(
        "\"{}\"",
        name.replace('\\', "\\\\").replace('\"', "\\\"")
    ))
}

fn fetch_identity(
    attributes: &[AttributeValue<'_>],
    requested: &[u32],
) -> Result<Option<(u32, Vec<String>)>, ImapError> {
    let uid = attributes.iter().find_map(|attribute| match attribute {
        AttributeValue::Uid(uid) => Some(*uid),
        _ => None,
    });
    let uid = match uid {
        Some(uid) if requested.contains(&uid) => uid,
        Some(_) => return Ok(None),
        None if flags_notification(attributes) => return Ok(None),
        None => {
            return Err(ImapError::Protocol(
                "FETCH response did not contain a requested UID".into(),
            ));
        }
    };
    let flags = attributes
        .iter()
        .find_map(|attribute| match attribute {
            AttributeValue::Flags(flags) => Some(
                flags
                    .iter()
                    .map(|flag| flag_name(Flag::from(flag.as_ref())))
                    .collect(),
            ),
            _ => None,
        })
        .ok_or_else(|| ImapError::Protocol("FETCH response did not contain flags".into()))?;
    Ok(Some((uid, flags)))
}

fn flags_notification(attributes: &[AttributeValue<'_>]) -> bool {
    attributes
        .iter()
        .any(|attribute| matches!(attribute, AttributeValue::Flags(_)))
        && attributes.iter().all(|attribute| {
            matches!(
                attribute,
                AttributeValue::Uid(_) | AttributeValue::Flags(_) | AttributeValue::ModSeq(_)
            )
        })
}

fn validate_uids(uids: &[u32]) -> Result<(), ImapError> {
    if uids.contains(&0) {
        Err(ImapError::Protocol("UID must be nonzero".into()))
    } else {
        Ok(())
    }
}

fn merge_copy_uids(results: Vec<Option<CopyUid>>) -> Option<CopyUid> {
    let mut uid_validity: Option<u32> = None;
    let mut pairs = Vec::new();
    for item in results.into_iter().flatten() {
        if item.pairs.is_empty() {
            continue;
        }
        match uid_validity {
            None => uid_validity = Some(item.uid_validity),
            Some(existing) if existing != item.uid_validity => return None,
            Some(_) => {}
        }
        pairs.extend(item.pairs);
    }
    uid_validity.map(|uid_validity| CopyUid {
        uid_validity,
        pairs,
    })
}

/// Sorts, deduplicates, validates nonzero UIDs, and groups them into maximal
/// gap-free contiguous runs (`prev + 1 == next`). Each run formats via
/// [`uid_set`] without commas or internal gaps.
pub(crate) fn contiguous_uid_runs(uids: &[u32]) -> Result<Vec<Vec<u32>>, ImapError> {
    validate_uids(uids)?;
    if uids.is_empty() {
        return Err(ImapError::Protocol("no UIDs given".into()));
    }
    let mut sorted = uids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut runs: Vec<Vec<u32>> = Vec::new();
    for uid in sorted {
        if let Some(last_run) = runs.last_mut()
            && last_run.last().and_then(|prev| prev.checked_add(1)) == Some(uid)
        {
            last_run.push(uid);
        } else {
            runs.push(vec![uid]);
        }
    }
    Ok(runs)
}

fn nonempty_uid_set(uids: &[u32]) -> Result<String, ImapError> {
    validate_uids(uids)?;
    if uids.is_empty() {
        return Err(ImapError::Protocol("no UIDs given".into()));
    }
    Ok(uid_set(uids))
}

fn uid_set(uids: &[u32]) -> String {
    let mut uids = uids.to_vec();
    uids.sort_unstable();
    uids.dedup();
    let mut ranges = Vec::new();
    let mut remaining = uids.as_slice();
    while let Some((&start, tail)) = remaining.split_first() {
        let mut end = start;
        remaining = tail;
        while let Some((&next, tail)) = remaining.split_first() {
            if end.checked_add(1) != Some(next) {
                break;
            }
            end = next;
            remaining = tail;
        }
        ranges.push(if start == end {
            start.to_string()
        } else {
            format!("{start}:{end}")
        });
    }
    ranges.join(",")
}

fn flag_name(flag: Flag<'_>) -> String {
    match flag {
        Flag::Seen => "\\Seen".into(),
        Flag::Answered => "\\Answered".into(),
        Flag::Flagged => "\\Flagged".into(),
        Flag::Deleted => "\\Deleted".into(),
        Flag::Draft => "\\Draft".into(),
        Flag::Recent => "\\Recent".into(),
        Flag::MayCreate => "\\*".into(),
        Flag::Custom(value) => {
            // async-imap recognizes system flags case-sensitively. Normalize
            // noncanonical spellings while preserving all custom keywords.
            [
                "\\Seen",
                "\\Answered",
                "\\Flagged",
                "\\Deleted",
                "\\Draft",
                "\\Recent",
            ]
            .into_iter()
            .find(|flag| flag.eq_ignore_ascii_case(&value))
            .map_or_else(|| value.into_owned(), str::to_owned)
        }
    }
}

fn attribute_name(attribute: &NameAttribute<'_>) -> String {
    match attribute {
        NameAttribute::NoInferiors => "\\Noinferiors".into(),
        NameAttribute::NoSelect => "\\Noselect".into(),
        NameAttribute::Marked => "\\Marked".into(),
        NameAttribute::Unmarked => "\\Unmarked".into(),
        NameAttribute::All => "\\All".into(),
        NameAttribute::Archive => "\\Archive".into(),
        NameAttribute::Drafts => "\\Drafts".into(),
        NameAttribute::Flagged => "\\Flagged".into(),
        NameAttribute::Junk => "\\Junk".into(),
        NameAttribute::Sent => "\\Sent".into(),
        NameAttribute::Trash => "\\Trash".into(),
        NameAttribute::Extension(name) => name.to_string(),
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
pub(crate) use tests::test_scripted_session;

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

    use super::*;

    const UNKNOWN_MAILBOX: MailboxInfo = MailboxInfo {
        uid_validity: 9,
        uid_next: None,
        exists: None,
        highest_modseq: None,
    };

    #[test]
    fn a_mailbox_name_is_atom_safe_only_without_spaces_or_specials() {
        for name in [
            "INBOX",
            "Archive",
            "&XfJT0ZAB-",
            "&V4NXPnux-",
            "Drafts",
            "收件箱",
        ] {
            assert!(atom_safe_mailbox(name), "{name}");
        }
        for name in [
            "Deleted Messages",
            "East \"team\"",
            "a(b)",
            "a{b}",
            "",
            "a b",
        ] {
            assert!(!atom_safe_mailbox(name), "{name}");
        }
    }

    #[test]
    fn read_failures_name_the_command_and_cause_without_server_text() {
        use std::io::{Error as IoError, ErrorKind};
        let secret = "SUBJECT leaked-secret";

        let ImapError::Protocol(text) = read_failure(
            "UID FETCH 1:5 (UID FLAGS)",
            &IoError::other(format!("Error(..) during parsing of {secret}")),
        ) else {
            panic!("not a protocol error");
        };
        assert_eq!(text, "UID FETCH: server response could not be parsed");
        assert!(!text.contains("leaked-secret"));

        for (error, expected) in [
            (
                IoError::new(ErrorKind::UnexpectedEof, secret),
                "UID FETCH: connection ended in the middle of a response",
            ),
            (
                IoError::new(ErrorKind::ConnectionReset, secret),
                "UID FETCH: connection was reset by the server or network",
            ),
            (
                IoError::new(ErrorKind::NotConnected, secret),
                "UID FETCH: network error while reading response",
            ),
        ] {
            let ImapError::Net(NetError::Connect(text)) =
                read_failure("UID FETCH 1:5 (UID FLAGS)", &error)
            else {
                panic!("not a network connect error");
            };
            assert_eq!(text, expected);
            assert!(!text.contains("leaked-secret"));
        }

        assert_eq!(
            read_failure(
                "UID FETCH 1:5 (UID FLAGS)",
                &IoError::new(ErrorKind::TimedOut, secret),
            ),
            ImapError::Timeout
        );

        let ImapError::Net(NetError::Connect(text)) = read_failure(
            "STATUS \"Inbox\" (MESSAGES)",
            &IoError::new(ErrorKind::BrokenPipe, "x"),
        ) else {
            panic!("not a network connect error");
        };
        assert_eq!(
            text,
            "STATUS: connection was reset by the server or network"
        );
    }

    #[test]
    fn mailbox_proof_separates_a_refused_login_from_network_failures() {
        use crate::auth::OAuthError;
        for error in [
            ImapError::SignInRequired,
            ImapError::OAuthRejected,
            ImapError::Authentication("x".into()),
            ImapError::ProviderPolicy,
        ] {
            assert_eq!(proof_error(error), OAuthError::MailboxRefused);
        }
        for (error, expected) in [
            (
                ImapError::Net(NetError::Proxy("x".into())),
                OAuthError::Proxy,
            ),
            (ImapError::Net(NetError::Tls("x".into())), OAuthError::Tls),
            (ImapError::Net(NetError::Timeout), OAuthError::Timeout),
            (ImapError::Timeout, OAuthError::Timeout),
            (
                ImapError::Net(NetError::Connect("x".into())),
                OAuthError::Network,
            ),
            (login_disconnected(), OAuthError::Network),
            (ImapError::ServerBusy, OAuthError::ServerUnavailable),
            (
                ImapError::Protocol("x".into()),
                OAuthError::ServerUnavailable,
            ),
        ] {
            assert_eq!(proof_error(error), expected);
        }
    }

    #[tokio::test]
    async fn mailbox_proof_retries_once_when_the_server_wavers() {
        use crate::auth::OAuthError;
        use std::sync::atomic::{AtomicUsize, Ordering};

        for first in [
            ImapError::Protocol("OAuth authentication exchange failed".into()),
            ImapError::ServerBusy,
            login_disconnected(),
            ImapError::OAuthRejected,
        ] {
            let attempts = AtomicUsize::new(0);
            let result = run_mailbox_proof(|| {
                let n = attempts.fetch_add(1, Ordering::SeqCst);
                let first = first.clone();
                async move { if n == 0 { Err(first) } else { Ok(()) } }
            })
            .await;
            assert_eq!(result, Ok(()));
            assert_eq!(attempts.load(Ordering::SeqCst), 2);
        }

        let attempts = AtomicUsize::new(0);
        let repeated = run_mailbox_proof(|| {
            attempts.fetch_add(1, Ordering::SeqCst);
            async { Err::<(), _>(ImapError::OAuthRejected) }
        })
        .await;
        assert_eq!(repeated, Err(OAuthError::MailboxRefused));
        assert_eq!(attempts.load(Ordering::SeqCst), 2);

        for (error, expected) in [
            (
                ImapError::Net(NetError::Proxy("proxy refused".into())),
                OAuthError::Proxy,
            ),
            (
                ImapError::Net(NetError::Connect("connection refused".into())),
                OAuthError::Network,
            ),
            (ImapError::Timeout, OAuthError::Timeout),
            (ImapError::ProviderPolicy, OAuthError::MailboxRefused),
        ] {
            let attempts = AtomicUsize::new(0);
            let result = run_mailbox_proof(|| {
                attempts.fetch_add(1, Ordering::SeqCst);
                let error = error.clone();
                async move { Err::<(), _>(error) }
            })
            .await;
            assert_eq!(result, Err(expected));
            assert_eq!(attempts.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn xoauth2_challenge_handshake_completes_success_and_failure() {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;
        for rejected in [false, true] {
            let (client, server) = tokio::io::duplex(4096);
            let mut login = login();
            login.credential =
                ProtocolCredential::OAuth2(SecretValue::new("oauth-test-token".into()));
            let username = login.username.clone();
            let peer = tokio::spawn(async move {
                let mut server = BufReader::new(server);
                server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
                let mut line = String::new();
                server.read_line(&mut line).await.unwrap();
                let (tag, command) = line.trim_end().split_once(' ').unwrap();
                let tag = tag.to_owned();
                assert_eq!(command, "AUTHENTICATE XOAUTH2");
                server.get_mut().write_all(b"+\r\n").await.unwrap();
                line.clear();
                server.read_line(&mut line).await.unwrap();
                assert_eq!(
                    STANDARD.decode(line.trim_end()).unwrap(),
                    format!("user={username}\x01auth=Bearer oauth-test-token\x01\x01").as_bytes()
                );
                if rejected {
                    server
                        .get_mut()
                        .write_all(b"+ eyJzdGF0dXMiOiI0MDEifQ==\r\n")
                        .await
                        .unwrap();
                    line.clear();
                    server.read_line(&mut line).await.unwrap();
                    assert_eq!(line, "\r\n");
                    server
                        .get_mut()
                        .write_all(format!("{tag} NO oauth-test-token echoed\r\n").as_bytes())
                        .await
                        .unwrap();
                } else {
                    server
                        .get_mut()
                        .write_all(format!("{tag} OK authenticated\r\n").as_bytes())
                        .await
                        .unwrap();
                    line.clear();
                    server.read_line(&mut line).await.unwrap();
                    let (tag, command) = line.trim_end().split_once(' ').unwrap();
                    assert_eq!(command, "CAPABILITY");
                    server
                        .get_mut()
                        .write_all(
                            format!("* CAPABILITY IMAP4rev1\r\n{tag} OK done\r\n").as_bytes(),
                        )
                        .await
                        .unwrap();
                }
            });
            let result = test_session(Box::new(client), &login).await;
            assert_eq!(result.is_err(), rejected);
            if let Err(error) = result {
                assert!(!format!("{error:?}").contains("oauth-test-token"));
            }
            peer.await.unwrap();
        }
    }

    #[tokio::test]
    async fn xoauth2_tells_malformed_challenges_from_disconnects() {
        for reply in [Some("+ oauth-test-token-invalid-base64!\r\n"), None] {
            let (client, server) = tokio::io::duplex(4096);
            let mut login = login();
            login.credential =
                ProtocolCredential::OAuth2(SecretValue::new("oauth-test-token".into()));
            let peer = tokio::spawn(async move {
                let mut server = BufReader::new(server);
                server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
                let mut line = String::new();
                server.read_line(&mut line).await.unwrap();
                assert!(line.contains("AUTHENTICATE XOAUTH2"));
                if let Some(reply) = reply {
                    server.get_mut().write_all(reply.as_bytes()).await.unwrap();
                }
            });
            let error = match test_session(Box::new(client), &login).await {
                Ok(_) => panic!("unexpected authentication success"),
                Err(error) => error,
            };
            if reply.is_some() {
                assert!(matches!(error, ImapError::Protocol(_)), "{error:?}");
            } else {
                assert_eq!(error, login_disconnected());
            }
            assert!(!format!("{error:?}").contains("oauth-test-token"));
            peer.await.unwrap();
        }
    }

    #[tokio::test]
    async fn xoauth2_transient_codes_are_busy_and_generic_refusals_become_oauth_rejected() {
        for (reply, busy) in [
            ("{tag} NO [UNAVAILABLE] secret-marker try again\r\n", true),
            ("{tag} NO [SERVERBUG] secret-marker bug\r\n", true),
            ("{tag} NO [INUSE] secret-marker busy\r\n", true),
            (
                "{tag} NO [ALERT] Temporary system problem. Try again later. secret-marker\r\n",
                true,
            ),
            (
                "{tag} NO [ALERT] Account exceeded command or bandwidth limits. secret-marker\r\n",
                true,
            ),
            (
                "{tag} BAD User is authenticated but not connected. secret-marker\r\n",
                false,
            ),
            ("{tag} NO AUTHENTICATE failed. secret-marker\r\n", false),
        ] {
            let (client, server) = tokio::io::duplex(4096);
            let mut login = login();
            login.credential =
                ProtocolCredential::OAuth2(SecretValue::new("oauth-test-token".into()));
            let peer = tokio::spawn(async move {
                let mut server = BufReader::new(server);
                server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
                let mut line = String::new();
                server.read_line(&mut line).await.unwrap();
                let tag = line.split_whitespace().next().unwrap().to_owned();
                server.get_mut().write_all(b"+\r\n").await.unwrap();
                line.clear();
                server.read_line(&mut line).await.unwrap();
                server
                    .get_mut()
                    .write_all(reply.replace("{tag}", &tag).as_bytes())
                    .await
                    .unwrap();
            });
            let error = match test_session(Box::new(client), &login).await {
                Ok(_) => panic!("unexpected authentication success"),
                Err(error) => error,
            };
            if busy {
                assert_eq!(error, ImapError::ServerBusy);
            } else {
                assert_eq!(error, ImapError::OAuthRejected);
            }
            assert!(!format!("{error:?}").contains("secret-marker"));
            peer.await.unwrap();
        }
    }

    fn login() -> ImapLogin {
        ImapLogin {
            host: "imap.example.com".into(),
            port: 993,
            tls: TlsMode::Implicit,
            username: "lin@example.com".into(),
            credential: crate::imap::ProtocolCredential::Password(SecretValue::new(
                "app \"pass\"".into(),
            )),
            trusted_certificate: None,
        }
    }

    /// Plays the server side of a session: for each expected command prefix,
    /// checks the client line and answers with `reply`, where `{tag}` is the
    /// client's tag.
    async fn serve(server: DuplexStream, script: Vec<(String, String)>) {
        let mut server = BufReader::new(server);
        server
            .get_mut()
            .write_all(b"* OK IMAP4rev1 ready\r\n")
            .await
            .unwrap();
        for (expected, reply) in script {
            let mut line = String::new();
            server.read_line(&mut line).await.unwrap();
            let (tag, command) = line.trim_end().split_once(' ').unwrap();
            assert!(
                command.starts_with(&expected),
                "expected {expected:?}, got {command:?}"
            );
            assert!(!command.starts_with("SELECT"));
            assert!(!command.starts_with("STORE") && !command.starts_with("UID STORE"));
            assert!(!command.contains("BODY["));
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
    }

    /// Like `serve`, for the write-back connection only. It allows SELECT and
    /// STORE, which `serve` forbids for every read-only sync test: the guarantee
    /// that header sync never writes stays enforced by all of those tests.
    async fn serve_writable(server: DuplexStream, script: Vec<(String, String)>) {
        let mut server = BufReader::new(server);
        server
            .get_mut()
            .write_all(b"* OK IMAP4rev1 ready\r\n")
            .await
            .unwrap();
        for (expected, reply) in script {
            let mut line = String::new();
            server.read_line(&mut line).await.unwrap();
            let (tag, command) = line.trim_end().split_once(' ').unwrap();
            assert!(
                command.starts_with(&expected),
                "expected {expected:?}, got {command:?}"
            );
            // A bare EXPUNGE would also remove what other clients marked
            // \Deleted; MailX may only expunge UIDs a test explicitly expects.
            assert!(!command.starts_with("EXPUNGE"));
            assert!(!command.starts_with("UID EXPUNGE") || expected.starts_with("UID EXPUNGE"));
            assert!(!command.contains("BODY["));
            server
                .get_mut()
                .write_all(reply.replace("{tag}", tag).as_bytes())
                .await
                .unwrap();
        }
    }

    pub(super) async fn writable_session(
        commands: Vec<(String, String)>,
    ) -> (Session, tokio::task::JoinHandle<()>) {
        writable_session_with("IMAP4rev1", commands).await
    }

    pub(super) async fn writable_session_with(
        capabilities: &str,
        commands: Vec<(String, String)>,
    ) -> (Session, tokio::task::JoinHandle<()>) {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let mut script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                format!("* CAPABILITY {capabilities}\r\n{{tag}} OK\r\n"),
            ),
        ];
        script.extend(commands);
        let server = tokio::spawn(serve_writable(server, script));
        let session = test_session(Box::new(client), &login()).await.unwrap();
        (session, server)
    }

    async fn run(
        script: Vec<(&'static str, &'static str)>,
    ) -> Result<Vec<RemoteFolder>, ImapError> {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let server = tokio::spawn(serve(
            server,
            script
                .into_iter()
                .map(|(a, b)| (a.into(), b.into()))
                .collect(),
        ));
        let result = async {
            let mut session = test_session(Box::new(client), &login()).await?;
            let folders = session.mail_folders().await?;
            let _ = session.logout().await;
            Ok(folders)
        }
        .await;
        server.await.unwrap();
        result
    }

    #[tokio::test]
    async fn lists_folders_without_coupling_discovery_to_status() {
        let folders = run(vec![
            (
                r#"LOGIN "lin@example.com" "app \"pass\"""#,
                "{tag} OK LOGIN completed\r\n",
            ),
            (
                "CAPABILITY",
                "* CAPABILITY IMAP4rev1 ID SPECIAL-USE\r\n{tag} OK done\r\n",
            ),
            (
                "ID (\"name\" \"MailX\"",
                "* ID NIL\r\n{tag} OK ID completed\r\n",
            ),
            (
                "LIST \"\" *",
                "* LIST (\\HasNoChildren) \"/\" INBOX\r\n\
                 * LIST (\\HasNoChildren \\Sent) \"/\" \"&XfJT0ZAB-\"\r\n\
                 * LIST (\\Noselect \\HasChildren) \"/\" \"Clients\"\r\n\
                 * LIST (\\HasNoChildren) \"/\" \"Clients/East\"\r\n\
                 {tag} OK LIST completed\r\n",
            ),
            ("LOGOUT", "* BYE\r\n{tag} OK LOGOUT completed\r\n"),
        ])
        .await
        .unwrap();

        let names: Vec<_> = folders.iter().map(|folder| folder.name.as_str()).collect();
        assert_eq!(names, ["INBOX", "&XfJT0ZAB-", "Clients", "Clients/East"]);
        assert!(folders.iter().all(|folder| folder.status.is_none()));
        assert!(
            folders[1]
                .attributes
                .iter()
                .any(|attribute| attribute == "\\Sent")
        );
        assert_eq!(
            folders[2].status, None,
            "\\Noselect folders are not queried"
        );
        assert_eq!(folders[3].delimiter.as_deref(), Some("/"));
    }

    #[tokio::test]
    async fn provider_policy_is_redacted_at_login_capability_id_and_directory_boundaries() {
        let login = ("LOGIN", "{tag} OK\r\n");
        let caps = ("CAPABILITY", "* CAPABILITY IMAP4rev1 ID\r\n{tag} OK\r\n");
        let policy =
            "{tag} NO Unsafe Login. Please contact kefu@188.com for help private-marker\r\n";
        for script in [
            vec![("LOGIN", policy)],
            vec![(
                "LOGIN",
                "* BYE Unsafe Login. Please contact kefu@188.com for help private-marker\r\n",
            )],
            vec![login, ("CAPABILITY", policy)],
            vec![login, caps, ("ID", policy)],
            vec![login, caps, ("ID", "{tag} OK\r\n"), ("LIST", policy)],
        ] {
            let error = run(script).await.unwrap_err();
            assert_eq!(error, ImapError::ProviderPolicy);
            assert!(!format!("{error:?} {error}").contains("private-marker"));
            assert!(!format!("{error:?} {error}").contains("kefu"));
        }
        let (mut session, server) = header_session(vec![("NOOP".into(), policy.into())]).await;
        assert_eq!(session.verify_noop().await, Err(ImapError::ProviderPolicy));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn unknown_rejections_and_positive_text_do_not_become_provider_policy() {
        let unknown = "{tag} NO Unsafe Login may mean something else private-marker\r\n";
        assert!(matches!(
            run(vec![("LOGIN", unknown)]).await,
            Err(ImapError::Authentication(_))
        ));
        let (mut session, server) = header_session(vec![("NOOP".into(), unknown.into())]).await;
        assert_eq!(session.verify_noop().await, Err(ImapError::Rejected));
        server.await.unwrap();
        let (mut session, server) = header_session(vec![(
            "NOOP".into(),
            "{tag} OK Unsafe Login. Please contact kefu@188.com for help\r\n".into(),
        )])
        .await;
        session.verify_noop().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejected_login_is_an_authentication_error() {
        for reply in [
            "{tag} NO [AUTHENTICATIONFAILED] Invalid credentials\r\n",
            "{tag} NO [AUTHENTICATIONFAILED] Temporary text with explicit permanent code\r\n",
            "{tag} NO Login failed\r\n",
            "{tag} NO Too many failed login attempts, account locked\r\n",
            "{tag} NO Too many failed login attempts, please try again later\r\n",
            "{tag} NO Authentication failed; temporary lockout\r\n",
            "{tag} NO Temporary password expired\r\n",
        ] {
            let error = run(vec![("LOGIN", reply)]).await.unwrap_err();
            assert!(
                matches!(error, ImapError::Authentication(ref reason) if reason == "credentials were rejected"),
                "expected Authentication for {reply:?}, got {error:?}"
            );
        }
    }

    #[tokio::test]
    async fn transient_password_login_refusals_are_busy_and_a_plain_bad_is_a_protocol_error() {
        for reply in [
            "{tag} NO [UNAVAILABLE] LOGIN (#MBR1212) Temporary error secret-marker\r\n",
            "{tag} NO [LIMIT] Maximum number of connections secret-marker\r\n",
            "{tag} NO [INUSE] Mailbox locked secret-marker\r\n",
            "{tag} NO [SERVERBUG] Internal error secret-marker\r\n",
            "{tag} NO [OVERQUOTA] Over quota secret-marker\r\n",
            "{tag} NO (#MBR1212) Please try again later secret-marker\r\n",
            "{tag} NO Temporary authentication failure secret-marker\r\n",
            "{tag} NO Too many simultaneous connections secret-marker\r\n",
            "{tag} NO [ALERT] Too many simultaneous connections. (Failure) secret-marker\r\n",
            "{tag} NO [ALERT] Temporary system problem. Try again later. secret-marker\r\n",
            "{tag} NO [ALERT] Account exceeded command or bandwidth limits. secret-marker\r\n",
            "{tag} NO [ALERT] System error (Failure) secret-marker\r\n",
            "{tag} BAD Request is throttled. Suggested Backoff Time: 1000 milliseconds\r\n",
        ] {
            let error = run(vec![("LOGIN", reply)]).await.unwrap_err();
            assert_eq!(error, ImapError::ServerBusy, "{reply:?}");
        }
        for permanent in [
            "{tag} NO Invalid password, please try again later secret-marker\r\n",
            "{tag} NO Login failed, please try again later secret-marker\r\n",
            "{tag} NO Authentication failed, please try again later secret-marker\r\n",
            "{tag} NO Account disabled, please try again later secret-marker\r\n",
        ] {
            let error = run(vec![("LOGIN", permanent)]).await.unwrap_err();
            assert!(
                matches!(error, ImapError::Authentication(_)),
                "{permanent:?} -> {error:?}"
            );
            assert!(!format!("{error:?} {error}").contains("secret-marker"));
        }

        let error = run(vec![("LOGIN", "{tag} BAD Server error secret-marker\r\n")])
            .await
            .unwrap_err();
        assert!(matches!(error, ImapError::Protocol(_)), "{error:?}");
        assert!(!format!("{error:?} {error}").contains("secret-marker"));
    }

    #[tokio::test]
    async fn skips_id_when_the_server_does_not_offer_it() {
        let folders = run(vec![
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            ("LIST", "* LIST () \".\" INBOX\r\n{tag} OK\r\n"),
            ("LOGOUT", "{tag} OK\r\n"),
        ])
        .await
        .unwrap();
        assert_eq!(folders.len(), 1);
    }

    #[tokio::test]
    async fn optional_id_refusal_is_safe_but_connection_loss_is_not() {
        let login = ("LOGIN", "{tag} OK\r\n");
        let capabilities = ("CAPABILITY", "* CAPABILITY IMAP4rev1 ID\r\n{tag} OK\r\n");
        let folders = run(vec![
            login,
            capabilities,
            ("ID", "{tag} NO optional ID unavailable\r\n"),
            ("LIST", "* LIST () \"/\" INBOX\r\n{tag} OK\r\n"),
            ("LOGOUT", "{tag} OK\r\n"),
        ])
        .await
        .unwrap();
        assert_eq!(folders.len(), 1);
        let error = run(vec![login, capabilities, ("ID", "* BYE disconnected\r\n")])
            .await
            .unwrap_err();
        assert!(!error.session_usable());
    }

    async fn header_session(
        commands: Vec<(String, String)>,
    ) -> (Session, tokio::task::JoinHandle<()>) {
        header_session_for_host("imap.example.com", commands).await
    }

    async fn header_session_for_host(
        host: &str,
        commands: Vec<(String, String)>,
    ) -> (Session, tokio::task::JoinHandle<()>) {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let mut script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
            ),
        ];
        script.extend(commands);
        let server = tokio::spawn(serve(server, script));
        let mut login = login();
        login.host = host.into();
        let session = test_session(Box::new(client), &login).await.unwrap();
        (session, server)
    }

    #[tokio::test]
    async fn identity_fetch_asks_for_attributes_only_with_matching_capabilities() {
        for (host, caps, attr) in [
            (
                "imap.gmail.com",
                "IMAP4rev1 X-GM-EXT-1 OBJECTID",
                " X-GM-MSGID",
            ),
            ("imap.googlemail.com", "IMAP4rev1 X-GM-EXT-1", " X-GM-MSGID"),
            ("imap.gmail.com", "IMAP4rev1 OBJECTID", " EMAILID"),
            (
                "imap.example.test",
                "IMAP4rev1 X-GM-EXT-1 OBJECTID",
                " EMAILID",
            ),
            ("imap.gmail.com.example.test", "IMAP4rev1 X-GM-EXT-1", ""),
            ("imap.example.test", "IMAP4rev1 OBJECTID+", ""),
            ("imap.example.test", "IMAP4rev1", ""),
        ] {
            let prefix = format!(
                "UID FETCH 42 (UID FLAGS INTERNALDATE RFC822.SIZE{attr} BODY.PEEK[HEADER.FIELDS"
            );
            let (mut session, server) =
                writable_session_with(caps, vec![(prefix, "{tag} OK done\r\n".into())]).await;
            session.compatibility = crate::providers::for_imap_host(host);
            session.fetch_headers(&[42]).await.unwrap();
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn header_fetch_uses_the_actual_endpoints_compatibility_fields() {
        let header = b"Message-ID: <rewritten@qq.com>\r\nX-OQ-MSGID: <original@vip.qq.com>\r\n\r\n";
        let fields = "DATE SUBJECT FROM TO CC REPLY-TO MESSAGE-ID CONTENT-TYPE CONTENT-DISPOSITION IN-REPLY-TO REFERENCES LIST-UNSUBSCRIBE LIST-UNSUBSCRIBE-POST LIST-ID PRECEDENCE AUTO-SUBMITTED X-AUTO-RESPONSE-SUPPRESS X-OQ-MSGID";
        let response = format!(
            "* 1 FETCH (UID 42 FLAGS (\\Seen) BODY[HEADER.FIELDS ({fields})] {{{}}}\r\n{})\r\n{{tag}} OK\r\n",
            header.len(),
            String::from_utf8_lossy(header)
        );
        let (mut session, server) = header_session_for_host(
            "IMAP.QQ.COM",
            vec![
                (
                    format!("UID FETCH 42 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS ({fields})])"),
                    response,
                ),
                ("LOGOUT".into(), "{tag} OK\r\n".into()),
            ],
        )
        .await;
        let fetched = session.fetch_headers(&[42]).await.unwrap();
        let message = mail_parser::MessageParser::default()
            .parse(&fetched[0].header)
            .unwrap();
        assert_eq!(
            session
                .compatibility()
                .original_message_id(&message)
                .as_deref(),
            Some("original@vip.qq.com")
        );
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn search_history_formats_since_before_and_before_only() {
        let (mut session, server) = header_session(vec![
            (
                "EXAMINE \"INBOX\"".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 9] valid\r\n* OK [UIDNEXT 50] next\r\n{tag} OK [READ-ONLY]\r\n".into(),
            ),
            (
                "UID SEARCH SINCE 01-Aug-2026 BEFORE 19-Sep-2026".into(),
                "* SEARCH 10 11\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH BEFORE 01-Aug-2026".into(),
                "* SEARCH 3 4\r\n{tag} OK\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ])
        .await;
        let mailbox = session.examine("INBOX").await.unwrap();
        let bounded = session
            .search_history(
                NaiveDate::from_ymd_opt(2026, 8, 1),
                NaiveDate::from_ymd_opt(2026, 9, 19).unwrap(),
                mailbox,
            )
            .await
            .unwrap();
        assert_eq!(bounded, vec![10, 11]);
        let unbounded = session
            .search_history(None, NaiveDate::from_ymd_opt(2026, 8, 1).unwrap(), mailbox)
            .await
            .unwrap();
        assert_eq!(unbounded, vec![3, 4]);
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[test]
    fn formats_uid_sets_without_duplicates_or_overflow() {
        assert_eq!(uid_set(&[]), "");
        assert_eq!(uid_set(&[9]), "9");
        assert_eq!(uid_set(&[12, 1, 2, 4, 3, 5, 7, 9, 10, 11, 2]), "1:5,7,9:12");
        assert_eq!(uid_set(&[u32::MAX, u32::MAX - 1]), "4294967294:4294967295");
    }

    #[test]
    fn normalizes_system_flags_without_losing_keywords() {
        assert_eq!(flag_name(Flag::from("\\sEeN")), "\\Seen");
        assert_eq!(flag_name(Flag::from("\\FLAGGED")), "\\Flagged");
        assert_eq!(flag_name(Flag::from("$Forwarded")), "$Forwarded");
    }

    #[tokio::test]
    async fn reads_headers_through_a_read_only_session() {
        let header = b"Date: Fri, 18 Sep 2026 10:00:00 +0800\r\nSubject: hello\r\nFrom: Lin <lin@example.com>\r\n\r\n";
        let response = format!(
            "* 1 FETCH (UID 42 FLAGS (\\seen \\Flagged $Forwarded) INTERNALDATE \"18-Sep-2026 10:00:00 +0800\" RFC822.SIZE 2048 BODY[HEADER.FIELDS (DATE SUBJECT FROM TO CC REPLY-TO MESSAGE-ID CONTENT-TYPE CONTENT-DISPOSITION)] {{{}}}\r\n{})\r\n{{tag}} OK fetched\r\n",
            header.len(),
            String::from_utf8_lossy(header),
        );
        let (mut session, server) = header_session(vec![
            ("STATUS \"INBOX\" (MESSAGES UNSEEN UIDNEXT UIDVALIDITY)".into(), "* STATUS INBOX (MESSAGES 3 UNSEEN 2 UIDNEXT 43 UIDVALIDITY 9)\r\n{tag} OK\r\n".into()),
            ("EXAMINE \"INBOX\"".into(), "* 3 EXISTS\r\n* OK [UIDVALIDITY 9] valid\r\n* OK [UIDNEXT 43] next\r\n{tag} OK [READ-ONLY]\r\n".into()),
            ("UID SEARCH SINCE 18-Sep-2026".into(), "* SEARCH 42 7 19\r\n{tag} OK\r\n".into()),
            ("UID FETCH 42 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS (DATE SUBJECT FROM TO CC REPLY-TO MESSAGE-ID CONTENT-TYPE CONTENT-DISPOSITION IN-REPLY-TO REFERENCES LIST-UNSUBSCRIBE LIST-UNSUBSCRIBE-POST LIST-ID PRECEDENCE AUTO-SUBMITTED X-AUTO-RESPONSE-SUPPRESS)])".into(), response),
            ("UID FETCH 42 (UID FLAGS)".into(), "* 1 FETCH (UID 42 FLAGS (\\Seen))\r\n{tag} OK\r\n".into()),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ]).await;
        assert_eq!(session.status("INBOX").await.unwrap().unseen, 2);
        let mailbox = session.examine("INBOX").await.unwrap();
        assert_eq!(
            mailbox,
            MailboxInfo {
                uid_validity: 9,
                uid_next: Some(43),
                exists: Some(3),
                highest_modseq: None,
            }
        );
        assert_eq!(
            session
                .search_since(NaiveDate::from_ymd_opt(2026, 9, 18).unwrap(), mailbox)
                .await
                .unwrap(),
            vec![7, 19, 42]
        );
        let fetched = session.fetch_headers(&[42]).await.unwrap();
        assert_eq!(fetched.len(), 1);
        let fetched = &fetched[0];
        assert_eq!(fetched.uid, 42);
        assert_eq!(fetched.header, header);
        assert_eq!(fetched.flags, ["\\Seen", "\\Flagged", "$Forwarded"]);
        assert_eq!(
            fetched.internal_date.unwrap().to_rfc3339(),
            "2026-09-18T10:00:00+08:00"
        );
        assert_eq!(fetched.size, Some(2048));
        assert_eq!(
            session.fetch_flags(&[42]).await.unwrap(),
            vec![(42, vec!["\\Seen".into()])]
        );
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn duplicate_header_uids_reject_the_entire_batch() {
        let mut response = String::new();
        for (uid, message_id) in [
            (41, "other@example.test"),
            (42, "first@example.test"),
            (42, "conflicting@example.test"),
        ] {
            let header = format!("Message-ID: <{message_id}>\r\n\r\n");
            response.push_str(&format!(
                "* 1 FETCH (UID {uid} FLAGS (\\Seen) BODY[HEADER.FIELDS (MESSAGE-ID)] {{{}}}\r\n{header})\r\n",
                header.len(),
            ));
        }
        response.push_str("{tag} OK fetched\r\n");
        let (mut session, server) = header_session(vec![(
            "UID FETCH 41:42 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS ".into(),
            response,
        )])
        .await;
        assert!(matches!(
            session.fetch_headers(&[41, 42]).await,
            Err(ImapError::Protocol(reason)) if reason == "header response repeated a UID"
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn empty_or_invalid_uid_requests_send_no_fetch() {
        let (mut session, server) =
            header_session(vec![("LOGOUT".into(), "{tag} OK\r\n".into())]).await;
        assert!(session.fetch_headers(&[]).await.unwrap().is_empty());
        assert!(session.fetch_flags(&[]).await.unwrap().is_empty());
        assert!(session.fetch_headers(&[0]).await.is_err());
        assert!(session.fetch_flags(&[0]).await.is_err());
        assert!(
            session
                .fetch_headers(&(1..=201).collect::<Vec<_>>())
                .await
                .is_err()
        );
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn flags_are_split_into_commands_of_at_most_500_uids() {
        let (mut session, server) = header_session(vec![
            (
                "UID FETCH 1:500 (UID FLAGS)".into(),
                "* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID FETCH 501 (UID FLAGS)".into(),
                "* 2 FETCH (UID 501 FLAGS (\\Flagged))\r\n{tag} OK\r\n".into(),
            ),
        ])
        .await;
        let flags = session
            .fetch_flags(&(1..=501).collect::<Vec<_>>())
            .await
            .unwrap();
        assert_eq!(
            flags,
            vec![(1, vec!["\\Seen".into()]), (501, vec!["\\Flagged".into()])]
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn failed_fetch_discards_partial_results_and_redacts_server_text() {
        let (mut session, server) = header_session(vec![(
            "UID FETCH".into(),
            "* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n{tag} NO private subject and password\r\n".into(),
        )])
        .await;
        let error = session.fetch_flags(&[1, 2]).await.unwrap_err();
        assert_eq!(error.to_string(), "protocol error: IMAP command failed");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn search_reads_a_bare_ok_as_no_matches() {
        // iCloud omits the untagged SEARCH for no matches, even in a folder
        // with mail; both shapes mean an empty result.
        let date = NaiveDate::from_ymd_opt(2026, 9, 18).unwrap();
        let nonempty = MailboxInfo {
            exists: Some(547),
            ..UNKNOWN_MAILBOX
        };
        let (mut session, server) = header_session(vec![
            ("UID SEARCH".into(), "{tag} OK\r\n".into()),
            ("UID SEARCH".into(), "* SEARCH\r\n{tag} OK\r\n".into()),
            (
                "UID SEARCH FLAGGED".into(),
                "{tag} OK SEARCH completed\r\n".into(),
            ),
            (
                "UID SEARCH UNSEEN".into(),
                "{tag} OK SEARCH completed\r\n".into(),
            ),
            ("UID SEARCH UID 7".into(), "{tag} OK\r\n".into()),
        ])
        .await;
        assert!(
            session
                .search_since(date, UNKNOWN_MAILBOX)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            session
                .search_since(date, UNKNOWN_MAILBOX)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(session.search_flagged(nonempty).await.unwrap().is_empty());
        assert!(session.search_unseen(nonempty).await.unwrap().is_empty());
        assert!(
            session
                .search_uids(&[7], UNKNOWN_MAILBOX.uid_validity)
                .await
                .unwrap()
                .is_empty()
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn bare_search_ok_is_refused_when_the_folder_was_replaced() {
        let date = NaiveDate::from_ymd_opt(2026, 9, 18).unwrap();
        let mailbox = MailboxInfo {
            uid_validity: 9,
            exists: Some(3),
            ..UNKNOWN_MAILBOX
        };
        let (mut session, server) = header_session(vec![
            (
                "UID SEARCH".into(),
                "* OK [UIDVALIDITY 10] new\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH".into(),
                "{tag} OK [UIDVALIDITY 10] new\r\n".into(),
            ),
        ])
        .await;
        assert!(session.search_since(date, mailbox).await.is_err());
        assert!(session.search_since(date, mailbox).await.is_err());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn diagnostics_record_search_and_flag_shapes_without_peer_text() {
        use crate::diagnostics::DiagnosticBackend;
        use std::sync::{Arc, Mutex};

        const CONTEXT: DiagnosticContext = DiagnosticContext {
            account: 3,
            round: 7,
            backend: DiagnosticBackend::Imap,
        };
        let (mut session, server) = header_session(vec![
            (
                "UID SEARCH SINCE".into(),
                "* SEARCH 19 20\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID FETCH 19 (UID FLAGS)".into(),
                "* 1 FETCH (UID 19 FLAGS ())\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH SINCE".into(),
                "{tag} OK private reply\r\n".into(),
            ),
            (
                "UID SEARCH SINCE".into(),
                "{tag} OK private reply\r\n".into(),
            ),
            (
                "UID SEARCH UID 19".into(),
                "{tag} OK private reply\r\n".into(),
            ),
            (
                "UID SEARCH UID 19:20".into(),
                "* SEARCH 20\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID FETCH 19:20 (UID FLAGS)".into(),
                "* 1 FETCH (UID 20 FLAGS (private-keyword))\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID FETCH 19 (UID FLAGS)".into(),
                "* 1 FETCH (UID 19 FLAGS ())\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID FETCH 19 (UID FLAGS)".into(),
                "{tag} NO private reply\r\n".into(),
            ),
        ])
        .await;
        let events = Arc::new(Mutex::new(Vec::new()));
        let observed = events.clone();
        session.set_diagnostics(
            Arc::new(move |event| observed.lock().unwrap().push(event)),
            CONTEXT,
        );

        let date = NaiveDate::from_ymd_opt(2026, 9, 18).unwrap();
        let mailbox = MailboxInfo {
            exists: Some(0),
            ..UNKNOWN_MAILBOX
        };
        assert_eq!(
            session.search_since(date, UNKNOWN_MAILBOX).await.unwrap(),
            [19, 20]
        );
        assert_eq!(session.fetch_flags(&[19]).await.unwrap().len(), 1);
        assert!(
            session
                .search_since(date, mailbox)
                .await
                .unwrap()
                .is_empty()
        );
        let nonempty = MailboxInfo {
            exists: Some(1),
            ..mailbox
        };
        assert!(
            session
                .search_since(date, nonempty)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            session
                .search_uids(&[19], UNKNOWN_MAILBOX.uid_validity)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            session
                .search_uids(&[19, 20], UNKNOWN_MAILBOX.uid_validity)
                .await
                .unwrap(),
            [20]
        );
        assert_eq!(session.fetch_flags(&[19, 20]).await.unwrap().len(), 1);
        assert_eq!(session.retry_flags(&[19]).await.unwrap().len(), 1);
        assert!(session.retry_flags(&[19]).await.is_err());
        server.await.unwrap();

        let events = events.lock().unwrap();
        assert!(matches!(
            events.as_slice(),
            [
                DiagnosticEvent::ImapSearch {
                    context: CONTEXT,
                    kind: ImapSearchKind::Since,
                    outcome: ImapDiagnosticOutcome::EmptyFromSelection,
                    selected_empty: Some(true),
                    requested: None,
                    matches: 0,
                    ..
                },
                DiagnosticEvent::ImapSearch {
                    context: CONTEXT,
                    kind: ImapSearchKind::Since,
                    outcome: ImapDiagnosticOutcome::EmptyWithoutData,
                    selected_empty: Some(false),
                    requested: None,
                    matches: 0,
                    ..
                },
                DiagnosticEvent::ImapSearch {
                    context: CONTEXT,
                    kind: ImapSearchKind::Uids,
                    outcome: ImapDiagnosticOutcome::EmptyWithoutData,
                    selected_empty: None,
                    requested: Some(1),
                    matches: 0,
                    ..
                },
                DiagnosticEvent::ImapSearch {
                    context: CONTEXT,
                    kind: ImapSearchKind::Uids,
                    outcome: ImapDiagnosticOutcome::Complete,
                    requested: Some(2),
                    matches: 1,
                    ..
                },
                DiagnosticEvent::ImapFlags {
                    context: CONTEXT,
                    phase: ImapFlagsPhase::Initial,
                    outcome: ImapDiagnosticOutcome::Incomplete,
                    requested: 2,
                    returned: 1,
                },
                DiagnosticEvent::ImapFlags {
                    context: CONTEXT,
                    phase: ImapFlagsPhase::Retry,
                    outcome: ImapDiagnosticOutcome::Complete,
                    requested: 1,
                    returned: 1,
                },
                DiagnosticEvent::ImapFlags {
                    context: CONTEXT,
                    phase: ImapFlagsPhase::Retry,
                    outcome: ImapDiagnosticOutcome::Rejected,
                    requested: 1,
                    returned: 0,
                },
            ]
        ));
        assert!(!serde_json::to_string(&*events).unwrap().contains("private"));
    }

    #[tokio::test]
    async fn fetch_ignores_unsolicited_flags_and_unrequested_uids() {
        let notifications =
            "* 9 FETCH (FLAGS (\\Seen))\r\n* 8 FETCH (UID 99 FLAGS (\\Flagged))\r\n";
        let header = "Subject: hello\r\n\r\n";
        let headers_reply = format!(
            "{notifications}* 1 FETCH (UID 42 FLAGS (\\Seen))\r\n* 1 FETCH (UID 42 FLAGS () BODY[HEADER.FIELDS (SUBJECT)] {{{}}}\r\n{header})\r\n{{tag}} OK\r\n",
            header.len()
        );
        let (mut session, server) = header_session(vec![
            ("UID FETCH".into(), headers_reply),
            (
                "UID FETCH".into(),
                format!("{notifications}* 1 FETCH (UID 42 FLAGS (\\Seen))\r\n{{tag}} OK\r\n"),
            ),
            (
                "UID FETCH".into(),
                "* 1 FETCH (UID 42 FLAGS () RFC822.SIZE 100)\r\n{tag} OK\r\n".into(),
            ),
        ])
        .await;
        let headers = session.fetch_headers(&[42]).await.unwrap();
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].uid, 42);
        assert_eq!(headers[0].header, header.as_bytes());
        assert_eq!(
            session.fetch_flags(&[42]).await.unwrap(),
            vec![(42, vec!["\\Seen".into()])]
        );
        assert!(session.fetch_headers(&[42]).await.is_err());
        server.await.unwrap();
    }
    #[tokio::test]
    async fn failed_search_discards_partial_enumeration() {
        let (mut session, server) = header_session(vec![(
            "UID SEARCH".into(),
            "* SEARCH 1 2\r\n{tag} NO private mailbox\r\n".into(),
        )])
        .await;
        assert!(matches!(
            session
                .search_since(
                    NaiveDate::from_ymd_opt(2026, 9, 18).unwrap(),
                    UNKNOWN_MAILBOX
                )
                .await,
            Err(ImapError::Rejected)
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn failed_list_cannot_be_mistaken_for_a_folder_snapshot() {
        let result = run(vec![
            ("LOGIN", "{tag} OK\r\n"),
            ("CAPABILITY", "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n"),
            (
                "LIST",
                "* LIST () \"/\" INBOX\r\n{tag} BAD private mailbox\r\n",
            ),
        ])
        .await;
        assert!(matches!(result, Err(ImapError::Rejected)));
    }

    #[tokio::test]
    async fn lossy_status_names_use_counts_from_each_original_mailbox() {
        let (mut session, server) = header_session(vec![
            (
                "STATUS \"&XfJT0ZAB-\" ".into(),
                "* STATUS \"???\" (MESSAGES 999 UNSEEN 888 UIDNEXT 999 UIDVALIDITY 999)\r\n{tag} OK\r\n".into(),
            ),
            (
                "EXAMINE \"&XfJT0ZAB-\"".into(),
                "* 3 EXISTS\r\n* OK [UIDVALIDITY 9] valid\r\n* OK [UIDNEXT 43] next\r\n* OK [UNSEEN 42] first unread sequence\r\n{tag} OK [READ-ONLY]\r\n".into(),
            ),
            (
                "UID SEARCH UNSEEN".into(),
                "* SEARCH 7 19 7\r\n{tag} OK\r\n".into(),
            ),
            (
                "STATUS \"&g0l6P3ux-\" ".into(),
                "* STATUS \"???\" (MESSAGES 999 UNSEEN 888)\r\n{tag} OK\r\n".into(),
            ),
            (
                "EXAMINE \"&g0l6P3ux-\"".into(),
                "* 0 EXISTS\r\n* OK [UIDVALIDITY 10] valid\r\n{tag} OK [READ-ONLY]\r\n".into(),
            ),
            ("UID SEARCH UNSEEN".into(), "{tag} OK\r\n".into()),
        ])
        .await;
        let (sent, examined) = session.status_or_examine("&XfJT0ZAB-").await.unwrap();
        assert_eq!(
            sent,
            FolderStatus {
                messages: 3,
                unseen: 2,
                uid_next: Some(43),
                uid_validity: Some(9),
                highest_modseq: None,
            }
        );
        let examined = examined.unwrap();
        assert_eq!(examined.mailbox.uid_validity, 9);
        assert_eq!(examined.unseen_uids, vec![7, 19]);
        let (drafts, examined) = session.status_or_examine("&g0l6P3ux-").await.unwrap();
        assert_eq!(
            drafts,
            FolderStatus {
                messages: 0,
                unseen: 0,
                uid_next: None,
                uid_validity: Some(10),
                highest_modseq: None,
            }
        );
        let examined = examined.unwrap();
        assert_eq!(examined.mailbox.uid_validity, 10);
        assert!(examined.unseen_uids.is_empty());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn completed_status_with_missing_data_can_use_examine() {
        for reply in [
            "{tag} OK\r\n",
            "* STATUS INBOX (MESSAGES 99)\r\n{tag} OK\r\n",
        ] {
            let (mut session, server) = header_session(vec![
                ("STATUS".into(), reply.into()),
                (
                    "EXAMINE".into(),
                    "* 1 EXISTS\r\n* OK [UIDVALIDITY 9] valid\r\n{tag} OK\r\n".into(),
                ),
                (
                    "UID SEARCH UNSEEN".into(),
                    "* SEARCH 7\r\n{tag} OK\r\n".into(),
                ),
            ])
            .await;
            let (status, _) = session.status_or_examine("INBOX").await.unwrap();
            assert_eq!((status.messages, status.unseen), (1, 1));
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn status_fallback_counts_a_bare_unread_ok_as_zero() {
        let (mut session, server) = header_session(vec![
            ("STATUS".into(), "{tag} OK\r\n".into()),
            (
                "EXAMINE".into(),
                "* 4 EXISTS\r\n* OK [UIDVALIDITY 9] valid\r\n{tag} OK\r\n".into(),
            ),
            ("UID SEARCH UNSEEN".into(), "{tag} OK\r\n".into()),
        ])
        .await;
        let (status, _) = session.status_or_examine("INBOX").await.unwrap();
        assert_eq!((status.messages, status.unseen), (4, 0));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejected_status_falls_back_to_examine_but_broken_responses_do_not() {
        // A completed NO/BAD means the folder may still open, so read it directly.
        for reply in [
            "{tag} NO private\r\n",
            "{tag} BAD private\r\n",
            "* STATUS INBOX (MESSAGES 3 UNSEEN 2)\r\n{tag} NO private\r\n",
        ] {
            let (mut session, server) = header_session(vec![
                ("STATUS".into(), reply.into()),
                (
                    "EXAMINE".into(),
                    "* 2 EXISTS\r\n* OK [UIDVALIDITY 9] valid\r\n{tag} OK\r\n".into(),
                ),
                (
                    "UID SEARCH UNSEEN".into(),
                    "* SEARCH 7\r\n{tag} OK\r\n".into(),
                ),
            ])
            .await;
            let (status, examined) = session.status_or_examine("INBOX").await.unwrap();
            assert_eq!((status.messages, status.unseen), (2, 1));
            assert!(examined.is_some());
            server.await.unwrap();
        }
        // An incomplete or broken response keeps its normal failure path.
        for reply in [
            "* STATUS INBOX (MESSAGES 3 UNSEEN 2)\r\n",
            "* BYE private\r\n",
        ] {
            let (mut session, server) = header_session(vec![("STATUS".into(), reply.into())]).await;
            assert!(session.status_or_examine("INBOX").await.is_err());
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_rejected_command_is_named_once_for_diagnostics() {
        let (mut session, server) = header_session(vec![
            ("STATUS".into(), "{tag} NO private\r\n".into()),
            (
                "EXAMINE".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 9] valid\r\n{tag} BAD private\r\n".into(),
            ),
        ])
        .await;
        assert!(session.status_or_examine("INBOX").await.is_err());
        assert_eq!(session.take_rejected_command().as_deref(), Some("EXAMINE"));
        assert_eq!(session.take_rejected_command(), None);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn fallback_requires_complete_examine_and_unread_enumeration() {
        let valid_examine = "* 3 EXISTS\r\n* OK [UIDVALIDITY 9] valid\r\n{tag} OK\r\n";
        let empty_examine = "* 0 EXISTS\r\n* OK [UIDVALIDITY 9] valid\r\n{tag} OK\r\n";
        for (examine, search) in [
            ("* OK [UIDVALIDITY 9] valid\r\n{tag} OK\r\n", None),
            ("* 3 EXISTS\r\n{tag} OK\r\n", None),
            (
                "* 3 EXISTS\r\n* OK [UIDVALIDITY 9] valid\r\n{tag} NO private\r\n",
                None,
            ),
            ("* 3 EXISTS\r\n* OK [UIDVALIDITY 9] valid\r\n", None),
            (valid_examine, Some("* SEARCH 7\r\n{tag} NO private\r\n")),
            (valid_examine, Some("* SEARCH 7\r\n")),
            (valid_examine, Some("* SEARCH 0\r\n{tag} OK\r\n")),
            (empty_examine, Some("{tag} NO private\r\n")),
            (empty_examine, Some("* 0 EXISTS\r\n")),
        ] {
            let mut script = vec![
                ("STATUS".into(), "{tag} OK\r\n".into()),
                ("EXAMINE".into(), examine.into()),
            ];
            if let Some(search) = search {
                script.push(("UID SEARCH UNSEEN".into(), search.into()));
            }
            let (mut session, server) = header_session(script).await;
            assert!(session.status_or_examine("INBOX").await.is_err());
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn status_and_examine_reject_failed_or_incomplete_responses() {
        for (command, reply) in [
            (
                "STATUS",
                "* STATUS INBOX (MESSAGES 3 UNSEEN 2)\r\n{tag} NO private mailbox\r\n",
            ),
            (
                "EXAMINE",
                "* OK [UIDVALIDITY 9] valid\r\n{tag} BAD private mailbox\r\n",
            ),
            ("STATUS", "* STATUS INBOX (MESSAGES 3 UNSEEN 2)\r\n"),
            ("EXAMINE", "* OK [UIDVALIDITY 9] valid\r\n"),
        ] {
            let (mut session, server) = header_session(vec![(command.into(), reply.into())]).await;
            let failed = if command == "STATUS" {
                session.status("INBOX").await.is_err()
            } else {
                session.examine("INBOX").await.is_err()
            };
            server.await.unwrap();
            assert!(failed, "accepted incomplete or failed {command}");
        }
    }

    #[tokio::test]
    async fn checked_fetch_requires_completion_even_after_rows_arrive() {
        let (mut session, server) = header_session(vec![(
            "UID FETCH".into(),
            "* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n".into(),
        )])
        .await;
        assert!(session.fetch_flags(&[1]).await.is_err());
        server.await.unwrap();
    }
    #[test]
    fn protocol_errors_never_include_server_payloads() {
        let errors = [
            ImapProtocolError::Bad("secret header".into()),
            ImapProtocolError::No("secret password".into()),
            ImapProtocolError::Parse(async_imap::error::ParseError::Unexpected(
                "secret header".into(),
            )),
        ];
        for error in errors {
            assert_eq!(
                ImapError::from(error).to_string(),
                "protocol error: IMAP command failed"
            );
        }
    }

    #[tokio::test]
    async fn escaped_quoted_and_literal_mailbox_names_keep_distinct_identity() {
        let literal_name = "Literal \\\"team\\\"";
        let list = format!(
            "* LIST () \"/\" \"Quoted \\\"team\\\"\\\\box\"\r\n* LIST () \"/\" {{{}}}\r\n{}\r\n{{tag}} OK\r\n",
            literal_name.len(),
            literal_name
        );
        let (mut session, server) = header_session(vec![
            ("LIST".into(), list),
            (
                "STATUS \"Quoted \\\"team\\\"\\\\box\"".into(),
                "* STATUS \"Quoted \\\"team\\\"\\\\box\" (MESSAGES 1 UNSEEN 1)\r\n{tag} OK\r\n"
                    .into(),
            ),
            (
                format!("STATUS {}", quoted_mailbox(literal_name).unwrap()),
                format!(
                    "* STATUS {{{}}}\r\n{} (MESSAGES 2 UNSEEN 1)\r\n{{tag}} OK\r\n",
                    literal_name.len(),
                    literal_name
                ),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ])
        .await;
        let listed = session.mail_folders().await.unwrap();
        assert_eq!(listed[0].name, "Quoted \"team\"\\box");
        assert_eq!(listed[1].name, literal_name);
        assert_eq!(session.status(&listed[0].name).await.unwrap().messages, 1);
        assert_eq!(session.status(&listed[1].name).await.unwrap().messages, 2);
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn zero_or_missing_uid_validity_is_generation_zero() {
        // Captured from imap.sina.com's "其它邮件" folder, whose STATUS reports
        // UIDVALIDITY 0 and whose EXAMINE omits UIDVALIDITY and UIDNEXT.
        let sina = "* 0 EXISTS\r\n* 0 RECENT\r\n* FLAGS (\\Answered \\Flagged \\Deleted \\Draft \\Seen)\r\n* OK [PERMANENTFLAGS (\\* \\Answered \\Flagged \\Deleted \\Draft \\Seen)] Permanent flags\r\n{tag} OK [READ-ONLY] EXAMINE completed\r\n";
        let zero = "* 3 EXISTS\r\n* OK [UIDVALIDITY 0] zero\r\n* OK [UIDNEXT 4] next\r\n{tag} OK [READ-ONLY]\r\n";
        for (reply, expected) in [(sina, (0, None, Some(0))), (zero, (0, Some(4), Some(3)))] {
            let (mut session, server) =
                header_session(vec![("EXAMINE".into(), reply.into())]).await;
            let mailbox = session.examine("&UXZbg5CuTvY-").await;
            server.await.unwrap();
            let mailbox = mailbox.unwrap();
            assert_eq!(
                (mailbox.uid_validity, mailbox.uid_next, mailbox.exists),
                expected
            );
        }
        for reply in [
            "* OK [UIDVALIDITY 0] zero\r\n{tag} OK [READ-WRITE]\r\n",
            "* OK [PERMANENTFLAGS (\\Seen)] flags\r\n{tag} OK [READ-WRITE]\r\n",
        ] {
            let (mut session, server) =
                writable_session(vec![("SELECT".into(), reply.into())]).await;
            let selected = session.select("&UXZbg5CuTvY-").await;
            server.await.unwrap();
            assert_eq!(selected.unwrap().uid_validity, 0);
        }
    }

    #[tokio::test]
    async fn malformed_completed_mailbox_data_is_drained_before_next_folder() {
        let (mut session, server) = header_session(vec![
            (
                "UID FETCH".into(),
                "* 1 FETCH (UID 1 RFC822.SIZE 20)\r\n{tag} OK\r\n".into(),
            ),
            (
                "STATUS".into(),
                "* STATUS Later (MESSAGES 2)\r\n{tag} OK\r\n".into(),
            ),
            (
                "EXAMINE".into(),
                "* OK [UIDVALIDITY 9] valid\r\n{tag} OK\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ])
        .await;
        assert!(
            session
                .fetch_flags(&[1])
                .await
                .unwrap_err()
                .session_usable()
        );
        assert!(session.status("Later").await.unwrap_err().session_usable());
        assert_eq!(session.examine("Later").await.unwrap().uid_validity, 9);
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn eof_bye_and_unexpected_completion_tags_poison_the_connection() {
        for reply in ["* SEARCH 1\r\n", "* BYE private\r\n", "wrong OK\r\n"] {
            let (mut session, server) =
                header_session(vec![("UID SEARCH".into(), reply.into())]).await;
            let error = session
                .search_since(
                    NaiveDate::from_ymd_opt(2026, 9, 18).unwrap(),
                    UNKNOWN_MAILBOX,
                )
                .await
                .unwrap_err();
            assert!(!error.session_usable());
            server.await.unwrap();
        }
    }

    // ---- write-back ----------------------------------------------------

    fn select_reply(permanent: &str) -> String {
        format!(
            "* 3 EXISTS\r\n* FLAGS (\\Deleted \\Seen)\r\n* OK [PERMANENTFLAGS ({permanent})] limited\r\n\
             * OK [UIDVALIDITY 9] valid\r\n{{tag}} OK [READ-WRITE] SELECT completed\r\n"
        )
    }

    #[tokio::test]
    async fn select_reads_which_flags_the_server_will_keep() {
        // 2925: only \\Deleted and \\Seen, no \\Flagged.
        let (mut session, server) = writable_session(vec![
            ("SELECT \"INBOX\"".into(), select_reply("\\Deleted \\Seen")),
            (
                "SELECT \"All\"".into(),
                select_reply("\\Deleted \\Seen \\Flagged \\*"),
            ),
            (
                "SELECT \"Quiet\"".into(),
                "* OK [UIDVALIDITY 4] x\r\n{tag} OK [READ-WRITE] done\r\n".into(),
            ),
            (
                "SELECT \"Ro\"".into(),
                "* OK [UIDVALIDITY 4] x\r\n{tag} OK [READ-ONLY] done\r\n".into(),
            ),
        ])
        .await;
        let inbox = session.select("INBOX").await.unwrap();
        assert_eq!(inbox.uid_validity, 9);
        assert_eq!(inbox.keeps("\\Seen"), Some(true));
        assert_eq!(inbox.keeps("\\Flagged"), Some(false));
        let all = session.select("All").await.unwrap();
        assert_eq!(all.keeps("\\flagged"), Some(true));
        // No PERMANENTFLAGS at all: unknown, not "no".
        let quiet = session.select("Quiet").await.unwrap();
        assert_eq!(quiet.keeps("\\Flagged"), None);
        assert!(!quiet.read_only);
        assert!(session.select("Ro").await.unwrap().read_only);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn store_sets_and_clears_one_flag_and_returns_what_the_server_now_has() {
        let (mut session, server) = writable_session(vec![
            (
                "UID STORE 42 +FLAGS (\\Seen)".into(),
                "* 5 FETCH (UID 42 FLAGS (\\Seen))\r\n{tag} OK stored\r\n".into(),
            ),
            (
                "UID STORE 42 -FLAGS (\\Seen)".into(),
                "* 5 FETCH (UID 42 FLAGS ())\r\n{tag} OK stored\r\n".into(),
            ),
            (
                "UID STORE 7 +FLAGS (\\Flagged)".into(),
                "* 2 FETCH (UID 7 FLAGS (\\Seen \\Flagged))\r\n{tag} OK stored\r\n".into(),
            ),
        ])
        .await;
        assert_eq!(
            session.store_flag(42, "\\Seen", true).await.unwrap(),
            ["\\Seen"]
        );
        assert!(
            session
                .store_flag(42, "\\Seen", false)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            session
                .store_flag(7, "\\Flagged", true)
                .await
                .unwrap()
                .len(),
            2
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_rejection_is_an_answer_and_an_unconfirmed_store_is_not_success() {
        let (mut session, server) = writable_session(vec![
            (
                "UID STORE 1".into(),
                "{tag} NO [READONLY] cannot write\r\n".into(),
            ),
            // OK but no FETCH data, and asking shows nothing: the message is gone.
            ("UID STORE 2".into(), "{tag} OK done\r\n".into()),
            ("UID FETCH 2 (UID FLAGS)".into(), "{tag} OK done\r\n".into()),
            // Confirmed, but for a different UID than the one asked about; asking
            // again only shows that other UID too.
            (
                "UID STORE 3".into(),
                "* 1 FETCH (UID 99 FLAGS (\\Seen))\r\n{tag} OK done\r\n".into(),
            ),
            (
                "UID FETCH 3 (UID FLAGS)".into(),
                "* 1 FETCH (UID 99 FLAGS (\\Seen))\r\n{tag} OK done\r\n".into(),
            ),
            // Acknowledged yet the flag is not there: the server ignored it.
            (
                "UID STORE 4".into(),
                "* 1 FETCH (UID 4 FLAGS ())\r\n{tag} OK done\r\n".into(),
            ),
        ])
        .await;
        let rejected = session.store_flag(1, "\\Seen", true).await.unwrap_err();
        assert_eq!(rejected, ImapError::Rejected);
        assert!(rejected.session_usable());
        for uid in [2, 3, 4] {
            let error = session.store_flag(uid, "\\Seen", true).await.unwrap_err();
            assert!(
                matches!(error, ImapError::Mailbox(_)),
                "uid {uid}: {error:?}"
            );
            assert!(error.session_usable());
        }
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_silent_store_is_confirmed_by_asking_for_the_flags() {
        let (mut session, server) = writable_session(vec![
            // Outlook: the flag was already set, so STORE answers OK and nothing else.
            (
                "UID STORE 1526 +FLAGS (\\Seen)".into(),
                "{tag} OK STORE completed.\r\n".into(),
            ),
            (
                "UID FETCH 1526 (UID FLAGS)".into(),
                "* 3 FETCH (FLAGS (\\Seen) UID 1526)\r\n{tag} OK FETCH completed.\r\n".into(),
            ),
            // Silent, and asking shows the flag is still missing: not applied.
            (
                "UID STORE 8 +FLAGS (\\Seen)".into(),
                "{tag} OK done\r\n".into(),
            ),
            (
                "UID FETCH 8 (UID FLAGS)".into(),
                "* 4 FETCH (UID 8 FLAGS ())\r\n{tag} OK done\r\n".into(),
            ),
            // Clearing works the same way.
            (
                "UID STORE 9 -FLAGS (\\Flagged)".into(),
                "{tag} OK done\r\n".into(),
            ),
            (
                "UID FETCH 9 (UID FLAGS)".into(),
                "* 5 FETCH (UID 9 FLAGS (\\Seen))\r\n{tag} OK done\r\n".into(),
            ),
        ])
        .await;
        assert_eq!(
            session.store_flag(1526, "\\Seen", true).await.unwrap(),
            ["\\Seen"]
        );
        let error = session.store_flag(8, "\\Seen", true).await.unwrap_err();
        assert!(matches!(error, ImapError::Mailbox(_)), "{error:?}");
        assert_eq!(
            session.store_flag(9, "\\Flagged", false).await.unwrap(),
            ["\\Seen"]
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn store_flags_batches_uids_and_fetches_only_silent_ones() {
        let (mut session, server) = writable_session(vec![
            (
                "UID STORE 1:4 +FLAGS (\\Seen)".into(),
                "* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n* 2 FETCH (UID 2 FLAGS ())\r\n{tag} OK stored\r\n"
                    .into(),
            ),
            (
                "UID FETCH 3:4 (UID FLAGS)".into(),
                "* 3 FETCH (UID 3 FLAGS (\\Seen))\r\n{tag} OK fetched\r\n".into(),
            ),
        ])
        .await;
        let confirmed = session
            .store_flags(&[1, 2, 3, 4], "\\Seen", true)
            .await
            .unwrap();
        assert_eq!(confirmed, HashSet::from([1, 3]));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn only_the_two_managed_flags_and_valid_uids_ever_reach_the_wire() {
        // No scripted commands: anything sent would fail the script check.
        let (mut session, server) = writable_session(vec![]).await;
        for bad in [
            "\\Deleted",
            "\\Seen \\Deleted",
            "\\Seen)\r\nA1 LOGOUT",
            "$Junk",
            "",
        ] {
            assert!(session.store_flag(1, bad, true).await.is_err(), "{bad:?}");
        }
        assert!(session.store_flag(0, "\\Seen", true).await.is_err());
        drop(session);
        let _ = server.await;
    }

    async fn start_tls_imap_server(
        tls: std::sync::Arc<rustls::ServerConfig>,
        starttls: bool,
        refusals: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

        let listener = crate::net::test_support::loopback_listener().await;
        let port = listener.local_addr().unwrap().port();
        let connections = std::sync::Arc::new(AtomicUsize::new(0));
        let count = connections.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                count.fetch_add(1, Ordering::SeqCst);
                let tls = tls.clone();
                let refusals = refusals.clone();
                tokio::spawn(async move {
                    if starttls {
                        if socket.write_all(b"* OK ready\r\n").await.is_err() {
                            return;
                        }
                        let mut reader = BufReader::new(socket);
                        let mut command = String::new();
                        if reader.read_line(&mut command).await.is_err() {
                            return;
                        }
                        let tag = command.split_whitespace().next().unwrap_or("A1");
                        let reply = format!("{tag} OK begin TLS\r\n");
                        if reader.get_mut().write_all(reply.as_bytes()).await.is_err() {
                            return;
                        }
                        let _ = reader.get_mut().flush().await;
                        socket = reader.into_inner();
                    }
                    let refuse = refusals
                        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                            left.checked_sub(1)
                        })
                        .is_ok();
                    if refuse {
                        let mut hello = [0; 512];
                        let _ = socket.read(&mut hello).await;
                        let _ = socket
                            .write_all(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x28])
                            .await;
                        let _ = socket.flush().await;
                        return;
                    }
                    let Ok(mut secured) = tokio_rustls::TlsAcceptor::from(tls).accept(socket).await
                    else {
                        return;
                    };
                    if !starttls {
                        let _ = secured.write_all(b"* OK secure ready\r\n").await;
                        let _ = secured.flush().await;
                    }
                    // Keep the stream open briefly until the client finishes.
                    let mut drain = [0; 64];
                    let _ = secured.read(&mut drain).await;
                });
            }
        });
        (port, connections)
    }

    #[tokio::test]
    async fn incompatible_tls_retries_once_on_the_platform_stack_along_the_same_route() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::accounts::types::ProxyKind;
        use crate::net::test_support::{TestTls, fake_socks5, proxy_route};

        for starttls in [false, true] {
            let tls = TestTls::for_names(&["imap.example.test"]);
            let refusals = Arc::new(AtomicUsize::new(1));
            let (imap_port, connections) =
                start_tls_imap_server(tls.server.clone(), starttls, refusals).await;
            let (proxy, targets) = fake_socks5(imap_port).await;
            let route = proxy_route(ProxyKind::Socks5, proxy);
            let login = ImapLogin {
                host: "imap.example.test".into(),
                port: if starttls { 2143 } else { 2993 },
                tls: if starttls {
                    TlsMode::StartTls
                } else {
                    TlsMode::Implicit
                },
                username: "user@example.test".into(),
                credential: ProtocolCredential::Password(SecretValue::new("secret".into())),
                trusted_certificate: None,
            };
            let guard = body::ReceiveGuard::default();
            let result = connect_client_with_tls(
                &route,
                &login,
                &guard,
                &ImapTlsSource::Test(tls.client),
                &LoginTrace::default(),
            )
            .await;
            let (_, gate) = guard.check(result).unwrap();
            gate.disable();
            assert_eq!(connections.load(Ordering::SeqCst), 2, "{starttls}");
            let targets = targets.lock().unwrap().clone();
            assert_eq!(targets.len(), 2, "{starttls}: {targets:?}");
            assert!(
                targets
                    .iter()
                    .all(|target| target.contains("imap.example.test")),
                "{targets:?}"
            );
        }
    }

    #[tokio::test]
    async fn certificate_failures_and_rustls_verified_imap_servers_never_fall_back() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::net::test_support::TestTls;

        let tls = TestTls::for_names(&["localhost"]);
        let other = TestTls::for_names(&["localhost"]);
        let refusals = Arc::new(AtomicUsize::new(0));
        let (port, connections) =
            start_tls_imap_server(tls.server.clone(), false, refusals.clone()).await;
        let login = ImapLogin {
            host: "localhost".into(),
            port,
            tls: TlsMode::Implicit,
            username: "user@localhost".into(),
            credential: ProtocolCredential::Password(SecretValue::new("secret".into())),
            trusted_certificate: None,
        };
        let guard = body::ReceiveGuard::default();
        let error = connect_client_with_tls(
            &NetRoute::default(),
            &login,
            &guard,
            &ImapTlsSource::Test(other.client),
            &LoginTrace::default(),
        )
        .await
        .err()
        .unwrap();
        assert!(matches!(error, ImapError::Net(NetError::Tls(_))));
        assert_eq!(connections.load(Ordering::SeqCst), 1);

        // Once rustls succeeds, a subsequent forged handshake_failure must not retry.
        let guard = body::ReceiveGuard::default();
        let (_, gate) = connect_client_with_tls(
            &NetRoute::default(),
            &login,
            &guard,
            &ImapTlsSource::Test(tls.client.clone()),
            &LoginTrace::default(),
        )
        .await
        .unwrap();
        gate.disable();
        assert_eq!(connections.load(Ordering::SeqCst), 2);

        refusals.store(1, Ordering::SeqCst);
        let guard = body::ReceiveGuard::default();
        let error = connect_client_with_tls(
            &NetRoute::default(),
            &login,
            &guard,
            &ImapTlsSource::Test(tls.client),
            &LoginTrace::default(),
        )
        .await
        .err()
        .unwrap();
        assert!(matches!(error, ImapError::Net(error) if error.is_tls_incompatible()));
        assert_eq!(connections.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn folder_management_commands_and_deselect_behave_per_rfc() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script: Vec<(String, String)> = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS MOVE UNSELECT\r\n{tag} OK\r\n".into(),
            ),
            (
                "LIST \"\" \"\"".into(),
                "* LIST (\\Noselect) \"/\" \"\"\r\n{tag} OK\r\n".into(),
            ),
            (
                format!("CREATE \"{}\"", utf7::encode("工作")),
                "{tag} OK\r\n".into(),
            ),
            (
                format!("SUBSCRIBE \"{}\"", utf7::encode("工作")),
                "{tag} OK\r\n".into(),
            ),
            (
                "CREATE \"Existing\"".into(),
                "{tag} NO [ALREADYEXISTS] Mailbox already exists\r\n".into(),
            ),
            (
                format!("RENAME \"{}\" \"Work\"", utf7::encode("工作")),
                "{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"Work\"".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 42]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "UID SEARCH ALL".into(),
                "* SEARCH 10 20\r\n{tag} OK\r\n".into(),
            ),
            ("UNSELECT".into(), "{tag} OK\r\n".into()),
            ("DELETE \"Work\"".into(), "{tag} OK\r\n".into()),
            ("UNSUBSCRIBE \"Work\"".into(), "{tag} OK\r\n".into()),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();

        assert_eq!(
            session.hierarchy_delimiter().await.unwrap().as_deref(),
            Some("/")
        );
        let encoded = utf7::encode("工作");
        session.create_mailbox(&encoded).await.unwrap();
        session.subscribe_mailbox(&encoded).await;
        let dup = session.create_mailbox("Existing").await.unwrap_err();
        assert_eq!(dup, ImapError::AlreadyExists);
        assert!(dup.session_usable());

        session.rename_mailbox(&encoded, "Work").await.unwrap();
        let mailbox = session.select("Work").await.unwrap();
        assert_eq!(mailbox.exists, Some(2));
        assert_eq!(
            session.search_all_uids(&mailbox).await.unwrap(),
            vec![10, 20]
        );
        session.deselect_mailbox().await.unwrap();
        session.delete_mailbox("Work").await.unwrap();
        session.unsubscribe_mailbox("Work").await;
        let _ = session.logout().await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn resuming_leaves_an_open_mailbox_and_otherwise_only_checks_the_connection() {
        let (mut session, server) = scripted_session("IMAP4rev1 UNSELECT", |mut peer| async move {
            let tag = peer.expect("NOOP").await;
            peer.send(&format!("{tag} OK\r\n")).await;
            peer.examine().await;
            let tag = peer.expect("UNSELECT").await;
            peer.send(&format!("{tag} OK\r\n")).await;
            // A refused EXAMINE leaves nothing open.
            peer.examine().await;
            let tag = peer.expect("EXAMINE \"Gone\"").await;
            peer.send(&format!("{tag} NO no such mailbox\r\n")).await;
            let tag = peer.expect("NOOP").await;
            peer.send(&format!("{tag} OK\r\n")).await;
            peer.examine().await;
            let tag = peer.expect("UNSELECT").await;
            peer.send(&format!("{tag} BAD unknown command\r\n")).await;
        })
        .await;
        session.resume().await.unwrap();
        session.examine("INBOX").await.unwrap();
        session.resume().await.unwrap();
        session.examine("INBOX").await.unwrap();
        assert_eq!(
            session.examine("Gone").await.unwrap_err(),
            ImapError::Rejected
        );
        session.resume().await.unwrap();
        assert_eq!(session.take_rejected_command(), None);
        // Still open: the answers may be stale, so the caller must not go on.
        session.examine("INBOX").await.unwrap();
        assert_eq!(session.resume().await.unwrap_err(), ImapError::Rejected);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn deselect_mailbox_falls_back_to_examine_inbox_without_unselect() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"Temp\"".into(),
                "* 0 EXISTS\r\n* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "EXAMINE \"INBOX\"".into(),
                "* 0 EXISTS\r\n* OK [UIDVALIDITY 1]\r\n{tag} OK [READ-ONLY]\r\n".into(),
            ),
            ("DELETE \"Temp\"".into(), "{tag} OK\r\n".into()),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let mailbox = session.select("Temp").await.unwrap();
        assert_eq!(mailbox.exists, Some(0));
        assert!(session.search_all_uids(&mailbox).await.unwrap().is_empty());
        session.deselect_mailbox().await.unwrap();
        session.delete_mailbox("Temp").await.unwrap();
        let _ = session.logout().await;
        server.await.unwrap();
    }

    /// Opens a scripted writable IMAP session over an in-memory duplex stream
    /// for cross-module orchestration tests (such as `app::folders`).
    pub(crate) async fn test_scripted_session(
        capabilities: &str,
        commands: Vec<(String, String)>,
    ) -> (Session, tokio::task::JoinHandle<()>) {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let mut script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                format!("* CAPABILITY {capabilities}\r\n{{tag}} OK\r\n"),
            ),
        ];
        script.extend(commands);
        let server = tokio::spawn(serve_writable(server, script));
        let session = test_session(Box::new(client), &login()).await.unwrap();
        (session, server)
    }

    #[test]
    fn uid_chunks_respects_count_and_byte_budgets() {
        let uids: Vec<u32> = (1..=250).collect();
        let chunks = uid_chunks(&uids);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].len(), 100);
        assert_eq!(chunks[1].len(), 100);
        assert_eq!(chunks[2].len(), 50);

        let large_uids: Vec<u32> = (1_000_000_000..1_000_000_090).collect();
        let large_chunks = uid_chunks(&large_uids);
        assert!(large_chunks.len() >= 2);
        for chunk in large_chunks {
            let joined = chunk
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            assert!(joined.len() <= 800, "len was {}", joined.len());
        }
    }

    #[test]
    fn contiguous_uid_runs_groups_sorted_unique_nonzero_uids() {
        assert!(matches!(
            contiguous_uid_runs(&[]),
            Err(ImapError::Protocol(_))
        ));
        assert!(matches!(
            contiguous_uid_runs(&[1, 0, 2]),
            Err(ImapError::Protocol(_))
        ));
        assert_eq!(contiguous_uid_runs(&[9]).unwrap(), vec![vec![9]]);
        assert_eq!(
            contiguous_uid_runs(&[12, 1, 2, 4, 3, 7, 9, 10, 2]).unwrap(),
            vec![vec![1, 2, 3, 4], vec![7], vec![9, 10], vec![12]]
        );
    }

    #[tokio::test]
    async fn uid_expunge_tolerates_negative_sequence_numbers_and_recovers_per_uid() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"Trash\"".into(),
                "* 3 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "UID EXPUNGE 7:9".into(),
                "* 1 EXPUNGE\r\n* -1 EXPUNGE\r\n* -1 EXPUNGE\r\n{tag} OK UID EXPUNGE Done\r\n"
                    .into(),
            ),
            (
                "UID STORE 7 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            ("UID EXPUNGE 7".into(), "{tag} OK\r\n".into()),
            (
                "UID STORE 8 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            ("UID EXPUNGE 8".into(), "* 1 EXPUNGE\r\n{tag} OK\r\n".into()),
            (
                "UID STORE 9 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            ("UID EXPUNGE 9".into(), "* 1 EXPUNGE\r\n{tag} OK\r\n".into()),
            // Session remains healthy and usable after negative EXPUNGE recovery.
            ("NOOP".into(), "{tag} OK\r\n".into()),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("Trash").await.unwrap();
        session.uid_expunge(&[7, 8, 9]).await.unwrap();
        assert!(session.compound_uid_sets_broken);
        session
            .checked_command("NOOP", |_, _| Ok(None::<()>))
            .await
            .unwrap();
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn unknown_host_adapts_when_compound_uid_sets_are_silently_ignored() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS MOVE\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"Trash\"".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            // Unknown host initially sends the standard comma set; server silently ignores it.
            (
                "UID STORE 10,12 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            ("UID EXPUNGE 10,12".into(), "{tag} OK\r\n".into()),
            // Client verifies whether those UIDs still exist (comma-free per-run search) before flipping adaptive fallback.
            (
                "UID SEARCH UID 10".into(),
                "* SEARCH 10\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH UID 12".into(),
                "* SEARCH 12\r\n{tag} OK\r\n".into(),
            ),
            // Client replays each run individually (re-marking \Deleted first).
            (
                "UID STORE 10 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            (
                "UID EXPUNGE 10".into(),
                "* 1 EXPUNGE\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID STORE 12 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            (
                "UID EXPUNGE 12".into(),
                "* 1 EXPUNGE\r\n{tag} OK\r\n".into(),
            ),
            // Subsequent commands on this session immediately split into contiguous runs.
            (
                "UID MOVE 20 \"Archive\"".into(),
                "{tag} OK [COPYUID 8 20 100]\r\n".into(),
            ),
            (
                "UID MOVE 22:23 \"Archive\"".into(),
                "{tag} OK [COPYUID 8 22:23 101:102]\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        assert!(!session.compound_uid_sets_broken);
        let _ = session.select("Trash").await.unwrap();
        session.mark_deleted(&[10, 12]).await.unwrap();
        session.uid_expunge(&[10, 12]).await.unwrap();
        assert!(session.compound_uid_sets_broken);

        let moved = session.uid_move(&[20, 22, 23], "Archive").await.unwrap();
        assert_eq!(
            moved,
            Some(CopyUid {
                uid_validity: 8,
                pairs: vec![(20, 100), (22, 101), (23, 102)],
            })
        );
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn qq_endpoint_splits_compound_uid_sets_into_contiguous_runs_immediately() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let mut qq_login = login();
        qq_login.host = "imap.qq.com".into();
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS MOVE\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"Deleted Messages\"".into(),
                "* 3 EXISTS\r\n* OK [UIDVALIDITY 11]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "UID STORE 10 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            (
                "UID STORE 12:13 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            (
                "UID EXPUNGE 10".into(),
                "* 1 EXPUNGE\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID EXPUNGE 12:13".into(),
                "* 1 EXPUNGE\r\n* 1 EXPUNGE\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID FETCH 10 (UID FLAGS)".into(),
                "* 1 FETCH (UID 10 FLAGS (\\Seen))\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID FETCH 12:13 (UID FLAGS)".into(),
                "* 2 FETCH (UID 12 FLAGS ())\r\n* 3 FETCH (UID 13 FLAGS (\\Flagged))\r\n{tag} OK\r\n"
                    .into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &qq_login).await.unwrap();
        assert!(session.compound_uid_sets_broken);
        let _ = session.select("Deleted Messages").await.unwrap();
        session.mark_deleted(&[13, 10, 12]).await.unwrap();
        session.uid_expunge(&[13, 10, 12]).await.unwrap();
        let flags = session.fetch_flags(&[10, 12, 13]).await.unwrap();
        assert_eq!(
            flags,
            vec![
                (10, vec!["\\Seen".into()]),
                (12, vec![]),
                (13, vec!["\\Flagged".into()]),
            ]
        );
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn retry_flags_and_store_flags_adapt_when_compound_uid_sets_return_empty() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"INBOX\"".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 3]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            // Retry-phase compound UID FETCH returns 0 rows -> adaptive per-run retry succeeds.
            ("UID FETCH 60,300 (UID FLAGS)".into(), "{tag} OK\r\n".into()),
            (
                "UID FETCH 60 (UID FLAGS)".into(),
                "* 1 FETCH (UID 60 FLAGS (\\Seen))\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID FETCH 300 (UID FLAGS)".into(),
                "* 2 FETCH (UID 300 FLAGS ())\r\n{tag} OK\r\n".into(),
            ),
            // Session is now in contiguous-run mode, so store_flags splits immediately.
            (
                "UID STORE 60 +FLAGS (\\Flagged)".into(),
                "* 1 FETCH (UID 60 FLAGS (\\Seen \\Flagged))\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID STORE 300 +FLAGS (\\Flagged)".into(),
                "* 2 FETCH (UID 300 FLAGS (\\Flagged))\r\n{tag} OK\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("INBOX").await.unwrap();
        let retried = session.retry_flags(&[60, 300]).await.unwrap();
        assert_eq!(retried, vec![(60, vec!["\\Seen".into()]), (300, vec![])]);
        assert!(session.compound_uid_sets_broken);
        let stored = session
            .store_flags(&[60, 300], "\\Flagged", true)
            .await
            .unwrap();
        assert_eq!(stored, HashSet::from([60, 300]));
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn fetch_headers_and_store_flags_adapt_independently_on_empty_compound_reply() {
        // Part 1: store_flags adapts when compound STORE is ignored (even if follow-up FETCH returns unchanged flags).
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"INBOX\"".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 3]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "UID STORE 10,12 +FLAGS (\\Seen)".into(),
                "{tag} OK\r\n".into(),
            ),
            (
                "UID FETCH 10,12 (UID FLAGS)".into(),
                "* 1 FETCH (UID 10 FLAGS ())\r\n* 2 FETCH (UID 12 FLAGS ())\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID STORE 10 +FLAGS (\\Seen)".into(),
                "* 1 FETCH (UID 10 FLAGS (\\Seen))\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID STORE 12 +FLAGS (\\Seen)".into(),
                "* 2 FETCH (UID 12 FLAGS (\\Seen))\r\n{tag} OK\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("INBOX").await.unwrap();
        let stored = session
            .store_flags(&[10, 12], "\\Seen", true)
            .await
            .unwrap();
        assert_eq!(stored, HashSet::from([10, 12]));
        assert!(session.compound_uid_sets_broken);
        session.logout().await.unwrap();
        server.await.unwrap();

        // Part 2: fetch_headers adapts on a fresh session (`!compound_uid_sets_broken`).
        let header10 = b"Subject: ten\r\n\r\n";
        let header12 = b"Subject: twelve\r\n\r\n";
        let fields = "DATE SUBJECT FROM TO CC REPLY-TO MESSAGE-ID CONTENT-TYPE CONTENT-DISPOSITION IN-REPLY-TO REFERENCES LIST-UNSUBSCRIBE LIST-UNSUBSCRIBE-POST LIST-ID PRECEDENCE AUTO-SUBMITTED X-AUTO-RESPONSE-SUPPRESS";
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n".into(),
            ),
            (
                "EXAMINE \"INBOX\"".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 3]\r\n{tag} OK [READ-ONLY]\r\n".into(),
            ),
            (
                format!(
                    "UID FETCH 10,12 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS ({fields})])"
                ),
                "{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH UID 10".into(),
                "* SEARCH 10\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH UID 12".into(),
                "* SEARCH 12\r\n{tag} OK\r\n".into(),
            ),
            (
                format!(
                    "UID FETCH 10 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS ({fields})])"
                ),
                format!(
                    "* 1 FETCH (UID 10 FLAGS (\\Seen) BODY[HEADER.FIELDS (SUBJECT)] {{{}}}\r\n{})\r\n{{tag}} OK\r\n",
                    header10.len(),
                    String::from_utf8_lossy(header10)
                ),
            ),
            (
                format!(
                    "UID FETCH 12 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS ({fields})])"
                ),
                format!(
                    "* 2 FETCH (UID 12 FLAGS (\\Seen) BODY[HEADER.FIELDS (SUBJECT)] {{{}}}\r\n{})\r\n{{tag}} OK\r\n",
                    header12.len(),
                    String::from_utf8_lossy(header12)
                ),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        assert!(!session.compound_uid_sets_broken);
        let _ = session.examine("INBOX").await.unwrap();
        let headers = session.fetch_headers(&[10, 12]).await.unwrap();
        assert!(session.compound_uid_sets_broken);
        assert_eq!(headers.len(), 2);
        assert_eq!(headers[0].uid, 10);
        assert_eq!(headers[1].uid, 12);
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn unknown_host_adapts_when_compound_uid_sets_truncate_at_first_comma() {
        // Part 1: UID EXPUNGE 10,12:13 truncates at first comma (expunges only 10,
        // emitting 1 `* 1 EXPUNGE` while leaving 12 and 13 untouched).
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS MOVE\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"Trash\"".into(),
                "* 3 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "UID STORE 10,12:13 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            (
                "UID EXPUNGE 10,12:13".into(),
                "* 1 EXPUNGE\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH UID 10".into(),
                "* SEARCH\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH UID 12:13".into(),
                "* SEARCH 12 13\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID STORE 12:13 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            (
                "UID EXPUNGE 12:13".into(),
                "* 1 EXPUNGE\r\n* 1 EXPUNGE\r\n{tag} OK\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("Trash").await.unwrap();
        session.mark_deleted(&[10, 12, 13]).await.unwrap();
        session.uid_expunge(&[10, 12, 13]).await.unwrap();
        assert!(session.compound_uid_sets_broken);
        session.logout().await.unwrap();
        server.await.unwrap();

        // Part 2: UID MOVE 20,22:23 truncates at first comma (moves only 20,
        // emitting `* 1 EXPUNGE` and `[COPYUID 8 20 100]`), then recovers 22:23.
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS MOVE\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"INBOX\"".into(),
                "* 3 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "UID MOVE 20,22:23 \"Archive\"".into(),
                "* 1 EXPUNGE\r\n{tag} OK [COPYUID 8 20 100]\r\n".into(),
            ),
            (
                "UID SEARCH UID 20".into(),
                "* SEARCH\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH UID 22:23".into(),
                "* SEARCH 22 23\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID MOVE 22:23 \"Archive\"".into(),
                "* 1 EXPUNGE\r\n* 1 EXPUNGE\r\n{tag} OK [COPYUID 8 22:23 101:102]\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("INBOX").await.unwrap();
        let moved = session.uid_move(&[20, 22, 23], "Archive").await.unwrap();
        assert!(session.compound_uid_sets_broken);
        assert_eq!(
            moved,
            Some(CopyUid {
                uid_validity: 8,
                pairs: vec![(20, 100), (22, 101), (23, 102)],
            })
        );
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn uid_expunge_recovers_when_contiguous_range_stops_early_at_gap() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"Trash\"".into(),
                "* 3 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            // Range 7:10 has missing UID 8; server expunges 7 and stops without `* -1 EXPUNGE`.
            (
                "UID EXPUNGE 7:10".into(),
                "* 1 EXPUNGE\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH UID 7:10".into(),
                "* SEARCH 9 10\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID STORE 9 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            ("UID EXPUNGE 9".into(), "* 1 EXPUNGE\r\n{tag} OK\r\n".into()),
            (
                "UID STORE 10 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            (
                "UID EXPUNGE 10".into(),
                "* 1 EXPUNGE\r\n{tag} OK\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("Trash").await.unwrap();
        session.uid_expunge(&[7, 8, 9, 10]).await.unwrap();
        assert!(session.compound_uid_sets_broken);
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn uid_move_recovers_from_complete_silent_ignore_and_negative_expunge() {
        // Case 1: complete silent ignore (`expunged == 0`, no `COPYUID`) on unregistered host.
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS MOVE\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"Work\"".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            ("UID MOVE 10,12 \"Trash\"".into(), "{tag} OK\r\n".into()),
            (
                "UID SEARCH UID 10".into(),
                "* SEARCH 10\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH UID 12".into(),
                "* SEARCH 12\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID MOVE 10 \"Trash\"".into(),
                "* 1 EXPUNGE\r\n{tag} OK [COPYUID 9 10 50]\r\n".into(),
            ),
            (
                "UID MOVE 12 \"Trash\"".into(),
                "* 1 EXPUNGE\r\n{tag} OK [COPYUID 9 12 51]\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("Work").await.unwrap();
        let moved = session.uid_move(&[10, 12], "Trash").await.unwrap();
        assert!(session.compound_uid_sets_broken);
        assert_eq!(
            moved,
            Some(CopyUid {
                uid_validity: 9,
                pairs: vec![(10, 50), (12, 51)],
            })
        );
        session.logout().await.unwrap();
        server.await.unwrap();

        // Case 2: single-run `UID MOVE 7:9` emits `* -1 EXPUNGE` -> recovers remaining UIDs per-UID.
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS MOVE\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"Work\"".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "UID MOVE 7:9 \"Trash\"".into(),
                "* 1 EXPUNGE\r\n* -1 EXPUNGE\r\n{tag} OK [COPYUID 9 7 60]\r\n".into(),
            ),
            (
                "UID SEARCH UID 7:9".into(),
                "* SEARCH 9\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID MOVE 9 \"Trash\"".into(),
                "* 1 EXPUNGE\r\n{tag} OK [COPYUID 9 9 61]\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("Work").await.unwrap();
        let moved = session.uid_move(&[7, 8, 9], "Trash").await.unwrap();
        assert!(session.compound_uid_sets_broken);
        assert_eq!(
            moved,
            Some(CopyUid {
                uid_validity: 9,
                pairs: vec![(7, 60), (9, 61)],
            })
        );
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn uid_copy_recovers_partial_copyuid_and_concurrent_delete_does_not_poison_session() {
        // Case 1: Concurrent deletion on healthy server (`12` vanished) keeps `first_copy` pairs
        // and does NOT poison `compound_uid_sets_broken`.
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"INBOX\"".into(),
                "* 1 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "UID COPY 10,12 \"Archive\"".into(),
                "{tag} OK [COPYUID 8 10 100]\r\n".into(),
            ),
            ("UID COPY 12 \"Archive\"".into(), "{tag} OK\r\n".into()),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("INBOX").await.unwrap();
        let copied = session.uid_copy(&[10, 12], "Archive").await.unwrap();
        assert!(!session.compound_uid_sets_broken);
        assert_eq!(
            copied,
            Some(CopyUid {
                uid_validity: 8,
                pairs: vec![(10, 100)],
            })
        );
        session.logout().await.unwrap();
        server.await.unwrap();

        // Case 2: Comma-truncated `UID COPY 10,12:13` recovers `12:13` and flips `compound_uid_sets_broken`.
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"INBOX\"".into(),
                "* 3 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "UID COPY 10,12:13 \"Archive\"".into(),
                "{tag} OK [COPYUID 8 10 100]\r\n".into(),
            ),
            (
                "UID COPY 12:13 \"Archive\"".into(),
                "{tag} OK [COPYUID 8 12:13 101:102]\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("INBOX").await.unwrap();
        let copied = session.uid_copy(&[10, 12, 13], "Archive").await.unwrap();
        assert!(session.compound_uid_sets_broken);
        assert_eq!(
            copied,
            Some(CopyUid {
                uid_validity: 8,
                pairs: vec![(10, 100), (12, 101), (13, 102)],
            })
        );
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn purge_each_uid_aborts_if_reselect_detects_changed_uidvalidity() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"Trash\"".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "UID EXPUNGE 7:8".into(),
                "* -1 EXPUNGE\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID STORE 7 +FLAGS.SILENT (\\Deleted)".into(),
                "{tag} OK\r\n".into(),
            ),
            (
                "UID EXPUNGE 7".into(),
                "* -1 EXPUNGE\r\n{tag} OK\r\n".into(),
            ),
            // Reselect reports a DIFFERENT UIDVALIDITY (99 != 5) -> must abort immediately
            // without touching UID 7 or UID 8 in the new generation!
            (
                "SELECT \"Trash\"".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 99]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("Trash").await.unwrap();
        let err = session.uid_expunge(&[7, 8]).await.unwrap_err();
        assert!(matches!(err, ImapError::Mailbox(_)), "{err:?}");
        assert!(session.selected_mailbox.is_none());
        session.logout().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn search_uids_splits_per_run_on_broken_hosts_and_quiet_search_propagates_disconnect() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let mut qq_login = login();
        qq_login.host = "imap.qq.com".into();
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"INBOX\"".into(),
                "* 3 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            (
                "UID SEARCH UID 10".into(),
                "* SEARCH 10\r\n{tag} OK\r\n".into(),
            ),
            (
                "UID SEARCH UID 12:13".into(),
                "* SEARCH 12 13\r\n{tag} OK\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &qq_login).await.unwrap();
        let _ = session.select("INBOX").await.unwrap();
        let found = session.search_uids(&[10, 12, 13], 5).await.unwrap();
        assert_eq!(found, vec![10, 12, 13]);
        session.logout().await.unwrap();
        server.await.unwrap();

        // A disconnect during `search_existing_uids_quiet` after silent-ignore `UID EXPUNGE`
        // must propagate as an unusable connection error, never silently succeed.
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 UIDPLUS\r\n{tag} OK\r\n".into(),
            ),
            (
                "SELECT \"Trash\"".into(),
                "* 2 EXISTS\r\n* OK [UIDVALIDITY 5]\r\n{tag} OK [READ-WRITE]\r\n".into(),
            ),
            ("UID EXPUNGE 10,12".into(), "{tag} OK\r\n".into()),
            ("UID SEARCH UID 10".into(), "* BYE going away\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let _ = session.select("Trash").await.unwrap();
        let err = session.uid_expunge(&[10, 12]).await.unwrap_err();
        assert!(!err.session_usable(), "{err:?}");
        drop(session);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn status_requests_highestmodseq_when_condstore_is_advertised_and_falls_back_on_no() {
        // 1. Server advertises CONDSTORE and returns HIGHESTMODSEQ in STATUS.
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 CONDSTORE UIDPLUS\r\n{tag} OK\r\n".into(),
            ),
            (
                "STATUS \"INBOX\" (MESSAGES UNSEEN UIDNEXT UIDVALIDITY HIGHESTMODSEQ)".into(),
                "* STATUS \"INBOX\" (MESSAGES 10 UNSEEN 2 UIDNEXT 55 UIDVALIDITY 9 HIGHESTMODSEQ 4201)\r\n{tag} OK\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let status = session.status("INBOX").await.unwrap();
        assert_eq!(
            status,
            FolderStatus {
                messages: 10,
                unseen: 2,
                uid_next: Some(55),
                uid_validity: Some(9),
                highest_modseq: Some(4201),
            }
        );
        session.logout().await.unwrap();
        server.await.unwrap();

        // 2. Server advertises CONDSTORE but rejects HIGHESTMODSEQ in STATUS with NO:
        // session falls back to 4-attribute STATUS and remembers not to ask again in this session.
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 CONDSTORE\r\n{tag} OK\r\n".into(),
            ),
            (
                "STATUS \"INBOX\" (MESSAGES UNSEEN UIDNEXT UIDVALIDITY HIGHESTMODSEQ)".into(),
                "{tag} NO STATUS HIGHESTMODSEQ not supported\r\n".into(),
            ),
            (
                "STATUS \"INBOX\" (MESSAGES UNSEEN UIDNEXT UIDVALIDITY)".into(),
                "* STATUS \"INBOX\" (MESSAGES 10 UNSEEN 2 UIDNEXT 55 UIDVALIDITY 9)\r\n{tag} OK\r\n".into(),
            ),
            (
                "STATUS \"Archive\" (MESSAGES UNSEEN UIDNEXT UIDVALIDITY)".into(),
                "* STATUS \"Archive\" (MESSAGES 1 UNSEEN 0 UIDNEXT 2 UIDVALIDITY 10)\r\n{tag} OK\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        let inbox = session.status("INBOX").await.unwrap();
        assert_eq!(inbox.highest_modseq, None);
        assert_eq!(inbox.messages, 10);
        let archive = session.status("Archive").await.unwrap();
        assert_eq!(archive.messages, 1);
        session.logout().await.unwrap();
        server.await.unwrap();

        // 3. A tagged OK without matching STATUS data (`ImapError::Mailbox`) must
        // NOT disable CONDSTORE for subsequent folders in the same session.
        let (client, server) = tokio::io::duplex(64 * 1024);
        let script = vec![
            ("LOGIN".into(), "{tag} OK\r\n".into()),
            (
                "CAPABILITY".into(),
                "* CAPABILITY IMAP4rev1 CONDSTORE\r\n{tag} OK\r\n".into(),
            ),
            (
                "STATUS \"Lossy\" (MESSAGES UNSEEN UIDNEXT UIDVALIDITY HIGHESTMODSEQ)".into(),
                "{tag} OK STATUS completed\r\n".into(),
            ),
            (
                "STATUS \"INBOX\" (MESSAGES UNSEEN UIDNEXT UIDVALIDITY HIGHESTMODSEQ)".into(),
                "* STATUS \"INBOX\" (MESSAGES 4 UNSEEN 1 UIDNEXT 10 UIDVALIDITY 9 HIGHESTMODSEQ 77)\r\n{tag} OK\r\n".into(),
            ),
            ("LOGOUT".into(), "{tag} OK\r\n".into()),
        ];
        let server = tokio::spawn(serve_writable(server, script));
        let mut session = test_session(Box::new(client), &login()).await.unwrap();
        assert!(matches!(
            session.status("Lossy").await,
            Err(ImapError::Mailbox(_))
        ));
        let inbox = session.status("INBOX").await.unwrap();
        assert_eq!(inbox.highest_modseq, Some(77));
        session.logout().await.unwrap();
        server.await.unwrap();
    }
}
