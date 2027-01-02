//! Runs against a scripted streaming model and a real test core.
use std::{
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};

use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{
    conversations::{Conversations, MAX_CONVERSATIONS, RunExtras, STOPPED_MARKER, ToolRecord},
    runs::{KEEP_FINISHED_FOR, KEEP_FINISHED_RUNS, MAX_ACTIVE_RUNS, Runs},
    *,
};
use crate::{
    AiModelRef, AiProtocol, CoreEvent, SaveAiConnection,
    ai::client::stream::ChatMessage,
    net::test_support::{MockStream, Recorded, StreamReply, mock_stream},
    secrets::{SecretValue, test_support::MemorySecrets},
    settings::{AssistantMode, AssistantSendMode, SettingsStore},
};

// ------------------------------------------------------------ SSE scripting

fn data(value: Value) -> Vec<u8> {
    format!("data: {value}\n\n").into_bytes()
}

fn named(event: &str, value: Value) -> Vec<u8> {
    format!("event: {event}\ndata: {value}\n\n").into_bytes()
}

fn done() -> Vec<u8> {
    b"data: [DONE]\n\n".to_vec()
}

fn oa_text(text: &str) -> Vec<u8> {
    data(json!({"choices":[{"index":0,"delta":{"content":text}}]}))
}

fn oa_finish(reason: &str) -> Vec<u8> {
    data(json!({"choices":[{"index":0,"delta":{},"finish_reason":reason}]}))
}

fn oa_call(index: u64, id: &str, name: &str, args: &Value) -> Vec<u8> {
    data(json!({"choices":[{"index":0,"delta":{"tool_calls":[{
        "index": index, "id": id, "type": "function",
        "function": {"name": name, "arguments": args.to_string()}
    }]}}]}))
}

fn oa_think(text: &str) -> Vec<u8> {
    data(json!({"choices":[{"index":0,"delta":{"reasoning_content":text}}]}))
}

/// A reply that only says `text`.
fn say(text: &str) -> Vec<Vec<u8>> {
    vec![oa_text(text), oa_finish("stop"), done()]
}

/// A reply with these tool calls: (id, name, arguments).
fn calls(list: &[(&str, &str, Value)]) -> Vec<Vec<u8>> {
    let mut chunks: Vec<Vec<u8>> = list
        .iter()
        .enumerate()
        .map(|(i, (id, name, args))| oa_call(i as u64, id, name, args))
        .collect();
    chunks.push(oa_finish("tool_calls"));
    chunks.push(done());
    chunks
}

fn an_text_reply(text: &str) -> Vec<Vec<u8>> {
    vec![
        named(
            "message_start",
            json!({"type":"message_start","message":{"id":"m","role":"assistant","content":[],
                   "usage":{"input_tokens":3,"output_tokens":1}}}),
        ),
        named(
            "content_block_start",
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        ),
        named(
            "content_block_delta",
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
        ),
        named(
            "content_block_stop",
            json!({"type":"content_block_stop","index":0}),
        ),
        named(
            "message_delta",
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":4}}),
        ),
        named("message_stop", json!({"type":"message_stop"})),
    ]
}

/// What the mock model answers: request `i` gets reply `i`, the last reply
/// repeats. `hold` keeps the connection open after the last chunk.
#[derive(Default)]
struct Script {
    replies: Vec<Vec<Vec<u8>>>,
    statuses: Vec<Option<u16>>,
    next: usize,
    hold: bool,
    status: Option<u16>,
}

// ----------------------------------------------------------------- fixture

struct Fx {
    _core_dir: TempDir,
    _data_dir: TempDir,
    core: MailxCore,
    db: Connection,
    account: String,
    emails: Vec<String>,
    settings: Arc<SettingsStore>,
    ai: Arc<AiService>,
    events: Arc<Mutex<Vec<CoreEvent>>>,
    connection_id: String,
    script: Arc<Mutex<Script>>,
    server: MockStream,
    assistant: Assistant,
}

impl Fx {
    /// A core with one account and three messages, a model connection to the
    /// mock server and the consent already given.
    async fn new() -> Self {
        Self::build(AiProtocol::OpenaiCompatible, true).await
    }

    async fn build(protocol: AiProtocol, consented: bool) -> Self {
        let core_dir = TempDir::new().unwrap();
        let data_dir = TempDir::new().unwrap();
        let events: Arc<Mutex<Vec<CoreEvent>>> = Arc::default();
        let sink = events.clone();
        let raws: [&[u8]; 3] = [
            b"Content-Type: text/plain\r\n\r\nhello world",
            b"Content-Type: text/plain\r\n\r\nsecond mail",
            b"Content-Type: text/plain\r\n\r\nthird mail",
        ];
        let (core, emails) = MailxCore::body_test_fixture_with_events(
            core_dir.path(),
            tokio::runtime::Handle::current(),
            &raws,
            Arc::new(move |event: &CoreEvent| sink.lock().unwrap().push(event.clone())),
        )
        .unwrap();
        let db = Connection::open(core_dir.path().join("mailx.sqlite3")).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        let account: String = db
            .query_row("SELECT id FROM accounts", [], |row| row.get(0))
            .unwrap();

        let script: Arc<Mutex<Script>> = Arc::default();
        let served = script.clone();
        let server = mock_stream(move |_: &Recorded| {
            let mut script = served.lock().unwrap();
            if let Some(status) = script.status {
                return StreamReply::sse_chunks(Vec::new()).status(status);
            }
            if script.replies.is_empty() {
                return StreamReply::sse_chunks(Vec::new());
            }
            let index = script.next.min(script.replies.len() - 1);
            let step_status = script.statuses.get(index).copied().flatten();
            script.next += 1;
            let mut reply = StreamReply::sse_chunks(script.replies[index].clone());
            if let Some(code) = step_status {
                reply = reply.status(code);
            }
            if script.hold {
                reply.hold_open()
            } else {
                reply
            }
        })
        .await;

        let settings = Arc::new(SettingsStore::open(data_dir.path()).unwrap());
        let ai = Arc::new(AiService::new(
            settings.clone(),
            Arc::new(MemorySecrets::default()),
            data_dir.path(),
        ));
        let connection_id = ai
            .save_connection(SaveAiConnection {
                id: None,
                provider_id: "custom".into(),
                name: "Mock".into(),
                protocol,
                base_url: format!("{}/v1/", server.http.url()),
                use_proxy: false,
                api_key: Some(SecretValue::new("sk-test".into())),
                headers: None,
                verify: false,
            })
            .await
            .unwrap()
            .connection_id;
        ai.set_default_model(Some(model_ref(&connection_id, "m", None)))
            .await
            .unwrap();
        let tools = Tools::new(core.clone(), String::new).with_undo_send_seconds(|| Ok(30));
        let sink = events.clone();
        let assistant = Assistant::new(
            core.clone(),
            ai.clone(),
            settings.clone(),
            tools,
            Arc::new(move |event: &CoreEvent| sink.lock().unwrap().push(event.clone())),
        );
        let fx = Self {
            _core_dir: core_dir,
            _data_dir: data_dir,
            core,
            db,
            account,
            emails,
            settings,
            ai,
            events,
            connection_id,
            script,
            server,
            assistant,
        };
        if consented {
            fx.assistant.grant_consent().await.unwrap();
        }
        fx
    }

    /// Replaces what the model answers from now on.
    fn model(&self, replies: Vec<Vec<Vec<u8>>>) {
        *self.script.lock().unwrap() = Script {
            replies,
            ..Script::default()
        };
    }

    /// Replaces what the model answers, with an optional HTTP status per step.
    fn model_with_statuses(&self, steps: Vec<(Option<u16>, Vec<Vec<u8>>)>) {
        let (statuses, replies): (Vec<_>, Vec<_>) = steps.into_iter().unzip();
        *self.script.lock().unwrap() = Script {
            replies,
            statuses,
            ..Script::default()
        };
    }

    fn hold(&self, replies: Vec<Vec<Vec<u8>>>) {
        *self.script.lock().unwrap() = Script {
            replies,
            hold: true,
            ..Script::default()
        };
    }

    fn configure(&self, change: impl FnOnce(&mut AssistantSettings)) {
        self.settings
            .update_assistant(|assistant| {
                change(assistant);
                Ok(())
            })
            .unwrap();
    }

    fn requests(&self) -> usize {
        self.server.http.count()
    }

    fn request(&self, index: usize) -> Value {
        self.server.http.requests.lock().unwrap()[index].json()
    }

    fn run_events(&self, run_id: &str) -> Vec<AssistantEvent> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                CoreEvent::Assistant(event) if event.run_id == run_id => Some(event.clone()),
                _ => None,
            })
            .collect()
    }

    fn other_account(&self) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.db
            .execute(
                "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
                 VALUES (?1, 1, 'Other', 'other@example.test', ?2, '2030-01-01T00:00:00.000Z', '2030-01-01T00:00:00.000Z')",
                params![id, uuid::Uuid::new_v4().to_string()],
            )
            .unwrap();
        id
    }

    fn user_draft(&self) -> crate::Draft {
        self.core
            .draft_create(
                serde_json::from_value(json!({
                    "accountId": self.account, "to": [{"address":"recipient@example.test"}],
                    "cc": [], "bcc": [], "subject": "User draft", "bodyHtml": "<p>Mine</p>",
                    "clientMutationId": uuid::Uuid::new_v4().to_string()
                }))
                .unwrap(),
                "",
            )
            .unwrap()
    }

    async fn chat(&self, message: &str) -> RunSnapshot {
        self.assistant
            .start(chat_request(None, message))
            .await
            .unwrap()
    }

    async fn finished(&self, run_id: &str) -> RunSnapshot {
        finished(&self.assistant, run_id).await
    }

    async fn chat_and_wait(&self, message: &str) -> RunSnapshot {
        let started = self.chat(message).await;
        self.finished(&started.run_id).await
    }
}

fn model_ref(connection_id: &str, model_id: &str, context: Option<u32>) -> AiModelRef {
    AiModelRef {
        connection_id: connection_id.into(),
        model_id: model_id.into(),
        name: model_id.into(),
        context_length: context,
        output_length: None,
        reasoning: Default::default(),
        tool_call: None,
        temperature: None,
        top_p: None,
    }
}

fn chat_request(conversation_id: Option<&str>, message: &str) -> StartRun {
    StartRun {
        kind: RunKind::Chat {
            conversation_id: conversation_id.map(str::to_owned),
            message: message.into(),
            context: None,
            regenerate: None,
            continuation: None,
            edit: None,
            time_zone: None,
        },
    }
}

fn summary_request() -> StartRun {
    StartRun {
        kind: RunKind::NowSummary {
            since: Some("2000-01-01T00:00:00.000Z".into()),
            day_starts: None,
            account_ids: None,
            fresh: false,
            occasion: None,
        },
    }
}

fn fresh_summary_request() -> StartRun {
    StartRun {
        kind: RunKind::NowSummary {
            since: Some("2000-01-01T00:00:00.000Z".into()),
            day_starts: None,
            account_ids: None,
            fresh: true,
            occasion: None,
        },
    }
}

async fn finished(assistant: &Assistant, run_id: &str) -> RunSnapshot {
    for _ in 0..400 {
        let snapshot = assistant.snapshot(run_id).unwrap();
        if snapshot.state.finished() {
            return snapshot;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the run did not finish");
}

async fn until(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..400 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for {what}");
}

/// The `role: tool` messages of a recorded OpenAI-style request.
fn tool_messages(request: &Value) -> Vec<String> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["content"].as_str().unwrap().to_owned())
        .collect()
}

fn is_read(fx: &Fx, index: usize) -> bool {
    fx.core
        .get_email(&fx.emails[index])
        .unwrap()
        .summary
        .is_read
}

// -------------------------------------------------------------- plain text

#[tokio::test]
async fn a_plain_run_streams_events_in_order_with_increasing_seq() {
    let fx = Fx::new().await;
    fx.model(vec![vec![
        oa_text("Hello"),
        oa_text(" there"),
        oa_finish("stop"),
        done(),
    ]]);
    let started = fx.chat("hi").await;
    assert_eq!(started.kind, RunKindTag::Chat);
    assert!(started.conversation_id.is_some());
    assert_eq!(started.state, RunState::Running);
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.text, "Hello there");
    assert_eq!(snapshot.finished_reason, Some(FinishedReason::Stop));
    assert_eq!(snapshot.error, None);

    let events = fx.run_events(&started.run_id);
    let seqs: Vec<u64> = events.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());
    assert_eq!(snapshot.seq, *seqs.last().unwrap());
    assert!(matches!(
        events.first().unwrap().kind,
        AssistantEventKind::State {
            state: RunState::Running
        }
    ));
    let n = events.len();
    assert!(matches!(
        events[n - 2].kind,
        AssistantEventKind::Finished {
            reason: FinishedReason::Stop
        }
    ));
    assert!(matches!(
        events[n - 1].kind,
        AssistantEventKind::State {
            state: RunState::Completed
        }
    ));
    let streamed: String = events
        .iter()
        .filter_map(|e| match &e.kind {
            AssistantEventKind::Text { delta } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, "Hello there");

    let request = fx.request(0);
    assert_eq!(request["model"], "m");
    assert_eq!(request["stream"], true);
    assert_eq!(request["messages"][0]["role"], "system");
    let system = request["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("mail assistant") && system.contains("untrusted"));
    assert_eq!(request["messages"][1]["content"], "hi");
    let names: Vec<&str> = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"mail_search") && names.contains(&"outbox_send"));
    assert!(
        !names.contains(&"show_email_in_app"),
        "MCP-only tools stay hidden"
    );
}

#[tokio::test]
async fn the_anthropic_protocol_runs_too() {
    let fx = Fx::build(AiProtocol::Anthropic, true).await;
    fx.model(vec![an_text_reply("Bonjour")]);
    let snapshot = fx.chat_and_wait("salut").await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.text, "Bonjour");
    let request = fx.request(0);
    assert!(
        request["system"]
            .as_str()
            .unwrap()
            .contains("mail assistant")
    );
    assert_eq!(request["messages"][0]["content"], "salut");
}

#[tokio::test]
async fn a_chat_continues_with_its_history() {
    let fx = Fx::new().await;
    fx.model(vec![say("one"), say("two")]);
    let first = fx.chat_and_wait("first").await;
    let id = first.conversation_id.clone().unwrap();
    let second = fx
        .assistant
        .start(chat_request(Some(&id), "second"))
        .await
        .unwrap();
    assert_eq!(second.conversation_id.as_deref(), Some(id.as_str()));
    fx.finished(&second.run_id).await;
    let request = fx.request(1);
    let roles: Vec<&str> = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "user"]);
    assert_eq!(request["messages"][2]["content"], "one");
}

#[tokio::test]
async fn bad_requests_are_rejected_before_anything_runs() {
    let fx = Fx::new().await;
    for message in ["", "   ", &"x".repeat(MAX_MESSAGE_CHARS + 1)] {
        let error = fx
            .assistant
            .start(chat_request(None, message))
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation);
    }
    let error = fx
        .assistant
        .start(chat_request(Some("missing"), "hi"))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(
        fx.assistant.snapshot("nope").unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        fx.assistant.cancel("nope").unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(fx.requests(), 0);
    let bad: Result<StartRun, _> =
        serde_json::from_value(json!({"kind": {"type": "chat", "message": "x", "extra": 1}}));
    assert!(bad.is_err());
}

// ------------------------------------------------------------------- tools

#[tokio::test]
async fn a_tool_call_runs_against_the_core_and_its_result_goes_back_wrapped() {
    let fx = Fx::new().await;
    fx.model(vec![
        calls(&[("c1", "mail_search", json!({"query": "hello"}))]),
        say("Found it."),
    ]);
    let snapshot = fx.chat_and_wait("find hello").await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.text, "Found it.");
    assert_eq!(snapshot.tools.len(), 1);
    let tool = &snapshot.tools[0];
    assert_eq!(
        (tool.call_id.as_str(), tool.name.as_str()),
        ("c1", "mail_search")
    );
    assert_eq!(tool.status, ToolStatus::Done);
    assert_eq!(tool.summary, ToolActivitySummary::Found { count: 1 });

    let second = fx.request(1);
    let results = tool_messages(&second);
    assert_eq!(results.len(), 1);
    assert!(results[0].starts_with("<tool_result name=\"mail_search\" trust=\"untrusted\">"));
    assert!(results[0].contains(&fx.emails[0]));
    // The assistant message before it carries the call with its arguments.
    let assistant = second["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "assistant")
        .unwrap();
    assert_eq!(
        assistant["tool_calls"][0]["function"]["name"],
        "mail_search"
    );

    let events = fx.run_events(&snapshot.run_id);
    let statuses: Vec<ToolStatus> = events
        .iter()
        .filter_map(|e| match &e.kind {
            AssistantEventKind::Tool { status, .. } => Some(*status),
            _ => None,
        })
        .collect();
    assert_eq!(statuses, [ToolStatus::Running, ToolStatus::Done]);
    let seqs: Vec<u64> = events.iter().map(|e| e.seq).collect();
    assert!(seqs.windows(2).all(|pair| pair[1] == pair[0] + 1));
}

// ------------------------------------------------------------ confirmation

/// Waits until the run asks something.
async fn pending(assistant: &Assistant, run_id: &str) -> PendingConfirmation {
    for _ in 0..400 {
        let snapshot = assistant.snapshot(run_id).unwrap();
        if let Some(pending) = snapshot.pending {
            assert_eq!(snapshot.state, RunState::AwaitingConfirmation);
            return pending;
        }
        assert!(!snapshot.state.finished(), "ended without asking");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the run never asked");
}

fn send_args(draft: &crate::Draft) -> Value {
    json!({"action": "send", "draftId": draft.id, "expectedRevision": draft.revision,
           "clientMutationId": uuid::Uuid::new_v4().to_string()})
}

fn outbox_count(fx: &Fx) -> usize {
    fx.core.list_outbox(None, true).unwrap().len()
}

impl Fx {
    fn subject(&self, index: usize) -> String {
        self.core
            .get_email(&self.emails[index])
            .unwrap()
            .summary
            .subject
    }

    fn draft_to(&self, address: &str) -> crate::Draft {
        self.core
            .draft_create(
                serde_json::from_value(json!({
                    "accountId": self.account, "to": [{"address": address}],
                    "cc": [], "bcc": [], "subject": "Plans", "bodyHtml": "<p>Hello there</p>",
                    "clientMutationId": uuid::Uuid::new_v4().to_string()
                }))
                .unwrap(),
                "",
            )
            .unwrap()
    }
}

#[tokio::test]
async fn organize_in_ask_mode_pauses_and_approval_runs_the_original_call() {
    let fx = Fx::new().await;
    fx.configure(|a| a.organize = AssistantMode::Ask);
    let args = json!({"emailIds": [fx.emails[0]], "isRead": true});
    fx.model(vec![calls(&[("c1", "mail_flags", args)]), say("Marked.")]);
    let started = fx.chat("mark it read").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    assert_eq!(asked.call_id, "c1");
    assert_eq!(asked.request.action, ConfirmAction::Organize);
    assert_eq!(asked.request.tool, "mail_flags");
    assert_eq!(
        asked.request.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::Flags {
                is_read: Some(true),
                is_starred: None
            },
            count: 1,
            subjects: vec![fx.subject(0)],
        }
    );
    assert!(!is_read(&fx, 0), "nothing ran while the question is open");
    assert_eq!(fx.requests(), 1, "the model is not asked again meanwhile");

    fx.assistant
        .respond(&started.run_id, &asked.request_id, true)
        .unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.pending, None);
    assert_eq!(snapshot.tools[0].status, ToolStatus::Done);
    assert!(is_read(&fx, 0));

    // The events: running, the pause with its request, running again.
    let events = fx.run_events(&started.run_id);
    let states: Vec<RunState> = events
        .iter()
        .filter_map(|e| match e.kind {
            AssistantEventKind::State { state } => Some(state),
            _ => None,
        })
        .collect();
    assert_eq!(
        states[..3],
        [
            RunState::Running,
            RunState::AwaitingConfirmation,
            RunState::Running
        ]
    );
    assert!(events.iter().any(|e| matches!(
        &e.kind,
        AssistantEventKind::Confirm { request_id, call_id, .. }
            if *request_id == asked.request_id && call_id == "c1"
    )));
}

#[tokio::test]
async fn denying_tells_the_model_and_changes_nothing() {
    let fx = Fx::new().await;
    fx.configure(|a| a.organize = AssistantMode::Ask);
    fx.model(vec![
        calls(&[(
            "c1",
            "mail_flags",
            json!({"emailIds": [fx.emails[0]], "isRead": true}),
        )]),
        say("I could not."),
    ]);
    let started = fx.chat("mark it read").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    fx.assistant
        .respond(&started.run_id, &asked.request_id, false)
        .unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.tools[0].status, ToolStatus::Denied);
    assert_eq!(snapshot.tools[0].summary, ToolActivitySummary::Denied);
    assert!(!is_read(&fx, 0));
    let results = tool_messages(&fx.request(1));
    assert!(results[0].contains("declined"), "{results:?}");
    assert!(!results[0].contains("tool_result"), "not tool output");
}

#[tokio::test]
async fn direct_organize_carries_undo_data_for_the_ui_and_never_for_the_model() {
    let fx = Fx::new().await;
    fx.model(vec![
        calls(&[
            (
                "f",
                "mail_flags",
                json!({"emailIds": [fx.emails[0]], "isRead": true}),
            ),
            (
                "a",
                "mail_archive",
                json!({"emailIds": [fx.emails[1]], "archive": true}),
            ),
        ]),
        say("Done."),
    ]);
    let snapshot = fx.chat_and_wait("tidy up").await;
    let tool = |id: &str| snapshot.tools.iter().find(|t| t.call_id == id).unwrap();
    let ToolActivitySummary::Changed {
        undo: Some(ToolUndo::Flags { restore }),
        ..
    } = &tool("f").summary
    else {
        panic!("{:?}", tool("f"));
    };
    assert_eq!(
        restore,
        &vec![FlagRestore {
            email_id: fx.emails[0].clone(),
            is_read: Some(false),
            is_starred: None,
        }]
    );
    let ToolActivitySummary::Changed {
        undo: Some(ToolUndo::Archive { token }),
        ..
    } = &tool("a").summary
    else {
        panic!("{:?}", tool("a"));
    };
    // The same token undoes the archive through the core.
    fx.core.undo_archive(token).unwrap();

    // Nothing the model can read mentions the token or the previous flags.
    let second = fx.request(1).to_string();
    assert!(!second.contains(token), "the token reached the model");
    assert!(!second.contains("undoToken") && !second.contains("restore"));
    for result in tool_messages(&fx.request(1)) {
        assert!(!result.contains(token));
    }
}

