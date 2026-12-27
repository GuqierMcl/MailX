use super::*;

fn msg(
    uid: u32,
    subject: &str,
    received_at: &str,
    in_reply_to: Option<&str>,
    references: Option<&str>,
) -> MessageRecord {
    MessageRecord {
        subject: subject.into(),
        received_at: received_at.into(),
        in_reply_to: in_reply_to.map(str::to_owned),
        references_header: references.map(str::to_owned),
        ..record(uid)
    }
}

fn mid(uid: u32) -> String {
    format!("message-{uid}@example.test")
}

fn conversation(f: &Fixture, account: &str, uid: u32) -> Option<String> {
    f.db.query_row(
        "SELECT conversation_id FROM messages WHERE account_id = ?1 AND uid = ?2",
        params![account, uid],
        |row| row.get(0),
    )
    .unwrap()
}

fn local_id(f: &Fixture, uid: u32) -> String {
    f.db.query_row(
        "SELECT id FROM messages WHERE account_id = ?1 AND uid = ?2",
        params![f.account.id, uid],
        |row| row.get(0),
    )
    .unwrap()
}

fn cid(f: &Fixture, uid: u32) -> Option<String> {
    conversation(f, &f.account.id, uid)
}

#[test]
fn references_in_reply_to_threads_messages_by_account() {
    let mut f = setup();
    put(
        &mut f,
        &[msg(1, "Hello", "2026-10-01T00:00:00.000Z", None, None)],
    );
    put(
        &mut f,
        &[msg(
            2,
            "Re: Hello",
            "2026-10-02T00:00:00.000Z",
            Some(&mid(1)),
            None,
        )],
    );
    assert!(cid(&f, 1).is_some());
    assert_eq!(cid(&f, 1), cid(&f, 2));
}

#[test]
fn references_header_uses_full_chain() {
    let mut f = setup();
    put(
        &mut f,
        &[
            msg(1, "Plan", "2026-10-01T00:00:00.000Z", None, None),
            msg(
                2,
                "Re: Plan",
                "2026-10-02T00:00:00.000Z",
                Some(&mid(1)),
                Some(&mid(1)),
            ),
            msg(
                3,
                "Re: Plan",
                "2026-10-03T00:00:00.000Z",
                Some(&mid(2)),
                Some(&format!("{} {}", mid(1), mid(2))),
            ),
        ],
    );
    let first = cid(&f, 1);
    assert!(first.is_some());
    assert_eq!(first, cid(&f, 2));
    assert_eq!(first, cid(&f, 3));
}

#[test]
fn a_parent_arriving_after_its_reply_joins_the_reply() {
    let mut f = setup();
    put(
        &mut f,
        &[msg(
            2,
            "Re: Late",
            "2026-10-02T00:00:00.000Z",
            Some(&mid(1)),
            None,
        )],
    );
    assert!(cid(&f, 2).is_some());
    put(
        &mut f,
        &[msg(1, "Late", "2026-10-01T00:00:00.000Z", None, None)],
    );
    assert_eq!(cid(&f, 1), cid(&f, 2));
}

const ME: &str = "lin@example.com";

fn addr(address: &str) -> MailAddress {
    MailAddress {
        name: None,
        address: address.into(),
    }
}

/// A header-less message from `from` to `to`.
fn mail(uid: u32, subject: &str, at: &str, from: &str, to: &[&str]) -> MessageRecord {
    MessageRecord {
        from_address: from.into(),
        to_addresses: to.iter().map(|a| addr(a)).collect(),
        cc_addresses: vec![],
        ..msg(uid, subject, at, None, None)
    }
}

#[test]
fn subject_fallback_groups_a_two_way_exchange_within_30_days() {
    let mut f = setup();
    put(
        &mut f,
        &[mail(
            1,
            "Invoice",
            "2026-09-01T00:00:00.000Z",
            ME,
            &["x@example.test"],
        )],
    );
    put(
        &mut f,
        &[mail(
            2,
            "RE: invoice",
            "2026-09-06T00:00:00.000Z",
            "X@example.test",
            &[ME],
        )],
    );
    put(
        &mut f,
        &[mail(
            3,
            "回复: Invoice",
            "2026-10-07T00:00:00.000Z",
            ME,
            &["x@example.test"],
        )],
    );
    assert!(cid(&f, 1).is_some());
    assert_eq!(cid(&f, 1), cid(&f, 2));
    // 31 days after the first and 31 after the second: out of both windows.
    assert!(cid(&f, 3).is_none());
}

#[test]
fn one_way_notifications_with_the_same_subject_are_not_a_conversation() {
    let mut f = setup();
    let records: Vec<_> = (1..=4)
        .map(|uid| {
            mail(
                uid,
                "Welcome",
                "2026-10-01T00:00:00.000Z",
                "no-reply@example.test",
                &[ME],
            )
        })
        .collect();
    put(&mut f, &records);
    for uid in 1..=4 {
        assert!(cid(&f, uid).is_none(), "{uid}");
        let page = f.service.mail_conversation(&local_id(&f, uid)).unwrap();
        assert_eq!(page.messages.len(), 1);
    }
}

#[test]
fn the_same_subject_with_different_counterparts_is_not_merged() {
    let mut f = setup();
    put(
        &mut f,
        &[
            mail(1, "Hi", "2026-10-01T00:00:00.000Z", ME, &["x@example.test"]),
            mail(
                2,
                "Re: Hi",
                "2026-10-02T00:00:00.000Z",
                "x@example.test",
                &[ME],
            ),
        ],
    );
    put(
        &mut f,
        &[
            mail(3, "Hi", "2026-10-03T00:00:00.000Z", ME, &["y@example.test"]),
            mail(
                4,
                "Re: Hi",
                "2026-10-04T00:00:00.000Z",
                "y@example.test",
                &[ME],
            ),
        ],
    );
    assert!(cid(&f, 1).is_some());
    assert_eq!(cid(&f, 1), cid(&f, 2));
    assert!(cid(&f, 3).is_some());
    assert_eq!(cid(&f, 3), cid(&f, 4));
    assert_ne!(cid(&f, 1), cid(&f, 3));
}

