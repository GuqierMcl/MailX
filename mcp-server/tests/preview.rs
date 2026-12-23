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
    let record = discover(root.path());
    let client = connect(record).await;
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

mod common;

fn discover(dir: &std::path::Path) -> Discovery {
    serde_json::from_slice(&std::fs::read(discovery_path(dir)).unwrap()).unwrap()
}

async fn open(
    record: Discovery,
) -> impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {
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
    stream
}

async fn connect(
    record: Discovery,
) -> rmcp::service::RunningService<rmcp::RoleClient, ClientConfig> {
    let stream = open(record).await;
    let (read, write) = tokio::io::split(stream);
    ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("preview-test", "1"),
    )
    .serve(AsyncRwTransport::new_client(read, write))
    .await
    .unwrap()
}

#[tokio::test]
async fn mail_and_preview_run_together_without_sharing_registry_or_grant() {
    let fx = common::Fixture::new().await;
    let mail = McpServer::start(fx.config()).await.unwrap();
    let dir = fx.data_dir().join("assistant-preview");
    std::fs::create_dir(&dir).unwrap();
    let preview = McpServer::start_preview(dir.clone(), |_, text| async { Ok(text) })
        .await
        .unwrap();
    let a = discover(fx.data_dir());
    let b = discover(&dir);
    assert!(a.endpoint != b.endpoint && a.token != b.token);
    let mail_client = connect(a).await;
    let preview_client = connect(b).await;
    let tools = mail_client.peer().list_all_tools().await.unwrap();
    assert!(tools.iter().any(|t| t.name == "mailx_mail_read"));
    assert!(!tools.iter().any(|t| t.name == "mailx_assistant_preview"));
    assert_eq!(
        preview_client.peer().list_all_tools().await.unwrap().len(),
        1
    );
    preview.stop().await;
    assert!(!discovery_path(&dir).exists());
    assert_eq!(
        mail_client.peer().list_all_tools().await.unwrap().len(),
        tools.len()
    );
    mail.stop().await;
}

struct NotifyDrop(Arc<tokio::sync::Notify>);
impl Drop for NotifyDrop {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

#[tokio::test]
async fn notification_disconnect_and_stop_drop_in_flight_models() {
    use tokio::{
        sync::Notify,
        time::{Duration, timeout},
    };
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let stopped = Arc::new(Notify::new());
    let server = McpServer::start_preview(root.path().to_owned(), {
        let started = started.clone();
        let stopped = stopped.clone();
        move |_, _| {
            let signal = started.clone();
            let guard = NotifyDrop(stopped.clone());
            async move {
                let _guard = guard;
                signal.notify_one();
                std::future::pending().await
            }
        }
    })
    .await
    .unwrap();
    for step in ["cancel", "disconnect", "stop"] {
        let mut stream = open(discover(root.path())).await;
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}});
        stream
            .write_all(format!("{init}\n").as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        timeout(
            Duration::from_secs(5),
            BufReader::new(&mut stream).read_line(&mut line),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(line.contains("mailx-assistant"));
        let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        let call = json!({"jsonrpc":"2.0","method":"tools/call","id":2,"params":{"name":"mailx_assistant_preview","arguments":{"task":"summary","text":"test"}}});
        stream
            .write_all(format!("{ready}\n{call}\n").as_bytes())
            .await
            .unwrap();
        timeout(Duration::from_secs(5), started.notified())
            .await
            .expect(step);
        match step {
            "cancel" => {
                let cancel = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}});
                stream
                    .write_all(format!("{cancel}\n").as_bytes())
                    .await
                    .unwrap();
                timeout(Duration::from_secs(5), stopped.notified())
                    .await
                    .expect(step);
                continue;
            }
            "disconnect" => drop(stream),
            _ => server.stop().await,
        }
        timeout(Duration::from_secs(5), stopped.notified())
            .await
            .expect(step);
    }
}
