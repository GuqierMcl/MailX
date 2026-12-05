use super::*;

fn sent(uid: u32, from: &str) -> MessageRecord {
    MessageRecord {
        from_address: from.to_owned(),
        sent_at: Some(format!("2026-10-{uid:02}T08:00:00.000Z")),
        ..record(uid)
    }
}

#[test]
fn suggestions_rank_visible_sent_senders_after_exclusions_with_a_per_account_limit() {
    let mut f = setup();
    let first = f.account.id.clone();
    let primary = f.account.email_address.clone();
    for alias in ["registered@example.test", "*@wild.test"] {
        f.service
            .identity_save(
                serde_json::from_value(json!({
                    "accountId": first, "address": alias
                }))
                .unwrap(),
            )
            .unwrap();
    }
    put(&mut f, &[sent(1, "inbox@example.test")]);
    put_sent(
        &mut f,
        &[
            sent(1, "Top@example.test"),
            sent(2, "TOP@example.test"),
            sent(3, "sixth@example.test"),
            sent(4, "fifth@example.test"),
            sent(5, "fourth@example.test"),
            sent(6, "third@example.test"),
            sent(7, "second@example.test"),
            sent(8, "bad address"),
            sent(9, "REGISTERED@example.test"),
            sent(10, "work@WILD.test"),
            sent(11, &primary),
            sent(12, "*@unused.test"),
        ],
    );
    let (second, target) = add_account(&mut f.service);
    f.account = second.clone();
    f.target = target;
    put_sent(
        &mut f,
        &[
            sent(1, "Top@example.test"),
            sent(2, "work@wild.test"),
            sent(3, "ops*desk@x.test"),
        ],
    );

    let suggestions = f.service.identities_suggestions().unwrap();
    let top = &suggestions[0];
    assert_eq!(top.address, "top@example.test");
    assert_eq!(top.count, 2);
    assert_eq!(top.last_sent_at, "2026-10-02T08:00:00.000Z");
    assert_eq!(
        suggestions
            .iter()
            .filter(|s| s.account_id == first)
            .map(|s| s.address.as_str())
            .collect::<Vec<_>>(),
        [
            "top@example.test",
            "second@example.test",
            "third@example.test",
            "fourth@example.test",
            "fifth@example.test"
        ]
    );
    assert_eq!(
        suggestions
            .iter()
            .filter(|s| s.account_id == second.id)
            .map(|s| s.address.as_str())
            .collect::<Vec<_>>(),
        ["ops*desk@x.test", "work@wild.test", "top@example.test"]
    );

    let dismissed = f
        .service
        .identities_dismiss_suggestion(&first, " TOP@example.test ")
        .unwrap();
    assert!(
        !dismissed
            .iter()
            .any(|s| s.account_id == first && s.address == "top@example.test")
    );
    assert!(
        dismissed
            .iter()
            .any(|s| s.account_id == first && s.address == "sixth@example.test")
    );
    assert!(
        dismissed
            .iter()
            .any(|s| s.account_id == second.id && s.address == "top@example.test")
    );
    assert_eq!(
        dismissed,
        f.service
            .identities_dismiss_suggestion(&first, "top@example.test")
            .unwrap()
    );
    assert_eq!(count(&f.db, "identity_suggestion_dismissals"), 1);
    f.service
        .remove(crate::RemoveAccountRequest {
            account_id: first,
            expected_revision: 1,
            confirm_authoritative_destroy: false,
        })
        .unwrap();
    assert_eq!(count(&f.db, "identity_suggestion_dismissals"), 0);
}
