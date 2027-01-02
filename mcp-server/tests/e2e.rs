//! End-to-end tests over a real Unix socket with an rmcp client.
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{DEFAULT_TOOL_COUNT, Fixture};
use mailx_mcp_server::{
    Discovery, MAX_MESSAGE_BYTES, McpHandle, McpServer, McpStatus, discovery_path,
};
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
    JsonObject,
};
use rmcp::service::{NotificationContext, RoleClient, RunningService};
use rmcp::transport::async_rw::AsyncRwTransport;
use rmcp::{ClientHandler, ErrorData, ServiceError, ServiceExt as _};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;

fn read_discovery(fixture: &Fixture) -> Discovery {
    let bytes = std::fs::read(discovery_path(fixture.data_dir())).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn raw_handshake(endpoint: &str, line: &[u8]) -> (UnixStream, String) {
    let mut stream = UnixStream::connect(endpoint).await.unwrap();
    stream.write_all(line).await.unwrap();
    let mut reply = String::new();
    let mut reader = BufReader::new(&mut stream);
    tokio::time::timeout(Duration::from_secs(3), reader.read_line(&mut reply))
        .await
        .unwrap()
        .unwrap();
    (stream, reply)
}

fn labels(clients: &[mailx_mcp_server::McpClient]) -> Vec<Option<&str>> {
    clients
        .iter()
        .map(|client| client.label.as_deref())
        .collect()
}

async fn connect(discovery: &Discovery, name: &str) -> RunningService<RoleClient, ClientConfig> {
    connect_as(discovery, Implementation::new(name, "0.0.0")).await
}

async fn connect_as(
    discovery: &Discovery,
    info: Implementation,
) -> RunningService<RoleClient, ClientConfig> {
    let hello = format!("{{\"bridge\":1,\"token\":\"{}\"}}\n", discovery.token);
    let (stream, reply) = raw_handshake(&discovery.endpoint, hello.as_bytes()).await;
    assert_eq!(reply.trim(), "{\"ok\":true}");
    let (read, write) = tokio::io::split(stream);
    ClientConfig::new(ClientCapabilities::default(), info)
        .serve(AsyncRwTransport::new_client(read, write))
        .await
        .unwrap()
}

/// Connects a client that records tool-list-changed notifications.
async fn connect_recording(
    discovery: &Discovery,
    recorder: RecordingClient,
) -> RunningService<RoleClient, RecordingClient> {
    let hello = format!("{{\"bridge\":1,\"token\":\"{}\"}}\n", discovery.token);
    let (stream, reply) = raw_handshake(&discovery.endpoint, hello.as_bytes()).await;
    assert_eq!(reply.trim(), "{\"ok\":true}");
    let (read, write) = tokio::io::split(stream);
    recorder
        .serve(AsyncRwTransport::new_client(read, write))
        .await
        .unwrap()
}

/// Waits until the server has recorded this session, which is also when it
/// becomes reachable for notifications. The label is published right after the
/// peer is registered in `on_initialized`.
async fn wait_until_registered(handle: &McpHandle, label: &str) {
    for _ in 0..60 {
        if let McpStatus::Running { clients } = handle.status()
            && labels(&clients).contains(&Some(label))
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("session {label} never registered: {:?}", handle.status());
}

/// The server closed the connection: EOF, or a reset when it closed with
/// unread bytes still in its receive buffer (Linux sends RST then).
async fn assert_closed(stream: &mut UnixStream) {
    let mut rest = Vec::new();
    match stream.read_to_end(&mut rest).await {
        Ok(read) => assert_eq!(read, 0, "no data expected after the rejection"),
        Err(error) => assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
            ),
            "{error:?}"
        ),
    }
}

fn args(value: Value) -> JsonObject {
    value.as_object().cloned().unwrap()
}

async fn call(
    client: &RunningService<RoleClient, ClientConfig>,
    name: &str,
    arguments: Value,
) -> Result<CallToolResult, ServiceError> {
    client
        .peer()
        .call_tool(CallToolRequestParams::new(name.to_owned()).with_arguments(args(arguments)))
        .await
}

/// Counts `notifications/tools/list_changed`, so a test can prove the server
/// pushes the refresh instead of leaving a cached tool list stale.
#[derive(Clone, Default)]
struct RecordingClient {
    tool_list_changed: Arc<AtomicUsize>,
}

impl RecordingClient {
    fn changes(&self) -> usize {
        self.tool_list_changed.load(Ordering::SeqCst)
    }

