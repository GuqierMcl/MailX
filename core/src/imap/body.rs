//! Bounded reception of one complete message on a disposable IMAP connection.
//!
//! async-imap expands its response buffer from an untrusted literal declaration.
//! This path frames responses itself before passing a complete, bounded response
//! to the existing IMAP parser. It never feeds body responses to that buffer.

use std::collections::HashMap;
use std::ops::Range;
use std::time::Duration;

use async_imap::imap_proto::{AttributeValue, MessageSection, Response, SectionPath, Status};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::time::timeout;

use super::{COMMAND_TIMEOUT, ImapError, ImapLogin, LoginTrace, Session};
#[cfg(test)]
use crate::accounts::types::TlsMode;
use crate::mail::render::MAX_MESSAGE_BYTES;
#[cfg(test)]
use crate::net::BoxedStream;
use crate::net::NetRoute;

mod receive;
pub(super) use receive::{PlaintextGate, ReceiveGuard};
pub(super) const MAX_CONTROL_BYTES: usize = 1024 * 1024;
pub(super) const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_NESTING: usize = 32;
pub(super) const READ_CHUNK: usize = 8 * 1024;
const MAX_BODY_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// The dedicated body connection uses the same route, TLS, greeting and login
/// implementation as synchronization, with a receive gate on every plaintext
/// phase. It does not alter the long-lived synchronization connection.
pub(crate) async fn open_body_session(
    route: &NetRoute,
    login: &ImapLogin,
) -> Result<Session, ImapError> {
    open_body_session_traced(route, login, &LoginTrace::default()).await
}

/// [`open_body_session`], recording in `trace` how far the sign-in got.
pub(crate) async fn open_body_session_traced(
    route: &NetRoute,
    login: &ImapLogin,
    trace: &LoginTrace,
) -> Result<Session, ImapError> {
    Box::pin(super::with_resolved_login(
        route,
        login,
        trace,
        |login| async move {
            let guard = ReceiveGuard::default();
            let result = async {
                // Unlike header sync, the body connection keeps its receive gate for
                // EXAMINE and MIME transfer as well as authentication.
                let (client, _gate) =
                    Box::pin(super::connect_client(route, &login, &guard, trace)).await?;
                let mut session = Box::pin(super::authenticate(client, &login, trace)).await?;
                session.body_guard = Some(guard.clone());
                Ok(session)
            }
            .await;
            guard.check_login(result)
        },
    ))
    .await
}

#[cfg(test)]
pub(crate) async fn test_body_session(
    stream: BoxedStream,
    login: &ImapLogin,
) -> Result<Session, ImapError> {
    let guard = ReceiveGuard::default();
    let (stream, _) = guard.wrap(stream);
    let result = super::test_session(stream, login).await.map(|mut session| {
        session.body_guard = Some(guard.clone());
        session
    });
    guard.check(result)
}

pub(crate) fn prefer_partial(size: Option<u64>, has_attachment: bool) -> bool {
    (has_attachment && size.unwrap_or(u64::MAX) >= 96 * 1024)
        || size.is_some_and(|n| n >= 256 * 1024)
}

impl Session {
    /// Fetches a complete message without changing its read flag. The caller
    /// must first EXAMINE and validate UIDVALIDITY on this independent session.
    ///
    /// `open_body_session` places a receiving gate beneath the library parser.
    /// It validates literal sizes before exposing declarations and never reads
    /// beyond a response boundary. Thus EXAMINE leaves no hidden buffered tail
    /// when this collector takes over. Consuming the session ensures that an
    /// interrupted or rejected body transfer can never contaminate later work.
    #[cfg(test)]
    pub(crate) async fn fetch_message(
        self,
        uid: u32,
        size: Option<u64>,
    ) -> Result<Option<Vec<u8>>, ImapError> {
        self.fetch_message_limited(uid, size, MAX_MESSAGE_BYTES)
            .await
    }

    /// Examines `remote_name` in read-only mode, verifies `uid_validity`, and
    /// fetches up to `payload_limit` bytes. Returns `Ok(None)` when the folder
    /// generation changed or the message UID disappeared.
    pub(crate) async fn examine_and_fetch_limited(
        mut self,
        remote_name: &str,
        uid_validity: u32,
        uid: u32,
        size: Option<u64>,
        payload_limit: usize,
    ) -> Result<Option<Vec<u8>>, ImapError> {
        if self.examine(remote_name).await?.uid_validity != uid_validity {
            return Ok(None);
        }
        self.fetch_message_limited(uid, size, payload_limit).await
    }

    /// The notification path supplies a smaller payload cap. The cap is
    /// enforced against untrusted literal declarations before allocation,
    /// independently of the server's stored RFC822.SIZE hint.
    pub(crate) async fn fetch_message_limited(
        mut self,
        uid: u32,
        size: Option<u64>,
        payload_limit: usize,
    ) -> Result<Option<Vec<u8>>, ImapError> {
        self.fetch_message_limited_reusing(uid, size, payload_limit)
            .await
    }

    pub(crate) fn is_body_reusable(&self) -> bool {
        !self.body_poisoned && self.body_guard.as_ref().is_some_and(ReceiveGuard::is_clean)
    }

    /// Sends NOOP on a parked body connection, both to keep the server and any
    /// NAT or proxy in between from timing it out and to prove that it still
    /// answers. `limit` bounds the whole exchange; the connection stays
    /// reusable only when NOOP completed cleanly within it.
    pub(crate) async fn body_keepalive(&mut self, limit: Duration) -> Result<(), ImapError> {
        if !self.is_body_reusable() {
            return Err(protocol());
        }
        let guard = self.body_guard.clone().ok_or_else(protocol)?;
        guard.reset_budget();
        self.body_poisoned = true;
        let result = timeout(limit, self.checked_command::<()>("NOOP", |_, _| Ok(None)))
            .await
            .map_err(|_| ImapError::Timeout)
            .and_then(|result| result);
        if result.is_ok() && guard.is_clean() {
            self.body_poisoned = false;
        }
        result.map(|_| ())
    }

    #[cfg(test)]
    pub(crate) async fn fetch_message_content_reusing(
        &mut self,
        uid: u32,
        size: Option<u64>,
        has_attachment: bool,
        force_full: bool,
    ) -> Result<Option<FetchedBody>, ContentFetchError> {
        self.fetch_message_content_reusing_with_progress(
            uid,
            size,
            has_attachment,
            force_full,
            None,
        )
        .await
    }

