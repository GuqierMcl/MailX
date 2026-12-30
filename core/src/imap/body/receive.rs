//! Do not let async-imap see an unvalidated literal declaration or read ahead
//! beyond a response boundary before the body collector takes over.

use std::fmt;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::task::{Context, Poll, ready};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::{Budget, ImapError, Limits, READ_CHUNK, literal_length};
use crate::net::BoxedStream;

const MODE_GATED: u8 = 0;
const MODE_NORMALIZE_EXPUNGE: u8 = 1;
const MODE_PASSTHROUGH: u8 = 2;

#[derive(Clone, Debug)]
pub(in crate::imap) struct ReceiveGuard {
    state: Arc<AtomicU8>,
    /// The connection itself ended while gated, as opposed to the server
    /// sending something unusable. Parsers report both the same way.
    ended: Arc<AtomicBool>,
    budget_epoch: Arc<AtomicU64>,
    payload_limit: Arc<AtomicUsize>,
}

impl Default for ReceiveGuard {
    fn default() -> Self {
        Self {
            state: Arc::new(AtomicU8::new(0)),
            ended: Arc::new(AtomicBool::new(false)),
            budget_epoch: Arc::new(AtomicU64::new(0)),
            payload_limit: Arc::new(AtomicUsize::new(Limits::default().payload)),
        }
    }
}

impl ReceiveGuard {
    pub(in crate::imap) fn wrap(&self, stream: BoxedStream) -> (BoxedStream, PlaintextGate) {
        let mode = Arc::new(AtomicU8::new(MODE_GATED));
        let stream = ReceiveStream {
            stream,
            guard: self.clone(),
            budget_epoch: self.budget_epoch.load(Ordering::Acquire),
            mode: mode.clone(),
            stage: Stage::Line,
            line: Vec::new(),
            raw_buf: Vec::new(),
            raw_pos: 0,
            line_overflow: false,
            nesting: 0,
            budget: Budget::default(),
            limits: Limits {
                payload: self.payload_limit.load(Ordering::Acquire),
                ..Limits::default()
            },
        };
        (Box::new(stream), PlaintextGate(mode))
    }

    pub(in crate::imap) fn check<T>(&self, result: Result<T, ImapError>) -> Result<T, ImapError> {
        match self.state.load(Ordering::Acquire) {
            1 => Err(ImapError::TooLarge),
            2 => Err(super::protocol()),
            3 => Err(ImapError::ProviderPolicy),
            _ => result,
        }
    }

    /// [`check`](Self::check) for the end of a sign-in, where losing the
    /// connection is a network failure and not an answer from the server.
    pub(in crate::imap) fn check_login<T>(
        &self,
        result: Result<T, ImapError>,
    ) -> Result<T, ImapError> {
        match self.check(result) {
            Err(ImapError::Protocol(_) | ImapError::Net(crate::net::NetError::Connect(_)))
                if self.is_clean() && self.ended() =>
            {
                Err(crate::imap::login_disconnected())
            }
            Err(ImapError::Net(crate::net::NetError::Connect(ref reason)))
                if self.is_clean()
                    && reason == crate::imap::CONNECTION_CLOSED_BEFORE_COMPLETION =>
            {
                Err(crate::imap::login_disconnected())
            }
            other => other,
        }
    }

    pub(in crate::imap) fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    pub(in crate::imap) fn is_clean(&self) -> bool {
        self.state.load(Ordering::Acquire) == 0
    }

    pub(in crate::imap) fn reset_budget(&self) {
        self.reset_budget_with_payload_limit(Limits::default().payload);
    }

    pub(in crate::imap) fn reset_budget_with_payload_limit(&self, payload_limit: usize) {
        if self.is_clean() {
            self.payload_limit.store(payload_limit, Ordering::Release);
            self.budget_epoch.fetch_add(1, Ordering::AcqRel);
        }
    }
}

