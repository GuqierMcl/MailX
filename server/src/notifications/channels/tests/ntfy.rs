use super::*;

fn ntfy(url: &str, topic: Value, token: Value) -> Value {
    json!({"kind":"ntfy", "url": replace(url), "topic": topic, "token": token})
}

#[test]
fn ntfy_posts_one_protected_topic_at_the_service_root() {
    let service = "http://ntfy:8080";
    let target = edit(
        ntfy(service, replace("work_mail-1"), replace("sample")),
        None,
    )
    .unwrap();
    assert!(target.summary().unwrap() == json!({"kind":"ntfy", "origin":service, "tokenSet":true}));
    let (request, _) = prepare(&target);
    assert!(request.url.as_str() == "http://ntfy:8080/");
    assert!(request.headers[header::AUTHORIZATION] == "Bearer sample");
    assert!(
        payload(&request)
            == json!({"topic":"work_mail-1", "title":"MailX", "message":"有 3 封新邮件"})
    );
    let anonymous = edit(ntfy("https://ntfy.sh", replace("sample"), clear()), None).unwrap();
    assert!(
        !prepare(&anonymous)
            .0
            .headers
            .contains_key(header::AUTHORIZATION)
    );
    assert!(edit(ntfy(service, replace("personal"), keep()), Some(&target)).is_err());
    assert!(edit(ntfy("https://ntfy.sh", keep(), clear()), Some(&target)).is_err());
    assert!(
        edit(
            ntfy("https://ntfy.sh", replace("work_mail-1"), keep()),
            Some(&target)
        )
        .is_err()
    );
    assert!(edit(ntfy(service, keep(), keep()), Some(&target)).unwrap() == target);
    for url in [
        "http://ntfy.sh",
        "http://ntfy.sh./",
        "https://example.test/topic",
        "https://example.test/?topic=other",
    ] {
        assert!(edit(ntfy(url, replace("sample"), clear()), None).is_err());
    }
    for topic in [
        "a/b",
        "a,b",
        "a b",
        "?other",
        "中文",
        "docs",
        "v1",
        "metrics",
        &"a".repeat(65),
    ] {
        assert!(edit(ntfy(service, replace(topic), clear()), None).is_err());
    }
    assert!(edit(ntfy(service, replace(&"a".repeat(64)), clear()), None).is_ok());
}

#[test]
fn ntfy_correlates_receipts_even_when_topics_share_an_origin() {
    let work = edit(ntfy("https://ntfy.sh", replace("work"), clear()), None).unwrap();
    let personal = edit(ntfy("https://ntfy.sh", replace("personal"), clear()), None).unwrap();
    let (_, work_context) = prepare(&work);
    let (_, personal_context) = prepare(&personal);
    let work_receipt = br#"{"id":"one","event":"message","topic":"work"}"#;
    let personal_receipt = br#"{"id":"two","event":"message","topic":"personal"}"#;
    assert_eq!(
        personal_context.classify(StatusCode::OK, work_receipt, None),
        Outcome::Unknown
    );
    assert_eq!(
        work_context.classify(StatusCode::OK, personal_receipt, None),
        Outcome::Unknown
    );
    assert_eq!(
        prepare(&work)
            .1
            .classify(StatusCode::OK, work_receipt, None),
        Outcome::Accepted
    );
    for response in [
        json!({"id":"one", "event":"message"}),
        json!({"id":"", "event":"message", "topic":"work"}),
        json!({"id":"one", "event":"open", "topic":"work"}),
    ] {
        let (_, context) = prepare(&work);
        assert_eq!(
            context.classify(
                StatusCode::OK,
                &serde_json::to_vec(&response).unwrap(),
                None
            ),
            Outcome::Unknown
        );
    }
    for (status, expected) in [
        (307, Outcome::Rejected("redirect")),
        (403, Outcome::Rejected("forbidden")),
        (429, Outcome::RateLimited(Some(5))),
    ] {
        let (_, context) = prepare(&work);
        assert_eq!(
            context.classify(StatusCode::from_u16(status).unwrap(), b"{}", Some(5)),
            expected
        );
    }
}

#[test]
fn ntfy_bounds_the_serialized_publish_including_topic_and_test_prefix() {
    let target = edit(ntfy("https://ntfy.sh", replace("x"), clear()), None).unwrap();
    // 42 bytes of envelope, title and topic, plus 7 bytes for the sample prefix.
    let mut draft = Template {
        text: "\"".repeat(4071) + "a",
        ..template()
    };
    target.validate(&draft).unwrap();
    let sample = draft.render(DELIVERY_ID, 2, true).unwrap();
    assert_eq!(target.prepare(&sample, NOW).unwrap().0.body.len(), 8192);
    let longer = edit(ntfy("https://ntfy.sh", replace("xy"), clear()), None).unwrap();
    assert!(longer.validate(&draft).is_err());
    draft.text.push('a');
    assert!(target.validate(&draft).is_err());
    draft.text = "\"".repeat(4096);
    assert!(
        target
            .prepare(&draft.render(DELIVERY_ID, 1, false).unwrap(), NOW)
            .is_err()
    );
}
