//! Offline loopback IMAP + 50k SQLite WAL/FTS5 benchmark harness.
//!
//! Compiled only when the `test-support` feature is enabled. Keeps all data
//! strictly synthetic and emits no host paths or credentials.

use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rusqlite::params;
use serde_json::json;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    runtime::Handle,
    task::JoinHandle,
};
use uuid::Uuid;

use crate::{
    Account, CreateAccountRequest, EmailDetail, MailxCore,
    diagnostics::{BodyFetchMode, BodyFetchOutcome, DiagnosticEvent, DiagnosticSink},
    events::{CoreEvent, EventSink},
    mail::FolderRole,
    secrets::{SecretStore, SecretStoreError, SecretValue},
    sync::folders::FolderRecord,
};

struct BenchDir(PathBuf);

impl BenchDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("mailx-bench-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).expect("create bench temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for BenchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct BenchSecrets(Mutex<HashMap<String, SecretValue>>);

impl SecretStore for BenchSecrets {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }

    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().insert(key.to_owned(), value.clone());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

/// Captures `DiagnosticEvent::BodyFetch` events for offline benchmark aggregation.
#[derive(Clone, Default)]
pub struct BenchDiagnostics {
    events: Arc<Mutex<Vec<DiagnosticEvent>>>,
}

impl BenchDiagnostics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&self) {
        self.events.lock().unwrap().clear();
    }

    pub fn snapshot(&self) -> Vec<DiagnosticEvent> {
        self.events.lock().unwrap().clone()
    }
}

impl EventSink for BenchDiagnostics {
    fn emit(&self, _event: &CoreEvent) {}

    fn diagnostics(&self) -> Option<DiagnosticSink> {
        let events = self.events.clone();
        Some(Arc::new(move |event| {
            if matches!(event, DiagnosticEvent::BodyFetch { .. }) {
                events.lock().unwrap().push(event);
            }
        }))
    }
}

/// Summary metrics extracted from one benchmark pass over a corpus.
#[derive(Clone, Debug, Default)]
pub struct BenchRunReport {
    pub scenario: String,
    pub total_messages: usize,
    pub ready_count: usize,
    pub partial_ready_count: usize,
    pub failed_count: usize,
    pub hit_rate_pct: f64,
    pub wall_ms: u64,
    pub p50_ms: u64,
    pub p95_ms: u64,
    pub p99_ms: u64,
    pub avg_connect_ms: f64,
    pub avg_transfer_ms: f64,
    pub avg_process_ms: f64,
    pub connections: usize,
    pub examines: usize,
    pub bodystructure_queries: usize,
    pub full_fetches: usize,
    pub part_fetches: usize,
    pub injected_faults: usize,
    pub wire_bytes: u64,
    pub total_attempts: u64,
    pub errors_by_code: HashMap<String, usize>,
}