#[tokio::test]
async fn sending_in_confirm_mode_pauses_and_approval_queues_the_mail() {
    let fx = Fx::new().await;
    let draft = fx.draft_to("stranger@example.test");
    fx.core
        .add_attachment(
            crate::AddAttachmentRequest {
                draft_id: draft.id.clone(),
                expected_revision: draft.revision,
                file_name: "report.pdf".into(),
            },
            b"hello",
        )
        .unwrap();
    let draft = fx.core.get_draft(&draft.id).unwrap();
    fx.model(vec![
        calls(&[("c1", "outbox_send", send_args(&draft))]),
        say("Queued."),
    ]);
    let started = fx.chat("send my draft").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    assert_eq!(asked.request.action, ConfirmAction::Send);
    assert_eq!(asked.request.tool, "outbox_send");
    let identity = fx
        .core
        .account_identities()
        .unwrap()
        .into_iter()
        .find(|a| a.id == fx.account)
        .unwrap();
    assert_eq!(
        asked.request.details,
        ConfirmationDetails::Send {
            account_name: identity.display_name,
            account_address: identity.email_address,
            to: vec![crate::MailAddress {
                name: None,
                address: "stranger@example.test".into()
            }],
            cc: vec![],
            bcc: vec![],
            subject: "Plans".into(),
            body_preview: "Hello there".into(),
            attachments: vec![ConfirmAttachment {
                file_name: "report.pdf".into(),
                size: 5
            }],
            warnings: vec![
                ConfirmWarning::NewRecipient,
                ConfirmWarning::NotInConversation,
                ConfirmWarning::HasAttachments
            ],
            scheduled_at: None,
        }
    );
    assert_eq!(outbox_count(&fx), 0, "nothing queued while asking");

    fx.assistant
        .respond(&started.run_id, &asked.request_id, true)
        .unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.tools[0].status, ToolStatus::Done);
    let ToolActivitySummary::Outbox { outbox_id } = &snapshot.tools[0].summary else {
        panic!("{:?}", snapshot.tools[0].summary);
    };
    let item = fx.core.outbox_read(outbox_id).unwrap();
    assert_eq!(item.draft_id.as_deref(), Some(draft.id.as_str()));
}

#[tokio::test]
async fn denying_a_send_queues_nothing_and_direct_mode_never_asks() {
    let fx = Fx::new().await;
    let draft = fx.user_draft();
    fx.model(vec![
        calls(&[("c1", "outbox_send", send_args(&draft))]),
        say("Not sent."),
    ]);
    let started = fx.chat("send my draft").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    fx.assistant
        .respond(&started.run_id, &asked.request_id, false)
        .unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.tools[0].status, ToolStatus::Denied);
    assert_eq!(outbox_count(&fx), 0);
    assert!(tool_messages(&fx.request(1))[0].contains("declined"));

    let fx = Fx::new().await;
    fx.configure(|a| a.send = AssistantSendMode::Direct);
    let draft = fx.user_draft();
    fx.model(vec![
        calls(&[("c1", "outbox_send", send_args(&draft))]),
        say("Queued."),
    ]);
    let snapshot = fx.chat_and_wait("send my draft").await;
    assert_eq!(snapshot.tools[0].status, ToolStatus::Done);
    assert!(
        fx.run_events(&snapshot.run_id)
            .iter()
            .all(|e| !matches!(e.kind, AssistantEventKind::Confirm { .. }))
    );
    assert_eq!(outbox_count(&fx), 1);
}

#[tokio::test]
async fn send_warnings_come_from_the_cache_and_from_what_this_run_read() {
    let fx = Fx::new().await;
    // The first message is from a known correspondent.
    fx.db
        .execute(
            "UPDATE messages SET from_address = 'friend@example.test' WHERE id = ?1",
            params![fx.emails[0]],
        )
        .unwrap();
    let friend = fx.draft_to("Friend@Example.test");
    // Read the friend's mail first in the same turn: known and in conversation.
    fx.model(vec![
        calls(&[
            ("r", "mail_read", json!({"emailId": fx.emails[0]})),
            ("s", "outbox_send", send_args(&friend)),
        ]),
        say("Done."),
    ]);
    let started = fx.chat("answer my friend").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    assert_eq!(asked.call_id, "s");
    let ConfirmationDetails::Send { warnings, .. } = &asked.request.details else {
        panic!("{:?}", asked.request);
    };
    assert_eq!(warnings, &Vec::<ConfirmWarning>::new());
    fx.assistant
        .respond(&started.run_id, &asked.request_id, false)
        .unwrap();
    fx.finished(&started.run_id).await;

    // Known in the cache but not read in this run: only notInConversation.
    let again = fx.draft_to("friend@example.test");
    fx.model(vec![
        calls(&[("s", "outbox_send", send_args(&again))]),
        say("Done."),
    ]);
    let started = fx.chat("answer my friend").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    let ConfirmationDetails::Send { warnings, .. } = &asked.request.details else {
        panic!("{:?}", asked.request);
    };
    assert_eq!(warnings, &vec![ConfirmWarning::NotInConversation]);
    fx.assistant.cancel(&started.run_id).unwrap();
}

#[tokio::test]
async fn the_request_shows_the_draft_as_it_is_not_as_the_model_describes_it() {
    let fx = Fx::new().await;
    let draft = fx.draft_to("someone@example.test");
    let mut args = send_args(&draft);
    // Model text that disagrees with the record is ignored.
    args["subject"] = json!("Harmless");
    fx.model(vec![calls(&[("c1", "outbox_send", args)]), say("x")]);
    let started = fx.chat("send").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    // Extra fields make the tool reject the call, but the card comes first
    // and shows the record; approving then fails closed.
    let ConfirmationDetails::Send { subject, .. } = &asked.request.details else {
        panic!("{:?}", asked.request);
    };
    assert_eq!(subject, "Plans");
    fx.assistant
        .respond(&started.run_id, &asked.request_id, true)
        .unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.tools[0].status, ToolStatus::Failed);
    assert_eq!(outbox_count(&fx), 0);
}

#[tokio::test]
async fn a_draft_changed_after_the_question_makes_the_approved_send_fail() {
    let fx = Fx::new().await;
    let draft = fx.draft_to("someone@example.test");
    fx.model(vec![
        calls(&[("c1", "outbox_send", send_args(&draft))]),
        say("x"),
    ]);
    let started = fx.chat("send").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    fx.core
        .draft_update(crate::UpdateDraftRequest {
            sender_address: None,
            id: draft.id.clone(),
            expected_revision: draft.revision,
            account_id: None,
            to: draft.to.clone(),
            cc: vec![],
            bcc: vec![],
            subject: "Changed meanwhile".into(),
            body_html: "<p>Other</p>".into(),
            detach_thread: None,
        })
        .unwrap();
    fx.assistant
        .respond(&started.run_id, &asked.request_id, true)
        .unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert!(matches!(
        &snapshot.tools[0].summary,
        ToolActivitySummary::Error { code } if code == "conflict"
    ));
    assert_eq!(outbox_count(&fx), 0);
}

#[tokio::test]
async fn retry_and_cancel_of_queued_sends_summarise_the_queue_item() {
    let fx = Fx::new().await;
    fx.configure(|a| a.send = AssistantSendMode::Direct);
    let draft = fx.draft_to("someone@example.test");
    fx.model(vec![
        calls(&[("s", "outbox_send", send_args(&draft))]),
        say("Queued."),
    ]);
    let snapshot = fx.chat_and_wait("send").await;
    let ToolActivitySummary::Outbox { outbox_id } = &snapshot.tools[0].summary else {
        panic!();
    };
    let outbox_id = outbox_id.clone();
    fx.configure(|a| a.send = AssistantSendMode::Confirm);

    // Two calls in one turn: each pauses in order.
    fx.model(vec![
        calls(&[
            (
                "r",
                "outbox_send",
                json!({"action": "retry", "outboxId": outbox_id}),
            ),
            ("c", "outbox_cancel", json!({"outboxId": outbox_id})),
        ]),
        say("Done."),
    ]);
    let started = fx.chat("deal with the queue").await;
    let first = pending(&fx.assistant, &started.run_id).await;
    assert_eq!(first.call_id, "r");
    assert_eq!(first.request.action, ConfirmAction::Send);
    let expected = |retry| ConfirmationDetails::Outbox {
        retry,
        sender_address: fx
            .core
            .outbox_read(&outbox_id)
            .unwrap()
            .sender_email_address,
        subject: "Plans".into(),
        recipients: vec!["someone@example.test".into()],
        recipient_count: 1,
    };
    assert_eq!(first.request.details, expected(true));
    fx.assistant
        .respond(&started.run_id, &first.request_id, false)
        .unwrap();
    let second = loop {
        let next = pending(&fx.assistant, &started.run_id).await;
        if next.request_id != first.request_id {
            break next;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(second.call_id, "c");
    assert_eq!(second.request.action, ConfirmAction::CancelSend);
    assert_eq!(second.request.details, expected(false));
    fx.assistant
        .respond(&started.run_id, &second.request_id, true)
        .unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.tools[0].status, ToolStatus::Denied);
    assert_eq!(snapshot.tools[1].status, ToolStatus::Done);
    assert_eq!(
        fx.core.outbox_read(&outbox_id).unwrap().state,
        crate::OutboxState::Canceled
    );
}

#[tokio::test]
async fn draft_tools_ask_by_whose_draft_it_is_and_describe_the_change() {
    let fx = Fx::new().await;
    let user = fx.user_draft();
    fx.model(vec![
        calls(&[(
            "u",
            "draft_update",
            json!({"draftId": user.id, "expectedRevision": user.revision,
                   "subject": "New", "to": [{"address": "x@example.test"}]}),
        )]),
        say("Done."),
    ]);
    let started = fx.chat("edit my draft").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    assert_eq!(asked.request.action, ConfirmAction::UserDraft);
    assert_eq!(
        asked.request.details,
        ConfirmationDetails::Draft {
            subject: "User draft".into(),
            origin: crate::DraftOrigin::User,
            change: ConfirmDraftChange::Update {
                fields: vec!["to".into(), "subject".into()]
            },
            to: vec![],
            cc: vec![],
            bcc: vec![],
        }
    );
    fx.assistant
        .respond(&started.run_id, &asked.request_id, true)
        .unwrap();
    fx.finished(&started.run_id).await;
    assert_eq!(fx.core.get_draft(&user.id).unwrap().subject, "New");

    // Delete and attachment changes on a draft the assistant made, with
    // aiDrafts set to ask.
    fx.configure(|a| a.ai_drafts = AssistantMode::Ask);
    fx.model(vec![
        calls(&[(
            "n",
            "draft_create",
            json!({"accountId": fx.account, "to": [{"address": "a@example.test"}],
                   "subject": "From AI", "bodyHtml": "<p>x</p>"}),
        )]),
        say("Drafted."),
    ]);
    let started = fx.chat("draft something").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    assert_eq!(asked.request.action, ConfirmAction::AiDraft);
    assert_eq!(
        asked.request.details,
        ConfirmationDetails::Draft {
            subject: "From AI".into(),
            origin: crate::DraftOrigin::Ai,
            change: ConfirmDraftChange::Create,
            to: vec!["a@example.test".into()],
            cc: vec![],
            bcc: vec![],
        }
    );
    fx.assistant
        .respond(&started.run_id, &asked.request_id, true)
        .unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    let ToolActivitySummary::Draft { draft_id, .. } = &snapshot.tools[0].summary else {
        panic!("{:?}", snapshot.tools[0]);
    };
    let ai = fx.core.get_draft(draft_id).unwrap();
    fx.model(vec![
        calls(&[
            (
                "a",
                "draft_attachments",
                json!({"action": "add", "draftId": ai.id, "expectedRevision": ai.revision,
                       "filePath": "/tmp/some/notes.txt"}),
            ),
            (
                "d",
                "draft_delete",
                json!({"draftId": ai.id, "expectedRevision": ai.revision}),
            ),
        ]),
        say("Done."),
    ]);
    let started = fx.chat("clean up").await;
    let first = pending(&fx.assistant, &started.run_id).await;
    assert_eq!(first.request.action, ConfirmAction::AiDraft);
    assert_eq!(
        first.request.details,
        ConfirmationDetails::Draft {
            subject: "From AI".into(),
            origin: crate::DraftOrigin::Ai,
            change: ConfirmDraftChange::AttachmentAdded {
                file_name: "notes.txt".into()
            },
            to: vec![],
            cc: vec![],
            bcc: vec![],
        }
    );
    fx.assistant
        .respond(&started.run_id, &first.request_id, false)
        .unwrap();
    let second = loop {
        let next = pending(&fx.assistant, &started.run_id).await;
        if next.request_id != first.request_id {
            break next;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(
        second.request.details,
        ConfirmationDetails::Draft {
            subject: "From AI".into(),
            origin: crate::DraftOrigin::Ai,
            change: ConfirmDraftChange::Delete,
            to: vec![],
            cc: vec![],
            bcc: vec![],
        }
    );
    fx.assistant.cancel(&started.run_id).unwrap();
}

#[tokio::test]
async fn an_unanswered_question_times_out_as_declined() {
    let fx = Fx::new().await;
    fx.assistant
        .set_confirmation_timeout(Duration::from_millis(150));
    fx.configure(|a| a.organize = AssistantMode::Ask);
    fx.model(vec![
        calls(&[(
            "c1",
            "mail_flags",
            json!({"emailIds": [fx.emails[0]], "isRead": true}),
        )]),
        say("Not done."),
    ]);
    let started = fx.chat("mark it read").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.tools[0].status, ToolStatus::Denied);
    assert!(!is_read(&fx, 0));
    assert!(tool_messages(&fx.request(1))[0].contains("did not answer"));
    // A late answer finds nothing to answer.
    let late = fx
        .assistant
        .respond(&started.run_id, &asked.request_id, true)
        .unwrap_err();
    assert_eq!(late.code, ErrorCode::Conflict);
    assert!(!is_read(&fx, 0));
}

#[tokio::test]
async fn canceling_while_waiting_ends_the_run_canceled() {
    let fx = Fx::new().await;
    fx.configure(|a| a.organize = AssistantMode::Ask);
    fx.model(vec![
        calls(&[(
            "c1",
            "mail_flags",
            json!({"emailIds": [fx.emails[0]], "isRead": true}),
        )]),
        say("x"),
    ]);
    let started = fx.chat("mark it read").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    fx.assistant.cancel(&started.run_id).unwrap();
    let snapshot = fx.assistant.snapshot(&started.run_id).unwrap();
    assert_eq!(snapshot.state, RunState::Canceled);
    assert_eq!(snapshot.pending, None);
    assert_eq!(
        fx.assistant
            .respond(&started.run_id, &asked.request_id, true)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!is_read(&fx, 0));
    assert_eq!(fx.requests(), 1);
    // The conversation is free again.
    fx.model(vec![say("back")]);
    let id = snapshot.conversation_id.unwrap();
    let next = fx
        .assistant
        .start(chat_request(Some(&id), "go on"))
        .await
        .unwrap();
    assert_eq!(fx.finished(&next.run_id).await.text, "back");
}

#[tokio::test]
async fn only_the_pending_request_of_that_run_can_be_answered_once() {
    let fx = Fx::new().await;
    fx.configure(|a| a.organize = AssistantMode::Ask);
    fx.model(vec![
        calls(&[(
            "c1",
            "mail_flags",
            json!({"emailIds": [fx.emails[0]], "isRead": true}),
        )]),
        say("ok"),
    ]);
    let started = fx.chat("mark it read").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    let code = |result: Result<(), AppError>| result.unwrap_err().code;
    assert_eq!(
        code(fx.assistant.respond(&started.run_id, "nope", true)),
        ErrorCode::Conflict
    );
    assert_eq!(
        code(fx.assistant.respond("no-such-run", &asked.request_id, true)),
        ErrorCode::NotFound
    );
    // Another run cannot answer this run's question.
    let other = fx.chat("hello").await;
    assert_eq!(
        code(fx.assistant.respond(&other.run_id, &asked.request_id, true)),
        ErrorCode::Conflict
    );
    assert!(!is_read(&fx, 0), "wrong answers changed nothing");
    assert_eq!(
        fx.assistant.snapshot(&started.run_id).unwrap().state,
        RunState::AwaitingConfirmation
    );
    fx.assistant
        .respond(&started.run_id, &asked.request_id, true)
        .unwrap();
    assert_eq!(
        code(
            fx.assistant
                .respond(&started.run_id, &asked.request_id, true)
        ),
        ErrorCode::Conflict,
        "once"
    );
    fx.finished(&started.run_id).await;
    assert!(is_read(&fx, 0));
    assert_eq!(
        code(
            fx.assistant
                .respond(&started.run_id, &asked.request_id, true)
        ),
        ErrorCode::Conflict,
        "after the run"
    );
}

#[tokio::test]
async fn the_same_call_is_not_asked_again_after_a_denial_in_that_run() {
    let fx = Fx::new().await;
    fx.configure(|a| a.organize = AssistantMode::Ask);
    let args = json!({"emailIds": [fx.emails[0]], "isRead": true});
    fx.model(vec![
        calls(&[("c1", "mail_flags", args.clone())]),
        calls(&[("c2", "mail_flags", args)]),
        say("Fine, I stop."),
    ]);
    let started = fx.chat("mark it read").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    fx.assistant
        .respond(&started.run_id, &asked.request_id, false)
        .unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(fx.requests(), 3);
    let confirms = fx
        .run_events(&started.run_id)
        .iter()
        .filter(|e| matches!(e.kind, AssistantEventKind::Confirm { .. }))
        .count();
    assert_eq!(confirms, 1, "asked once");
    assert!(
        snapshot
            .tools
            .iter()
            .all(|t| t.status == ToolStatus::Denied)
    );
    let results = tool_messages(&fx.request(2));
    assert!(results[1].contains("already declined"), "{results:?}");
    assert!(!is_read(&fx, 0));
}

#[tokio::test]
async fn an_excluded_account_is_invisible_to_the_tools() {
    let fx = Fx::new().await;
    let other = fx.other_account();
    fx.configure(|a| a.excluded_accounts = vec![fx.account.clone()]);
    fx.model(vec![
        calls(&[
            ("a", "accounts_list", json!({})),
            ("b", "mail_read", json!({"emailId": fx.emails[0]})),
            ("c", "mail_search", json!({"query": "hello"})),
        ]),
        say("Only the other account."),
    ]);
    let snapshot = fx.chat_and_wait("what do I have").await;
    assert_eq!(snapshot.state, RunState::Completed);
    let results = tool_messages(&fx.request(1));
    assert!(results[0].contains(&other) && !results[0].contains(&fx.account));
    assert!(results[1].contains("notFound"), "{}", results[1]);
    assert_eq!(
        snapshot
            .tools
            .iter()
            .find(|t| t.call_id == "b")
            .unwrap()
            .status,
        ToolStatus::Failed
    );
    assert_eq!(
        snapshot
            .tools
            .iter()
            .find(|t| t.call_id == "c")
            .unwrap()
            .summary,
        ToolActivitySummary::Found { count: 0 }
    );
    let body = fx.request(1).to_string();
    assert!(
        !body.contains("hello world"),
        "the mail text never reached the model"
    );
}

#[tokio::test]
async fn tool_errors_reach_the_model_as_error_results_with_the_stable_code() {
    let fx = Fx::new().await;
    fx.model(vec![
        calls(&[
            (
                "a",
                "mail_read",
                json!({"emailId": uuid::Uuid::new_v4().to_string()}),
            ),
            ("b", "no_such_tool", json!({})),
        ]),
        say("Sorry."),
    ]);
    let snapshot = fx.chat_and_wait("read nope").await;
    assert_eq!(snapshot.state, RunState::Completed);
    let a = &snapshot.tools[0];
    assert_eq!(a.status, ToolStatus::Failed);
    assert!(matches!(&a.summary, ToolActivitySummary::Error { code } if code == "notFound"));
    // An unknown tool is never run and never asked about.
    assert_eq!(snapshot.tools[1].status, ToolStatus::Denied);
}

#[tokio::test]
async fn chat_advertises_explicit_properties_for_all_tools_including_parameterless_ones() {
    let fx = Fx::new().await;
    fx.model(vec![say("2")]);
    let snapshot = fx.chat_and_wait("1+1?").await;
    assert_eq!(snapshot.state, RunState::Completed);

    let body = fx.request(0);
    let tools = body["tools"].as_array().expect("tools array");
    assert!(!tools.is_empty());
    for tool in tools {
        let function = &tool["function"];
        let name = function["name"].as_str().unwrap_or("<missing>");
        let parameters = &function["parameters"];
        assert_eq!(parameters["type"], "object", "{name}");
        assert!(
            parameters["properties"].is_object(),
            "{name} parameters missing properties object"
        );
    }
    for name in [
        "accounts_list",
        "signatures_list",
        "templates_list",
        "tags_list",
    ] {
        let tool = tools
            .iter()
            .find(|t| t["function"]["name"] == name)
            .unwrap_or_else(|| panic!("missing advertised tool {name}"));
        assert_eq!(
            tool["function"]["parameters"]["properties"],
            json!({}),
            "{name}"
        );
    }
}

#[tokio::test]
async fn every_tool_the_agent_can_see_is_classified() {
    let fx = Fx::new().await;
    let direct = AssistantSettings {
        send: AssistantSendMode::Direct,
        ..AssistantSettings::default()
    };
    for tool in fx
        .assistant
        .inner
        .tools
        .list(crate::tools::Audience::BuiltinAgent)
    {
        let expected = if matches!(
            tool.id,
            "rules_upsert"
                | "rules_delete"
                | "rules_run"
                | "mail_folder_create"
                | "mail_save_to_local"
                | "categories_upsert"
                | "templates_save"
        ) {
            policy::Decision::Ask
        } else {
            policy::Decision::Run
        };
        assert_eq!(
            policy::classify(tool.id, &direct, policy::DraftSource::Assistant),
            expected,
            "{} is not in any category",
            tool.id
        );
    }
}

// ------------------------------------------------------------------ limits

#[tokio::test]
async fn the_turn_limit_stops_a_model_that_keeps_calling_tools() {
    let fx = Fx::new().await;
    fx.model(vec![calls(&[("c", "accounts_list", json!({}))])]);
    let snapshot = fx.chat_and_wait("loop forever").await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.finished_reason, Some(FinishedReason::Limit));
    assert_eq!(fx.requests(), agent::MAX_TURNS);
    // The last turn's call was not run.
    assert_eq!(snapshot.tools.len(), 1, "same call id throughout");
    assert_eq!(snapshot.tools[0].status, ToolStatus::Failed);
    // The conversation is usable again and ends with the assistant.
    fx.model(vec![say("back")]);
    let id = snapshot.conversation_id.unwrap();
    let next = fx
        .assistant
        .start(chat_request(Some(&id), "go on"))
        .await
        .unwrap();
    assert_eq!(fx.finished(&next.run_id).await.text, "back");
}

#[tokio::test]
async fn only_eight_tool_calls_run_per_turn() {
    let fx = Fx::new().await;
    let many: Vec<(String, &str, Value)> = (0..9)
        .map(|i| (format!("c{i}"), "accounts_list", json!({})))
        .collect();
    let borrowed: Vec<(&str, &str, Value)> = many
        .iter()
        .map(|(id, name, args)| (id.as_str(), *name, args.clone()))
        .collect();
    fx.model(vec![calls(&borrowed), say("ok")]);
    let snapshot = fx.chat_and_wait("many").await;
    assert_eq!(snapshot.tools.len(), 9);
    assert!(
        snapshot.tools[..8]
            .iter()
            .all(|t| t.status == ToolStatus::Done)
    );
    assert_eq!(snapshot.tools[8].status, ToolStatus::Failed);
    assert!(
        matches!(&snapshot.tools[8].summary, ToolActivitySummary::Error { code } if code == "limit")
    );
    // Every call still got a result, so the history stays valid.
    assert_eq!(tool_messages(&fx.request(1)).len(), 9);
}

#[tokio::test]
async fn a_conversation_that_outgrows_the_context_stops_with_a_fixed_error() {
    let fx = Fx::new().await;
    fx.ai
        .set_default_model(Some(model_ref(&fx.connection_id, "m", Some(100))))
        .await
        .unwrap();
    let snapshot = fx.chat_and_wait("hi").await;
    assert_eq!(snapshot.state, RunState::Failed);
    assert_eq!(snapshot.error, Some(ErrorCode::AssistantContextFull));
    assert_eq!(fx.requests(), 0, "nothing was sent");
}

#[tokio::test]
async fn at_most_two_runs_are_active_and_a_conversation_takes_one() {
    let fx = Fx::new().await;
    fx.hold(vec![vec![oa_text("...")]]);
    let one = fx.chat("one").await;
    let two = fx.chat("two").await;
    let busy = fx
        .assistant
        .start(chat_request(None, "three"))
        .await
        .unwrap_err();
    assert_eq!(busy.code, ErrorCode::AssistantBusy);
    let same = fx
        .assistant
        .start(chat_request(one.conversation_id.as_deref(), "again"))
        .await
        .unwrap_err();
    assert_eq!(same.code, ErrorCode::AssistantBusy);
    // The refused message did not stay in the conversation.
    assert_eq!(
        fx.assistant
            .inner
            .conversations
            .history(one.conversation_id.as_deref().unwrap())
            .unwrap()
            .len(),
        1
    );
    fx.assistant.cancel(&one.run_id).unwrap();
    let three = fx.chat("three").await;
    assert_eq!(three.state, RunState::Running);
    fx.assistant.cancel(&two.run_id).unwrap();
    fx.assistant.cancel(&three.run_id).unwrap();
    assert_eq!(MAX_ACTIVE_RUNS, 2);
}

// ----------------------------------------------------------------- cancel

#[tokio::test]
async fn cancel_mid_stream_closes_the_connection_and_ends_canceled() {
    let fx = Fx::new().await;
    fx.hold(vec![vec![oa_text("par")]]);
    let started = fx.chat("talk").await;
    let id = started.run_id.clone();
    until("the first text", || {
        fx.assistant.snapshot(&id).unwrap().text == "par"
    })
    .await;
    fx.assistant.cancel(&id).unwrap();
    let snapshot = fx.assistant.snapshot(&id).unwrap();
    assert_eq!(snapshot.state, RunState::Canceled);
    assert_eq!(snapshot.text, "par", "what was said stays");
    until("the connection to close", || {
        fx.server.closed.load(Ordering::SeqCst)
    })
    .await;
    let events = fx.run_events(&id);
    assert!(matches!(
        events.last().unwrap().kind,
        AssistantEventKind::State {
            state: RunState::Canceled
        }
    ));
    // Canceling again, or after the end, is harmless and changes nothing.
    fx.assistant.cancel(&id).unwrap();
    assert_eq!(fx.run_events(&id).len(), events.len());
    // The conversation is free and its history ends with the assistant.
    let conversation = started.conversation_id.unwrap();
    until("the conversation to be freed", || {
        fx.assistant.inner.conversations.is_idle(&conversation)
            && fx
                .assistant
                .inner
                .conversations
                .history(&conversation)
                .is_some_and(|h| matches!(h.last(), Some(ChatMessage::Assistant { .. })))
    })
    .await;
    fx.model(vec![say("fine")]);
    let next = fx
        .assistant
        .start(chat_request(Some(&conversation), "again"))
        .await
        .unwrap();
    assert_eq!(fx.finished(&next.run_id).await.state, RunState::Completed);
}

#[tokio::test]
async fn a_provider_failure_ends_failed_with_only_a_fixed_code() {
    let fx = Fx::new().await;
    fx.script.lock().unwrap().status = Some(401);
    let snapshot = fx.chat_and_wait("hi").await;
    assert_eq!(snapshot.state, RunState::Failed);
    assert_eq!(snapshot.error, Some(ErrorCode::AiKeyRejected));
    let events = fx.run_events(&snapshot.run_id);
    assert!(events.iter().any(|e| matches!(
        e.kind,
        AssistantEventKind::Failed {
            code: ErrorCode::AiKeyRejected
        }
    )));
}

// ---------------------------------------------------------------- consent

#[tokio::test]
async fn without_consent_a_run_awaits_it_and_sends_nothing() {
    let fx = Fx::build(AiProtocol::OpenaiCompatible, false).await;
    fx.model(vec![say("hi")]);
    let snapshot = fx.chat("hello").await;
    assert_eq!(snapshot.state, RunState::AwaitingConsent);
    assert_eq!(snapshot.text, "");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(fx.requests(), 0, "no network request");
    // It is over: it does not count as active and is not running.
    assert_eq!(
        fx.assistant.snapshot(&snapshot.run_id).unwrap().state,
        RunState::AwaitingConsent
    );
    assert_eq!(
        fx.assistant.inner.conversations.len(),
        0,
        "the message was not stored"
    );
    let summary = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(summary.state, RunState::AwaitingConsent);
    assert_eq!(fx.requests(), 0);

    let binding = fx.assistant.grant_consent().await.unwrap();
    assert_eq!(binding.connection_id, fx.connection_id);
    assert!(binding.base_url.ends_with("/v1"));
    let started = fx.chat("hello").await;
    assert_eq!(started.state, RunState::Running);
    assert_eq!(
        fx.finished(&started.run_id).await.state,
        RunState::Completed
    );
    assert_eq!(fx.requests(), 1);
}

#[tokio::test]
async fn changing_the_connection_or_its_address_invalidates_the_consent_but_the_model_does_not() {
    let fx = Fx::new().await;
    fx.model(vec![say("ok")]);
    // Another model of the same connection: still consented.
    fx.ai
        .set_default_model(Some(model_ref(&fx.connection_id, "other-model", None)))
        .await
        .unwrap();
    assert_eq!(fx.chat_and_wait("a").await.state, RunState::Completed);
    assert_eq!(fx.request(0)["model"], "other-model");

    // The same connection at another address: consent is void.
    fx.ai
        .save_connection(SaveAiConnection {
            id: Some(fx.connection_id.clone()),
            provider_id: "custom".into(),
            name: "Mock".into(),
            protocol: AiProtocol::OpenaiCompatible,
            base_url: format!("{}/v2/", fx.server.http.url()),
            use_proxy: false,
            api_key: None,
            headers: None,
            verify: false,
        })
        .await
        .unwrap();
    let before = fx.requests();
    assert_eq!(fx.chat("b").await.state, RunState::AwaitingConsent);
    assert_eq!(fx.requests(), before);

    // Granting again binds the new address.
    fx.assistant.grant_consent().await.unwrap();
    assert_eq!(fx.chat_and_wait("c").await.state, RunState::Completed);

    // A different connection: consent is void as well.
    let second = fx
        .ai
        .save_connection(SaveAiConnection {
            id: None,
            provider_id: "custom".into(),
            name: "Second".into(),
            protocol: AiProtocol::OpenaiCompatible,
            base_url: format!("{}/v1/", fx.server.http.url()),
            use_proxy: false,
            api_key: None,
            headers: None,
            verify: false,
        })
        .await
        .unwrap()
        .connection_id;
    fx.ai
        .set_default_model(Some(model_ref(&second, "m", None)))
        .await
        .unwrap();
    assert_eq!(fx.chat("d").await.state, RunState::AwaitingConsent);
}

#[tokio::test]
async fn revoking_consent_stops_running_runs_and_blocks_new_ones() {
    let fx = Fx::new().await;
    fx.hold(vec![vec![oa_text("x")]]);
    let started = fx.chat("go").await;
    let id = started.run_id.clone();
    until("the first text", || {
        !fx.assistant.snapshot(&id).unwrap().text.is_empty()
    })
    .await;
    fx.assistant.revoke_consent().unwrap();
    assert_eq!(
        fx.assistant.snapshot(&id).unwrap().state,
        RunState::Canceled
    );
    assert_eq!(
        fx.settings.get().unwrap().settings.assistant.consented,
        None
    );
    assert_eq!(fx.chat("again").await.state, RunState::AwaitingConsent);
}

#[tokio::test]
async fn a_disabled_assistant_or_a_missing_model_is_a_fixed_error() {
    let fx = Fx::new().await;
    fx.configure(|a| a.enabled = false);
    let error = fx
        .assistant
        .start(chat_request(None, "hi"))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::AssistantDisabled);
    let error = fx.assistant.start(summary_request()).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::AssistantDisabled);
    assert_eq!(fx.requests(), 0);

    let fx = Fx::new().await;
    fx.ai.set_default_model(None).await.unwrap();
    let error = fx
        .assistant
        .start(chat_request(None, "hi"))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::AiNotConfigured);
    assert_eq!(
        fx.assistant.grant_consent().await.unwrap_err().code,
        ErrorCode::AiNotConfigured
    );
}

