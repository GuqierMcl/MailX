//! Server lifecycle: start, accept loop, sessions, stop.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mailx_core::tools::{McpActivityLog, Tools};
use rmcp::RoleServer;
use rmcp::ServiceExt as _;
use rmcp::service::Peer;
use rmcp::transport::async_rw::AsyncRwTransport;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::{JoinHandle, JoinSet};

use crate::discovery::{self, DISCOVERY_VERSION, Discovery};
use crate::handler::MailxMcp;
use crate::handshake::{HandshakeError, server_handshake};
use crate::ipc::{Listener, Stream};
use crate::limited::{LimitedRead, MAX_MESSAGE_BYTES};
use crate::status::{McpClient, McpFailureCode, McpStartError, McpStatus};
use crate::token::random_token;

/// Minimum configurable authenticated session limit.
pub const MIN_CONNECTIONS: usize = 4;
/// Default authenticated session limit (configurable in Settings up to 64).
pub const DEFAULT_MAX_CONNECTIONS: usize = 32;
/// Hard ceiling on authenticated sessions allowed at once.
pub const MAX_CONNECTIONS: usize = 64;

/// Unauthenticated handshakes the accept loop keeps in flight simultaneously.
/// Bounds what a local process without a token can hold open during the 5 s
/// handshake window without capping authenticated sessions (which are bounded
/// independently by `max_connections` up to `MAX_CONNECTIONS`).
const MAX_INFLIGHT: usize = 32;

/// Slack above the size limit so rmcp's own line limit never fires first.
const TRANSPORT_LINE_SLACK: usize = 64 * 1024;

const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(200);
const MAX_CONSECUTIVE_ACCEPT_ERRORS: u32 = 25;

fn clamp_max_connections(requested: usize) -> usize {
    if requested == 0 {
        DEFAULT_MAX_CONNECTIONS
    } else {
        requested.clamp(MIN_CONNECTIONS, MAX_CONNECTIONS)
    }
}

/// Everything the server needs from its host.
pub struct McpConfig {
    /// Application data directory: holds the discovery file and, when the
    /// path is short enough, the socket.
    pub data_dir: PathBuf,
    /// The shared tool layer; the server serves `Audience::Mcp`.
    pub tools: Arc<Tools>,
    /// Whether connected clients may use `mailx_mail_trash`.
    pub allow_trash: bool,
    /// Whether connected clients may request sanitized HTML bodies via
    /// `mailx_mail_read` (`includeHtml: true`).
    pub read_html: bool,
    /// Maximum simultaneous authenticated sessions (`4..=64`, default `32`).
    pub max_connections: usize,
    /// Account IDs excluded from MCP access.
    pub excluded_accounts: Vec<String>,
    /// Optional privacy-safe in-memory activity ring buffer cleared on stop.
    pub activity_log: Option<McpActivityLog>,
}

pub struct McpServer;

impl McpServer {
    /// Binds the endpoint, publishes a fresh token in the discovery file and
    /// starts accepting. Safe to call again after [`McpHandle::stop`].
    pub async fn start(config: McpConfig) -> Result<McpHandle, McpStartError> {
        let fail = |code| McpStartError { code };
        let token = random_token().map_err(|_| fail(McpFailureCode::TokenUnavailable))?;
        let instance_id = uuid::Uuid::new_v4().simple().to_string();
        let listener = Listener::bind(&config.data_dir, &instance_id)
            .await
            .map_err(fail)?;

        let discovery_path = discovery::discovery_path(&config.data_dir);
        let record = Discovery {
            version: DISCOVERY_VERSION,
            endpoint: listener.endpoint(),
            token: token.clone(),
            pid: std::process::id(),
            instance_id: instance_id.clone(),
        };
        if let Err(error) = discovery::write_atomic(&discovery_path, &record) {
            // The listener drops here, which removes the socket again.
            return Err(fail(match error.kind() {
                std::io::ErrorKind::PermissionDenied => McpFailureCode::PermissionDenied,
                _ => McpFailureCode::DiscoveryWriteFailed,
            }));
        }

        let (status_tx, status_rx) = watch::channel(McpStatus::Running {
            clients: Vec::new(),
        });
        let shared = Arc::new(Shared::new(
            status_tx,
            config.allow_trash,
            config.read_html,
            clamp_max_connections(config.max_connections),
            config.excluded_accounts,
            config.activity_log,
        ));
        let (stop_tx, stop_rx) = watch::channel(false);
        let context = AcceptContext {
            listener,
            token,
            tools: config.tools,
            shared: Arc::clone(&shared),
            stop: stop_rx,
        };
        let cleanup = Cleanup {
            discovery_path,
            instance_id,
        };
        let task = tokio::spawn(accept_loop(context, cleanup));
        Ok(McpHandle {
            shared,
            status: status_rx,
            stop: stop_tx,
            task: Mutex::new(Some(task)),
        })
    }
}

