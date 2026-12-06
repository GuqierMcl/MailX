//! A hand-written POP3 session: greeting, CAPA, USER/PASS, QUIT.
//!
//! The worker composes a round from these calls; this module never opens a
//! second connection, never retries on its own and never logs server text.

use std::fmt;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::timeout;

use crate::accounts::types::TlsMode;
use crate::imap::ProtocolCredential;
use crate::net::{self, BoxedStream, CertificatePin, NetError, NetRoute};

/// Upper bound for one status line, so a hostile server cannot grow the read
/// buffer without limit.
const MAX_LINE_BYTES: usize = 16 * 1024;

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
    pub quit: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            greeting: Duration::from_secs(60),
            command: Duration::from_secs(30),
            quit: Duration::from_secs(5),
        }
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
}

impl Pop3Error {
    fn is_tls_incompatible(&self) -> bool {
        matches!(self, Self::Net(error) if error.is_tls_incompatible())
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
        |error: &Pop3Error| error.is_tls_incompatible(),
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
        } else {
            Err(Pop3Error::Protocol)
        }
    }

    async fn read_line(&mut self, budget: Duration) -> Result<String, Pop3Error> {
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
        let line = String::from_utf8(line).map_err(|_| Pop3Error::Protocol)?;
        Ok(line.trim_end_matches(['\r', '\n']).to_owned())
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
        let ok = reply.starts_with("+OK");
        if !ok && !reply.starts_with("-ERR") {
            return Err(Pop3Error::Protocol);
        }
        Ok(Reply { ok })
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

    /// Best-effort `QUIT`. The server commits its state (including any later
    /// `DELE`) on this reply, so the caller must wait for it before treating
    /// a round as finished.
    pub(crate) async fn quit(mut self) {
        let _ = self.command_in("QUIT", self.timeouts.quit).await;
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
    }

    #[test]
    fn default_timeouts_are_bounded() {
        let timeouts = Timeouts::default();
        assert!(timeouts.greeting <= Duration::from_secs(60));
        assert!(timeouts.command <= Duration::from_secs(30));
        assert!(timeouts.quit <= Duration::from_secs(5));
    }
}