    pub(crate) async fn fetch_message_content_reusing_with_progress(
        &mut self,
        uid: u32,
        size: Option<u64>,
        has_attachment: bool,
        force_full: bool,
        on_progress: Option<BodyProgressSink<'_>>,
    ) -> Result<Option<FetchedBody>, ContentFetchError> {
        if !self.is_body_reusable() {
            return Err(ContentFetchError::Imap(protocol()));
        }
        if !force_full && prefer_partial(size, has_attachment) {
            if uid == 0 {
                return Err(ContentFetchError::Imap(protocol()));
            }
            self.body_tag = self.body_tag.wrapping_add(1).max(1);
            let guard = self
                .body_guard
                .clone()
                .ok_or_else(|| ContentFetchError::Imap(protocol()))?;
            guard.reset_budget();
            self.body_poisoned = true;
            let query = timeout(
                body_timeout(size),
                fetch_bodystructure(
                    self.inner.get_mut(),
                    &format!("MAILXB{}", self.body_tag),
                    uid,
                ),
            )
            .await
            .map_err(|_| ContentFetchError::Imap(ImapError::Timeout))?;
            let checked = guard.check(query);
            if matches!(checked, Ok(_) | Err(ImapError::Rejected)) && guard.is_clean() {
                self.body_poisoned = false;
            }
            match checked {
                Ok(BodyStructureOutcome::Found(structure)) => match partial_plan(&structure) {
                    Ok(Some(plan)) => {
                        self.body_tag = self.body_tag.wrapping_add(1).max(1);
                        guard.reset_budget();
                        self.body_poisoned = true;
                        let fetched = timeout(
                            body_timeout(size),
                            fetch_sections(
                                self.inner.get_mut(),
                                &format!("MAILXB{}", self.body_tag),
                                uid,
                                &plan.sections,
                                Limits::default(),
                            ),
                        )
                        .await
                        .map_err(|_| ContentFetchError::Imap(ImapError::Timeout))?;
                        let checked_sections = guard.check(fetched);
                        if matches!(checked_sections, Ok(_) | Err(ImapError::Rejected))
                            && guard.is_clean()
                        {
                            self.body_poisoned = false;
                        }
                        match checked_sections {
                            Ok(Some(parts)) => match synthesize_partial(&plan, &parts) {
                                Ok(raw) => {
                                    let bytes_received =
                                        parts.values().map(|part| part.len() as u64).sum();
                                    return Ok(Some(FetchedBody {
                                        raw,
                                        is_partial: true,
                                        bytes_received,
                                    }));
                                }
                                Err(ImapError::TooLarge) => {
                                    return Err(ContentFetchError::Imap(ImapError::TooLarge));
                                }
                                Err(_) if !self.is_body_reusable() => {
                                    return Err(ContentFetchError::FallbackFreshSession);
                                }
                                Err(_) => {}
                            },
                            Ok(None) | Err(ImapError::Rejected) => {
                                if !self.is_body_reusable() {
                                    return Err(ContentFetchError::FallbackFreshSession);
                                }
                            }
                            Err(ImapError::Protocol(_)) => {
                                return Err(ContentFetchError::FallbackFreshSession);
                            }
                            Err(error) => return Err(ContentFetchError::Imap(error)),
                        }
                    }
                    Ok(None) | Err(_) => {
                        if !self.is_body_reusable() {
                            return Err(ContentFetchError::FallbackFreshSession);
                        }
                    }
                },
                Ok(BodyStructureOutcome::Missing) => {
                    if !self.is_body_reusable() {
                        return Err(ContentFetchError::FallbackFreshSession);
                    }
                    return Ok(None);
                }
                Ok(BodyStructureOutcome::Fallback) | Err(ImapError::Rejected) => {
                    if !self.is_body_reusable() {
                        return Err(ContentFetchError::FallbackFreshSession);
                    }
                }
                Err(ImapError::Protocol(_)) => {
                    return Err(ContentFetchError::FallbackFreshSession);
                }
                Err(error) => return Err(ContentFetchError::Imap(error)),
            }
        }
        if !self.is_body_reusable() {
            return Err(ContentFetchError::FallbackFreshSession);
        }
        self.fetch_message_limited_reusing_with_progress(uid, size, MAX_MESSAGE_BYTES, on_progress)
            .await
            .map_err(ContentFetchError::Imap)
            .map(|raw| {
                raw.map(|raw| FetchedBody {
                    bytes_received: raw.len() as u64,
                    raw,
                    is_partial: false,
                })
            })
    }

    pub(crate) async fn fetch_message_limited_reusing(
        &mut self,
        uid: u32,
        size: Option<u64>,
        payload_limit: usize,
    ) -> Result<Option<Vec<u8>>, ImapError> {
        self.fetch_message_limited_reusing_with_progress(uid, size, payload_limit, None)
            .await
    }

    pub(crate) async fn fetch_message_limited_reusing_with_progress(
        &mut self,
        uid: u32,
        size: Option<u64>,
        payload_limit: usize,
        on_progress: Option<BodyProgressSink<'_>>,
    ) -> Result<Option<Vec<u8>>, ImapError> {
        if !self.is_body_reusable() || uid == 0 {
            return Err(protocol());
        }
        let payload_limit = payload_limit.min(MAX_MESSAGE_BYTES);
        if payload_limit == 0 || size.is_some_and(|value| value > payload_limit as u64) {
            return Err(ImapError::TooLarge);
        }
        let guard = self.body_guard.clone().ok_or_else(protocol)?;
        self.body_tag = self.body_tag.wrapping_add(1).max(1);
        let tag = format!("MAILXB{}", self.body_tag);
        guard.reset_budget();
        self.body_poisoned = true;
        let result = timeout(
            body_timeout(size),
            fetch_with_progress(
                self.inner.get_mut(),
                &tag,
                uid,
                Limits {
                    payload: payload_limit,
                    ..Limits::default()
                },
                size,
                on_progress,
            ),
        )
        .await
        .map_err(|_| ImapError::Timeout)?;
        let checked = guard.check(result);
        if matches!(checked, Ok(_) | Err(ImapError::Rejected)) && guard.is_clean() {
            self.body_poisoned = false;
        }
        checked
    }

    /// Fetches one MIME section (a deferred attachment stub) of the message on
    /// an EXAMINE'd body session without requesting `BODY.PEEK[]`. Returns
    /// `Ok(None)` when the UID vanished from the folder.
    pub(crate) async fn fetch_section(
        &mut self,
        uid: u32,
        section: &str,
        size_hint: Option<u64>,
    ) -> Result<Option<Vec<u8>>, ImapError> {
        if !self.is_body_reusable() || uid == 0 {
            return Err(protocol());
        }
        let guard = self.body_guard.clone().ok_or_else(protocol)?;
        self.body_tag = self.body_tag.wrapping_add(1).max(1);
        let tag = format!("MAILXB{}", self.body_tag);
        let limits = Limits {
            payload: crate::mail::render::MAX_ATTACHMENT_SECTION_BYTES,
            ..Limits::default()
        };
        guard.reset_budget_with_payload_limit(limits.payload);
        self.body_poisoned = true;
        let result = timeout(
            body_timeout(size_hint),
            fetch_sections(
                self.inner.get_mut(),
                &tag,
                uid,
                &[section.to_owned()],
                limits,
            ),
        )
        .await
        .map_err(|_| ImapError::Timeout)?;
        let checked = guard.check(result);
        if matches!(checked, Ok(_) | Err(ImapError::Rejected)) && guard.is_clean() {
            self.body_poisoned = false;
            guard.reset_budget();
        }
        checked.map(|sections| sections.and_then(|mut parts| parts.remove(section)))
    }

    /// Fetches one MIME section (a deferred attachment stub) and hands its
    /// literal to `sink` while it arrives, without buffering the payload.
    pub(crate) async fn fetch_section_streaming(
        &mut self,
        uid: u32,
        section: &str,
        size_hint: Option<u64>,
        sink: &mut dyn crate::app::AttachmentSink,
    ) -> Result<(), SectionStreamError> {
        if !self.is_body_reusable() || uid == 0 {
            return Err(SectionStreamError::Imap(protocol()));
        }
        let guard = self
            .body_guard
            .clone()
            .ok_or_else(|| SectionStreamError::Imap(protocol()))?;
        self.body_tag = self.body_tag.wrapping_add(1).max(1);
        let tag = format!("MAILXB{}", self.body_tag);
        let limits = Limits {
            payload: usize::try_from(crate::mail::render::MAX_STREAMED_ATTACHMENT_SECTION_BYTES)
                .unwrap_or(usize::MAX),
            ..Limits::default()
        };
        guard.reset_budget_with_payload_limit(limits.payload);
        self.body_poisoned = true;
        let result = timeout(
            body_timeout(size_hint),
            fetch_section_streaming(self.inner.get_mut(), &tag, uid, section, limits, sink),
        )
        .await
        .map_err(|_| SectionStreamError::Imap(ImapError::Timeout))?;
        match result {
            Err(SectionStreamError::Sink(error)) => Err(SectionStreamError::Sink(error)),
            outcome => {
                let imap_result = match outcome {
                    Ok(()) => Ok(()),
                    Err(SectionStreamError::Imap(error)) => Err(error),
                    Err(SectionStreamError::Sink(_)) => unreachable!(),
                };
                let checked = guard.check(imap_result);
                if matches!(checked, Ok(_) | Err(ImapError::Rejected)) && guard.is_clean() {
                    self.body_poisoned = false;
                    guard.reset_budget();
                }
                checked.map_err(SectionStreamError::Imap)
            }
        }
    }
}