/// Handle to a running server. Dropping it without calling `stop` leaves the
/// server running until the process exits; hosts should always `stop`.
pub struct McpHandle {
    shared: Arc<Shared>,
    status: watch::Receiver<McpStatus>,
    stop: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl McpHandle {
    pub fn status(&self) -> McpStatus {
        self.status.borrow().clone()
    }

    /// Receiver that wakes whenever the status changes.
    pub fn subscribe(&self) -> watch::Receiver<McpStatus> {
        self.status.clone()
    }

    /// Test hook: turns the per-call enabled check off without aborting any
    /// session, to prove the check itself rejects calls.
    #[doc(hidden)]
    pub fn disable_calls_only_for_tests(&self) {
        if let Ok(mut inner) = self.shared.inner.lock() {
            inner.enabled = false;
        }
    }

    /// Updates whether connected clients may list and call `mailx_mail_trash`.
    /// Live sessions get `notifications/tools/list_changed` when the value
    /// actually changes, so a client that cached `tools/list` refreshes itself.
    pub async fn set_allow_trash(&self, allow_trash: bool) {
        for peer in self.shared.set_allow_trash(allow_trash) {
            let _ = peer.notify_tool_list_changed().await;
        }
    }

    /// Updates whether connected clients may request sanitized HTML bodies via
    /// `mailx_mail_read` (`includeHtml: true`). Live sessions receive
    /// `notifications/tools/list_changed` when the value changes.
    pub async fn set_read_html(&self, read_html: bool) {
        for peer in self.shared.set_read_html(read_html) {
            let _ = peer.notify_tool_list_changed().await;
        }
    }

    /// Updates the maximum simultaneous authenticated sessions (`4..=64`) live.
    pub async fn set_max_connections(&self, max_connections: usize) {
        self.shared
            .set_max_connections(clamp_max_connections(max_connections));
    }

    /// Updates the account IDs excluded from MCP access live and notifies
    /// connected sessions to refresh when the list changes.
    pub async fn set_excluded_accounts(&self, excluded_accounts: Vec<String>) {
        for peer in self.shared.set_excluded_accounts(excluded_accounts) {
            let _ = peer.notify_tool_list_changed().await;
        }
    }

    /// Stops accepting, rejects new calls at once, disconnects every session,
    /// removes the socket and (if still ours) the discovery file, and waits for
    /// all of that. The token stops being valid immediately. Idempotent.
    pub async fn stop(&self) {
        self.shared.disable();
        let _ = self.stop.send(true);
        let task = self.task.lock().ok().and_then(|mut task| task.take());
        if let Some(task) = task {
            let _ = task.await;
        }
    }
}

/// State shared between the accept loop, sessions and the handle.
pub(crate) struct Shared {
    inner: Mutex<SharedInner>,
    status: watch::Sender<McpStatus>,
    activity_log: Option<McpActivityLog>,
}

struct SharedInner {
    enabled: bool,
    allow_trash: bool,
    read_html: bool,
    max_connections: usize,
    excluded_accounts: Vec<String>,
    next_session: u64,
    /// Open sessions in connection order.
    sessions: Vec<(u64, Option<String>)>,
    /// Peers of initialized sessions, so a permission change can reach them.
    peers: Vec<(u64, Peer<RoleServer>)>,
}

impl Shared {
    fn new(
        status: watch::Sender<McpStatus>,
        allow_trash: bool,
        read_html: bool,
        max_connections: usize,
        excluded_accounts: Vec<String>,
        activity_log: Option<McpActivityLog>,
    ) -> Self {
        Self {
            inner: Mutex::new(SharedInner {
                enabled: true,
                allow_trash,
                read_html,
                max_connections,
                excluded_accounts,
                next_session: 0,
                sessions: Vec::new(),
                peers: Vec::new(),
            }),
            status,
            activity_log,
        }
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.inner.lock().is_ok_and(|inner| inner.enabled)
    }