    async fn wait_for_changes(&self, want: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while self.changes() < want {
            assert!(
                tokio::time::Instant::now() < deadline,
                "expected {want} tool-list-changed notifications, saw {}",
                self.changes()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl ClientHandler for RecordingClient {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("recorder", "0.0.0"),
        )
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.tool_list_changed.fetch_add(1, Ordering::SeqCst);
    }
}

fn rpc_code(error: &ServiceError) -> Option<i32> {
    match error {
        ServiceError::McpError(ErrorData { code, .. }) => Some(code.0),
        _ => None,
    }
}

#[tokio::test]
async fn tools_list_and_calls_work_end_to_end() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let client = connect(&read_discovery(&fixture), "e2e-client").await;

    let tools = client.peer().list_all_tools().await.unwrap();
    assert_eq!(tools.len(), DEFAULT_TOOL_COUNT);
    for tool in &tools {
        assert!(tool.name.starts_with("mailx_"), "{}", tool.name);
        assert!(tool.output_schema.is_some(), "{}", tool.name);
        assert!(tool.annotations.is_some());
        let meta = serde_json::to_value(tool).unwrap();
        assert!(meta["_meta"]["mailx/requiredActions"].is_array());
        assert!(meta["_meta"]["mailx/limits"].is_object());
    }

    for tool in &tools {
        let hint = tool.annotations.as_ref().unwrap().destructive_hint;
        assert_eq!(
            hint,
            Some(matches!(
                tool.name.as_ref(),
                // draft_attachments adds and removes, so it is not destructive.
                "mailx_draft_delete" | "mailx_outbox_send" | "mailx_rules_delete"
            )),
            "{}",
            tool.name
        );
    }

    let accounts = call(&client, "mailx_accounts_list", json!({}))
        .await
        .unwrap();
    assert_ne!(accounts.is_error, Some(true));
    let structured = accounts.structured_content.unwrap();
    assert_eq!(structured["accounts"][0]["id"], fixture.account_id);
    assert_eq!(
        structured["accounts"][0]["emailAddress"],
        "test@example.test"
    );
    assert_eq!(structured["accounts"][0]["isDefault"], true);

    let search = call(&client, "mailx_mail_search", json!({"query": "hello"}))
        .await
        .unwrap();
    assert_ne!(search.is_error, Some(true));
    assert!(search.structured_content.is_some());

    let recipients = call(&client, "mailx_mail_contacts", json!({"query":"nobody"}))
        .await
        .unwrap();
    assert_ne!(recipients.is_error, Some(true));
    assert_eq!(
        recipients.structured_content.unwrap()["contacts"],
        json!([])
    );
    let conversation = call(
        &client,
        "mailx_mail_conversation",
        json!({"emailId":"00000000-0000-4000-8000-000000000099"}),
    )
    .await
    .unwrap();
    assert_eq!(conversation.is_error, Some(true));
    assert!(conversation.structured_content.is_none());
    assert!(
        serde_json::to_string(&conversation.content)
            .unwrap()
            .contains("notFound")
    );

    // Status reflects the client.
    assert!(matches!(
        handle.status(),
        McpStatus::Running { ref clients } if labels(clients) == [Some("e2e-client")]
    ));
    client.cancel().await.unwrap();
    handle.stop().await;
}

#[tokio::test]
async fn default_grant_exposes_organizing_and_reports_safe_per_field_failures() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let client = connect(&read_discovery(&fixture), "organize-client").await;
    let tools = client.peer().list_all_tools().await.unwrap();
    for name in [
        "mailx_mail_flags",
        "mailx_mail_archive",
        "mailx_mail_move",
        "mailx_mail_folder_create",
        "mailx_accounts_refresh_sync",
        "mailx_show_in_app",
    ] {
        assert!(tools.iter().any(|tool| tool.name == name), "{name}");
    }
    for name in [
        "mailx_delete_emails",
        "mailx_send_draft",
        "mailx_get_grant_scope",
        "mailx_mail_folder_delete",
        "mailx_mail_folder_empty",
    ] {
        assert!(!tools.iter().any(|tool| tool.name == name), "{name}");
    }
    let flags = tools.iter().find(|t| t.name == "mailx_mail_flags").unwrap();
    let flags = serde_json::to_value(flags).unwrap();
    assert_eq!(flags["annotations"]["readOnlyHint"], false);
    assert_eq!(flags["annotations"]["idempotentHint"], true);
    assert_eq!(flags["annotations"]["openWorldHint"], true);
    assert_eq!(flags["_meta"]["mailx/writesServerData"], true);
    let archive = tools
        .iter()
        .find(|t| t.name == "mailx_mail_archive")
        .unwrap();
    let archive = serde_json::to_value(archive).unwrap();
    assert_eq!(archive["annotations"]["idempotentHint"], true);
    assert_eq!(archive["annotations"]["openWorldHint"], false);
    assert_eq!(archive["_meta"]["mailx/writesServerData"], false);
    let move_tool = tools
        .iter()
        .find(|tool| tool.name == "mailx_mail_move")
        .unwrap();
    let move_tool = serde_json::to_value(move_tool).unwrap();
    assert_eq!(move_tool["annotations"]["idempotentHint"], false);
    assert_eq!(move_tool["annotations"]["openWorldHint"], true);
    assert_eq!(move_tool["_meta"]["mailx/writesServerData"], true);
    let read = tools.iter().find(|t| t.name == "mailx_mail_read").unwrap();
    let read = serde_json::to_value(read).unwrap();
    assert_eq!(read["annotations"]["readOnlyHint"], true);
    assert_eq!(read["annotations"]["openWorldHint"], true);
    assert_eq!(read["_meta"]["mailx/writesLocalData"], true);
    assert_eq!(read["_meta"]["mailx/writesServerData"], false);

