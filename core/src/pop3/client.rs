//! A hand-written POP3 session: greeting, CAPA, USER/PASS, the maildrop
//! commands and QUIT.
//!
//! The worker composes a round from these calls; this module never opens a
//! second connection, never retries on its own and never logs server text.
//! Every multi-line reply is bounded, and every command has a timeout, so a
//! confused or hostile server cannot hold the worker or grow the heap.

use std::fmt;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::timeout;

use crate::accounts::types::TlsMode;
use crate::imap::ProtocolCredential;
use crate::mail::render::MAX_MESSAGE_BYTES;
use crate::net::{self, BoxedStream, CertificatePin, NetError, NetRoute};

/// Upper bound for one status line, so a hostile server cannot grow the read
/// buffer without limit.
const MAX_LINE_BYTES: usize = 16 * 1024;

/// Upper bound for one header block read by `TOP` or a header-only fetch.
pub(crate) const MAX_HEADER_BYTES: usize = 1024 * 1024;

/// Server and credentials for one POP3 login. Deliberately a different type
/// from `ImapLogin` so no IMAP command can be built from it.
#[derive(Clone, Debug)]
pub(crate) struct Pop3Login {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    pub username: String,
    pub credential: ProtocolCredential,
    pub trusted_certificate: Option<CertificatePin>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Timeouts {
    pub greeting: Duration,
    pub command: Duration,
    /// A message body may take longer than a status line.
    pub transfer: Duration,
    pub quit: Duration,
}

/// Upper bound for one message transfer, mirroring the IMAP body budget.
const MAX_TRANSFER_TIMEOUT: Duration = Duration::from_secs(10 * 60);

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            greeting: Duration::from_secs(60),
            command: Duration::from_secs(30),
            transfer: Duration::from_secs(120),
            quit: Duration::from_secs(5),
        }
    }
}

impl Timeouts {
    /// How long one `RETR` may take. A known message size extends the
    /// configured transfer timeout at 64 KiB/s, capped at the same ten minute
    /// window the IMAP body fetch uses, so a large message over a slow link
    /// is not cut off by a fixed two minute limit.
    pub(crate) fn transfer_for(&self, size: Option<u64>) -> Duration {
        let scaled = size
            .map(|size| Duration::from_secs(size.div_ceil(64 * 1024)))
            .unwrap_or(MAX_TRANSFER_TIMEOUT);
        scaled.min(MAX_TRANSFER_TIMEOUT).max(self.transfer)
    }
}

/// Why a session failed. Server text is never included: it is untrusted and
/// may echo credentials.
#[derive(Debug)]
pub(crate) enum Pop3Error {
    Net(NetError),
    Timeout,
    Io,
    /// The server spoke something this client does not understand.
    Protocol,
    /// USER or PASS was refused.
    Authentication,
    /// The stored credential is not a password (POP3 has no OAuth path yet).
    CredentialMissing,
    /// A message exceeded the byte budget the caller allowed for it.
    TooLarge,
    /// The server refused the command (a well-formed `-ERR`).
    Refused,
}

impl Pop3Error {
    fn tls_fallback_step(&self) -> Option<net::TlsFallbackStep> {
        match self {
            Self::Net(error) => error.tls_fallback_step(),
            _ => None,
        }
    }

    /// Whether the same command could succeed later without the account
    /// changing: a network blip, a timeout or a busy maildrop. A TLS or
    /// certificate failure needs the account's settings changed first.
    pub(crate) fn is_transient(&self) -> bool {
        match self {
            Self::Net(NetError::Connect(_) | NetError::Proxy(_) | NetError::Timeout) => true,
            Self::Net(NetError::Tls(_) | NetError::Certificate(_)) => false,
            Self::Timeout | Self::Io | Self::Refused => true,
            Self::Protocol | Self::Authentication | Self::CredentialMissing | Self::TooLarge => {
                false
            }
        }
    }
}

impl fmt::Display for Pop3Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Net(_) => "network",
            Self::Timeout => "timeout",
            Self::Io => "connection lost",
            Self::Protocol => "unexpected server response",
            Self::Authentication => "authentication refused",
            Self::CredentialMissing => "credential missing",
            Self::TooLarge => "message exceeds the size limit",
            Self::Refused => "server refused the command",
        })
    }
}

impl From<NetError> for Pop3Error {
    fn from(error: NetError) -> Self {
        Self::Net(error)
    }
}

struct Reply {
    ok: bool,
    /// The status line, without its ending. Never logged: it is server text.
    text: String,
}

/// One message as `LIST` and `UIDL` describe it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ListedMessage {
    /// The session's message number. It addresses this message only for this
    /// session and is never an identity.
    pub number: u32,
    pub size: Option<u64>,
    pub uidl: Option<String>,
}