impl BenchRunReport {
    pub fn format_markdown_row(&self) -> String {
        let errs = if self.errors_by_code.is_empty() {
            "-".to_owned()
        } else {
            let mut items: Vec<_> = self.errors_by_code.iter().collect();
            items.sort_by_key(|(k, _)| *k);
            items
                .into_iter()
                .map(|(k, v)| format!("{k}:{v}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        format!(
            "| {} | {}/{} ({:.1}%) | {} | {} / {} / {} | {} | {} | {} | {:.2} MB | {} |",
            self.scenario,
            self.ready_count,
            self.total_messages,
            self.hit_rate_pct,
            self.wall_ms,
            self.p50_ms,
            self.p95_ms,
            self.p99_ms,
            self.connections,
            self.examines,
            self.bodystructure_queries,
            self.wire_bytes as f64 / (1024.0 * 1024.0),
            errs,
        )
    }
}

/// Timing and fault-injection profile for the loopback Mock IMAP server.
#[derive(Clone, Debug)]
pub struct MockImapProfile {
    pub connect_delay: Duration,
    pub command_rtt: Duration,
    /// Simulated wire throughput cap in bytes/sec (`None` = unthrottled loopback).
    pub bandwidth_bytes_per_sec: Option<u64>,
    /// UIDs whose first fetch triggers an abrupt TCP EOF partway through the frame.
    pub first_attempt_drop_uids: HashSet<u32>,
}

impl Default for MockImapProfile {
    fn default() -> Self {
        Self {
            connect_delay: Duration::from_millis(12),
            command_rtt: Duration::from_millis(2),
            bandwidth_bytes_per_sec: Some(12 * 1024 * 1024),
            first_attempt_drop_uids: HashSet::new(),
        }
    }
}

#[derive(Clone)]
pub struct MockMessage {
    pub uid: u32,
    pub raw: Vec<u8>,
    pub raw_header: Vec<u8>,
    pub bodystructure: String,
    pub sections: HashMap<String, Vec<u8>>,
}

#[derive(Default)]
struct MockCounters {
    connections: AtomicUsize,
    examines: AtomicUsize,
    bodystructure_queries: AtomicUsize,
    full_fetches: AtomicUsize,
    part_fetches: AtomicUsize,
    injected_faults: AtomicUsize,
    wire_bytes: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MockStatsSnapshot {
    pub connections: usize,
    pub examines: usize,
    pub bodystructure_queries: usize,
    pub full_fetches: usize,
    pub part_fetches: usize,
    pub injected_faults: usize,
    pub wire_bytes: u64,
}

struct MockState {
    profile: Mutex<MockImapProfile>,
    messages: HashMap<u32, MockMessage>,
    seen_fault_uids: Mutex<HashSet<u32>>,
    counters: MockCounters,
    total_exists: u32,
}

pub struct MockImapServer {
    addr: SocketAddr,
    state: Arc<MockState>,
    accept_task: JoinHandle<()>,
}

impl MockImapServer {
    pub fn spawn(
        handle: &Handle,
        messages: Vec<MockMessage>,
        total_exists: u32,
        profile: MockImapProfile,
    ) -> Self {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock imap");
        std_listener
            .set_nonblocking(true)
            .expect("nonblocking mock imap");
        let addr = std_listener.local_addr().expect("mock imap local addr");
        let map = messages
            .into_iter()
            .map(|m| (m.uid, m))
            .collect::<HashMap<_, _>>();
        let state = Arc::new(MockState {
            profile: Mutex::new(profile),
            messages: map,
            seen_fault_uids: Mutex::new(HashSet::new()),
            counters: MockCounters::default(),
            total_exists,
        });
        let accept_state = state.clone();
        let accept_task = handle.spawn(async move {
            let listener = TcpListener::from_std(std_listener).expect("tokio tcp listener");
            while let Ok((stream, _)) = listener.accept().await {
                let conn_state = accept_state.clone();
                tokio::spawn(async move {
                    let _ = handle_client(stream, conn_state).await;
                });
            }
        });
        Self {
            addr,
            state,
            accept_task,
        }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn reset_metrics_and_faults(&self, profile: MockImapProfile) {
        *self.state.profile.lock().unwrap() = profile;
        self.state.seen_fault_uids.lock().unwrap().clear();
        self.state.counters.connections.store(0, Ordering::Relaxed);
        self.state.counters.examines.store(0, Ordering::Relaxed);
        self.state
            .counters
            .bodystructure_queries
            .store(0, Ordering::Relaxed);
        self.state.counters.full_fetches.store(0, Ordering::Relaxed);
        self.state.counters.part_fetches.store(0, Ordering::Relaxed);
        self.state
            .counters
            .injected_faults
            .store(0, Ordering::Relaxed);
        self.state.counters.wire_bytes.store(0, Ordering::Relaxed);
    }

    pub fn stats(&self) -> MockStatsSnapshot {
        MockStatsSnapshot {
            connections: self.state.counters.connections.load(Ordering::Relaxed),
            examines: self.state.counters.examines.load(Ordering::Relaxed),
            bodystructure_queries: self
                .state
                .counters
                .bodystructure_queries
                .load(Ordering::Relaxed),
            full_fetches: self.state.counters.full_fetches.load(Ordering::Relaxed),
            part_fetches: self.state.counters.part_fetches.load(Ordering::Relaxed),
            injected_faults: self.state.counters.injected_faults.load(Ordering::Relaxed),
            wire_bytes: self.state.counters.wire_bytes.load(Ordering::Relaxed),
        }
    }
}

impl Drop for MockImapServer {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn handle_client(stream: TcpStream, state: Arc<MockState>) -> std::io::Result<()> {
    let _ = stream.set_nodelay(true);
    state.counters.connections.fetch_add(1, Ordering::Relaxed);
    let profile = state.profile.lock().unwrap().clone();
    if !profile.connect_delay.is_zero() {
        tokio::time::sleep(profile.connect_delay).await;
    }
    let mut reader = BufReader::new(stream);
    write_tracked(
        reader.get_mut(),
        b"* OK MailX synthetic benchmark IMAP ready\r\n",
        &state.counters,
        None,
    )
    .await?;

    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let Some((tag, cmd)) = trimmed.split_once(' ') else {
            break;
        };
        let profile = state.profile.lock().unwrap().clone();
        if !profile.command_rtt.is_zero() {
            tokio::time::sleep(profile.command_rtt).await;
        }
        let upper = cmd.to_ascii_uppercase();
        if upper.starts_with("LOGIN ") {
            let reply = format!("{tag} OK LOGIN completed\r\n");
            write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None).await?;
        } else if upper == "CAPABILITY" {
            let reply = format!("* CAPABILITY IMAP4rev1\r\n{tag} OK CAPABILITY completed\r\n");
            write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None).await?;
        } else if upper.starts_with("ID ") {
            let reply = format!("* ID NIL\r\n{tag} OK ID completed\r\n");
            write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None).await?;
        } else if upper == "NOOP" {
            let reply = format!("{tag} OK NOOP completed\r\n");
            write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None).await?;
        } else if upper == "LOGOUT" {
            let reply = format!("* BYE logging out\r\n{tag} OK LOGOUT completed\r\n");
            write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None).await?;
            break;
        } else if upper.starts_with("EXAMINE ") {
            state.counters.examines.fetch_add(1, Ordering::Relaxed);
            let exists = state.total_exists;
            let next = exists.saturating_add(1);
            let reply = format!(
                "* {exists} EXISTS\r\n* OK [UIDVALIDITY 7] validity\r\n* OK [UIDNEXT {next}] next\r\n{tag} OK [READ-ONLY] EXAMINE completed\r\n"
            );
            write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None).await?;
        } else if let Some(rest) = upper.strip_prefix("UID FETCH ") {
            let Some((uid_str, spec_upper)) = rest.split_once(' ') else {
                let reply = format!("{tag} BAD malformed UID FETCH\r\n");
                write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None).await?;
                continue;
            };
            let Ok(uid) = uid_str.parse::<u32>() else {
                let reply = format!("{tag} BAD invalid UID\r\n");
                write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None).await?;
                continue;
            };
            let should_drop = profile.first_attempt_drop_uids.contains(&uid)
                && state.seen_fault_uids.lock().unwrap().insert(uid);
            if should_drop {
                state
                    .counters
                    .injected_faults
                    .fetch_add(1, Ordering::Relaxed);
                let partial = format!("* 1 FETCH (UID {uid} BODY[] {{512}}\r\nFrom: drop");
                let _ = write_tracked(reader.get_mut(), partial.as_bytes(), &state.counters, None)
                    .await;
                let _ = reader.get_mut().shutdown().await;
                break;
            }
            let Some(msg) = state.messages.get(&uid) else {
                let reply = format!("{tag} OK UID FETCH completed (not found)\r\n");
                write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None).await?;
                continue;
            };
            if spec_upper.contains("BODYSTRUCTURE") {
                state
                    .counters
                    .bodystructure_queries
                    .fetch_add(1, Ordering::Relaxed);
                let reply = format!(
                    "* 1 FETCH (UID {uid} BODYSTRUCTURE {})\r\n{tag} OK UID FETCH completed\r\n",
                    msg.bodystructure
                );
                write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None).await?;
            } else if spec_upper.contains("BODY.PEEK[]") {
                state.counters.full_fetches.fetch_add(1, Ordering::Relaxed);
                let mut payload =
                    format!("* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n", msg.raw.len()).into_bytes();
                payload.extend_from_slice(&msg.raw);
                payload
                    .extend_from_slice(format!(")\r\n{tag} OK UID FETCH completed\r\n").as_bytes());
                write_tracked(
                    reader.get_mut(),
                    &payload,
                    &state.counters,
                    profile.bandwidth_bytes_per_sec,
                )
                .await?;
            } else {
                let requested = parse_requested_sections(cmd);
                if requested.is_empty() {
                    let reply = format!("{tag} BAD unsupported fetch items\r\n");
                    write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None)
                        .await?;
                    continue;
                }
                state.counters.part_fetches.fetch_add(1, Ordering::Relaxed);
                let mut payload = format!("* 1 FETCH (UID {uid}").into_bytes();
                for sec in requested {
                    let bytes = if sec.eq_ignore_ascii_case("HEADER") {
                        msg.raw_header.as_slice()
                    } else {
                        msg.sections
                            .get(&sec)
                            .map(Vec::as_slice)
                            .unwrap_or_default()
                    };
                    payload.extend_from_slice(
                        format!(" BODY[{}] {{{}}}\r\n", sec, bytes.len()).as_bytes(),
                    );
                    payload.extend_from_slice(bytes);
                }
                payload
                    .extend_from_slice(format!(")\r\n{tag} OK UID FETCH completed\r\n").as_bytes());
                write_tracked(
                    reader.get_mut(),
                    &payload,
                    &state.counters,
                    profile.bandwidth_bytes_per_sec,
                )
                .await?;
            }
        } else {
            let reply = format!("{tag} BAD unsupported command\r\n");
            write_tracked(reader.get_mut(), reply.as_bytes(), &state.counters, None).await?;
        }
    }
    Ok(())
}