    let missing = "00000000-0000-4000-8000-000000000099";
    let flags = call(
        &client,
        "mailx_mail_flags",
        json!({
            "emailIds": [missing], "isRead": true, "isStarred": true,
        }),
    )
    .await
    .unwrap();
    assert_ne!(flags.is_error, Some(true));
    let result = flags.structured_content.unwrap();
    for field in ["isRead", "isStarred"] {
        assert_eq!(result["results"][0][field]["status"], "failed");
        assert_eq!(result["results"][0][field]["errorCode"], "notFound");
    }
    // One tool now covers both directions of the local archive.
    for archive in [true, false] {
        let result = call(
            &client,
            "mailx_mail_archive",
            json!({"emailIds": [missing], "archive": archive}),
        )
        .await
        .unwrap();
        assert_eq!(result.is_error, Some(true));
        assert!(result.structured_content.is_none());
        let text = serde_json::to_value(result.content).unwrap().to_string();
        assert!(text.contains("notFound"), "{text}");
        assert!(!text.contains("notPermitted"), "{text}");
    }
    let sync = call(
        &client,
        "mailx_accounts_refresh_sync",
        json!({"accountId": fixture.account_id}),
    )
    .await
    .unwrap();
    assert_ne!(sync.is_error, Some(true));
    assert!(sync.structured_content.unwrap()["accepted"].is_boolean());
    let draft = call(&client, "mailx_show_in_app", json!({"draftId": missing}))
        .await
        .unwrap();
    assert_eq!(draft.is_error, Some(true));
    assert!(
        serde_json::to_value(draft.content)
            .unwrap()
            .to_string()
            .contains("notFound")
    );
    let search = call(
        &client,
        "mailx_mail_search",
        json!({"starred": true, "archive": "only"}),
    )
    .await
    .unwrap();
    assert_ne!(search.is_error, Some(true));
    assert!(search.structured_content.unwrap()["coverage"].is_object());

    client.cancel().await.unwrap();
    handle.stop().await;
}

#[tokio::test]
async fn sending_and_attachments_work_through_the_default_mcp_grant() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let client = connect(&read_discovery(&fixture), "sending-client").await;
    let tools = client.peer().list_all_tools().await.unwrap();
    for name in [
        "mailx_outbox_send",
        "mailx_outbox_read",
        "mailx_outbox_cancel",
        "mailx_draft_attachments",
        "mailx_mail_help",
    ] {
        assert!(tools.iter().any(|tool| tool.name == name), "{name}");
    }
    let send = serde_json::to_value(
        tools
            .iter()
            .find(|tool| tool.name == "mailx_outbox_send")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(send["annotations"]["readOnlyHint"], false);
    assert_eq!(send["annotations"]["destructiveHint"], true);
    assert_eq!(send["annotations"]["openWorldHint"], true);
    assert_eq!(send["_meta"]["mailx/writesServerData"], true);
    assert_eq!(send["_meta"]["mailx/requiredActions"], json!(["mail:send"]));

    let accounts = call(&client, "mailx_accounts_list", json!({}))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    let account = &accounts["accounts"][0];
    assert_eq!(account["id"], fixture.account_id);
    assert_eq!(account["emailAddress"], "test@example.test");
    assert_eq!(account["isDefault"], true);

    let created = call(
        &client,
        "mailx_draft_create",
        json!({"to": [{"address": "recipient@example.test"}], "subject": "MCP send test", "bodyHtml": "<p>Local fixture only</p>"}),
    )
    .await
    .unwrap();
    assert_ne!(created.is_error, Some(true), "{:?}", created.content);
    let created = created.structured_content.unwrap();
    assert_eq!(created["accountId"], account["id"]);
    assert_eq!(created["senderEmailAddress"], account["emailAddress"]);
    let draft_id = created["draftId"].clone();
    let read = call(&client, "mailx_draft_read", json!({"draftId": draft_id}))
        .await
        .unwrap();
    assert_ne!(read.is_error, Some(true), "{:?}", read.content);
    let read = read.structured_content.unwrap();
    assert_eq!(read["senderEmailAddress"], account["emailAddress"]);
    let drafts = call(&client, "mailx_draft_list", json!({}))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(drafts["drafts"][0]["id"], draft_id);
    assert_eq!(
        drafts["drafts"][0]["senderEmailAddress"],
        account["emailAddress"]
    );
    let path = fixture.dir.path().join("attachment.txt");
    std::fs::write(&path, "synthetic attachment").unwrap();
    let added = call(
        &client,
        "mailx_draft_attachments",
        json!({"action": "add", "draftId": draft_id, "expectedRevision": read["revision"], "filePath": path}),
    )
    .await
    .unwrap();
    assert_ne!(added.is_error, Some(true), "{:?}", added.content);
    let added = added.structured_content.unwrap();
    assert_eq!(added["attachment"]["name"], "attachment.txt");
    assert_eq!(added["attachment"]["origin"], "mcp");
    assert!(!added.to_string().contains(path.to_str().unwrap()));
    let read = call(&client, "mailx_draft_read", json!({"draftId": draft_id}))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(read["attachments"][0]["id"], added["attachment"]["id"]);
    let removed = call(
        &client,
        "mailx_draft_attachments",
        json!({"action": "remove", "draftId": draft_id, "expectedRevision": added["revision"], "attachmentId": added["attachment"]["id"]}),
    )
    .await
    .unwrap();
    assert_ne!(removed.is_error, Some(true), "{:?}", removed.content);
    let removed = removed.structured_content.unwrap();
    assert_eq!(removed["removed"], true);

    let input = json!({
        "action": "send", "draftId": draft_id, "expectedRevision": removed["revision"],
        "clientMutationId": "00000000-0000-4000-8000-000000000057"
    });
    let queued = call(&client, "mailx_outbox_send", input.clone())
        .await
        .unwrap();
    assert_ne!(queued.is_error, Some(true), "{:?}", queued.content);
    let queued = queued.structured_content.unwrap();
    assert_eq!(queued["state"], "queued");
    assert_eq!(queued["senderEmailAddress"], account["emailAddress"]);
    let outbox_id = queued["id"].clone();
    let replay = call(&client, "mailx_outbox_send", input).await.unwrap();
    let replay = replay.structured_content.unwrap();
    assert_eq!(replay["id"], outbox_id);
    assert_eq!(replay["senderEmailAddress"], account["emailAddress"]);

    let retry = call(
        &client,
        "mailx_outbox_send",
        json!({"action": "retry", "outboxId": outbox_id}),
    )
    .await
    .unwrap();
    assert_ne!(retry.is_error, Some(true));
    let retry = retry.structured_content.unwrap();
    assert_eq!(retry["id"], outbox_id);
    assert_eq!(retry["state"], "queued");
    assert_eq!(retry["notBefore"], queued["notBefore"]);
    assert_eq!(retry["senderEmailAddress"], account["emailAddress"]);
    let list = call(
        &client,
        "mailx_outbox_read",
        json!({"accountId": fixture.account_id, "states": ["queued"], "limit": 1}),
    )
    .await
    .unwrap()
    .structured_content
    .unwrap();
    assert_eq!(list["items"][0]["id"], outbox_id);
    assert_eq!(
        list["items"][0]["senderEmailAddress"],
        account["emailAddress"]
    );
    let item = call(&client, "mailx_outbox_read", json!({"outboxId": outbox_id}))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    // A single task now comes back under `item`.
    let item = &item["item"];
    assert_eq!(item["state"], "queued");
    assert_eq!(item["senderEmailAddress"], account["emailAddress"]);
    assert!(item.get("serverReply").is_none());

    let invalid = call(
        &client,
        "mailx_outbox_send",
        json!({"action": "retry", "outboxId": outbox_id, "draftId": draft_id}),
    )
    .await
    .unwrap();
    assert_eq!(invalid.is_error, Some(true));
    assert!(
        serde_json::to_value(invalid.content)
            .unwrap()
            .to_string()
            .contains("invalidInput")
    );
    let canceled = call(
        &client,
        "mailx_outbox_cancel",
        json!({"outboxId": outbox_id}),
    )
    .await
    .unwrap();
    assert_ne!(canceled.is_error, Some(true));
    assert_eq!(canceled.structured_content.unwrap()["state"], "canceled");
    let draft = call(&client, "mailx_draft_read", json!({"draftId": draft_id}))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(draft["locked"], false);
    assert_eq!(draft["attachments"], json!([]));

    client.cancel().await.unwrap();
    handle.stop().await;
}

