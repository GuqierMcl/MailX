//! Runs the built `mailx-mcp-bridge` binary against a real server through stdio.

#[path = "../../mcp-server/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use common::{DEFAULT_TOOL_COUNT, Fixture};
use mailx_mcp_server::{McpServer, discovery_path};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const BIN: &str = env!("CARGO_BIN_EXE_mailx-mcp-bridge");

struct Bridge {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: tokio::io::Lines<BufReader<ChildStdout>>,
}

fn spawn_bridge(discovery: &Path) -> Bridge {
    spawn_bridge_with_idle(discovery, None)
}

fn spawn_bridge_with_idle(discovery: &Path, idle_ms: Option<u64>) -> Bridge {
    let mut cmd = Command::new(BIN);
    cmd.arg("--discovery")
        .arg(discovery)
        .env_remove("MAILX_MCP_DISCOVERY")
        .env_remove("MAILX_MCP_IDLE_SECS")
        .env_remove("MAILX_MCP_IDLE_MS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(ms) = idle_ms {
        cmd.env("MAILX_MCP_IDLE_MS", ms.to_string());
    }
    let mut child = cmd.spawn().unwrap();
    let stdin = child.stdin.take();
    let stdout = BufReader::new(child.stdout.take().unwrap()).lines();
    Bridge {
        child,
        stdin,
        stdout,
    }
}