#[test]
fn siblings_referencing_an_uncached_root_share_a_conversation() {
    let mut f = setup();
    let root = "root@example.test";
    put(
        &mut f,
        &[
            msg(
                1,
                "Re: [repo] PR",
                "2026-10-01T00:00:00.000Z",
                Some(root),
                Some(root),
            ),
            msg(
                2,
                "Re: [repo] PR",
                "2026-10-02T00:00:00.000Z",
                Some(root),
                Some(root),
            ),
            msg(
                3,
                "Re: [repo] PR",
                "2026-10-03T00:00:00.000Z",
                Some(root),
                Some(root),
            ),
        ],
    );
    assert!(cid(&f, 1).is_some());
    assert_eq!(cid(&f, 1), cid(&f, 2));
    assert_eq!(cid(&f, 1), cid(&f, 3));
}

#[test]
fn a_self_sent_message_in_sent_and_inbox_is_listed_once() {
    let mut f = setup();
    let mut sent = mail(11, "Note", "2026-10-01T00:00:00.000Z", ME, &[ME]);
    sent.message_id_header = Some("self@example.test".into());
    let mut inbox = sent.clone();
    inbox.uid = 12;
    inbox.received_at = "2026-10-01T00:00:05.000Z".into();
    put_sent(&mut f, &[sent]);
    put(&mut f, &[inbox]);
    put(
        &mut f,
        &[msg(
            13,
            "Re: Note",
            "2026-10-02T00:00:00.000Z",
            Some("self@example.test"),
            None,
        )],
    );
    for opened in [11, 12] {
        let page = f.service.mail_conversation(&local_id(&f, 13)).unwrap();
        assert_eq!(page.messages.len(), 2);
        let page = f.service.mail_conversation(&local_id(&f, opened)).unwrap();
        assert_eq!(page.messages.len(), 2, "{opened}");
        assert!(page.messages.iter().any(|m| m.id == local_id(&f, opened)));
    }
    // Not opened: the non-Sent copy wins.
    let page = f.service.mail_conversation(&local_id(&f, 13)).unwrap();
    assert!(page.messages.iter().any(|m| m.id == local_id(&f, 12)));
    assert!(page.messages.iter().all(|m| m.id != local_id(&f, 11)));
}