/// Monotonic transition handle for a [`ReceiveStream`]:
/// - `disable()` switches permanently to raw passthrough (used before the
///   STARTTLS TLS handshake so ciphertext bytes are never inspected).
/// - `normalize_only()` switches permanently after authentication on
///   long-lived command sessions to chunked, literal-aware streaming that
///   normalizes `* -<n> EXPUNGE\r\n` without imposing per-command byte budgets.
pub(in crate::imap) struct PlaintextGate(Arc<AtomicU8>);

impl PlaintextGate {
    pub(in crate::imap) fn normalize_only(self) {
        self.0.store(MODE_NORMALIZE_EXPUNGE, Ordering::Release);
    }

    pub(in crate::imap) fn disable(self) {
        self.0.store(MODE_PASSTHROUGH, Ordering::Release);
    }
}

/// Recognizes non-standard untagged EXPUNGE lines with a negative sequence
/// number (`* -1 EXPUNGE\r\n`, observed on `QQMail XMIMAP4Server` when a
/// `UID EXPUNGE` range encounters an internal gap). Normalizing these to
/// `* 0 EXPUNGE\r\n` lets `imap-proto` parse them as `Response::Expunge(0)`,
/// which never collides with valid RFC 3501 `nz-number` sequence numbers (`>= 1`).
fn is_negative_expunge_line(line: &[u8]) -> bool {
    let Some(body) = line
        .strip_prefix(b"* -")
        .and_then(|rest| rest.strip_suffix(b"\r\n"))
    else {
        return false;
    };
    let digits = body.iter().take_while(|byte| byte.is_ascii_digit()).count();
    if digits == 0 || digits > 20 {
        return false;
    }
    let Some(rest) = body[digits..].strip_prefix(b" ") else {
        return false;
    };
    rest.len() >= 7
        && rest[..7].eq_ignore_ascii_case(b"EXPUNGE")
        && rest[7..].iter().all(|byte| *byte == b' ')
}

/// Reads from the connection and notes when it is over. Corrupt TLS records
/// arrive as `InvalidData`; they are the peer's doing, not a lost connection.
fn poll_connection(
    stream: &mut BoxedStream,
    ended: &AtomicBool,
    context: &mut Context<'_>,
    buffer: &mut ReadBuf<'_>,
) -> Poll<io::Result<()>> {
    let before = buffer.filled().len();
    let result = ready!(Pin::new(stream).poll_read(context, buffer));
    let over = match &result {
        Ok(()) => buffer.filled().len() == before,
        Err(error) => error.kind() != io::ErrorKind::InvalidData,
    };
    if over {
        ended.store(true, Ordering::Release);
    }
    Poll::Ready(result)
}

enum Stage {
    Line,
    EmitLine { offset: usize, literal: usize },
    Literal(usize),
}

struct ReceiveStream {
    stream: BoxedStream,
    guard: ReceiveGuard,
    budget_epoch: u64,
    mode: Arc<AtomicU8>,
    stage: Stage,
    line: Vec<u8>,
    raw_buf: Vec<u8>,
    raw_pos: usize,
    line_overflow: bool,
    nesting: usize,
    budget: Budget,
    limits: Limits,
}

impl fmt::Debug for ReceiveStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("BoundedImapStream")
    }
}