impl Bridge {
    async fn send(&mut self, message: Value) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
        stdin.flush().await.unwrap();
    }

    async fn recv(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(10), self.stdout.next_line())
            .await
            .expect("bridge reply timed out")
            .unwrap()
            .expect("bridge closed stdout");
        serde_json::from_str(&line).unwrap()
    }

    async fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        self.recv().await
    }

    async fn initialize(&mut self) -> Value {
        let reply = self
            .request(
                1,
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "bridge-e2e", "version": "0"}
                }),
            )
            .await;
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        reply
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bridge_relays_mcp_between_stdio_and_the_server() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let mut bridge = spawn_bridge(&discovery_path(fixture.data_dir()));

    let init = bridge.initialize().await;
    assert_eq!(init["result"]["serverInfo"]["name"], "mailx");

    let list = bridge.request(2, "tools/list", json!({})).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), DEFAULT_TOOL_COUNT);
    assert!(
        tools
            .iter()
            .all(|tool| tool["name"].as_str().unwrap().starts_with("mailx_"))
    );

    for name in [
        "mailx_mail_conversation",
        "mailx_mail_contacts",
        "mailx_mail_save_attachment",
        "mailx_mail_move",
        "mailx_mail_set_aside",
        "mailx_categories_list",
        "mailx_tags_list",
        "mailx_mail_tags",
    ] {
        assert!(tools.iter().any(|tool| tool["name"] == name));
    }

    let accounts = bridge
        .request(
            3,
            "tools/call",
            json!({"name": "mailx_accounts_list", "arguments": {}}),
        )
        .await;
    assert_ne!(accounts["result"]["isError"], json!(true));
    assert!(
        accounts["result"]["structuredContent"]
            .to_string()
            .contains(&fixture.account_id)
    );

    let draft = bridge
        .request(
            4,
            "tools/call",
            json!({"name": "mailx_draft_create", "arguments": {
                "to": [{"address": "recipient@example.test"}],
                "subject": "Bridge send test", "bodyHtml": "<p>Local fixture only</p>"
            }}),
        )
        .await;
    assert_ne!(draft["result"]["isError"], json!(true));
    assert!(draft["result"]["structuredContent"]["revision"].is_u64());
    let draft_id = draft["result"]["structuredContent"]["draftId"].clone();
    let read = bridge
        .request(
            5,
            "tools/call",
            json!({"name": "mailx_draft_read", "arguments": {"draftId": draft_id}}),
        )
        .await;
    let queued = bridge
        .request(
            6,
            "tools/call",
            json!({"name": "mailx_outbox_send", "arguments": {
                "action": "send", "draftId": draft_id,
                "expectedRevision": read["result"]["structuredContent"]["revision"],
                "clientMutationId": "00000000-0000-4000-8000-000000000058"
            }}),
        )
        .await;
    assert_ne!(queued["result"]["isError"], json!(true), "{queued}");
    assert_eq!(queued["result"]["structuredContent"]["state"], "queued");
    let canceled = bridge
        .request(
            7,
            "tools/call",
            json!({"name": "mailx_outbox_cancel", "arguments": {
                "outboxId": queued["result"]["structuredContent"]["id"]
            }}),
        )
        .await;
    assert_ne!(canceled["result"]["isError"], json!(true), "{canceled}");
    assert_eq!(canceled["result"]["structuredContent"]["state"], "canceled");

    assert!(matches!(
        handle.status(),
        mailx_mcp_server::McpStatus::Running { ref clients } if clients.len() == 1
    ));
    // Closing stdin ends the bridge cleanly.
    drop(bridge.stdin.take());
    let status = tokio::time::timeout(Duration::from_secs(10), bridge.child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success(), "{status:?}");
    // The server frees the session once the bridge's connection drops.
    let mut freed = false;
    for _ in 0..50 {
        if matches!(
            handle.status(),
            mailx_mcp_server::McpStatus::Running { ref clients } if clients.is_empty()
        ) {
            freed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(freed, "session slot must be freed after the bridge exits");
    handle.stop().await;
}

async fn assert_core_unavailable(mut bridge: Bridge, reason: &str) {
    // A notification first: it must not be answered.
    bridge
        .send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        .await;
    let reply = bridge
        .request(
            6,
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "x", "version": "0"}}),
        )
        .await;
    assert_eq!(reply["id"], 6);
    assert_eq!(reply["error"]["code"], -32001);
    assert_eq!(reply["error"]["data"]["code"], "CORE_UNAVAILABLE");
    assert_eq!(reply["error"]["data"]["reason"], reason);
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("MailX")
    );
    let status = tokio::time::timeout(Duration::from_secs(10), bridge.child.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.code(), Some(69));
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_discovery_file_answers_core_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = spawn_bridge(&dir.path().join("mcp-discovery.json"));
    assert_core_unavailable(bridge, "discoveryMissing").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_discovery_file_answers_core_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mcp-discovery.json");
    #[cfg(not(windows))]
    let endpoint = dir.path().join("gone.sock");
    #[cfg(windows)]
    let endpoint = std::path::PathBuf::from(r"\\.\pipe\mailx-mcp-does-not-exist");
    std::fs::write(
        &path,
        json!({"version": 1, "endpoint": endpoint, "token": "t", "pid": 1, "instanceId": "i"})
            .to_string(),
    )
    .unwrap();
    assert_core_unavailable(spawn_bridge(&path), "connectFailed").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_token_answers_core_unavailable() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let path = discovery_path(fixture.data_dir());
    let mut discovery: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    discovery["token"] = json!("0".repeat(64));
    let forged = fixture.data_dir().join("forged.json");
    std::fs::write(&forged, discovery.to_string()).unwrap();

    assert_core_unavailable(spawn_bridge(&forged), "handshakeRejected").await;
    handle.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn disabled_server_makes_the_bridge_unavailable() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let path = discovery_path(fixture.data_dir());
    let saved = fixture.data_dir().join("saved.json");
    std::fs::copy(&path, &saved).unwrap();
    handle.stop().await;
    // The old token and endpoint no longer work.
    assert_core_unavailable(spawn_bridge(&saved), "connectFailed").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bridge_exits_when_the_server_closes_first_even_with_stdin_open() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let mut bridge = spawn_bridge(&discovery_path(fixture.data_dir()));
    bridge.initialize().await;

    // stdin stays open (held by `bridge.stdin`); the server goes away.
    handle.stop().await;
    let status = tokio::time::timeout(Duration::from_secs(5), bridge.child.wait())
        .await
        .expect("bridge must exit after the server closes")
        .unwrap();
    assert!(status.success(), "{status:?}");
    drop(bridge.stdin.take());
}