#[derive(Debug)]
pub(crate) enum SectionStreamError {
    Imap(ImapError),
    Sink(crate::AppError),
}

pub(crate) trait BodyProgress: Send {
    fn on_progress(&mut self, downloaded_bytes: u64, total_bytes: Option<u64>);
}

pub(crate) type BodyProgressSink<'a> = &'a mut (dyn BodyProgress + 'static);

pub(crate) struct FetchedBody {
    pub raw: Vec<u8>,
    pub is_partial: bool,
    pub bytes_received: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ContentFetchError {
    Imap(ImapError),
    /// A partial `BODYSTRUCTURE` / section fetch encountered an un-drained or
    /// protocol error; callers must discard this connection and retry full
    /// `BODY.PEEK[]` on a fresh session.
    FallbackFreshSession,
}

fn body_timeout(size: Option<u64>) -> Duration {
    size.map(|size| Duration::from_secs(size.div_ceil(64 * 1024)))
        .unwrap_or(MAX_BODY_TIMEOUT)
        .clamp(COMMAND_TIMEOUT, MAX_BODY_TIMEOUT)
}

#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub(super) payload: usize,
    pub(super) control: usize,
    pub(super) line: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            payload: MAX_MESSAGE_BYTES,
            control: MAX_CONTROL_BYTES,
            line: MAX_LINE_BYTES,
        }
    }
}

#[derive(Default)]
pub(super) struct Budget {
    declared: usize,
    received: usize,
    control: usize,
}

#[cfg(test)]
async fn fetch<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    tag: &str,
    uid: u32,
    limits: Limits,
) -> Result<Option<Vec<u8>>, ImapError> {
    fetch_with_progress(stream, tag, uid, limits, None, None).await
}

async fn fetch_with_progress<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    tag: &str,
    uid: u32,
    limits: Limits,
    size_hint: Option<u64>,
    mut on_progress: Option<BodyProgressSink<'_>>,
) -> Result<Option<Vec<u8>>, ImapError> {
    let command = format!("{tag} UID FETCH {uid} (UID BODY.PEEK[])\r\n");
    stream
        .write_all(command.as_bytes())
        .await
        .map_err(|_| network())?;
    stream.flush().await.map_err(|_| network())?;
    let mut reader = BufReader::with_capacity(READ_CHUNK, stream);
    let mut budget = Budget::default();
    let mut body = None;
    let mut saw_flags = false;
    loop {
        let mut raw = read_response_with_progress(
            &mut reader,
            &mut budget,
            limits,
            size_hint,
            on_progress.as_deref_mut(),
        )
        .await?;
        match classify_response(&raw, tag, uid)? {
            Reply::Body { range, quoted } => {
                if body.is_some() {
                    return Err(protocol());
                }
                if range.len() > limits.payload {
                    return Err(ImapError::TooLarge);
                }
                // The parser borrows literals from raw. Reuse that allocation
                // rather than retaining both the full response and a body copy.
                let length = range.len();
                raw.copy_within(range, 0);
                raw.truncate(length);
                if quoted {
                    unescape_quoted(&mut raw);
                }
                body = Some(raw);
            }
            Reply::Flags => saw_flags = true,
            // A flags-only reply without a body is still retryable. Returning
            // None would mark the message stale and prevent another fetch.
            Reply::Complete if saw_flags && body.is_none() => return Err(protocol()),
            Reply::Complete => return Ok(body),
            Reply::Unsolicited => {}
        }
    }
}

enum BodyStructureOutcome {
    Found(Vec<u8>),
    Fallback,
    Missing,
}

enum UntaggedBodyStructure {
    NotFetch,
    UnrelatedFetch,
    MissingAttr,
    Structure(Vec<u8>),
}

async fn fetch_bodystructure<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    tag: &str,
    uid: u32,
) -> Result<BodyStructureOutcome, ImapError> {
    stream
        .write_all(format!("{tag} UID FETCH {uid} (UID BODYSTRUCTURE)\r\n").as_bytes())
        .await
        .map_err(|_| network())?;
    stream.flush().await.map_err(|_| network())?;
    let mut reader = BufReader::with_capacity(READ_CHUNK, stream);
    let mut budget = Budget::default();
    let mut structure = None;
    let mut saw_missing_attr = false;
    let mut parse_failed = false;
    loop {
        let raw = read_response(&mut reader, &mut budget, Limits::default()).await?;
        if let Ok(([], response)) = Response::parse(&raw) {
            if super::policy::response(&response) {
                return Err(ImapError::ProviderPolicy);
            }
            if matches!(
                response,
                Response::Continue(_)
                    | Response::Data {
                        status: Status::Bye,
                        ..
                    }
            ) {
                return Err(protocol());
            }
        }
        if let Some(status) = tagged_status(&raw, tag) {
            return match status {
                Status::Ok => Ok(if parse_failed {
                    BodyStructureOutcome::Fallback
                } else if let Some(structure) = structure {
                    BodyStructureOutcome::Found(structure)
                } else if saw_missing_attr {
                    BodyStructureOutcome::Fallback
                } else {
                    BodyStructureOutcome::Missing
                }),
                Status::No | Status::Bad => Err(ImapError::Rejected),
                _ => Err(protocol()),
            };
        }
        if raw.first().copied() != Some(b'*') {
            return Err(protocol());
        }
        match bodystructure_response(&raw, uid) {
            Ok(UntaggedBodyStructure::Structure(value)) => {
                if structure.replace(value).is_some() {
                    parse_failed = true;
                }
            }
            Ok(UntaggedBodyStructure::MissingAttr) => {
                saw_missing_attr = true;
            }
            Ok(UntaggedBodyStructure::NotFetch | UntaggedBodyStructure::UnrelatedFetch) => {}
            // Drain remaining untagged responses through the tagged completion
            // line so a quirky BODYSTRUCTURE never leaves bytes on the socket.
            Err(_) => parse_failed = true,
        }
    }
}

fn tagged_status(raw: &[u8], tag: &str) -> Option<Status> {
    let line_end = raw
        .windows(2)
        .position(|window| window == b"\r\n")
        .unwrap_or(raw.len());
    let line = std::str::from_utf8(&raw[..line_end]).ok()?;
    let mut fields = line.split_ascii_whitespace();
    (fields.next()? == tag).then_some(())?;
    match fields.next()?.to_ascii_uppercase().as_str() {
        "OK" => Some(Status::Ok),
        "NO" => Some(Status::No),
        "BAD" => Some(Status::Bad),
        _ => None,
    }
}

