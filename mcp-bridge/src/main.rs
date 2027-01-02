//! `mailx-mcp`: stdio bridge between an MCP client and a running MailX.
//!
//! MCP clients launch this program and speak newline-delimited JSON-RPC over
//! its stdin/stdout. The bridge reads the discovery file written by MailX,
//! connects to the local endpoint it names, proves it holds the token, and
//! relays MCP messages in both directions while tracking idle periods and
//! in-flight requests:
//!
//! - When no request is in flight for `DEFAULT_IDLE_SECS` (180 s, overridable
//!   via `MAILX_MCP_IDLE_SECS` / `MAILX_MCP_IDLE_MS`), the bridge closes the
//!   upstream IPC stream cleanly so idle editor windows release their session
//!   slots on MailX.
//! - When the client sends another message after an idle disconnect, the
//!   bridge re-reads `mcp-discovery.json` (picking up any fresh token or
//!   endpoint after a MailX restart), reconnects, replays a cached stateful
//!   `initialize` + `notifications/initialized` sequence if the client is
//!   session-based, pushes `notifications/tools/list_changed`, and forwards the
//!   message seamlessly.
//! - When MailX refuses a connection because all session slots are busy, the
//!   bridge answers with JSON-RPC `-32002` (`MCP_CONNECTION_LIMIT`) instead of
//!   misleading `CORE_UNAVAILABLE`.
//! - When MailX cannot be reached on startup, the bridge answers the client's
//!   first request with JSON-RPC `-32001` (`CORE_UNAVAILABLE`) and exits 69.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{
    self, AsyncBufRead, AsyncBufReadExt as _, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _,
    BufReader,
};
use tokio::sync::mpsc;

mod connect;

/// Process exit status when MailX is unavailable (`EX_UNAVAILABLE`).
const EXIT_UNAVAILABLE: u8 = 69;
/// Exit status for bad command-line usage (`EX_USAGE`).
const EXIT_USAGE: u8 = 64;
/// JSON-RPC error code used for `CORE_UNAVAILABLE`. Inside the implementation
/// defined server-error range (-32000..-32099).
const CORE_UNAVAILABLE_CODE: i64 = -32001;
/// JSON-RPC error code used when MailX's local MCP session limit is reached.
const MCP_CONNECTION_LIMIT_CODE: i64 = -32002;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const DEGRADED_WAIT: Duration = Duration::from_secs(30);
/// How long replies may still drain after stdin reaches EOF.
const DRAIN_GRACE: Duration = Duration::from_secs(2);
/// Idle disconnect threshold when no request is in flight (default 180 s).
const DEFAULT_IDLE_SECS: u64 = 180;
/// Largest accepted JSON-RPC line on either side (32 MiB, matching server `LimitedRead`).
const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;
/// Largest `initialize` request cached for post-idle session replay.
const MAX_CACHED_INIT_BYTES: usize = 64 * 1024;
/// Maximum number of tracked in-flight request IDs per direction.
const MAX_IN_FLIGHT_IDS: usize = 1024;
/// Maximum age for an unanswered in-flight request ID before pruning so a
/// dropped or uncorrelatable reply cannot pin the idle timer forever.
const IN_FLIGHT_TTL: Duration = Duration::from_secs(600);
const MAX_ACK_BYTES: usize = 256;
const HINT: &str = "MailX 未运行，或未启用本地 MCP。请先启动 MailX，并在设置中开启 MCP。 / \
MailX is not running or local MCP is turned off. Start MailX and enable MCP in Settings.";

/// File name MailX writes in its data directory.
const DISCOVERY_FILE_NAME: &str = "mcp-discovery.json";
/// Same override variable the desktop host honours for its data directory.
const DATA_DIR_OVERRIDE: &str = "MAILX_DATA_DIR";
const DISCOVERY_OVERRIDE: &str = "MAILX_MCP_DISCOVERY";
const IDLE_SECS_OVERRIDE: &str = "MAILX_MCP_IDLE_SECS";
const IDLE_MS_OVERRIDE: &str = "MAILX_MCP_IDLE_MS";
const USAGE: &str = "usage: mailx-mcp [--discovery <path>]\n\
  --discovery <path>   discovery file written by MailX (default: MAILX_MCP_DISCOVERY, \
else the MailX data directory)";

#[derive(Debug, PartialEq, Eq)]
enum Reason {
    DiscoveryMissing,
    DiscoveryInvalid,
    ConnectFailed,
    HandshakeRejected,
}

