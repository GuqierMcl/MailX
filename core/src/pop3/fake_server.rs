//! A scripted POP3 server for tests. It records every connection and command
//! so tests can prove which protocol actually reached it.
//!
//! The maildrop is shared by every connection the server accepts, and `DELE`
//! only takes effect when the client ends the session with `QUIT`, as RFC 1939
//! requires. That is what lets a test prove the two-phase delete.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// One message in the maildrop. `raw` is a complete RFC 5322 message.
#[derive(Clone, Debug)]
pub(crate) struct TestMessage {
    pub uidl: String,
    pub raw: String,
    /// The size `LIST` reports, when a test needs it to disagree with the
    /// bytes actually stored — an oversized message on a server that would
    /// take a very long time to send it.
    pub reported_size: Option<usize>,
}

impl TestMessage {
    pub(crate) fn new(uidl: &str, raw: &str) -> Self {
        Self {
            uidl: uidl.into(),
            raw: raw.into(),
            reported_size: None,
        }
    }

    /// The same message, with `LIST` claiming a size the body does not have.
    pub(crate) fn reported_as(mut self, size: usize) -> Self {
        self.reported_size = Some(size);
        self
    }

    fn size(&self) -> usize {
        self.reported_size.unwrap_or(self.raw.len())
    }

    /// The header block, up to and including the blank line.
    fn header(&self) -> &str {
        match self.raw.find("\r\n\r\n") {
            Some(end) => &self.raw[..end + 4],
            None => &self.raw,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Script {
    pub greeting: &'static str,
    pub capabilities: Vec<&'static str>,
    pub username: String,
    pub password: String,
    pub messages: Vec<TestMessage>,
    /// Close the connection right after answering a `DELE`, as a network
    /// failure does before the client can send `QUIT`.
    pub drop_after_dele: bool,
    /// Answer `QUIT` with `-ERR` and keep the maildrop as it was, as a server
    /// does when its state cannot be committed.
    pub refuse_quit: bool,
}

impl Script {
    pub(crate) fn new(username: &str, password: &str) -> Self {
        Self {
            greeting: "+OK MailX test ready",
            capabilities: vec!["UIDL", "TOP"],
            username: username.into(),
            password: password.into(),
            messages: Vec::new(),
            drop_after_dele: false,
            refuse_quit: false,
        }
    }

    /// The same server, holding `messages` in the order given.
    pub(crate) fn with_messages(mut self, messages: Vec<TestMessage>) -> Self {
        self.messages = messages;
        self
    }

    /// A server that answers `CAPA` but lists no `UIDL`, as some providers do.
    pub(crate) fn without_uidl(mut self) -> Self {
        self.capabilities
            .retain(|capability| !capability.eq_ignore_ascii_case("UIDL"));
        self
    }

    /// A server whose connection drops straight after a `DELE` is accepted, so
    /// the session never reaches `QUIT`.
    pub(crate) fn dropping_after_dele(mut self) -> Self {
        self.drop_after_dele = true;
        self
    }

    /// A server that refuses to commit a session's deletions.
    pub(crate) fn refusing_quit(mut self) -> Self {
        self.refuse_quit = true;
        self
    }
}

/// The maildrop as both the server and the test see it.
struct Maildrop {
    messages: Vec<TestMessage>,
}

#[derive(Clone)]
pub(crate) struct Seen {
    connections: Arc<AtomicUsize>,
    concurrent: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    commands: Arc<Mutex<Vec<String>>>,
    maildrop: Arc<Mutex<Maildrop>>,
    drop_after_dele: Arc<std::sync::atomic::AtomicBool>,
    refuse_quit: Arc<std::sync::atomic::AtomicBool>,
    closed: Arc<std::sync::atomic::AtomicBool>,
}

impl Seen {
    pub(crate) fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    /// Stops dropping the connection after `DELE`, so the next session can
    /// finish with `QUIT` and the test can prove a rolled-back delete is tried
    /// again.
    pub(crate) fn stop_dropping(&self) {
        self.drop_after_dele.store(false, Ordering::SeqCst);
    }

    /// Lets `QUIT` commit again.
    pub(crate) fn allow_quit(&self) {
        self.refuse_quit.store(false, Ordering::SeqCst);
    }

    /// How many messages the server still holds. A committed `QUIT` is what
    /// removes one, so this is the server's own answer to "is it gone?".
    pub(crate) fn maildrop_len(&self) -> usize {
        self.maildrop.lock().unwrap().messages.len()
    }

    /// Closes the listener, so later connections are refused as they are when
    /// the server is down. Sessions already open are left to finish.
    pub(crate) fn stop(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    /// The highest number of sessions open at once; one account may only ever
    /// have one.
    pub(crate) fn peak_concurrent(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    pub(crate) fn commands(&self) -> Vec<String> {
        self.commands.lock().unwrap().clone()
    }

    /// Appends a message the way another client would: visible to the next
    /// session.
    pub(crate) fn deliver(&self, message: TestMessage) {
        self.maildrop.lock().unwrap().messages.push(message);
    }

    /// Replaces a message's UIDL, as a server that renumbered its maildrop
    /// does on the next session.
    pub(crate) fn renumber(&self, uidl: &str, replacement: &str) {
        if let Some(message) = self
            .maildrop
            .lock()
            .unwrap()
            .messages
            .iter_mut()
            .find(|message| message.uidl == uidl)
        {
            message.uidl = replacement.to_owned();
        }
    }

    pub(crate) fn waited_for(&self, count: usize) -> bool {
        self.waited_for_commands(count, |command| command == "QUIT")
    }

    /// Waits until `count` commands satisfy `matches`, so a test can wait for
    /// a `DELE` rather than for the end of the round.
    pub(crate) fn waited_for_commands(&self, count: usize, matches: impl Fn(&str) -> bool) -> bool {
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(2) {
            if self.commands().iter().filter(|line| matches(line)).count() >= count {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }
}

/// Binds an ephemeral port and answers connections until the test runtime ends.
pub(crate) async fn start(script: Script) -> (u16, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Seen {
        connections: Arc::new(AtomicUsize::new(0)),
        concurrent: Arc::new(AtomicUsize::new(0)),
        peak: Arc::new(AtomicUsize::new(0)),
        commands: Arc::new(Mutex::new(Vec::new())),
        maildrop: Arc::new(Mutex::new(Maildrop {
            messages: script.messages.clone(),
        })),
        drop_after_dele: Arc::new(std::sync::atomic::AtomicBool::new(script.drop_after_dele)),
        refuse_quit: Arc::new(std::sync::atomic::AtomicBool::new(script.refuse_quit)),
        closed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };
    let state = seen.clone();
    tokio::spawn(async move {
        loop {
            // Poll the closed flag so the listener can be dropped on demand;
            // once it is gone, later connections are refused.
            let accepted =
                tokio::time::timeout(std::time::Duration::from_millis(25), listener.accept()).await;
            let stream = match accepted {
                Ok(Ok((stream, _))) => stream,
                Ok(Err(_)) => return,
                Err(_) => {
                    if state.closed.load(Ordering::SeqCst) {
                        return;
                    }
                    continue;
                }
            };
            state.connections.fetch_add(1, Ordering::SeqCst);
            let now = state.concurrent.fetch_add(1, Ordering::SeqCst) + 1;
            state.peak.fetch_max(now, Ordering::SeqCst);
            let script = script.clone();
            let seen = state.clone();
            tokio::spawn(async move {
                let _ = serve(stream, script, seen.clone()).await;
                seen.concurrent.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    (port, seen)
}

async fn serve(stream: TcpStream, script: Script, seen: Seen) -> std::io::Result<()> {
    let mut peer = BufReader::new(stream);
    peer.get_mut()
        .write_all(format!("{}\r\n", script.greeting).as_bytes())
        .await?;
    let mut deleted: Vec<usize> = Vec::new();
    loop {
        let mut line = String::new();
        if peer.read_line(&mut line).await? == 0 {
            // A dropped connection rolls back its DELE, as a real server does.
            return Ok(());
        }
        let command = line.trim_end_matches(['\r', '\n']).to_owned();
        // Never keep a password in the recorded history.
        let record = if command.starts_with("PASS ") {
            "PASS".to_owned()
        } else {
            command.clone()
        };
        seen.commands.lock().unwrap().push(record);
        let (reply, end) = respond(&command, &script, &seen, &mut deleted);
        peer.get_mut().write_all(reply.as_bytes()).await?;
        // A dropped connection rolls back its DELE, as a real server does.
        let dropping = script.drop_after_dele && seen.drop_after_dele.load(Ordering::SeqCst);
        if dropping && command_verb(&command) == "DELE" {
            return Ok(());
        }
        if end {
            // QUIT commits the deletions in one step, unless the server says
            // it could not.
            let refusing = script.refuse_quit && seen.refuse_quit.load(Ordering::SeqCst);
            if command.eq_ignore_ascii_case("QUIT") && !refusing {
                let mut maildrop = seen.maildrop.lock().unwrap();
                let mut kept = Vec::with_capacity(maildrop.messages.len());
                for (index, message) in maildrop.messages.drain(..).enumerate() {
                    if !deleted.contains(&index) {
                        kept.push(message);
                    }
                }
                maildrop.messages = kept;
            }
            return Ok(());
        }
    }
}

fn respond(
    command: &str,
    script: &Script,
    seen: &Seen,
    deleted: &mut Vec<usize>,
) -> (String, bool) {
    let upper = command.to_ascii_uppercase();
    let with_argument = command
        .split_ascii_whitespace()
        .nth(1)
        .and_then(|value| value.parse::<usize>().ok());
    let maildrop = seen.maildrop.lock().unwrap();
    let count = maildrop.messages.len();
    // The message a 1-based number names, if it is still listed.
    let message = with_argument
        .filter(|number| (1..=count).contains(number))
        .map(|number| (number, &maildrop.messages[number - 1]));
    if upper == "CAPA" {
        let mut text = String::from("+OK Capability list follows\r\n");
        for capability in &script.capabilities {
            text.push_str(capability);
            text.push_str("\r\n");
        }
        text.push_str(".\r\n");
        return (text, false);
    }
    if let Some(user) = command.strip_prefix("USER ") {
        return if user == script.username {
            ("+OK user accepted\r\n".to_owned(), false)
        } else {
            ("-ERR no such user\r\n".to_owned(), false)
        };
    }
    if let Some(password) = command.strip_prefix("PASS ") {
        return if password == script.password {
            ("+OK maildrop locked\r\n".to_owned(), false)
        } else {
            ("-ERR invalid password\r\n".to_owned(), false)
        };
    }
    match upper.split_ascii_whitespace().next().unwrap_or_default() {
        "STAT" => {
            let total: usize = maildrop.messages.iter().map(TestMessage::size).sum();
            (format!("+OK {count} {total}\r\n"), false)
        }
        "LIST" => {
            if with_argument.is_some() {
                return match message {
                    Some((number, message)) => {
                        (format!("+OK {number} {}\r\n", message.size()), false)
                    }
                    None => ("-ERR no such message\r\n".to_owned(), false),
                };
            }
            let mut text = format!("+OK {count} messages\r\n");
            for (index, message) in maildrop.messages.iter().enumerate() {
                text.push_str(&format!("{} {}\r\n", index + 1, message.size()));
            }
            text.push_str(".\r\n");
            (text, false)
        }
        "UIDL" => {
            if !script
                .capabilities
                .iter()
                .any(|capability| capability.eq_ignore_ascii_case("UIDL"))
            {
                return ("-ERR UIDL not supported\r\n".to_owned(), false);
            }
            if with_argument.is_some() {
                return match message {
                    Some((number, message)) => {
                        (format!("+OK {number} {}\r\n", message.uidl), false)
                    }
                    None => ("-ERR no such message\r\n".to_owned(), false),
                };
            }
            let mut text = format!("+OK {count} messages\r\n");
            for (index, message) in maildrop.messages.iter().enumerate() {
                text.push_str(&format!("{} {}\r\n", index + 1, message.uidl));
            }
            text.push_str(".\r\n");
            (text, false)
        }
        "TOP" => {
            if !script
                .capabilities
                .iter()
                .any(|capability| capability.eq_ignore_ascii_case("TOP"))
            {
                return ("-ERR TOP not supported\r\n".to_owned(), false);
            }
            match message {
                // `TOP n 0` is the header block; the client only asks for 0.
                Some((_, message)) => (
                    format!("+OK\r\n{}\r\n.\r\n", stuff(message.header())),
                    false,
                ),
                None => ("-ERR no such message\r\n".to_owned(), false),
            }
        }
        "RETR" => match message {
            Some((number, message)) => {
                if deleted.contains(&(number - 1)) {
                    ("-ERR message deleted\r\n".to_owned(), false)
                } else {
                    (
                        format!(
                            "+OK {} octets\r\n{}\r\n.\r\n",
                            message.size(),
                            stuff(&message.raw)
                        ),
                        false,
                    )
                }
            }
            None => ("-ERR no such message\r\n".to_owned(), false),
        },
        "DELE" => match message {
            Some((number, _)) => {
                if !deleted.contains(&(number - 1)) {
                    deleted.push(number - 1);
                }
                ("+OK marked for deletion\r\n".to_owned(), false)
            }
            None => ("-ERR no such message\r\n".to_owned(), false),
        },
        "QUIT" => {
            if script.refuse_quit && seen.refuse_quit.load(Ordering::SeqCst) {
                ("-ERR cannot commit\r\n".to_owned(), true)
            } else {
                ("+OK bye\r\n".to_owned(), true)
            }
        }
        "NOOP" => ("+OK\r\n".to_owned(), false),
        _ => ("-ERR unsupported\r\n".to_owned(), false),
    }
}

/// The verb of a command line, uppercased: `DELE 3` is `DELE`.
fn command_verb(command: &str) -> String {
    command
        .split_ascii_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase()
}

/// Byte-stuffs a block for the wire: a line that begins with `.` gains one
/// more, and the block is returned without its trailing line ending so the
/// caller can put the terminator on its own line.
fn stuff(text: &str) -> String {
    text.trim_end_matches(['\r', '\n'])
        .split('\n')
        .map(|line| {
            let line = line.trim_end_matches('\r');
            if line.starts_with('.') {
                format!(".{line}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}