impl ReceiveStream {
    fn reject(&self, error: ImapError) -> io::Error {
        self.guard.state.store(
            match error {
                ImapError::TooLarge => 1,
                ImapError::ProviderPolicy => 3,
                _ => 2,
            },
            Ordering::Release,
        );
        io::Error::new(io::ErrorKind::InvalidData, "invalid IMAP frame")
    }
    fn poll_read_normalize_only(
        &mut self,
        context: &mut Context<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            match &mut self.stage {
                Stage::EmitLine { offset, literal } => {
                    let copied = output.remaining().min(self.line.len() - *offset);
                    output.put_slice(&self.line[*offset..*offset + copied]);
                    *offset += copied;
                    if *offset == self.line.len() {
                        let next_literal = *literal;
                        self.line.clear();
                        self.stage = if next_literal == 0 {
                            Stage::Line
                        } else {
                            Stage::Literal(next_literal)
                        };
                    }
                    return Poll::Ready(Ok(()));
                }
                Stage::Literal(remaining) => {
                    if self.raw_pos < self.raw_buf.len() {
                        let avail = self.raw_buf.len() - self.raw_pos;
                        let take = (*remaining).min(output.remaining()).min(avail);
                        output.put_slice(&self.raw_buf[self.raw_pos..self.raw_pos + take]);
                        self.raw_pos += take;
                        *remaining -= take;
                        if self.raw_pos == self.raw_buf.len() {
                            self.raw_buf.clear();
                            self.raw_pos = 0;
                        }
                        if *remaining == 0 {
                            self.stage = Stage::Line;
                        }
                        return Poll::Ready(Ok(()));
                    }
                    let mut chunk = [0; READ_CHUNK];
                    let requested = (*remaining).min(output.remaining()).min(chunk.len());
                    let mut received = ReadBuf::new(&mut chunk[..requested]);
                    ready!(Pin::new(&mut self.stream).poll_read(context, &mut received))?;
                    let received = received.filled();
                    output.put_slice(received);
                    *remaining -= received.len();
                    if *remaining == 0 {
                        self.stage = Stage::Line;
                    }
                    return Poll::Ready(Ok(()));
                }
                Stage::Line => {
                    if self.raw_pos == self.raw_buf.len() {
                        self.raw_buf.clear();
                        self.raw_pos = 0;
                        let mut chunk = [0; READ_CHUNK];
                        let mut received = ReadBuf::new(&mut chunk);
                        ready!(Pin::new(&mut self.stream).poll_read(context, &mut received))?;
                        let filled = received.filled();
                        if filled.is_empty() {
                            if !self.line.is_empty() {
                                self.line_overflow = false;
                                self.stage = Stage::EmitLine {
                                    offset: 0,
                                    literal: 0,
                                };
                                continue;
                            }
                            return Poll::Ready(Ok(()));
                        }
                        self.raw_buf.extend_from_slice(filled);
                    }
                    let avail = &self.raw_buf[self.raw_pos..];
                    if let Some(rel_nl) = avail.iter().position(|&byte| byte == b'\n') {
                        let take = rel_nl + 1;
                        let would_overflow =
                            self.line_overflow || self.line.len() + take > self.limits.line;
                        if would_overflow {
                            if !self.line.is_empty() {
                                self.line_overflow = true;
                                self.stage = Stage::EmitLine {
                                    offset: 0,
                                    literal: 0,
                                };
                                continue;
                            }
                            let chunk_take = take.min(self.limits.line);
                            self.line.extend_from_slice(&avail[..chunk_take]);
                            self.raw_pos += chunk_take;
                            if chunk_take == take {
                                self.line_overflow = false;
                                self.nesting = 0;
                            } else {
                                self.line_overflow = true;
                            }
                            self.stage = Stage::EmitLine {
                                offset: 0,
                                literal: 0,
                            };
                            continue;
                        }
                        self.line.extend_from_slice(&avail[..take]);
                        self.raw_pos += take;
                        if self.nesting == 0 && is_negative_expunge_line(&self.line) {
                            self.line.clear();
                            self.line.extend_from_slice(b"* 0 EXPUNGE\r\n");
                        }
                        let literal = if self.line.ends_with(b"\r\n") {
                            let mut next_nesting = self.nesting;
                            match literal_length(&self.line, &mut next_nesting) {
                                Ok(Some(len)) => {
                                    self.nesting = next_nesting;
                                    len
                                }
                                Ok(None) | Err(_) => {
                                    self.nesting = 0;
                                    0
                                }
                            }
                        } else {
                            self.nesting = 0;
                            0
                        };
                        self.stage = Stage::EmitLine { offset: 0, literal };
                    } else {
                        let space = self.limits.line.saturating_sub(self.line.len());
                        if avail.len() <= space && !self.line_overflow {
                            self.line.extend_from_slice(avail);
                            self.raw_pos = self.raw_buf.len();
                        } else {
                            self.line_overflow = true;
                            if self.line.is_empty() {
                                let take = avail.len().min(self.limits.line);
                                self.line.extend_from_slice(&avail[..take]);
                                self.raw_pos += take;
                            }
                            self.stage = Stage::EmitLine {
                                offset: 0,
                                literal: 0,
                            };
                        }
                    }
                }
            }
        }
    }
}