fn parse_requested_sections(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = cmd.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].len() >= 10 && bytes[i..i + 10].eq_ignore_ascii_case(b"BODY.PEEK[") {
            let start = i + 10;
            if let Some(rel_end) = bytes[start..].iter().position(|&b| b == b']') {
                let sec = &cmd[start..start + rel_end];
                if !sec.is_empty() {
                    out.push(sec.to_owned());
                }
                i = start + rel_end + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

async fn write_tracked(
    stream: &mut TcpStream,
    bytes: &[u8],
    counters: &MockCounters,
    bw_bps: Option<u64>,
) -> std::io::Result<()> {
    counters
        .wire_bytes
        .fetch_add(bytes.len() as u64, Ordering::Relaxed);
    if let Some(bps) = bw_bps.filter(|&v| v > 0)
        && bytes.len() > 16 * 1024
    {
        let nanos = (bytes.len() as u128 * 1_000_000_000u128) / u128::from(bps);
        if nanos > 0 {
            tokio::time::sleep(Duration::from_nanos(
                u64::try_from(nanos).unwrap_or(u64::MAX),
            ))
            .await;
        }
    }
    stream.write_all(bytes).await?;
    stream.flush().await
}

/// Where Graph accounts of this process read mail instead of Microsoft's server.
static GRAPH_BASE_URL: OnceLock<url::Url> = OnceLock::new();

/// That server with a fixed token, so nothing asks Microsoft for a fresh one.
pub(crate) fn graph_server() -> Option<(url::Url, crate::auth::credential::ProtocolCredential)> {
    let token = SecretValue::new("bench-token".into());
    GRAPH_BASE_URL.get().cloned().map(|url| {
        let credential = crate::auth::credential::ProtocolCredential::OAuth2(token);
        (url, credential)
    })
}

/// Loopback Microsoft Graph that only serves `GET /me/messages/{id}/$value`.
/// Like the real one it keeps a connection open between requests. It speaks no
/// TLS, so `connect_delay` stands for TCP and TLS setup: it holds back the first
/// answer on every new connection, counted from when the client connected.
struct MockGraphServer {
    base_url: url::Url,
    profile: Arc<Mutex<MockImapProfile>>,
    accept_task: JoinHandle<()>,
}

impl MockGraphServer {
    fn spawn(handle: &Handle, messages: HashMap<String, Vec<u8>>) -> Self {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock graph");
        std_listener
            .set_nonblocking(true)
            .expect("nonblocking mock graph");
        let addr = std_listener.local_addr().expect("mock graph local addr");
        let base_url = url::Url::parse(&format!("http://{addr}/v1.0")).expect("mock graph url");
        let profile = Arc::new(Mutex::new(MockImapProfile::default()));
        let messages = Arc::new(messages);
        let accept_profile = profile.clone();
        let accept_task = handle.spawn(async move {
            let listener = TcpListener::from_std(std_listener).expect("tokio tcp listener");
            while let Ok((stream, _)) = listener.accept().await {
                let (messages, profile) = (messages.clone(), accept_profile.clone());
                tokio::spawn(async move {
                    let _ = serve_graph_client(stream, &messages, &profile).await;
                });
            }
        });
        Self {
            base_url,
            profile,
            accept_task,
        }
    }
}

impl Drop for MockGraphServer {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn serve_graph_client(
    stream: TcpStream,
    messages: &HashMap<String, Vec<u8>>,
    profile: &Mutex<MockImapProfile>,
) -> std::io::Result<()> {
    let _ = stream.set_nodelay(true);
    let connect_delay = profile.lock().unwrap().connect_delay;
    tokio::time::sleep(connect_delay).await;
    let mut reader = BufReader::new(stream);
    let counters = MockCounters::default();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let raw = line
            .strip_prefix("GET /v1.0/me/messages/")
            .and_then(|rest| rest.split_once("/$value "))
            .and_then(|(id, _)| messages.get(id));
        while line != "\r\n" {
            line.clear();
            if reader.read_line(&mut line).await? == 0 {
                return Ok(());
            }
        }
        let profile = profile.lock().unwrap().clone();
        tokio::time::sleep(profile.command_rtt).await;
        let (status, body) = match raw {
            Some(raw) => ("200 OK", raw.as_slice()),
            None => ("404 Not Found", [].as_slice()),
        };
        let mut reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        reply.extend_from_slice(body);
        write_tracked(
            reader.get_mut(),
            &reply,
            &counters,
            profile.bandwidth_bytes_per_sec,
        )
        .await?;
    }
}

/// Valid 1x1 transparent PNG bytes used for synthetic inline `cid:` images.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0x60, 0x00, 0x02, 0x00,
    0x00, 0x05, 0x00, 0x01, 0xE2, 0x26, 0x05, 0x9B, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
    0xAE, 0x42, 0x60, 0x82,
];

fn make_plain_html_message(uid: u32, target_bytes: usize) -> MockMessage {
    let repeat_block = format!(
        "Paragraph for synthetic message {uid}: MailX local-first benchmark body content with Chinese 邮件正文加载性能测试数据. "
    );
    let mut text_body = String::with_capacity(target_bytes / 2);
    while text_body.len() < target_bytes / 2 {
        text_body.push_str(&repeat_block);
        text_body.push_str("\r\n");
    }
    let html_body = format!(
        "<html><body><h2>Synthetic {uid}</h2><p>{}</p><a href=\"https://example.test/{uid}\">Open link</a></body></html>",
        text_body.replace("\r\n", "<br>")
    );
    let boundary = format!("alt-b-{uid}");
    let header_base = format!(
        "From: Synthetic Sender <sender{uid}@example.test>\r\n\
         To: Bench User <bench@example.test>\r\n\
         Subject: Benchmark Email #{uid}\r\n\
         Date: Mon, 07 Dec 2026 02:00:00 +0000\r\n\
         Message-ID: <bench-{uid}@example.test>\r\n\
         MIME-Version: 1.0\r\n"
    );
    let raw_header = format!(
        "{header_base}Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\r\n"
    )
    .into_bytes();
    let part1 = text_body.as_bytes().to_vec();
    let part2 = html_body.as_bytes().to_vec();
    let mut raw = raw_header.clone();
    raw.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Type: text/plain; charset=\"utf-8\"\r\nContent-Transfer-Encoding: 8bit\r\n\r\n"
        )
        .as_bytes(),
    );
    raw.extend_from_slice(&part1);
    raw.extend_from_slice(
        format!(
            "\r\n--{boundary}\r\nContent-Type: text/html; charset=\"utf-8\"\r\nContent-Transfer-Encoding: 8bit\r\n\r\n"
        )
        .as_bytes(),
    );
    raw.extend_from_slice(&part2);
    raw.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let p1_lines = part1.iter().filter(|&&b| b == b'\n').count().max(1);
    let p2_lines = part2.iter().filter(|&&b| b == b'\n').count().max(1);
    let bodystructure = format!(
        "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" {} {p1_lines} NIL NIL NIL)\
         (\"TEXT\" \"HTML\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" {} {p2_lines} NIL NIL NIL)\
         \"ALTERNATIVE\" (\"BOUNDARY\" \"{boundary}\") NIL NIL)",
        part1.len(),
        part2.len()
    );
    let mut sections = HashMap::new();
    sections.insert("1".to_owned(), part1);
    sections.insert("2".to_owned(), part2);
    MockMessage {
        uid,
        raw,
        raw_header,
        bodystructure,
        sections,
    }
}

fn make_mixed_message(
    uid: u32,
    body_bytes: usize,
    inline_count: usize,
    attach_decoded_bytes: usize,
) -> MockMessage {
    let repeat_block = format!(
        "Synthetic structured MIME {uid} with inline resources and optional attachment. 邮件正文基准数据. "
    );
    let mut text_body = String::with_capacity(body_bytes / 2);
    while text_body.len() < body_bytes / 3 {
        text_body.push_str(&repeat_block);
        text_body.push_str("\r\n");
    }
    let mut img_tags = String::new();
    for idx in 0..inline_count {
        img_tags.push_str(&format!(
            "<img src=\"cid:img-{uid}-{idx}@example.test\" alt=\"inline-{idx}\">"
        ));
    }
    let html_body = format!(
        "<html><body><p>{}</p>{img_tags}<a href=\"https://example.test/doc/{uid}\">Doc</a></body></html>",
        text_body.replace("\r\n", "<br>")
    );
    let inline_images = (0..inline_count)
        .map(|_| InlineImage::png(TINY_PNG.to_vec()))
        .collect::<Vec<_>>();
    assemble_structured_message(
        uid,
        text_body,
        html_body,
        &inline_images,
        attach_decoded_bytes,
    )
}