fn bodystructure_response(raw: &[u8], uid: u32) -> Result<UntaggedBodyStructure, ImapError> {
    if !raw.starts_with(b"* ") {
        return Ok(UntaggedBodyStructure::NotFetch);
    }
    let mut cursor = 2;
    skip_horizontal_space(raw, &mut cursor);
    let seq_start = cursor;
    while raw.get(cursor).is_some_and(u8::is_ascii_digit) {
        cursor += 1;
    }
    if cursor == seq_start || raw.get(cursor) != Some(&b' ') {
        return Ok(UntaggedBodyStructure::NotFetch);
    }
    skip_horizontal_space(raw, &mut cursor);
    if !raw
        .get(cursor..cursor + 5)
        .is_some_and(|word| word.eq_ignore_ascii_case(b"FETCH"))
    {
        return Ok(UntaggedBodyStructure::NotFetch);
    }
    cursor += 5;
    skip_horizontal_space(raw, &mut cursor);
    if raw.get(cursor) != Some(&b'(') {
        return Ok(UntaggedBodyStructure::NotFetch);
    }
    cursor += 1;

    let mut found_uid = None;
    let mut structure_range: Option<Range<usize>> = None;
    loop {
        skip_space(raw, &mut cursor);
        if raw.get(cursor) == Some(&b')') {
            cursor += 1;
            skip_horizontal_space(raw, &mut cursor);
            if raw.get(cursor..) != Some(b"\r\n") {
                return Err(protocol());
            }
            return match structure_range {
                Some(range) if found_uid == Some(uid) => {
                    Ok(UntaggedBodyStructure::Structure(raw[range].to_vec()))
                }
                Some(_) => Err(protocol()),
                None if found_uid.is_some_and(|found| found != uid) => {
                    Ok(UntaggedBodyStructure::UnrelatedFetch)
                }
                None => Ok(UntaggedBodyStructure::MissingAttr),
            };
        }
        let attr_name = read_fetch_attr_name(raw, &mut cursor)?;
        skip_space(raw, &mut cursor);
        let val_start = cursor;
        skip_imap_value(raw, &mut cursor)?;
        let val_end = cursor;
        if attr_name.eq_ignore_ascii_case(b"UID") {
            let parsed = std::str::from_utf8(&raw[val_start..val_end])
                .ok()
                .and_then(|text| text.parse::<u32>().ok())
                .ok_or_else(protocol)?;
            if found_uid.replace(parsed).is_some() {
                return Err(protocol());
            }
        } else if attr_name.eq_ignore_ascii_case(b"BODYSTRUCTURE") {
            if raw.get(val_start) != Some(&b'(') || structure_range.is_some() {
                return Err(protocol());
            }
            structure_range = Some(val_start..val_end);
        }
    }
}

fn skip_horizontal_space(bytes: &[u8], cursor: &mut usize) {
    while bytes
        .get(*cursor)
        .is_some_and(|byte| matches!(*byte, b' ' | b'\t'))
    {
        *cursor += 1;
    }
}

fn read_fetch_attr_name<'a>(bytes: &'a [u8], cursor: &mut usize) -> Result<&'a [u8], ImapError> {
    let start = *cursor;
    let mut brackets = 0usize;
    while let Some(&byte) = bytes.get(*cursor) {
        if brackets > 0 {
            if byte == b']' {
                brackets -= 1;
            } else if byte == b'[' {
                brackets += 1;
            }
            *cursor += 1;
            continue;
        }
        if byte == b'[' {
            brackets += 1;
            *cursor += 1;
            continue;
        }
        if byte.is_ascii_whitespace() || matches!(byte, b'(' | b')' | b'"' | b'{') {
            break;
        }
        *cursor += 1;
    }
    if *cursor == start || brackets != 0 {
        return Err(protocol());
    }
    Ok(&bytes[start..*cursor])
}

fn skip_imap_value(bytes: &[u8], cursor: &mut usize) -> Result<(), ImapError> {
    match bytes.get(*cursor).copied().ok_or_else(protocol)? {
        b'(' => {
            let mut depth = 0usize;
            while *cursor < bytes.len() {
                match bytes[*cursor] {
                    b'(' => {
                        depth += 1;
                        if depth > MAX_NESTING {
                            return Err(protocol());
                        }
                        *cursor += 1;
                    }
                    b')' => {
                        depth = depth.checked_sub(1).ok_or_else(protocol)?;
                        *cursor += 1;
                        if depth == 0 {
                            return Ok(());
                        }
                    }
                    b'"' => {
                        *cursor += 1;
                        loop {
                            let byte = *bytes.get(*cursor).ok_or_else(protocol)?;
                            *cursor += 1;
                            if byte == b'\\' {
                                bytes.get(*cursor).ok_or_else(protocol)?;
                                *cursor += 1;
                            } else if byte == b'"' {
                                break;
                            }
                        }
                    }
                    b'{' => {
                        parse_literal_range(bytes, cursor)?;
                    }
                    _ => {
                        *cursor += 1;
                    }
                }
            }
            Err(protocol())
        }
        b'"' => {
            *cursor += 1;
            loop {
                let byte = *bytes.get(*cursor).ok_or_else(protocol)?;
                *cursor += 1;
                if byte == b'\\' {
                    bytes.get(*cursor).ok_or_else(protocol)?;
                    *cursor += 1;
                } else if byte == b'"' {
                    return Ok(());
                }
            }
        }
        b'{' => {
            parse_literal_range(bytes, cursor)?;
            Ok(())
        }
        b')' => Err(protocol()),
        _ => {
            let start = *cursor;
            while bytes.get(*cursor).is_some_and(|byte| {
                !byte.is_ascii_whitespace() && !matches!(*byte, b'(' | b')' | b'"' | b'{')
            }) {
                *cursor += 1;
            }
            if *cursor == start {
                return Err(protocol());
            }
            Ok(())
        }
    }
}

fn parse_literal_range(bytes: &[u8], cursor: &mut usize) -> Result<(usize, usize), ImapError> {
    if bytes.get(*cursor) != Some(&b'{') {
        return Err(protocol());
    }
    let rest = bytes.get(*cursor + 1..).ok_or_else(protocol)?;
    let brace_offset = rest
        .windows(3)
        .position(|window| window == b"}\r\n")
        .ok_or_else(protocol)?;
    let digits = &rest[..brace_offset];
    let digits = digits.strip_suffix(b"+").unwrap_or(digits);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(protocol());
    }
    let length = digits.iter().try_fold(0usize, |number, digit| {
        number
            .checked_mul(10)
            .and_then(|number| number.checked_add(usize::from(*digit - b'0')))
            .ok_or(ImapError::TooLarge)
    })?;
    let start = (*cursor + 1)
        .checked_add(brace_offset + 3)
        .ok_or_else(protocol)?;
    let end = start
        .checked_add(length)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(protocol)?;
    *cursor = end;
    Ok((start, end))
}

async fn fetch_sections<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    tag: &str,
    uid: u32,
    sections: &[String],
    limits: Limits,
) -> Result<Option<HashMap<String, Vec<u8>>>, ImapError> {
    let requested = sections
        .iter()
        .map(|section| format!("BODY.PEEK[{section}]"))
        .collect::<Vec<_>>()
        .join(" ");
    stream
        .write_all(format!("{tag} UID FETCH {uid} (UID {requested})\r\n").as_bytes())
        .await
        .map_err(|_| network())?;
    stream.flush().await.map_err(|_| network())?;
    let mut reader = BufReader::with_capacity(READ_CHUNK, stream);
    let mut budget = Budget::default();
    let mut bodies = HashMap::new();
    loop {
        let raw = read_response(&mut reader, &mut budget, limits).await?;
        match classify_sections(&raw, tag, uid)? {
            SectionReply::Bodies(values) => {
                for (section, range, quoted) in values {
                    if !sections.contains(&section) || bodies.contains_key(&section) {
                        return Err(protocol());
                    }
                    let mut value = raw[range].to_vec();
                    if quoted {
                        unescape_quoted(&mut value);
                    }
                    bodies.insert(section, value);
                }
            }
            SectionReply::Complete => {
                if sections.iter().any(|section| !bodies.contains_key(section)) {
                    return Ok(None);
                }
                return Ok(Some(bodies));
            }
            SectionReply::Unsolicited => {}
        }
    }
}