impl AsyncRead for ReceiveStream {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if output.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        match this.mode.load(Ordering::Acquire) {
            MODE_PASSTHROUGH => return Pin::new(&mut this.stream).poll_read(context, output),
            MODE_NORMALIZE_EXPUNGE => return this.poll_read_normalize_only(context, output),
            _ => {}
        }
        if matches!(this.stage, Stage::Line)
            && this.line.is_empty()
            && this.guard.state.load(Ordering::Acquire) == 0
        {
            let epoch = this.guard.budget_epoch.load(Ordering::Acquire);
            if epoch != this.budget_epoch {
                this.budget = Budget::default();
                this.limits.payload = this.guard.payload_limit.load(Ordering::Acquire);
                this.nesting = 0;
                this.budget_epoch = epoch;
            }
        }
        if this.guard.state.load(Ordering::Acquire) != 0 {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "IMAP receive limit reached",
            )));
        }
        loop {
            match &mut this.stage {
                Stage::Line => {
                    // No read-ahead: in particular, do not consume any bytes of
                    // the TLS handshake after the STARTTLS completion line.
                    let mut byte = [0];
                    let mut received = ReadBuf::new(&mut byte);
                    ready!(poll_connection(
                        &mut this.stream,
                        &this.guard.ended,
                        context,
                        &mut received
                    ))?;
                    if received.filled().is_empty() {
                        return Poll::Ready(Ok(()));
                    }
                    if this.line.len() == this.limits.line
                        || this.budget.control == this.limits.control
                    {
                        return Poll::Ready(Err(this.reject(super::protocol())));
                    }
                    this.budget.control += 1;
                    this.line.push(byte[0]);
                    if byte[0] == b'\n' {
                        if !this.line.ends_with(b"\r\n") {
                            return Poll::Ready(Err(this.reject(super::protocol())));
                        }
                        if this.nesting == 0 && is_negative_expunge_line(&this.line) {
                            this.line.clear();
                            this.line.extend_from_slice(b"* 0 EXPUNGE\r\n");
                        }
                        // Inspect only parsed status responses, never literal/header content.
                        if let Ok(([], response)) =
                            async_imap::imap_proto::Response::parse(&this.line)
                            && crate::imap::policy::response(&response)
                        {
                            return Poll::Ready(Err(this.reject(ImapError::ProviderPolicy)));
                        }
                        let literal = match literal_length(&this.line, &mut this.nesting) {
                            Ok(literal) => literal,
                            Err(error) => return Poll::Ready(Err(this.reject(error))),
                        };
                        if literal.is_none() {
                            this.nesting = 0;
                        }
                        let literal = literal.unwrap_or(0);
                        this.budget.declared = match this
                            .budget
                            .declared
                            .checked_add(literal)
                            .filter(|size| *size <= this.limits.payload)
                        {
                            Some(size) => size,
                            None => return Poll::Ready(Err(this.reject(ImapError::TooLarge))),
                        };
                        this.stage = Stage::EmitLine { offset: 0, literal };
                    }
                }
                Stage::EmitLine { offset, literal } => {
                    let copied = output.remaining().min(this.line.len() - *offset);
                    output.put_slice(&this.line[*offset..*offset + copied]);
                    *offset += copied;
                    if *offset == this.line.len() {
                        this.stage = if *literal == 0 {
                            Stage::Line
                        } else {
                            Stage::Literal(*literal)
                        };
                        this.line.clear();
                    }
                    return Poll::Ready(Ok(()));
                }
                Stage::Literal(remaining) => {
                    let mut chunk = [0; READ_CHUNK];
                    let requested = (*remaining).min(output.remaining()).min(chunk.len());
                    let mut received = ReadBuf::new(&mut chunk[..requested]);
                    ready!(poll_connection(
                        &mut this.stream,
                        &this.guard.ended,
                        context,
                        &mut received
                    ))?;
                    let received = received.filled();
                    this.budget.received = match this
                        .budget
                        .received
                        .checked_add(received.len())
                        .filter(|size| *size <= this.limits.payload)
                    {
                        Some(size) => size,
                        None => return Poll::Ready(Err(this.reject(ImapError::TooLarge))),
                    };
                    output.put_slice(received);
                    *remaining -= received.len();
                    if *remaining == 0 {
                        this.stage = Stage::Line;
                    }
                    return Poll::Ready(Ok(()));
                }
            }
        }
    }
}

