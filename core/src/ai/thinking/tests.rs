use super::*;
use crate::{
    AiModelRef,
    ai::client::{self, Endpoint},
    net::{
        NetRoute,
        test_support::{MockReply, mock_http},
    },
};

fn connection(protocol: AiProtocol) -> AiConnection {
    AiConnection {
        id: "connection".into(),
        base_url: "https://example.test/v1".into(),
        protocol,
        provider_id: "custom".into(),
        name: "Example".into(),
        use_proxy: false,
        header_names: Vec::new(),
        models: Vec::new(),
    }
}
fn model(c: &AiConnection, caps: ThinkingCapabilities) -> AiModelRef {
    AiModelRef {
        connection_id: c.id.clone(),
        model_id: "group/model".into(),
        name: "Model".into(),
        context_length: None,
        output_length: Some(8192),
        tool_call: None,
        temperature: None,
        top_p: None,
        reasoning: ModelThinking::new(c, "group/model", Some("owner".into()), caps),
    }
}

#[test]
fn declared_levels_and_defaults_do_not_travel_between_upstreams() {
    use ThinkingLevel::{High, Low, Max};
    let c = connection(AiProtocol::OpenaiCompatible);
    let caps = ThinkingCapabilities::provider(&json!({"reasoning_levels":["low","high","max"], "supported_reasoning_levels":[{"effort":"high"}]})).unwrap();
    assert_eq!(caps.efforts, [Low, High, Max]);
    let m = model(&c, caps);
    let key = m.reasoning.as_ref().unwrap().scope.clone();
    let prefs = BTreeMap::from([(key, High)]);
    let resolve = |c: &AiConnection, pref, fallback| {
        RequestedThinking::resolve(c, &m, pref, fallback, Default::default())
    };
    let base = json!({"model":"group/model"});
    let request = resolve(&c, Some(&prefs), ThinkingLevel::Default).unwrap();
    assert_eq!(
        request.body(c.protocol, &base).unwrap()["reasoning_effort"],
        "high"
    );
    assert!(
        resolve(&c, None, ThinkingLevel::None)
            .unwrap()
            .body(c.protocol, &base)
            .is_none()
    );
    assert!(resolve(&c, None, ThinkingLevel::Default).is_none());
    assert!(
        resolve(
            &AiConnection {
                base_url: "https://other.test".into(),
                ..c.clone()
            },
            Some(&prefs),
            High
        )
        .is_none()
    );
    assert_eq!(
        ThinkingCapabilities::provider(&json!({"supported_parameters":["reasoning"]})),
        None
    );
    assert_eq!(
        ThinkingCapabilities::provider(&json!({"reasoning":false})),
        Some(ThinkingCapabilities::default())
    );
}

#[test]
fn toggles_and_anthropic_budgets_follow_declared_bounds() {
    let caps = ThinkingCapabilities::catalog(
        Some(true),
        &json!([{"type":"toggle"},{"type":"budget_tokens","min":1024,"max":4096}]),
    );
    for protocol in [AiProtocol::OpenaiCompatible, AiProtocol::Anthropic] {
        let c = connection(protocol);
        let m = model(&c, caps.clone());
        let make =
            |level| RequestedThinking::resolve(&c, &m, None, level, Default::default()).unwrap();
        let plain = json!({"model":m.model_id,"max_tokens":2048});
        if protocol == AiProtocol::OpenaiCompatible {
            assert_eq!(
                make(ThinkingLevel::None).body(protocol, &plain).unwrap()["thinking"]["type"],
                "disabled"
            );
            assert!(make(ThinkingLevel::Low).body(protocol, &plain).is_none());
        } else {
            assert!(make(ThinkingLevel::None).body(protocol, &plain).is_none());
            let b = make(ThinkingLevel::Budget(4096))
                .body(protocol, &plain)
                .unwrap();
            assert_eq!(b["thinking"]["budget_tokens"], 4096);
            assert_eq!(b["max_tokens"], 6144);
            let with_sampling = json!({
                "model": m.model_id,
                "max_tokens": 2048,
                "temperature": 0.4,
                "top_p": 0.9,
            });
            let stripped = make(ThinkingLevel::Budget(4096))
                .body(protocol, &with_sampling)
                .unwrap();
            assert!(stripped.get("temperature").is_none());
            assert!(stripped.get("top_p").is_none());
            assert!(
                make(ThinkingLevel::Budget(9000))
                    .body(protocol, &plain)
                    .is_none()
            );
            let tight = AiModelRef {
                output_length: Some(1024),
                ..m.clone()
            };
            let limited = RequestedThinking::resolve(
                &c,
                &tight,
                None,
                ThinkingLevel::Enabled,
                Default::default(),
            )
            .unwrap();
            assert!(
                limited
                    .body(protocol, &json!({"max_tokens":1024}))
                    .is_none()
            );
        }
    }
}