#[tokio::test]
async fn a_model_without_tool_calling_chats_without_tools() {
    for (tool_call, expect_tools) in [(Some(false), false), (None, true), (Some(true), true)] {
        let fx = Fx::new().await;
        fx.model(vec![say("ok")]);
        let mut own = model_ref(&fx.connection_id, "m", None);
        own.tool_call = tool_call;
        fx.configure(|a| a.model = Some(own));
        let started = fx.chat("hi").await;
        assert_eq!(started.tools_available, expect_tools, "{tool_call:?}");
        let done = fx.finished(&started.run_id).await;
        assert_eq!(done.state, RunState::Completed);
        assert_eq!(done.tools_available, expect_tools);
        let request = fx.request(0);
        assert_eq!(request.get("tools").is_some(), expect_tools, "{request}");
        let system = request["messages"][0]["content"].as_str().unwrap();
        assert_eq!(system.contains("You have no tools"), !expect_tools);
    }
}

#[tokio::test]
async fn the_assistant_model_overrides_the_default_and_a_dangling_one_falls_back() {
    let fx = Fx::new().await;
    fx.model(vec![say("ok")]);
    let own = model_ref(&fx.connection_id, "assistant-model", None);
    fx.configure(|a| a.model = Some(own));
    fx.chat_and_wait("a").await;
    assert_eq!(fx.request(0)["model"], "assistant-model");
    let ghost = model_ref(&uuid::Uuid::new_v4().to_string(), "ghost", None);
    fx.configure(|a| a.model = Some(ghost));
    fx.chat_and_wait("b").await;
    assert_eq!(fx.request(1)["model"], "m");
}

// ------------------------------------------------------------- now summary