    pub(crate) fn allows_trash(&self) -> bool {
        self.inner.lock().is_ok_and(|inner| inner.allow_trash)
    }

    pub(crate) fn allows_read_html(&self) -> bool {
        self.inner.lock().is_ok_and(|inner| inner.read_html)
    }

    pub(crate) fn excluded_accounts(&self) -> Vec<String> {
        self.inner
            .lock()
            .map(|inner| inner.excluded_accounts.clone())
            .unwrap_or_default()
    }

    /// Keeps the session's peer for later notifications. Idempotent; a session
    /// registers once `initialize` completed and again on later requests.
    pub(crate) fn register_peer(&self, session: u64, peer: Peer<RoleServer>) {
        if let Ok(mut inner) = self.inner.lock()
            && !inner.peers.iter().any(|(id, _)| *id == session)
        {
            inner.peers.push((session, peer));
        }
    }

    /// Applies the new value and returns the peers to notify, or nothing when
    /// the value did not change.
    pub(crate) fn set_allow_trash(&self, allow_trash: bool) -> Vec<Peer<RoleServer>> {
        let Ok(mut inner) = self.inner.lock() else {
            return Vec::new();
        };
        if inner.allow_trash == allow_trash {
            return Vec::new();
        }
        inner.allow_trash = allow_trash;
        inner.peers.iter().map(|(_, peer)| peer.clone()).collect()
    }

    /// Applies the new `read_html` permission and returns the peers to notify,
    /// or nothing when the value did not change.
    pub(crate) fn set_read_html(&self, read_html: bool) -> Vec<Peer<RoleServer>> {
        let Ok(mut inner) = self.inner.lock() else {
            return Vec::new();
        };
        if inner.read_html == read_html {
            return Vec::new();
        }
        inner.read_html = read_html;
        inner.peers.iter().map(|(_, peer)| peer.clone()).collect()
    }

    pub(crate) fn set_max_connections(&self, max_connections: usize) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.max_connections = max_connections;
        }
    }

    pub(crate) fn set_excluded_accounts(
        &self,
        excluded_accounts: Vec<String>,
    ) -> Vec<Peer<RoleServer>> {
        let Ok(mut inner) = self.inner.lock() else {
            return Vec::new();
        };
        if inner.excluded_accounts == excluded_accounts {
            return Vec::new();
        }
        inner.excluded_accounts = excluded_accounts;
        inner.peers.iter().map(|(_, peer)| peer.clone()).collect()
    }

    /// Records the label a session's client reported; publishes on change.
    pub(crate) fn note_client(&self, session: u64, label: &str) {
        if label.is_empty() {
            return;
        }
        if let Ok(mut inner) = self.inner.lock()
            && let Some(entry) = inner.sessions.iter_mut().find(|(id, _)| *id == session)
            && entry.1.as_deref() != Some(label)
        {
            entry.1 = Some(label.to_owned());
            self.publish(&inner);
        }
    }

    fn disable(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.enabled = false;
            inner.sessions.clear();
            inner.peers.clear();
            self.status.send_replace(McpStatus::Off);
        }
        if let Some(log) = &self.activity_log {
            log.clear();
        }
    }

    fn fail(&self, code: McpFailureCode) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.enabled = false;
            inner.sessions.clear();
            inner.peers.clear();
            self.status.send_replace(McpStatus::Failed { code });
        }
        if let Some(log) = &self.activity_log {
            log.clear();
        }
    }

    fn try_admit(self: &Arc<Self>) -> Result<SessionGuard, usize> {
        let mut inner = self.inner.lock().map_err(|_| DEFAULT_MAX_CONNECTIONS)?;
        if !inner.enabled || inner.sessions.len() >= inner.max_connections {
            return Err(inner.max_connections);
        }
        let id = inner.next_session;
        inner.next_session += 1;
        inner.sessions.push((id, None));
        self.publish(&inner);
        Ok(SessionGuard {
            shared: Arc::clone(self),
            id,
        })
    }

    fn publish(&self, inner: &SharedInner) {
        if inner.enabled {
            self.status.send_replace(McpStatus::Running {
                clients: inner
                    .sessions
                    .iter()
                    .map(|(_, label)| McpClient {
                        label: label.clone(),
                    })
                    .collect(),
            });
        }
    }
}