/// Opens one session, authenticates and reads its capabilities.
pub(crate) async fn connect(
    route: &NetRoute,
    login: &Pop3Login,
) -> Result<(Session, Option<Vec<String>>), Pop3Error> {
    connect_with(route, login, Timeouts::default()).await
}

pub(crate) async fn connect_with(
    route: &NetRoute,
    login: &Pop3Login,
    timeouts: Timeouts,
) -> Result<(Session, Option<Vec<String>>), Pop3Error> {
    // A server that shares no TLS parameters with rustls is retried once on
    // the platform stack along the same route, as IMAP and SMTP do.
    net::with_tls_fallback(
        &login.host,
        login.port,
        |stack| connect_on(route, login, timeouts, stack),
        |error: &Pop3Error| error.tls_fallback_step(),
    )
    .await
}

async fn connect_on(
    route: &NetRoute,
    login: &Pop3Login,
    timeouts: Timeouts,
    stack: net::TlsStack,
) -> Result<(Session, Option<Vec<String>>), Pop3Error> {
    let stream = net::connect(route, &login.host, login.port).await?;
    let stream = match login.tls {
        TlsMode::Implicit => {
            net::upgrade_tls_on(
                stream,
                &login.host,
                stack,
                login.trusted_certificate.clone(),
            )
            .await?
        }
        // STARTTLS upgrades after the plain greeting and STLS; plaintext is
        // the user's explicit choice.
        TlsMode::StartTls | TlsMode::Plaintext => stream,
    };
    let mut session = Session::new(stream, timeouts);
    session.expect_greeting().await?;

    if login.tls == TlsMode::StartTls {
        let caps = session.capa().await.ok().flatten().unwrap_or_default();
        if !caps
            .iter()
            .any(|capability| capability.eq_ignore_ascii_case("STLS"))
        {
            return Err(Pop3Error::Protocol);
        }
        let reply = session.command("STLS").await?;
        if !reply.ok {
            return Err(Pop3Error::Protocol);
        }
        // Bytes already in the read buffer were sent in the clear by whoever
        // controls the stream; refuse rather than replay them after the
        // upgrade, as the SMTP STARTTLS path does.
        if !session.reader.buffer().is_empty() {
            return Err(Pop3Error::Protocol);
        }
        let plain = session.reader.into_inner();
        let secured =
            net::upgrade_tls_on(plain, &login.host, stack, login.trusted_certificate.clone())
                .await?;
        session = Session::new(secured, timeouts);
    }

    session.authenticate(login).await?;
    let capabilities = session.capa().await.ok().flatten();
    Ok((session, capabilities))
}

/// One POP3 connection. Dropping it closes the socket; [`Session::quit`] is
/// the polite way out.
pub(crate) struct Session {
    reader: BufReader<BoxedStream>,
    timeouts: Timeouts,
}

impl Session {
    fn new(stream: BoxedStream, timeouts: Timeouts) -> Self {
        Self {
            reader: BufReader::new(stream),
            timeouts,
        }
    }

    async fn expect_greeting(&mut self) -> Result<(), Pop3Error> {
        let line = self.read_line(self.timeouts.greeting).await?;
        if line.starts_with("+OK") {
            Ok(())
        } else if line.starts_with("-ERR") {
            Err(Pop3Error::Refused)
        } else {
            Err(Pop3Error::Protocol)
        }
    }

    /// One status line, without its line ending. Status lines are ASCII; a
    /// non-UTF-8 reply is not one this client understands.
    async fn read_line(&mut self, budget: Duration) -> Result<String, Pop3Error> {
        let line = self.read_line_bytes(budget).await?;
        String::from_utf8(line).map_err(|_| Pop3Error::Protocol)
    }

    /// One line of raw bytes, without its line ending. Message bodies are not
    /// text, so nothing here assumes UTF-8.
    async fn read_line_bytes(&mut self, budget: Duration) -> Result<Vec<u8>, Pop3Error> {
        let mut line = Vec::new();
        let read = timeout(budget, self.reader.read_until(b'\n', &mut line))
            .await
            .map_err(|_| Pop3Error::Timeout)?
            .map_err(|_| Pop3Error::Io)?;
        if read == 0 {
            return Err(Pop3Error::Io);
        }
        if line.len() > MAX_LINE_BYTES {
            return Err(Pop3Error::Protocol);
        }
        while matches!(line.last(), Some(b'\n' | b'\r')) {
            line.pop();
        }
        Ok(line)
    }

    async fn command(&mut self, line: &str) -> Result<Reply, Pop3Error> {
        self.command_in(line, self.timeouts.command).await
    }