impl Reason {
    fn as_str(&self) -> &'static str {
        match self {
            Self::DiscoveryMissing => "discoveryMissing",
            Self::DiscoveryInvalid => "discoveryInvalid",
            Self::ConnectFailed => "connectFailed",
            Self::HandshakeRejected => "handshakeRejected",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ConnectError {
    Unavailable(Reason, String),
    Busy { max_connections: Option<u64> },
}

#[derive(Debug, PartialEq, Eq)]
struct Discovery {
    endpoint: String,
    token: String,
    instance_id: Option<String>,
}

#[derive(Clone, Debug)]
struct CachedInitialize {
    params: Value,
    protocol_version: String,
}

#[derive(Default)]
struct SessionState {
    pending_init: Option<(Value, Value)>,
    cached_init: Option<CachedInitialize>,
    client_sent_initialized: bool,
    replay_seq: u64,
    in_flight_client_ids: Vec<(Value, tokio::time::Instant)>,
    in_flight_server_ids: Vec<(Value, tokio::time::Instant)>,
}

impl SessionState {
    fn prune_stale_in_flight(&mut self) {
        let now = tokio::time::Instant::now();
        self.in_flight_client_ids
            .retain(|(_, ts)| now.duration_since(*ts) <= IN_FLIGHT_TTL);
        self.in_flight_server_ids
            .retain(|(_, ts)| now.duration_since(*ts) <= IN_FLIGHT_TTL);
    }

    fn push_client_id(&mut self, id: Value) {
        if self.in_flight_client_ids.len() >= MAX_IN_FLIGHT_IDS {
            self.in_flight_client_ids.remove(0);
        }
        self.in_flight_client_ids
            .push((id, tokio::time::Instant::now()));
    }

    fn push_server_id(&mut self, id: Value) {
        if self.in_flight_server_ids.len() >= MAX_IN_FLIGHT_IDS {
            self.in_flight_server_ids.remove(0);
        }
        self.in_flight_server_ids
            .push((id, tokio::time::Instant::now()));
    }
}

/// Cancel-safe bounded newline-delimited reader.
///
/// The partial-line buffer lives in `self.buf` rather than inside an async
/// future's stack frame, so `next_line` can be safely polled inside
/// `tokio::select!`: if another branch wins while awaiting `fill_buf`, zero
/// previously consumed bytes are lost.
struct BoundedLineReader<R> {
    reader: BufReader<R>,
    buf: Vec<u8>,
}

impl<R: io::AsyncRead + Unpin> BoundedLineReader<R> {
    fn new(inner: R) -> Self {
        Self {
            reader: BufReader::new(inner),
            buf: Vec::new(),
        }
    }

    async fn next_line(&mut self, max_bytes: usize) -> Result<Option<String>, ReadLineError> {
        loop {
            let available = self
                .reader
                .fill_buf()
                .await
                .map_err(|_| ReadLineError::Io)?;
            if available.is_empty() {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                let raw = std::mem::take(&mut self.buf);
                return finish_line(raw);
            }
            if let Some(pos) = available.iter().position(|&b| b == b'\n') {
                if self.buf.len().saturating_add(pos) > max_bytes {
                    self.buf.clear();
                    self.reader.consume(pos + 1);
                    return Err(ReadLineError::TooLong);
                }
                self.buf.extend_from_slice(&available[..pos]);
                self.reader.consume(pos + 1);
                let raw = std::mem::take(&mut self.buf);
                return finish_line(raw);
            }
            let len = available.len();
            if self.buf.len().saturating_add(len) > max_bytes {
                self.buf.clear();
                self.reader.consume(len);
                return Err(ReadLineError::TooLong);
            }
            self.buf.extend_from_slice(available);
            self.reader.consume(len);
        }
    }
}

fn finish_line(mut buf: Vec<u8>) -> Result<Option<String>, ReadLineError> {
    if buf.ends_with(b"\r") {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| ReadLineError::Io)
}

enum StdinEvent {
    Line(String),
    TooLong,
    Eof,
}

#[derive(Debug, PartialEq, Eq)]
enum ReadLineError {
    TooLong,
    Io,
}

fn main() -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("mailx-mcp: cannot start the runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    let code = runtime.block_on(run_bridge());
    // `tokio::io::stdin()` reads on a blocking thread that cannot be
    // cancelled; a normal runtime drop would wait for it forever when the
    // server closed first while the client keeps stdin open.
    runtime.shutdown_background();
    code
}

async fn run_bridge() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let flag = match parse_args(&args) {
        Ok(flag) => flag,
        Err(message) => {
            eprintln!("mailx-mcp: {message}\n{USAGE}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let path = discovery_path(flag, &|name| std::env::var_os(name));
    let Some(path) = path else {
        return unavailable(
            Reason::DiscoveryMissing,
            "cannot work out where MailX keeps its data",
        )
        .await;
    };
    match connect_and_handshake(&path).await {
        Ok((stream, _discovery)) => run_session(&path, stream, idle_timeout()).await,
        Err(ConnectError::Unavailable(reason, detail)) => unavailable(reason, &detail).await,
        Err(ConnectError::Busy { max_connections }) => busy_on_startup(max_connections).await,
    }
}

fn idle_timeout() -> Duration {
    if let Some(ms) = std::env::var(IDLE_MS_OVERRIDE)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|ms| *ms >= 50)
    {
        return Duration::from_millis(ms);
    }
    if let Some(secs) = std::env::var(IDLE_SECS_OVERRIDE)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|secs| *secs >= 1)
    {
        return Duration::from_secs(secs);
    }
    Duration::from_secs(DEFAULT_IDLE_SECS)
}

async fn connect_and_handshake(
    path: &Path,
) -> Result<(impl connect::Stream + use<>, Discovery), ConnectError> {
    let discovery = read_discovery(path)?;
    let mut stream = tokio::time::timeout(HANDSHAKE_TIMEOUT, connect::open(&discovery.endpoint))
        .await
        .map_err(|_| {
            ConnectError::Unavailable(Reason::ConnectFailed, "connecting timed out".into())
        })?
        .map_err(|error| ConnectError::Unavailable(Reason::ConnectFailed, error.to_string()))?;
    tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake(&mut stream, &discovery.token))
        .await
        .map_err(|_| {
            ConnectError::Unavailable(Reason::HandshakeRejected, "handshake timed out".into())
        })??;
    Ok((stream, discovery))
}

async fn run_session<S>(path: &Path, initial_stream: S, idle_limit: Duration) -> ExitCode
where
    S: connect::Stream,
{
    let (stdin_tx, mut stdin_rx) = mpsc::channel::<StdinEvent>(64);
    tokio::spawn(async move {
        let mut reader = BufReader::new(io::stdin());
        loop {
            match read_bounded_line(&mut reader, MAX_MESSAGE_BYTES).await {
                Ok(Some(line)) => {
                    if stdin_tx.send(StdinEvent::Line(line)).await.is_err() {
                        break;
                    }
                }
                Ok(None) => {
                    let _ = stdin_tx.send(StdinEvent::Eof).await;
                    break;
                }
                Err(ReadLineError::TooLong) => {
                    let _ = stdin_tx.send(StdinEvent::TooLong).await;
                    break;
                }
                Err(ReadLineError::Io) => {
                    let _ = stdin_tx.send(StdinEvent::Eof).await;
                    break;
                }
            }
        }
    });

    let mut stdout = io::stdout();
    let mut state = SessionState::default();

    // Run the initial connected stream first.
    let mut connected_outcome = relay_connected(
        initial_stream,
        &mut stdin_rx,
        &mut stdout,
        &mut state,
        idle_limit,
    )
    .await;

    loop {
        match connected_outcome {
            ConnectedOutcome::Exit => return ExitCode::SUCCESS,
            ConnectedOutcome::IdleDisconnected => {}
        }

        // Wait on stdin while occupying zero server connection slots.
        let next_line = match stdin_rx.recv().await {
            Some(StdinEvent::Line(line)) => line,
            Some(StdinEvent::TooLong) => {
                eprintln!(
                    "mailx-mcp: client message exceeded {MAX_MESSAGE_BYTES} bytes, closing session"
                );
                fail_in_flight(&mut stdout, &mut state).await;
                return ExitCode::SUCCESS;
            }
            Some(StdinEvent::Eof) | None => {
                return ExitCode::SUCCESS;
            }
        };

        let req_id = extract_request_id(&next_line);
        let is_init = is_initialize_request(&next_line);

        let (stream, _discovery) = match connect_and_handshake(path).await {
            Ok(pair) => pair,
            Err(ConnectError::Busy { max_connections }) => {
                if let Some(id) = req_id {
                    let _ = write_json_line(&mut stdout, &busy_reply(&id, max_connections)).await;
                }
                connected_outcome = ConnectedOutcome::IdleDisconnected;
                continue;
            }
            Err(ConnectError::Unavailable(reason, _)) => {
                if let Some(id) = req_id {
                    let _ = write_json_line(&mut stdout, &unavailable_reply(&id, &reason)).await;
                }
                connected_outcome = ConnectedOutcome::IdleDisconnected;
                continue;
            }
        };

        let (read_half, mut write_half) = io::split(stream);
        let mut server_reader = BoundedLineReader::new(read_half);

        // Replay cached stateful `initialize` + `notifications/initialized` so
        // the new server session enters initialized state transparently.
        if let Some(cached) = state.cached_init.clone()
            && !is_init
        {
            state.replay_seq = state.replay_seq.saturating_add(1);
            let replay_id = format!("mailx-bridge-replay-{}", state.replay_seq);
            match replay_initialize(
                &mut server_reader,
                &mut write_half,
                &mut stdout,
                &mut state,
                &replay_id,
                &cached,
            )
            .await
            {
                ReplayOutcome::Ok => {
                    // Permissions or tool catalog may have changed while idle-disconnected.
                    let _ = write_raw_line(
                        &mut stdout,
                        r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#,
                    )
                    .await;
                }
                ReplayOutcome::TransientError => {
                    // Keep `cached_init` intact so the next client call can retry
                    // once MailX finishes restarting.
                    if let Some(id) = req_id {
                        let _ = write_json_line(
                            &mut stdout,
                            &unavailable_reply(&id, &Reason::ConnectFailed),
                        )
                        .await;
                    }
                    connected_outcome = ConnectedOutcome::IdleDisconnected;
                    continue;
                }
                ReplayOutcome::Rejected => {
                    state.cached_init = None;
                    if let Some(id) = req_id {
                        let _ = write_json_line(
                            &mut stdout,
                            &unavailable_reply(&id, &Reason::HandshakeRejected),
                        )
                        .await;
                    }
                    connected_outcome = ConnectedOutcome::IdleDisconnected;
                    continue;
                }
            }
        }

        // Forward the line that woke us from idle disconnect.
        observe_client_line(&next_line, &mut state);
        if write_raw_line(&mut write_half, &next_line).await.is_err() {
            fail_in_flight(&mut stdout, &mut state).await;
            return ExitCode::SUCCESS;
        }

        connected_outcome = relay_split(
            server_reader,
            write_half,
            &mut stdin_rx,
            &mut stdout,
            &mut state,
            idle_limit,
        )
        .await;
    }
}

enum ConnectedOutcome {
    IdleDisconnected,
    Exit,
}

enum ReplayOutcome {
    Ok,
    TransientError,
    Rejected,
}

async fn relay_connected<S>(
    stream: S,
    stdin_rx: &mut mpsc::Receiver<StdinEvent>,
    stdout: &mut io::Stdout,
    state: &mut SessionState,
    idle_limit: Duration,
) -> ConnectedOutcome
where
    S: connect::Stream,
{
    let (read_half, write_half) = io::split(stream);
    relay_split(
        BoundedLineReader::new(read_half),
        write_half,
        stdin_rx,
        stdout,
        state,
        idle_limit,
    )
    .await
}

async fn relay_split<R, W>(
    mut server_reader: BoundedLineReader<R>,
    mut write_half: W,
    stdin_rx: &mut mpsc::Receiver<StdinEvent>,
    stdout: &mut io::Stdout,
    state: &mut SessionState,
    idle_limit: Duration,
) -> ConnectedOutcome
where
    R: io::AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let idle_sleep = tokio::time::sleep(idle_limit);
    tokio::pin!(idle_sleep);