/// Reads one section response and hands the literal to `sink` while it
/// arrives; the payload is never buffered.
async fn fetch_section_streaming<S>(
    stream: &mut S,
    tag: &str,
    uid: u32,
    section: &str,
    limits: Limits,
    sink: &mut dyn crate::app::AttachmentSink,
) -> Result<(), SectionStreamError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    stream
        .write_all(format!("{tag} UID FETCH {uid} (UID BODY.PEEK[{section}])\r\n").as_bytes())
        .await
        .map_err(|_| SectionStreamError::Imap(network()))?;
    stream
        .flush()
        .await
        .map_err(|_| SectionStreamError::Imap(network()))?;
    let mut reader = BufReader::with_capacity(READ_CHUNK, stream);
    let mut budget = Budget::default();
    let mut nesting = 0usize;
    let mut chunk = [0u8; READ_CHUNK];
    let mut delivered = false;
    let mut pending_head: Option<Vec<u8>> = None;
    loop {
        let line = read_line(&mut reader, &mut budget, limits)
            .await
            .map_err(SectionStreamError::Imap)?;
        if let Some(length) =
            literal_length(&line, &mut nesting).map_err(SectionStreamError::Imap)?
        {
            if delivered || pending_head.is_some() {
                return Err(SectionStreamError::Imap(protocol()));
            }
            // Only the requested section may carry the payload: validate the
            // response head before a single byte reaches the sink, then keep
            // the empty-literal prefix so the actual tail line (including any
            // trailing `UID`) is verified once the literal ends.
            let head_prefix = probe_section_literal(&line, tag, uid, section)
                .map_err(SectionStreamError::Imap)?;
            budget.declared = budget
                .declared
                .checked_add(length)
                .filter(|value| *value <= limits.payload)
                .ok_or(SectionStreamError::Imap(ImapError::TooLarge))?;
            let mut remaining = length;
            while remaining > 0 {
                let requested = remaining.min(chunk.len());
                let received = reader
                    .read(&mut chunk[..requested])
                    .await
                    .map_err(|_| SectionStreamError::Imap(network()))?;
                if received == 0 {
                    return Err(SectionStreamError::Imap(protocol()));
                }
                budget.received = budget
                    .received
                    .checked_add(received)
                    .filter(|value| *value <= limits.payload)
                    .ok_or(SectionStreamError::Imap(ImapError::TooLarge))?;
                sink.on_chunk(&chunk[..received])
                    .await
                    .map_err(SectionStreamError::Sink)?;
                remaining -= received;
            }
            pending_head = Some(head_prefix);
            continue;
        }
        nesting = 0;
        if let Some(mut head) = pending_head.take() {
            head.extend_from_slice(&line);
            match classify_sections(&head, tag, uid).map_err(SectionStreamError::Imap)? {
                SectionReply::Bodies(values)
                    if values.len() == 1
                        && values[0].0 == section
                        && values[0].1.is_empty()
                        && !values[0].2 =>
                {
                    delivered = true;
                    continue;
                }
                _ => return Err(SectionStreamError::Imap(protocol())),
            }
        }
        if line.starts_with(tag.as_bytes()) && line.get(tag.len()) == Some(&b' ') {
            return match classify_sections(&line, tag, uid).map_err(SectionStreamError::Imap)? {
                SectionReply::Complete if delivered => Ok(()),
                _ => Err(SectionStreamError::Imap(protocol())),
            };
        }
        if line.starts_with(b"* ") {
            match classify_sections(&line, tag, uid).map_err(SectionStreamError::Imap)? {
                SectionReply::Unsolicited => {}
                SectionReply::Bodies(values)
                    if !delivered && values.len() == 1 && values[0].0 == section =>
                {
                    let mut value = line[values[0].1.clone()].to_vec();
                    if values[0].2 {
                        unescape_quoted(&mut value);
                    }
                    budget.declared = budget
                        .declared
                        .checked_add(value.len())
                        .filter(|v| *v <= limits.payload)
                        .ok_or(SectionStreamError::Imap(ImapError::TooLarge))?;
                    budget.received = budget
                        .received
                        .checked_add(value.len())
                        .filter(|v| *v <= limits.payload)
                        .ok_or(SectionStreamError::Imap(ImapError::TooLarge))?;
                    if !value.is_empty() {
                        sink.on_chunk(&value)
                            .await
                            .map_err(SectionStreamError::Sink)?;
                    }
                    delivered = true;
                }
                _ => return Err(SectionStreamError::Imap(protocol())),
            }
            continue;
        }
        return Err(SectionStreamError::Imap(protocol()));
    }
}

/// Checks that a literal head line describes the requested section and returns
/// the head with its literal length replaced by `{0}\r\n` so the caller can
/// append and validate the actual tail line (including any trailing `UID`)
/// once the literal finishes.
fn probe_section_literal(
    line: &[u8],
    tag: &str,
    uid: u32,
    section: &str,
) -> Result<Vec<u8>, ImapError> {
    let marker = line
        .iter()
        .rposition(|byte| *byte == b'{')
        .ok_or_else(protocol)?;
    let mut head_prefix = Vec::with_capacity(marker + 5);
    head_prefix.extend_from_slice(&line[..marker]);
    head_prefix.extend_from_slice(b"{0}\r\n");
    for trailing_uid in [None, Some(uid)] {
        let mut probe = Vec::with_capacity(head_prefix.len() + 32);
        probe.extend_from_slice(&head_prefix);
        if let Some(uid) = trailing_uid {
            probe.extend_from_slice(format!(" UID {uid}").as_bytes());
        }
        probe.extend_from_slice(b")\r\n");
        if let Ok(SectionReply::Bodies(values)) = classify_sections(&probe, tag, uid)
            && values.len() == 1
            && values[0].0 == section
            && values[0].1.is_empty()
        {
            return Ok(head_prefix);
        }
    }
    Err(protocol())
}

enum SectionReply {
    Bodies(Vec<(String, Range<usize>, bool)>),
    Complete,
    Unsolicited,
}

#[derive(Clone)]
enum Sexp {
    List(Vec<Sexp>),
    Text(String),
    Nil,
}

#[derive(Clone)]
enum MimeNode {
    Multipart {
        subtype: String,
        boundary: String,
        children: Vec<MimeNode>,
    },
    Leaf {
        section: String,
        headers: String,
        deferred_size: Option<u64>,
    },
}

struct PartialPlan {
    root: MimeNode,
    sections: Vec<String>,
}

fn partial_plan(bytes: &[u8]) -> Result<Option<PartialPlan>, ImapError> {
    if bytes.len() > MAX_CONTROL_BYTES {
        return Err(ImapError::TooLarge);
    }
    let mut cursor = 0;
    let value = parse_sexp(bytes, &mut cursor, 0)?;
    skip_space(bytes, &mut cursor);
    if cursor != bytes.len() {
        return Ok(None);
    }
    let mut sections = vec!["HEADER".to_owned()];
    let mut deferred_total = 0u64;
    let root = match parse_mime_node(
        &value,
        String::new(),
        false,
        &mut sections,
        &mut deferred_total,
    ) {
        Ok(root) => root,
        Err(_) => return Ok(None),
    };
    if deferred_total < 64 * 1024 {
        return Ok(None);
    }
    Ok(Some(PartialPlan { root, sections }))
}