/// Counts one authenticated session for as long as it lives.
struct SessionGuard {
    shared: Arc<Shared>,
    id: u64,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.shared.inner.lock() {
            inner.sessions.retain(|(id, _)| *id != self.id);
            inner.peers.retain(|(id, _)| *id != self.id);
            self.shared.publish(&inner);
        }
    }
}

struct Cleanup {
    discovery_path: PathBuf,
    instance_id: String,
}

struct AcceptContext {
    listener: Listener,
    token: String,
    tools: Arc<Tools>,
    shared: Arc<Shared>,
    stop: watch::Receiver<bool>,
}

async fn accept_loop(mut context: AcceptContext, cleanup: Cleanup) {
    let mut sessions = JoinSet::new();
    let handshake_gate = Arc::new(Semaphore::new(MAX_INFLIGHT));
    let mut consecutive_errors = 0_u32;
    loop {
        tokio::select! {
            _ = context.stop.changed() => break,
            Some(_) = sessions.join_next(), if !sessions.is_empty() => {}
            accepted = context.listener.accept() => match accepted {
                Ok(stream) => {
                    consecutive_errors = 0;
                    let Ok(handshake_permit) = Arc::clone(&handshake_gate).try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    sessions.spawn(run_connection(
                        stream,
                        handshake_permit,
                        context.token.clone(),
                        Arc::clone(&context.tools),
                        Arc::clone(&context.shared),
                    ));
                }
                Err(_) => {
                    consecutive_errors += 1;
                    if consecutive_errors >= MAX_CONSECUTIVE_ACCEPT_ERRORS {
                        context.shared.fail(McpFailureCode::AcceptFailed);
                        break;
                    }
                    tokio::time::sleep(ACCEPT_RETRY_DELAY).await;
                }
            },
        }
    }
    // Invalidate the token first, then drop every session, then the endpoint.
    discovery::remove_if_mine(&cleanup.discovery_path, &cleanup.instance_id);
    sessions.shutdown().await;
    drop(context.listener);
}

async fn run_connection(
    mut stream: Stream,
    handshake_permit: OwnedSemaphorePermit,
    token: String,
    tools: Arc<Tools>,
    shared: Arc<Shared>,
) {
    let admit_shared = Arc::clone(&shared);
    let handshake_outcome =
        server_handshake(&mut stream, &token, move || admit_shared.try_admit()).await;
    // Release the handshake-only gate immediately once the handshake completes
    // so authenticated sessions can scale up to `max_connections` (up to 64).
    drop(handshake_permit);
    let guard = match handshake_outcome {
        Ok(guard) => guard,
        Err(HandshakeError::Busy { .. } | HandshakeError::BadToken) => {
            eprintln!("[mailx-mcp] connection refused");
            return;
        }
        Err(_) => return,
    };
    let connection_id = uuid::Uuid::new_v4().simple().to_string();
    let handler = MailxMcp::new(tools, shared, connection_id, guard.id);
    serve_stream(handler, stream).await;
    drop(guard);
}

async fn serve_stream<S>(handler: MailxMcp, stream: S)
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let (read, write) = tokio::io::split(stream);
    let read = LimitedRead::new(read, MAX_MESSAGE_BYTES);
    let transport = AsyncRwTransport::new_server(read, write)
        .with_max_line_length(MAX_MESSAGE_BYTES + TRANSPORT_LINE_SLACK);
    if let Ok(running) = handler.serve(transport).await {
        let _ = running.waiting().await;
    }
}
