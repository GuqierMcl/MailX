use super::*;

fn bark(url: &str, key: Value) -> Value {
    json!({"kind":"bark", "url": replace(url), "deviceKey": key})
}

#[test]
fn bark_pins_a_single_device_to_the_selected_gateway() {
    let target = edit(bark("http://bark:9000/", replace("demo-key")), None).unwrap();
    assert!(target.summary().unwrap() == json!({"kind":"bark", "origin":"http://bark:9000"}));
    let (request, _) = prepare(&target);
    assert!(request.url.as_str() == "http://bark:9000/push");
    assert!(
        payload(&request)
            == json!({"device_key":"demo-key", "title":"MailX", "body":"有 3 封新邮件"})
    );
    assert!(edit(bark("https://api.day.app", keep()), Some(&target)).is_err());
    let rotated = edit(bark("http://bark:9000/", replace("second")), Some(&target)).unwrap();
    let mut draft = template();
    draft.text = "邮".repeat(1324) + "!";
    let notice = draft.render(DELIVERY_ID, 3, false).unwrap();
    let (request, _) = rotated.prepare(&notice, NOW).unwrap();
    assert!(payload(&request)["device_key"] == "second");
    assert!(payload(&request)["body"] == draft.text);
    rotated.validate(&draft).unwrap();
    draft.text.push('!');
    assert!(rotated.validate(&draft).is_err());
    for url in [
        "http://api.day.app",
        "https://example.test/other",
        "https://example.test/?device_key=other",
    ] {
        assert!(edit(bark(url, replace("synthetic")), None).is_err());
    }
    assert!(edit(bark("https://api.day.app", replace("first,second")), None).is_err());
}

#[test]
fn bark_requires_single_push_success_and_distinguishes_device_failures() {
    let target = edit(bark("https://api.day.app", replace("demo-key")), None).unwrap();
    for (status, response, expected) in [
        (
            200,
            json!({"code":200,"message":"success"}),
            Outcome::Accepted,
        ),
        (
            200,
            json!({"code":200,"data":[{"code":410}]}),
            Outcome::Unknown,
        ),
        (
            200,
            json!({"code":400,"message":"echo demo-key"}),
            Outcome::Rejected("rejected"),
        ),
        // Official bark-server 2.4.2 maps lookup failure to 400 and APNs failure
        // (including an expired token) to 500. A gateway may still expose 410.
        (
            400,
            json!({"code":400,"message":"failed to get device token"}),
            Outcome::Rejected("rejected"),
        ),
        (
            500,
            json!({"code":500,"message":"push failed: BadDeviceToken"}),
            Outcome::Unknown,
        ),
        (410, json!({"code":410}), Outcome::Suspend("barkDevice")),
        (200, json!({"code":429}), Outcome::RateLimited(None)),
        (500, json!({"code":500}), Outcome::Unknown),
        (200, json!({"message":"success"}), Outcome::Unknown),
    ] {
        let (_, context) = prepare(&target);
        assert_eq!(
            context.classify(
                StatusCode::from_u16(status).unwrap(),
                &serde_json::to_vec(&response).unwrap(),
                None
            ),
            expected
        );
    }
}

#[test]
fn bark_counts_the_escaped_aps_envelope_for_samples_and_automatic_delivery() {
    let target = edit(bark("https://api.day.app", replace("demo")), None).unwrap();
    // 111 bytes of APS fields + 5 bytes of title leave 3980 escaped bytes.
    for (special, bytes) in [
        ("邮", 3),
        ("📬", 4),
        ("\n", 2),
        ("\"", 2),
        ("\\", 2),
        ("<>&", 18),
        ("\u{2028}\u{2029}", 12),
    ] {
        let mut draft = Template {
            text: special.to_owned() + &"a".repeat(3980 - bytes),
            ..template()
        };
        let notice = draft.render(DELIVERY_ID, 3, false).unwrap();
        target.prepare(&notice, NOW).unwrap();
        assert!(target.validate(&draft).is_err()); // test prefix
        draft.text.push('a');
        assert!(
            target
                .prepare(&draft.render(DELIVERY_ID, 3, false).unwrap(), NOW)
                .is_err()
        );
    }
    let draft = Template {
        text: "{{count}}".repeat(10) + &"x".repeat(3951),
        ..template()
    };
    target
        .prepare(&draft.render(DELIVERY_ID, 2, true).unwrap(), NOW)
        .unwrap();
    assert!(target.validate(&draft).is_err()); // automatic 500
}
