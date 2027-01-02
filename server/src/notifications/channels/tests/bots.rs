use super::*;

const FEISHU: &str = "https://open.feishu.cn/open-apis/bot/v2/hook/test-bot";
const WECOM: &str = "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=test-bot";

fn feishu(url: &str, key: Value) -> Value {
    json!({"kind":"feishu", "url": replace(url), "signingKey": key})
}

fn wecom(url: &str) -> Value {
    json!({"kind":"wecom", "url": replace(url)})
}

fn telegram(bot: Value, chat: Value) -> Value {
    json!({"kind":"telegram", "token": bot, "chatId": chat})
}

#[test]
fn group_bots_pin_host_route_and_single_receiver() {
    for url in [
        "http://open.feishu.cn/open-apis/bot/v2/hook/test-bot",
        "https://open.feishu.cn.example/open-apis/bot/v2/hook/test-bot",
        "https://open.feishu.cn/open-apis/bot/v2/hook/",
        "https://open.feishu.cn/open-apis/bot/v2/hook/key/extra",
        "https://open.feishu.cn/open-apis/bot/v2/hook/key?q=1",
    ] {
        assert!(edit(feishu(url, clear()), None).is_err());
    }
    for url in [
        "http://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=test",
        "https://example.test/cgi-bin/webhook/send?key=test",
        "https://qyapi.weixin.qq.com:444/cgi-bin/webhook/send?key=test",
        "https://qyapi.weixin.qq.com/cgi-bin/webhook/other?key=test",
        "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=",
        "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=test&key=test2",
        "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=test&extra=1",
        "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=test#fragment",
    ] {
        assert!(edit(wecom(url), None).is_err());
    }
    let bot = edit(feishu(FEISHU, replace("sample")), None).unwrap();
    assert!(edit(feishu(&format!("{FEISHU}-2"), keep()), Some(&bot)).is_err());
    assert!(edit(json!({"kind":"wecom","url":keep()}), Some(&bot)).is_err());
}

#[test]
fn feishu_signs_each_attempt_and_reports_only_fixed_business_reasons() {
    let signed = edit(feishu(FEISHU, replace("synthetic-signing-key")), None).unwrap();
    let unsigned = edit(feishu(FEISHU, clear()), None).unwrap();
    assert!(
        signed.summary().unwrap()
            == json!({"kind":"feishu","origin":"https://open.feishu.cn","signingKeySet":true})
    );
    let notice = template().render(DELIVERY_ID, 0, true).unwrap();
    let (first, _) = signed.prepare(&notice, NOW).unwrap();
    let (retry, _) = signed.prepare(&notice, NOW + 1).unwrap();
    let (plain, _) = unsigned.prepare(&notice, NOW).unwrap();
    assert!(first.url.as_str() == FEISHU);
    assert!(
        payload(&plain)
            == json!({"msg_type":"text","content":{"text":"[Test] MailX\n有 2 封新邮件"}})
    );
    let mut expected = payload(&plain);
    expected["timestamp"] = json!(NOW.to_string());
    expected["sign"] = json!("CfsjKkk/N10N4lTgUGC0Bc2ApREWup+8ePyAM6/V9I4=");
    assert!(payload(&first) == expected);
    assert!(payload(&retry)["sign"] != expected["sign"]);
    assert!(payload(&retry)["content"] == expected["content"]);
    let (stale, context) = signed.prepare(&notice, NOW - 3601).unwrap();
    let timestamp = payload(&stale)["timestamp"]
        .as_str()
        .unwrap()
        .parse::<i64>()
        .unwrap();
    assert!(NOW - timestamp > 3600);
    let failure = json!({"code":19021, "msg":format!("{} synthetic-signing-key", stale.url)});
    let result = context.classify(StatusCode::OK, &serde_json::to_vec(&failure).unwrap(), None);
    assert_eq!(result, Outcome::Rejected("feishuSignature"));
    assert!(first.body.len() <= 20 * 1024);
    let limit = &signed.limits()[0];
    assert!(limit.key == unsigned.limits()[0].key);
    assert_eq!((limit.per_second, limit.per_minute), (5, 100));
    for (response, expected) in [
        (json!({"code":0}), Outcome::Accepted),
        (json!({"code":11232}), Outcome::RateLimited(Some(15))),
        (
            json!({"code":19021,"msg":"echo"}),
            Outcome::Rejected("feishuSignature"),
        ),
        (json!({"code":19022}), Outcome::Rejected("feishuIp")),
        (json!({"code":19024}), Outcome::Rejected("feishuKeyword")),
        (json!({"code":0,"StatusCode":1}), Outcome::Unknown),
        (json!({"StatusCode":0}), Outcome::Unknown),
    ] {
        let (_, context) = prepare(&signed);
        assert_eq!(
            context.classify(
                StatusCode::OK,
                &serde_json::to_vec(&response).unwrap(),
                Some(15)
            ),
            expected
        );
    }
}