/// One related image of a synthetic message, named `cid:img-{uid}-{index}@example.test`.
struct InlineImage {
    subtype: &'static str,
    extension: &'static str,
    bytes: Vec<u8>,
}

impl InlineImage {
    fn png(bytes: Vec<u8>) -> Self {
        Self {
            subtype: "png",
            extension: "png",
            bytes,
        }
    }

    fn jpeg(bytes: Vec<u8>) -> Self {
        Self {
            subtype: "jpeg",
            extension: "jpg",
            bytes,
        }
    }
}

/// Wraps the given text and HTML, related images and an optional PDF attachment
/// into one MIME message with a matching BODYSTRUCTURE and section table.
fn assemble_structured_message(
    uid: u32,
    text_body: String,
    html_body: String,
    inline_images: &[InlineImage],
    attach_decoded_bytes: usize,
) -> MockMessage {
    let b_mixed = format!("mix-b-{uid}");
    let b_rel = format!("rel-b-{uid}");
    let b_alt = format!("alt-b-{uid}");
    let has_attachment = attach_decoded_bytes > 0;
    let root_ct = if has_attachment {
        format!("Content-Type: multipart/mixed; boundary=\"{b_mixed}\"")
    } else {
        format!("Content-Type: multipart/related; boundary=\"{b_rel}\"")
    };
    let header_base = format!(
        "From: Synthetic Sender <sender{uid}@example.test>\r\n\
         To: Bench User <bench@example.test>\r\n\
         Subject: Benchmark Structured #{uid}\r\n\
         Date: Mon, 07 Dec 2026 02:00:00 +0000\r\n\
         Message-ID: <bench-struct-{uid}@example.test>\r\n\
         MIME-Version: 1.0\r\n"
    );
    let raw_header = format!("{header_base}{root_ct}\r\n\r\n").into_bytes();

    let mut sections = HashMap::new();
    let mut raw = raw_header.clone();
    if has_attachment {
        raw.extend_from_slice(
            format!("--{b_mixed}\r\nContent-Type: multipart/related; boundary=\"{b_rel}\"\r\n\r\n")
                .as_bytes(),
        );
    }
    raw.extend_from_slice(
        format!("--{b_rel}\r\nContent-Type: multipart/alternative; boundary=\"{b_alt}\"\r\n\r\n")
            .as_bytes(),
    );
    let p_plain = text_body.into_bytes();
    let p_html = html_body.into_bytes();
    let alt_prefix = if has_attachment { "1.1" } else { "1" };
    sections.insert(format!("{alt_prefix}.1"), p_plain.clone());
    sections.insert(format!("{alt_prefix}.2"), p_html.clone());

    raw.extend_from_slice(
        format!(
            "--{b_alt}\r\nContent-Type: text/plain; charset=\"utf-8\"\r\nContent-Transfer-Encoding: 8bit\r\n\r\n"
        )
        .as_bytes(),
    );
    raw.extend_from_slice(&p_plain);
    raw.extend_from_slice(
        format!(
            "\r\n--{b_alt}\r\nContent-Type: text/html; charset=\"utf-8\"\r\nContent-Transfer-Encoding: 8bit\r\n\r\n"
        )
        .as_bytes(),
    );
    raw.extend_from_slice(&p_html);
    raw.extend_from_slice(format!("\r\n--{b_alt}--\r\n").as_bytes());

    let mut inline_bs = Vec::new();
    for (idx, image) in inline_images.iter().enumerate() {
        let InlineImage {
            subtype, extension, ..
        } = image;
        let subtype_upper = subtype.to_ascii_uppercase();
        let image_b64 = BASE64.encode(&image.bytes);
        let sec = if has_attachment {
            format!("1.{}", idx + 2)
        } else {
            format!("{}", idx + 2)
        };
        sections.insert(sec, image_b64.as_bytes().to_vec());
        raw.extend_from_slice(
            format!(
                "--{b_rel}\r\nContent-Type: image/{subtype}; name=\"inline-{idx}.{extension}\"\r\nContent-Transfer-Encoding: base64\r\nContent-ID: <img-{uid}-{idx}@example.test>\r\nContent-Disposition: inline; filename=\"inline-{idx}.{extension}\"\r\n\r\n{image_b64}\r\n"
            )
            .as_bytes(),
        );
        inline_bs.push(format!(
            "(\"IMAGE\" \"{subtype_upper}\" (\"NAME\" \"inline-{idx}.{extension}\") \"<img-{uid}-{idx}@example.test>\" NIL \"BASE64\" {} NIL (\"INLINE\" (\"FILENAME\" \"inline-{idx}.{extension}\")) NIL)",
            image_b64.len()
        ));
    }
    raw.extend_from_slice(format!("--{b_rel}--\r\n").as_bytes());

    let p1_lines = p_plain.iter().filter(|&&b| b == b'\n').count().max(1);
    let p2_lines = p_html.iter().filter(|&&b| b == b'\n').count().max(1);
    let alt_bs = format!(
        "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" {} {p1_lines} NIL NIL NIL)\
         (\"TEXT\" \"HTML\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" {} {p2_lines} NIL NIL NIL)\
         \"ALTERNATIVE\" (\"BOUNDARY\" \"{b_alt}\") NIL NIL)",
        p_plain.len(),
        p_html.len()
    );
    let mut rel_children = alt_bs;
    for b in inline_bs {
        rel_children.push_str(&b);
    }
    let rel_bs = format!("({rel_children}\"RELATED\" (\"BOUNDARY\" \"{b_rel}\") NIL NIL)");

    let bodystructure = if has_attachment {
        let mut att_raw = vec![b'%'; attach_decoded_bytes];
        if att_raw.len() >= 8 {
            att_raw[..8].copy_from_slice(b"%PDF-1.4");
        }
        let att_b64 = BASE64.encode(&att_raw);
        sections.insert("2".to_owned(), att_b64.as_bytes().to_vec());
        raw.extend_from_slice(
            format!(
                "--{b_mixed}\r\nContent-Type: application/pdf; name=\"report-{uid}.pdf\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"report-{uid}.pdf\"\r\n\r\n{att_b64}\r\n--{b_mixed}--\r\n"
            )
            .as_bytes(),
        );
        format!(
            "({rel_bs}(\"APPLICATION\" \"PDF\" (\"NAME\" \"report-{uid}.pdf\") NIL NIL \"BASE64\" {} NIL (\"ATTACHMENT\" (\"FILENAME\" \"report-{uid}.pdf\")) NIL)\"MIXED\" (\"BOUNDARY\" \"{b_mixed}\") NIL NIL)",
            att_b64.len()
        )
    } else {
        rel_bs
    };

    MockMessage {
        uid,
        raw,
        raw_header,
        bodystructure,
        sections,
    }
}

/// Builds Corpus A: 50 INBOX Top messages totaling ~3.49 MiB (~3,660,000 bytes).
/// Pair with 23 `first_attempt_drop_uids` to reproduce the 54% (27/50) 0.7.1 hit rate.
pub fn build_corpus_3_5mb_faulty() -> (Vec<MockMessage>, HashSet<u32>) {
    let start_uid = 49_951u32;
    let mut messages = Vec::with_capacity(50);
    let mut drops = HashSet::new();
    for idx in 0..50u32 {
        let uid = start_uid + idx;
        let msg = match idx % 5 {
            0 => make_mixed_message(uid, 30_000, 1, 45_000),
            1 => make_mixed_message(uid, 54_000, 2, 0),
            _ => make_plain_html_message(uid, 81_000),
        };
        messages.push(msg);
        if idx < 23 {
            drops.insert(uid);
        }
    }
    (messages, drops)
}