    loop {
        state.prune_stale_in_flight();
        let idle_armed =
            state.in_flight_client_ids.is_empty() && state.in_flight_server_ids.is_empty();
        tokio::select! {
            () = &mut idle_sleep, if idle_armed => {
                // Cleanly drop the upstream IPC connection so MailX frees the slot.
                let _ = write_half.shutdown().await;
                return ConnectedOutcome::IdleDisconnected;
            }
            event = stdin_rx.recv() => match event {
                Some(StdinEvent::Line(line)) => {
                    observe_client_line(&line, state);
                    if write_raw_line(&mut write_half, &line).await.is_err() {
                        fail_in_flight(stdout, state).await;
                        return ConnectedOutcome::Exit;
                    }
                    idle_sleep.as_mut().reset(tokio::time::Instant::now() + idle_limit);
                }
                Some(StdinEvent::TooLong) => {
                    eprintln!(
                        "mailx-mcp: client message exceeded {MAX_MESSAGE_BYTES} bytes, closing session"
                    );
                    fail_in_flight(stdout, state).await;
                    return ConnectedOutcome::Exit;
                }
                Some(StdinEvent::Eof) | None => {
                    let _ = write_half.flush().await;
                    let _ = tokio::time::timeout(DRAIN_GRACE, async {
                        while let Ok(Some(line)) =
                            server_reader.next_line(MAX_MESSAGE_BYTES).await
                        {
                            observe_server_line(&line, state);
                            if write_raw_line(stdout, &line).await.is_err() {
                                break;
                            }
                        }
                    })
                    .await;
                    let _ = stdout.flush().await;
                    return ConnectedOutcome::Exit;
                }
            },
            server_event = server_reader.next_line(MAX_MESSAGE_BYTES) => match server_event {
                Ok(Some(line)) => {
                    observe_server_line(&line, state);
                    if write_raw_line(stdout, &line).await.is_err() {
                        return ConnectedOutcome::Exit;
                    }
                    idle_sleep.as_mut().reset(tokio::time::Instant::now() + idle_limit);
                }
                Ok(None) | Err(_) => {
                    fail_in_flight(stdout, state).await;
                    return ConnectedOutcome::Exit;
                }
            }
        }
    }
}

