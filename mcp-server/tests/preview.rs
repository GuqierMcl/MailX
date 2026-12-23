//! Exercise the actual IPC listener and rmcp dispatch with a synthetic model.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use mailx_core::assistant::PreviewTask;
use mailx_mcp_server::{Discovery, McpServer, discovery_path};
use rmcp::{
    ServiceExt as _,
    model::{CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation},
    transport::async_rw::AsyncRwTransport,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

#[tokio::test]
async fn preview_endpoint_is_separate_restricted_and_revocable() {
    let root = tempfile::tempdir().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let server = McpServer::start_preview(root.path().to_owned(), move |task, text| {
        calls.fetch_add(1, Ordering::Relaxed);
        async move {
            assert!(matches!(task, PreviewTask::Reply));
            assert_eq!(text, "inquiry");
            Ok("draft".to_owned())
        }
    })
    .await
    .unwrap();

    let path = discovery_path(root.path());
    let record: Discovery = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    #[cfg(windows)]
    let mut stream = tokio::net::windows::named_pipe::ClientOptions::new()
        .open(record.endpoint)
        .unwrap();
    #[cfg(unix)]
    let mut stream = tokio::net::UnixStream::connect(record.endpoint)
        .await
        .unwrap();
    let hello = format!("{{\"bridge\":1,\"token\":\"{}\"}}\n", record.token);
    stream.write_all(hello.as_bytes()).await.unwrap();
    let mut reply = String::new();
    BufReader::new(&mut stream)
        .read_line(&mut reply)
        .await
        .unwrap();
    assert_eq!(reply.trim(), "{\"ok\":true}");
    let (read, write) = tokio::io::split(stream);
    let client = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("preview-test", "1"),
    )
    .serve(AsyncRwTransport::new_client(read, write))
    .await
    .unwrap();
    let tools = client.peer().list_all_tools().await.unwrap();
    let name = "mailx_assistant_preview";
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, name);
    let request = |name: &'static str, input: Value| {
        CallToolRequestParams::new(name).with_arguments(input.as_object().unwrap().clone())
    };
    for tool in [
        "mailx_mail_read",
        "mailx_outbox_send",
        "mailx_accounts_list",
        "mailx_draft_create",
    ] {
        assert!(
            client
                .peer()
                .call_tool(request(tool, json!({})))
                .await
                .is_err()
        );
    }
    for input in [
        json!({"task":"reply","text":"inquiry","accountId":"x"}),
        json!({"task":"reply","text":"inquiry","tools":[]}),
        json!({"task":"send","text":"inquiry"}),
        json!({"task":"reply","text":" "}),
        json!({"task":"summary","text":"x".repeat(20_001)}),
    ] {
        assert!(client.peer().call_tool(request(name, input)).await.is_err());
    }
    let valid = || request(name, json!({"task":"reply","text":"inquiry"}));
    let result = client.peer().call_tool(valid()).await.unwrap();
    assert_eq!(result.structured_content, Some(json!({"text":"draft"})));
    server.disable_calls_only_for_tests();
    assert!(client.peer().call_tool(valid()).await.is_err());
    assert!(client.peer().list_all_tools().await.is_err());
    assert_eq!(count.load(Ordering::Relaxed), 1);
    server.stop().await;
    assert!(!path.exists());
}