/// Builds Corpus B: 50 INBOX Top messages (~12 MiB wire full vs ~1.6 MiB selective body).
pub fn build_corpus_mixed_attachments() -> Vec<MockMessage> {
    let start_uid = 49_951u32;
    let mut messages = Vec::with_capacity(50);
    for idx in 0..50u32 {
        let uid = start_uid + idx;
        let msg = if idx < 25 {
            make_plain_html_message(uid, 24_000)
        } else if idx < 40 {
            make_mixed_message(uid, 48_000, 2, 0)
        } else {
            let att_size = 550_000 + (idx as usize - 40) * 45_000;
            make_mixed_message(uid, 26_000, 1, att_size)
        };
        messages.push(msg);
    }
    messages
}

/// The kinds of mail a reader opens, for `benches/body_open.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderMailKind {
    /// Short transactional notice, about 6 KB of HTML.
    Notice,
    /// Marketing newsletter: about 100 KB of nested tables with inline styles,
    /// a style block, tracked links and blocked remote images.
    Newsletter,
    /// Long reply chain: twelve nested quotes, each with a dated reply header.
    Thread,
    /// Short text with six related photos of a few hundred KB each.
    Photos,
    /// Short text with a 3 MB PDF attachment.
    Attachment,
}

impl ReaderMailKind {
    pub const ALL: [Self; 5] = [
        Self::Notice,
        Self::Newsletter,
        Self::Thread,
        Self::Photos,
        Self::Attachment,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Notice => "notice",
            Self::Newsletter => "newsletter",
            Self::Thread => "thread",
            Self::Photos => "photos",
            Self::Attachment => "attachment",
        }
    }

    /// Kind of the message at `index` in [`BodyBenchFixture::top50_ids`].
    pub fn of_top50(index: usize) -> Self {
        // The ids are newest first, the corpus oldest first.
        Self::ALL[(49 - index) / 10]
    }

    fn message(self, uid: u32) -> MockMessage {
        match self {
            Self::Notice => {
                let html = notice_html(uid, 24);
                assemble_structured_message(uid, plain_lines(uid, 24), html, &[], 0)
            }
            Self::Newsletter => {
                let html = newsletter_html(uid, 40);
                assemble_structured_message(uid, plain_lines(uid, 120), html, &[], 0)
            }
            Self::Thread => {
                let html = thread_html(uid, 12);
                assemble_structured_message(uid, plain_lines(uid, 600), html, &[], 0)
            }
            Self::Photos => {
                let photos = (0..6)
                    .map(|index| InlineImage::jpeg(noise_jpeg(uid * 16 + index)))
                    .collect::<Vec<_>>();
                let images = (0..photos.len())
                    .map(|index| {
                        format!(
                            "<p>Photo {index} 现场照片</p><img src=\"cid:img-{uid}-{index}@example.test\" width=\"640\" alt=\"photo {index}\">"
                        )
                    })
                    .collect::<String>();
                let html = notice_html(uid, 8).replace("</body>", &format!("{images}</body>"));
                assemble_structured_message(uid, plain_lines(uid, 8), html, &photos, 0)
            }
            Self::Attachment => {
                let html = notice_html(uid, 24);
                assemble_structured_message(uid, plain_lines(uid, 24), html, &[], 3 * 1024 * 1024)
            }
        }
    }
}

/// Builds the reader corpus: ten messages of each [`ReaderMailKind`], in order.
/// Sizes and markup follow common real mail; every word in it is synthetic.
pub fn build_corpus_reader_kinds() -> Vec<MockMessage> {
    (0..50u32)
        .map(|index| ReaderMailKind::ALL[index as usize / 10].message(49_951 + index))
        .collect()
}

fn plain_lines(uid: u32, lines: usize) -> String {
    (0..lines)
        .map(|line| format!("Line {line} of synthetic message {uid}: 邮件正文打开耗时测试。\r\n"))
        .collect()
}

fn notice_html(uid: u32, paragraphs: usize) -> String {
    let body = (0..paragraphs)
        .map(|index| {
            format!(
                "<p style=\"margin:0 0 12px;font:14px/1.6 Arial,sans-serif;color:#333\">Notice {uid}-{index}: your synthetic request was processed. 您的合成请求已处理，详情见<a href=\"https://example.test/notice/{uid}/{index}\">这里</a>。</p>\r\n"
            )
        })
        .collect::<String>();
    format!("<html><head><title>Notice</title></head><body>{body}</body></html>")
}

fn newsletter_html(uid: u32, sections: usize) -> String {
    let mut style = String::from("body{margin:0;background:#f4f4f4}img{border:0;display:block}");
    for index in 0..60 {
        style.push_str(&format!(
            ".c{index}{{padding:{}px;color:#{:06x};font-size:{}px}}@media (max-width:600px){{.c{index}{{width:100%!important}}}}",
            index % 24,
            index * 4_211,
            12 + index % 8
        ));
    }
    let mut body = String::new();
    for index in 0..sections {
        body.push_str(&format!(
            "<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"background-color:#ffffff;border-collapse:collapse\"><tr><td align=\"center\" class=\"c{class}\" style=\"padding:16px 24px\">\
             <table width=\"600\" cellpadding=\"0\" cellspacing=\"0\" style=\"width:600px;max-width:100%\"><tr>\
             <td width=\"200\" valign=\"top\" style=\"padding-right:16px\"><a href=\"https://example.test/click?m={uid}&amp;s={index}&amp;t=image\"><img src=\"https://images.example.test/{uid}/{index}.jpg\" width=\"200\" height=\"140\" alt=\"Item {index}\" style=\"width:200px;height:auto\"></a></td>\
             <td valign=\"top\" style=\"font-family:Helvetica,Arial,sans-serif;font-size:15px;line-height:22px;color:#444444\"><h2 style=\"margin:0 0 8px;font-size:20px;line-height:26px;color:#111111\">Synthetic offer {index} 合成栏目</h2>\
             <p style=\"margin:0 0 12px\">Available until 2026-12-{day:02} 18:00. A paragraph of filler that is about as long as the text block of an ordinary newsletter card, 以及一段差不多长度的中文说明文字，用来接近真实营销邮件的排版。</p>\
             <table cellpadding=\"0\" cellspacing=\"0\"><tr><td style=\"background:#0a66c2;border-radius:4px;padding:10px 18px\"><a href=\"https://example.test/click?m={uid}&amp;s={index}&amp;t=button\" style=\"color:#ffffff;text-decoration:none;font-weight:bold\">View details</a></td></tr></table>\
             </td></tr></table></td></tr></table>\r\n",
            class = index % 60,
            day = 1 + index % 28,
        ));
    }
    format!("<html><head><style>{style}</style></head><body>{body}</body></html>")
}

fn thread_html(uid: u32, depth: usize) -> String {
    let mut html = String::new();
    for level in 0..depth {
        if level > 0 {
            html.push_str(&format!(
                "<div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">On Mon, Dec {day}, 2026 at 10:{level:02} AM Person {level} &lt;person{level}@example.test&gt; wrote:<br></div><blockquote class=\"gmail_quote\" style=\"margin:0 0 0 .8ex;border-left:1px #ccc solid;padding-left:1ex\">",
                day = 28 - level,
            ));
        }
        for paragraph in 0..16 {
            html.push_str(&format!(
                "<div style=\"font-family:Calibri,sans-serif;font-size:11pt\"><span lang=\"EN-US\">Reply {uid}-{level}-{paragraph}: let us review the draft on December {day} at 3:30 PM, or 下周三下午两点开会讨论第 {paragraph} 项。 The remaining text is filler of ordinary length for one paragraph of a working thread.</span><br></div>\r\n",
                day = 1 + (level * 16 + paragraph) % 28,
            ));
        }
    }
    for _ in 1..depth {
        html.push_str("</blockquote></div>");
    }
    format!("<html><body><div dir=\"ltr\">{html}</div></body></html>")
}