#[test]
fn rethread_step_rebuilds_old_rows_and_finishes() {
    let mut f = setup();
    put(
        &mut f,
        &[
            msg(1, "Ask", "2026-10-01T00:00:00.000Z", None, None),
            msg(
                2,
                "Re: Ask",
                "2026-10-02T00:00:00.000Z",
                Some(&mid(1)),
                None,
            ),
            msg(3, "Alone", "2026-10-03T00:00:00.000Z", None, None),
        ],
    );
    f.db.execute(
        "UPDATE messages SET conversation_id = NULL, threading_version = 0",
        [],
    )
    .unwrap();
    assert!(cid(&f, 1).is_none());
    assert_eq!(f.service.rethread_step(2).unwrap(), 2);
    assert_eq!(f.service.rethread_step(2).unwrap(), 1);
    assert_eq!(f.service.rethread_step(2).unwrap(), 0);
    assert!(cid(&f, 1).is_some());
    assert_eq!(cid(&f, 1), cid(&f, 2));
    assert!(cid(&f, 3).is_none());
    let pending: i64 =
        f.db.query_row(
            "SELECT COUNT(*) FROM messages WHERE threading_version < 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(pending, 0);
}

#[test]
fn processed_rows_are_marked_even_when_they_stay_solo() {
    let mut f = setup();
    put(
        &mut f,
        &[msg(1, "Alone", "2026-10-01T00:00:00.000Z", None, None)],
    );
    assert!(cid(&f, 1).is_none());
    let version: i64 =
        f.db.query_row(
            "SELECT threading_version FROM messages WHERE uid = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let generation: i64 =
        f.db.query_row(
            "SELECT generation FROM threading_state WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(version, generation);
}

#[test]
fn subject_fallback_skipped_when_header_exists() {
    let mut f = setup();
    put(
        &mut f,
        &[
            msg(2, "Other", "2026-10-01T00:00:00.000Z", None, None),
            msg(1, "Topic", "2026-10-02T00:00:00.000Z", None, Some(&mid(2))),
        ],
    );
    put(
        &mut f,
        &[msg(3, "Topic", "2026-10-03T00:00:00.000Z", None, None)],
    );
    assert!(cid(&f, 1).is_some());
    assert_ne!(cid(&f, 1), cid(&f, 3));
    assert!(cid(&f, 3).is_none());
}

#[test]
fn cross_account_messages_not_merged() {
    let mut f = setup();
    let (other, other_target) = add_account(&mut f.service);
    f.service
        .ensure_generation(&other_target, "2026-09-18")
        .unwrap()
        .unwrap();
    let shared = msg(1, "Same", "2026-10-01T00:00:00.000Z", None, None);
    let reply = msg(
        2,
        "Re: Same",
        "2026-10-02T00:00:00.000Z",
        Some(&mid(1)),
        None,
    );
    put(&mut f, &[shared.clone(), reply.clone()]);
    f.service
        .store_message_batch(&other_target, &[reply], 2)
        .unwrap()
        .unwrap();
    // The other account only has the reply; its parent lives in the first account.
    let here = cid(&f, 2);
    let there = conversation(&f, &other.id, 2);
    assert!(here.is_some() && there.is_some());
    assert_ne!(here, there);
    assert_eq!(cid(&f, 1), here);
}

#[test]
fn get_conversation_returns_all_messages() {
    let mut f = setup();
    put(
        &mut f,
        &[
            msg(
                3,
                "Re: Ask",
                "2026-10-03T00:00:00.000Z",
                Some(&mid(2)),
                Some(&format!("{} {}", mid(1), mid(2))),
            ),
            msg(1, "Ask", "2026-10-01T00:00:00.000Z", None, None),
            msg(
                2,
                "Re: Ask",
                "2026-10-02T00:00:00.000Z",
                Some(&mid(1)),
                Some(&mid(1)),
            ),
            msg(4, "Unrelated", "2026-10-04T00:00:00.000Z", None, None),
        ],
    );
    let page = f.service.mail_conversation(&local_id(&f, 2)).unwrap();
    let ids: Vec<_> = page.messages.iter().map(|m| m.id.clone()).collect();
    assert_eq!(ids, [local_id(&f, 1), local_id(&f, 2), local_id(&f, 3)]);
    assert!(page.possibly_incomplete, "backfill has not finished");
}

#[test]
fn get_conversation_degrades_gracefully_for_solo_message() {
    let mut f = setup();
    put(
        &mut f,
        &[msg(1, "Alone", "2026-10-01T00:00:00.000Z", None, None)],
    );
    assert!(cid(&f, 1).is_none());
    let id = local_id(&f, 1);
    let page = f.service.mail_conversation(&id).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].id, id);
    assert!(!page.possibly_incomplete);
    assert_eq!(
        f.service
            .mail_conversation(&Uuid::new_v4().to_string())
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

#[test]
fn subject_fallback_skipped_for_large_groups() {
    let mut f = setup();
    let records: Vec<_> = (1..=21)
        .map(|uid| msg(uid, "Weekly digest", "2026-10-01T00:00:00.000Z", None, None))
        .collect();
    put(&mut f, &records);
    for uid in 1..=21 {
        assert!(cid(&f, uid).is_none(), "{uid}");
    }
}

#[test]
fn junk_and_trash_copies_are_left_out_of_a_conversation() {
    let mut f = setup();
    put(
        &mut f,
        &[
            msg(1, "Ask", "2026-10-01T00:00:00.000Z", None, None),
            msg(
                2,
                "Re: Ask",
                "2026-10-02T00:00:00.000Z",
                Some(&mid(1)),
                None,
            ),
        ],
    );
    f.db.execute(
        "UPDATE folders SET role = 'trash' WHERE id = (SELECT folder_id FROM messages WHERE uid = 2)",
        [],
    )
    .unwrap();
    // Both copies now sit in Trash: only the opened one remains.
    let page = f.service.mail_conversation(&local_id(&f, 2)).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].id, local_id(&f, 2));
}

#[test]
fn adopt_merges_two_active_threads_when_bridge_arrives() {
    let mut f = setup();
    put(
        &mut f,
        &[
            msg(1, "Topic", "2026-10-01T00:00:00.000Z", None, None),
            msg(
                2,
                "Re: Topic",
                "2026-10-02T00:00:00.000Z",
                Some(&mid(1)),
                None,
            ),
            msg(3, "Topic", "2026-10-03T00:00:00.000Z", None, None),
            msg(
                4,
                "Re: Topic",
                "2026-10-04T00:00:00.000Z",
                Some(&mid(3)),
                None,
            ),
        ],
    );
    let c1 = cid(&f, 1).unwrap();
    let c3 = cid(&f, 3).unwrap();
    assert_ne!(c1, c3);
    // Bridge message references both threads: adopt() must union-merge them into one cid.
    put(
        &mut f,
        &[msg(
            5,
            "Re: Topic",
            "2026-10-05T00:00:00.000Z",
            Some(&mid(4)),
            Some(&format!("{} {}", mid(1), mid(3))),
        )],
    );
    let merged = cid(&f, 5).unwrap();
    for uid in 1..=5 {
        assert_eq!(cid(&f, uid).as_deref(), Some(merged.as_str()), "uid={uid}");
    }
}

#[test]
fn subject_change_threading_keep_vs_split_rebuilds_conversations() {
    let mut f = setup();
    put(
        &mut f,
        &[
            msg(1, "1", "2026-10-01T00:00:00.000Z", None, None),
            msg(
                2,
                "12",
                "2026-10-02T00:00:00.000Z",
                Some(&mid(1)),
                Some(&mid(1)),
            ),
            msg(
                3,
                "Re: 12",
                "2026-10-03T00:00:00.000Z",
                Some(&mid(2)),
                Some(&format!("{} {}", mid(1), mid(2))),
            ),
            msg(
                4,
                "123",
                "2026-10-04T00:00:00.000Z",
                Some(&mid(3)),
                Some(&format!("{} {} {}", mid(1), mid(2), mid(3))),
            ),
        ],
    );
    // Default Keep: all 4 belong to one conversation.
    assert!(cid(&f, 1).is_some());
    assert_eq!(cid(&f, 1), cid(&f, 2));
    assert_eq!(cid(&f, 1), cid(&f, 3));
    assert_eq!(cid(&f, 1), cid(&f, 4));

    // Switch to Split and drain background rethread batches.
    assert!(
        f.service
            .set_subject_change_threading(crate::settings::SubjectChangeThreading::Split)
            .unwrap()
    );
    loop {
        let step = f.service.rethread_step_detailed(2).unwrap();
        if !step.has_more {
            break;
        }
    }
    assert_ne!(cid(&f, 1), cid(&f, 2));
    assert_eq!(cid(&f, 2), cid(&f, 3));
    assert_ne!(cid(&f, 2), cid(&f, 4));

    // Switch back to Keep and drain: all 4 rejoin one conversation.
    assert!(
        f.service
            .set_subject_change_threading(crate::settings::SubjectChangeThreading::Keep)
            .unwrap()
    );
    loop {
        let step = f.service.rethread_step_detailed(2).unwrap();
        if !step.has_more {
            break;
        }
    }
    assert!(cid(&f, 1).is_some());
    assert_eq!(cid(&f, 1), cid(&f, 2));
    assert_eq!(cid(&f, 1), cid(&f, 3));
    assert_eq!(cid(&f, 1), cid(&f, 4));
}

#[test]
fn list_emails_group_conversations_collapses_threads_and_scopes_members() {
    let mut f = setup();
    let mut m1 = mail(
        1,
        "Plan",
        "2026-10-01T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    m1.is_read = false;
    let mut m2 = mail(
        2,
        "Re: Plan",
        "2026-10-02T00:00:00.000Z",
        ME,
        &["alice@example.test"],
    );
    m2.in_reply_to = Some(mid(1));
    m2.is_read = true;
    let mut m3 = mail(
        3,
        "Re: Plan",
        "2026-10-03T00:00:00.000Z",
        "bob@example.test",
        &[ME],
    );
    m3.in_reply_to = Some(mid(2));
    m3.references_header = Some(format!("{} {}", mid(1), mid(2)));
    m3.is_read = true;
    m3.has_attachment = true;
    put(&mut f, &[m1, m3]);
    put_sent(&mut f, &[m2]);

    // Inbox list with group_conversations: true collapses m1 & m3 into m3, while thread total = 3 (including Sent m2)
    // and members = [m3, m1] (strictly Inbox — never Sent m2!).
    let page = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.items.len(), 1);
    let rep = &page.items[0];
    assert_eq!(rep.id, local_id(&f, 3));
    assert!(!rep.is_read, "rolled-up unread state from m1");
    assert!(rep.has_attachment);
    let tg = rep.thread_group.as_ref().expect("thread_group present");
    assert_eq!(tg.total, 3);
    assert_eq!(tg.unread, 1);
    assert_eq!(tg.participant_count, 3);
    assert_eq!(
        tg.counterpart.as_ref().map(|c| c.address.as_str()),
        Some("bob@example.test")
    );
    let member_ids: Vec<&str> = tg.members.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(member_ids, vec![local_id(&f, 3), local_id(&f, 1)]);
    assert!(!member_ids.contains(&local_id(&f, 2).as_str()));
    let sent_member_ids: Vec<&str> = tg.sent_members.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(sent_member_ids, vec![local_id(&f, 2)]);
    assert!(!tg.sent_members[0].local_only);

    // Sent view already holds m2 inside `members`, so `sent_members` stays empty.
    let sent_page = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Sent),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(sent_page.items.len(), 1);
    let sent_tg = sent_page.items[0]
        .thread_group
        .as_ref()
        .expect("sent thread_group present");
    assert_eq!(
        sent_tg
            .members
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        vec![local_id(&f, 2)]
    );
    assert!(sent_tg.sent_members.is_empty());

    // Even when a Sent-view filter hides a sibling Sent reply, Sent view still leaves `sent_members` empty.
    let mut m4_sent = mail(
        4,
        "Re: Plan",
        "2026-10-04T00:00:00.000Z",
        ME,
        &["bob@example.test"],
    );
    m4_sent.in_reply_to = Some(mid(3));
    m4_sent.references_header = Some(format!("{} {} {}", mid(1), mid(2), mid(3)));
    m4_sent.is_flagged = true;
    put_sent(&mut f, &[m4_sent]);
    let filtered_sent_page = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Sent),
            starred: Some(true),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(filtered_sent_page.items.len(), 1);
    let filtered_sent_tg = filtered_sent_page.items[0]
        .thread_group
        .as_ref()
        .expect("filtered sent thread_group present");
    assert!(filtered_sent_tg.sent_members.is_empty());

    // Without group_conversations: Inbox lists m3 and m1 separately without thread_group.
    let ungrouped = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: false,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(ungrouped.items.len(), 2);
    assert!(
        ungrouped
            .items
            .iter()
            .all(|item| item.thread_group.is_none())
    );
}