    async fn command_in(&mut self, line: &str, budget: Duration) -> Result<Reply, Pop3Error> {
        if line.contains(['\r', '\n']) {
            return Err(Pop3Error::Protocol);
        }
        let stream = self.reader.get_mut();
        timeout(budget, stream.write_all(format!("{line}\r\n").as_bytes()))
            .await
            .map_err(|_| Pop3Error::Timeout)?
            .map_err(|_| Pop3Error::Io)?;
        timeout(budget, stream.flush())
            .await
            .map_err(|_| Pop3Error::Timeout)?
            .map_err(|_| Pop3Error::Io)?;
        let reply = self.read_line(budget).await?;
        let (ok, text) = if let Some(text) = reply.strip_prefix("+OK") {
            (true, text.to_owned())
        } else if let Some(text) = reply.strip_prefix("-ERR") {
            (false, text.to_owned())
        } else {
            return Err(Pop3Error::Protocol);
        };
        Ok(Reply { ok, text })
    }

    /// Reads a dot-terminated block, undoing byte stuffing and bounding the
    /// total. Lines are rejoined with CRLF, which is how a POP3 message is
    /// defined on the wire.
    async fn read_multiline(
        &mut self,
        budget: Duration,
        limit: usize,
    ) -> Result<Vec<u8>, Pop3Error> {
        let mut body = Vec::new();
        loop {
            let line = self.read_line_bytes(budget).await?;
            if line == b"." {
                return Ok(body);
            }
            let payload = line.strip_prefix(b".").unwrap_or(&line);
            if body.len().saturating_add(payload.len()).saturating_add(2) > limit {
                return Err(Pop3Error::TooLarge);
            }
            body.extend_from_slice(payload);
            body.extend_from_slice(b"\r\n");
        }
    }

    /// Reads CAPA's multi-line payload. A server without CAPA answers `-ERR`;
    /// that is `None` (unknown), not an empty capability list.
    pub(crate) async fn capa(&mut self) -> Result<Option<Vec<String>>, Pop3Error> {
        let reply = self.command("CAPA").await?;
        if !reply.ok {
            return Ok(None);
        }
        let mut capabilities = Vec::new();
        loop {
            let line = self.read_line(self.timeouts.command).await?;
            if line == "." {
                return Ok(Some(capabilities));
            }
            if let Some(first) = line.split_ascii_whitespace().next() {
                capabilities.push(first.to_owned());
            }
        }
    }

    /// The maildrop's message count. `STAT` is the cheapest way to notice
    /// that there is nothing to do.
    pub(crate) async fn stat(&mut self) -> Result<u32, Pop3Error> {
        let reply = self.command("STAT").await?;
        if !reply.ok {
            return Err(Pop3Error::Refused);
        }
        // "+OK 3 4096"
        reply
            .text
            .split_ascii_whitespace()
            .next()
            .and_then(|value| value.parse().ok())
            .ok_or(Pop3Error::Protocol)
    }

    /// `LIST`: every message's number and size.
    pub(crate) async fn list(&mut self) -> Result<Vec<ListedMessage>, Pop3Error> {
        let reply = self.command("LIST").await?;
        if !reply.ok {
            return Err(Pop3Error::Refused);
        }
        let body = self
            .read_multiline(self.timeouts.command, MAX_HEADER_BYTES)
            .await?;
        let mut messages = Vec::new();
        for line in body.split(|byte| *byte == b'\n') {
            let line = String::from_utf8(line.to_vec()).map_err(|_| Pop3Error::Protocol)?;
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            let mut fields = line.split_ascii_whitespace();
            let number: u32 = fields
                .next()
                .and_then(|value| value.parse().ok())
                .ok_or(Pop3Error::Protocol)?;
            let size: u64 = fields
                .next()
                .and_then(|value| value.parse().ok())
                .ok_or(Pop3Error::Protocol)?;
            messages.push(ListedMessage {
                number,
                size: Some(size),
                uidl: None,
            });
        }
        Ok(messages)
    }

    /// `UIDL`: stable server identities. `None` when the server does not
    /// support it, which is different from an empty list.
    pub(crate) async fn uidl(&mut self) -> Result<Option<Vec<(u32, String)>>, Pop3Error> {
        let reply = self.command("UIDL").await?;
        if !reply.ok {
            return Ok(None);
        }
        let body = self
            .read_multiline(self.timeouts.command, MAX_HEADER_BYTES)
            .await?;
        let mut identities = Vec::new();
        for line in body.split(|byte| *byte == b'\n') {
            let line = String::from_utf8(line.to_vec()).map_err(|_| Pop3Error::Protocol)?;
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            let mut fields = line.split_ascii_whitespace();
            let number: u32 = fields
                .next()
                .and_then(|value| value.parse().ok())
                .ok_or(Pop3Error::Protocol)?;
            let uidl = fields.next().ok_or(Pop3Error::Protocol)?;
            // The identity is written into a database key: refuse anything
            // that would not survive a round trip, rather than mangling it.
            if uidl.is_empty() || uidl.chars().any(char::is_control) {
                return Err(Pop3Error::Protocol);
            }
            identities.push((number, uidl.to_owned()));
        }
        Ok(Some(identities))
    }