/// A 1280x960 JPEG of coarse deterministic noise: valid, a few hundred KB, and
/// different for every seed so no two messages share a blob.
fn noise_jpeg(seed: u32) -> Vec<u8> {
    const BLOCK: u32 = 4;
    let pixels = image::RgbImage::from_fn(1280, 960, |x, y| {
        let mut hash = (x / BLOCK)
            .wrapping_mul(0x9E37_79B1)
            .wrapping_add((y / BLOCK).wrapping_mul(0x85EB_CA77))
            .wrapping_add(seed.wrapping_mul(0xC2B2_AE3D));
        hash ^= hash >> 15;
        hash = hash.wrapping_mul(0x2C1B_3C6D);
        hash ^= hash >> 12;
        let [red, green, blue, _] = hash.to_le_bytes();
        image::Rgb([96 + red / 4, 96 + green / 4, 96 + blue / 4])
    });
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 80)
        .encode_image(&pixels)
        .expect("encode synthetic jpeg");
    bytes
}

pub struct BodyBenchFixture {
    pub server: MockImapServer,
    pub core: MailxCore,
    pub diagnostics: BenchDiagnostics,
    pub account: Account,
    pub folder_id: String,
    pub top50_ids: Vec<String>,
    pub top50_uids: Vec<u32>,
    _dir: BenchDir,
}

/// A Microsoft 365 mailbox in the same database as the IMAP one.
pub struct GraphBenchMailbox {
    /// Newest first, like [`BodyBenchFixture::top50_ids`].
    pub ids: Vec<String>,
    server: MockGraphServer,
}

impl BodyBenchFixture {
    /// Creates a real 50,000-message SQLite WAL + FTS5 trigram mailbox backed by an
    /// offline loopback TCP Mock IMAP server (no background `SyncManager` workers).
    pub fn open_50k(
        handle: &Handle,
        top50_messages: Vec<MockMessage>,
        profile: MockImapProfile,
    ) -> Self {
        assert_eq!(top50_messages.len(), 50);
        let dir = BenchDir::new();
        let diagnostics = BenchDiagnostics::new();
        let server = MockImapServer::spawn(handle, top50_messages.clone(), 50_000, profile);
        let core = MailxCore::open(
            dir.path(),
            Arc::new(BenchSecrets::default()),
            handle.clone(),
            Arc::new(diagnostics.clone()),
        )
        .expect("open MailxCore");

        let config = json!({
            "displayName": "Bench Account",
            "emailAddress": "bench@example.test",
            "providerId": null,
            "imap": {
                "host": "127.0.0.1",
                "port": server.addr().port(),
                "tls": "none",
                "username": "bench"
            },
            "smtp": {
                "host": "127.0.0.1",
                "port": server.addr().port(),
                "tls": "none",
                "username": "bench"
            },
            "authentication": {
                "kind": "password",
                "mode": "shared",
                "password": { "action": "replace", "value": "bench-secret" }
            },
            "route": { "kind": "direct" }
        });
        let create_req: CreateAccountRequest = serde_json::from_value(json!({
            "requestId": Uuid::new_v4().to_string(),
            "config": config,
        }))
        .expect("valid bench account config");

        let (account, folder_id, top50_ids, top50_uids) = {
            let mut service = core.accounts().expect("lock service");
            let account = service.create(create_req).expect("create bench account");
            service
                .store_folders(
                    &account.id,
                    &account.mailbox_source_id,
                    &[FolderRecord {
                        remote_name: "INBOX".into(),
                        parent_remote_name: None,
                        name: "INBOX".into(),
                        delimiter: Some("/".into()),
                        role: FolderRole::Inbox,
                        selectable: true,
                        attributes: Vec::new(),
                        status: Some(crate::imap::FolderStatus {
                            messages: 50_000,
                            unseen: 50,
                            uid_next: Some(50_001),
                            uid_validity: Some(7),
                            highest_modseq: None,
                        }),
                    }],
                )
                .expect("store folders");
            let folder_id = service
                .sync_folders(&account.id, &account.mailbox_source_id)
                .expect("sync folders")[0]
                .0
                .clone();
            let target = crate::accounts::messages::SyncTarget {
                account_id: account.id.clone(),
                mailbox_source_id: account.mailbox_source_id.clone(),
                folder_id: folder_id.clone(),
                uid_validity: 7,
            };
            service
                .ensure_generation(&target, "2026-01-01")
                .expect("ensure generation");

            let (top50_ids, top50_uids) =
                seed_50k_wal_fts(&mut service, &account, &folder_id, &top50_messages);
            (account, folder_id, top50_ids, top50_uids)
        };

        diagnostics.clear();
        Self {
            server,
            core,
            diagnostics,
            account,
            folder_id,
            top50_ids,
            top50_uids,
            _dir: dir,
        }
    }

    /// Closes parked body connections, so the next download connects again as
    /// the first one after a start does.
    pub fn drop_sessions(&self) {
        self.core.body_manager().clear_sessions_for_bench();
    }