async fn fail_in_flight(stdout: &mut io::Stdout, state: &mut SessionState) {
    for (id, _) in state.in_flight_client_ids.drain(..) {
        let _ = write_json_line(stdout, &unavailable_reply(&id, &Reason::ConnectFailed)).await;
    }
    state.in_flight_server_ids.clear();
    let _ = stdout.flush().await;
}

async fn replay_initialize<R, W>(
    server_reader: &mut BoundedLineReader<R>,
    write_half: &mut W,
    stdout: &mut io::Stdout,
    state: &mut SessionState,
    replay_id: &str,
    cached: &CachedInitialize,
) -> ReplayOutcome
where
    R: io::AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let req = json!({
        "jsonrpc": "2.0",
        "id": replay_id,
        "method": "initialize",
        "params": cached.params,
    });
    if write_json_line(write_half, &req).await.is_err() {
        return ReplayOutcome::TransientError;
    }
    let outcome = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        loop {
            let Ok(Some(line)) = server_reader.next_line(MAX_MESSAGE_BYTES).await else {
                return ReplayOutcome::TransientError;
            };
            let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if obj.get("id").and_then(Value::as_str) == Some(replay_id) {
                let version = obj
                    .get("result")
                    .and_then(|r| r.get("protocolVersion"))
                    .and_then(Value::as_str);
                return if obj.get("error").is_none()
                    && version == Some(cached.protocol_version.as_str())
                {
                    ReplayOutcome::Ok
                } else {
                    ReplayOutcome::Rejected
                };
            }
            // Forward any server-initiated notifications or requests (e.g. ping / roots/list)
            // received during replay and track their IDs if present.
            if obj.get("method").is_some() {
                observe_server_line(&line, state);
                let _ = write_raw_line(stdout, &line).await;
            }
        }
    })
    .await
    .unwrap_or(ReplayOutcome::TransientError);
    if !matches!(outcome, ReplayOutcome::Ok) {
        return outcome;
    }
    if !state.client_sent_initialized {
        return ReplayOutcome::Ok;
    }
    if write_raw_line(
        write_half,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )
    .await
    .is_ok()
    {
        ReplayOutcome::Ok
    } else {
        ReplayOutcome::TransientError
    }
}