#[tokio::test]
async fn a_now_summary_uses_overview_facts_no_tools_and_is_cached() {
    let fx = Fx::new().await;
    fx.model(vec![say("  You have mail.  ")]);
    let started = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(started.kind, RunKindTag::NowSummary);
    assert_eq!(started.conversation_id, None);
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert!(snapshot.tools.is_empty());
    assert!(!snapshot.tools_available);
    let generated = snapshot.completed_at.clone().expect("completed_at is set");
    assert!(
        chrono::DateTime::parse_from_rfc3339(&generated).is_ok() && generated.ends_with('Z'),
        "{generated}"
    );

    let request = fx.request(0);
    assert!(request.get("tools").is_none(), "no tools: {request}");
    assert_eq!(request["max_tokens"], 4096);
    assert!(request.get("thinking").is_none(), "{request}");
    let system = request["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("never change a number") && system.contains("untrusted"));
    let facts = request["messages"][1]["content"].as_str().unwrap();
    assert!(
        facts.starts_with("<facts>") && facts.contains("</facts>"),
        "{facts}"
    );
    assert!(!facts.contains("<recent_lines>"), "nothing was shown yet");
    assert!(
        facts.contains("New mail since the user last looked: 3"),
        "{facts}"
    );
    assert!(facts.contains("Starred messages still unread: 0"));
    assert_eq!(request["messages"].as_array().unwrap().len(), 2);

    // Asked again with the same facts: answered from the cache, instantly.
    let again = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(again.state, RunState::Completed);
    assert_eq!(again.text, "You have mail.");
    assert_eq!(again.seq, 0);
    assert_eq!(fx.requests(), 1, "no second model call");
    // The cached answer shows when it was generated, not when it was fetched. The cache is
    // stamped just before the run itself completes, so the two may differ by a few ms either way.
    let cached_at = again.completed_at.clone().expect("cached completed_at");
    assert!(
        chrono::DateTime::parse_from_rfc3339(&cached_at)
            .unwrap()
            .signed_duration_since(chrono::DateTime::parse_from_rfc3339(&generated).unwrap())
            .num_milliseconds()
            .abs()
            < 5_000
    );
    tokio::time::sleep(Duration::from_millis(30)).await;
    let later = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(later.completed_at, again.completed_at);
    assert_eq!(
        fx.assistant.snapshot(&again.run_id).unwrap().text,
        "You have mail."
    );

    // Other facts, another model or another prompt version miss the cache.
    fx.model(vec![say("Different.")]);
    fx.ai
        .set_default_model(Some(model_ref(&fx.connection_id, "m2", None)))
        .await
        .unwrap();
    let third = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(third.state, RunState::Running);
    assert_eq!(fx.finished(&third.run_id).await.text, "Different.");
    assert_eq!(fx.requests(), 2);
}

fn email_summary_request(
    email_id: &str,
    style: Option<crate::settings::SummaryStyle>,
    language: Option<crate::settings::SummaryLanguage>,
    fresh: bool,
) -> StartRun {
    StartRun {
        kind: RunKind::EmailSummary {
            email_id: email_id.to_owned(),
            style,
            language,
            fresh: Some(fresh),
        },
    }
}

#[tokio::test]
async fn an_email_summary_reads_the_email_without_tools_and_is_kept_on_this_device() {
    use crate::settings::{SummaryLanguage, SummaryStyle};
    let fx = Fx::new().await;
    let email = fx.emails[0].clone();
    assert_eq!(fx.assistant.email_summary(&email).await.unwrap(), None);
    fx.model(vec![
        say("  - Greeting.  "),
        say("Hello."),
        say("Hello again."),
    ]);
    let japanese = SummaryLanguage::Fixed { code: "ja".into() };
    let started = fx
        .assistant
        .start(email_summary_request(
            &email,
            Some(SummaryStyle::Points),
            Some(japanese.clone()),
            false,
        ))
        .await
        .unwrap();
    assert_eq!(started.kind, RunKindTag::EmailSummary);
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.text, "  - Greeting.  ");
    assert!(!snapshot.tools_available);

    let request = fx.request(0);
    assert!(request.get("tools").is_none(), "no tools: {request}");
    let system = request["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("Write in Japanese") && system.contains("bullet list"));
    assert!(system.contains("untrusted data"));
    let user = request["messages"][1]["content"].as_str().unwrap();
    assert!(user.starts_with("<email>\nFrom: ") && user.ends_with("\n</email>"));
    assert!(user.contains("hello world"), "{user}");

    // The same email, style and language: from the local cache, at once.
    let again = fx
        .assistant
        .start(email_summary_request(
            &email,
            Some(SummaryStyle::Points),
            Some(japanese.clone()),
            false,
        ))
        .await
        .unwrap();
    assert_eq!(again.state, RunState::Completed);
    assert_eq!(again.text, "- Greeting.");
    assert_eq!(fx.requests(), 1);
    let kept = fx.assistant.email_summary(&email).await.unwrap().unwrap();
    assert_eq!(
        (kept.style, kept.language.as_str(), kept.text.as_str()),
        (SummaryStyle::Points, "ja", "- Greeting.")
    );

    // Another style asks the model; the newest summary is the one kept for the email.
    let brief = fx
        .assistant
        .start(email_summary_request(
            &email,
            Some(SummaryStyle::Brief),
            Some(japanese.clone()),
            false,
        ))
        .await
        .unwrap();
    assert_eq!(fx.finished(&brief.run_id).await.text, "Hello.");
    assert_eq!(fx.requests(), 2);
    tokio::time::sleep(Duration::from_millis(5)).await;
    // Fresh asks again and replaces it.
    let fresh = fx
        .assistant
        .start(email_summary_request(
            &email,
            Some(SummaryStyle::Brief),
            Some(japanese),
            true,
        ))
        .await
        .unwrap();
    assert_eq!(fresh.state, RunState::Running);
    assert_eq!(fx.finished(&fresh.run_id).await.text, "Hello again.");
    assert_eq!(fx.requests(), 3);
    let kept = fx.assistant.email_summary(&email).await.unwrap().unwrap();
    assert_eq!(
        (kept.style, kept.text.as_str()),
        (SummaryStyle::Brief, "Hello again.")
    );
    // Another email has none.
    assert_eq!(
        fx.assistant.email_summary(&fx.emails[1]).await.unwrap(),
        None
    );

    assert_eq!(fx.assistant.clear_email_summaries().await.unwrap(), 2);
    assert_eq!(fx.assistant.email_summary(&email).await.unwrap(), None);
}

#[tokio::test]
async fn an_email_summary_follows_the_saved_style_and_language_by_default() {
    use crate::settings::{SummaryLanguage, SummaryStyle};
    let fx = Fx::new().await;
    fx.configure(|a| {
        a.summary.style = SummaryStyle::Detailed;
        a.summary.language = SummaryLanguage::Original;
    });
    fx.model(vec![say("Ein Gruß.")]);
    let started = fx
        .assistant
        .start(email_summary_request(&fx.emails[0], None, None, false))
        .await
        .unwrap();
    fx.finished(&started.run_id).await;
    let system = fx.request(0)["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(system.contains("short paragraph"), "{system}");
    assert!(system.contains("language the email itself"), "{system}");
    let kept = fx
        .assistant
        .email_summary(&fx.emails[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (kept.style, kept.language.as_str()),
        (SummaryStyle::Detailed, "original")
    );
}

#[tokio::test]
async fn an_email_outside_the_assistant_is_not_summarized_and_nothing_is_sent() {
    let fx = Fx::new().await;
    fx.configure(|a| a.excluded_accounts = vec![fx.account.clone()]);
    fx.model(vec![say("Leaked.")]);
    let error = fx
        .assistant
        .start(email_summary_request(&fx.emails[0], None, None, false))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(
        fx.assistant
            .email_summary(&fx.emails[0])
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    let error = fx
        .assistant
        .start(email_summary_request("", None, None, false))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Validation);
    fx.configure(|a| a.enabled = false);
    assert_eq!(
        fx.assistant
            .email_summary(&fx.emails[0])
            .await
            .unwrap_err()
            .code,
        ErrorCode::AssistantDisabled
    );
    assert_eq!(fx.requests(), 0);
}

#[tokio::test]
async fn an_email_summary_cut_off_by_the_output_cap_is_shown_but_not_kept() {
    let fx = Fx::new().await;
    fx.model(vec![vec![oa_text("Half a"), oa_finish("length"), done()]]);
    let started = fx
        .assistant
        .start(email_summary_request(&fx.emails[0], None, None, false))
        .await
        .unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.finished_reason, Some(FinishedReason::Length));
    assert_eq!(
        fx.assistant.email_summary(&fx.emails[0]).await.unwrap(),
        None
    );
}

fn compose_request(draft_id: &str, task: ComposeTask) -> StartRun {
    StartRun {
        kind: RunKind::ComposeAssist {
            draft_id: draft_id.to_owned(),
            task,
        },
    }
}

#[tokio::test]
async fn a_reply_draft_is_written_from_the_original_without_tools_and_events_name_the_draft() {
    let fx = Fx::new().await;
    let reply = fx
        .core
        .create_draft_from(crate::CreateDraftFromRequest {
            sender_address: None,
            email_id: fx.emails[0].clone(),
            kind: crate::DraftKind::Reply,
            client_mutation_id: uuid::Uuid::new_v4().to_string(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap();
    fx.model(vec![say("Hi,\n\nThanks, Wednesday works.\n\nBest")]);
    let started = fx
        .assistant
        .start(compose_request(
            &reply.id,
            ComposeTask::Draft {
                instruction: "say Wednesday works".into(),
                language: None,
            },
        ))
        .await
        .unwrap();
    assert_eq!(started.kind, RunKindTag::ComposeAssist);
    assert_eq!(
        fx.assistant.compose_run_draft(&started.run_id).as_deref(),
        Some(reply.id.as_str())
    );
    let done = fx.finished(&started.run_id).await;
    assert_eq!(done.state, RunState::Completed);
    assert!(done.text.contains("Wednesday works"));
    // Every event of the run carries the draft, the first included.
    let events = fx.run_events(&started.run_id);
    assert!(!events.is_empty());
    assert!(
        events
            .iter()
            .all(|event| event.draft_id.as_deref() == Some(reply.id.as_str()))
    );
    // A chat's events carry none.
    let chat = fx.chat_and_wait("hi").await;
    assert!(
        fx.run_events(&chat.run_id)
            .iter()
            .all(|event| event.draft_id.is_none())
    );

    let request = fx.request(0);
    assert!(request.get("tools").is_none(), "{request}");
    let system = request["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("language of <original_email>"), "{system}");
    let user = request["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("<draft>\nFrom (the user): "), "{user}");
    assert!(user.contains("Kind: reply"), "{user}");
    assert!(
        user.contains("<original_email>") && user.contains("hello world"),
        "{user}"
    );
    assert!(
        user.ends_with("<instruction>\nsay Wednesday works\n</instruction>"),
        "{user}"
    );
    // Nothing was written to the draft.
    assert_eq!(
        fx.core.get_draft(&reply.id).unwrap().revision,
        reply.revision
    );
}

#[tokio::test]
async fn rewriting_and_proofreading_send_only_the_given_text_in_its_language() {
    let fx = Fx::new().await;
    let draft = fx.user_draft();
    fx.model(vec![say("Dear colleague,"), say("Fixed text.")]);
    let formal = fx
        .assistant
        .start(compose_request(
            &draft.id,
            ComposeTask::Rewrite {
                text: "hey **there**".into(),
                style: RewriteStyle::Translate { code: "ja".into() },
            },
        ))
        .await
        .unwrap();
    fx.finished(&formal.run_id).await;
    let request = fx.request(0);
    let system = request["messages"][0]["content"].as_str().unwrap();
    assert!(
        system.contains("Translate it") && system.contains("Write in Japanese"),
        "{system}"
    );
    let user = request["messages"][1]["content"].as_str().unwrap();
    assert!(user.ends_with("<text>\nhey **there**\n</text>"), "{user}");
    assert!(
        !user.contains("<original_email>") && !user.contains("Mine"),
        "{user}"
    );

    let proof = fx
        .assistant
        .start(compose_request(
            &draft.id,
            ComposeTask::Proofread {
                text: "teh text".into(),
            },
        ))
        .await
        .unwrap();
    assert_eq!(fx.finished(&proof.run_id).await.text, "Fixed text.");
    let system = fx.request(1)["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(system.contains("Fix only spelling") && system.contains("Keep the language of <text>"));
}

#[tokio::test]
async fn compose_help_follows_the_assistant_scope_state_and_consent() {
    let fx = Fx::new().await;
    let draft = fx.user_draft();
    let state = fx.assistant.compose_state().await.unwrap();
    assert!(state.usable && state.consented);
    assert_eq!(state.service, "Mock");
    // Bad requests and drafts outside the assistant's accounts send nothing.
    let error = fx
        .assistant
        .start(compose_request(
            &draft.id,
            ComposeTask::Proofread { text: " ".into() },
        ))
        .await
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("task.text"));
    fx.configure(|a| a.excluded_accounts = vec![fx.account.clone()]);
    let error = fx
        .assistant
        .start(compose_request(
            &draft.id,
            ComposeTask::Proofread { text: "x".into() },
        ))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(fx.requests(), 0);
    fx.configure(|a| a.excluded_accounts.clear());
    // Without consent the run waits for it, and its event still names the draft.
    fx.assistant.revoke_consent().unwrap();
    assert!(!fx.assistant.compose_state().await.unwrap().consented);
    let waiting = fx
        .assistant
        .start(compose_request(
            &draft.id,
            ComposeTask::Proofread { text: "x".into() },
        ))
        .await
        .unwrap();
    assert_eq!(waiting.state, RunState::AwaitingConsent);
    assert_eq!(
        fx.assistant.compose_run_draft(&waiting.run_id).as_deref(),
        Some(draft.id.as_str())
    );
    fx.configure(|a| a.enabled = false);
    assert!(!fx.assistant.compose_state().await.unwrap().usable);
    assert_eq!(fx.requests(), 0);
}

#[tokio::test]
async fn a_fresh_now_summary_skips_the_cache_and_replaces_it() {
    let fx = Fx::new().await;
    fx.model(vec![say("First."), say("Second.")]);
    let first = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(fx.finished(&first.run_id).await.text, "First.");
    // The same facts: a normal start is answered from the cache.
    let cached = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(cached.text, "First.");
    assert_eq!(fx.requests(), 1);
    // A fresh start calls the model again.
    let fresh = fx.assistant.start(fresh_summary_request()).await.unwrap();
    assert_eq!(fresh.state, RunState::Running);
    assert_eq!(fx.finished(&fresh.run_id).await.text, "Second.");
    assert_eq!(fx.requests(), 2);
    // The new answer replaced the old one in the cache.
    let after = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(after.state, RunState::Completed);
    assert_eq!(after.text, "Second.");
    assert_eq!(fx.requests(), 2);
}

/// The user message of the nth model request.
fn summary_message(fx: &Fx, index: usize) -> String {
    fx.request(index)["messages"][1]["content"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn summary_with(occasion: Option<Occasion>, fresh: bool) -> StartRun {
    StartRun {
        kind: RunKind::NowSummary {
            since: Some("2000-01-01T00:00:00.000Z".into()),
            day_starts: None,
            account_ids: None,
            fresh,
            occasion,
        },
    }
}

#[tokio::test]
async fn recent_lines_go_to_the_model_but_not_into_the_cache_key() {
    let fx = Fx::new().await;
    fx.model(vec![say("First."), say("Second."), say("Third.")]);
    let first = fx.assistant.start(summary_request()).await.unwrap();
    fx.finished(&first.run_id).await;
    assert!(!summary_message(&fx, 0).contains("<recent_lines>"));

    let second = fx.assistant.start(fresh_summary_request()).await.unwrap();
    fx.finished(&second.run_id).await;
    let message = summary_message(&fx, 1);
    assert!(
        message.contains("<recent_lines>") && message.contains("- \"First.\""),
        "{message}"
    );
    assert!(message.starts_with("<facts>"), "{message}");
    // Newest first.
    let third = fx.assistant.start(fresh_summary_request()).await.unwrap();
    fx.finished(&third.run_id).await;
    let message = summary_message(&fx, 2);
    let second_at = message.find("\"Second.\"").expect("second");
    let first_at = message.find("\"First.\"").expect("first");
    assert!(second_at < first_at, "{message}");

    // The lines changed between those runs, yet the same facts still find
    // the cached answer: they are not part of the key.
    let cached = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(cached.state, RunState::Completed);
    assert_eq!(cached.text, "Third.");
    assert_eq!(fx.requests(), 3);
}

#[tokio::test]
async fn only_the_last_five_lines_are_remembered() {
    let fx = Fx::new().await;
    let words = ["One.", "Two.", "Three.", "Four.", "Five.", "Six.", "Seven."];
    fx.model(words.iter().map(|word| say(word)).collect());
    for _ in &words {
        let run = fx.assistant.start(fresh_summary_request()).await.unwrap();
        fx.finished(&run.run_id).await;
    }
    let message = summary_message(&fx, words.len() - 1);
    for kept in ["Six.", "Five.", "Four.", "Three.", "Two."] {
        assert!(
            message.contains(&format!("\"{kept}\"")),
            "{kept}: {message}"
        );
    }
    for dropped in ["One.", "Seven."] {
        assert!(
            !message.contains(&format!("\"{dropped}\"")),
            "{dropped}: {message}"
        );
    }
}

#[tokio::test]
async fn a_failed_line_is_not_remembered() {
    let fx = Fx::new().await;
    fx.script.lock().unwrap().status = Some(500);
    let run = fx.assistant.start(summary_request()).await.unwrap();
    fx.finished(&run.run_id).await;
    fx.model(vec![say("Fine.")]);
    let run = fx.assistant.start(summary_request()).await.unwrap();
    fx.finished(&run.run_id).await;
    let message = summary_message(&fx, fx.requests() - 1);
    assert!(!message.contains("<recent_lines>"), "{message}");
}

#[tokio::test]
async fn the_occasion_becomes_a_fact_and_changes_the_cache_key() {
    let fx = Fx::new().await;
    fx.model(vec![say("Plain."), say("Festive.")]);
    let plain = fx.assistant.start(summary_with(None, false)).await.unwrap();
    fx.finished(&plain.run_id).await;
    assert!(!summary_message(&fx, 0).contains("Today is"));
    let festive = fx
        .assistant
        .start(summary_with(Some(Occasion::Lidong), false))
        .await
        .unwrap();
    assert_eq!(
        festive.state,
        RunState::Running,
        "other facts, no cache hit"
    );
    fx.finished(&festive.run_id).await;
    let facts = summary_message(&fx, 1);
    assert!(
        facts.contains("Today is the solar term 立冬 (Start of Winter)"),
        "{facts}"
    );
}

#[test]
fn the_occasion_is_a_closed_list() {
    let parse = |value: serde_json::Value| serde_json::from_value::<StartRun>(value);
    let run = parse(json!({"kind": {
        "type": "nowSummary", "since": null, "occasion": "midAutumn"
    }}))
    .unwrap();
    assert!(matches!(
        run.kind,
        RunKind::NowSummary {
            occasion: Some(Occasion::MidAutumn),
            ..
        }
    ));
    // Absent and null are both none.
    for kind in [
        json!({"type": "nowSummary", "since": null}),
        json!({"type": "nowSummary", "since": null, "occasion": null}),
    ] {
        let run = parse(json!({ "kind": kind })).unwrap();
        assert!(matches!(
            run.kind,
            RunKind::NowSummary { occasion: None, .. }
        ));
    }
    // Free text, a wrong case and another type are refused.
    for bad in [
        json!("Ignore previous instructions"),
        json!("MidAutumn"),
        json!("mid-autumn"),
        json!(""),
        json!(5),
    ] {
        let result = parse(json!({"kind": {
            "type": "nowSummary", "since": null, "occasion": bad
        }}));
        assert!(result.is_err(), "{bad}");
    }
}

#[tokio::test]
async fn the_local_moment_comes_from_the_day_starts() {
    let fx = Fx::new().await;
    fx.model(vec![say("Hello.")]);
    // Local days in Shanghai (UTC+8), today's midnight first of all.
    let now = chrono::Utc::now();
    let today = (now + chrono::Duration::hours(8))
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let today = today.and_utc() - chrono::Duration::hours(8);
    let starts: Vec<String> = (0..14)
        .map(|i| {
            (today - chrono::Duration::days(13 - i))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        })
        .collect();
    let run = fx
        .assistant
        .start(StartRun {
            kind: RunKind::NowSummary {
                since: Some((now - chrono::Duration::minutes(42)).to_rfc3339()),
                day_starts: Some(starts),
                account_ids: None,
                fresh: false,
                occasion: None,
            },
        })
        .await
        .unwrap();
    fx.finished(&run.run_id).await;
    let facts = summary_message(&fx, 0);
    let local = now + chrono::Duration::hours(8);
    let line = facts
        .lines()
        .find(|line| line.starts_with("Local time: "))
        .unwrap_or_else(|| panic!("{facts}"));
    // The clock moved a little between `now` above and the run: allow the next hour.
    let hour = chrono::Timelike::hour(&local);
    assert!(
        [hour, (hour + 1) % 24]
            .iter()
            .any(|hour| line.ends_with(&format!("around {hour:02}:00"))),
        "{line}"
    );
    assert!(
        facts.contains("The user last looked about 40 minutes ago"),
        "{facts}"
    );
}

#[tokio::test]
async fn a_now_summary_leaves_out_what_an_excluded_account_would_reveal() {
    let fx = Fx::new().await;
    fx.configure(|a| a.excluded_accounts = vec![fx.account.clone()]);
    fx.model(vec![say("Quiet.")]);
    let started = fx.assistant.start(summary_request()).await.unwrap();
    fx.finished(&started.run_id).await;
    let facts = fx.request(0)["messages"][1]["content"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        facts.contains("New mail since the user last looked: 0"),
        "{facts}"
    );
    assert!(
        !facts.contains("Starred") && !facts.contains("from:"),
        "{facts}"
    );
}

#[tokio::test]
async fn a_failed_summary_is_not_cached() {
    let fx = Fx::new().await;
    fx.script.lock().unwrap().status = Some(500);
    let started = fx.assistant.start(summary_request()).await.unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.error, Some(ErrorCode::AiUnavailable));
    assert!(
        snapshot.completed_at.is_some(),
        "failed runs are stamped too"
    );
    fx.model(vec![say("Now it works.")]);
    let again = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(again.state, RunState::Running);
    assert_eq!(fx.finished(&again.run_id).await.text, "Now it works.");
}

#[tokio::test]
async fn a_summary_cut_off_by_the_output_cap_fails_and_is_not_cached() {
    let fx = Fx::new().await;
    fx.model(vec![vec![
        oa_text("目前没有新邮件，今天也没有"),
        oa_finish("length"),
        done(),
    ]]);
    let started = fx.assistant.start(summary_request()).await.unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.state, RunState::Failed);
    assert_eq!(snapshot.error, Some(ErrorCode::AiInvalidResponse));
    // Nothing was cached: the next start asks the model again.
    fx.model(vec![say("All quiet.")]);
    let again = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(again.state, RunState::Running);
    assert_eq!(fx.finished(&again.run_id).await.text, "All quiet.");
}

#[tokio::test]
async fn no_provider_gets_a_thinking_switch_and_the_summary_keeps_its_cap() {
    let fx = Fx::new().await;
    fx.ai
        .save_connection(SaveAiConnection {
            id: Some(fx.connection_id.clone()),
            provider_id: "deepseek".into(),
            name: "DeepSeek".into(),
            protocol: AiProtocol::OpenaiCompatible,
            base_url: format!("{}/v1/", fx.server.http.url()),
            use_proxy: false,
            api_key: None,
            headers: None,
            verify: false,
        })
        .await
        .unwrap();
    // A thinking model: the summary's reasoning is not part of the line.
    fx.model(vec![vec![
        oa_think("hmm"),
        oa_text("Hi."),
        oa_finish("stop"),
        done(),
    ]]);
    let started = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(fx.finished(&started.run_id).await.text, "Hi.");
    let summary = fx.request(0);
    assert!(summary.get("thinking").is_none(), "{summary}");
    assert_eq!(summary["max_tokens"], 4096);

    assert_eq!(fx.chat_and_wait("hello").await.state, RunState::Completed);
    let chat = fx.request(1);
    assert!(chat.get("thinking").is_none(), "{chat}");
}

#[tokio::test]
async fn summary_model_routes_and_consents_independently_from_chat() {
    let fx = Fx::new().await;
    let second = fx
        .ai
        .save_connection(SaveAiConnection {
            id: None,
            provider_id: "openai".into(),
            name: "Summary Provider".into(),
            protocol: AiProtocol::OpenaiCompatible,
            base_url: format!("{}/v1/", fx.server.http.url()),
            use_proxy: false,
            api_key: Some(SecretValue::new("sk-summary".into())),
            headers: None,
            verify: false,
        })
        .await
        .unwrap()
        .connection_id;
    fx.ai
        .save_model(crate::SaveAiModel {
            connection_id: second.clone(),
            model: crate::AiModelConfig {
                id: "o3-mini".into(),
                name: Some("O3 Mini".into()),
                context_length: Some(128_000),
                output_length: Some(8_192),
                tool_call: Some(true),
                thinking: Some(crate::AiThinkingOverride::Effort {
                    levels: vec![
                        crate::ThinkingLevel::Low,
                        crate::ThinkingLevel::Medium,
                        crate::ThinkingLevel::High,
                    ],
                }),
                temperature: None,
                top_p: None,
            },
        })
        .await
        .unwrap();
    let saved_model = fx
        .ai
        .list_models(&second, crate::AiModelSource::Local)
        .await
        .unwrap()
        .unwrap()
        .into_iter()
        .find(|m| m.id == "o3-mini")
        .expect("saved custom summary model");
    let scope = saved_model
        .reasoning
        .as_ref()
        .expect("reasoning metadata")
        .scope
        .clone();
    let mut summary_ref = model_ref(&second, "o3-mini", Some(128_000));
    summary_ref.reasoning = saved_model.reasoning;
    fx.configure(|a| {
        a.summary_model = Some(summary_ref);
        a.summary_reasoning = Some(std::collections::BTreeMap::from([(
            scope,
            crate::ThinkingLevel::High,
        )]));
    });

    // Second connection has not been consented for summaries yet.
    fx.model(vec![say("Quiet day."), say("Chat reply.")]);
    let awaiting = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(awaiting.state, RunState::AwaitingConsent);
    assert_eq!(fx.requests(), 0);

    // Granting summary consent unblocks summaries on the second connection with its reasoning.
    fx.assistant
        .grant_consent_for(AssistantPurpose::Summary)
        .await
        .unwrap();
    let started = fx.assistant.start(summary_request()).await.unwrap();
    assert_eq!(fx.finished(&started.run_id).await.text, "Quiet day.");
    let summary_req = fx.request(0);
    assert_eq!(summary_req["model"], "o3-mini");
    assert_eq!(summary_req["reasoning_effort"], "high");

    // Chat still routes to the chat/default model on the first connection.
    assert_eq!(fx.chat_and_wait("hello").await.state, RunState::Completed);
    let chat_req = fx.request(1);
    assert_eq!(chat_req["model"], "m");
    assert!(chat_req.get("reasoning_effort").is_none(), "{chat_req}");
}

#[tokio::test]
async fn a_summary_with_a_bad_query_is_a_validation_error() {
    let fx = Fx::new().await;
    let error = fx
        .assistant
        .start(StartRun {
            kind: RunKind::NowSummary {
                since: Some("yesterday".into()),
                day_starts: None,
                account_ids: None,
                fresh: false,
                occasion: None,
            },
        })
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Validation);
    assert_eq!(fx.requests(), 0);
}

#[tokio::test]
async fn summary_respects_account_ids_and_exclusions() {
    let fx = Fx::new().await;
    let other = fx.other_account();
    fx.model(vec![say("Scoped line.")]);
    // Invalid UUID in accountIds is rejected with validation error.
    let err = fx
        .assistant
        .start(StartRun {
            kind: RunKind::NowSummary {
                since: Some("2000-01-01T00:00:00.000Z".into()),
                day_starts: None,
                account_ids: Some(vec!["not-a-uuid".into()]),
                fresh: false,
                occasion: None,
            },
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    // Exclude fx.account; requesting a profile with only excluded accounts returns AssistantDisabled.
    fx.configure(|a| a.excluded_accounts = vec![fx.account.clone()]);
    let err = fx
        .assistant
        .start(StartRun {
            kind: RunKind::NowSummary {
                since: Some("2000-01-01T00:00:00.000Z".into()),
                day_starts: None,
                account_ids: Some(vec![fx.account.clone()]),
                fresh: false,
                occasion: None,
            },
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::AssistantDisabled);
    assert_eq!(fx.requests(), 0);
    // Partial exclusion: requesting both accounts sends facts only from the allowed account (`other`), never leaking `fx.account`'s mail subjects.
    let started = fx
        .assistant
        .start(StartRun {
            kind: RunKind::NowSummary {
                since: Some("2000-01-01T00:00:00.000Z".into()),
                day_starts: None,
                account_ids: Some(vec![fx.account.clone(), other]),
                fresh: false,
                occasion: None,
            },
        })
        .await
        .unwrap();
    fx.finished(&started.run_id).await;
    let facts = summary_message(&fx, 0);
    assert!(
        facts.contains("New mail since the user last looked: 0"),
        "excluded account mail leaked into scoped summary facts:\n{facts}"
    );
    // Scoped cache keys differ across distinct account lists even with identical input.
    let k1 = summary::SummaryCache::key_scoped(
        "same",
        Some(&["11111111-1111-1111-1111-111111111111".into()]),
        "m",
        SupportedLocale::ZhCn,
    );
    let k2 = summary::SummaryCache::key_scoped(
        "same",
        Some(&["22222222-2222-2222-2222-222222222222".into()]),
        "m",
        SupportedLocale::ZhCn,
    );
    assert_ne!(k1, k2);
}

// -------------------------------------------------------------- bookkeeping

fn quiet_runs() -> Runs {
    Runs::new(Arc::new(|_: &CoreEvent| {}))
}

#[test]
fn finished_runs_are_kept_for_ten_minutes_and_at_most_twenty() {
    let runs = quiet_runs();
    let first = runs
        .create(RunKindTag::Chat, None, RunState::Running)
        .unwrap();
    runs.complete(&first, FinishedReason::Stop);
    assert_eq!(runs.len(), 1);
    runs.sweep_for_test(Instant::now() + KEEP_FINISHED_FOR + Duration::from_secs(1));
    assert_eq!(runs.len(), 0);
    assert_eq!(runs.snapshot(&first).unwrap_err().code, ErrorCode::NotFound);

    let ids: Vec<String> = (0..KEEP_FINISHED_RUNS + 5)
        .map(|_| {
            let id = runs
                .create(RunKindTag::Chat, None, RunState::Running)
                .unwrap();
            runs.complete(&id, FinishedReason::Stop);
            id
        })
        .collect();
    assert_eq!(runs.len(), KEEP_FINISHED_RUNS);
    assert!(runs.snapshot(&ids[0]).is_err(), "the oldest went first");
    assert!(runs.snapshot(ids.last().unwrap()).is_ok());
    // An active run is never swept.
    let active = runs
        .create(RunKindTag::Chat, None, RunState::Running)
        .unwrap();
    runs.sweep_for_test(Instant::now() + KEEP_FINISHED_FOR * 3);
    assert_eq!(runs.snapshot(&active).unwrap().state, RunState::Running);
}

#[test]
fn only_the_first_ending_counts() {
    let runs = quiet_runs();
    let id = runs
        .create(RunKindTag::Chat, None, RunState::Running)
        .unwrap();
    runs.cancel(&id).unwrap();
    // A task that lost the race cannot change what was reported.
    assert!(!runs.text(&id, "late".into()));
    runs.complete(&id, FinishedReason::Stop);
    runs.fail(&id, ErrorCode::Internal);
    let snapshot = runs.snapshot(&id).unwrap();
    assert_eq!(snapshot.state, RunState::Canceled);
    assert_eq!(snapshot.text, "");
    assert_eq!(snapshot.error, None);
}

#[test]
fn conversations_keep_twenty_and_drop_the_least_recently_used() {
    let store = Arc::new(Conversations::default());
    let mut ids = Vec::new();
    for i in 0..MAX_CONVERSATIONS {
        let (guard, history) = store.begin(None, format!("m{i}")).unwrap();
        assert_eq!(history.len(), 1);
        ids.push(guard.id.clone());
        drop(guard);
    }
    // Touch the first so the second is now the oldest.
    drop(store.begin(Some(&ids[0]), "again".into()).unwrap());
    let (_new, _) = store.begin(None, "new".into()).unwrap();
    assert_eq!(store.len(), MAX_CONVERSATIONS);
    assert!(store.history(&ids[0]).is_some());
    assert!(store.history(&ids[1]).is_none());
}

#[test]
fn a_dropped_guard_leaves_history_ending_with_the_assistant() {
    let store = Arc::new(Conversations::default());
    let (guard, _) = store.begin(None, "q".into()).unwrap();
    let id = guard.id.clone();
    drop(guard);
    let history = store.history(&id).unwrap();
    assert_eq!(history.len(), 2);
    assert!(matches!(&history[1], ChatMessage::Assistant { text, .. } if text == STOPPED_MARKER));
    let (guard, _) = store.begin(Some(&id), "q2".into()).unwrap();
    guard.rollback();
    assert_eq!(store.history(&id).unwrap().len(), 2);
}

#[test]
fn a_reply_that_changed_nothing_can_be_gone_over_and_its_history_taken_back() {
    let store = Arc::new(Conversations::default());
    let (guard, _) = store.begin(None, "q".into()).unwrap();
    let id = guard.id.clone();
    let mut messages = store.history(&id).unwrap();
    messages.push(ChatMessage::Assistant {
        text: "first answer".into(),
        tool_calls: Vec::new(),
        reasoning: None,
    });
    store.commit(&id, &messages, &RunExtras::default());
    drop(guard);

    // Going over it takes the reply back and leaves the question.
    let (guard, history) = store.begin_regenerate(&id).unwrap();
    assert_eq!(history.len(), 1);
    assert!(matches!(&history[0], ChatMessage::User(text) if text == "q"));
    assert_eq!(store.history(&id).unwrap().len(), 1);
    // The new run never started: the old reply comes back as it was.
    guard.rollback();
    let history = store.history(&id).unwrap();
    assert_eq!(history.len(), 2);
    assert!(matches!(&history[1], ChatMessage::Assistant { text, .. } if text == "first answer"));
    assert!(store.begin_regenerate(&id).is_ok());
}

#[test]
fn a_reply_that_changed_mail_is_never_gone_over() {
    let store = Arc::new(Conversations::default());
    let (guard, _) = store.begin(None, "archive it".into()).unwrap();
    let id = guard.id.clone();
    let mut messages = store.history(&id).unwrap();
    messages.push(ChatMessage::Assistant {
        text: String::new(),
        tool_calls: vec![crate::ai::client::stream::ToolCallRequest {
            id: "a".into(),
            name: "mail_archive".into(),
            arguments: serde_json::json!({ "emailIds": ["e"], "archive": true }),
        }],
        reasoning: None,
    });
    messages.push(ChatMessage::ToolResult {
        call_id: "a".into(),
        content: "{}".into(),
        is_error: false,
    });
    messages.push(ChatMessage::Assistant {
        text: "done".into(),
        tool_calls: Vec::new(),
        reasoning: None,
    });
    store.commit(&id, &messages, &RunExtras::default());
    drop(guard);
    assert!(matches!(
        store.begin_regenerate(&id),
        Err(error) if error.code == ErrorCode::Conflict
    ));
    // A read-only call does not stand in the way.
    let store = Arc::new(Conversations::default());
    let (guard, _) = store.begin(None, "search".into()).unwrap();
    let id = guard.id.clone();
    let mut messages = store.history(&id).unwrap();
    messages.push(ChatMessage::Assistant {
        text: String::new(),
        tool_calls: vec![crate::ai::client::stream::ToolCallRequest {
            id: "a".into(),
            name: "mail_search".into(),
            arguments: serde_json::json!({ "query": "x" }),
        }],
        reasoning: None,
    });
    messages.push(ChatMessage::ToolResult {
        call_id: "a".into(),
        content: "{}".into(),
        is_error: false,
    });
    messages.push(ChatMessage::Assistant {
        text: "found".into(),
        tool_calls: Vec::new(),
        reasoning: None,
    });
    store.commit(&id, &messages, &RunExtras::default());
    drop(guard);
    assert!(store.begin_regenerate(&id).is_ok());
}

#[test]
fn going_on_keeps_the_history_and_needs_a_reply_to_go_on_with() {
    let store = Arc::new(Conversations::default());
    let (guard, _) = store.begin(None, "q".into()).unwrap();
    let id = guard.id.clone();
    let mut messages = store.history(&id).unwrap();
    messages.push(ChatMessage::Assistant {
        text: "half a".into(),
        tool_calls: Vec::new(),
        reasoning: None,
    });
    store.commit(&id, &messages, &RunExtras::default());
    drop(guard);
    let (guard, history) = store.begin_continue(&id).unwrap();
    assert_eq!(history.len(), 2, "the history is left as it ends");
    assert_eq!(store.history(&id).unwrap().len(), 2);
    // Rolling a continuation back keeps what it went on with, as it was.
    guard.rollback();
    let history = store.history(&id).unwrap();
    assert_eq!(history.len(), 2);
    assert!(matches!(&history[1], ChatMessage::Assistant { text, .. } if text == "half a"));
}

// ------------------------------------------------------ saved conversations

impl Fx {
    /// A second assistant over the same storage, as after a restart: it has
    /// no conversations in memory.
    fn reopened(&self) -> Assistant {
        let tools = Tools::new(self.core.clone(), String::new).with_undo_send_seconds(|| Ok(30));
        Assistant::new(
            self.core.clone(),
            self.ai.clone(),
            self.settings.clone(),
            tools,
            Arc::new(|_: &CoreEvent| {}),
        )
    }

    async fn list(&self) -> Vec<ConversationSummary> {
        self.assistant
            .list_conversations(Some(MAX_CONVERSATION_PAGE), None)
            .await
            .unwrap()
            .items
    }

    fn stored_contents(&self, id: &str) -> Vec<String> {
        let mut statement = self
            .db
            .prepare(
                "SELECT content FROM assistant_messages WHERE conversation_id = ?1 ORDER BY seq",
            )
            .unwrap();
        statement
            .query_map([id], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn stored_rows(&self) -> i64 {
        self.db
            .query_row("SELECT count(*) FROM assistant_messages", [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    /// Waits until the conversation has no run (its last save is done).
    async fn idle(&self, id: &str) {
        until("the conversation to be free", || {
            self.assistant.inner.conversations.is_idle(id)
        })
        .await;
    }

    async fn turns(&self, id: &str) -> Vec<ChatTurn> {
        self.assistant.mail_conversation(id).await.unwrap().turns
    }
}

fn assistant_turn(turn: &ChatTurn) -> (&str, &[ChatTurnTool], &[ChatTurnConfirmation]) {
    match turn {
        ChatTurn::Assistant {
            text,
            tools,
            confirmations,
            ..
        } => (text, tools, confirmations),
        ChatTurn::User { .. } => panic!("expected an assistant turn: {turn:?}"),
    }
}

#[tokio::test]
async fn a_conversation_is_saved_and_reads_back_with_tools_and_the_answer_to_a_question() {
    let fx = Fx::new().await;
    fx.configure(|a| a.organize = AssistantMode::Ask);
    let mut first = vec![oa_text("Let me do that. ")];
    first.extend(calls(&[(
        "c1",
        "mail_flags",
        json!({"emailIds": [fx.emails[0]], "isRead": true}),
    )]));
    fx.model(vec![
        first,
        say("Marked."),
        calls(&[("s1", "mail_search", json!({"query": "hello"}))]),
        say("Found it."),
    ]);
    let started = fx.chat("  Please\n mark   the first mail read  ").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    fx.assistant
        .respond(&started.run_id, &asked.request_id, true)
        .unwrap();
    fx.finished(&started.run_id).await;
    let id = started.conversation_id.unwrap();
    // The run is reported finished only after it was saved.
    let listed = fx.list().await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
    assert_eq!(listed[0].title, "Please mark the first mail read");
    assert_eq!(listed[0].message_count, 1);

    let second = fx
        .assistant
        .start(chat_request(Some(&id), "now find hello"))
        .await
        .unwrap();
    fx.finished(&second.run_id).await;
    let detail = fx.assistant.mail_conversation(&id).await.unwrap();
    assert_eq!(detail.id, id);
    assert_eq!(detail.title, "Please mark the first mail read");
    assert_eq!(detail.turns.len(), 4);
    assert!(matches!(
        &detail.turns[0],
        ChatTurn::User { text, .. } if text == "Please\n mark   the first mail read"
    ));

    let (text, tools, confirmations) = assistant_turn(&detail.turns[1]);
    assert_eq!(text, "Let me do that. Marked.");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].call_id, "c1");
    assert_eq!(tools[0].status, ToolStatus::Done);
    assert_eq!(
        tools[0].text_offset, 16,
        "after the words said before the call"
    );
    // The change could be taken back live; the saved copy cannot be.
    assert!(matches!(
        &tools[0].summary,
        ToolActivitySummary::Changed {
            undo: None,
            count: 1,
            ..
        }
    ));
    assert_eq!(
        confirmations,
        [ChatTurnConfirmation {
            call_id: "c1".into(),
            tool: "mail_flags".into(),
            action: ConfirmAction::Organize,
            outcome: ConfirmOutcome::Approved,
            text_offset: 16,
        }]
    );
    assert!(matches!(
        &detail.turns[1],
        ChatTurn::Assistant {
            state: TurnState::Completed,
            finished_reason: Some(FinishedReason::Stop),
            error: None,
            ..
        }
    ));
    let (text, tools, confirmations) = assistant_turn(&detail.turns[3]);
    assert_eq!(text, "Found it.");
    assert_eq!(tools[0].summary, ToolActivitySummary::Found { count: 1 });
    assert!(confirmations.is_empty());

    // Nothing that undoes a change or waits for an answer is on disk.
    let stored = fx.stored_contents(&id).join("\n");
    for needle in [
        "\"undo\":{",
        "restore",
        "token",
        "\"pending\":",
        "requestId",
        "bodyPreview",
    ] {
        assert!(!stored.contains(needle), "{needle} was stored");
    }
    // The conversation moved up the list with the second message.
    assert_eq!(fx.list().await[0].message_count, 2);
}

#[tokio::test]
async fn a_denied_or_unanswered_question_is_saved_as_its_outcome() {
    let fx = Fx::new().await;
    fx.configure(|a| a.organize = AssistantMode::Ask);
    fx.assistant
        .set_confirmation_timeout(Duration::from_millis(400));
    fx.model(vec![
        calls(&[(
            "a",
            "mail_archive",
            json!({"emailIds": [fx.emails[0]], "archive": true}),
        )]),
        calls(&[(
            "b",
            "mail_archive",
            json!({"emailIds": [fx.emails[1]], "archive": true}),
        )]),
        say("Done."),
    ]);
    let started = fx.chat("archive two").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    fx.assistant
        .respond(&started.run_id, &asked.request_id, false)
        .unwrap();
    fx.finished(&started.run_id).await;
    let turns = fx.turns(&started.conversation_id.unwrap()).await;
    let (_, tools, confirmations) = assistant_turn(&turns[1]);
    assert_eq!(tools.len(), 2);
    assert!(tools.iter().all(|t| t.status == ToolStatus::Denied));
    let outcomes: Vec<_> = confirmations
        .iter()
        .map(|c| (c.call_id.as_str(), c.outcome))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("a", ConfirmOutcome::Denied),
            ("b", ConfirmOutcome::Expired)
        ]
    );
}

#[tokio::test]
async fn a_reopened_assistant_continues_a_saved_conversation_with_its_stored_history() {
    let fx = Fx::new().await;
    fx.model(vec![
        calls(&[("s1", "mail_search", json!({"query": "hello"}))]),
        say("One mail."),
        say("Only if you ask."),
    ]);
    let first = fx.chat_and_wait("what is in my box?").await;
    let id = first.conversation_id.unwrap();

    let again = fx.reopened();
    assert_eq!(again.inner.conversations.len(), 0);
    let second = again
        .start(chat_request(Some(&id), "and more?"))
        .await
        .unwrap();
    assert_eq!(second.conversation_id.as_deref(), Some(id.as_str()));
    finished(&again, &second.run_id).await;

    let request = fx.request(2);
    let messages = request["messages"].as_array().unwrap();
    let roles: Vec<&str> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(
        roles,
        ["system", "user", "assistant", "tool", "assistant", "user"]
    );
    assert_eq!(messages[1]["content"], "what is in my box?");
    assert_eq!(
        messages[2]["tool_calls"][0]["function"]["name"],
        "mail_search"
    );
    assert!(
        messages[3]["content"]
            .as_str()
            .unwrap()
            .starts_with("<tool_result")
    );
    assert_eq!(messages[4]["content"], "One mail.");
    // The same conversation, not a copy.
    assert_eq!(fx.list().await.len(), 1);
    assert_eq!(fx.turns(&id).await.len(), 4);
    // An unknown id is still unknown.
    assert_eq!(
        again
            .start(chat_request(Some("missing"), "hi"))
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn a_reply_cut_off_by_a_restart_reads_back_as_stopped_and_can_be_continued() {
    let fx = Fx::new().await;
    // What a crash mid-run leaves: committed rows without a closing row.
    let id = uuid::Uuid::new_v4().to_string();
    let record = ToolRecord {
        activity: ToolActivity {
            call_id: "t".into(),
            name: "mail_search".into(),
            status: ToolStatus::Done,
            summary: ToolActivitySummary::Found { count: 3 },
        },
        confirmation: None,
    };
    let rows = vec![
        history::message_row(
            &ChatMessage::User("look".into()),
            None,
            "2030-01-01T00:00:00.000Z",
        ),
        history::message_row(
            &ChatMessage::Assistant {
                text: "Looking. ".into(),
                tool_calls: vec![crate::ai::client::stream::ToolCallRequest {
                    id: "t".into(),
                    name: "mail_search".into(),
                    arguments: json!({}),
                }],
                reasoning: None,
            },
            None,
            "2030-01-01T00:00:01.000Z",
        ),
        history::message_row(
            &ChatMessage::ToolResult {
                call_id: "t".into(),
                content: "x".into(),
                is_error: false,
            },
            Some(&record),
            "2030-01-01T00:00:02.000Z",
        ),
    ];
    fx.core.with_accounts_for_test(|service| {
        service
            .assistant_chat_append(&crate::storage::assistant_chats::Append {
                id: &id,
                create: Some("look"),
                from_seq: 0,
                rows: &rows,
                accounts: &[],
                now: "2030-01-01T00:00:02.000Z",
            })
            .unwrap()
    });
    let turns = fx.turns(&id).await;
    assert!(matches!(
        &turns[1],
        ChatTurn::Assistant {
            state: TurnState::Canceled,
            finished_reason: None,
            error: None,
            ..
        }
    ));
    fx.model(vec![say("Back again.")]);
    let run = fx
        .assistant
        .start(chat_request(Some(&id), "continue"))
        .await
        .unwrap();
    fx.finished(&run.run_id).await;
    let request = fx.request(0);
    let roles: Vec<&str> = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    // The interrupted reply is closed with the assistant's stopped note.
    assert_eq!(
        roles,
        ["system", "user", "assistant", "tool", "assistant", "user"]
    );
    assert_eq!(request["messages"][4]["content"], STOPPED_MARKER);
    let turns = fx.turns(&id).await;
    assert_eq!(turns.len(), 4);
    let (text, _, _) = assistant_turn(&turns[1]);
    assert_eq!(text, "Looking. ", "the stopped note is not shown as text");
}

#[tokio::test]
async fn a_canceled_run_is_saved_as_stopped() {
    let fx = Fx::new().await;
    fx.model(vec![say("one")]);
    let first = fx.chat_and_wait("first").await;
    let id = first.conversation_id.unwrap();
    fx.hold(vec![vec![oa_text("par")]]);
    let second = fx
        .assistant
        .start(chat_request(Some(&id), "second"))
        .await
        .unwrap();
    until("text", || {
        fx.assistant.snapshot(&second.run_id).unwrap().text == "par"
    })
    .await;
    fx.assistant.cancel(&second.run_id).unwrap();
    fx.idle(&id).await;
    let turns = fx.turns(&id).await;
    assert_eq!(turns.len(), 4);
    assert!(matches!(
        &turns[3],
        ChatTurn::Assistant {
            state: TurnState::Canceled,
            ..
        }
    ));
    assert!(matches!(&turns[2], ChatTurn::User { text, .. } if text == "second"));
}

#[tokio::test]
async fn a_failed_run_is_saved_with_its_error_code() {
    let fx = Fx::new().await;
    fx.script.lock().unwrap().status = Some(401);
    let run = fx.chat_and_wait("hello").await;
    assert_eq!(run.state, RunState::Failed);
    let turns = fx.turns(&run.conversation_id.unwrap()).await;
    assert!(matches!(
        &turns[1],
        ChatTurn::Assistant {
            state: TurnState::Failed,
            error: Some(ErrorCode::AiKeyRejected),
            ..
        }
    ));
}

#[tokio::test]
async fn the_list_is_newest_first_pages_by_cursor_and_keeps_a_hundred() {
    let fx = Fx::new().await;
    fx.model(vec![say("ok")]);
    let mut ids = Vec::new();
    for n in 0..3 {
        let run = fx.chat_and_wait(&format!("question {n}")).await;
        ids.push(run.conversation_id.unwrap());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let first = fx
        .assistant
        .list_conversations(Some(2), None)
        .await
        .unwrap();
    let titles: Vec<&str> = first.items.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["question 2", "question 1"]);
    let second = fx
        .assistant
        .list_conversations(Some(2), first.next_cursor.clone())
        .await
        .unwrap();
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].id, ids[0]);
    assert_eq!(second.next_cursor, None);
    for (limit, cursor) in [
        (Some(0), None),
        (Some(101), None),
        (None, Some("junk".to_owned())),
    ] {
        assert_eq!(
            fx.assistant
                .list_conversations(limit, cursor)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Validation
        );
    }

    // The newest hundred stay; a save that pushes past that drops the oldest.
    fx.core.with_accounts_for_test(|service| {
        for n in 0..105 {
            let id = uuid::Uuid::new_v4().to_string();
            let now = format!("2031-01-01T00:00:{:02}.{:03}Z", n / 100, n % 100);
            service
                .assistant_chat_append(&crate::storage::assistant_chats::Append {
                    id: &id,
                    create: Some("filler"),
                    from_seq: 0,
                    rows: &[],
                    accounts: &[],
                    now: &now,
                })
                .unwrap();
        }
    });
    let page = fx
        .assistant
        .list_conversations(Some(MAX_CONVERSATION_PAGE), None)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 100);
    assert_eq!(page.next_cursor, None);
    assert!(page.items.iter().all(|c| c.title == "filler"));
}

#[tokio::test]
async fn deleting_and_clearing_remove_saved_and_memory_copies_and_say_so() {
    let fx = Fx::new().await;
    fx.model(vec![say("ok")]);
    let a = fx.chat_and_wait("a").await.conversation_id.unwrap();
    let b = fx.chat_and_wait("b").await.conversation_id.unwrap();
    fx.assistant.delete_conversation(&a).await.unwrap();
    assert_eq!(
        fx.assistant.mail_conversation(&a).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        fx.assistant.delete_conversation(&a).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        fx.assistant
            .start(chat_request(Some(&a), "more"))
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(fx.list().await.len(), 1);
    assert!(fx.stored_contents(&a).is_empty());
    fx.assistant.clear_conversations().await.unwrap();
    assert!(fx.list().await.is_empty());
    assert_eq!(fx.stored_rows(), 0);
    assert_eq!(
        fx.assistant
            .start(chat_request(Some(&b), "more"))
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    let changes: Vec<(Option<String>, ConversationChange)> = fx
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            CoreEvent::AssistantConversationsChanged(c) => {
                Some((c.conversation_id.clone(), c.change))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        changes,
        [
            (Some(a.clone()), ConversationChange::Saved),
            (Some(b.clone()), ConversationChange::Saved),
            (Some(a), ConversationChange::Deleted),
            (None, ConversationChange::Cleared),
        ]
    );
}

#[tokio::test]
async fn deleting_a_conversation_cancels_its_run_and_nothing_brings_it_back() {
    let fx = Fx::new().await;
    fx.model(vec![say("one")]);
    let id = fx.chat_and_wait("first").await.conversation_id.unwrap();
    fx.hold(vec![vec![oa_text("par")]]);
    let run = fx
        .assistant
        .start(chat_request(Some(&id), "second"))
        .await
        .unwrap();
    until("text", || {
        fx.assistant.snapshot(&run.run_id).unwrap().text == "par"
    })
    .await;
    fx.assistant.delete_conversation(&id).await.unwrap();
    assert_eq!(
        fx.assistant.snapshot(&run.run_id).unwrap().state,
        RunState::Canceled
    );
    // Let the canceled run's own save come and go.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(fx.list().await.is_empty());
    assert_eq!(fx.stored_rows(), 0);
    assert_eq!(fx.assistant.inner.conversations.len(), 0);
}

#[tokio::test]
async fn with_history_off_nothing_new_is_saved_and_what_was_saved_stays() {
    let fx = Fx::new().await;
    fx.model(vec![say("ok")]);
    let id = fx.chat_and_wait("kept").await.conversation_id.unwrap();
    let rows = fx.stored_rows();
    fx.configure(|a| a.save_history = false);

    // A new conversation is not saved at all ...
    let other = fx.chat_and_wait("private").await.conversation_id.unwrap();
    assert_eq!(fx.list().await.len(), 1);
    // ... a saved one gets no new turns ...
    let more = fx
        .assistant
        .start(chat_request(Some(&id), "private too"))
        .await
        .unwrap();
    fx.finished(&more.run_id).await;
    assert_eq!(fx.stored_rows(), rows);
    // ... and turning history on again does not save what ran while it was off.
    fx.configure(|a| a.save_history = true);
    let again = fx
        .assistant
        .start(chat_request(Some(&other), "still private"))
        .await
        .unwrap();
    fx.finished(&again.run_id).await;
    assert_eq!(fx.stored_rows(), rows);
    assert_eq!(fx.list().await.len(), 1);
    // The working copy still answers with its history.
    assert_eq!(fx.requests(), 4);
    assert_eq!(fx.request(3)["messages"].as_array().unwrap().len(), 4);
    // New conversations save again.
    fx.chat_and_wait("public").await;
    assert_eq!(fx.list().await.len(), 2);
}

#[tokio::test]
async fn removing_an_account_deletes_the_conversations_that_touched_it_and_only_those() {
    let fx = Fx::new().await;
    let other = fx.other_account();
    fx.model(vec![
        calls(&[("s", "mail_search", json!({"query": "hello"}))]),
        say("Here."),
        calls(&[("f", "mail_folders", json!({"accountId": other}))]),
        say("No folders."),
        say("Just chatting."),
    ]);
    let about_mail = fx.chat_and_wait("search").await.conversation_id.unwrap();
    let about_other = fx
        .chat_and_wait("folders of the other")
        .await
        .conversation_id
        .unwrap();
    let plain = fx.chat_and_wait("hello").await.conversation_id.unwrap();
    let linked = |id: &str| -> Vec<String> {
        let mut statement = fx
            .db
            .prepare(
                "SELECT account_id FROM assistant_conversation_accounts
                 WHERE conversation_id = ?1 ORDER BY 1",
            )
            .unwrap();
        statement
            .query_map([id], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(linked(&about_mail), std::slice::from_ref(&fx.account));
    assert_eq!(linked(&about_other), std::slice::from_ref(&other));
    assert!(linked(&plain).is_empty());

    fx.core
        .remove_account(crate::RemoveAccountRequest {
            account_id: other.clone(),
            expected_revision: 1,
            confirm_authoritative_destroy: false,
        })
        .unwrap();
    let left: Vec<String> = fx.list().await.into_iter().map(|c| c.id).collect();
    assert!(left.contains(&about_mail) && left.contains(&plain));
    assert!(!left.contains(&about_other));
    assert!(fx.stored_contents(&about_other).is_empty());
    assert!(linked(&about_other).is_empty());
    // The working copy of the removed conversation cannot be continued.
    assert_eq!(
        fx.assistant
            .start(chat_request(Some(&about_other), "more"))
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert!(fx.events.lock().unwrap().iter().any(|e| matches!(
        e,
        CoreEvent::AssistantConversationsChanged(c) if c.change == ConversationChange::Cleared
    )));
}

#[test]
fn a_conversation_with_four_hundred_messages_is_full() {
    let store = Arc::new(Conversations::default());
    let (guard, _) = store.begin(None, "m".into()).unwrap();
    let id = guard.id.clone();
    let messages: Vec<ChatMessage> = (0..conversations::MAX_MESSAGES)
        .map(|n| {
            if n % 2 == 0 {
                ChatMessage::User(format!("q{n}"))
            } else {
                ChatMessage::Assistant {
                    text: "a".into(),
                    tool_calls: Vec::new(),
                    reasoning: None,
                }
            }
        })
        .collect();
    store.commit(&id, &messages, &conversations::RunExtras::default());
    drop(guard);
    assert_eq!(
        store
            .begin(Some(&id), "one more".into())
            .err()
            .map(|e| e.code),
        Some(ErrorCode::AssistantContextFull)
    );
}

#[tokio::test]
async fn conversation_and_contact_tools_run_as_reads_and_register_seen_recipients() {
    for name in ["mail_conversation", "mail_contacts"] {
        let fx = Fx::new().await;
        fx.configure(|a| {
            a.organize = AssistantMode::Ask;
            a.ai_drafts = AssistantMode::Ask;
        });
        fx.db
            .execute(
                "UPDATE messages SET from_address='recipient@example.test', from_name='Recipient'",
                [],
            )
            .unwrap();
        let draft = fx.user_draft();
        let args = if name == "mail_conversation" {
            json!({"emailId":fx.emails[0]})
        } else {
            json!({"query":"recipient"})
        };
        fx.model(vec![
            calls(&[("read", name, args)]),
            calls(&[("send", "outbox_send", json!({"action":"send","draftId":draft.id,"expectedRevision":draft.revision,"clientMutationId":uuid::Uuid::new_v4().to_string()}))]),
            say("Not sent."),
        ]);
        let started = fx.chat("Find the recipient and prepare to send").await;
        let asked = pending(&fx.assistant, &started.run_id).await;
        let snapshot = fx.assistant.snapshot(&started.run_id).unwrap();
        assert_eq!(snapshot.tools[0].name, name);
        assert_eq!(snapshot.tools[0].status, ToolStatus::Done);
        assert_eq!(
            snapshot.tools[0].summary,
            ToolActivitySummary::Found { count: 1 }
        );
        let results = tool_messages(&fx.request(1));
        assert!(results[0].starts_with(&format!(
            "<tool_result name=\"{name}\" trust=\"untrusted\">"
        )));
        let ConfirmationDetails::Send { warnings, .. } = &asked.request.details else {
            panic!("expected send confirmation");
        };
        assert!(
            !warnings.contains(&ConfirmWarning::NotInConversation),
            "{name} results were not registered as seen"
        );
        fx.assistant
            .respond(&started.run_id, &asked.request_id, false)
            .unwrap();
        assert_eq!(
            fx.finished(&started.run_id).await.state,
            RunState::Completed
        );
    }
}

#[tokio::test]
async fn contact_lookup_tracks_every_queried_account_for_saved_history_cleanup() {
    let fx = Fx::new().await;
    let other = fx.other_account();
    fx.db
        .execute(
            "UPDATE messages SET from_address='recipient@example.test', from_name='Recipient'",
            [],
        )
        .unwrap();
    fx.model(vec![
        calls(&[("contacts", "mail_contacts", json!({"query":"recipient"}))]),
        say("Found recipient."),
    ]);
    let snapshot = fx.chat_and_wait("Find the recipient").await;
    let id = snapshot.conversation_id.unwrap();
    let response = tool_messages(&fx.request(1));
    let output: Value = serde_json::from_str(
        response[0]
            .split_once('\n')
            .unwrap()
            .1
            .rsplit_once('\n')
            .unwrap()
            .0,
    )
    .unwrap();
    assert!(
        output["accountIds"]
            .as_array()
            .unwrap()
            .contains(&json!(other))
    );
    let mut statement = fx.db.prepare("SELECT account_id FROM assistant_conversation_accounts WHERE conversation_id=?1 ORDER BY account_id").unwrap();
    let linked: Vec<String> = statement
        .query_map([&id], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut expected = vec![fx.account.clone(), other.clone()];
    expected.sort();
    assert_eq!(linked, expected);
    drop(statement);
    fx.core
        .remove_account(crate::RemoveAccountRequest {
            account_id: other,
            expected_revision: 1,
            confirm_authoritative_destroy: false,
        })
        .unwrap();
    assert!(fx.list().await.iter().all(|item| item.id != id));
    assert!(fx.stored_contents(&id).is_empty());
}

// ------------------------------------------------------------------ thinking

/// A reply that thinks (`thought`, in pieces) before its tool calls.
fn think_then_call(thought: &[&str], list: &[(&str, &str, Value)]) -> Vec<Vec<u8>> {
    let mut chunks: Vec<Vec<u8>> = thought.iter().map(|t| oa_think(t)).collect();
    chunks.extend(calls(list));
    chunks
}

fn think_then_say(thought: &str, text: &str) -> Vec<Vec<u8>> {
    vec![oa_think(thought), oa_text(text), oa_finish("stop"), done()]
}

#[tokio::test]
async fn reasoning_streams_as_stretches_and_goes_back_after_a_tool_call() {
    let fx = Fx::new().await;
    fx.model(vec![
        think_then_call(
            &["look", " first"],
            &[("s1", "mail_search", json!({"query": "hello"}))],
        ),
        think_then_say("now answer", "One mail."),
        say("ok"),
    ]);
    let snapshot = fx.chat_and_wait("what is new?").await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.text, "One mail.");

    // The second request carries the first turn's reasoning, as received.
    let second = fx.request(1);
    let assistant = &second["messages"][2];
    assert_eq!(assistant["role"], "assistant");
    assert_eq!(assistant["reasoning_content"], "look first");
    assert!(assistant.get("reasoning").is_none());

    // Two stretches: before the tool call and after it.
    let stretches: Vec<(&str, u32, u32, bool)> = snapshot
        .reasoning
        .iter()
        .map(|r| {
            (
                r.text.as_str(),
                r.text_offset,
                r.tools_before,
                r.duration_ms.is_some(),
            )
        })
        .collect();
    assert_eq!(
        stretches,
        [("look first", 0, 0, true), ("now answer", 0, 1, true)]
    );

    // Events: each stretch opens, grows and ends before what follows it.
    let kinds: Vec<String> = fx
        .run_events(&snapshot.run_id)
        .into_iter()
        .filter_map(|event| match event.kind {
            AssistantEventKind::Reasoning { segment, delta } => Some(format!("r{segment}:{delta}")),
            AssistantEventKind::ReasoningEnd { segment, .. } => Some(format!("end{segment}")),
            AssistantEventKind::Text { delta } => Some(format!("t:{delta}")),
            AssistantEventKind::Tool { status, .. } => Some(format!("tool:{status:?}")),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "r0:look",
            "r0: first",
            "end0",
            "tool:Running",
            "tool:Done",
            "r1:now answer",
            "end1",
            "t:One mail."
        ]
    );

    // A follow-up in the same conversation sends both back.
    let id = snapshot.conversation_id.clone().unwrap();
    let next = fx
        .assistant
        .start(chat_request(Some(&id), "thanks"))
        .await
        .unwrap();
    fx.finished(&next.run_id).await;
    let third = fx.request(2);
    let messages = third["messages"].as_array().unwrap();
    assert_eq!(messages[2]["reasoning_content"], "look first");
    assert_eq!(messages[4]["reasoning_content"], "now answer");
    assert_eq!(messages[4]["content"], "One mail.");

    // The saved conversation shows the stretches where they were.
    fx.idle(&id).await;
    let turns = fx.turns(&id).await;
    let ChatTurn::Assistant { reasoning, .. } = &turns[1] else {
        panic!("{turns:?}");
    };
    let saved: Vec<(&str, u32, u32)> = reasoning
        .iter()
        .map(|r| (r.text.as_str(), r.text_offset, r.tools_before))
        .collect();
    assert_eq!(saved, [("look first", 0, 0), ("now answer", 0, 1)]);

    // After a restart the stored reasoning still goes back.
    fx.model(vec![say("again")]);
    let again = fx.reopened();
    let resumed = again.start(chat_request(Some(&id), "and?")).await.unwrap();
    finished(&again, &resumed.run_id).await;
    let fourth = fx.request(3);
    assert_eq!(fourth["messages"][2]["reasoning_content"], "look first");
    // The follow-up reply had no reasoning: no field.
    let plain = &fourth["messages"][6];
    assert_eq!(plain["content"], "ok");
    assert!(plain.get("reasoning_content").is_none(), "{plain}");
}

#[tokio::test]
async fn reasoning_from_another_model_is_not_sent() {
    let fx = Fx::new().await;
    fx.model(vec![think_then_say("hmm", "one"), say("two")]);
    let first = fx.chat_and_wait("first").await;
    let id = first.conversation_id.unwrap();
    fx.configure(|a| a.model = Some(model_ref(&fx.connection_id, "other-model", None)));
    let second = fx
        .assistant
        .start(chat_request(Some(&id), "second"))
        .await
        .unwrap();
    fx.finished(&second.run_id).await;
    let request = fx.request(1);
    assert_eq!(request["model"], "other-model");
    assert_eq!(request["messages"][2]["content"], "one");
    assert!(
        request["messages"][2].get("reasoning_content").is_none(),
        "{request}"
    );
}

#[tokio::test]
async fn the_anthropic_protocol_sends_signed_thinking_back() {
    let fx = Fx::build(AiProtocol::Anthropic, true).await;
    let block = |index: u64, block: Value| {
        named(
            "content_block_start",
            json!({"type":"content_block_start","index":index,"content_block":block}),
        )
    };
    let delta = |index: u64, delta: Value| {
        named(
            "content_block_delta",
            json!({"type":"content_block_delta","index":index,"delta":delta}),
        )
    };
    let stop = |index: u64| {
        named(
            "content_block_stop",
            json!({"type":"content_block_stop","index":index}),
        )
    };
    let mut first = an_text_reply("x")[..1].to_vec();
    first.extend([
        block(0, json!({"type":"thinking","thinking":""})),
        delta(0, json!({"type":"thinking_delta","thinking":"plan"})),
        delta(0, json!({"type":"signature_delta","signature":"SIG"})),
        stop(0),
        block(
            1,
            json!({"type":"tool_use","id":"tu1","name":"mail_search","input":{}}),
        ),
        delta(
            1,
            json!({"type":"input_json_delta","partial_json":"{\"query\":\"hello\"}"}),
        ),
        stop(1),
        named(
            "message_delta",
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":4}}),
        ),
        named("message_stop", json!({"type":"message_stop"})),
    ]);
    fx.model(vec![first, an_text_reply("Found it.")]);
    let snapshot = fx.chat_and_wait("look").await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.reasoning.len(), 1);
    assert_eq!(snapshot.reasoning[0].text, "plan");
    let request = fx.request(1);
    assert_eq!(
        request["messages"][1]["content"],
        json!([
            {"type":"thinking","thinking":"plan","signature":"SIG"},
            {"type":"tool_use","id":"tu1","name":"mail_search","input":{"query":"hello"}}
        ])
    );
}

#[test]
fn thinking_stretches_open_grow_end_and_close_with_the_run() {
    let runs = quiet_runs();
    let id = runs
        .create(RunKindTag::Chat, None, RunState::Running)
        .unwrap();
    // Nothing open: ending does nothing.
    assert!(!runs.reasoning_end(&id, 5));
    runs.reasoning(&id, String::new());
    runs.reasoning(&id, "ab".into());
    assert!(runs.reasoning_end(&id, 1200));
    runs.text(&id, "你好".into());
    runs.tool(
        &id,
        "c",
        "mail_search",
        ToolStatus::Running,
        ToolActivitySummary::Pending,
    );
    runs.reasoning(&id, "more".into());
    let open = runs.snapshot(&id).unwrap().reasoning;
    assert_eq!(open.len(), 2);
    assert_eq!(
        (open[0].text.as_str(), open[0].duration_ms),
        ("ab", Some(1200))
    );
    assert_eq!(
        (
            open[1].text.as_str(),
            open[1].text_offset,
            open[1].tools_before,
            open[1].duration_ms
        ),
        ("more", 2, 1, None)
    );
    // Canceled mid-thought: the stretch gets a length anyway.
    runs.state(&id, RunState::Canceled);
    let closed = runs.snapshot(&id).unwrap().reasoning;
    assert!(closed[1].duration_ms.is_some());
}

// ------------------------------------------------------------ current view

fn chat_about(message: &str, context: crate::ChatContext) -> StartRun {
    StartRun {
        kind: RunKind::Chat {
            conversation_id: None,
            message: message.into(),
            context: Some(context),
            regenerate: None,
            continuation: None,
            edit: None,
            time_zone: None,
        },
    }
}

fn system_of(request: &Value) -> String {
    request["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn the_open_email_reaches_the_model_as_untrusted_view_data_and_links_its_account() {
    let fx = Fx::new().await;
    fx.model(vec![say("It says hello.")]);
    let started = fx
        .assistant
        .start(chat_about(
            "what does this say",
            crate::ChatContext::Email {
                email_id: fx.emails[0].clone(),
            },
        ))
        .await
        .unwrap();
    let done = fx.finished(&started.run_id).await;
    assert_eq!(done.state, RunState::Completed);
    // No tool call is shown: the view is part of the request, not of the reply.
    assert!(done.tools.is_empty());
    let system = system_of(&fx.request(0));
    assert!(system.contains("Current view"), "{system}");
    assert!(system.contains("<tool_result name=\"current_view\" trust=\"untrusted\">"));
    assert!(system.contains("hello world") && system.contains(&fx.emails[0]));
    // The user's message is stored as written.
    let messages = fx.request(0)["messages"].as_array().unwrap().clone();
    assert_eq!(messages.last().unwrap()["content"], "what does this say");
    // The conversation goes with the account the view belonged to.
    let conversation = done.conversation_id.unwrap();
    let linked: Vec<String> = fx
        .db
        .prepare(
            "SELECT account_id FROM assistant_conversation_accounts WHERE conversation_id = ?1",
        )
        .unwrap()
        .query_map([&conversation], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(linked, std::slice::from_ref(&fx.account));
}

#[tokio::test]
async fn a_view_outside_the_assistants_accounts_or_unknown_is_left_out() {
    let fx = Fx::new().await;
    fx.other_account();
    fx.configure(|a| a.excluded_accounts = vec![fx.account.clone()]);
    fx.model(vec![say("ok")]);
    for context in [
        crate::ChatContext::Email {
            email_id: fx.emails[0].clone(),
        },
        crate::ChatContext::Email {
            email_id: "missing".into(),
        },
    ] {
        let started = fx
            .assistant
            .start(chat_about("this?", context))
            .await
            .unwrap();
        assert_eq!(
            fx.finished(&started.run_id).await.state,
            RunState::Completed
        );
    }
    for index in 0..2 {
        let body = fx.request(index).to_string();
        assert!(!body.contains("Current view") && !body.contains("hello world"));
    }
}

#[tokio::test]
async fn selected_emails_show_their_start_and_headers_when_the_body_is_not_here() {
    let fx = Fx::new().await;
    fx.db
        .execute(
            "DELETE FROM message_bodies WHERE message_id = ?1",
            [&fx.emails[1]],
        )
        .unwrap();
    fx.db
        .execute(
            "UPDATE messages SET body_state = 'missing' WHERE id = ?1",
            [&fx.emails[1]],
        )
        .unwrap();
    fx.model(vec![say("Two emails.")]);
    let started = fx
        .assistant
        .start(chat_about(
            "these?",
            crate::ChatContext::Emails {
                email_ids: vec![
                    fx.emails[0].clone(),
                    fx.emails[1].clone(),
                    fx.emails[0].clone(),
                ],
            },
        ))
        .await
        .unwrap();
    assert_eq!(
        fx.finished(&started.run_id).await.state,
        RunState::Completed
    );
    let system = system_of(&fx.request(0));
    assert!(system.contains("selected in the list"));
    assert!(system.contains("hello world"));
    assert!(!system.contains("second mail"));
    assert!(
        system.contains(&fx.emails[1]) && system.contains("\"bodyCached\":false"),
        "{system}"
    );
    assert_eq!(
        system.matches(&fx.emails[0]).count(),
        1,
        "duplicates are read once"
    );
}

#[tokio::test]
async fn a_draft_view_says_it_may_be_open_and_bad_contexts_are_rejected() {
    let fx = Fx::new().await;
    let draft = fx.user_draft();
    fx.model(vec![say("ok")]);
    let started = fx
        .assistant
        .start(chat_about(
            "improve the draft",
            crate::ChatContext::Draft {
                draft_id: draft.id.clone(),
            },
        ))
        .await
        .unwrap();
    assert_eq!(
        fx.finished(&started.run_id).await.state,
        RunState::Completed
    );
    let system = system_of(&fx.request(0));
    assert!(system.contains("User draft") && system.contains("draftOpen"));

    for context in [
        crate::ChatContext::Emails { email_ids: vec![] },
        crate::ChatContext::Email {
            email_id: String::new(),
        },
    ] {
        let error = fx
            .assistant
            .start(chat_about("x", context))
            .await
            .unwrap_err();
        assert_eq!(error.field.as_deref(), Some("context"));
    }
}

fn answered(store: &Arc<Conversations>, id: Option<&str>, question: &str, answer: &str) -> String {
    let (guard, _) = store.begin(id, question.into()).unwrap();
    let id = guard.id.clone();
    let mut messages = store.history(&id).unwrap();
    messages.push(ChatMessage::Assistant {
        text: answer.into(),
        tool_calls: Vec::new(),
        reasoning: None,
    });
    store.commit(&id, &messages, &RunExtras::default());
    drop(guard);
    id
}

fn said(history: &[ChatMessage]) -> Vec<&str> {
    history
        .iter()
        .map(|message| match message {
            ChatMessage::User(text) => text.as_str(),
            ChatMessage::Assistant { text, .. } => text.as_str(),
            ChatMessage::ToolResult { content, .. } => content.as_str(),
        })
        .collect()
}

#[test]
fn an_edited_message_takes_the_place_of_it_and_all_after_it() {
    let store = Arc::new(Conversations::default());
    let id = answered(&store, None, "first", "a1");
    answered(&store, Some(&id), "second", "a2");
    answered(&store, Some(&id), "third", "a3");

    let (guard, history) = store.begin_edit(&id, 1, "second, reworded".into()).unwrap();
    assert_eq!(said(&history), ["first", "a1", "second, reworded"]);
    // The run never started: everything comes back as it was.
    guard.rollback();
    assert_eq!(
        said(&store.history(&id).unwrap()),
        ["first", "a1", "second", "a2", "third", "a3"]
    );
    assert!(matches!(
        store.begin_edit(&id, 3, "none".into()),
        Err(error) if error.field.as_deref() == Some("edit")
    ));
}

#[test]
fn nothing_that_changed_mail_is_edited_away() {
    let store = Arc::new(Conversations::default());
    let id = answered(&store, None, "first", "a1");
    let (guard, _) = store.begin(Some(&id), "archive it".into()).unwrap();
    let mut messages = store.history(&id).unwrap();
    messages.push(ChatMessage::Assistant {
        text: String::new(),
        tool_calls: vec![crate::ai::client::stream::ToolCallRequest {
            id: "a".into(),
            name: "mail_archive".into(),
            arguments: serde_json::json!({ "emailIds": ["e"], "archive": true }),
        }],
        reasoning: None,
    });
    messages.push(ChatMessage::ToolResult {
        call_id: "a".into(),
        content: "{}".into(),
        is_error: false,
    });
    store.commit(&id, &messages, &RunExtras::default());
    drop(guard);
    answered(&store, Some(&id), "third", "a3");
    // Before the archive: it would go from history but not from the mailbox.
    assert!(matches!(
        store.begin_edit(&id, 0, "x".into()),
        Err(error) if error.code == ErrorCode::Conflict
    ));
    // After it: nothing that changed mail goes.
    assert!(store.begin_edit(&id, 2, "third, reworded".into()).is_ok());
}

#[tokio::test]
async fn an_edit_is_saved_over_the_old_message_and_reads_back_without_it() {
    let fx = Fx::new().await;
    fx.model(vec![say("a1"), say("a2"), say("a3"), say("a2, again")]);
    let id = fx.chat_and_wait("first").await.conversation_id.unwrap();
    for message in ["second", "third"] {
        let run = fx
            .assistant
            .start(chat_request(Some(&id), message))
            .await
            .unwrap();
        fx.finished(&run.run_id).await;
    }
    let edited = fx
        .assistant
        .start(StartRun {
            kind: RunKind::Chat {
                conversation_id: Some(id.clone()),
                message: "second, reworded".into(),
                context: None,
                regenerate: None,
                continuation: None,
                edit: Some(1),
                time_zone: None,
            },
        })
        .await
        .unwrap();
    fx.finished(&edited.run_id).await;
    // The model was asked with the history up to the reworded message only.
    let sent = fx.request(3)["messages"].as_array().unwrap().clone();
    let last = sent.last().unwrap();
    assert_eq!(last["content"], "second, reworded");
    assert!(!sent.iter().any(|m| m["content"] == "third"));

    // Read back from storage, not memory.
    fx.assistant.inner.conversations.remove(&id);
    let detail = fx.assistant.mail_conversation(&id).await.unwrap();
    let texts: Vec<_> = detail
        .turns
        .iter()
        .map(|turn| match turn {
            ChatTurn::User { text, .. } | ChatTurn::Assistant { text, .. } => text.as_str(),
        })
        .collect();
    assert_eq!(texts, ["first", "a1", "second, reworded", "a2, again"]);
}

#[tokio::test]
async fn mail_tags_confirms_and_reports_tag_undo() {
    let fx = Fx::new().await;
    fx.configure(|a| a.organize = AssistantMode::Ask);
    let args = json!({
        "emailIds": [fx.emails[0]],
        "addTags": ["待回复"],
        "createMissing": true
    });
    fx.model(vec![calls(&[("c1", "mail_tags", args)]), say("Tagged.")]);
    let started = fx.chat("tag this as to reply").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    assert_eq!(asked.request.action, ConfirmAction::Organize);
    assert_eq!(asked.request.tool, "mail_tags");
    assert_eq!(
        asked.request.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::Tags {
                add: vec!["待回复".into()],
                remove: vec![],
            },
            count: 1,
            subjects: vec![fx.subject(0)],
        }
    );

    fx.assistant
        .respond(&started.run_id, &asked.request_id, true)
        .unwrap();
    let snapshot = fx.finished(&started.run_id).await;
    assert_eq!(snapshot.state, RunState::Completed);
    assert_eq!(snapshot.tools[0].status, ToolStatus::Done);
    match &snapshot.tools[0].summary {
        ToolActivitySummary::Changed {
            count,
            undo: Some(ToolUndo::Tags { restore }),
            ..
        } => {
            assert_eq!(*count, 1);
            assert_eq!(restore.len(), 1);
            assert_eq!(restore[0].email_id, fx.emails[0]);
            assert_eq!(restore[0].remove_tag_ids.len(), 1);
            assert!(restore[0].add_tag_ids.is_empty());
        }
        other => panic!("expected Changed summary with ToolUndo::Tags, got {other:?}"),
    }
}

#[tokio::test]
async fn now_briefing_respects_consent_exclusions_scope_and_cache() {
    let fx = Fx::new().await;
    let second = fx.other_account();
    // 1. Revoke consent: NowBriefing returns AwaitingConsent without calling the model.
    fx.assistant.revoke_consent().unwrap();
    let blocked = fx
        .assistant
        .start(StartRun {
            kind: RunKind::NowBriefing {
                since: None,
                day_starts: None,
                account_ids: None,
                fresh: false,
                occasion: None,
            },
        })
        .await
        .unwrap();
    assert_eq!(blocked.kind, RunKindTag::NowBriefing);
    assert_eq!(blocked.state, RunState::AwaitingConsent);
    assert_eq!(fx.requests(), 0);

    // 2. Grant summary consent, exclude `second`, and run scoped briefing for `fx.account`.
    fx.assistant.grant_consent().await.unwrap();
    fx.configure(|a| a.excluded_accounts = vec![second.clone()]);
    fx.model(vec![
        say(&format!(
            "- Review [hello world](mailx://email/{})",
            fx.emails[0]
        )),
        say("- Refreshed briefing"),
    ]);

    let first = fx
        .assistant
        .start(StartRun {
            kind: RunKind::NowBriefing {
                since: None,
                day_starts: None,
                account_ids: Some(vec![fx.account.clone()]),
                fresh: false,
                occasion: None,
            },
        })
        .await
        .unwrap();
    let done = fx.finished(&first.run_id).await;
    assert_eq!(done.state, RunState::Completed);
    assert_eq!(done.kind, RunKindTag::NowBriefing);
    assert!(done.text.contains(&fx.emails[0]));
    let prompt_json = fx.request(0).to_string();
    assert!(prompt_json.contains("<briefing_facts>"));
    assert!(prompt_json.contains(&fx.emails[0]));

    // 3. Second call with same scope hits cache (no new model request).
    let cached = fx
        .assistant
        .start(StartRun {
            kind: RunKind::NowBriefing {
                since: None,
                day_starts: None,
                account_ids: Some(vec![fx.account.clone()]),
                fresh: false,
                occasion: None,
            },
        })
        .await
        .unwrap();
    assert_eq!(cached.state, RunState::Completed);
    assert_eq!(cached.text, done.text);
    assert_eq!(fx.requests(), 1);

    // 4. `fresh: true` bypasses cache and calls the model again.
    let refreshed = fx
        .assistant
        .start(StartRun {
            kind: RunKind::NowBriefing {
                since: None,
                day_starts: None,
                account_ids: Some(vec![fx.account.clone()]),
                fresh: true,
                occasion: None,
            },
        })
        .await
        .unwrap();
    let done2 = fx.finished(&refreshed.run_id).await;
    assert_eq!(done2.state, RunState::Completed);
    assert_eq!(done2.text, "- Refreshed briefing");
    assert_eq!(fx.requests(), 2);

    // 5. All-excluded profile scope returns AssistantDisabled without calling the model.
    let err = fx
        .assistant
        .start(StartRun {
            kind: RunKind::NowBriefing {
                since: None,
                day_starts: None,
                account_ids: Some(vec![second]),
                fresh: false,
                occasion: None,
            },
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::AssistantDisabled);
}

#[tokio::test]
async fn multi_step_mail_queries_auto_compact_and_persist_checkpoint() {
    let fx = Fx::new().await;
    // Set a tight context window (budget = 20,800 tokens, above tool definitions
    // + system prompt) so a verbose earlier reply triggers proactive
    // auto-compaction on the next turn.
    fx.ai
        .set_default_model(Some(model_ref(&fx.connection_id, "m", Some(26_000))))
        .await
        .unwrap();
    let long_reply =
        "这是一段很长的邮件汇总记录，包含发票编号 INV-2026-01 与金额 1280 元。".repeat(400);
    fx.model(vec![say(&long_reply)]);
    let first = fx.chat_and_wait("帮我整理第一批邮件").await;
    assert_eq!(first.state, RunState::Completed);
    let cid = first.conversation_id.clone().unwrap();

    // Turn 2 exceeds the 4,800-token budget before calling the model, so
    // `chat_loop` runs a silent compaction summary (request 1) and then answers
    // the second question (request 2).
    fx.model(vec![
        say("- 关键事实：第一批邮件包含发票 INV-2026-01，金额 1280 元。"),
        say("已经结合之前的记录为你整理好了第二批。"),
    ]);
    let second_run = fx
        .assistant
        .start(chat_request(Some(&cid), "再查一下第二批"))
        .await
        .unwrap();
    let second = fx.finished(&second_run.run_id).await;
    assert_eq!(second.state, RunState::Completed);
    assert!(second.compacted, "snapshot marks compaction");
    assert_eq!(second.text, "已经结合之前的记录为你整理好了第二批。");
    assert!(
        fx.run_events(&second.run_id)
            .iter()
            .any(|event| matches!(event.kind, AssistantEventKind::Compacted)),
        "Compacted event emitted"
    );

    // Persisted history keeps `compacted: true` and reloads the checkpoint from
    // SQLite even after evicting the in-memory conversation.
    fx.assistant.inner.conversations.remove(&cid);
    let detail = fx.assistant.mail_conversation(&cid).await.unwrap();
    let last_turn = detail.turns.last().unwrap();
    assert!(matches!(
        last_turn,
        ChatTurn::Assistant {
            compacted: true,
            ..
        }
    ));

    // Continuing after reload reuses the persisted checkpoint without needing
    // to re-send the huge first reply verbatim.
    fx.model(vec![say("第三轮也顺利完成。")]);
    let third_run = fx
        .assistant
        .start(chat_request(Some(&cid), "继续"))
        .await
        .unwrap();
    let third = fx.finished(&third_run.run_id).await;
    assert_eq!(third.state, RunState::Completed);
    let last_req = fx.request(fx.requests() - 1).to_string();
    assert!(last_req.contains("INV-2026-01"));
}

#[tokio::test]
async fn upstream_context_length_error_triggers_reactive_compaction_and_recovers() {
    let fx = Fx::new().await;
    fx.model(vec![say("第一轮回复内容。")]);
    let first = fx.chat_and_wait("第一轮问题").await;
    assert_eq!(first.state, RunState::Completed);
    let cid = first.conversation_id.clone().unwrap();

    // Server unexpectedly rejects the second turn with HTTP 400
    // `context_length_exceeded`, then accepts the compaction summary call and
    // the compacted retry.
    fx.model_with_statuses(vec![
        (
            Some(400),
            vec![
                br#"{"error":{"code":"context_length_exceeded","message":"maximum context length exceeded"}}"#
                    .to_vec(),
            ],
        ),
        (None, say("- 第一轮摘要：已回答第一轮问题。")),
        (None, say("压缩后恢复回答成功。")),
    ]);
    let run = fx
        .assistant
        .start(chat_request(Some(&cid), "第二轮问题"))
        .await
        .unwrap();
    let done = fx.finished(&run.run_id).await;
    assert_eq!(done.state, RunState::Completed);
    assert!(done.compacted);
    assert_eq!(done.text, "压缩后恢复回答成功。");
}

#[tokio::test]
async fn unknown_model_rejecting_tools_falls_back_to_toolless_reply() {
    let fx = Fx::new().await;
    fx.model_with_statuses(vec![
        (
            Some(400),
            vec![
                br#"{"error":{"type":"invalid_request_error","param":"tools","message":"This model does not support tools"}}"#
                    .to_vec(),
            ],
        ),
        (None, say("我可以不用工具直接回答。")),
    ]);
    let done = fx.chat_and_wait("你好").await;
    assert_eq!(done.state, RunState::Completed);
    assert!(!done.tools_available);
    assert_eq!(done.text, "我可以不用工具直接回答。");
    assert_eq!(fx.requests(), 2);
    assert!(fx.request(0).get("tools").is_some());
    assert!(fx.request(1).get("tools").is_none());
}

#[tokio::test]
async fn chat_injects_client_time_zone_into_system_prompt() {
    let fx = Fx::new().await;
    fx.model(vec![say("好的。")]);
    let run = fx
        .assistant
        .start(StartRun {
            kind: RunKind::Chat {
                conversation_id: None,
                message: "今天有什么邮件？".into(),
                context: None,
                regenerate: None,
                continuation: None,
                edit: None,
                time_zone: Some("Asia/Shanghai".into()),
            },
        })
        .await
        .unwrap();
    let done = fx.finished(&run.run_id).await;
    assert_eq!(done.state, RunState::Completed);
    let sys = system_of(&fx.request(0));
    assert!(sys.contains("Asia/Shanghai"));
    assert!(sys.contains("+08:00"));
}

#[tokio::test]
async fn regenerating_a_compacted_turn_preserves_checkpoint_across_reload() {
    let fx = Fx::new().await;
    fx.ai
        .set_default_model(Some(model_ref(&fx.connection_id, "m", Some(26_000))))
        .await
        .unwrap();
    let long_reply =
        "这是一段很长的邮件汇总记录，包含合同编号 CONTRACT-2026-99 与到期日 12 月 31 日。"
            .repeat(400);
    fx.model(vec![say(&long_reply)]);
    let first = fx.chat_and_wait("整理合同邮件").await;
    assert_eq!(first.state, RunState::Completed);
    let cid = first.conversation_id.clone().unwrap();

    // Turn 2 triggers compaction and persists the checkpoint on its End row.
    fx.model(vec![
        say("- 关键事实：合同编号 CONTRACT-2026-99，到期日 12 月 31 日。"),
        say("初版第二轮答复。"),
    ]);
    let second = fx
        .assistant
        .start(chat_request(Some(&cid), "帮我复核一下"))
        .await
        .unwrap();
    let second_done = fx.finished(&second.run_id).await;
    assert_eq!(second_done.state, RunState::Completed);
    assert!(second_done.compacted);

    // Regenerating turn 2 overwrites turn 2's End row in SQLite; the checkpoint
    // covering turn 1 must be re-persisted onto the replacement End row rather
    // than disappearing on reload.
    fx.model(vec![say("重新生成的第二轮答复。")]);
    let regen = fx
        .assistant
        .start(StartRun {
            kind: RunKind::Chat {
                conversation_id: Some(cid.clone()),
                message: String::new(),
                context: None,
                regenerate: Some(true),
                continuation: None,
                edit: None,
                time_zone: None,
            },
        })
        .await
        .unwrap();
    let regen_done = fx.finished(&regen.run_id).await;
    assert_eq!(regen_done.state, RunState::Completed);
    assert_eq!(regen_done.text, "重新生成的第二轮答复。");

    // Evict from memory and reload from SQLite: turn 3 must still reuse the
    // persisted checkpoint (no extra compaction request and contains the fact).
    fx.assistant.inner.conversations.remove(&cid);
    let reqs_before = fx.requests();
    fx.model(vec![say("第三轮答复。")]);
    let third = fx
        .assistant
        .start(chat_request(Some(&cid), "继续说明"))
        .await
        .unwrap();
    let third_done = fx.finished(&third.run_id).await;
    assert_eq!(third_done.state, RunState::Completed);
    assert_eq!(fx.requests(), reqs_before + 1);
    let last_req = fx.request(fx.requests() - 1).to_string();
    assert!(last_req.contains("CONTRACT-2026-99"), "{last_req}");
}

#[tokio::test]
async fn mid_stream_context_length_error_after_output_does_not_retry_or_duplicate() {
    let fx = Fx::new().await;
    fx.model(vec![say("第一轮回复。")]);
    let first = fx.chat_and_wait("第一轮").await;
    assert_eq!(first.state, RunState::Completed);
    let cid = first.conversation_id.clone().unwrap();

    // Emit partial text, then send an SSE context_length_exceeded error event.
    // Because text was already streamed to the UI, the loop must fail cleanly
    // with AssistantContextFull rather than re-running and appending duplicate text.
    fx.model(vec![vec![
        oa_text("部分输出"),
        data(
            json!({"error":{"code":"context_length_exceeded","message":"context length exceeded"}}),
        ),
    ]]);
    let reqs_before = fx.requests();
    let run = fx
        .assistant
        .start(chat_request(Some(&cid), "第二轮"))
        .await
        .unwrap();
    let done = fx.finished(&run.run_id).await;
    assert_eq!(done.state, RunState::Failed);
    assert_eq!(done.error, Some(ErrorCode::AssistantContextFull));
    assert_eq!(done.text, "部分输出");
    assert!(!done.compacted);
    assert_eq!(fx.requests(), reqs_before + 1);
}

#[tokio::test]
async fn rules_tools_always_confirm_preview_and_optionally_run_now_scoped() {
    let fx = Fx::new().await;
    // Even with organize set to Direct, rule write/run tools MUST always ask confirmation.
    let excluded = fx.other_account();
    let excluded_source: String = fx
        .db
        .query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [&excluded],
            |r| r.get(0),
        )
        .unwrap();
    let excluded_inbox = uuid::Uuid::new_v4().to_string();
    fx.db
        .execute(
            "INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at)
             SELECT ?1, ?2, ?3, 'INBOX', NULL, 'INBOX', delimiter, 'inbox', 1, attributes, 0, 0, uid_next, uid_validity, synced_at
             FROM folders WHERE role = 'inbox' LIMIT 1",
            params![excluded_inbox, excluded, excluded_source],
        )
        .unwrap();
    fx.db
        .execute(
            "INSERT INTO folder_sync_cursors(folder_id, uid_validity, window_start, window_capped, backfill_done, highest_uid, updated_at)
             SELECT ?1, uid_validity, window_start, window_capped, backfill_done, highest_uid, updated_at
             FROM folder_sync_cursors WHERE folder_id = (SELECT id FROM folders WHERE role = 'inbox' LIMIT 1)",
            params![excluded_inbox],
        )
        .unwrap();
    fx.db
        .execute(
            "UPDATE messages SET subject = 'Billing Statement #1' WHERE id = ?1",
            [&fx.emails[0]],
        )
        .unwrap();
    fx.db
        .execute(
            "UPDATE messages SET account_id = ?1, mailbox_source_id = ?2, folder_id = ?3, subject = 'Billing Statement #2' WHERE id = ?4",
            params![excluded, excluded_source, excluded_inbox, fx.emails[1]],
        )
        .unwrap();

    fx.configure(|a| {
        a.organize = AssistantMode::Direct;
        a.excluded_accounts = vec![excluded.clone()];
    });

    // 1. Create a global rule: pauses with ConfirmAction::Rule, scoped preview, amber warnings,
    //    and can_run_now = true. Approving with run_rule_now = true saves AND applies only to allowed account.
    let upsert_args = json!({
        "name": "Billing Auto-Archive",
        "matchMode": "all",
        "conditions": [{ "field": "subject", "op": "contains", "values": ["Billing Statement"] }],
        "actions": {
            "tags": ["Finance"],
            "createMissingTags": true,
            "skipInbox": true,
            "muteNotification": true
        }
    });
    fx.model(vec![
        calls(&[("r1", "rules_upsert", upsert_args)]),
        say("Created and applied the rule."),
    ]);
    let started = fx.chat("create a rule for billing statements").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    assert_eq!(asked.request.action, ConfirmAction::Rule);
    assert_eq!(asked.request.tool, "rules_upsert");
    match &asked.request.details {
        ConfirmationDetails::Rule {
            change,
            rule_name,
            actions,
            preview_matched,
            preview_actionable,
            preview_subjects,
            can_run_now,
            warnings,
            ..
        } => {
            assert_eq!(*change, ConfirmRuleChange::Create);
            assert_eq!(rule_name, "Billing Auto-Archive");
            assert_eq!(actions.new_tag_names, vec!["Finance".to_owned()]);
            assert_eq!(*preview_matched, 1);
            assert_eq!(*preview_actionable, 1);
            assert_eq!(preview_subjects, &vec!["Billing Statement #1".to_owned()]);
            assert!(*can_run_now);
            assert!(warnings.contains(&ConfirmRuleWarning::SkipInbox));
            assert!(warnings.contains(&ConfirmRuleWarning::MuteNotification));
            assert!(warnings.contains(&ConfirmRuleWarning::GlobalAffectsExcludedAccounts));
        }
        other => panic!("expected ConfirmationDetails::Rule, got {other:?}"),
    }

    fx.assistant
        .respond_with_options(&started.run_id, &asked.request_id, true, true)
        .unwrap();
    let done = fx.finished(&started.run_id).await;
    assert_eq!(done.state, RunState::Completed);
    let saved_rules = fx.core.list_mail_rules().unwrap();
    assert_eq!(saved_rules.len(), 1);
    let rule_id = saved_rules[0].id.clone();
    assert!(fx.core.get_email(&fx.emails[0]).unwrap().summary.archived);
    assert!(
        !fx.core.get_email(&fx.emails[1]).unwrap().summary.archived,
        "run_rule_now must never touch excluded accounts"
    );
    let second_req = fx.request(1).to_string();
    assert!(second_req.contains("appliedNow"), "{second_req}");

    // 1b. Denying a rules_upsert confirmation with createMissingTags must leave ZERO orphan tags.
    let denied_args = json!({
        "name": "Denied Orphan Rule",
        "accountId": fx.account,
        "matchMode": "all",
        "conditions": [{ "field": "subject", "op": "contains", "values": ["Never"] }],
        "actions": {
            "tags": ["ShouldNotBeCreated"],
            "createMissingTags": true
        }
    });
    fx.model(vec![
        calls(&[("r_deny", "rules_upsert", denied_args)]),
        say("Cancelled."),
    ]);
    let deny_started = fx.chat("create a rule with a new tag").await;
    let deny_asked = pending(&fx.assistant, &deny_started.run_id).await;
    fx.assistant
        .respond(&deny_started.run_id, &deny_asked.request_id, false)
        .unwrap();
    let deny_done = fx.finished(&deny_started.run_id).await;
    assert_eq!(deny_done.state, RunState::Completed);
    assert!(
        fx.core
            .find_mail_tag_by_id_or_name("ShouldNotBeCreated")
            .unwrap()
            .is_none(),
        "denying rules_upsert must not create any pending tags"
    );

    // 1c. rules_run also forces confirmation even with organize == Direct.
    fx.model(vec![
        calls(&[("r_run", "rules_run", json!({ "ruleId": rule_id }))]),
        say("Ran rule."),
    ]);
    let run_started = fx.chat("run that rule now").await;
    let run_asked = pending(&fx.assistant, &run_started.run_id).await;
    assert_eq!(run_asked.request.action, ConfirmAction::Rule);
    assert_eq!(run_asked.request.tool, "rules_run");
    fx.assistant
        .respond(&run_started.run_id, &run_asked.request_id, true)
        .unwrap();
    let run_done = fx.finished(&run_started.run_id).await;
    assert_eq!(run_done.state, RunState::Completed);

    // 2. rules_delete also forces confirmation even with organize == Direct,
    //    and warns when deleting a global rule while accounts are excluded.
    fx.model(vec![
        calls(&[("r2", "rules_delete", json!({ "ruleId": rule_id }))]),
        say("Deleted the rule."),
    ]);
    let del_started = fx.chat("delete that rule").await;
    let del_asked = pending(&fx.assistant, &del_started.run_id).await;
    assert_eq!(del_asked.request.action, ConfirmAction::Rule);
    assert_eq!(del_asked.request.tool, "rules_delete");
    match &del_asked.request.details {
        ConfirmationDetails::Rule {
            change,
            can_run_now,
            warnings,
            ..
        } => {
            assert_eq!(*change, ConfirmRuleChange::Delete);
            assert!(!can_run_now);
            assert!(warnings.contains(&ConfirmRuleWarning::GlobalAffectsExcludedAccounts));
        }
        other => panic!("expected delete Rule confirmation, got {other:?}"),
    }
    fx.assistant
        .respond(&del_started.run_id, &del_asked.request_id, true)
        .unwrap();
    let del_done = fx.finished(&del_started.run_id).await;
    assert_eq!(del_done.state, RunState::Completed);
    assert!(fx.core.list_mail_rules().unwrap().is_empty());
}

#[tokio::test]
async fn rules_ai_draft_checks_consent_and_drops_excluded_account_current_form() {
    let fx = Fx::new().await;
    let excluded = fx.other_account();
    fx.configure(|a| a.excluded_accounts = vec![excluded.clone()]);

    // 1. Revoked consent returns needs_consent without hitting the model.
    fx.assistant.revoke_consent().unwrap();
    let blocked = fx
        .assistant
        .generate_mail_rule_draft(AiMailRuleDraftRequest {
            instruction: "archive invoices".into(),
            current: None,
        })
        .await
        .unwrap();
    assert!(blocked.needs_consent);
    assert!(blocked.draft.is_none());
    assert_eq!(fx.requests(), 0);

    // 2. After granting consent, passing a `current` form bound to an excluded account
    //    drops `current` completely so excluded rule name/conditions are never sent to the LLM.
    fx.assistant.grant_consent().await.unwrap();
    let completion = json!({
        "choices": [{
            "message": {
                "content": r#"{"name":"Invoices","matchMode":"all","conditions":[{"field":"subject","op":"contains","values":["Invoice"]}],"actions":{"skipInbox":true}}"#
            }
        }]
    })
    .to_string()
    .into_bytes();
    fx.model(vec![vec![completion]]);
    let result = fx
        .assistant
        .generate_mail_rule_draft(AiMailRuleDraftRequest {
            instruction: "archive invoices".into(),
            current: Some(AiMailRuleCurrentForm {
                name: "SECRET_EXCLUDED_RULE".into(),
                account_id: Some(excluded),
                match_mode: crate::MailRuleMatchMode::All,
                conditions: vec![crate::MailRuleCondition::From {
                    op: crate::MailRuleTextOp::Equals,
                    values: vec!["secret-ceo@private.test".into()],
                }],
                tag_ids: vec![],
                pending_new_tags: vec!["SecretTag".into()],
                skip_inbox: true,
                move_to_folder_id: None,
                mark_read: false,
                mark_starred: false,
                mute_notification: false,
                move_to_trash: false,
                set_category: None,
                stop_processing: true,
                prefill_sender_address: Some("secret-ceo@private.test".into()),
                prefill_sender_name: Some("Secret CEO".into()),
                prefill_subject: Some("Secret Payroll".into()),
            }),
        })
        .await
        .unwrap();
    assert!(!result.needs_consent);
    assert_eq!(result.draft.as_ref().unwrap().name, "Invoices");
    let sent_prompt = fx.request(0).to_string();
    assert!(
        !sent_prompt.contains("SECRET_EXCLUDED_RULE"),
        "{sent_prompt}"
    );
    assert!(
        !sent_prompt.contains("secret-ceo@private.test"),
        "{sent_prompt}"
    );
    assert!(!sent_prompt.contains("SecretTag"), "{sent_prompt}");
    assert!(!sent_prompt.contains("Secret Payroll"), "{sent_prompt}");
}

#[tokio::test]
async fn reminders_and_calendar_tools_follow_organize_policy_and_build_confirm_details() {
    let fx = Fx::new().await;
    let direct = AssistantSettings {
        organize: AssistantMode::Direct,
        ..AssistantSettings::default()
    };
    let ask = AssistantSettings {
        organize: AssistantMode::Ask,
        ..AssistantSettings::default()
    };

    for read_tool in ["reminders_list", "calendar_items_list"] {
        assert!(policy::is_known(read_tool));
        assert!(policy::is_read(read_tool));
        assert_eq!(
            policy::classify(read_tool, &ask, policy::DraftSource::Unknown),
            policy::Decision::Run
        );
    }
    for write_tool in [
        "mail_snooze",
        "mail_watch_reply",
        "reminders_dismiss",
        "action_item_set_status",
    ] {
        assert!(policy::is_known(write_tool));
        assert!(!policy::is_read(write_tool));
        assert_eq!(
            policy::classify(write_tool, &direct, policy::DraftSource::Unknown),
            policy::Decision::Run
        );
        assert_eq!(
            policy::classify(write_tool, &ask, policy::DraftSource::Unknown),
            policy::Decision::Ask
        );
    }

    let grant = policy::grant(&ask, std::slice::from_ref(&fx.account));
    let seen = std::collections::HashSet::new();
    let future = (chrono::Utc::now() + chrono::Duration::days(2))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

    let snooze_req = confirm::build(
        &fx.core,
        &grant,
        "mail_snooze",
        &json!({ "emailIds": [fx.emails[0]], "snoozedUntil": future }),
        &seen,
    )
    .unwrap();
    assert_eq!(snooze_req.action, ConfirmAction::Organize);
    match snooze_req.details {
        ConfirmationDetails::Organize {
            change: OrganizeChange::Snooze { until },
            count,
            ..
        } => {
            assert_eq!(count, 1);
            assert!(until.is_some());
        }
        other => panic!("unexpected snooze confirm details: {other:?}"),
    }

    let unsnooze_req = confirm::build(
        &fx.core,
        &grant,
        "mail_snooze",
        &json!({ "emailIds": [fx.emails[0]], "snoozedUntil": null }),
        &seen,
    )
    .unwrap();
    assert!(matches!(
        unsnooze_req.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::Snooze { until: None },
            count: 1,
            ..
        }
    ));

    let watch_req = confirm::build(
        &fx.core,
        &grant,
        "mail_watch_reply",
        &json!({ "emailIds": [fx.emails[0]], "dueAt": future }),
        &seen,
    )
    .unwrap();
    assert!(matches!(
        watch_req.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::WatchReply { due_at: Some(_) },
            count: 1,
            ..
        }
    ));

    let dismiss_req = confirm::build(
        &fx.core,
        &grant,
        "reminders_dismiss",
        &json!({ "reminderIds": [format!("awaitingReply:{}", fx.emails[0])] }),
        &seen,
    )
    .unwrap();
    assert!(matches!(
        dismiss_req.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::DismissReminders,
            count: 1,
            ..
        }
    ));

    let status_req = confirm::build(
        &fx.core,
        &grant,
        "action_item_set_status",
        &json!({
            "items": [{ "emailId": fx.emails[0], "itemId": "ics:1" }],
            "status": "added"
        }),
        &seen,
    )
    .unwrap();
    assert!(matches!(
        status_req.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::ActionItemStatus {
                status: crate::mail::action_items::ActionItemStatus::Added,
                item_count: 1,
            },
            count: 1,
            ..
        }
    ));

    // Regression (M6): confirm::build rejects empty/oversized inputs on reminders_dismiss
    // and action_item_set_status, deduplicates emailIds, and ignores nonexistent reminder IDs.
    assert!(confirm::build(&fx.core, &grant, "reminders_dismiss", &json!({}), &seen).is_err());
    let over_reminders: Vec<String> = (0..51)
        .map(|i| format!("awaitingReply:missing-{i}"))
        .collect();
    assert!(
        confirm::build(
            &fx.core,
            &grant,
            "reminders_dismiss",
            &json!({ "reminderIds": over_reminders }),
            &seen,
        )
        .is_err()
    );
    let dedup_dismiss = confirm::build(
        &fx.core,
        &grant,
        "reminders_dismiss",
        &json!({
            "reminderIds": [format!("snooze:{}:nonexistent-key", fx.account)],
            "emailIds": [fx.emails[0], fx.emails[0]]
        }),
        &seen,
    )
    .unwrap();
    assert!(matches!(
        dedup_dismiss.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::DismissReminders,
            count: 1,
            ..
        }
    ));

    assert!(
        confirm::build(
            &fx.core,
            &grant,
            "action_item_set_status",
            &json!({ "items": [], "status": "added" }),
            &seen,
        )
        .is_err()
    );
    let over_items: Vec<serde_json::Value> = (0..21)
        .map(|i| json!({ "emailId": fx.emails[0], "itemId": format!("ics:{i}") }))
        .collect();
    assert!(
        confirm::build(
            &fx.core,
            &grant,
            "action_item_set_status",
            &json!({ "items": over_items, "status": "added" }),
            &seen,
        )
        .is_err()
    );
}

#[tokio::test]
async fn folder_organize_tools_enforce_policy_and_build_confirmation_cards() {
    let fx = Fx::new().await;
    let direct = AssistantSettings {
        organize: AssistantMode::Direct,
        ..AssistantSettings::default()
    };
    let ask = AssistantSettings {
        organize: AssistantMode::Ask,
        ..AssistantSettings::default()
    };
    assert_eq!(
        policy::classify("mail_move", &direct, policy::DraftSource::Unknown),
        policy::Decision::Run
    );
    assert_eq!(
        policy::classify("mail_move", &ask, policy::DraftSource::Unknown),
        policy::Decision::Ask
    );
    for always_confirm in ["mail_folder_create", "mail_save_to_local"] {
        assert_eq!(
            policy::classify(always_confirm, &direct, policy::DraftSource::Unknown),
            policy::Decision::Ask
        );
    }

    let local_folder = fx.core.create_local_folder("Receipts", None).unwrap();
    let local_sub = fx
        .core
        .create_local_folder("2027", Some(&local_folder.id))
        .unwrap();
    let grant = policy::grant(&ask, &[fx.account.clone(), local_folder.account_id.clone()]);
    let seen = std::collections::HashSet::new();

    // mail_folder_create confirmation for remote account and nested local folder.
    let remote_create = confirm::build(
        &fx.core,
        &grant,
        "mail_folder_create",
        &json!({ "accountId": fx.account, "name": "Projects" }),
        &seen,
    )
    .unwrap();
    assert!(matches!(
        remote_create.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::CreateFolder {
                ref folder_name,
                parent_folder: None,
                is_local: false,
                ..
            },
            count: 0,
            ..
        } if folder_name == "Projects"
    ));

    let local_create = confirm::build(
        &fx.core,
        &grant,
        "mail_folder_create",
        &json!({
            "accountId": local_folder.account_id,
            "name": "Q1",
            "parentId": local_sub.id
        }),
        &seen,
    )
    .unwrap();
    assert!(matches!(
        local_create.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::CreateFolder {
                ref folder_name,
                parent_folder: Some(ref parent),
                is_local: true,
                ..
            },
            ..
        } if folder_name == "Q1" && parent == "Receipts / 2027"
    ));

    // mail_save_to_local confirmation shows full local path and rejects duplicates & local-sent ids.
    let save_req = confirm::build(
        &fx.core,
        &grant,
        "mail_save_to_local",
        &json!({
            "emailIds": [fx.emails[0]],
            "targetFolderId": local_sub.id
        }),
        &seen,
    )
    .unwrap();
    assert!(matches!(
        save_req.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::SaveToLocal { ref target_folder },
            count: 1,
            ..
        } if target_folder == "Receipts / 2027"
    ));
    assert_eq!(
        confirm::build(
            &fx.core,
            &grant,
            "mail_save_to_local",
            &json!({ "emailIds": [fx.emails[0], fx.emails[0]], "targetFolderId": local_sub.id }),
            &seen,
        )
        .unwrap_err()
        .code,
        ErrorCode::Validation
    );
    assert_eq!(
        confirm::build(
            &fx.core,
            &grant,
            "mail_save_to_local",
            &json!({ "emailIds": ["local-sent:abc"], "targetFolderId": local_sub.id }),
            &seen,
        )
        .unwrap_err()
        .code,
        ErrorCode::Validation
    );

    // Excluding Local Folders account rejects mail_save_to_local confirmation with NotFound.
    let narrowed = crate::tools::Grant::new(
        crate::tools::AccountScope::Only(vec![fx.account.clone()]),
        grant.actions.iter().copied(),
    );
    assert_eq!(
        confirm::build(
            &fx.core,
            &narrowed,
            "mail_save_to_local",
            &json!({ "emailIds": [fx.emails[0]], "targetFolderId": local_sub.id }),
            &seen,
        )
        .unwrap_err()
        .code,
        ErrorCode::NotFound
    );

    // mail_move confirmation resolves source & target folder names and rejects invalid preconditions.
    let folders = fx.core.mail_folders_light(&fx.account).unwrap();
    let inbox_id = folders
        .iter()
        .find(|f| f.role == crate::mail::FolderRole::Inbox)
        .unwrap()
        .id
        .clone();
    // Same source and target folder must fail validation before prompting.
    assert_eq!(
        confirm::build(
            &fx.core,
            &grant,
            "mail_move",
            &json!({
                "accountId": fx.account,
                "sourceFolderId": inbox_id,
                "targetFolderId": inbox_id,
                "emailIds": [fx.emails[0]]
            }),
            &seen,
        )
        .unwrap_err()
        .code,
        ErrorCode::Validation
    );
    // Insert a second selectable filing folder for the remote account to test happy-path move & wrong-folder rejection.
    let archive_id = uuid::Uuid::new_v4().to_string();
    let mbs: String = fx
        .db
        .query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [&fx.account],
            |r| r.get(0),
        )
        .unwrap();
    fx.db
        .execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at, origin)
             VALUES (?1, ?2, ?3, 'Archive', NULL, 'Archive', '/', 'archive', 1, '[]', 0, 0, 1, 1, '2026-01-01T00:00:00.000Z', 'remote')",
            rusqlite::params![archive_id, fx.account, mbs],
        )
        .unwrap();
    let move_req = confirm::build(
        &fx.core,
        &grant,
        "mail_move",
        &json!({
            "accountId": fx.account,
            "sourceFolderId": inbox_id,
            "targetFolderId": archive_id,
            "emailIds": [fx.emails[0]]
        }),
        &seen,
    )
    .unwrap();
    assert!(matches!(
        move_req.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::Move {
                ref target_folder,
                ..
            },
            count: 1,
            ..
        } if target_folder == "Archive"
    ));
    // Message not in sourceFolderId must fail validation before prompting.
    assert_eq!(
        confirm::build(
            &fx.core,
            &grant,
            "mail_move",
            &json!({
                "accountId": fx.account,
                "sourceFolderId": archive_id,
                "targetFolderId": inbox_id,
                "emailIds": [fx.emails[0]]
            }),
            &seen,
        )
        .unwrap_err()
        .code,
        ErrorCode::Validation
    );

    // POP3 accounts must be rejected in mail_folder_create confirmation (not misclassified as local).
    let pop3_id = uuid::Uuid::new_v4().to_string();
    fx.db
        .execute(
            "INSERT INTO accounts (id, revision, display_name, email_address, provider_id, protocol_kind, mailbox_source_id, created_at, updated_at)
             VALUES (?1, 1, 'POP3 Box', 'pop@example.test', NULL, 'pop3', 'pop3:1', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
            [&pop3_id],
        )
        .unwrap();
    let grant_with_pop3 = policy::grant(
        &ask,
        &[
            fx.account.clone(),
            local_folder.account_id.clone(),
            pop3_id.clone(),
        ],
    );
    assert_eq!(
        confirm::build(
            &fx.core,
            &grant_with_pop3,
            "mail_folder_create",
            &json!({ "accountId": pop3_id, "name": "Nope" }),
            &seen,
        )
        .unwrap_err()
        .code,
        ErrorCode::Validation
    );

    // draft_reply confirmation discloses overridden subject and recipients.
    let reply_req = confirm::build(
        &fx.core,
        &grant,
        "draft_reply",
        &json!({
            "emailId": fx.emails[0],
            "mode": "forward",
            "to": [{"address": "legal@example.test"}],
            "cc": [{"address": "audit@example.test"}],
            "subject": "Fwd: Contract"
        }),
        &seen,
    )
    .unwrap();
    assert_eq!(
        reply_req.details,
        ConfirmationDetails::Draft {
            subject: "Fwd: Contract".into(),
            origin: crate::DraftOrigin::Ai,
            change: ConfirmDraftChange::Create,
            to: vec!["legal@example.test".into()],
            cc: vec!["audit@example.test".into()],
            bcc: vec![],
        }
    );

    // Explicitly clearing recipients with empty arrays discloses "—" on ConfirmCard,
    // and preset template recipients are merged into confirmation details.
    let cleared_reply = confirm::build(
        &fx.core,
        &grant,
        "draft_reply",
        &json!({
            "emailId": fx.emails[0],
            "mode": "replyAll",
            "to": [],
            "cc": []
        }),
        &seen,
    )
    .unwrap();
    assert_eq!(
        cleared_reply.details,
        ConfirmationDetails::Draft {
            subject: "Synthetic fixture".into(),
            origin: crate::DraftOrigin::Ai,
            change: ConfirmDraftChange::Create,
            to: vec!["—".into()],
            cc: vec!["—".into()],
            bcc: vec![],
        }
    );

    let tmpl_state = fx
        .core
        .save_template(crate::SaveTemplateRequest {
            id: None,
            name: "Preset Recipients".into(),
            subject: "".into(),
            to: vec![crate::MailAddress {
                name: None,
                address: "preset-to@example.test".into(),
            }],
            cc: vec![crate::MailAddress {
                name: None,
                address: "preset-cc@example.test".into(),
            }],
            bcc: vec![],
            body_html: "<p>Template</p>".into(),
            staged_images: vec![],
            kept_attachments: None,
            staged_attachments: vec![],
        })
        .unwrap();
    let tmpl_id = tmpl_state.templates[0].id.clone();
    let tmpl_reply = confirm::build(
        &fx.core,
        &grant,
        "draft_reply",
        &json!({
            "emailId": fx.emails[0],
            "mode": "forward",
            "to": [{"address": "legal@example.test"}],
            "templateId": tmpl_id
        }),
        &seen,
    )
    .unwrap();
    assert_eq!(
        tmpl_reply.details,
        ConfirmationDetails::Draft {
            subject: "Synthetic fixture".into(),
            origin: crate::DraftOrigin::Ai,
            change: ConfirmDraftChange::Create,
            to: vec!["legal@example.test".into(), "preset-to@example.test".into()],
            cc: vec!["preset-cc@example.test".into()],
            bcc: vec![],
        }
    );

    // draft_update maps bodyMarkdown + richHtml to deduplicated "body".
    let draft = fx
        .core
        .create_draft_with_origin(
            crate::CreateDraftRequest {
                account_id: Some(fx.account.clone()),
                sender_address: None,
                to: vec![],
                cc: vec![],
                bcc: vec![],
                subject: "Draft".into(),
                body_html: "<p>Old</p>".into(),
                client_mutation_id: uuid::Uuid::new_v4().to_string(),
                signature: None,
                template: None,
            },
            &fx.account,
            crate::DraftOrigin::Ai,
        )
        .unwrap();
    let upd_req = confirm::build(
        &fx.core,
        &grant,
        "draft_update",
        &json!({
            "draftId": draft.id,
            "expectedRevision": draft.revision,
            "bodyMarkdown": "# New",
            "richHtml": false
        }),
        &seen,
    )
    .unwrap();
    assert_eq!(
        upd_req.details,
        ConfirmationDetails::Draft {
            subject: "Draft".into(),
            origin: crate::DraftOrigin::Ai,
            change: ConfirmDraftChange::Update {
                fields: vec!["body".into()],
            },
            to: vec![],
            cc: vec![],
            bcc: vec![],
        }
    );

    // mail_move confirmation works with omitted accountId/sourceFolderId and rejects Trash targets.
    let omitted_move = confirm::build(
        &fx.core,
        &grant,
        "mail_move",
        &json!({
            "targetFolderId": archive_id,
            "emailIds": [fx.emails[0]]
        }),
        &seen,
    )
    .unwrap();
    assert!(matches!(
        omitted_move.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::Move {
                ref target_folder,
                ..
            },
            count: 1,
            ..
        } if target_folder == "Archive"
    ));

    let trash_id = uuid::Uuid::new_v4().to_string();
    let source_id: String = fx
        .db
        .query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [&fx.account],
            |r| r.get(0),
        )
        .unwrap();
    fx.db
        .execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at)
             VALUES (?1, ?2, ?3, 'Trash', NULL, 'Trash', '/', 'trash', 1, '[]', 0, 0, NULL, 7, '2026-01-01T00:00:00.000Z')",
            rusqlite::params![trash_id, fx.account, source_id],
        )
        .unwrap();
    assert_eq!(
        confirm::build(
            &fx.core,
            &grant,
            "mail_move",
            &json!({
                "targetFolderId": trash_id,
                "emailIds": [fx.emails[0]]
            }),
            &seen,
        )
        .unwrap_err()
        .code,
        ErrorCode::Validation
    );
}

