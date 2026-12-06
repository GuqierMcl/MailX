//! A scripted POP3 server for tests. It records every connection and command
//! so tests can prove which protocol actually reached it.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Debug)]
pub(crate) struct Script {
    pub greeting: &'static str,
    pub capabilities: Vec<&'static str>,
    pub username: String,
    pub password: String,
}

impl Script {
    pub(crate) fn new(username: &str, password: &str) -> Self {
        Self {
            greeting: "+OK MailX test ready",
            capabilities: vec!["UIDL", "TOP"],
            username: username.into(),
            password: password.into(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Seen {
    connections: Arc<AtomicUsize>,
    commands: Arc<Mutex<Vec<String>>>,
}

impl Seen {
    pub(crate) fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    pub(crate) fn commands(&self) -> Vec<String> {
        self.commands.lock().unwrap().clone()
    }

    pub(crate) fn waited_for(&self, count: usize) -> bool {
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(2) {
            if self
                .commands()
                .iter()
                .filter(|line| *line == "QUIT")
                .count()
                >= count
            {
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
        commands: Arc::new(Mutex::new(Vec::new())),
    };
    let state = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            state.connections.fetch_add(1, Ordering::SeqCst);
            let script = script.clone();
            let seen = state.clone();
            tokio::spawn(async move {
                let _ = serve(stream, script, seen).await;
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
    loop {
        let mut line = String::new();
        if peer.read_line(&mut line).await? == 0 {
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
        let response = if command.eq_ignore_ascii_case("CAPA") {
            let mut text = String::from("+OK Capability list follows\r\n");
            for capability in &script.capabilities {
                text.push_str(capability);
                text.push_str("\r\n");
            }
            text.push_str(".\r\n");
            text
        } else if let Some(user) = command.strip_prefix("USER ") {
            if user == script.username {
                "+OK user accepted\r\n".to_owned()
            } else {
                "-ERR no such user\r\n".to_owned()
            }
        } else if let Some(password) = command.strip_prefix("PASS ") {
            if password == script.password {
                "+OK maildrop locked\r\n".to_owned()
            } else {
                "-ERR invalid password\r\n".to_owned()
            }
        } else if command.eq_ignore_ascii_case("QUIT") {
            peer.get_mut().write_all(b"+OK bye\r\n").await?;
            return Ok(());
        } else {
            "-ERR unsupported\r\n".to_owned()
        };
        peer.get_mut().write_all(response.as_bytes()).await?;
    }
}