#[test]
fn group_templates_reject_mentions_and_wecom_counts_combined_utf8_bytes() {
    let wecom = edit(wecom(WECOM), None).unwrap();
    let feishu = edit(feishu(FEISHU, clear()), None).unwrap();
    for tag in ["<at user_id=\"all\">all</at>", "<@User>", "@all", "@所有人"] {
        let draft = Template {
            title: tag.into(),
            ..template()
        };
        assert!(wecom.validate(&draft).is_err());
        assert!(feishu.validate(&draft).is_err());
    }
    let mut draft = Template {
        title: "邮".into(),
        text: "📬".repeat(511),
    };
    let notice = draft.render(DELIVERY_ID, 1, false).unwrap();
    let (request, _) = wecom.prepare(&notice, NOW).unwrap();
    assert!(request.url.as_str() == WECOM);
    assert!(
        payload(&request)
            == json!({"msgtype":"text", "text":{"content":format!("邮\n{}", draft.text)}})
    );
    assert!(wecom.validate(&draft).is_err());
    draft.text.push('x');
    let notice = draft.render(DELIVERY_ID, 1, false).unwrap();
    assert!(wecom.prepare(&notice, NOW).is_err());
}

#[test]
fn duplicate_targets_share_robot_capacity_across_credentials_and_tests() {
    use crate::notifications::limits::Limits;
    use std::time::Duration;
    use tokio::time::Instant;

    let now = Instant::now();
    let mut limits = Limits::default();
    for (a, b, capacity, seconds) in [
        (feishu(FEISHU, clear()), feishu(FEISHU, replace("k")), 5, 1),
        (wecom(WECOM), wecom(WECOM), 20, 60),
        (
            telegram(replace("42:old"), replace("-22")),
            telegram(replace("42:new"), replace("-22")),
            1,
            1,
        ),
    ] {
        let first = edit(a, None).unwrap().limits();
        let duplicate = edit(b, None).unwrap().limits();
        for _ in 0..capacity {
            limits.reserve(&first, now).unwrap();
        }
        let deadline = now + Duration::from_secs(seconds);
        assert_eq!(limits.reserve(&duplicate, now), Err(deadline));
        assert!(limits.reserve(&duplicate, deadline).is_ok());
    }
}