fn parse_mime_node(
    value: &Sexp,
    prefix: String,
    in_related: bool,
    sections: &mut Vec<String>,
    deferred_total: &mut u64,
) -> Result<MimeNode, ImapError> {
    let Sexp::List(values) = value else {
        return Err(protocol());
    };
    if values
        .first()
        .is_some_and(|value| matches!(value, Sexp::List(_)))
    {
        let mut child_count = 0;
        while values
            .get(child_count)
            .is_some_and(|value| matches!(value, Sexp::List(_)))
        {
            child_count += 1;
        }
        let subtype = text(values.get(child_count).ok_or_else(protocol)?)?.to_ascii_lowercase();
        if matches!(subtype.as_str(), "encrypted" | "signed") {
            return Err(protocol());
        }
        let boundary = parse_params(values.get(child_count + 1))
            .into_iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("BOUNDARY"))
            .map(|(_, value)| value)
            .filter(|boundary| !boundary.is_empty() && !boundary.contains(['\r', '\n']))
            .ok_or_else(protocol)?;
        let child_in_related = in_related || subtype == "related";
        let mut children = Vec::with_capacity(child_count);
        for (index, item) in values.iter().take(child_count).enumerate() {
            let section = if prefix.is_empty() {
                (index + 1).to_string()
            } else {
                format!("{prefix}.{}", index + 1)
            };
            children.push(parse_mime_node(
                item,
                section,
                child_in_related,
                sections,
                deferred_total,
            )?);
        }
        return Ok(MimeNode::Multipart {
            subtype,
            boundary,
            children,
        });
    }
    let kind = text(values.first().ok_or_else(protocol)?)?.to_ascii_lowercase();
    let subtype = text(values.get(1).ok_or_else(protocol)?)?.to_ascii_lowercase();
    if !is_mime_token(&kind)
        || !is_mime_token(&subtype)
        || (kind == "message" && matches!(subtype.as_str(), "rfc822" | "global"))
        || (kind == "application"
            && matches!(
                subtype.as_str(),
                "pgp-encrypted"
                    | "pgp-signature"
                    | "pgp-keys"
                    | "pkcs7-mime"
                    | "x-pkcs7-mime"
                    | "pkcs7-signature"
                    | "x-pkcs7-signature"
            ))
    {
        return Err(protocol());
    }
    let section = if prefix.is_empty() {
        "1".to_owned()
    } else {
        prefix
    };
    let params = parse_params(values.get(2));
    let content_id = optional_text(values.get(3))
        .map(|value| clean_header_value(&value))
        .filter(|value| !value.is_empty());
    let encoding = optional_text(values.get(5))
        .map(|value| clean_header_value(&value))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "7bit".to_owned());
    let octets = optional_text(values.get(6))
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(protocol)?;
    let ext_start = if kind == "text" { 8 } else { 7 };
    let mut disposition = values.get(ext_start + 1).and_then(|value| {
        let Sexp::List(items) = value else {
            return None;
        };
        let name = optional_text(items.first())?;
        matches!(name.to_ascii_uppercase().as_str(), "INLINE" | "ATTACHMENT")
            .then(|| (name, parse_params(items.get(1))))
    });
    let content_location = optional_text(values.get(ext_start + 3))
        .map(|value| clean_header_value(&value))
        .filter(|value| !value.is_empty());
    let disposition_name = disposition
        .as_ref()
        .map(|(name, _)| name.to_ascii_uppercase());
    let inline_resource = in_related
        || disposition_name.as_deref() == Some("INLINE")
        || content_id.is_some()
        || content_location.is_some();
    let attachment = disposition_name.as_deref() == Some("ATTACHMENT");
    let has_ics_filename = params
        .iter()
        .chain(
            disposition
                .as_ref()
                .map(|(_, params)| params.as_slice())
                .unwrap_or(&[]),
        )
        .any(|(key, value)| {
            let key_lower = key.to_ascii_lowercase();
            (key_lower == "name"
                || key_lower == "filename"
                || key_lower.starts_with("name*")
                || key_lower.starts_with("filename*"))
                && value.to_ascii_lowercase().ends_with(".ics")
        });
    let keep_calendar = ((kind == "text" && subtype == "calendar")
        || (kind == "application" && matches!(subtype.as_str(), "ics" | "icalendar"))
        || has_ics_filename)
        && octets <= crate::mail::calendar::MAX_ICS_PART_BYTES as u64;
    let defer =
        !inline_resource && !keep_calendar && (attachment || kind != "text") && octets >= 16 * 1024;
    if defer && disposition.is_none() {
        let filename = params
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("NAME"))
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| "attachment".to_owned());
        disposition = Some((
            "ATTACHMENT".to_owned(),
            vec![("FILENAME".to_owned(), filename)],
        ));
    }
    let deferred_size = defer.then(|| {
        if encoding.eq_ignore_ascii_case("base64") {
            octets.saturating_mul(3) / 4
        } else {
            octets
        }
    });
    if deferred_size.is_some() {
        *deferred_total = deferred_total.saturating_add(octets);
    } else {
        sections.push(section.clone());
    }
    let mut content_type = format!("{kind}/{subtype}");
    for (key, value) in params {
        append_mime_param(&mut content_type, &key, &value);
    }
    let mut headers = format!("Content-Type: {content_type}");
    if let Some(id) = content_id {
        headers.push_str(&format!("\r\nContent-ID: {id}"));
    }
    if let Some(location) = content_location {
        headers.push_str(&format!("\r\nContent-Location: {location}"));
    }
    headers.push_str(&format!("\r\nContent-Transfer-Encoding: {encoding}"));
    if let Some((name, params)) = disposition {
        headers.push_str(&format!(
            "\r\nContent-Disposition: {}",
            name.to_ascii_lowercase()
        ));
        for (key, value) in params {
            append_mime_param(&mut headers, &key, &value);
        }
    }
    if let Some(size) = deferred_size {
        headers.push_str(&format!("\r\nX-MailX-Deferred-Attachment: {size}"));
        // The section path lets an on-demand fetch ask the server for just
        // this part later instead of downloading the whole message.
        headers.push_str(&format!("\r\nX-MailX-Section: {section}"));
    }
    Ok(MimeNode::Leaf {
        section,
        headers,
        deferred_size,
    })
}

fn is_mime_token(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_graphic()
                && !matches!(
                    byte,
                    b'(' | b')'
                        | b'<'
                        | b'>'
                        | b'@'
                        | b','
                        | b';'
                        | b':'
                        | b'\\'
                        | b'"'
                        | b'/'
                        | b'['
                        | b']'
                        | b'?'
                        | b'='
                )
        })
}

fn clean_header_value(value: &str) -> String {
    value.replace(['\r', '\n'], " ").trim().to_owned()
}

fn append_mime_param(target: &mut String, key: &str, value: &str) {
    let key: String = key
        .trim()
        .chars()
        .filter(|ch| ch.is_ascii_graphic() && !matches!(*ch, ';' | '=' | '"'))
        .collect::<String>()
        .to_ascii_lowercase();
    if key.is_empty() {
        return;
    }
    if key.ends_with('*')
        && !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !matches!(byte, b';' | b'"' | b'\\'))
    {
        target.push_str(&format!("; {key}={value}"));
    } else {
        target.push_str(&format!("; {key}=\"{}\"", quote_value(value)));
    }
}

fn parse_params(value: Option<&Sexp>) -> Vec<(String, String)> {
    let Some(Sexp::List(items)) = value else {
        return Vec::new();
    };
    items
        .chunks(2)
        .filter_map(|pair| Some((optional_text(pair.first())?, optional_text(pair.get(1))?)))
        .collect()
}

fn optional_text(value: Option<&Sexp>) -> Option<String> {
    match value? {
        Sexp::Text(value) => Some(value.clone()),
        Sexp::Nil | Sexp::List(_) => None,
    }
}

fn text(value: &Sexp) -> Result<String, ImapError> {
    match value {
        Sexp::Text(value) => Ok(value.clone()),
        _ => Err(protocol()),
    }
}

fn quote_value(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], " ")
}

fn skip_space(bytes: &[u8], cursor: &mut usize) {
    while bytes.get(*cursor).is_some_and(u8::is_ascii_whitespace) {
        *cursor += 1;
    }
}