impl AsyncWrite for ReceiveStream {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let result = ready!(Pin::new(&mut this.stream).poll_write(context, bytes));
        if result.is_err() {
            this.guard.ended.store(true, Ordering::Release);
        }
        Poll::Ready(result)
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let result = ready!(Pin::new(&mut this.stream).poll_flush(context));
        if result.is_err() {
            this.guard.ended.store(true, Ordering::Release);
        }
        Poll::Ready(result)
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_shutdown(context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn gate_never_exposes_an_overlimit_literal_header() {
        let (client, mut server) = tokio::io::duplex(1024);
        server
            .write_all(b"* 7 FETCH (UID 42 BODY[] {536870912}\r\n")
            .await
            .unwrap();
        let guard = ReceiveGuard::default();
        let (mut client, _) = guard.wrap(Box::new(client));
        let mut bytes = [0; 512];
        assert!(client.read(&mut bytes).await.is_err());
        assert!(bytes.iter().all(|byte| *byte == 0));
        assert_eq!(guard.check(Ok(())), Err(ImapError::TooLarge));
    }

    #[tokio::test]
    async fn unsolicited_literal_outside_parentheses_cannot_bypass_the_gate() {
        let (client, mut server) = tokio::io::duplex(1024);
        server
            .write_all(b"* LIST () \"/\" {536870912}\r\n")
            .await
            .unwrap();
        let guard = ReceiveGuard::default();
        let (mut client, _) = guard.wrap(Box::new(client));
        let mut bytes = [0; 512];
        assert!(client.read(&mut bytes).await.is_err());
        assert!(bytes.iter().all(|byte| *byte == 0));
        assert_eq!(guard.check(Ok(())), Err(ImapError::TooLarge));
    }

    #[tokio::test]
    async fn reset_budget_allows_many_clean_commands_but_keeps_the_per_command_limit() {
        const COMMAND_LINES: usize = 14_000;
        let line = b"* OK synthetic response metadata for command budget\r\n";
        let (client, mut server) = tokio::io::duplex(4096);
        let writer = tokio::spawn(async move {
            for _ in 0..3 * COMMAND_LINES {
                server.write_all(line).await.unwrap();
            }
        });
        let guard = ReceiveGuard::default();
        let (client, _) = guard.wrap(Box::new(client));
        let mut reader = tokio::io::BufReader::new(client);
        let mut line_buffer = Vec::new();
        for command in 0..3 {
            for _ in 0..COMMAND_LINES {
                line_buffer.clear();
                reader.read_until(b'\n', &mut line_buffer).await.unwrap();
            }
            if command < 2 {
                guard.reset_budget();
            }
        }
        writer.await.unwrap();

        let (client, mut server) = tokio::io::duplex(4096);
        let writer = tokio::spawn(async move {
            for _ in 0..30_000 {
                server.write_all(line).await.unwrap();
            }
        });
        let guard = ReceiveGuard::default();
        let (client, _) = guard.wrap(Box::new(client));
        let mut reader = tokio::io::BufReader::new(client);
        let mut line_buffer = Vec::new();
        let mut rejected = false;
        for _ in 0..30_000 {
            line_buffer.clear();
            if reader.read_until(b'\n', &mut line_buffer).await.is_err() {
                rejected = true;
                break;
            }
        }
        assert!(rejected);
        assert_eq!(
            guard.check(Ok(())),
            Err(ImapError::Protocol(
                "invalid or incomplete message response".into()
            ))
        );
        writer.abort();
    }

    #[tokio::test]
    async fn gate_preserves_boundaries_and_does_not_scan_literal_contents() {
        let (client, mut server) = tokio::io::duplex(1024);
        let payload = b"{536870912}\r\n\0";
        let prefix = format!("* 1 FETCH (BODY[] {{{}}}\r\n", payload.len());
        let reply = [
            prefix.as_bytes(),
            payload,
            b" UID 42)\r\nA1 OK\r\n* 1 EXISTS\r\n",
        ]
        .concat();
        server.write_all(&reply).await.unwrap();
        let guard = ReceiveGuard::default();
        let (mut client, _) = guard.wrap(Box::new(client));
        let mut bytes = [0; 1024];
        for expected in [
            prefix.as_bytes(),
            payload,
            b" UID 42)\r\n",
            b"A1 OK\r\n",
            b"* 1 EXISTS\r\n",
        ] {
            let received = client.read(&mut bytes).await.unwrap();
            assert_eq!(&bytes[..received], expected);
        }
        assert_eq!(guard.check(Ok(())), Ok(()));
    }

    #[tokio::test]
    async fn starttls_handoff_does_not_consume_or_interpret_tls_bytes() {
        let (client, mut server) = tokio::io::duplex(1024);
        let tls_bytes = b"\x16\x03\x03\x00\x05\xff\x00\r\n{";
        server
            .write_all(&[b"A1 OK begin TLS\r\n".as_slice(), tls_bytes].concat())
            .await
            .unwrap();
        let guard = ReceiveGuard::default();
        let (mut client, gate) = guard.wrap(Box::new(client));
        let mut bytes = [0; 1024];
        let received = client.read(&mut bytes).await.unwrap();
        assert_eq!(&bytes[..received], b"A1 OK begin TLS\r\n");
        gate.disable();
        let received = client.read(&mut bytes).await.unwrap();
        assert_eq!(&bytes[..received], tls_bytes);
    }

    #[tokio::test]
    async fn reset_budget_with_payload_limit_allows_oversize_section_and_resets_to_default() {
        // 1. An elevated per-command limit (256 MiB) admits a >100 MiB literal header.
        let header = b"* 1 FETCH (UID 42 BODY[2] {200000000}\r\n";
        let (client, mut server) = tokio::io::duplex(1024);
        server.write_all(header).await.unwrap();
        let guard = ReceiveGuard::default();
        let (mut client, _) = guard.wrap(Box::new(client));
        guard.reset_budget_with_payload_limit(crate::mail::render::MAX_ATTACHMENT_SECTION_BYTES);
        let mut buf = [0; 512];
        let n = client.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], header);
        assert_eq!(guard.check(Ok(())), Ok(()));