#[test]
fn wecom_requires_an_unambiguous_business_receipt() {
    let target = edit(wecom(WECOM), None).unwrap();
    assert!(
        target.summary().unwrap()
            == json!({"kind":"wecom", "origin":"https://qyapi.weixin.qq.com"})
    );
    assert_eq!(target.limits()[0].per_minute, 20);
    for (status, body, expected) in [
        (200, r#"{"errcode":0,"errmsg":"ok"}"#, Outcome::Accepted),
        (200, r#"{"errcode":45009}"#, Outcome::RateLimited(Some(60))),
        (
            200,
            r#"{"errcode":93000}"#,
            Outcome::Suspend("wecomRemoved"),
        ),
        (200, r#"{"errcode":93001}"#, Outcome::Rejected("wecomGroup")),
        (
            200,
            r#"{"errcode":93004}"#,
            Outcome::Suspend("wecomDisabled"),
        ),
        (
            200,
            r#"{"errcode":42,"errmsg":"echo"}"#,
            Outcome::Rejected("rejected"),
        ),
        (200, r#"{"errcode":0,"errcode":93000}"#, Outcome::Unknown),
        (200, r#"{"errmsg":"ok"}"#, Outcome::Unknown),
        (200, r#"{"errcode":0"#, Outcome::Unknown),
        (503, r#"{"errcode":0}"#, Outcome::Unknown),
    ] {
        let (_, context) = prepare(&target);
        assert_eq!(
            context.classify(StatusCode::from_u16(status).unwrap(), body.as_bytes(), None),
            expected
        );
    }
}

#[test]
fn telegram_validates_numeric_chats_and_limits_by_bot_then_chat() {
    let group = edit(
        telegram(replace("42:demo_key"), replace("-4503599627370495")),
        None,
    )
    .unwrap();
    let personal = edit(telegram(replace("42:demo_key"), replace("102")), None).unwrap();
    let rotated = edit(telegram(replace("42:rotated"), keep()), Some(&group)).unwrap();
    assert!(edit(telegram(keep(), replace("102")), Some(&group)).is_err());
    for invalid in [
        "0",
        "-0",
        "010",
        "+3",
        "chat",
        "-4503599627370496",
        "9223372036854775808",
    ] {
        assert!(edit(telegram(replace("42:demo_key"), replace(invalid)), None).is_err());
    }
    for invalid in [
        "demo_key",
        "0:key",
        "42:",
        "42:key/redirect",
        "42:key?x=test",
        "42:key@host",
    ] {
        assert!(edit(telegram(replace(invalid), replace("999")), None).is_err());
    }
    let limits = group.limits();
    assert!(limits[0].key == personal.limits()[0].key);
    assert!(limits[1].key != personal.limits()[1].key);
    assert!(limits[1].key == rotated.limits()[1].key);
    assert_eq!((limits[1].per_second, limits[1].per_minute), (1, 20));
    assert_eq!(personal.limits()[1].per_minute, 0);
    assert!(
        group.summary().unwrap()
            == json!({"kind":"telegram", "origin":"https://api.telegram.org", "tokenSet":true})
    );
    let (request, _) = prepare(&group);
    assert!(request.url.as_str() == "https://api.telegram.org/bot42:demo_key/sendMessage");
    assert!(
        payload(&request)
            == json!({
                "chat_id": -4503599627370495_i64, "text":"MailX\n有 3 封新邮件", "link_preview_options":{"is_disabled":true}
            })
    );
    let mut draft = Template {
        title: "邮".into(),
        text: "x".repeat(4094),
    };
    group
        .prepare(&draft.render(DELIVERY_ID, 1, false).unwrap(), NOW)
        .unwrap();
    draft.text.push('x');
    assert!(
        group
            .prepare(&draft.render(DELIVERY_ID, 1, false).unwrap(), NOW)
            .is_err()
    );
}

#[test]
fn telegram_binds_each_receipt_to_its_attempt_and_honors_wait_hints() {
    let group = edit(telegram(replace("42:demo_key"), replace("-10001")), None).unwrap();
    let personal = edit(telegram(replace("42:demo_key"), replace("51")), None).unwrap();
    let (_, group_context) = prepare(&group);
    let (_, personal_context) = prepare(&personal);
    let group_response = br#"{"ok":true,"result":{"message_id":7,"chat":{"id":-10001}}}"#;
    let personal_response = br#"{"ok":true,"result":{"message_id":8,"chat":{"id":51}}}"#;
    assert_eq!(
        personal_context.classify(StatusCode::OK, group_response, None),
        Outcome::Unknown
    );
    assert_eq!(
        group_context.classify(StatusCode::OK, personal_response, None),
        Outcome::Unknown
    );
    assert_eq!(
        prepare(&group)
            .1
            .classify(StatusCode::OK, group_response, None),
        Outcome::Accepted
    );
    for (status, body, expected) in [
        (200, r#"{"ok":true}"#, Outcome::Unknown),
        (
            200,
            r#"{"ok":true,"result":{"message_id":1}}"#,
            Outcome::Unknown,
        ),
        (
            200,
            r#"{"ok":true,"result":{"message_id":0,"chat":{"id":-10001}}}"#,
            Outcome::Accepted,
        ),
        (
            200,
            r#"{"ok":true,"result":{"message_id":-1,"chat":{"id":-10001}}}"#,
            Outcome::Unknown,
        ),
        (
            200,
            r#"{"ok":true,"result":{"message_id":0,"chat":{"id":51}}}"#,
            Outcome::Unknown,
        ),
        (
            200,
            r#"{"ok":true,"error_code":429,"result":{"message_id":0,"chat":{"id":-10001}}}"#,
            Outcome::Unknown,
        ),
        (
            400,
            r#"{"ok":true,"result":{"message_id":0,"chat":{"id":-10001}}}"#,
            Outcome::Unknown,
        ),
        (
            400,
            r#"{"ok":false,"error_code":400,"parameters":{"migrate_to_chat_id":-10002}}"#,
            Outcome::Suspend("telegramMigration"),
        ),
        (
            403,
            r#"{"ok":false,"error_code":403,"description":"echo"}"#,
            Outcome::Rejected("forbidden"),
        ),
        (
            429,
            r#"{"ok":false,"error_code":429,"parameters":{"retry_after":12}}"#,
            Outcome::RateLimited(Some(12)),
        ),
        (
            200,
            r#"{"ok":false,"error_code":429,"parameters":{"retry_after":1}}"#,
            Outcome::RateLimited(Some(9)),
        ),
    ] {
        let (_, context) = prepare(&group);
        assert_eq!(
            context.classify(
                StatusCode::from_u16(status).unwrap(),
                body.as_bytes(),
                Some(9)
            ),
            expected
        );
    }
}