    /// Adds a Microsoft 365 account whose Inbox holds `messages`. The account is
    /// created and checked as usual; only the server and the token of its body
    /// reads are replaced, for the whole process, so call this once.
    pub fn add_graph_mailbox(
        &self,
        handle: &Handle,
        messages: &[MockMessage],
    ) -> GraphBenchMailbox {
        let remote_id = |message: &MockMessage| format!("graph-{}", message.uid);
        let server = MockGraphServer::spawn(
            handle,
            messages
                .iter()
                .map(|message| (remote_id(message), message.raw.clone()))
                .collect(),
        );
        GRAPH_BASE_URL
            .set(server.base_url.clone())
            .expect("one Graph mailbox per process");

        let registration = crate::providers::oauth::lookup("microsoft-work")
            .expect("Microsoft 365 provider")
            .registration()
            .clone();
        let mailbox = "bench-graph@example.test";
        let request = crate::accounts::oauth::create_request(
            &registration,
            mailbox,
            crate::RouteInput::Direct,
            Uuid::new_v4().to_string(),
            serde_json::from_value(json!({ "displayName": "Bench 365", "color": null }))
                .expect("valid bench profile"),
        );
        let authorization = crate::auth::VerifiedAuthorization {
            binding: crate::auth::GrantBinding {
                provider_id: registration.id.clone(),
                issuer: "https://login.microsoftonline.com/bench/v2.0".into(),
                client_registration_id: registration.registration_id.clone(),
                client_id: registration.client_id.clone(),
                subject: "bench/bench".into(),
                mailbox: mailbox.into(),
                grant_id: Uuid::new_v4().to_string(),
                generation: 1,
                resource: registration.resource.clone(),
                scopes: registration.scopes.clone(),
            },
            tokens: crate::auth::TokenSet {
                access_token: SecretValue::new("bench-token".into()),
                refresh_token: Some(SecretValue::new("bench-refresh".into())),
                expires_at: u64::MAX / 2,
                target: None,
                scopes: registration.scopes.clone(),
                client_secret: None,
            },
        };

        let mut service = self.core.accounts().expect("lock service");
        let account = service
            .create_oauth(request, authorization, registration)
            .expect("create Graph bench account");
        service
            .store_folders(
                &account.id,
                &account.mailbox_source_id,
                &[FolderRecord {
                    remote_name: "graph-inbox".into(),
                    parent_remote_name: None,
                    name: "Inbox".into(),
                    delimiter: None,
                    role: FolderRole::Inbox,
                    selectable: true,
                    attributes: Vec::new(),
                    status: None,
                }],
            )
            .expect("store Graph folder");
        let target = crate::accounts::messages::SyncTarget {
            account_id: account.id.clone(),
            mailbox_source_id: account.mailbox_source_id.clone(),
            folder_id: service
                .sync_folders(&account.id, &account.mailbox_source_id)
                .expect("Graph sync folders")[0]
                .0
                .clone(),
            uid_validity: crate::storage::graph::UID_VALIDITY,
        };
        service
            .ensure_generation(&target, "2026-01-01")
            .expect("Graph generation");
        let items = messages
            .iter()
            .map(|message| (remote_id(message), None))
            .collect::<Vec<_>>();
        let assigned = service
            .graph_assign(&target, &items)
            .expect("assign Graph items")
            .expect("current Graph target");
        let records = assigned
            .iter()
            .zip(messages)
            .map(|(item, message)| crate::sync::headers::MessageRecord {
                uid: item.uid,
                message_id_header: Some(format!("graph-{}@example.test", message.uid)),
                original_message_id: None,
                provider_identity: None,
                sent_identity_policy: "standard",
                in_reply_to: None,
                references_header: None,
                subject: format!("Synthetic Mail Subject #{:05} 邮件测试", message.uid),
                from_name: Some("Synthetic".into()),
                from_address: "sender@example.test".into(),
                to_addresses: Vec::new(),
                cc_addresses: Vec::new(),
                reply_to_addresses: Vec::new(),
                received_at: format!("2026-02-05T00:{:02}:00.000Z", message.uid % 50),
                sent_at: None,
                // Graph does not tell the size before a download.
                size: None,
                is_read: true,
                is_flagged: false,
                flags: Vec::new(),
                has_attachment: false,
                detected_category: crate::mail::MailCategory::personal(),
                is_code_candidate: false,
                list_unsubscribe: None,
                list_unsubscribe_post: None,
            })
            .collect::<Vec<_>>();
        let highest = assigned.iter().map(|item| item.uid).max().unwrap_or(0);
        service
            .store_message_batch(&target, &records, highest)
            .expect("store Graph messages");
        let ids = assigned
            .iter()
            .rev()
            .map(|item| {
                service
                    .graph_message_id(&target, item.uid)
                    .expect("read Graph message id")
                    .expect("stored Graph message")
            })
            .collect();
        GraphBenchMailbox { ids, server }
    }

    /// [`Self::reset_top50`] for the Microsoft 365 mailbox.
    pub fn reset_graph(&self, mailbox: &GraphBenchMailbox, profile: MockImapProfile) {
        self.forget_bodies(&mailbox.ids);
        *mailbox.server.profile.lock().unwrap() = profile;
    }

    /// Clears Top-50 cached bodies, removes their on-disk blobs, and refreshes
    /// their FTS5 entries so the next benchmark iteration measures full cold writes.
    pub fn reset_top50(&self, profile: MockImapProfile) {
        self.forget_bodies(&self.top50_ids);
        self.server.reset_metrics_and_faults(profile);
    }

    fn forget_bodies(&self, ids: &[String]) {
        self.core.body_manager().clear_sessions_for_bench();
        let mut stale_hashes = Vec::new();
        let blobs_root = self._dir.path().join("blobs");
        {
            let mut service = self.core.accounts().expect("lock service");
            let db = service.bench_db_mut();
            let tx = db.transaction().expect("reset tx");
            {
                let mut select_sha = tx
                    .prepare_cached("SELECT raw_sha256 FROM message_bodies WHERE message_id = ?1")
                    .unwrap();
                let mut del_bodies = tx
                    .prepare_cached("DELETE FROM message_bodies WHERE message_id = ?1")
                    .unwrap();
                let mut del_parts = tx
                    .prepare_cached("DELETE FROM message_parts WHERE message_id = ?1")
                    .unwrap();
                let mut reset_msg = tx
                    .prepare_cached(
                        "UPDATE messages SET body_state = 'missing', body_failure = NULL,
                         preview = '', preview_state = 'missing' WHERE id = ?1",
                    )
                    .unwrap();
                for id in ids {
                    if let Ok(sha) = select_sha.query_row([id], |row| row.get::<_, String>(0)) {
                        stale_hashes.push(sha);
                    }
                    del_bodies.execute([id]).unwrap();
                    del_parts.execute([id]).unwrap();
                    reset_msg.execute([id]).unwrap();
                    crate::storage::search_index::refresh_message(&tx, id).unwrap();
                }
            }
            tx.commit().expect("commit reset");
        }
        for sha in stale_hashes {
            if sha.len() >= 2 {
                let _ = std::fs::remove_file(blobs_root.join(&sha[..2]).join(&sha));
            }
        }
        self.diagnostics.clear();
    }

    pub fn collect_report(
        &self,
        scenario: &str,
        wall: Duration,
        results: &[Result<EmailDetail, crate::AppError>],
    ) -> BenchRunReport {
        let mut ready_count = 0usize;
        let mut partial_ready_count = 0usize;
        let mut failed_count = 0usize;
        let mut errors_by_code: HashMap<String, usize> = HashMap::new();
        for res in results {
            match res {
                Ok(detail) if detail.body.is_some() => {
                    ready_count += 1;
                }
                Ok(detail) => {
                    failed_count += 1;
                    let code = detail
                        .body_failure
                        .map(|c| c.as_db_str().to_owned())
                        .unwrap_or_else(|| "unknown".to_owned());
                    *errors_by_code.entry(code).or_default() += 1;
                }
                Err(err) => {
                    failed_count += 1;
                    *errors_by_code.entry(format!("{:?}", err.code)).or_default() += 1;
                }
            }
        }
        let events = self.diagnostics.snapshot();
        let mut latencies = Vec::new();
        let mut connect_sum = 0u64;
        let mut transfer_sum = 0u64;
        let mut process_sum = 0u64;
        let mut total_attempts = 0u64;
        let mut net_events = 0u64;
        for ev in &events {
            if let DiagnosticEvent::BodyFetch {
                mode,
                outcome,
                elapsed_ms,
                connect_ms,
                transfer_ms,
                process_ms,
                attempts,
                ..
            } = ev
            {
                if *mode == BodyFetchMode::Foreground {
                    latencies.push(*elapsed_ms);
                }
                if *outcome == BodyFetchOutcome::PartialDownloaded {
                    partial_ready_count += 1;
                }
                if *attempts > 0 {
                    net_events += 1;
                    connect_sum += *connect_ms;
                    transfer_sum += *transfer_ms;
                    process_sum += *process_ms;
                    total_attempts += u64::from(*attempts);
                }
            }
        }
        latencies.sort_unstable();
        let pct = |p: usize| -> u64 {
            if latencies.is_empty() {
                return 0;
            }
            let idx = ((latencies.len() - 1) * p) / 100;
            latencies[idx]
        };
        let stats = self.server.stats();
        let denom = net_events.max(1) as f64;
        BenchRunReport {
            scenario: scenario.to_owned(),
            total_messages: results.len(),
            ready_count,
            partial_ready_count,
            failed_count,
            hit_rate_pct: if results.is_empty() {
                0.0
            } else {
                (ready_count as f64 / results.len() as f64) * 100.0
            },
            wall_ms: u64::try_from(wall.as_millis()).unwrap_or(u64::MAX),
            p50_ms: pct(50),
            p95_ms: pct(95),
            p99_ms: pct(99),
            avg_connect_ms: connect_sum as f64 / denom,
            avg_transfer_ms: transfer_sum as f64 / denom,
            avg_process_ms: process_sum as f64 / denom,
            connections: stats.connections,
            examines: stats.examines,
            bodystructure_queries: stats.bodystructure_queries,
            full_fetches: stats.full_fetches,
            part_fetches: stats.part_fetches,
            injected_faults: stats.injected_faults,
            wire_bytes: stats.wire_bytes,
            total_attempts,
            errors_by_code,
        }
    }
}