#[tokio::test]
async fn invalid_input_and_unknown_tools_are_tool_errors_but_unprefixed_is_a_protocol_error() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let client = connect(&read_discovery(&fixture), "e2e-client").await;

    let invalid = call(&client, "mailx_mail_search", json!({"query": 5}))
        .await
        .unwrap();
    assert_eq!(invalid.is_error, Some(true));
    assert!(invalid.structured_content.is_none());
    let text = serde_json::to_value(&invalid.content).unwrap().to_string();
    assert!(text.contains("invalidInput"), "{text}");

    let unknown = call(&client, "mailx_nonexistent", json!({})).await.unwrap();
    assert_eq!(unknown.is_error, Some(true));
    assert!(unknown.structured_content.is_none());
    let text = serde_json::to_value(&unknown.content).unwrap().to_string();
    assert!(text.contains("unknownTool"), "{text}");

    let unprefixed = call(&client, "accounts_list", json!({})).await.unwrap_err();
    assert_eq!(rpc_code(&unprefixed), Some(-32602));

    client.cancel().await.unwrap();
    handle.stop().await;
}

#[tokio::test]
async fn bad_handshakes_are_rejected() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let discovery = read_discovery(&fixture);

    for line in [
        b"{\"bridge\":1,\"token\":\"wrong\"}\n".to_vec(),
        b"this is not json\n".to_vec(),
        b"{\"bridge\":9,\"token\":\"x\"}\n".to_vec(),
        [vec![b'a'; 600], b"\n".to_vec()].concat(),
    ] {
        let (mut stream, reply) = raw_handshake(&discovery.endpoint, &line).await;
        assert_eq!(reply.trim(), "{\"ok\":false}");
        assert_closed(&mut stream).await;
    }

    // A peer that never says anything is cut off after the timeout.
    let mut silent = UnixStream::connect(&discovery.endpoint).await.unwrap();
    let mut buf = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(8), silent.read_to_end(&mut buf))
        .await
        .expect("silent handshake must time out")
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&buf[..read]).trim(),
        "{\"ok\":false}"
    );

    // The server is still healthy.
    let client = connect(&discovery, "after-bad").await;
    assert_eq!(
        client.peer().list_all_tools().await.unwrap().len(),
        DEFAULT_TOOL_COUNT
    );
    client.cancel().await.unwrap();
    handle.stop().await;
}