#[tokio::test(flavor = "multi_thread")]
async fn bridge_releases_idle_slot_reconnects_transparently_and_reloads_discovery_after_restart() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let discovery = discovery_path(fixture.data_dir());
    let mut bridge = spawn_bridge_with_idle(&discovery, Some(150));

    let init = bridge.initialize().await;
    assert_eq!(init["result"]["serverInfo"]["name"], "mailx");

    // Wait for the bridge's idle timer to release the upstream session slot while staying alive.
    let mut freed = false;
    for _ in 0..60 {
        if matches!(
            handle.status(),
            mailx_mcp_server::McpStatus::Running { ref clients } if clients.is_empty()
        ) {
            freed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(freed, "idle bridge must release its server session slot");
    assert!(
        bridge.child.try_wait().unwrap().is_none(),
        "idle bridge must stay alive for transparent reconnect"
    );

    // Stop and restart McpServer on the same data_dir (generating a fresh token & endpoint).
    handle.stop().await;
    let handle2 = McpServer::start(fixture.config()).await.unwrap();

    // Send a request on the existing idle bridge: it reloads discovery, replays initialize,
    // emits synthetic notifications/tools/list_changed, and returns the tool result.
    bridge
        .send(json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "tools/call",
            "params": {"name": "mailx_accounts_list", "arguments": {}}
        }))
        .await;
    let first = bridge.recv().await;
    let (notif, reply) = if first.get("method").and_then(Value::as_str)
        == Some("notifications/tools/list_changed")
    {
        (first, bridge.recv().await)
    } else {
        panic!("expected synthetic notifications/tools/list_changed before reply, got {first}");
    };
    assert_eq!(notif["method"], "notifications/tools/list_changed");
    assert_eq!(reply["id"], 42);
    assert_ne!(reply["result"]["isError"], json!(true), "{reply}");
    assert!(
        reply["result"]["structuredContent"]
            .to_string()
            .contains(&fixture.account_id)
    );

    drop(bridge.stdin.take());
    let status = tokio::time::timeout(Duration::from_secs(5), bridge.child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success(), "{status:?}");
    handle2.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bridge_reports_connection_limit_code_when_server_is_full() {
    let fixture = Fixture::new().await;
    let mut cfg = fixture.config();
    cfg.max_connections = 4;
    let handle = McpServer::start(cfg).await.unwrap();
    let discovery = discovery_path(fixture.data_dir());

    let mut active = Vec::new();
    for _ in 0..4 {
        let mut b = spawn_bridge(&discovery);
        b.initialize().await;
        active.push(b);
    }

    let mut fifth = spawn_bridge(&discovery);
    let reply = fifth
        .request(
            1,
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "fifth", "version": "0"}
            }),
        )
        .await;
    assert_eq!(reply["id"], 1);
    assert_eq!(reply["error"]["code"], -32002);
    assert_eq!(reply["error"]["data"]["code"], "MCP_CONNECTION_LIMIT");
    assert_eq!(reply["error"]["data"]["maxConnections"], 4);
    let status = tokio::time::timeout(Duration::from_secs(5), fifth.child.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.code(), Some(69));

    for mut b in active {
        drop(b.stdin.take());
        let _ = b.child.wait().await;
    }
    handle.stop().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn bridge_answers_in_flight_request_with_core_unavailable_if_server_stops_mid_call() {
    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("fake-mcp.sock");
    let listener = tokio::net::UnixListener::bind(&sock_path).unwrap();
    let discovery = dir.path().join("mcp-discovery.json");
    std::fs::write(
        &discovery,
        json!({
            "version": 1,
            "endpoint": sock_path,
            "token": "test-token",
            "pid": 1,
            "instanceId": "fake"
        })
        .to_string(),
    )
    .unwrap();

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = tokio::io::split(stream);
        let mut lines = BufReader::new(read).lines();

        // Handshake
        let _hello = lines.next_line().await.unwrap().unwrap();
        write.write_all(b"{\"ok\":true}\n").await.unwrap();
        write.flush().await.unwrap();

        // Initialize
        let _init = lines.next_line().await.unwrap().unwrap();
        write
            .write_all(
                br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"mailx","version":"0"}}}"#,
            )
            .await
            .unwrap();
        write.write_all(b"\n").await.unwrap();
        write.flush().await.unwrap();

        // notifications/initialized
        let _notif = lines.next_line().await.unwrap().unwrap();

        // Read the in-flight tools/call, then drop the socket without replying!
        let call = lines.next_line().await.unwrap().unwrap();
        assert!(call.contains("\"id\":99"), "{call}");
    });

    let mut bridge = spawn_bridge(&discovery);
    let _ = bridge.initialize().await;
    let reply = bridge
        .request(
            99,
            "tools/call",
            json!({"name": "mailx_accounts_list", "arguments": {}}),
        )
        .await;
    assert_eq!(reply["id"], 99);
    assert_eq!(reply["error"]["code"], -32001);
    assert_eq!(reply["error"]["data"]["code"], "CORE_UNAVAILABLE");

    let status = tokio::time::timeout(Duration::from_secs(5), bridge.child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success(), "{status:?}");
    server_task.await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn bridge_preserves_framing_for_large_chunked_server_reply_interleaved_with_client_writes() {
    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("chunked-mcp.sock");
    let listener = tokio::net::UnixListener::bind(&sock_path).unwrap();
    let discovery = dir.path().join("mcp-discovery.json");
    std::fs::write(
        &discovery,
        json!({
            "version": 1,
            "endpoint": sock_path,
            "token": "test-token",
            "pid": 1,
            "instanceId": "chunked"
        })
        .to_string(),
    )
    .unwrap();

    // Build a ~128 KiB JSON reply (>16x BufReader's 8 KiB buffer) so streaming it
    // in chunks while the client writes to stdin directly exercises cancel-safety
    // inside `relay_split`'s `tokio::select!`.
    let big_payload = "A".repeat(128 * 1024);
    let expected_big = json!({
        "jsonrpc": "2.0",
        "id": 77,
        "result": {
            "content": [{"type": "text", "text": big_payload}],
            "isError": false
        }
    });
    let big_wire = format!("{expected_big}\n");

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = tokio::io::split(stream);
        let mut lines = BufReader::new(read).lines();

        let _hello = lines.next_line().await.unwrap().unwrap();
        write.write_all(b"{\"ok\":true}\n").await.unwrap();
        write.flush().await.unwrap();

        let _init = lines.next_line().await.unwrap().unwrap();
        write
            .write_all(
                br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"mailx","version":"0"}}}"#,
            )
            .await
            .unwrap();
        write.write_all(b"\n").await.unwrap();
        write.flush().await.unwrap();

        let _notif = lines.next_line().await.unwrap().unwrap();

        let call77 = lines.next_line().await.unwrap().unwrap();
        assert!(call77.contains("\"id\":77"), "{call77}");

        // Stream the 128 KiB reply in ~8 KiB chunks with small pauses so client
        // writes hit `select!` mid-line.
        for chunk in big_wire.as_bytes().chunks(8 * 1024) {
            write.write_all(chunk).await.unwrap();
            write.flush().await.unwrap();
            tokio::time::sleep(Duration::from_millis(8)).await;
        }

        // Consume interleaved notifications and answer id 78.
        loop {
            let line = lines.next_line().await.unwrap().unwrap();
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg.get("id") == Some(&json!(78)) {
                let reply78 = json!({
                    "jsonrpc": "2.0",
                    "id": 78,
                    "result": {"content": [{"type": "text", "text": "ok-78"}], "isError": false}
                });
                write
                    .write_all(format!("{reply78}\n").as_bytes())
                    .await
                    .unwrap();
                write.flush().await.unwrap();
                break;
            }
        }
        // Wait for clean shutdown on stdin EOF.
        let _ = lines.next_line().await;
    });

    let mut bridge = spawn_bridge(&discovery);
    let _ = bridge.initialize().await;

    // Start the large reply, then immediately interleave notifications and a second call.
    bridge
        .send(json!({
            "jsonrpc": "2.0",
            "id": 77,
            "method": "tools/call",
            "params": {"name": "mailx_mail_read", "arguments": {}}
        }))
        .await;
    for i in 0..8 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        bridge
            .send(json!({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": {"progressToken": "p", "progress": i}
            }))
            .await;
    }
    bridge
        .send(json!({
            "jsonrpc": "2.0",
            "id": 78,
            "method": "tools/call",
            "params": {"name": "mailx_accounts_list", "arguments": {}}
        }))
        .await;

    let reply77 = bridge.recv().await;
    assert_eq!(reply77, expected_big);
    let reply78 = bridge.recv().await;
    assert_eq!(reply78["id"], 78);
    assert_eq!(reply78["result"]["content"][0]["text"], "ok-78");

    drop(bridge.stdin.take());
    let status = tokio::time::timeout(Duration::from_secs(5), bridge.child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success(), "{status:?}");
    server_task.await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn bridge_keeps_cached_initialize_across_transient_replay_failure() {
    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("replay-retry.sock");
    let listener = tokio::net::UnixListener::bind(&sock_path).unwrap();
    let discovery = dir.path().join("mcp-discovery.json");
    std::fs::write(
        &discovery,
        json!({
            "version": 1,
            "endpoint": sock_path,
            "token": "test-token",
            "pid": 1,
            "instanceId": "replay-retry"
        })
        .to_string(),
    )
    .unwrap();

    let server_task = tokio::spawn(async move {
        // Connection 1: initial initialize + notifications/initialized, then wait for idle EOF.
        {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = tokio::io::split(stream);
            let mut lines = BufReader::new(read).lines();
            let _ = lines.next_line().await.unwrap().unwrap();
            write.write_all(b"{\"ok\":true}\n").await.unwrap();
            write.flush().await.unwrap();
            let _init = lines.next_line().await.unwrap().unwrap();
            write
                .write_all(
                    br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"mailx","version":"0"}}}"#,
                )
                .await
                .unwrap();
            write.write_all(b"\n").await.unwrap();
            write.flush().await.unwrap();
            let _notif = lines.next_line().await.unwrap().unwrap();
            // Wait until the bridge closes on idle.
            assert!(lines.next_line().await.unwrap().is_none());
        }

        // Connection 2: accept handshake, read replayed initialize, then drop immediately (transient failure).
        {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = tokio::io::split(stream);
            let mut lines = BufReader::new(read).lines();
            let _ = lines.next_line().await.unwrap().unwrap();
            write.write_all(b"{\"ok\":true}\n").await.unwrap();
            write.flush().await.unwrap();
            let replay = lines.next_line().await.unwrap().unwrap();
            assert!(replay.contains("\"method\":\"initialize\""), "{replay}");
            // Drop without answering -> transient replay error.
        }

        // Connection 3: bridge must STILL have `cached_init` and replay initialize cleanly!
        {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = tokio::io::split(stream);
            let mut lines = BufReader::new(read).lines();
            let _ = lines.next_line().await.unwrap().unwrap();
            write.write_all(b"{\"ok\":true}\n").await.unwrap();
            write.flush().await.unwrap();
            let replay_line = lines.next_line().await.unwrap().unwrap();
            let replay_msg: Value = serde_json::from_str(&replay_line).unwrap();
            assert_eq!(replay_msg["method"], "initialize");
            let replay_id = replay_msg["id"].clone();
            let replay_reply = json!({
                "jsonrpc": "2.0",
                "id": replay_id,
                "result": {"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "mailx", "version": "0"}}
            });
            write
                .write_all(format!("{replay_reply}\n").as_bytes())
                .await
                .unwrap();
            write.flush().await.unwrap();
            let notif = lines.next_line().await.unwrap().unwrap();
            assert!(notif.contains("notifications/initialized"), "{notif}");

            let call = lines.next_line().await.unwrap().unwrap();
            let call_msg: Value = serde_json::from_str(&call).unwrap();
            assert_eq!(call_msg["id"], 201);
            let ok = json!({
                "jsonrpc": "2.0",
                "id": 201,
                "result": {"content": [{"type": "text", "text": "recovered"}], "isError": false}
            });
            write.write_all(format!("{ok}\n").as_bytes()).await.unwrap();
            write.flush().await.unwrap();
            let _ = lines.next_line().await;
        }
    });

    let mut bridge = spawn_bridge_with_idle(&discovery, Some(100));
    let _ = bridge.initialize().await;
    // Wait for idle disconnect.
    tokio::time::sleep(Duration::from_millis(220)).await;

    // First post-idle call hits the transient replay drop -> -32001, bridge stays alive.
    let err = bridge
        .request(
            200,
            "tools/call",
            json!({"name": "mailx_accounts_list", "arguments": {}}),
        )
        .await;
    assert_eq!(err["id"], 200);
    assert_eq!(err["error"]["code"], -32001);
    assert_eq!(err["error"]["data"]["code"], "CORE_UNAVAILABLE");

    // Second post-idle call replays cached initialize cleanly and succeeds!
    bridge
        .send(json!({
            "jsonrpc": "2.0",
            "id": 201,
            "method": "tools/call",
            "params": {"name": "mailx_accounts_list", "arguments": {}}
        }))
        .await;
    let notif = bridge.recv().await;
    assert_eq!(notif["method"], "notifications/tools/list_changed");
    let ok = bridge.recv().await;
    assert_eq!(ok["id"], 201);
    assert_eq!(ok["result"]["content"][0]["text"], "recovered");

    drop(bridge.stdin.take());
    let status = tokio::time::timeout(Duration::from_secs(5), bridge.child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success(), "{status:?}");
    server_task.await.unwrap();
}