fn observe_client_line(line: &str, state: &mut SessionState) {
    match serde_json::from_str::<Value>(line) {
        Ok(Value::Object(obj)) => observe_client_object(&obj, line.len(), state),
        Ok(Value::Array(items)) => {
            for item in items {
                if let Value::Object(obj) = item {
                    observe_client_object(&obj, line.len(), state);
                }
            }
        }
        _ => {}
    }
}

fn observe_client_object(
    obj: &serde_json::Map<String, Value>,
    line_len: usize,
    state: &mut SessionState,
) {
    let method = obj.get("method").and_then(Value::as_str);
    let id = obj.get("id").filter(|id| !id.is_null());
    match (method, id) {
        (Some("initialize"), Some(req_id)) => {
            state.client_sent_initialized = false;
            if line_len <= MAX_CACHED_INIT_BYTES {
                let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));
                state.pending_init = Some((req_id.clone(), params));
            }
            state.push_client_id(req_id.clone());
        }
        (Some("notifications/initialized"), None) => {
            state.client_sent_initialized = true;
        }
        (Some("notifications/cancelled"), None) => {
            if let Some(req_id) = obj.get("params").and_then(|p| p.get("requestId")) {
                remove_first(&mut state.in_flight_client_ids, req_id);
            }
        }
        (Some(_), Some(req_id)) => {
            state.push_client_id(req_id.clone());
        }
        (None, Some(resp_id)) => {
            remove_first(&mut state.in_flight_server_ids, resp_id);
        }
        _ => {}
    }
}

fn observe_server_line(line: &str, state: &mut SessionState) {
    match serde_json::from_str::<Value>(line) {
        Ok(Value::Object(obj)) => observe_server_object(&obj, state),
        Ok(Value::Array(items)) => {
            for item in items {
                if let Value::Object(obj) = item {
                    observe_server_object(&obj, state);
                }
            }
        }
        _ => {}
    }
}

fn observe_server_object(obj: &serde_json::Map<String, Value>, state: &mut SessionState) {
    let method = obj.get("method").and_then(Value::as_str);
    let id = obj.get("id").filter(|id| !id.is_null());
    match (method, id) {
        (Some(_), Some(req_id)) => {
            state.push_server_id(req_id.clone());
        }
        (None, Some(resp_id)) => {
            remove_first(&mut state.in_flight_client_ids, resp_id);
            if state
                .pending_init
                .as_ref()
                .is_some_and(|(init_id, _)| init_id == resp_id)
                && let Some((_, params)) = state.pending_init.take()
                && obj.get("error").is_none()
                && let Some(protocol_version) = obj
                    .get("result")
                    .and_then(|r| r.get("protocolVersion"))
                    .and_then(Value::as_str)
                    .filter(|v| !v.is_empty())
            {
                state.cached_init = Some(CachedInitialize {
                    params,
                    protocol_version: protocol_version.to_owned(),
                });
            }
        }
        (None, None)
            if obj.get("error").is_some()
                && obj.get("id").is_some_and(Value::is_null)
                && state.in_flight_client_ids.len() == 1 =>
        {
            // A JSON-RPC parse/invalid-request error with `"id": null` cannot be
            // correlated by ID; when only one client request was pending, clear it
            // so the idle timer is not pinned.
            state.in_flight_client_ids.clear();
        }
        _ => {}
    }
}