#[tokio::test]
async fn oversized_message_ends_the_session() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let discovery = read_discovery(&fixture);
    let hello = format!("{{\"bridge\":1,\"token\":\"{}\"}}\n", discovery.token);
    let (mut stream, reply) = raw_handshake(&discovery.endpoint, hello.as_bytes()).await;
    assert_eq!(reply.trim(), "{\"ok\":true}");

    let junk = vec![b'x'; MAX_MESSAGE_BYTES + 10];
    // The server may close while we are still writing.
    let _ = stream.write_all(&junk).await;
    let mut rest = Vec::new();
    let result = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
        .await
        .expect("session must end");
    assert!(result.is_err() || rest.is_empty());

    // Other sessions are unaffected.
    let client = connect(&discovery, "after-oversize").await;
    assert_eq!(
        client.peer().list_all_tools().await.unwrap().len(),
        DEFAULT_TOOL_COUNT
    );
    client.cancel().await.unwrap();
    handle.stop().await;
}

#[tokio::test]
async fn endpoint_and_discovery_have_private_permissions() {
    let fixture = Fixture::new().await;
    let data_mode_before = std::fs::metadata(fixture.data_dir())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let discovery = read_discovery(&fixture);

    let mode =
        |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(std::path::Path::new(&discovery.endpoint)), 0o600);
    assert_eq!(mode(&discovery_path(fixture.data_dir())), 0o600);
    let socket_dir = std::path::Path::new(&discovery.endpoint).parent().unwrap();
    assert_eq!(mode(socket_dir), 0o700);
    assert_eq!(socket_dir, fixture.data_dir().join("mcp"));
    assert_eq!(
        mode(fixture.data_dir()),
        data_mode_before,
        "data dir must not be chmod-ed"
    );
    assert!(std::path::Path::new(&discovery.endpoint).is_absolute());
    assert_eq!(discovery.token.len(), 64);
    assert_eq!(discovery.pid, std::process::id());
    handle.stop().await;
}

#[tokio::test]
async fn discovery_removal_only_for_the_matching_instance() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let path = discovery_path(fixture.data_dir());

    // Someone else (a newer instance) replaces the file while we run.
    let mut other = read_discovery(&fixture);
    other.instance_id = "someone-else".into();
    std::fs::write(&path, serde_json::to_vec(&other).unwrap()).unwrap();

    handle.stop().await;
    assert!(path.exists(), "a foreign discovery file must be left alone");

    // Normal case: our own file is removed.
    let handle = McpServer::start(fixture.config()).await.unwrap();
    assert!(path.exists());
    handle.stop().await;
    assert!(!path.exists());
}

#[tokio::test]
async fn token_rotates_and_restart_works() {
    let fixture = Fixture::new().await;
    let mut tokens = Vec::new();
    for _ in 0..3 {
        let handle = McpServer::start(fixture.config()).await.unwrap();
        let discovery = read_discovery(&fixture);
        tokens.push(discovery.token.clone());
        let client = connect(&discovery, "restart").await;
        assert_eq!(
            client.peer().list_all_tools().await.unwrap().len(),
            DEFAULT_TOOL_COUNT
        );
        client.cancel().await.unwrap();
        handle.stop().await;
    }
    tokens.sort();
    tokens.dedup();
    assert_eq!(tokens.len(), 3);
}

#[tokio::test]
async fn stop_disconnects_sessions_and_refuses_new_connections() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let discovery = read_discovery(&fixture);
    let client = connect(&discovery, "stopper").await;
    assert_eq!(
        client.peer().list_all_tools().await.unwrap().len(),
        DEFAULT_TOOL_COUNT
    );

    handle.stop().await;
    assert_eq!(handle.status(), McpStatus::Off);

    let after = client.peer().list_all_tools().await;
    assert!(after.is_err(), "session must be closed after stop");
    assert!(UnixStream::connect(&discovery.endpoint).await.is_err());
    assert!(!discovery_path(fixture.data_dir()).exists());
    // Idempotent.
    handle.stop().await;
}

#[tokio::test]
async fn connections_beyond_the_cap_are_refused() {
    let fixture = Fixture::new().await;
    let mut cfg = fixture.config();
    cfg.max_connections = 6;
    let handle = McpServer::start(cfg).await.unwrap();
    let discovery = read_discovery(&fixture);

    let mut clients = Vec::new();
    for index in 0..6 {
        clients.push(connect(&discovery, &format!("client-{index}")).await);
    }
    assert!(matches!(
        handle.status(),
        McpStatus::Running { ref clients } if clients.len() == 6
    ));

    let hello = format!("{{\"bridge\":1,\"token\":\"{}\"}}\n", discovery.token);
    let (mut stream, reply) = raw_handshake(&discovery.endpoint, hello.as_bytes()).await;
    let parsed: Value = serde_json::from_str(reply.trim()).unwrap();
    assert_eq!(parsed["ok"], json!(false));
    assert_eq!(parsed["reason"], json!("busy"));
    assert_eq!(parsed["maxConnections"], json!(6));
    assert_closed(&mut stream).await;

    // Freeing a slot lets a new one in.
    clients.pop().unwrap().cancel().await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let again = connect(&discovery, "again").await;
    again.cancel().await.unwrap();
    for client in clients {
        client.cancel().await.unwrap();
    }
    handle.stop().await;
}