#[tokio::test]
async fn a_successful_plain_retry_is_remembered_for_the_next_batch() {
    let server = mock_http(|req| {
        if req.json().get("reasoning_effort").is_some() {
            MockReply::json(422, "{}")
        } else {
            MockReply::json(200, r#"{"choices":[{"message":{"content":"result"}}]}"#)
        }
    })
    .await;
    let c = connection(AiProtocol::OpenaiCompatible);
    let m = model(
        &c,
        ThinkingCapabilities::provider(
            &json!({"supported_reasoning_levels":[{"effort":"none"},{"effort":"high"}]}),
        )
        .unwrap(),
    );
    let requested =
        RequestedThinking::resolve(&c, &m, None, ThinkingLevel::None, Default::default()).unwrap();
    let route = NetRoute::default();
    let base = server.url();
    let endpoint = Endpoint {
        protocol: c.protocol,
        base_url: &base,
        key: None,
        extra_headers: &[],
        temperature: None,
        top_p: None,
        route: &route,
        thinking: Some(&requested),
    };
    for _ in 0..2 {
        assert_eq!(
            client::complete(
                &endpoint,
                &m.model_id,
                None,
                "hello",
                None,
                client::CHAT_TIMEOUT
            )
            .await
            .unwrap(),
            "result"
        );
    }
    let chat_preference = RequestedThinking::resolve(
        &c,
        &m,
        None,
        ThinkingLevel::High,
        requested.rejected.clone(),
    )
    .unwrap();
    assert_eq!(
        chat_preference.body(c.protocol, &json!({})).unwrap()["reasoning_effort"],
        "high"
    );
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    let mut first = requests[0].json();
    assert_eq!(
        first.as_object_mut().unwrap().remove("reasoning_effort"),
        Some(json!("none"))
    );
    assert_eq!(first, requests[1].json());
    assert_eq!(first, requests[2].json());
}

#[tokio::test]
async fn streaming_plain_retry_emits_the_answer_once_and_remembers_the_rejection() {
    use crate::{
        ai::{
            client::stream::{
                CHAT_STREAM_LIMITS, ChatMessage, ChatRequest, StreamEvent, stream_chat,
            },
            reasoning::ReasoningOrigin,
        },
        net::test_support::{StreamReply, mock_stream},
    };
    let server = mock_stream(|req| {
        if req.json().get("reasoning_effort").is_some() { StreamReply::sse_chunks([]).status(400) } else {
            StreamReply::sse_chunks([b"data: {\"choices\":[{\"delta\":{\"content\":\"hello\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_vec()])
        }
    }).await;
    let c = connection(AiProtocol::OpenaiCompatible);
    let m = model(
        &c,
        ThinkingCapabilities::provider(&json!({"reasoning_levels":["high"]})).unwrap(),
    );
    let wanted =
        RequestedThinking::resolve(&c, &m, None, ThinkingLevel::High, Default::default()).unwrap();
    let route = NetRoute::default();
    let base = server.http.url();
    let endpoint = Endpoint {
        protocol: c.protocol,
        base_url: &base,
        key: None,
        extra_headers: &[],
        temperature: None,
        top_p: None,
        route: &route,
        thinking: Some(&wanted),
    };
    let origin = ReasoningOrigin {
        protocol: c.protocol,
        connection_id: c.id,
        base_url: base.clone(),
        model: m.model_id.clone(),
    };
    let messages = [ChatMessage::User("hi".into())];
    let req = ChatRequest {
        model: &m.model_id,
        system: None,
        messages: &messages,
        tools: &[],
        max_output: None,
        origin: &origin,
    };
    for _ in 0..2 {
        let mut texts = vec![];
        stream_chat(&endpoint, &req, CHAT_STREAM_LIMITS, |event| {
            if let StreamEvent::Text(t) = event {
                texts.push(t)
            }
        })
        .await
        .unwrap();
        assert_eq!(texts, ["hello"]);
    }
    let requests = server.http.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].json()["reasoning_effort"], "high");
    assert!(requests[1].json().get("reasoning_effort").is_none());
    assert_eq!(requests[1].json(), requests[2].json());
}