fn remove_first(list: &mut Vec<(Value, tokio::time::Instant)>, target: &Value) {
    if let Some(pos) = list.iter().position(|(item, _)| item == target) {
        list.remove(pos);
    }
}

fn extract_request_id(line: &str) -> Option<Value> {
    let Value::Object(obj) = serde_json::from_str::<Value>(line).ok()? else {
        return None;
    };
    obj.get("method").and_then(Value::as_str)?;
    obj.get("id").filter(|id| !id.is_null()).cloned()
}

fn is_initialize_request(line: &str) -> bool {
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    obj.get("method").and_then(Value::as_str) == Some("initialize")
}

/// Reads one newline-terminated UTF-8 line up to `max_bytes` without unbounded
/// allocation. Returns `Ok(None)` on clean EOF and `Err(TooLong)` as soon as a
/// line exceeds `max_bytes`.
async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, ReadLineError> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await.map_err(|_| ReadLineError::Io)?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len().saturating_add(pos) > max_bytes {
                reader.consume(pos + 1);
                return Err(ReadLineError::TooLong);
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            break;
        }
        let len = available.len();
        if buf.len().saturating_add(len) > max_bytes {
            reader.consume(len);
            return Err(ReadLineError::TooLong);
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
    if buf.ends_with(b"\r") {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| ReadLineError::Io)
}

async fn write_raw_line<W: AsyncWrite + Unpin>(writer: &mut W, line: &str) -> io::Result<()> {
    writer.write_all(line.as_bytes()).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await
}

async fn write_json_line<W: AsyncWrite + Unpin>(writer: &mut W, value: &Value) -> io::Result<()> {
    let serialized =
        serde_json::to_string(value).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_raw_line(writer, &serialized).await
}

fn read_discovery(path: &Path) -> Result<Discovery, ConnectError> {
    let bytes = std::fs::read(path).map_err(|error| {
        let reason = if error.kind() == std::io::ErrorKind::NotFound {
            Reason::DiscoveryMissing
        } else {
            Reason::DiscoveryInvalid
        };
        ConnectError::Unavailable(reason, format!("{}: {error}", path.display()))
    })?;
    parse_discovery(&bytes).ok_or_else(|| {
        ConnectError::Unavailable(
            Reason::DiscoveryInvalid,
            format!("{}: unreadable", path.display()),
        )
    })
}

fn parse_discovery(bytes: &[u8]) -> Option<Discovery> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    if value.get("version")?.as_u64()? != 1 {
        return None;
    }
    let endpoint = value.get("endpoint")?.as_str()?.to_owned();
    let token = value.get("token")?.as_str()?.to_owned();
    let instance_id = value
        .get("instanceId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    (!endpoint.is_empty() && !token.is_empty()).then_some(Discovery {
        endpoint,
        token,
        instance_id,
    })
}

/// Sends the hello line and reads the answer one byte at a time, so no MCP
/// bytes that follow the answer are consumed.
async fn handshake<S>(stream: &mut S, token: &str) -> Result<(), ConnectError>
where
    S: io::AsyncRead + io::AsyncWrite + Unpin,
{
    let rejected =
        |detail: &str| ConnectError::Unavailable(Reason::HandshakeRejected, detail.to_owned());
    let hello = format!("{}\n", json!({"bridge": 1, "token": token}));
    stream
        .write_all(hello.as_bytes())
        .await
        .map_err(|_| rejected("could not send the handshake"))?;
    let mut ack = Vec::new();
    loop {
        match stream.read_u8().await {
            Ok(b'\n') => break,
            Ok(byte) if ack.len() < MAX_ACK_BYTES => ack.push(byte),
            _ => return Err(rejected("connection closed during the handshake")),
        }
    }
    parse_handshake_ack(&ack)
}

fn parse_handshake_ack(ack: &[u8]) -> Result<(), ConnectError> {
    if ack == b"{\"ok\":true}" {
        return Ok(());
    }
    if let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(ack)
        && obj.get("reason").and_then(Value::as_str) == Some("busy")
    {
        return Err(ConnectError::Busy {
            max_connections: obj.get("maxConnections").and_then(Value::as_u64),
        });
    }
    Err(ConnectError::Unavailable(
        Reason::HandshakeRejected,
        "MailX refused the token or has no free slot".to_owned(),
    ))
}