#[tokio::test]
async fn second_server_on_the_same_data_dir_reports_endpoint_in_use() {
    let fixture = Fixture::new().await;
    let first = McpServer::start(fixture.config()).await.unwrap();
    let error = McpServer::start(fixture.config()).await.err().unwrap();
    assert_eq!(error.code, mailx_mcp_server::McpFailureCode::EndpointInUse);
    // The failed start must not have touched the first server's files.
    let client = connect(&read_discovery(&fixture), "still-alive").await;
    assert_eq!(
        client.peer().list_all_tools().await.unwrap().len(),
        DEFAULT_TOOL_COUNT
    );
    client.cancel().await.unwrap();
    first.stop().await;
}

#[tokio::test]
async fn long_data_dir_falls_back_to_a_short_private_socket_path() {
    let fixture = Fixture::new().await;
    let long = fixture.data_dir().join("a".repeat(110));
    std::fs::create_dir_all(&long).unwrap();
    let mut config = fixture.config();
    config.data_dir = long.clone();
    let handle = McpServer::start(config).await.unwrap();

    let bytes = std::fs::read(discovery_path(&long)).unwrap();
    let discovery: Discovery = serde_json::from_slice(&bytes).unwrap();
    let endpoint = std::path::Path::new(&discovery.endpoint);
    assert!(discovery.endpoint.len() <= mailx_mcp_server::MAX_SOCKET_PATH_BYTES);
    assert!(!endpoint.starts_with(&long));
    assert_eq!(
        std::fs::metadata(endpoint.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let client = connect(&discovery, "long-path").await;
    assert_eq!(
        client.peer().list_all_tools().await.unwrap().len(),
        DEFAULT_TOOL_COUNT
    );
    client.cancel().await.unwrap();
    handle.stop().await;
    assert!(!endpoint.exists());
}

#[tokio::test]
async fn open_session_is_rejected_per_call_once_disabled() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let client = connect(&read_discovery(&fixture), "per-call").await;
    assert_eq!(
        client.peer().list_all_tools().await.unwrap().len(),
        DEFAULT_TOOL_COUNT
    );

    // Flip the flag without aborting the session: the call itself must fail.
    handle.disable_calls_only_for_tests();
    let call_error = call(&client, "mailx_accounts_list", json!({}))
        .await
        .unwrap_err();
    assert!(
        matches!(call_error, ServiceError::McpError(_)),
        "{call_error:?}"
    );
    assert!(client.peer().list_all_tools().await.is_err());

    client.cancel().await.unwrap();
    handle.stop().await;
}

/// Meta a stateless (2026-07-28) client puts on every request.
fn stateless_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {
            "name": "claude-code", "title": "Claude Code", "version": "2.1.316"
        }
    })
}

async fn rpc(
    reader: &mut BufReader<tokio::io::ReadHalf<UnixStream>>,
    writer: &mut tokio::io::WriteHalf<UnixStream>,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    let line = format!(
        "{}\n",
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    );
    writer.write_all(line.as_bytes()).await.unwrap();
    let mut reply = String::new();
    tokio::time::timeout(Duration::from_secs(3), reader.read_line(&mut reply))
        .await
        .expect("reply in time")
        .unwrap();
    serde_json::from_str(&reply).unwrap()
}

#[tokio::test]
async fn stateless_client_without_initialize_gets_its_name_from_request_meta() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let discovery = read_discovery(&fixture);
    let hello = format!("{{\"bridge\":1,\"token\":\"{}\"}}\n", discovery.token);
    let (stream, reply) = raw_handshake(&discovery.endpoint, hello.as_bytes()).await;
    assert_eq!(reply.trim(), "{\"ok\":true}");
    let (read, mut write) = tokio::io::split(stream);
    let mut read = BufReader::new(read);

    // server/discover with the full stateless meta succeeds.
    let discover = rpc(
        &mut read,
        &mut write,
        1,
        "server/discover",
        json!({"_meta": stateless_meta()}),
    )
    .await;
    assert!(discover["error"].is_null(), "{discover}");
    assert_eq!(
        discover["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "mailx"
    );
    assert!(
        discover["result"]["supportedVersions"]
            .to_string()
            .contains("2026-07-28")
    );
    assert!(discover["result"]["capabilities"]["tools"].is_object());

    // Without `_meta` rmcp itself rejects the request (-32602) before the
    // handler runs; see docs/contracts/mcp.md.
    let bare = rpc(&mut read, &mut write, 2, "server/discover", json!({})).await;
    assert_eq!(bare["error"]["code"], -32602, "{bare}");

    // No initialize: list and call work on the per-request meta alone.
    let list = rpc(
        &mut read,
        &mut write,
        3,
        "tools/list",
        json!({"_meta": stateless_meta()}),
    )
    .await;
    assert_eq!(
        list["result"]["tools"].as_array().unwrap().len(),
        DEFAULT_TOOL_COUNT,
        "{list}"
    );
    assert!(matches!(
        handle.status(),
        McpStatus::Running { ref clients } if labels(clients) == [Some("Claude Code")]
    ));

    let called = rpc(
        &mut read,
        &mut write,
        6,
        "tools/call",
        json!({
            "name": "mailx_accounts_list",
            "arguments": {},
            "_meta": stateless_meta()
        }),
    )
    .await;
    assert!(called["error"].is_null(), "{called}");
    assert_ne!(called["result"]["isError"], true, "{called}");
    assert!(
        called["result"]["structuredContent"]
            .to_string()
            .contains(&fixture.account_id)
    );

    // Without client info in `_meta` the call still works, just anonymous.
    let anonymous = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let called = rpc(
        &mut read,
        &mut write,
        5,
        "tools/call",
        json!({"name": "mailx_accounts_list", "arguments": {}, "_meta": anonymous}),
    )
    .await;
    assert!(called["error"].is_null(), "{called}");

    drop((read, write));
    handle.stop().await;
}