fn parse_sexp(bytes: &[u8], cursor: &mut usize, depth: usize) -> Result<Sexp, ImapError> {
    skip_space(bytes, cursor);
    if depth > MAX_NESTING {
        return Err(protocol());
    }
    match bytes.get(*cursor).copied().ok_or_else(protocol)? {
        b'(' => {
            *cursor += 1;
            let mut values = Vec::new();
            loop {
                skip_space(bytes, cursor);
                if bytes.get(*cursor) == Some(&b')') {
                    *cursor += 1;
                    return Ok(Sexp::List(values));
                }
                values.push(parse_sexp(bytes, cursor, depth + 1)?);
            }
        }
        b')' => Err(protocol()),
        b'"' => {
            *cursor += 1;
            let mut value = Vec::new();
            loop {
                let byte = *bytes.get(*cursor).ok_or_else(protocol)?;
                *cursor += 1;
                match byte {
                    b'\\' => {
                        value.push(*bytes.get(*cursor).ok_or_else(protocol)?);
                        *cursor += 1;
                    }
                    b'"' => break,
                    _ => value.push(byte),
                }
            }
            Ok(Sexp::Text(String::from_utf8_lossy(&value).into_owned()))
        }
        b'{' => {
            let (start, end) = parse_literal_range(bytes, cursor)?;
            Ok(Sexp::Text(
                String::from_utf8_lossy(&bytes[start..end]).into_owned(),
            ))
        }
        _ => {
            let start = *cursor;
            while bytes.get(*cursor).is_some_and(|byte| {
                !byte.is_ascii_whitespace() && !matches!(*byte, b'(' | b')' | b'"' | b'{')
            }) {
                *cursor += 1;
            }
            if *cursor == start {
                return Err(protocol());
            }
            let value = std::str::from_utf8(&bytes[start..*cursor]).map_err(|_| protocol())?;
            if value.eq_ignore_ascii_case("NIL") {
                Ok(Sexp::Nil)
            } else {
                Ok(Sexp::Text(value.to_owned()))
            }
        }
    }
}

fn classify_sections(raw: &[u8], tag: &str, uid: u32) -> Result<SectionReply, ImapError> {
    let (remaining, response) = Response::parse(raw).map_err(|_| protocol())?;
    if !remaining.is_empty() {
        return Err(protocol());
    }
    if super::policy::response(&response) {
        return Err(ImapError::ProviderPolicy);
    }
    match response {
        Response::Done {
            tag: response_tag,
            status,
            ..
        } if response_tag.as_bytes() == tag.as_bytes() => match status {
            Status::Ok => Ok(SectionReply::Complete),
            Status::No | Status::Bad => Err(ImapError::Rejected),
            _ => Err(protocol()),
        },
        Response::Done { .. }
        | Response::Continue(_)
        | Response::Data {
            status: Status::Bye,
            ..
        } => Err(protocol()),
        Response::Fetch(_, attributes) if super::flags_notification(&attributes) => {
            Ok(SectionReply::Unsolicited)
        }
        Response::Fetch(_, attributes) => {
            let mut found_uid = false;
            let mut bodies = Vec::new();
            for attribute in attributes {
                match attribute {
                    AttributeValue::Uid(value) => {
                        if found_uid || value != uid {
                            return Err(protocol());
                        }
                        found_uid = true;
                    }
                    AttributeValue::BodySection {
                        section,
                        index: None,
                        data: Some(data),
                    } => {
                        let key = match section {
                            Some(SectionPath::Full(MessageSection::Header)) => "HEADER".to_owned(),
                            Some(SectionPath::Part(path, None)) => path
                                .iter()
                                .map(u32::to_string)
                                .collect::<Vec<_>>()
                                .join("."),
                            _ => return Err(protocol()),
                        };
                        if data.is_empty() {
                            bodies.push((key, 0..0, false));
                            continue;
                        }
                        let start = (data.as_ptr() as usize)
                            .checked_sub(raw.as_ptr() as usize)
                            .ok_or_else(protocol)?;
                        let end = start.checked_add(data.len()).ok_or_else(protocol)?;
                        if end > raw.len() {
                            return Err(protocol());
                        }
                        bodies.push((key, start..end, start > 0 && raw[start - 1] == b'"'));
                    }
                    AttributeValue::BodySection { .. }
                    | AttributeValue::Rfc822(_)
                    | AttributeValue::Rfc822Header(_)
                    | AttributeValue::Rfc822Text(_) => return Err(protocol()),
                    _ => {}
                }
            }
            if !found_uid {
                return Err(protocol());
            }
            Ok(SectionReply::Bodies(bodies))
        }
        _ => Ok(SectionReply::Unsolicited),
    }
}

fn synthesize_partial(
    plan: &PartialPlan,
    parts: &HashMap<String, Vec<u8>>,
) -> Result<Vec<u8>, ImapError> {
    let header = parts.get("HEADER").ok_or_else(protocol)?;
    if !header
        .windows(13)
        .any(|window| window.eq_ignore_ascii_case(b"Content-Type:"))
        || !header.ends_with(b"\r\n\r\n")
    {
        return Err(protocol());
    }
    let mut raw = header.clone();
    match &plan.root {
        MimeNode::Multipart { boundary, .. } => {
            if boundary.is_empty()
                || !header
                    .windows(boundary.len())
                    .any(|window| window == boundary.as_bytes())
            {
                return Err(protocol());
            }
            let delimiter = format!("--{boundary}\r\n");
            synthesize_children(&mut raw, &plan.root, parts, &delimiter)?;
            raw.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        }
        MimeNode::Leaf {
            section,
            headers,
            deferred_size,
        } => {
            if let Some(size) = deferred_size {
                raw.truncate(raw.len() - 2);
                let has_disposition = header
                    .windows(20)
                    .any(|window| window.eq_ignore_ascii_case(b"Content-Disposition:"));
                if !has_disposition {
                    let disposition_line = headers
                        .split("\r\n")
                        .find(|line| {
                            line.get(..20)
                                .is_some_and(|p| p.eq_ignore_ascii_case("Content-Disposition:"))
                        })
                        .unwrap_or("Content-Disposition: attachment; filename=\"attachment\"");
                    raw.extend_from_slice(format!("{disposition_line}\r\n").as_bytes());
                }
                raw.extend_from_slice(
                    format!(
                        "X-MailX-Deferred-Attachment: {size}\r\nX-MailX-Section: {section}\r\n\r\n"
                    )
                    .as_bytes(),
                );
            } else {
                raw.extend_from_slice(parts.get(section).ok_or_else(protocol)?);
            }
        }
    }
    if raw.len() > MAX_MESSAGE_BYTES {
        return Err(ImapError::TooLarge);
    }
    // Validate that the synthesized MIME parses cleanly before accepting it;
    // any mismatch between root HEADER and BODYSTRUCTURE falls back to a full
    // `BODY.PEEK[]` on the same session rather than failing during render.
    crate::mail::render::parse(&raw).map_err(|_| protocol())?;
    Ok(raw)
}

fn synthesize_children(
    output: &mut Vec<u8>,
    node: &MimeNode,
    parts: &HashMap<String, Vec<u8>>,
    delimiter: &str,
) -> Result<(), ImapError> {
    let MimeNode::Multipart { children, .. } = node else {
        return Err(protocol());
    };
    for child in children {
        output.extend_from_slice(delimiter.as_bytes());
        match child {
            MimeNode::Multipart {
                subtype, boundary, ..
            } => {
                output.extend_from_slice(
                    format!(
                        "Content-Type: multipart/{subtype}; boundary=\"{}\"\r\n\r\n",
                        quote_value(boundary)
                    )
                    .as_bytes(),
                );
                let child_delimiter = format!("--{boundary}\r\n");
                synthesize_children(output, child, parts, &child_delimiter)?;
                output.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
            }
            MimeNode::Leaf {
                section,
                headers,
                deferred_size,
            } => {
                output.extend_from_slice(format!("{headers}\r\n\r\n").as_bytes());
                if deferred_size.is_none() {
                    output.extend_from_slice(parts.get(section).ok_or_else(protocol)?);
                }
                output.extend_from_slice(b"\r\n");
            }
        }
        if output.len() > MAX_MESSAGE_BYTES {
            return Err(ImapError::TooLarge);
        }
    }
    Ok(())
}

pub(super) async fn read_response<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    budget: &mut Budget,
    limits: Limits,
) -> Result<Vec<u8>, ImapError> {
    read_response_with_progress(reader, budget, limits, None, None).await
}

