mod bark;
mod bots;
mod ntfy;

use super::*;

const DELIVERY_ID: &str = "474ff450-6dc6-4510-ac8c-2897ce17fdf3";
const NOW: i64 = 1_700_000_000;

fn template() -> Template {
    Template {
        title: "MailX".into(),
        text: "有 {{count}} 封新邮件".into(),
    }
}

fn replace(value: &str) -> Value {
    json!({"action": "replace", "value": value})
}

fn keep() -> Value {
    json!({"action": "keep"})
}

fn clear() -> Value {
    json!({"action": "clear"})
}

fn edit(fields: Value, previous: Option<&Destination>) -> Result<Destination, AuthError> {
    serde_json::from_value::<DestinationEdit>(fields)
        .unwrap()
        .resolve(previous)
}

fn webhook(url: &str, token: Value) -> Value {
    json!({"kind": "webhook", "url": replace(url), "token": token})
}

fn prepare(target: &Destination) -> (PreparedRequest, ResponseContext) {
    let notice = template().render(DELIVERY_ID, 3, false).unwrap();
    target.prepare(&notice, NOW).unwrap()
}

fn payload(request: &PreparedRequest) -> Value {
    serde_json::from_slice(&request.body).unwrap()
}

#[test]
fn webhook_exposes_only_rendered_notice_and_redacts_the_receiver() {
    let address = "https://gateway.example:8443/hook/private?key=synthetic";
    let target = edit(webhook(address, replace("sample.token-1=")), None).unwrap();
    target.validate(&template()).unwrap();
    assert_eq!(
        target.summary().unwrap(),
        json!({
            "kind": "webhook", "origin": "https://gateway.example:8443", "tokenSet": true
        })
    );
    let (request, _) = prepare(&target);
    assert!(request.url.as_str() == address);
    assert_eq!(request.headers.len(), 2);
    assert_eq!(request.headers[header::CONTENT_TYPE], "application/json");
    let auth = &request.headers[header::AUTHORIZATION];
    assert!(auth.is_sensitive());
    assert!(auth == "Bearer sample.token-1=");
    assert!(
        payload(&request)
            == json!({
                "event": "newMail", "deliveryId": DELIVERY_ID, "title": "MailX", "text": "有 3 封新邮件", "count": 3
            })
    );
    let sample = template().render(DELIVERY_ID, 99, true).unwrap();
    let (request, _) = target.prepare(&sample, NOW).unwrap();
    assert!(
        payload(&request)
            == json!({
                "event": "test", "deliveryId": DELIVERY_ID, "title": "[Test] MailX", "text": "有 2 封新邮件", "count": 2
            })
    );
}

#[test]
fn editing_a_receiver_requires_its_own_credentials() {
    let original = edit(webhook("https://example.test/a", replace("sample")), None).unwrap();
    let kept = edit(
        json!({"kind":"webhook", "url": keep(), "token": keep()}),
        Some(&original),
    )
    .unwrap();
    assert!(kept == original);
    let changed = "http://example.test/b";
    assert!(edit(webhook(changed, keep()), Some(&original)).is_err());
    let target = edit(webhook(changed, clear()), Some(&original)).unwrap();
    assert!(target.is_http());
    assert!(
        !prepare(&target)
            .0
            .headers
            .contains_key(header::AUTHORIZATION)
    );
    assert!(edit(webhook(changed, keep()), None).is_err());
    assert!(
        edit(
            json!({"kind":"webhook", "url": clear(), "token": clear()}),
            Some(&target)
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<DestinationEdit>(json!({
            "kind":"webhook", "url": keep(), "token": clear(), "headers": {}
        }))
        .is_err()
    );
}

#[test]
fn webhook_requires_an_explicit_http_authority_and_a_valid_bearer() {
    for invalid in [
        "ftp://gateway.example",
        "https:gateway.example",
        "https:///gateway.example",
        "https://host:0/",
        "https://visitor@gateway.example",
        "https://@gateway.example",
        "https://gateway.example/path#",
        "https://example.test/with spaces",
        "https://example.test\\path",
    ] {
        assert!(edit(webhook(invalid, clear()), None).is_err());
    }
    for invalid in ["", "\r\n", "two words", "=", "token=part", "令牌"] {
        assert!(edit(webhook("https://gateway.example/", replace(invalid)), None).is_err());
    }
    for url in [
        "http://[fd12::1]:8080/",
        "https://notify:8443/接收",
        "http://100.64.0.1/hook",
    ] {
        assert!(edit(webhook(url, clear()), None).is_ok());
    }
}

#[test]
fn template_renders_only_count_with_utf8_bounds_and_json_escaping() {
    let target = edit(webhook("https://gateway.example/", clear()), None).unwrap();
    let mut draft = Template {
        title: "{{count}}".into(),
        text: "\"{{count}}\"\n\\{{count}}".into(),
    };
    let notice = draft.render(DELIVERY_ID, 42, false).unwrap();
    let request = target.prepare(&notice, NOW).unwrap().0;
    let body = payload(&request);
    assert_eq!(body["title"], "42");
    assert_eq!(body["text"], "\"42\"\n\\42");
    assert!(draft.render(DELIVERY_ID, 0, false).is_err());
    assert!(
        draft
            .render(DELIVERY_ID, super::super::MAX_MESSAGES + 1, false)
            .is_err()
    );
    for invalid in [
        "",
        " ",
        "{{subject}}",
        "{{count}",
        "{{{{count}}}}",
        "{count}",
        "\0",
        "{{count.value}}",
    ] {
        draft.text = invalid.into();
        assert!(target.validate(&draft).is_err());
    }
    draft.text = "📬".repeat(1024);
    target.validate(&draft).unwrap();
    draft.text.push('x');
    assert!(target.validate(&draft).is_err());
    draft.text = "body".into();
    draft.title = "邮".repeat(83);
    target.validate(&draft).unwrap();
    draft.title.push('x');
    assert!(target.validate(&draft).is_err());
}

#[test]
fn webhook_uses_http_acceptance_and_only_retries_explicit_rate_limits() {
    for (status, expected) in [
        (200, Outcome::Accepted),
        (204, Outcome::Accepted),
        (307, Outcome::Rejected("redirect")),
        (401, Outcome::Suspend("credentials")),
        (403, Outcome::Rejected("forbidden")),
        (408, Outcome::Unknown),
        (429, Outcome::RateLimited(Some(12))),
        (503, Outcome::Unknown),
    ] {
        let actual = ResponseContext::Webhook.classify(
            StatusCode::from_u16(status).unwrap(),
            br#"{"code":42}"#,
            Some(12),
        );
        assert_eq!(actual, expected);
    }
}