#[tokio::test]
async fn status_lists_the_clients_that_are_connected_now() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let discovery = read_discovery(&fixture);

    let mut titled = Implementation::new("cursor", "1");
    titled.title = Some("Cursor".to_owned());
    let first = connect_as(&discovery, titled).await;
    let second = connect(&discovery, "plain-name").await;
    let wait = |expected: Vec<Option<&'static str>>| {
        let handle = &handle;
        async move {
            for _ in 0..50 {
                if let McpStatus::Running { clients } = handle.status()
                    && labels(&clients) == expected
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("status never became {expected:?}: {:?}", handle.status());
        }
    };
    wait(vec![Some("Cursor"), Some("plain-name")]).await;

    // A raw session that never identifies itself shows up without a label.
    let hello = format!("{{\"bridge\":1,\"token\":\"{}\"}}\n", discovery.token);
    let (_silent, reply) = raw_handshake(&discovery.endpoint, hello.as_bytes()).await;
    assert_eq!(reply.trim(), "{\"ok\":true}");
    wait(vec![Some("Cursor"), Some("plain-name"), None]).await;

    first.cancel().await.unwrap();
    wait(vec![Some("plain-name"), None]).await;
    second.cancel().await.unwrap();
    handle.stop().await;
}

#[tokio::test]
async fn trash_tool_requires_explicit_allow_trash_and_updates_live() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let client = connect(&read_discovery(&fixture), "trash-client").await;

    let initial_tools = client.peer().list_all_tools().await.unwrap();
    assert!(!initial_tools.iter().any(|t| t.name == "mailx_mail_trash"));

    let denied = call(
        &client,
        "mailx_mail_trash",
        json!({"emailIds": ["00000000-0000-4000-8000-000000000099"]}),
    )
    .await
    .unwrap();
    assert_eq!(denied.is_error, Some(true));
    assert!(
        serde_json::to_string(&denied.content)
            .unwrap()
            .contains("notPermitted")
    );

    handle.set_allow_trash(true).await;
    let enabled_tools = client.peer().list_all_tools().await.unwrap();
    assert_eq!(enabled_tools.len(), DEFAULT_TOOL_COUNT + 1);
    let trash_tool = enabled_tools
        .iter()
        .find(|t| t.name == "mailx_mail_trash")
        .unwrap();
    assert_eq!(
        trash_tool.annotations.as_ref().unwrap().destructive_hint,
        Some(true)
    );
    let missing_allowed = call(
        &client,
        "mailx_mail_trash",
        json!({"emailIds": ["00000000-0000-4000-8000-000000000099"]}),
    )
    .await
    .unwrap();
    assert_eq!(missing_allowed.is_error, Some(true));
    let missing_text = serde_json::to_string(&missing_allowed.content).unwrap();
    assert!(missing_text.contains("notFound"), "{missing_text}");

    handle.set_allow_trash(false).await;
    let revoked_tools = client.peer().list_all_tools().await.unwrap();
    assert!(!revoked_tools.iter().any(|t| t.name == "mailx_mail_trash"));
    let denied_again = call(
        &client,
        "mailx_mail_trash",
        json!({"emailIds": ["00000000-0000-4000-8000-000000000099"]}),
    )
    .await
    .unwrap();
    assert_eq!(denied_again.is_error, Some(true));
    assert!(
        serde_json::to_string(&denied_again.content)
            .unwrap()
            .contains("notPermitted")
    );

    client.cancel().await.unwrap();
    handle.stop().await;
}

#[tokio::test]
async fn flipping_allow_trash_notifies_connected_clients_once_per_change() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let recorder = RecordingClient::default();
    let client = connect_recording(&read_discovery(&fixture), recorder.clone()).await;

    // The server declares the capability, or a client would ignore the push.
    let info = client.peer().peer_info().expect("handshake info");
    let capability = info.capabilities.tools.as_ref().expect("tools capability");
    assert_eq!(capability.list_changed, Some(true));

    // The session must be registered before a flip can reach it; otherwise the
    // test races the `initialized` notification rather than the feature.
    wait_until_registered(&handle, "recorder").await;

    // A session that has not listed tools yet still hears about the change.
    assert_eq!(recorder.changes(), 0);
    handle.set_allow_trash(true).await;
    recorder.wait_for_changes(1).await;

    // Setting the same value again sends nothing: the list did not change.
    handle.set_allow_trash(true).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(recorder.changes(), 1);

    handle.set_allow_trash(false).await;
    recorder.wait_for_changes(2).await;

    client.cancel().await.unwrap();
    handle.stop().await;
}