async fn read_response_with_progress<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    budget: &mut Budget,
    limits: Limits,
    size_hint: Option<u64>,
    mut on_progress: Option<BodyProgressSink<'_>>,
) -> Result<Vec<u8>, ImapError> {
    let mut raw = Vec::new();
    let mut nesting = 0;
    loop {
        let line = read_line(reader, budget, limits).await?;
        let literal = literal_length(&line, &mut nesting)?;
        append(&mut raw, &line, limits)?;
        let Some(length) = literal else {
            return Ok(raw);
        };
        // Validate the declaration before reserving or reading its payload.
        budget.declared = budget
            .declared
            .checked_add(length)
            .filter(|value| *value <= limits.payload)
            .ok_or(ImapError::TooLarge)?;
        let mut remaining = length;
        let mut chunk = [0; READ_CHUNK];
        while remaining > 0 {
            let requested = remaining.min(chunk.len());
            let received = reader
                .read(&mut chunk[..requested])
                .await
                .map_err(|_| network())?;
            if received == 0 {
                return Err(protocol());
            }
            budget.received = budget
                .received
                .checked_add(received)
                .filter(|value| *value <= limits.payload)
                .ok_or(ImapError::TooLarge)?;
            append(&mut raw, &chunk[..received], limits)?;
            remaining -= received;
            if let Some(report) = on_progress.as_deref_mut() {
                let total = (budget.declared > 0)
                    .then_some(budget.declared as u64)
                    .or(size_hint);
                report.on_progress(budget.received as u64, total);
            }
        }
    }
}

async fn read_line<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    budget: &mut Budget,
    limits: Limits,
) -> Result<Vec<u8>, ImapError> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf().await.map_err(|_| network())?;
        if available.is_empty() {
            return Err(protocol());
        }
        let length = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |offset| offset + 1);
        let complete = available[length - 1] == b'\n';
        if line.len().saturating_add(length) > limits.line {
            return Err(protocol());
        }
        budget.control = budget
            .control
            .checked_add(length)
            .filter(|value| *value <= limits.control)
            .ok_or_else(protocol)?;
        line.extend_from_slice(&available[..length]);
        reader.consume(length);
        if complete {
            if !line.ends_with(b"\r\n") {
                return Err(protocol());
            }
            return Ok(line);
        }
    }
}

/// Bound parser nesting and identify a literal only outside quoted strings.
/// Literal bytes themselves never pass through this syntax scan.
fn literal_length(line: &[u8], nesting: &mut usize) -> Result<Option<usize>, ImapError> {
    let mut quoted = false;
    let mut escaped = false;
    let mut marker = None;
    for (index, byte) in line[..line.len() - 2].iter().copied().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'(' => {
                    *nesting += 1;
                    if *nesting > MAX_NESTING {
                        return Err(protocol());
                    }
                }
                b')' => *nesting = nesting.saturating_sub(1),
                b'{' => marker = Some(index),
                _ => {}
            }
        }
    }
    if quoted {
        return Err(protocol());
    }
    let Some(marker) = marker.filter(|_| line.ends_with(b"}\r\n")) else {
        return Ok(None);
    };
    // Status response text can contain braces without declaring a literal.
    // Other responses (for example LIST mailbox names) may have a literal
    // outside parentheses, so nesting alone must never exempt a declaration.
    if *nesting == 0
        && matches!(
            Response::parse(line),
            Ok((
                [],
                Response::Done { .. } | Response::Data { .. } | Response::Continue(_)
            ))
        )
    {
        return Ok(None);
    }
    let digits = &line[marker + 1..line.len() - 3];
    let digits = digits.strip_suffix(b"+").unwrap_or(digits);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(protocol());
    }
    digits
        .iter()
        .try_fold(0usize, |number, digit| {
            number
                .checked_mul(10)
                .and_then(|number| number.checked_add(usize::from(*digit - b'0')))
                .ok_or(ImapError::TooLarge)
        })
        .map(Some)
}

fn append(raw: &mut Vec<u8>, bytes: &[u8], limits: Limits) -> Result<(), ImapError> {
    let maximum = limits.payload.saturating_add(limits.control);
    let needed = raw
        .len()
        .checked_add(bytes.len())
        .filter(|needed| *needed <= maximum)
        .ok_or(ImapError::TooLarge)?;
    if needed > raw.capacity() {
        let capacity = needed.max(raw.capacity().saturating_mul(2)).min(maximum);
        raw.try_reserve_exact(capacity - raw.len())
            .map_err(|_| protocol())?;
    }
    raw.extend_from_slice(bytes);
    Ok(())
}

enum Reply {
    Body { range: Range<usize>, quoted: bool },
    Flags,
    Complete,
    Unsolicited,
}

fn classify_response(raw: &[u8], tag: &str, uid: u32) -> Result<Reply, ImapError> {
    let (remaining, response) = Response::parse(raw).map_err(|_| protocol())?;
    if !remaining.is_empty() {
        return Err(protocol());
    }
    if super::policy::response(&response) {
        return Err(ImapError::ProviderPolicy);
    }
    match response {
        Response::Done {
            tag: response_tag,
            status,
            ..
        } if response_tag.as_bytes() == tag.as_bytes() => match status {
            Status::Ok => Ok(Reply::Complete),
            Status::No | Status::Bad => Err(ImapError::Rejected),
            _ => Err(protocol()),
        },
        Response::Done { .. }
        | Response::Continue(_)
        | Response::Data {
            status: Status::Bye,
            ..
        } => Err(protocol()),
        // Marking a message read on another connection can push a separate
        // FETCH for this or another UID before the command completes.
        Response::Fetch(_, attributes) if super::flags_notification(&attributes) => {
            Ok(Reply::Flags)
        }
        Response::Fetch(_, attributes) => {
            let mut found_uid = None;
            let mut body = None;
            for attribute in &attributes {
                match attribute {
                    AttributeValue::Uid(value) => {
                        if found_uid.replace(*value).is_some() || *value != uid {
                            return Err(protocol());
                        }
                    }
                    AttributeValue::BodySection {
                        section: None,
                        index: None,
                        data: Some(value),
                    } if body.is_none() => body = Some(value.as_ref()),
                    AttributeValue::BodySection { .. }
                    | AttributeValue::Rfc822(_)
                    | AttributeValue::Rfc822Header(_)
                    | AttributeValue::Rfc822Text(_) => return Err(protocol()),
                    _ => {}
                }
            }
            let body = body
                .filter(|_| found_uid == Some(uid))
                .ok_or_else(protocol)?;
            if body.is_empty() {
                // The dependency uses a static empty slice for BODY[] "".
                return Ok(Reply::Body {
                    range: 0..0,
                    quoted: false,
                });
            }
            let start = (body.as_ptr() as usize)
                .checked_sub(raw.as_ptr() as usize)
                .ok_or_else(protocol)?;
            let end = start.checked_add(body.len()).ok_or_else(protocol)?;
            if end > raw.len() {
                return Err(protocol());
            }
            Ok(Reply::Body {
                range: start..end,
                quoted: start > 0 && raw[start - 1] == b'"',
            })
        }
        _ => Ok(Reply::Unsolicited),
    }
}

pub(super) fn unescape_quoted(bytes: &mut Vec<u8>) {
    // imap-proto preserves quoted-string backslashes in its borrowed slice.
    // Its parser has already validated that each escape is a quote/backslash.
    let mut read = 0;
    let mut write = 0;
    while read < bytes.len() {
        if bytes[read] == b'\\' {
            read += 1;
        }
        bytes[write] = bytes[read];
        write += 1;
        read += 1;
    }
    bytes.truncate(write);
}

pub(super) fn protocol() -> ImapError {
    ImapError::Protocol("invalid or incomplete message response".into())
}

pub(super) fn network() -> ImapError {
    ImapError::Net(crate::net::NetError::Connect(
        "message transfer failed".into(),
    ))
}

#[cfg(test)]
mod tests;