fn seed_50k_wal_fts(
    service: &mut crate::AccountService,
    account: &Account,
    folder_id: &str,
    top50: &[MockMessage],
) -> (Vec<String>, Vec<u32>) {
    let db = service.bench_db_mut();
    let tx = db.transaction().expect("seed 50k tx");
    let mut top50_ids = Vec::with_capacity(50);
    let mut top50_uids = Vec::with_capacity(50);
    let base_ts = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00.000Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let top_map: HashMap<u32, usize> = top50.iter().map(|m| (m.uid, m.raw.len())).collect();
    {
        let mut ins_msg = tx
            .prepare_cached(
                "INSERT INTO messages (
                    id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                    message_id_header, subject, from_name, from_address, to_addresses,
                    cc_addresses, reply_to_addresses, received_at, sent_at, size,
                    is_read, is_flagged, flags, has_attachment, remote_state, updated_at,
                    body_state, preview_state, preview, sync_link_state, body_retention,
                    threading_version
                ) VALUES (
                    ?1, ?2, ?3, ?4, 7, ?5,
                    ?6, ?7, 'Synthetic', 'sender@example.test', '[]',
                    '[]', '[]', ?8, ?8, ?9,
                    ?10, 0, '[]', ?11, 'present', ?8,
                    ?12, ?13, ?14, 'linked', 'cache', ?15
                )",
            )
            .unwrap();
        let mut ins_doc = tx
            .prepare_cached("INSERT INTO search_docs (email_id, has_body) VALUES (?1, ?2)")
            .unwrap();
        let mut ins_fts = tx
            .prepare_cached(
                "INSERT INTO search_fts (rowid, subject, people, preview, body, attachments)
                 VALUES (?1, ?2, 'Synthetic sender@example.test', ?3, ?4, '')",
            )
            .unwrap();
        let mut ins_body = tx
            .prepare_cached(
                "INSERT INTO message_bodies (
                    message_id, raw_sha256, raw_size, plain_text, sanitized_html,
                    sanitizer_version, links, remote_images_blocked, truncated, fetched_at
                ) VALUES (?1, ?2, 1024, ?3, '<p>cached</p>', ?4, '[]', 0, 0, ?5)",
            )
            .unwrap();
        let dummy_hash = "0".repeat(64);

        for idx in 0..50_000u32 {
            let uid = idx + 1;
            let id = format!("00000000-0000-4000-8000-{uid:012}");
            let ts = (base_ts + chrono::Duration::seconds(i64::from(uid) * 60))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            let is_top50 = uid > 49_950;
            let size: i64 = top_map
                .get(&uid)
                .map(|&s| s as i64)
                .unwrap_or(16_384 + i64::from(uid % 32_768));
            let is_ready_history = !is_top50 && idx % 5 == 0;
            let body_state = if is_ready_history { "ready" } else { "missing" };
            let preview_state = if is_ready_history { "ready" } else { "missing" };
            let preview = if is_ready_history {
                "Cached synthetic historical mail summary"
            } else {
                ""
            };
            let has_attachment = is_top50 && (uid - 49_951) >= 40;
            let subject = format!("Synthetic Mail Subject #{uid:05} 邮件测试");
            let msg_hdr = format!("<msg-{uid}@example.test>");
            ins_msg
                .execute(params![
                    id,
                    account.id,
                    account.mailbox_source_id,
                    folder_id,
                    uid,
                    msg_hdr,
                    subject,
                    ts,
                    size,
                    !is_top50,
                    has_attachment,
                    body_state,
                    preview_state,
                    preview,
                    crate::storage::conversations::THREADING_VERSION,
                ])
                .unwrap();

            ins_doc.execute(params![id, is_ready_history]).unwrap();
            let rowid = tx.last_insert_rowid();
            let fts_body = if is_ready_history {
                "Historical synthetic indexed body text for realistic FTS5 trigram B-tree size"
            } else {
                ""
            };
            ins_fts
                .execute(params![rowid, subject, preview, fts_body])
                .unwrap();

            if is_ready_history {
                ins_body
                    .execute(params![
                        id,
                        dummy_hash,
                        fts_body,
                        crate::mail::render::SANITIZER_VERSION,
                        ts
                    ])
                    .unwrap();
            }
            if is_top50 {
                top50_ids.push(id);
                top50_uids.push(uid);
            }
        }
        tx.execute(
            "UPDATE folder_sync_cursors SET highest_uid = 50000, backfill_done = 1 WHERE folder_id = ?1",
            [folder_id],
        )
        .unwrap();
        tx.execute(
            "UPDATE folders SET total_count = 50000, unread_count = 50 WHERE id = ?1",
            [folder_id],
        )
        .unwrap();
        tx.execute(
            "UPDATE search_index_state SET backfill_done = 1, local_done = 1 WHERE id = 1",
            [],
        )
        .unwrap();
    }
    tx.commit().expect("commit 50k wal/fts seed");
    // Reverse so newest email comes first (matches Inbox default descending order).
    top50_ids.reverse();
    top50_uids.reverse();
    (top50_ids, top50_uids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpus_a_matches_expected_3_49mb_size_and_fault_ratio() {
        let (corpus, drops) = build_corpus_3_5mb_faulty();
        let total: usize = corpus.iter().map(|m| m.raw.len()).sum();
        assert_eq!(corpus.len(), 50);
        assert_eq!(drops.len(), 23);
        let mb = total as f64 / (1024.0 * 1024.0);
        assert!(
            (3.2..=3.8).contains(&mb),
            "expected ~3.49 MiB corpus, got {mb:.2} MiB ({total} bytes)"
        );
    }

    #[test]
    fn reader_corpus_has_realistic_sizes_and_renders() {
        let corpus = build_corpus_reader_kinds();
        assert_eq!(corpus.len(), 50);
        for (position, kind) in ReaderMailKind::ALL.into_iter().enumerate() {
            let message = &corpus[position * 10];
            // `top50_ids` lists the same messages newest first.
            assert_eq!(ReaderMailKind::of_top50(49 - position * 10), kind);
            let rendered = crate::mail::render::render(&message.raw, "bench").unwrap();
            let html = rendered.sanitized_html.unwrap();
            let inline = rendered.parts.iter().filter(|part| part.is_inline).count();
            let (html_kb, raw_kb) = (html.len() / 1024, message.raw.len() / 1024);
            let expected = match kind {
                ReaderMailKind::Notice => (2..=16, 4..=32, 0),
                ReaderMailKind::Newsletter => (60..=200, 60..=250, 0),
                ReaderMailKind::Thread => (50..=200, 80..=300, 0),
                ReaderMailKind::Photos => (1..=16, 1_000..=6_000, 6),
                ReaderMailKind::Attachment => (2..=16, 3_500..=5_000, 0),
            };
            assert!(
                expected.0.contains(&html_kb)
                    && expected.1.contains(&raw_kb)
                    && expected.2 == inline,
                "{}: html {html_kb} KB, raw {raw_kb} KB, {inline} inline",
                kind.label()
            );
        }
    }
}