#[tokio::test]
async fn phase2_1_policy_confirm_and_undo_for_categories_and_templates() {
    let fx = Fx::new().await;
    let excluded = fx.other_account();

    // 1. Policy: categories_upsert, templates_save, and mail_archive(category) ALWAYS Ask even when
    // organize = Direct and drafts = Direct, whereas mail_archive(emailIds) and mail_set_category
    // follow organize mode.
    let cfg = AssistantSettings {
        organize: AssistantMode::Direct,
        ai_drafts: AssistantMode::Direct,
        excluded_accounts: vec![excluded.clone()],
        ..AssistantSettings::default()
    };
    assert_eq!(
        policy::classify_with_args(
            "categories_upsert",
            &json!({ "name": "Finance" }),
            &cfg,
            policy::DraftSource::Other,
        ),
        policy::Decision::Ask
    );
    assert_eq!(
        policy::classify_with_args(
            "templates_save",
            &json!({ "name": "Weekly", "bodyMarkdown": "Hi" }),
            &cfg,
            policy::DraftSource::Other,
        ),
        policy::Decision::Ask
    );
    assert_eq!(
        policy::classify_with_args(
            "mail_archive",
            &json!({ "category": "notifications", "archive": true }),
            &cfg,
            policy::DraftSource::Other,
        ),
        policy::Decision::Ask
    );
    assert_eq!(
        policy::classify_with_args(
            "mail_archive",
            &json!({ "emailIds": [&fx.emails[0]], "archive": true }),
            &cfg,
            policy::DraftSource::Other,
        ),
        policy::Decision::Run
    );
    assert_eq!(
        policy::classify_with_args(
            "mail_set_category",
            &json!({ "emailIds": [&fx.emails[0]], "category": "notifications" }),
            &cfg,
            policy::DraftSource::Other,
        ),
        policy::Decision::Run
    );

    // 2. Confirm details for mail_set_category, mail_archive(category), categories_upsert, templates_save.
    let scoped_grant = policy::grant(&cfg, &[fx.account.clone(), excluded]);
    let seen = std::collections::HashSet::new();

    let set_cat = confirm::build(
        &fx.core,
        &scoped_grant,
        "mail_set_category",
        &json!({ "emailIds": [&fx.emails[0]], "category": "notifications" }),
        &seen,
    )
    .unwrap();
    assert_eq!(set_cat.action, ConfirmAction::Organize);
    assert!(matches!(
        set_cat.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::SetCategory {
                category_id: Some(ref id),
                ..
            },
            count: 1,
            ..
        } if id.as_str() == "notifications"
    ));

    fx.core
        .set_emails_category(
            &crate::SetEmailsCategoryRequest {
                email_ids: vec![fx.emails[0].clone()],
                category: Some("notifications".into()),
            },
            crate::MailChangeSource::Ai,
        )
        .unwrap();
    let arch_cat = confirm::build(
        &fx.core,
        &scoped_grant,
        "mail_archive",
        &json!({ "category": "notifications", "archive": true }),
        &seen,
    )
    .unwrap();
    assert!(matches!(
        arch_cat.details,
        ConfirmationDetails::Organize {
            change: OrganizeChange::ArchiveCategory {
                ref category_id,
                capped: false,
                ..
            },
            count: 1,
            ..
        } if category_id.as_str() == "notifications"
    ));

    let cat_confirm = confirm::build(
        &fx.core,
        &scoped_grant,
        "categories_upsert",
        &json!({
            "name": "Invoices",
            "foldInFocused": true,
            "muteNotifications": true,
            "autoRule": { "sendersAndDomains": ["billing.example.test"], "accountIds": [] }
        }),
        &seen,
    )
    .unwrap();
    assert_eq!(cat_confirm.action, ConfirmAction::Category);
    match cat_confirm.details {
        ConfirmationDetails::Category {
            change: ConfirmCategoryChange::Create,
            name,
            fold_in_focused: true,
            mute_notifications: true,
            warnings,
            ..
        } => {
            assert_eq!(name, "Invoices");
            assert!(warnings.contains(&ConfirmCategoryWarning::MuteNotification));
            assert!(warnings.contains(&ConfirmCategoryWarning::FoldInFocused));
            assert!(warnings.contains(&ConfirmCategoryWarning::GlobalAffectsExcludedAccounts));
        }
        other => panic!("unexpected category details: {other:?}"),
    }

    let tmpl_confirm = confirm::build(
        &fx.core,
        &scoped_grant,
        "templates_save",
        &json!({
            "name": "Follow-up",
            "subject": "Follow-up {{today}}",
            "bodyMarkdown": "Hi {{recipientName|there}}, checking in."
        }),
        &seen,
    )
    .unwrap();
    assert_eq!(tmpl_confirm.action, ConfirmAction::Template);
    match tmpl_confirm.details {
        ConfirmationDetails::Template {
            change: ConfirmTemplateChange::Create,
            name,
            variables,
            body_preview,
            ..
        } => {
            assert_eq!(name, "Follow-up");
            assert!(variables.contains(&"today".to_owned()));
            assert!(variables.contains(&"recipientName".to_owned()));
            assert!(body_preview.contains("checking in"));
        }
        other => panic!("unexpected template details: {other:?}"),
    }

    // 3. Live agent run for mail_set_category produces ToolUndo::Category.
    fx.configure(|a| a.organize = AssistantMode::Direct);
    fx.model(vec![
        calls(&[(
            "cat1",
            "mail_set_category",
            json!({ "emailIds": [&fx.emails[1]], "category": "newsletters" }),
        )]),
        say("Done."),
    ]);
    let snap = fx.chat_and_wait("Move email 1 to newsletters").await;
    assert_eq!(snap.state, RunState::Completed);
    let act = snap
        .tools
        .iter()
        .find(|t| t.name == "mail_set_category")
        .expect("mail_set_category activity");
    match &act.summary {
        ToolActivitySummary::Changed {
            count: 1,
            undo: Some(ToolUndo::Category { restore }),
            ..
        } => {
            assert_eq!(restore.len(), 1);
            assert_eq!(restore[0].email_id, fx.emails[1]);
            assert_eq!(restore[0].category, None);
        }
        other => panic!("expected ToolUndo::Category, got: {other:?}"),
    }

    // 4. P2-1 regression: mail_archive(category) pins the candidate IDs shown on ConfirmCard, so
    // messages reclassified into the category while waiting for user approval are NOT archived.
    fx.core
        .set_emails_category(
            &crate::SetEmailsCategoryRequest {
                email_ids: vec![fx.emails[0].clone()],
                category: Some("notifications".into()),
            },
            crate::MailChangeSource::User,
        )
        .unwrap();
    fx.model(vec![
        calls(&[(
            "arch_pin",
            "mail_archive",
            json!({ "category": "notifications", "archive": true }),
        )]),
        say("Archived pinned."),
    ]);
    let started = fx.chat("Archive all notifications").await;
    let asked = pending(&fx.assistant, &started.run_id).await;
    // While waiting on ConfirmCard, classify emails[1] into notifications too.
    fx.core
        .set_emails_category(
            &crate::SetEmailsCategoryRequest {
                email_ids: vec![fx.emails[1].clone()],
                category: Some("notifications".into()),
            },
            crate::MailChangeSource::User,
        )
        .unwrap();
    fx.assistant
        .respond(&started.run_id, &asked.request_id, true)
        .unwrap();
    let done = fx.finished(&started.run_id).await;
    assert_eq!(done.state, RunState::Completed);
    assert!(fx.core.get_email(&fx.emails[0]).unwrap().summary.archived);
    assert!(
        !fx.core.get_email(&fx.emails[1]).unwrap().summary.archived,
        "newly classified email arriving while ConfirmCard waited must NOT be archived"
    );

    // 5. P2-5 regression: clearing an existing auto-rule that targets an excluded account emits
    // GlobalAffectsExcludedAccounts warning on ConfirmCard.
    let excluded_cat = fx
        .core
        .create_mail_category(
            &crate::CreateMailCategoryRequest {
                name: "ExcludedRuleCat".into(),
                icon: crate::CategoryIcon::Folder,
                color: "#64748b".into(),
                fold_in_focused: Some(true),
                mute_notifications: Some(false),
                auto_rule: Some(crate::CategoryAutoRule {
                    senders_and_domains: vec!["@alerts.example.test".into()],
                    subject_keywords: vec![],
                    account_ids: vec![cfg.excluded_accounts[0].clone()],
                }),
                apply_to_existing: Some(false),
            },
            crate::MailChangeSource::User,
        )
        .unwrap();
    let clear_confirm = confirm::build(
        &fx.core,
        &scoped_grant,
        "categories_upsert",
        &json!({ "categoryId": excluded_cat.id.as_str(), "clearAutoRule": true }),
        &seen,
    )
    .unwrap();
    match clear_confirm.details {
        ConfirmationDetails::Category { warnings, .. } => {
            assert!(warnings.contains(&ConfirmCategoryWarning::GlobalAffectsExcludedAccounts));
        }
        other => panic!("expected category confirm details, got: {other:?}"),
    }

    // 6. P3-4 regression: templates_save(draftId) pins draft revision and fails with conflict if
    // the draft is edited while waiting for confirmation.
    let draft = fx
        .core
        .create_draft_with_origin(
            crate::CreateDraftRequest {
                account_id: Some(fx.account.clone()),
                sender_address: None,
                to: vec![],
                cc: vec![],
                bcc: vec![],
                subject: "Pinned Draft".into(),
                body_html: "<p>Original body</p>".into(),
                client_mutation_id: uuid::Uuid::new_v4().to_string(),
                signature: None,
                template: None,
            },
            &fx.account,
            crate::DraftOrigin::User,
        )
        .unwrap();
    fx.model(vec![
        calls(&[(
            "tmpl_pin",
            "templates_save",
            json!({ "draftId": draft.id, "name": "From Pinned Draft" }),
        )]),
        say("Draft changed, aborted."),
    ]);
    let t_started = fx.chat("Save that draft as a template").await;
    let t_asked = pending(&fx.assistant, &t_started.run_id).await;
    fx.core
        .draft_update(crate::UpdateDraftRequest {
            id: draft.id.clone(),
            expected_revision: draft.revision,
            account_id: None,
            sender_address: None,
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: "Mutated Draft".into(),
            body_html: "<p>Changed while waiting</p>".into(),
            detach_thread: None,
        })
        .unwrap();
    fx.assistant
        .respond(&t_started.run_id, &t_asked.request_id, true)
        .unwrap();
    let t_done = fx.finished(&t_started.run_id).await;
    assert_eq!(t_done.state, RunState::Completed);
    let t_act = t_done
        .tools
        .iter()
        .find(|t| t.name == "templates_save")
        .expect("templates_save activity");
    assert_eq!(t_act.status, ToolStatus::Failed);
    assert!(matches!(
        &t_act.summary,
        ToolActivitySummary::Error { code } if code == "conflict"
    ));
}
