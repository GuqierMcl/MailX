use super::*;
use crate::diagnostics::DiagnosticEvent;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn received_as_matches_recipient_headers_of_this_account() {
    let raw = b"Delivered-To: SALES+order@Example.invalid\r\n\r\nhello".to_vec();
    let f = fixture(&[raw]);
    save_alias(&f, "sales@example.invalid", json!({}));
    save_alias(&f, "sales+exact@example.invalid", json!({}));
    save_alias(&f, "*@wild.invalid", json!({}));
    let other = f.add_account("other@example.invalid", "z");
    f.core
        .identity_save(
            serde_json::from_value(json!({
                "accountId": other, "address": "other-alias@example.invalid"
            }))
            .unwrap(),
        )
        .unwrap();

    let set = |to: &str, cc: &str| {
        let addresses = |address: &str| serde_json::to_string(&[who(None, address)]).unwrap();
        f.set_headers(
            0,
            "topic",
            ("Own sender", "sales@example.invalid"),
            (&addresses(to), &addresses(cc), "[]"),
            None,
        );
    };
    let received_as = || f.core.get_email(&f.emails[0]).unwrap().received_as;

    // A concrete match in the delivery headers outranks a wildcard in To.
    set("Cases+tag@Wild.invalid", "outsider@other.invalid");
    assert_eq!(received_as().as_deref(), Some("SALES@Example.invalid"));
    f.db.execute("UPDATE messages SET body_state = 'missing'", [])
        .unwrap();
    assert_eq!(received_as().as_deref(), Some("Cases@Wild.invalid"));

    set("Cases@wild.invalid", "SaLes+order@Example.invalid");
    assert_eq!(received_as().as_deref(), Some("SaLes@Example.invalid"));
    set("fixture+tag@example.invalid", "sales@example.invalid");
    assert_eq!(received_as(), None);
    set("SaLes+exact@Example.invalid", "fixture@example.invalid");
    assert_eq!(received_as().as_deref(), Some("SaLes@Example.invalid"));
    set("other-alias@example.invalid", "outsider@other.invalid");
    assert_eq!(received_as(), None);
}

#[tokio::test]
async fn decisive_recipient_and_primary_only_account_skip_raw_mime() {
    let f = fixture(&[plain("still readable")]);
    f.set_headers(
        0,
        "topic",
        ("Sender", "outside@other.test"),
        (
            "[]",
            &json!([who(None, "Sales+tag@Example.invalid")]).to_string(),
            "[]",
        ),
        None,
    );
    f.db.execute(
        "UPDATE message_bodies SET raw_sha256 = ?1",
        ["0".repeat(64)],
    )
    .unwrap();
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let events = diagnostics.clone();
    f.core
        .accounts()
        .unwrap()
        .set_diagnostics(Some(Arc::new(move |event| {
            events.lock().unwrap().push(event);
        })));
    assert_eq!(f.core.get_email(&f.emails[0]).unwrap().received_as, None);
    save_alias(&f, "sales@example.invalid", json!({}));
    assert_eq!(
        f.core
            .get_email(&f.emails[0])
            .unwrap()
            .received_as
            .as_deref(),
        Some("Sales@Example.invalid")
    );
    f.set_headers(
        0,
        "topic",
        ("Sender", "outside@other.test"),
        (
            &json!([who(None, "fixture@example.invalid")]).to_string(),
            "[]",
            "[]",
        ),
        None,
    );
    assert_eq!(f.core.get_email(&f.emails[0]).unwrap().received_as, None);
    assert!(diagnostics.lock().unwrap().is_empty());
}

#[tokio::test]
async fn broken_delivery_header_source_logs_an_error_and_keeps_mail_readable() {
    let f = fixture(&[plain("still readable")]);
    save_alias(&f, "sales@example.invalid", json!({}));
    f.set_headers(
        0,
        "topic",
        ("Sender", "outside@other.test"),
        ("[]", "[]", "[]"),
        None,
    );
    let before = f.core.get_email(&f.emails[0]).unwrap();
    f.db.execute(
        "UPDATE message_bodies SET raw_sha256 = ?1",
        ["0".repeat(64)],
    )
    .unwrap();
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let events = diagnostics.clone();
    f.core
        .accounts()
        .unwrap()
        .set_diagnostics(Some(Arc::new(move |event| {
            events.lock().unwrap().push(event);
        })));
    let detail = f.core.get_email(&f.emails[0]).unwrap();
    assert_eq!(detail.received_as, None);
    assert_eq!(detail, before);
    assert!(
        detail
            .body
            .unwrap()
            .text
            .unwrap()
            .contains("still readable")
    );
    assert!(matches!(
        diagnostics.lock().unwrap().as_slice(),
        [DiagnosticEvent::ReceivedAsFailure { .. }]
    ));
}