#[test]
fn local_sent_reply_echoes_in_conversation_and_deduplicates_server_copy() {
    let mut f = setup();
    let m1 = mail(
        1,
        "Sync",
        "2026-10-01T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    put(&mut f, &[m1]);
    let conv_id = "conv-local-echo";
    f.db.execute(
        "UPDATE messages SET conversation_id = ?1 WHERE uid = 1",
        [conv_id],
    )
    .unwrap();
    let envelope = serde_json::json!({
        "from": ME,
        "fromName": "Lin",
        "recipients": ["alice@example.test"],
        "explicitRecipientCount": 1
    })
    .to_string();
    let outbox_id = Uuid::new_v4().to_string();
    let cm_id = Uuid::new_v4().to_string();
    let local_sent_id = format!("{LOCAL_SENT_PREFIX}{outbox_id}");
    let snapshot_hash = "a".repeat(64);
    f.db.execute(
        "INSERT INTO outbox (id, account_id, client_mutation_id, queue_canonical, message_id,
            mime, envelope, subject, recipients_preview, recipient_count, state, not_before,
            first_queued_at, accepted_at, snapshot_hash, snapshot_size, attachment_count, preview,
            conversation_id, in_reply_to, created_at, updated_at)
         VALUES (?5, ?1, ?6, '{}', '<local-reply@example.test>', x'00', ?2, 'Re: Sync',
            '[\"alice@example.test\"]', 1, 'accepted', '2026-10-02T00:00:00.000Z',
            '2026-10-02T00:00:00.000Z', '2026-10-02T00:00:00.000Z', ?7, 10, 0,
            'Got it', ?3, ?4, '2026-10-02T00:00:00.000Z', '2026-10-02T00:00:00.000Z')",
        params![
            f.account.id,
            envelope,
            conv_id,
            mid(1),
            outbox_id,
            cm_id,
            snapshot_hash
        ],
    )
    .unwrap();

    // Seed from server message includes local-sent:<outbox_id> immediately.
    let from_server = f.service.mail_conversation(&local_id(&f, 1)).unwrap();
    let ids: Vec<&str> = from_server.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec![local_id(&f, 1), local_sent_id.clone()]);

    // Grouped Inbox list row for this 2-message (1 Inbox + 1 local-sent) thread carries
    // local-sent:<outbox_id> in `sent_members` with `local_only: true`.
    let inbox_local = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(inbox_local.items.len(), 1);
    let local_tg = inbox_local.items[0]
        .thread_group
        .as_ref()
        .expect("thread_group present for 1 Inbox + 1 local-sent");
    assert_eq!(local_tg.total, 2);
    assert_eq!(local_tg.members.len(), 1);
    assert_eq!(local_tg.sent_members.len(), 1);
    assert_eq!(local_tg.sent_members[0].id, local_sent_id);
    assert!(local_tg.sent_members[0].local_only);

    // Seed directly from local-sent:<outbox_id> also returns the full conversation.
    let from_local = f.service.mail_conversation(&local_sent_id).unwrap();
    let local_ids: Vec<&str> = from_local.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(local_ids, vec![local_id(&f, 1), local_sent_id]);

    // Once the server Sent copy with the same Message-ID arrives, collapse_copies deduplicates them (preferring server copy).
    let mut server_copy = mail(
        2,
        "Re: Sync",
        "2026-10-02T00:00:01.000Z",
        ME,
        &["alice@example.test"],
    );
    server_copy.message_id_header = Some("local-reply@example.test".into());
    server_copy.in_reply_to = Some(mid(1));
    put_sent(&mut f, &[server_copy]);
    let deduped = f.service.mail_conversation(&local_id(&f, 1)).unwrap();
    let deduped_ids: Vec<&str> = deduped.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(deduped_ids, vec![local_id(&f, 1), local_id(&f, 2)]);

    let inbox_deduped = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    let deduped_tg = inbox_deduped.items[0]
        .thread_group
        .as_ref()
        .expect("thread_group present after server Sent arrives");
    assert_eq!(deduped_tg.sent_members.len(), 1);
    assert_eq!(deduped_tg.sent_members[0].id, local_id(&f, 2));
    assert!(!deduped_tg.sent_members[0].local_only);
}