#[tokio::test]
async fn set_read_html_updates_live_and_notifies_connected_clients() {
    let fixture = Fixture::new().await;
    let handle = McpServer::start(fixture.config()).await.unwrap();
    let recorder = RecordingClient::default();
    let observer = connect_recording(&read_discovery(&fixture), recorder.clone()).await;
    let client = connect(&read_discovery(&fixture), "html-client").await;

    wait_until_registered(&handle, "recorder").await;

    // Requesting includeHtml: true before enabling read_html fails with notPermitted.
    let denied = call(
        &client,
        "mailx_mail_read",
        json!({
            "emailId": "00000000-0000-4000-8000-000000000099",
            "includeHtml": true
        }),
    )
    .await
    .unwrap();
    assert_eq!(denied.is_error, Some(true));
    assert!(
        serde_json::to_string(&denied.content)
            .unwrap()
            .contains("notPermitted")
    );

    handle.set_read_html(true).await;
    recorder.wait_for_changes(1).await;
    // Now permission passes and proceeds to lookup (notFound for missing ID).
    let allowed = call(
        &client,
        "mailx_mail_read",
        json!({
            "emailId": "00000000-0000-4000-8000-000000000099",
            "includeHtml": true
        }),
    )
    .await
    .unwrap();
    assert_eq!(allowed.is_error, Some(true));
    assert!(
        serde_json::to_string(&allowed.content)
            .unwrap()
            .contains("notFound")
    );

    handle.set_read_html(false).await;
    recorder.wait_for_changes(2).await;
    let denied_again = call(
        &client,
        "mailx_mail_read",
        json!({
            "emailId": "00000000-0000-4000-8000-000000000099",
            "includeHtml": true
        }),
    )
    .await
    .unwrap();
    assert_eq!(denied_again.is_error, Some(true));
    assert!(
        serde_json::to_string(&denied_again.content)
            .unwrap()
            .contains("notPermitted")
    );

    client.cancel().await.unwrap();
    observer.cancel().await.unwrap();
    handle.stop().await;
}

#[tokio::test]
async fn handshake_semaphore_allows_40_concurrent_sessions_past_32_inflight_and_tracks_activity_and_exclusions()
 {
    let fixture = Fixture::new().await;
    let mut cfg = fixture.config();
    cfg.max_connections = 40;
    let handle = McpServer::start(cfg).await.unwrap();
    let discovery = read_discovery(&fixture);

    // 40 concurrent active sessions exceed the 32-permit handshake semaphore,
    // proving the handshake permit is dropped right after authentication.
    let mut clients = Vec::with_capacity(40);
    for i in 0..40 {
        clients.push(connect(&discovery, &format!("c-{i}")).await);
    }
    wait_until_registered(&handle, "c-39").await;
    assert!(matches!(
        handle.status(),
        McpStatus::Running { ref clients } if clients.len() == 40
    ));

    // The 41st connection receives a structured busy JSON reply before closing.
    let hello = format!("{{\"bridge\":1,\"token\":\"{}\"}}\n", discovery.token);
    let (mut extra, reply) = raw_handshake(&discovery.endpoint, hello.as_bytes()).await;
    let reply_json: Value = serde_json::from_str(reply.trim()).unwrap();
    assert_eq!(
        reply_json,
        json!({"ok": false, "reason": "busy", "maxConnections": 40})
    );
    assert_closed(&mut extra).await;

    // Calling a tool records a privacy-safe activity entry.
    let listed = call(&clients[0], "mailx_accounts_list", json!({}))
        .await
        .unwrap();
    assert_ne!(listed.is_error, Some(true));
    assert!(
        listed
            .structured_content
            .as_ref()
            .unwrap()
            .to_string()
            .contains(&fixture.account_id)
    );
    let snapshot = fixture.activity_log.snapshot();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].tool_id, "mailx_accounts_list");
    assert_eq!(snapshot[0].client_label.as_deref(), Some("c-0"));
    assert!(snapshot[0].ok);
    assert_eq!(snapshot[0].error_code, None);

    // Free one slot for an observer, then update excluded_accounts live.
    clients.pop().unwrap().cancel().await.unwrap();
    for _ in 0..40 {
        if matches!(
            handle.status(),
            McpStatus::Running { ref clients } if clients.len() == 39
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let recorder = RecordingClient::default();
    let observer = connect_recording(&discovery, recorder.clone()).await;
    wait_until_registered(&handle, "recorder").await;

    handle
        .set_excluded_accounts(vec![fixture.account_id.clone()])
        .await;
    recorder.wait_for_changes(1).await;

    let excluded_list = call(&clients[0], "mailx_accounts_list", json!({}))
        .await
        .unwrap();
    assert_ne!(excluded_list.is_error, Some(true));
    assert_eq!(
        excluded_list.structured_content.as_ref().unwrap()["accounts"],
        json!([])
    );

    observer.cancel().await.unwrap();
    for client in clients {
        client.cancel().await.unwrap();
    }
    handle.stop().await;
    assert!(
        fixture.activity_log.snapshot().is_empty(),
        "activity log must be cleared when MCP stops"
    );
}