fn parse_args(args: &[OsString]) -> Result<Option<PathBuf>, String> {
    let mut path = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.to_str() {
            Some("--discovery") => {
                let value = iter.next().ok_or("--discovery needs a path")?;
                path = Some(PathBuf::from(value));
            }
            Some(text) if text.starts_with("--discovery=") => {
                path = Some(PathBuf::from(&text["--discovery=".len()..]));
            }
            _ => return Err(format!("unexpected argument {arg:?}")),
        }
    }
    Ok(path)
}

/// Resolution order: `--discovery`, `MAILX_MCP_DISCOVERY`, then the MailX
/// data directory.
///
/// COUPLING: the data directory mirrors `desktop/src/storage_location.rs`
/// (`MAILX_DATA_DIR` override, otherwise `<platform data base>/MailX`). If the
/// desktop host changes where it keeps data, change `default_data_dir` too.
fn discovery_path(
    flag: Option<PathBuf>,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    let non_empty = |name: &str| env(name).filter(|value| !value.is_empty());
    if let Some(path) = flag {
        return Some(path);
    }
    if let Some(path) = non_empty(DISCOVERY_OVERRIDE) {
        return Some(PathBuf::from(path));
    }
    let data_dir = match non_empty(DATA_DIR_OVERRIDE) {
        Some(dir) => PathBuf::from(dir),
        None => default_data_dir(env)?,
    };
    Some(data_dir.join(DISCOVERY_FILE_NAME))
}

/// `<base>/MailX`, where base is Application Support (macOS), `%APPDATA%`
/// (Windows) or `$XDG_DATA_HOME` / `~/.local/share` (Linux and other Unix).
fn default_data_dir(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let non_empty = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        non_empty("APPDATA")?
    } else if cfg!(target_os = "macos") {
        non_empty("HOME")?.join("Library/Application Support")
    } else {
        non_empty("XDG_DATA_HOME")
            .filter(|dir| dir.is_absolute())
            .or_else(|| non_empty("HOME").map(|home| home.join(".local/share")))?
    };
    Some(base.join("MailX"))
}

/// MailX cannot be reached: tell the client why, once, then exit 69.
async fn unavailable(reason: Reason, detail: &str) -> ExitCode {
    eprintln!(
        "mailx-mcp: CORE_UNAVAILABLE ({}): {detail}. {HINT}",
        reason.as_str()
    );
    let _ = tokio::time::timeout(
        DEGRADED_WAIT,
        answer_first_request(|id| unavailable_reply(id, &reason)),
    )
    .await;
    ExitCode::from(EXIT_UNAVAILABLE)
}

/// MailX reached its local MCP session limit: tell the client clearly, then exit 69.
async fn busy_on_startup(max_connections: Option<u64>) -> ExitCode {
    eprintln!(
        "mailx-mcp: MCP_CONNECTION_LIMIT (maxConnections={:?}): close idle MCP sessions or raise the limit in MailX Settings -> MCP.",
        max_connections
    );
    let _ = tokio::time::timeout(
        DEGRADED_WAIT,
        answer_first_request(|id| busy_reply(id, max_connections)),
    )
    .await;
    ExitCode::from(EXIT_UNAVAILABLE)
}

/// Reads stdin lines until one is a JSON-RPC request (has an `id`), answers it
/// with the supplied error reply, and returns. Notifications and junk get no reply.
async fn answer_first_request(make_reply: impl Fn(&Value) -> Value) {
    let mut reader = BufReader::new(io::stdin());
    while let Ok(Some(line)) = read_bounded_line(&mut reader, MAX_MESSAGE_BYTES).await {
        let Ok(Value::Object(message)) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = message.get("id").filter(|id| !id.is_null()) else {
            continue;
        };
        let reply = make_reply(id);
        let mut out = io::stdout();
        let _ = write_json_line(&mut out, &reply).await;
        return;
    }
}

fn unavailable_reply(id: &Value, reason: &Reason) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": CORE_UNAVAILABLE_CODE,
            "message": format!("CORE_UNAVAILABLE: {HINT}"),
            "data": {"code": "CORE_UNAVAILABLE", "reason": reason.as_str()},
        },
    })
}