    /// `TOP <number> 0`: the header block only, bounded by
    /// [`MAX_HEADER_BYTES`].
    pub(crate) async fn top(&mut self, number: u32) -> Result<Vec<u8>, Pop3Error> {
        let reply = self.command(&format!("TOP {number} 0")).await?;
        if !reply.ok {
            return Err(Pop3Error::Refused);
        }
        self.read_multiline(self.timeouts.command, MAX_HEADER_BYTES)
            .await
    }

    /// `RETR`: the whole message, bounded by [`MAX_MESSAGE_BYTES`].
    pub(crate) async fn retr(
        &mut self,
        number: u32,
        size: Option<u64>,
    ) -> Result<Vec<u8>, Pop3Error> {
        let reply = self.command(&format!("RETR {number}")).await?;
        if !reply.ok {
            return Err(Pop3Error::Refused);
        }
        self.read_multiline(self.timeouts.transfer_for(size), MAX_MESSAGE_BYTES)
            .await
    }

    /// `DELE`. The server only acts on it when the session ends with `QUIT`;
    /// the caller must not treat a successful reply as a deletion.
    ///
    /// The round that issues it arrives with the server-delete policy; the
    /// ledger's `delete_issued` state is what this call produces.
    #[allow(dead_code)]
    pub(crate) async fn delete(&mut self, number: u32) -> Result<(), Pop3Error> {
        let reply = self.command(&format!("DELE {number}")).await?;
        if reply.ok {
            Ok(())
        } else {
            Err(Pop3Error::Refused)
        }
    }

    async fn authenticate(&mut self, login: &Pop3Login) -> Result<(), Pop3Error> {
        let secret = login
            .credential
            .secret()
            .map_err(|_| Pop3Error::CredentialMissing)?;
        let user = self.command(&format!("USER {}", login.username)).await?;
        if !user.ok {
            return Err(Pop3Error::Authentication);
        }
        let password = secret.expose_secret();
        if password.contains(['\r', '\n']) {
            return Err(Pop3Error::Protocol);
        }
        let pass = self.command(&format!("PASS {password}")).await?;
        if !pass.ok {
            return Err(Pop3Error::Authentication);
        }
        Ok(())
    }

    /// `QUIT`. The server commits its state (including any `DELE` issued in
    /// this session) on this reply, so the caller must wait for it before
    /// treating a round as finished.
    pub(crate) async fn quit(mut self) -> Result<(), Pop3Error> {
        let reply = self.command_in("QUIT", self.timeouts.quit).await?;
        if reply.ok {
            Ok(())
        } else {
            Err(Pop3Error::Refused)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_display_never_contains_server_text() {
        assert_eq!(
            Pop3Error::Protocol.to_string(),
            "unexpected server response"
        );
        assert_eq!(
            Pop3Error::Authentication.to_string(),
            "authentication refused"
        );
        assert_eq!(
            Pop3Error::TooLarge.to_string(),
            "message exceeds the size limit"
        );
    }

    #[test]
    fn default_timeouts_are_bounded() {
        let timeouts = Timeouts::default();
        assert!(timeouts.greeting <= Duration::from_secs(60));
        assert!(timeouts.command <= Duration::from_secs(30));
        assert!(timeouts.transfer <= Duration::from_secs(120));
        assert!(timeouts.quit <= Duration::from_secs(5));
    }

    #[test]
    fn transfer_budget_scales_with_the_message_size_up_to_ten_minutes() {
        let timeouts = Timeouts::default();
        // Never below the configured base, even for a tiny or unknown size.
        assert_eq!(timeouts.transfer_for(None), Duration::from_secs(600));
        assert_eq!(timeouts.transfer_for(Some(0)), Duration::from_secs(120));
        // 10 MiB at 64 KiB/s is 160 seconds.
        assert_eq!(
            timeouts.transfer_for(Some(10 * 1024 * 1024)),
            Duration::from_secs(160)
        );
        // A message at the whole-message bound is capped at ten minutes.
        assert_eq!(
            timeouts.transfer_for(Some(MAX_MESSAGE_BYTES as u64)),
            Duration::from_secs(600)
        );
    }

    #[test]
    fn only_network_and_refusals_are_transient() {
        assert!(Pop3Error::Refused.is_transient());
        assert!(Pop3Error::Timeout.is_transient());
        assert!(!Pop3Error::Authentication.is_transient());
        assert!(!Pop3Error::TooLarge.is_transient());
    }
}