#[test]
fn threading_queries_use_expected_indexes() {
    let f = setup();
    let explain = |sql: &str| -> String {
        let mut stmt = f.db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        stmt.query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(
        explain("SELECT id FROM messages WHERE account_id = 'a' AND conversation_id = 'c'")
            .contains("messages_by_conversation")
    );
    let outbox_plan = explain(
        "SELECT id FROM outbox WHERE account_id = 'a' AND conversation_id = 'c' AND state = 'accepted' AND server_copy_message_id IS NULL AND deleted_locally_at IS NULL AND snapshot_released_at IS NULL AND snapshot_hash IS NOT NULL",
    );
    assert!(
        outbox_plan.contains("outbox_by_conversation"),
        "expected outbox_by_conversation in plan, got: {outbox_plan}"
    );
    assert!(
        explain("SELECT id FROM messages WHERE threading_version < 1 AND remote_state = 'present' ORDER BY received_at ASC, id ASC LIMIT 50")
            .contains("messages_pending_rethread")
    );
    assert!(
        explain("SELECT id FROM messages WHERE account_id = 'a' AND remote_state = 'present' AND (received_at, id) > ('2026-01-01', 'id1') ORDER BY received_at ASC, id ASC LIMIT 50")
            .contains("messages_by_account")
    );
}

#[test]
fn out_of_order_middle_reply_merges_active_child_conversation() {
    let mut f = setup();
    // A arrives first (solo), then C arrives referencing only B (gets its own active cid),
    // then B arrives referencing A. Under Keep, all 3 must union-merge into one conversation.
    let m1 = mail(
        1,
        "Alpha",
        "2026-10-01T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    let mut m3 = mail(
        3,
        "Re: Alpha",
        "2026-10-03T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    m3.in_reply_to = Some(mid(2));
    let mut m2 = mail(
        2,
        "Re: Alpha",
        "2026-10-02T00:00:00.000Z",
        ME,
        &["alice@example.test"],
    );
    m2.in_reply_to = Some(mid(1));

    put(&mut f, &[m1]);
    put(&mut f, &[m3]);
    let c1 = cid(&f, 3).expect("C opens a conversation when referencing uncached B");
    put_sent(&mut f, &[m2]);

    let a_cid = cid(&f, 1).expect("A linked");
    let b_cid = cid(&f, 2).expect("B linked");
    let c_cid = cid(&f, 3).expect("C linked");
    assert_eq!(a_cid, b_cid);
    assert_eq!(
        b_cid, c_cid,
        "C's active cid ({c1}) must union-merge into (A, B)"
    );

    // Under Split, if an out-of-order child C changed subject, B must NOT merge C into (A, B).
    let mut f_split = setup();
    f_split
        .service
        .set_subject_change_threading(crate::settings::SubjectChangeThreading::Split)
        .unwrap();
    while f_split.service.rethread_step_detailed(50).unwrap().has_more {}
    let s1 = mail(
        10,
        "Topic One",
        "2026-10-01T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    let mut s3 = mail(
        12,
        "Re: Topic Two",
        "2026-10-03T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    s3.in_reply_to = Some(mid(11));
    let mut s2 = mail(
        11,
        "Re: Topic One",
        "2026-10-02T00:00:00.000Z",
        ME,
        &["alice@example.test"],
    );
    s2.in_reply_to = Some(mid(10));

    put(&mut f_split, &[s1]);
    put(&mut f_split, &[s3]);
    put_sent(&mut f_split, &[s2]);

    assert_eq!(cid(&f_split, 10), cid(&f_split, 11));
    assert_ne!(cid(&f_split, 11), cid(&f_split, 12));
}

#[test]
fn split_rebuild_preserves_outbox_child_thread_and_falls_through_references() {
    let mut f = setup();
    let m1 = mail(
        1,
        "Topic 1",
        "2026-10-01T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    put(&mut f, &[m1]);

    // User sends outbox reply O with changed subject "Topic 2", then Alice replies B "Re: Topic 2"
    // referencing O while O is still unreconciled in outbox.
    let envelope = serde_json::json!({
        "from": ME,
        "fromName": "Lin",
        "recipients": ["alice@example.test"],
        "explicitRecipientCount": 1
    })
    .to_string();
    let outbox_id = Uuid::new_v4().to_string();
    let cm_id = Uuid::new_v4().to_string();
    let snapshot_hash = "b".repeat(64);
    let outbox_mid = "outbox-split-child@example.test";
    f.db.execute(
        "INSERT INTO outbox (id, account_id, client_mutation_id, queue_canonical, message_id,
            mime, envelope, subject, recipients_preview, recipient_count, state, not_before,
            first_queued_at, accepted_at, snapshot_hash, snapshot_size, attachment_count, preview,
            conversation_id, in_reply_to, references_header, created_at, updated_at)
         VALUES (?5, ?1, ?6, '{}', ?7, x'00', ?2, 'Topic 2',
            '[\"alice@example.test\"]', 1, 'accepted', '2026-10-02T00:00:00.000Z',
            '2026-10-02T00:00:00.000Z', '2026-10-02T00:00:00.000Z', ?8, 10, 0,
            'Branching topic', NULL, ?3, ?4, '2026-10-02T00:00:00.000Z', '2026-10-02T00:00:00.000Z')",
        params![
            f.account.id,
            envelope,
            mid(1),
            mid(1),
            outbox_id,
            cm_id,
            format!("<{outbox_mid}>"),
            snapshot_hash
        ],
    )
    .unwrap();

    let mut m2 = mail(
        2,
        "Re: Topic 2",
        "2026-10-03T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    m2.in_reply_to = Some(outbox_mid.to_owned());
    m2.references_header = Some(format!("{} {outbox_mid}", mid(1)));
    put(&mut f, &[m2]);

    // Switch to Split and run the full background rebuild.
    f.service
        .set_subject_change_threading(crate::settings::SubjectChangeThreading::Split)
        .unwrap();
    while f.service.rethread_step_detailed(50).unwrap().has_more {}

    let outbox_cid: Option<String> =
        f.db.query_row(
            "SELECT conversation_id FROM outbox WHERE id = ?1",
            [&outbox_id],
            |row| row.get(0),
        )
        .unwrap();
    let m2_cid = cid(&f, 2);
    assert!(outbox_cid.is_some(), "outbox O must stay linked to child B");
    assert_eq!(outbox_cid, m2_cid);
    assert_ne!(
        cid(&f, 1),
        m2_cid,
        "A (Topic 1) must stay split from (O, B)"
    );

    // resolve_outbox_conversation_id falls through past a subject-incompatible source_email_id (m2)
    // to match a subject-compatible ancestor (m1) listed in References.
    let m1_id = local_id(&f, 1);
    let m2_id = local_id(&f, 2);
    let resolved = crate::storage::conversations::resolve_outbox_conversation_id(
        &f.db,
        &f.account.id,
        Some(&m2_id),
        "Re: Topic 1",
        Some(outbox_mid),
        Some(&format!("{} {outbox_mid}", mid(1))),
        None,
        crate::settings::SubjectChangeThreading::Split,
        3,
    )
    .unwrap();
    assert!(resolved.is_some());
    let m1_cid_after: Option<String> =
        f.db.query_row(
            "SELECT conversation_id FROM messages WHERE id = ?1",
            [&m1_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(resolved, m1_cid_after);
}

#[test]
fn list_emails_thread_group_dedups_own_aliases_and_aligns_participant_unread() {
    let mut f = setup();
    let alias = "alias@example.test";
    f.db.execute(
        "INSERT INTO sender_identities (id, account_id, address, sender_name, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'Lin Alias', '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z')",
        params![Uuid::new_v4().to_string(), f.account.id, alias],
    )
    .unwrap();

    // m1 (Inbox, read) from Alice, m2 (Sent, unread to simulate out-of-scope unread) from primary ME,
    // m3 (Sent, read) from own alias.
    let mut m1 = mail(
        1,
        "Aliases",
        "2026-10-01T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    m1.is_read = true;
    let mut m2 = mail(
        2,
        "Re: Aliases",
        "2026-10-02T00:00:00.000Z",
        ME,
        &["alice@example.test"],
    );
    m2.in_reply_to = Some(mid(1));
    m2.is_read = false;
    let mut m3 = mail(
        3,
        "Re: Aliases",
        "2026-10-03T00:00:00.000Z",
        alias,
        &["alice@example.test"],
    );
    m3.in_reply_to = Some(mid(2));
    m3.references_header = Some(format!("{} {}", mid(1), mid(2)));
    m3.is_read = true;

    put(&mut f, &[m1]);
    put_sent(&mut f, &[m2, m3]);

    let page = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.items.len(), 1);
    let tg = page.items[0].thread_group.as_ref().expect("thread_group");
    assert_eq!(tg.total, 3);
    // Primary ME and own alias collapse into a single `is_self: true` participant.
    assert_eq!(tg.participant_count, 2);
    assert_eq!(tg.participants.len(), 2);
    assert_eq!(tg.participants.iter().filter(|p| p.is_self).count(), 1);
    // In Inbox, all in-scope members (m1) are read, so no participant carries `has_unread: true`.
    assert_eq!(tg.unread, 0);
    assert!(tg.participants.iter().all(|p| !p.has_unread));
}

#[test]
fn list_emails_thread_group_tracks_turn_based_replied_state_across_views() {
    let mut f = setup();
    // Alice (m1, without IMAP \Answered) -> Me (m2 in Sent): latest turn was answered by me.
    let m1 = mail(
        1,
        "Quote",
        "2026-10-01T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    let mut m2 = mail(
        2,
        "Re: Quote",
        "2026-10-02T00:00:00.000Z",
        ME,
        &["alice@example.test"],
    );
    m2.in_reply_to = Some(mid(1));
    put(&mut f, &[m1]);
    put_sent(&mut f, &[m2]);

    // Both Inbox (representative = m1) and cross-folder (representative = Sent m2) report is_replied = true.
    let inbox_page = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(inbox_page.items.len(), 1);
    assert!(inbox_page.items[0].is_replied);

    let all_page = f
        .service
        .list_emails(&EmailListQuery {
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(all_page.items.len(), 1);
    assert_eq!(all_page.items[0].id, local_id(&f, 2));
    assert!(all_page.items[0].is_replied);

    // Once Alice replies back (m3), the ball returns to us and is_replied clears in both views.
    let mut m3 = mail(
        3,
        "Re: Quote",
        "2026-10-03T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    m3.in_reply_to = Some(mid(2));
    m3.references_header = Some(format!("{} {}", mid(1), mid(2)));
    put(&mut f, &[m3]);

    let inbox_after = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert!(!inbox_after.items[0].is_replied);

    let all_after = f
        .service
        .list_emails(&EmailListQuery {
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert!(!all_after.items[0].is_replied);

    // An outbound-only thread (Me -> Me follow-up, no external message) must stay is_replied = false.
    let o1 = mail(
        10,
        "Outbound",
        "2026-10-04T00:00:00.000Z",
        ME,
        &["bob@example.test"],
    );
    let mut o2 = mail(
        11,
        "Re: Outbound",
        "2026-10-05T00:00:00.000Z",
        ME,
        &["bob@example.test"],
    );
    o2.in_reply_to = Some(mid(10));
    put_sent(&mut f, &[o1, o2]);

    let sent_page = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Sent),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    let outbound_row = sent_page
        .items
        .iter()
        .find(|item| item.id == local_id(&f, 11))
        .expect("outbound thread row");
    assert!(!outbound_row.is_replied);
}

#[test]
fn rethread_backfills_legacy_outbox_headers_from_mime_snapshot() {
    let mut f = setup();
    put(
        &mut f,
        &[mail(
            1,
            "Sync",
            "2026-10-01T00:00:00.000Z",
            "alice@example.test",
            &[ME],
        )],
    );

    // Store two pre-v2 unreconciled outbox rows (conversation_id / in_reply_to / references_header all NULL):
    // 1. A reply whose frozen MIME snapshot carries In-Reply-To & References pointing to msg 1.
    // 2. A brand-new / detached message whose frozen MIME snapshot has no threading headers.
    let reply_raw = format!(
        "From: {ME}\r\nTo: alice@example.test\r\nSubject: Re: Sync\r\nMessage-ID: <legacy-reply@example.test>\r\nIn-Reply-To: <{}>\r\nReferences: <{}>\r\n\r\nGot it",
        mid(1),
        mid(1),
    );
    let reply_blob = f.service.body_blobs().put(reply_raw.as_bytes()).unwrap();
    let reply_outbox_id = "00000000-0000-4000-8000-000000000301";
    let reply_local_id = format!("local-sent:{reply_outbox_id}");

    let solo_raw = format!(
        "From: {ME}\r\nTo: bob@example.test\r\nSubject: Standalone\r\nMessage-ID: <legacy-solo@example.test>\r\n\r\nHello",
    );
    let solo_blob = f.service.body_blobs().put(solo_raw.as_bytes()).unwrap();
    let solo_outbox_id = "00000000-0000-4000-8000-000000000302";

    let envelope = format!(
        r#"{{"from":"{ME}","fromName":"Me","recipients":["alice@example.test"],"explicitRecipientCount":1}}"#
    );
    f.db.execute(
        "INSERT INTO outbox (id, account_id, client_mutation_id, queue_canonical, message_id,
            mime, envelope, subject, recipients_preview, recipient_count, state, not_before,
            first_queued_at, accepted_at, snapshot_hash, snapshot_size, attachment_count, preview,
            created_at, updated_at)
         VALUES (?1, ?2, '00000000-0000-4000-8000-000000000401', '{}', '<legacy-reply@example.test>', x'00', ?3, 'Re: Sync',
            '[\"alice@example.test\"]', 1, 'accepted', '2026-10-02T00:00:00.000Z',
            '2026-10-02T00:00:00.000Z', '2026-10-02T00:00:00.000Z', ?4, ?5, 0,
            'Got it', '2026-10-02T00:00:00.000Z', '2026-10-02T00:00:00.000Z')",
        params![
            reply_outbox_id,
            f.account.id,
            envelope,
            reply_blob.sha256,
            reply_blob.size as i64,
        ],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO outbox (id, account_id, client_mutation_id, queue_canonical, message_id,
            mime, envelope, subject, recipients_preview, recipient_count, state, not_before,
            first_queued_at, accepted_at, snapshot_hash, snapshot_size, attachment_count, preview,
            created_at, updated_at)
         VALUES (?1, ?2, '00000000-0000-4000-8000-000000000402', '{}', '<legacy-solo@example.test>', x'00', ?3, 'Standalone',
            '[\"bob@example.test\"]', 1, 'accepted', '2026-10-02T01:00:00.000Z',
            '2026-10-02T01:00:00.000Z', '2026-10-02T01:00:00.000Z', ?4, ?5, 0,
            'Hello', '2026-10-02T01:00:00.000Z', '2026-10-02T01:00:00.000Z')",
        params![
            solo_outbox_id,
            f.account.id,
            envelope,
            solo_blob.sha256,
            solo_blob.size as i64,
        ],
    )
    .unwrap();

    // Simulate a database upgraded from rule_version = 2 where rebuild_done was already 1.
    f.db.execute(
        "UPDATE threading_state SET generation = 2, rule_version = 2, policy = 'keep', rebuild_done = 1 WHERE id = 1",
        [],
    )
    .unwrap();
    assert!(
        f.service
            .set_subject_change_threading(crate::settings::SubjectChangeThreading::Keep)
            .unwrap(),
        "rule_version bump must schedule background rethread"
    );
    while f.service.rethread_step_detailed(50).unwrap().has_more {}

    let (backfilled_cid, backfilled_reply, backfilled_refs): (
        Option<String>,
        Option<String>,
        Option<String>,
    ) =
        f.db.query_row(
            "SELECT conversation_id, in_reply_to, references_header FROM outbox WHERE id = ?1",
            [reply_outbox_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert!(backfilled_cid.is_some());
    assert_eq!(backfilled_cid, cid(&f, 1));
    assert_eq!(backfilled_reply.as_deref(), Some(mid(1).as_str()));
    assert_eq!(backfilled_refs.as_deref(), Some(mid(1).as_str()));

    let solo_cid: Option<String> =
        f.db.query_row(
            "SELECT conversation_id FROM outbox WHERE id = ?1",
            [solo_outbox_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        solo_cid.is_none(),
        "standalone outbox row must stay unlinked"
    );

    // Both the inbox message and the legacy local-sent reply now appear in the conversation.
    let conv = f.service.mail_conversation(&local_id(&f, 1)).unwrap();
    let ids: Vec<&str> = conv.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec![local_id(&f, 1), reply_local_id]);
}

#[test]
fn rethread_step_with_budget_resumes_mid_batch_via_cursor() {
    let mut f = setup();
    let mut records = Vec::new();
    // Seed 12 messages across two chains (exceeding the 8-row sub-batch size).
    for i in 1..=12u32 {
        let day = format!("2026-10-{i:02}T00:00:00.000Z");
        let subject = if i % 2 == 1 { "Chain A" } else { "Chain B" };
        let mut msg = mail(i, subject, &day, "alice@example.test", &[ME]);
        if i > 2 {
            msg.in_reply_to = Some(mid(i - 2));
            msg.references_header = Some(mid(i - 2));
        }
        records.push(msg);
    }
    put(&mut f, &records);

    // Trigger a fresh generation rebuild.
    assert!(
        f.service
            .set_subject_change_threading(crate::settings::SubjectChangeThreading::Split)
            .unwrap()
    );

    // A zero budget processes exactly the first sub-batch (8 rows) and saves the cursor.
    let first = f
        .service
        .rethread_step_with_budget(40, Some(std::time::Duration::ZERO))
        .unwrap();
    assert_eq!(first.processed, 8);
    assert!(first.has_more);
    assert!(!first.rebuild_finished);

    // Subsequent step finishes the remaining 4 rows cleanly.
    let second = f
        .service
        .rethread_step_with_budget(40, Some(std::time::Duration::from_secs(5)))
        .unwrap();
    assert_eq!(second.processed, 4);
    assert!(!second.has_more);
    assert!(second.rebuild_finished);

    // Verify odd UIDs share one conversation and even UIDs share another.
    let chain_a = cid(&f, 1).expect("chain A cid");
    let chain_b = cid(&f, 2).expect("chain B cid");
    assert_ne!(chain_a, chain_b);
    for i in (1..=12u32).step_by(2) {
        assert_eq!(cid(&f, i).as_deref(), Some(chain_a.as_str()));
    }
    for i in (2..=12u32).step_by(2) {
        assert_eq!(cid(&f, i).as_deref(), Some(chain_b.as_str()));
    }
}

#[test]
fn list_emails_thread_group_updates_subject_when_sent_or_local_reply_changes_subject() {
    let mut f = setup();
    let m1 = mail(
        1,
        "项目周报",
        "2026-10-01T00:00:00.000Z",
        "alice@example.test",
        &[ME],
    );
    let mut m2_same = mail(
        2,
        "Re: 项目周报",
        "2026-10-02T00:00:00.000Z",
        ME,
        &["alice@example.test"],
    );
    m2_same.in_reply_to = Some(mid(1));
    put(&mut f, &[m1]);
    put_sent(&mut f, &[m2_same]);

    // Ordinary Sent reply with the same base subject keeps the clean Inbox subject.
    let inbox_same = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(inbox_same.items.len(), 1);
    assert_eq!(inbox_same.items[0].subject, "项目周报");

    // An unreconciled local-sent reply that changes the subject updates the Inbox conversation row immediately.
    let conv_id = cid(&f, 1).expect("conversation id");
    let envelope = serde_json::json!({
        "from": ME,
        "fromName": "Lin",
        "recipients": ["alice@example.test"],
        "explicitRecipientCount": 1
    })
    .to_string();
    let outbox_id = Uuid::new_v4().to_string();
    let cm_id = Uuid::new_v4().to_string();
    let snapshot_hash = "b".repeat(64);
    f.db.execute(
        "INSERT INTO outbox (id, account_id, client_mutation_id, queue_canonical, message_id,
            mime, envelope, subject, recipients_preview, recipient_count, state, not_before,
            first_queued_at, accepted_at, snapshot_hash, snapshot_size, attachment_count, preview,
            conversation_id, in_reply_to, created_at, updated_at)
         VALUES (?5, ?1, ?6, '{}', '<local-changed@example.test>', x'00', ?2, 'Re: 项目月报确认',
            '[\"alice@example.test\"]', 1, 'accepted', '2026-10-03T00:00:00.000Z',
            '2026-10-03T00:00:00.000Z', '2026-10-03T00:00:00.000Z', ?7, 10, 0,
            'Updated subject', ?3, ?4, '2026-10-03T00:00:00.000Z', '2026-10-03T00:00:00.000Z')",
        params![
            f.account.id,
            envelope,
            conv_id,
            mid(1),
            outbox_id,
            cm_id,
            snapshot_hash
        ],
    )
    .unwrap();

    let inbox_after_local = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(inbox_after_local.items.len(), 1);
    assert_eq!(inbox_after_local.items[0].subject, "Re: 项目月报确认");

    // A later reconciled server Sent reply that changes the subject again updates the Inbox row.
    let mut m3_changed = mail(
        3,
        "最终方案确认",
        "2026-10-04T00:00:00.000Z",
        ME,
        &["alice@example.test"],
    );
    m3_changed.in_reply_to = Some(mid(1));
    put_sent(&mut f, &[m3_changed]);

    let inbox_after_sent = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(inbox_after_sent.items.len(), 1);
    assert_eq!(inbox_after_sent.items[0].subject, "最终方案确认");

    // A subsequent reply with a blank or prefix-only subject must not clobber the conversation subject.
    let mut m4_blank = mail(
        4,
        "   ",
        "2026-10-05T00:00:00.000Z",
        ME,
        &["alice@example.test"],
    );
    m4_blank.in_reply_to = Some(mid(3));
    let mut m5_prefix_only = mail(
        5,
        "Re:  ",
        "2026-10-06T00:00:00.000Z",
        ME,
        &["alice@example.test"],
    );
    m5_prefix_only.in_reply_to = Some(mid(4));
    put_sent(&mut f, &[m4_blank, m5_prefix_only]);

    let inbox_after_blank = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(inbox_after_blank.items.len(), 1);
    assert_eq!(inbox_after_blank.items[0].subject, "最终方案确认");

    // An empty-subject Inbox representative adopts a non-empty subject from a Sent reply.
    let m6_empty = mail(6, "", "2026-10-07T00:00:00.000Z", "bob@example.test", &[ME]);
    let mut m7_named = mail(
        7,
        "补充说明",
        "2026-10-08T00:00:00.000Z",
        ME,
        &["bob@example.test"],
    );
    m7_named.in_reply_to = Some(mid(6));
    put(&mut f, &[m6_empty]);
    put_sent(&mut f, &[m7_named]);

    let inbox_with_empty_seed = f
        .service
        .list_emails(&EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    let bob_row = inbox_with_empty_seed
        .items
        .iter()
        .find(|item| item.id == local_id(&f, 6))
        .expect("bob conversation row");
    assert_eq!(bob_row.subject, "补充说明");
}