fn busy_reply(id: &Value, max_connections: Option<u64>) -> Value {
    let limit_desc = max_connections
        .map(|n| format!(" ({n})"))
        .unwrap_or_default();
    let mut data = serde_json::Map::new();
    data.insert("code".into(), json!("MCP_CONNECTION_LIMIT"));
    data.insert("reason".into(), json!("connectionLimitReached"));
    if let Some(limit) = max_connections {
        data.insert("maxConnections".into(), json!(limit));
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": MCP_CONNECTION_LIMIT_CODE,
            "message": format!(
                "MCP_CONNECTION_LIMIT: MailX 本地 MCP 已达到最大并发连接数上限{limit_desc}，请关闭闲置窗口或在「设置 → MCP」中调高上限。 / \
                 MailX local MCP reached its concurrent connection limit{limit_desc}. Close idle sessions or raise the limit in Settings -> MCP."
            ),
            "data": Value::Object(data),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn flag_beats_env_beats_data_dir() {
        let env = env_of(&[
            (DISCOVERY_OVERRIDE, "/from/env.json"),
            (DATA_DIR_OVERRIDE, "/data"),
        ]);
        assert_eq!(
            discovery_path(Some("/flag.json".into()), &env),
            Some(PathBuf::from("/flag.json"))
        );
        assert_eq!(
            discovery_path(None, &env),
            Some(PathBuf::from("/from/env.json"))
        );
        let env = env_of(&[(DATA_DIR_OVERRIDE, "/data")]);
        assert_eq!(
            discovery_path(None, &env),
            Some(PathBuf::from("/data").join(DISCOVERY_FILE_NAME))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_default_matches_the_desktop_host() {
        let env = env_of(&[("HOME", "/Users/me")]);
        assert_eq!(
            discovery_path(None, &env),
            Some(PathBuf::from(
                "/Users/me/Library/Application Support/MailX/mcp-discovery.json"
            ))
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_default_matches_the_desktop_host() {
        let env = env_of(&[("HOME", "/home/me")]);
        assert_eq!(
            discovery_path(None, &env),
            Some(PathBuf::from(
                "/home/me/.local/share/MailX/mcp-discovery.json"
            ))
        );
        let env = env_of(&[("HOME", "/home/me"), ("XDG_DATA_HOME", "/xdg")]);
        assert_eq!(
            discovery_path(None, &env),
            Some(PathBuf::from("/xdg/MailX/mcp-discovery.json"))
        );
    }

    #[test]
    fn no_home_means_no_default() {
        assert_eq!(discovery_path(None, &env_of(&[])), None);
    }

    #[test]
    fn args_accept_both_flag_forms_and_reject_others() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(parse_args(&args(&[])), Ok(None));
        assert_eq!(
            parse_args(&args(&["--discovery", "/a"])),
            Ok(Some(PathBuf::from("/a")))
        );
        assert_eq!(
            parse_args(&args(&["--discovery=/b"])),
            Ok(Some(PathBuf::from("/b")))
        );
        assert!(parse_args(&args(&["--discovery"])).is_err());
        assert!(parse_args(&args(&["--nope"])).is_err());
    }

    #[test]
    fn discovery_parsing_requires_version_endpoint_and_token() {
        assert_eq!(
            parse_discovery(
                br#"{"version":1,"endpoint":"/s","token":"t","pid":1,"instanceId":"i"}"#
            ),
            Some(Discovery {
                endpoint: "/s".into(),
                token: "t".into(),
                instance_id: Some("i".into()),
            })
        );
        for bad in [
            &br#"{"version":2,"endpoint":"/s","token":"t"}"#[..],
            br#"{"version":1,"endpoint":"","token":"t"}"#,
            br#"{"version":1,"endpoint":"/s"}"#,
            b"nope",
        ] {
            assert_eq!(parse_discovery(bad), None);
        }
    }

    #[test]
    fn handshake_ack_parses_ok_busy_and_generic_reject() {
        assert_eq!(parse_handshake_ack(br#"{"ok":true}"#), Ok(()));
        assert_eq!(
            parse_handshake_ack(br#"{"ok":false,"reason":"busy","maxConnections":32}"#),
            Err(ConnectError::Busy {
                max_connections: Some(32)
            })
        );
        assert!(matches!(
            parse_handshake_ack(br#"{"ok":false}"#),
            Err(ConnectError::Unavailable(Reason::HandshakeRejected, _))
        ));
    }

    #[test]
    fn the_error_reply_echoes_the_id_and_carries_the_code() {
        let reply = unavailable_reply(&json!(7), &Reason::ConnectFailed);
        assert_eq!(reply["id"], 7);
        assert_eq!(reply["error"]["code"], CORE_UNAVAILABLE_CODE);
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .starts_with("CORE_UNAVAILABLE")
        );
        assert_eq!(reply["error"]["data"]["code"], "CORE_UNAVAILABLE");
        assert_eq!(reply["error"]["data"]["reason"], "connectFailed");

        let busy = busy_reply(&json!(9), Some(32));
        assert_eq!(busy["id"], 9);
        assert_eq!(busy["error"]["code"], MCP_CONNECTION_LIMIT_CODE);
        assert_eq!(busy["error"]["data"]["code"], "MCP_CONNECTION_LIMIT");
        assert_eq!(busy["error"]["data"]["maxConnections"], 32);
    }

    #[tokio::test]
    async fn bounded_line_reader_enforces_limit_without_unbounded_growth() {
        let data = b"ok\n123456\n";
        let mut reader = BufReader::new(&data[..]);
        assert_eq!(
            read_bounded_line(&mut reader, 5).await,
            Ok(Some("ok".to_owned()))
        );
        assert_eq!(
            read_bounded_line(&mut reader, 5).await,
            Err(ReadLineError::TooLong)
        );
    }
}