        // 2. Calling `reset_budget()` restores the default 100 MiB ceiling, rejecting >100 MiB
        // before a single byte of the header line is exposed.
        let (client, mut server) = tokio::io::duplex(1024);
        server.write_all(header).await.unwrap();
        let guard = ReceiveGuard::default();
        guard.reset_budget_with_payload_limit(crate::mail::render::MAX_ATTACHMENT_SECTION_BYTES);
        guard.reset_budget();
        let (mut client, _) = guard.wrap(Box::new(client));
        let mut buf = [0; 512];
        assert!(client.read(&mut buf).await.is_err());
        assert!(buf.iter().all(|byte| *byte == 0));
        assert_eq!(guard.check(Ok(())), Err(ImapError::TooLarge));
    }

    #[test]
    fn recognizes_only_strict_negative_expunge_lines() {
        for valid in [
            b"* -1 EXPUNGE\r\n".as_slice(),
            b"* -0 EXPUNGE\r\n",
            b"* -42 expunge\r\n",
            b"* -1 EXPUNGE  \r\n",
            b"* -12345678901234567890 EXPUNGE\r\n",
        ] {
            assert!(is_negative_expunge_line(valid), "{valid:?}");
        }
        for invalid in [
            b"* 1 EXPUNGE\r\n".as_slice(),
            b"* 0 EXPUNGE\r\n",
            b"* - EXPUNGE\r\n",
            b"* -123456789012345678901 EXPUNGE\r\n",
            b"* -1 EXPUNGE extra\r\n",
            b"* -1 EXISTS\r\n",
            b"* -1 EXPUNGE\n",
            b"A1 OK -1 EXPUNGE\r\n",
        ] {
            assert!(!is_negative_expunge_line(invalid), "{invalid:?}");
        }
    }

    #[tokio::test]
    async fn gate_normalizes_negative_expunge_lines_without_touching_literals() {
        let (client, mut server) = tokio::io::duplex(1024);
        let literal = b"* -1 EXPUNGE\r\n";
        let fetch_prefix = format!("* 1 FETCH (BODY[] {{{}}}\r\n", literal.len());
        let wire = [
            b"* -1 EXPUNGE\r\n".as_slice(),
            b"* 2 EXPUNGE\r\n",
            fetch_prefix.as_bytes(),
            literal,
            b")\r\nA1 OK UID EXPUNGE Done\r\n",
        ]
        .concat();
        server.write_all(&wire).await.unwrap();
        let guard = ReceiveGuard::default();
        let (mut client, _) = guard.wrap(Box::new(client));
        let mut buf = [0; 1024];
        for expected in [
            b"* 0 EXPUNGE\r\n".as_slice(),
            b"* 2 EXPUNGE\r\n",
            fetch_prefix.as_bytes(),
            literal,
            b")\r\n",
            b"A1 OK UID EXPUNGE Done\r\n",
        ] {
            let n = client.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], expected);
        }
        assert_eq!(guard.check(Ok(())), Ok(()));
    }

    #[tokio::test]
    async fn normalize_only_handles_chunked_splits_literals_and_unusual_lines() {
        let (client, mut server) = tokio::io::duplex(1024);
        let literal = b"* -1 EXPUNGE\r\nbody line";
        let fetch_prefix = format!("* 1 FETCH (BODY[] {{{}}}\r\n", literal.len());
        let writer = tokio::spawn(async move {
            // Greeting in gated mode.
            server.write_all(b"* OK ready\r\n").await.unwrap();
            // Split `\r` and `\n` across writes in normalize_only mode, followed by
            // a literal containing `* -1 EXPUNGE\r\n`, an unquoted-quote alert line,
            // and a final `* -9 EXPUNGE\r\n`.
            server.write_all(b"* -1 EXPUNGE\r").await.unwrap();
            tokio::task::yield_now().await;
            let mut rest = b"\n".to_vec();
            rest.extend_from_slice(fetch_prefix.as_bytes());
            rest.extend_from_slice(literal);
            rest.extend_from_slice(
                b")\r\n* OK [ALERT] unbalanced \" quote\r\n* -9 EXPUNGE\r\nA2 OK\r\n",
            );
            server.write_all(&rest).await.unwrap();
            drop(server);
        });

        let guard = ReceiveGuard::default();
        let (mut client, gate) = guard.wrap(Box::new(client));
        let mut buf = [0; 64];
        let n = client.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"* OK ready\r\n");

        gate.normalize_only();
        let mut all = Vec::new();
        client.read_to_end(&mut all).await.unwrap();
        writer.await.unwrap();

        let expected = [
            b"* 0 EXPUNGE\r\n".as_slice(),
            format!("* 1 FETCH (BODY[] {{{}}}\r\n", literal.len()).as_bytes(),
            literal,
            b")\r\n* OK [ALERT] unbalanced \" quote\r\n* 0 EXPUNGE\r\nA2 OK\r\n",
        ]
        .concat();
        assert_eq!(all, expected);
        assert_eq!(guard.check(Ok(())), Ok(()));
    }
}
