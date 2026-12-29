//! Sender filter, sender grouping and the aggregation rules.

use super::*;
use crate::{ContactEmailInput, MergeContactsInput, UpsertContactGroupInput, UpsertContactInput};

const T: &str = "2026-10-18T09:00:00.000Z";

fn from(uid: u32, address: &str, received_at: &str, is_read: bool) -> MessageRecord {
    MessageRecord {
        from_name: Some(format!("Name {uid}")),
        from_address: address.into(),
        received_at: received_at.into(),
        is_read,
        ..record(uid)
    }
}

fn grouped() -> EmailListQuery {
    EmailListQuery {
        group_senders: true,
        ..inbox_query()
    }
}

fn rule(f: &mut Fixture, address: &str) {
    f.service.set_contact_aggregation(address, true).unwrap();
}

fn rows(f: &Fixture, query: &EmailListQuery) -> Vec<EmailSummary> {
    f.service.list_emails(query).unwrap().items
}

fn uids(f: &Fixture, items: &[EmailSummary]) -> Vec<u32> {
    items
        .iter()
        .map(|item| {
            f.db.query_row("SELECT uid FROM messages WHERE id = ?1", [&item.id], |r| {
                r.get(0)
            })
            .unwrap()
        })
        .collect()
}

#[test]
fn from_address_filters_case_insensitively_and_validates() {
    let mut f = setup();
    put(
        &mut f,
        &[
            from(1, "Alice@Example.Test", "2026-10-18T09:00:00.000Z", false),
            from(2, "alice@example.test", "2026-10-18T10:00:00.000Z", true),
            from(3, "bob@example.test", "2026-10-18T11:00:00.000Z", false),
        ],
    );
    for value in ["ALICE@example.test", "  alice@EXAMPLE.test "] {
        let items = rows(
            &f,
            &EmailListQuery {
                from_address: Some(value.into()),
                ..inbox_query()
            },
        );
        assert_eq!(uids(&f, &items), vec![2, 1], "{value}");
    }
    for bad in [
        "",
        "   ",
        "no-at-sign",
        "a@b\n.test",
        &format!("{}@x", "a".repeat(320)),
    ] {
        let error = f
            .service
            .list_emails(&EmailListQuery {
                from_address: Some(bad.into()),
                ..inbox_query()
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation, "{bad:?}");
        assert_eq!(error.field.as_deref(), Some("fromAddress"), "{bad:?}");
    }
}

#[test]
fn from_address_matches_the_frozen_sender_of_local_sent_copies() {
    let f = setup();
    let local = local_copy(&f, 1, "2026-10-18T10:00:00.000Z", "mine", 0);
    let mut query = sent_query(&f);
    query.from_address = Some("ME@example.test".into());
    assert_eq!(listed(&f, &query), vec![local]);
    query.from_address = Some("someone@else.test".into());
    assert!(listed(&f, &query).is_empty());
}

#[test]
fn grouping_collapses_a_sender_into_its_newest_message_with_counts() {
    let mut f = setup();
    put(
        &mut f,
        &[
            from(1, "news@example.test", "2026-10-18T08:00:00.000Z", true),
            from(2, "friend@example.test", "2026-10-18T09:00:00.000Z", false),
            from(3, "News@Example.test", "2026-10-18T10:00:00.000Z", false),
            from(4, "news@example.test", "2026-10-18T11:00:00.000Z", true),
            from(5, "other@example.test", "2026-10-18T12:00:00.000Z", true),
        ],
    );
    // Without a rule, or without asking for grouping, nothing changes.
    assert_eq!(rows(&f, &grouped()).len(), 5);
    rule(&mut f, "NEWS@example.test");
    assert_eq!(rows(&f, &inbox_query()).len(), 5);
    let items = rows(&f, &grouped());
    assert_eq!(uids(&f, &items), vec![5, 4, 2]);
    assert_eq!(items[0].sender_group, None);
    assert_eq!(
        items[1].sender_group,
        Some(SenderGroup {
            subject: None,
            address: "news@example.test".into(),
            sender_name: None,
            display_name: Some("news@example.test".into()),
            custom_name: None,
            total: 3,
            unread: 1
        })
    );
    assert_eq!(items[2].sender_group, None);
    assert!(items[1].is_read, "the row is the newest message itself");

    // Unread tab: only the group's newest unread message, counts over unread.
    let unread = rows(
        &f,
        &EmailListQuery {
            unread: Some(true),
            ..grouped()
        },
    );
    assert_eq!(uids(&f, &unread), vec![3, 2]);
    assert_eq!(
        unread[0].sender_group.as_ref().map(|g| (g.total, g.unread)),
        Some((1, 1))
    );

    // A group without unread mail does not show in the Unread tab at all.
    f.db.execute("UPDATE messages SET is_read = 1 WHERE uid = 3", [])
        .unwrap();
    let unread = rows(
        &f,
        &EmailListQuery {
            unread: Some(true),
            ..grouped()
        },
    );
    assert_eq!(uids(&f, &unread), vec![2]);

    // Time bounds narrow the counted set as well.
    let bounded = rows(
        &f,
        &EmailListQuery {
            received_before: Some("2026-10-18T10:30:00.000Z".into()),
            ..grouped()
        },
    );
    assert_eq!(uids(&f, &bounded), vec![3, 2]);
    assert_eq!(bounded[0].sender_group.as_ref().map(|g| g.total), Some(2));

    // Removing the rule brings the individual rows back.
    f.service
        .set_contact_aggregation("news@example.test", false)
        .unwrap();
    assert_eq!(rows(&f, &grouped()).len(), 5);
}

#[test]
fn text_search_and_from_address_ignore_grouping() {
    let mut f = setup();
    put(
        &mut f,
        &[
            from(1, "news@example.test", "2026-10-18T08:00:00.000Z", false),
            from(2, "news@example.test", "2026-10-18T09:00:00.000Z", false),
            from(3, "other@example.test", "2026-10-18T10:00:00.000Z", false),
        ],
    );
    rule(&mut f, "news@example.test");
    let text = rows(
        &f,
        &EmailListQuery {
            text: Some("Subject".into()),
            ..grouped()
        },
    );
    assert_eq!(text.len(), 3);
    assert!(text.iter().all(|item| item.sender_group.is_none()));
    let sender = rows(
        &f,
        &EmailListQuery {
            from_address: Some("news@example.test".into()),
            ..grouped()
        },
    );
    assert_eq!(uids(&f, &sender), vec![2, 1]);
    assert!(sender.iter().all(|item| item.sender_group.is_none()));
}

#[test]
fn grouped_pages_are_stable_across_equal_timestamps() {
    let mut f = setup();
    // Interleave two aggregated senders and plain mail, many on one timestamp.
    let mut records = vec![];
    for uid in 1..=60u32 {
        let (address, time) = match uid % 3 {
            0 => ("a@example.test", T),
            1 => ("b@example.test", T),
            _ => ("plain@example.test", T),
        };
        records.push(from(uid, address, time, uid % 2 == 0));
    }
    for uid in 61..=70u32 {
        records.push(from(
            uid,
            "a@example.test",
            "2026-10-19T09:00:00.000Z",
            false,
        ));
    }
    put(&mut f, &records);
    rule(&mut f, "a@example.test");
    rule(&mut f, "b@example.test");
    let full = rows(
        &f,
        &EmailListQuery {
            limit: Some(200),
            ..grouped()
        },
    );
    // 20 plain rows + 2 group rows.
    assert_eq!(full.len(), 22);
    for size in [1, 2, 3, 7] {
        let mut query = EmailListQuery {
            limit: Some(size),
            ..grouped()
        };
        let mut seen = vec![];
        loop {
            let page = f.service.list_emails(&query).unwrap();
            seen.extend(page.items);
            match page.next_cursor {
                Some(cursor) => query.cursor = Some(cursor),
                None => break,
            }
        }
        assert_eq!(seen, full, "page size {size}");
    }
    let group_a = full
        .iter()
        .find_map(|item| {
            item.sender_group
                .as_ref()
                .filter(|g| g.address == "a@example.test")
        })
        .unwrap();
    assert_eq!((group_a.total, group_a.unread), (30, 20));
    assert!(
        full.windows(2).all(|pair| {
            (&pair[0].received_at, &pair[0].id) > (&pair[1].received_at, &pair[1].id)
        })
    );
}

#[test]
fn local_sent_copies_are_never_grouped() {
    let mut f = setup();
    let local = local_copy(&f, 1, "2026-10-18T10:00:00.000Z", "mine", 0);
    let own = f.account.email_address.clone();
    rule(&mut f, &own);
    let items = rows(
        &f,
        &EmailListQuery {
            group_senders: true,
            ..sent_query(&f)
        },
    );
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, local);
    assert!(items[0].sender_group.is_none());
}

#[test]
fn select_emails_leaves_out_grouped_senders() {
    let mut f = setup();
    put(
        &mut f,
        &[
            from(1, "news@example.test", "2026-10-18T08:00:00.000Z", false),
            from(2, "friend@example.test", "2026-10-18T09:00:00.000Z", false),
            from(3, "news@example.test", "2026-10-18T10:00:00.000Z", false),
        ],
    );
    rule(&mut f, "news@example.test");
    let selected = f.service.select_emails(&grouped()).unwrap();
    assert_eq!(
        selected
            .items
            .iter()
            .map(|item| item.id.clone())
            .collect::<Vec<_>>(),
        vec![message_id(&f, 2)]
    );
    // Without grouping every message is selectable; in a sender view too.
    assert_eq!(
        f.service.select_emails(&inbox_query()).unwrap().items.len(),
        3
    );
    let sender = f
        .service
        .select_emails(&EmailListQuery {
            from_address: Some("news@example.test".into()),
            ..grouped()
        })
        .unwrap();
    assert_eq!(sender.items.len(), 2);
}

#[test]
fn rules_are_idempotent_validated_and_listed_with_visible_counts() {
    let mut f = setup();
    put(
        &mut f,
        &[
            from_named(
                1,
                Some("Name 2"),
                "zed@example.test",
                "2026-10-18T08:00:00.000Z",
                false,
            ),
            from_named(
                2,
                Some("Name 2"),
                "Zed@example.test",
                "2026-10-18T09:00:00.000Z",
                true,
            ),
            from(3, "amy@example.test", "2026-10-18T10:00:00.000Z", true),
        ],
    );
    f.service
        .set_contact_aggregation(" Zed@Example.test ", true)
        .unwrap();
    f.service
        .set_contact_aggregation("zed@example.test", true)
        .unwrap();
    f.service
        .set_contact_aggregation("quiet@example.test", true)
        .unwrap();
    f.service
        .set_contact_aggregation("amy@example.test", true)
        .unwrap();
    assert_eq!(count(&f.db, "contact_aggregations"), 3);
    let list = f.service.list_contact_aggregations().unwrap();
    // Ordered by name (newest message's name, else the address), case-insensitively:
    // "Name 2" < "Name 3" < "quiet@...".
    assert_eq!(
        list.iter().map(|c| c.address.as_str()).collect::<Vec<_>>(),
        vec!["zed@example.test", "amy@example.test", "quiet@example.test"]
    );
    let zed = &list[0];
    assert_eq!(zed.name.as_deref(), Some("Name 2"));
    assert_eq!(zed.message_count, 2);
    assert_eq!(
        zed.latest_received_at.as_deref(),
        Some("2026-10-18T09:00:00.000Z")
    );
    let quiet = &list[2];
    assert_eq!(
        (
            quiet.name.clone(),
            quiet.message_count,
            quiet.latest_received_at.clone()
        ),
        (None, 0, None)
    );
    // Deleted messages no longer count.
    f.db.execute(
        "UPDATE messages SET remote_state = 'deleted' WHERE uid = 2",
        [],
    )
    .unwrap();
    assert_eq!(
        f.service.list_contact_aggregations().unwrap()[0].message_count,
        1
    );

    // Removal is idempotent too.
    f.service
        .set_contact_aggregation("ZED@example.test", false)
        .unwrap();
    f.service
        .set_contact_aggregation("zed@example.test", false)
        .unwrap();
    assert_eq!(f.service.list_contact_aggregations().unwrap().len(), 2);
    for bad in ["", "nope", "a@b\0", &format!("{}@x", "a".repeat(320))] {
        let error = f.service.set_contact_aggregation(bad, true).unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation, "{bad:?}");
        assert_eq!(error.field.as_deref(), Some("address"), "{bad:?}");
    }
}

#[test]
fn sender_rules_enforce_mutual_exclusion_validation_and_own_address_protection() {
    let mut f = setup();

    let rule_state = |is_priority: bool, is_blocked: bool| crate::mail::SenderRuleState {
        is_priority,
        is_blocked,
        ..Default::default()
    };

    for bad in [
        "",
        "   ",
        "*@example.test",
        "@example.test",
        "user name@example.test",
        "user@localhost",
    ] {
        let error = f
            .service
            .set_sender_rule(bad, rule_state(true, false))
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation, "{bad:?}");
        assert_eq!(error.field.as_deref(), Some("address"), "{bad:?}");
    }

    let both_err = f
        .service
        .set_sender_rule("vip@example.test", rule_state(true, true))
        .unwrap_err();
    assert_eq!(both_err.code, ErrorCode::Validation);

    // Blocking an own primary account address fails, while marking priority succeeds.
    let own_lower = f.account.email_address.to_ascii_lowercase();
    let block_own = f
        .service
        .set_sender_rule(
            &f.account.email_address.to_uppercase(),
            rule_state(false, true),
        )
        .unwrap_err();
    assert_eq!(block_own.code, ErrorCode::Validation);
    assert_eq!(block_own.field.as_deref(), Some("address"));
    f.service
        .set_sender_rule(&own_lower, rule_state(true, false))
        .unwrap();
    f.service
        .set_sender_rule(&own_lower, rule_state(false, false))
        .unwrap();

    // Toggling priority -> blocked records previous state and replaces priority.
    let prev1 = f
        .service
        .set_sender_rule(" Alice@Example.Test ", rule_state(true, false))
        .unwrap();
    assert_eq!(prev1, crate::mail::SenderRuleState::default());
    let prev2 = f
        .service
        .set_sender_rule("alice@example.test", rule_state(false, true))
        .unwrap();
    assert_eq!(
        prev2,
        crate::mail::SenderRuleState {
            is_priority: true,
            ..Default::default()
        }
    );
    let snapshot = f.service.list_sender_rules().unwrap();
    assert!(snapshot.own_addresses.contains(&own_lower));
    assert_eq!(snapshot.rules.len(), 1);
    assert_eq!(snapshot.rules[0].address, "alice@example.test");
    assert!(!snapshot.rules[0].is_priority);
    assert!(snapshot.rules[0].is_blocked);

    // Clearing both deletes the row completely.
    let prev3 = f
        .service
        .set_sender_rule("alice@example.test", rule_state(false, false))
        .unwrap();
    assert!(prev3.is_blocked);
    assert_eq!(count(&f.db, "sender_rules"), 0);
}

#[test]
fn blocked_and_priority_filters_cover_lists_conversations_and_mark_scope_read() {
    let mut f = setup();
    let vip = "vip@example.test";
    let blocked = "spam@example.test";
    let normal = "colleague@example.test";

    // Add Junk and Trash folders alongside INBOX / Sent.
    f.service
        .store_folders(
            &f.account.id,
            &f.account.mailbox_source_id,
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Sent", FolderRole::Sent),
                folder("Junk", FolderRole::Junk),
                folder("Trash", FolderRole::Trash),
            ],
        )
        .unwrap();
    let folder_id_for = |role: FolderRole| -> String {
        f.service
            .all_folders()
            .unwrap()
            .into_iter()
            .find(|folder| folder.account_id == f.account.id && folder.role == role)
            .unwrap()
            .id
    };
    let target_for = |folder_id: String| SyncTarget {
        account_id: f.account.id.clone(),
        mailbox_source_id: f.account.mailbox_source_id.clone(),
        folder_id,
        uid_validity: 10,
    };
    let junk = target_for(folder_id_for(FolderRole::Junk));
    let trash = target_for(folder_id_for(FolderRole::Trash));
    f.service
        .ensure_generation(&junk, "2026-09-18")
        .unwrap()
        .unwrap();
    f.service
        .ensure_generation(&trash, "2026-09-18")
        .unwrap()
        .unwrap();

    // Conversation thread: UID 1 (normal root) <- UID 2 (blocked reply) in INBOX.
    put(
        &mut f,
        &[
            MessageRecord {
                message_id_header: Some("thread-root@example.test".into()),
                ..from(1, normal, "2026-10-18T08:00:00.000Z", false)
            },
            MessageRecord {
                message_id_header: Some("thread-blocked@example.test".into()),
                in_reply_to: Some("thread-root@example.test".into()),
                ..from(2, blocked, "2026-10-18T09:00:00.000Z", false)
            },
            MessageRecord {
                is_flagged: true,
                ..from(3, vip, "2026-10-18T10:00:00.000Z", false)
            },
            MessageRecord {
                is_flagged: true,
                ..from(4, blocked, "2026-10-18T11:00:00.000Z", false)
            },
        ],
    );
    f.service
        .store_message_batch(
            &junk,
            &[from(10, blocked, "2026-10-18T12:00:00.000Z", false)],
            10,
        )
        .unwrap()
        .unwrap();
    f.service
        .store_message_batch(
            &trash,
            &[from(11, blocked, "2026-10-18T13:00:00.000Z", false)],
            11,
        )
        .unwrap()
        .unwrap();

    f.service
        .set_sender_rule(
            vip,
            crate::mail::SenderRuleState {
                is_priority: true,
                ..Default::default()
            },
        )
        .unwrap();
    f.service
        .set_sender_rule(
            blocked,
            crate::mail::SenderRuleState {
                is_blocked: true,
                ..Default::default()
            },
        )
        .unwrap();

    // Default inbox & search exclude blocked; priority filter picks only VIP.
    let inbox_rows = rows(&f, &inbox_query());
    assert_eq!(uids(&f, &inbox_rows), vec![3, 1]);
    assert!(inbox_rows[0].is_priority);
    assert!(!inbox_rows[1].is_priority);

    let prio_rows = rows(
        &f,
        &EmailListQuery {
            priority: Some(true),
            ..inbox_query()
        },
    );
    assert_eq!(uids(&f, &prio_rows), vec![3]);

    let search_rows = rows(
        &f,
        &EmailListQuery {
            text: Some("Subject".into()),
            ..EmailListQuery::default()
        },
    );
    assert_eq!(uids(&f, &search_rows), vec![3, 1]);

    // Junk & Trash still show blocked senders with default `blocked: None`.
    let junk_rows = rows(
        &f,
        &EmailListQuery {
            folder_role: Some(FolderRole::Junk),
            ..EmailListQuery::default()
        },
    );
    assert_eq!(uids(&f, &junk_rows), vec![10]);
    assert!(junk_rows[0].is_blocked);
    let trash_rows = rows(
        &f,
        &EmailListQuery {
            folder_role: Some(FolderRole::Trash),
            ..EmailListQuery::default()
        },
    );
    assert_eq!(uids(&f, &trash_rows), vec![11]);

    // `BlockedScope::Only` outside Junk/Trash yields only blocked inbox rows (and ignores grouping).
    f.service.set_contact_aggregation(blocked, true).unwrap();
    let blocked_only = rows(
        &f,
        &EmailListQuery {
            blocked: Some(crate::mail::BlockedScope::Only),
            exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
            group_senders: true,
            ..EmailListQuery::default()
        },
    );
    assert_eq!(uids(&f, &blocked_only), vec![4, 2]);
    assert!(blocked_only.iter().all(|row| row.sender_group.is_none()));

    // `BlockedScope::Include` shows blocked sender in Contact view.
    let contact_rows = rows(
        &f,
        &EmailListQuery {
            from_address: Some(blocked.into()),
            blocked: Some(crate::mail::BlockedScope::Include),
            exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
            ..EmailListQuery::default()
        },
    );
    assert_eq!(uids(&f, &contact_rows), vec![4, 2]);

    // Conversations: normal seed omits incidental blocked reply; blocked seed includes itself.
    let normal_id = inbox_rows
        .iter()
        .find(|row| row.from.address == normal)
        .unwrap()
        .id
        .clone();
    let blocked_inbox_id = blocked_only[1].id.clone();
    let normal_thread = f.service.mail_conversation(&normal_id).unwrap();
    assert_eq!(normal_thread.messages.len(), 1);
    assert_eq!(normal_thread.messages[0].id, normal_id);
    let blocked_thread = f.service.mail_conversation(&blocked_inbox_id).unwrap();
    assert!(
        blocked_thread
            .messages
            .iter()
            .any(|msg| msg.id == blocked_inbox_id)
    );

    // `mark_scope_read` on Inbox leaves blocked messages unread, while Junk marks them read.
    f.service
        .mark_scope_read(
            &crate::mail::MarkReadScope::UnifiedRole {
                role: FolderRole::Inbox,
            },
            None,
        )
        .unwrap();
    let blocked_after_inbox_mark = rows(
        &f,
        &EmailListQuery {
            blocked: Some(crate::mail::BlockedScope::Only),
            exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
            ..EmailListQuery::default()
        },
    );
    assert!(blocked_after_inbox_mark.iter().all(|row| !row.is_read));

    f.service
        .mark_scope_read(
            &crate::mail::MarkReadScope::UnifiedRole {
                role: FolderRole::Junk,
            },
            None,
        )
        .unwrap();
    let junk_after = rows(
        &f,
        &EmailListQuery {
            folder_role: Some(FolderRole::Junk),
            ..EmailListQuery::default()
        },
    );
    assert!(junk_after.iter().all(|row| row.is_read));

    // Blocking excludes message from notification_header (for mid-flight verification codes)
    // and marks sender blocked for remote-image enforcement.
    assert!(
        f.service
            .is_message_sender_blocked(&blocked_inbox_id)
            .unwrap()
    );
    assert!(!f.service.is_message_sender_blocked(&normal_id).unwrap());
    assert!(
        f.service
            .notification_header(&blocked_inbox_id)
            .unwrap()
            .is_none()
    );
    assert!(f.service.notification_header(&normal_id).unwrap().is_some());
}

fn from_named(
    uid: u32,
    name: Option<&str>,
    address: &str,
    received_at: &str,
    is_read: bool,
) -> MessageRecord {
    MessageRecord {
        from_name: name.map(str::to_owned),
        from_address: address.into(),
        received_at: received_at.into(),
        is_read,
        ..record(uid)
    }
}

#[test]
fn shared_address_sub_sender_grouping_and_address_wide_replacement() {
    let mut f = setup();
    put(
        &mut f,
        &[
            from_named(
                1,
                Some("Alice"),
                "notifications@github.com",
                "2026-10-18T08:00:00.000Z",
                false,
            ),
            from_named(
                2,
                Some("Bob"),
                "notifications@github.com",
                "2026-10-18T09:00:00.000Z",
                true,
            ),
            from_named(
                3,
                Some("Alice"),
                "notifications@github.com",
                "2026-10-18T10:00:00.000Z",
                true,
            ),
            from_named(
                4,
                Some("dependabot[bot]"),
                "notifications@github.com",
                "2026-10-18T11:00:00.000Z",
                false,
            ),
            from_named(
                5,
                Some("Dependabot[bot]"),
                "notifications@github.com",
                "2026-10-18T12:00:00.000Z",
                false,
            ),
        ],
    );

    // Grouping only Alice folds UIDs 1 & 3; Bob (2) and Dependabot (4, 5) remain separate.
    let prev = f
        .service
        .set_contact_aggregation_scoped("notifications@github.com", Some("Alice"), true, None)
        .unwrap();
    assert!(prev.is_empty());

    let items = rows(&f, &grouped());
    assert_eq!(uids(&f, &items), vec![5, 4, 3, 2]);
    assert!(items[0].sender_group.is_none());
    assert!(items[1].sender_group.is_none());
    assert_eq!(
        items[2].sender_group,
        Some(SenderGroup {
            subject: None,
            address: "notifications@github.com".into(),
            sender_name: Some("Alice".into()),
            display_name: Some("Alice".into()),
            custom_name: None,
            total: 2,
            unread: 1,
        })
    );
    assert!(items[3].sender_group.is_none());

    // Filtering contact view by (from_address + from_sender_name) returns only Alice's messages.
    let alice_only = rows(
        &f,
        &EmailListQuery {
            from_address: Some("notifications@github.com".into()),
            from_sender_name: Some(" alice ".into()),
            ..inbox_query()
        },
    );
    assert_eq!(uids(&f, &alice_only), vec![3, 1]);

    // from_sender_name without from_address is rejected.
    let err = f
        .service
        .list_emails(&EmailListQuery {
            from_sender_name: Some("Alice".into()),
            ..inbox_query()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);

    // Adding a second sub-sender rule on dependabot[bot] (case-insensitive) produces two separate groups.
    f.service
        .set_contact_aggregation_scoped(
            "notifications@github.com",
            Some("dependabot[bot]"),
            true,
            Some("Dependabot"),
        )
        .unwrap();
    let two_groups = rows(&f, &grouped());
    assert_eq!(uids(&f, &two_groups), vec![5, 3, 2]);
    assert_eq!(
        two_groups[0].sender_group,
        Some(SenderGroup {
            subject: None,
            address: "notifications@github.com".into(),
            sender_name: Some("dependabot[bot]".into()),
            display_name: Some("Dependabot".into()),
            custom_name: Some("Dependabot".into()),
            total: 2,
            unread: 2,
        })
    );
    assert_eq!(
        two_groups[1]
            .sender_group
            .as_ref()
            .and_then(|g| g.display_name.as_deref()),
        Some("Alice")
    );
    assert!(two_groups[2].sender_group.is_none());

    // Switching to an address-wide rule replaces both sub-sender rules and returns them for undo.
    let replaced = f
        .service
        .set_contact_aggregation_scoped("notifications@github.com", None, true, None)
        .unwrap();
    assert_eq!(replaced.len(), 2);
    assert_eq!(replaced[0].sender_name.as_deref(), Some("Alice"));
    assert_eq!(replaced[1].sender_name.as_deref(), Some("dependabot[bot]"));
    assert_eq!(replaced[1].custom_name.as_deref(), Some("Dependabot"));

    // Multi-sender address-wide group without custom_name displays the email address, NOT "Dependabot[bot]".
    let merged = rows(&f, &grouped());
    assert_eq!(uids(&f, &merged), vec![5]);
    assert_eq!(
        merged[0].sender_group,
        Some(SenderGroup {
            subject: None,
            address: "notifications@github.com".into(),
            sender_name: None,
            display_name: Some("notifications@github.com".into()),
            custom_name: None,
            total: 5,
            unread: 3,
        })
    );

    // Renaming sets custom_name; control characters are rejected; clearing restores address fallback.
    let renamed = f
        .service
        .rename_contact_aggregation("notifications@github.com", None, Some("  GitHub 通知  "))
        .unwrap();
    assert_eq!(renamed.custom_name.as_deref(), Some("GitHub 通知"));
    assert_eq!(renamed.display_name.as_deref(), Some("GitHub 通知"));
    assert!(renamed.multi_sender_address);
    assert_eq!(
        rows(&f, &grouped())[0]
            .sender_group
            .as_ref()
            .and_then(|g| g.display_name.as_deref()),
        Some("GitHub 通知")
    );

    let bad = f
        .service
        .rename_contact_aggregation("notifications@github.com", None, Some("bad\nname"))
        .unwrap_err();
    assert_eq!(bad.code, ErrorCode::Validation);

    let cleared = f
        .service
        .rename_contact_aggregation("notifications@github.com", None, Some("   "))
        .unwrap();
    assert_eq!(cleared.custom_name, None);
    assert_eq!(
        cleared.display_name.as_deref(),
        Some("notifications@github.com")
    );
}

#[test]
fn inspect_contact_aggregation_detects_shared_and_relay_addresses() {
    let mut f = setup();
    put(
        &mut f,
        &[
            from_named(
                1,
                Some("王芳"),
                "wang@example.test",
                "2026-10-18T08:00:00.000Z",
                true,
            ),
            from_named(
                2,
                Some("Vercel"),
                "noreply@vercel.com",
                "2026-10-18T09:00:00.000Z",
                true,
            ),
            from_named(
                3,
                Some("yibanm"),
                "notifications@github.com",
                "2026-10-18T10:00:00.000Z",
                true,
            ),
            from_named(
                4,
                Some("Alice"),
                "shared@team.example",
                "2026-10-18T11:00:00.000Z",
                true,
            ),
            from_named(
                5,
                Some("Bob"),
                "shared@team.example",
                "2026-10-18T12:00:00.000Z",
                true,
            ),
        ],
    );

    let human = f
        .service
        .inspect_contact_aggregation("wang@example.test", Some("王芳"))
        .unwrap();
    assert!(!human.is_shared_address);
    assert_eq!(human.distinct_sender_count, 1);

    let brand = f
        .service
        .inspect_contact_aggregation("noreply@vercel.com", Some("Vercel"))
        .unwrap();
    assert!(!brand.is_shared_address);

    // Even with a single cached notification email, a personal author on a relay address triggers shared-address scope choice.
    let single_github = f
        .service
        .inspect_contact_aggregation("notifications@github.com", Some("yibanm"))
        .unwrap();
    assert!(single_github.is_shared_address);
    assert_eq!(single_github.distinct_sender_count, 1);

    let multi = f
        .service
        .inspect_contact_aggregation("shared@team.example", Some("Alice"))
        .unwrap();
    assert!(multi.is_shared_address);
    assert_eq!(multi.distinct_sender_count, 2);
    assert_eq!(multi.distinct_sender_names, vec!["Bob", "Alice"]);
}

#[test]
fn single_sender_address_keeps_display_name_and_custom_name_fallback() {
    let mut f = setup();
    put(
        &mut f,
        &[
            from_named(
                1,
                Some("王芳"),
                "wang@example.test",
                "2026-10-18T08:00:00.000Z",
                true,
            ),
            from_named(
                2,
                Some("王芳"),
                "wang@example.test",
                "2026-10-18T09:00:00.000Z",
                false,
            ),
        ],
    );
    f.service
        .set_contact_aggregation("wang@example.test", true)
        .unwrap();
    let grouped_rows = rows(&f, &grouped());
    assert_eq!(
        grouped_rows[0]
            .sender_group
            .as_ref()
            .and_then(|g| g.display_name.as_deref()),
        Some("王芳")
    );
    f.service
        .rename_contact_aggregation("wang@example.test", None, Some("王经理"))
        .unwrap();
    assert_eq!(
        rows(&f, &grouped())[0]
            .sender_group
            .as_ref()
            .and_then(|g| g.display_name.as_deref()),
        Some("王经理")
    );
    f.service
        .rename_contact_aggregation("wang@example.test", None, None)
        .unwrap();
    assert_eq!(
        rows(&f, &grouped())[0]
            .sender_group
            .as_ref()
            .and_then(|g| g.display_name.as_deref()),
        Some("王芳")
    );
}

#[test]
fn correspondent_addresses_lists_bidirectional_mail_attachments_and_pages_cleanly() {
    let mut f = setup();
    let folders = f
        .service
        .sync_folders(&f.account.id, &f.account.mailbox_source_id)
        .unwrap();
    let sent_id = folders
        .iter()
        .find(|(_, name)| name == "Sent")
        .unwrap()
        .0
        .clone();
    let sent = SyncTarget {
        account_id: f.account.id.clone(),
        mailbox_source_id: f.account.mailbox_source_id.clone(),
        folder_id: sent_id,
        uid_validity: 10,
    };
    f.service
        .ensure_generation(&sent, "2026-09-18")
        .unwrap()
        .unwrap();

    let mut incoming_work = from(
        1,
        "alice.work@example.test",
        "2026-10-18T08:00:00.000Z",
        true,
    );
    incoming_work.has_attachment = true;
    let incoming_home = from(
        2,
        "alice.home@example.test",
        "2026-10-18T09:00:00.000Z",
        false,
    );
    let unrelated = from(3, "other@example.test", "2026-10-18T10:00:00.000Z", false);
    put(&mut f, &[incoming_work, incoming_home, unrelated]);

    let mut sent_to_alice = MessageRecord {
        from_address: "me@example.test".into(),
        to_addresses: vec![MailAddress {
            name: Some("Alice".into()),
            address: "alice.work@example.test".into(),
        }],
        cc_addresses: vec![],
        received_at: "2026-10-18T11:00:00.000Z".into(),
        has_attachment: true,
        ..record(4)
    };
    sent_to_alice.subject = "Reply to Alice".into();
    let sent_cc_alice = MessageRecord {
        from_address: "me@example.test".into(),
        to_addresses: vec![MailAddress {
            name: None,
            address: "boss@example.test".into(),
        }],
        cc_addresses: vec![MailAddress {
            name: Some("Alice Home".into()),
            address: "alice.home@example.test".into(),
        }],
        received_at: "2026-10-18T12:00:00.000Z".into(),
        ..record(5)
    };
    f.service
        .store_message_batch(&sent, &[sent_to_alice, sent_cc_alice], 5)
        .unwrap()
        .unwrap();

    // Full bidirectional query across both of Alice's addresses (paginated 2 by 2).
    let base_query = EmailListQuery {
        correspondent_addresses: vec![
            "ALICE.WORK@example.test".into(),
            "alice.home@example.test".into(),
        ],
        exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
        archive: Some(ArchiveScope::Include),
        limit: Some(2),
        ..Default::default()
    };
    let page1 = f.service.list_emails(&base_query).unwrap();
    assert_eq!(uids(&f, &page1.items), vec![5, 4]);
    let page2 = f
        .service
        .list_emails(&EmailListQuery {
            cursor: page1.next_cursor,
            ..base_query.clone()
        })
        .unwrap();
    assert_eq!(uids(&f, &page2.items), vec![2, 1]);
    assert!(page2.next_cursor.is_none());

    // Attachment filter returns both incoming & outgoing messages with attachments.
    let with_att = f
        .service
        .list_emails(&EmailListQuery {
            has_attachment: Some(true),
            limit: Some(10),
            ..base_query.clone()
        })
        .unwrap();
    assert_eq!(uids(&f, &with_att.items), vec![4, 1]);

    // Mutually exclusive with `from_address`.
    let bad = f.service.list_emails(&EmailListQuery {
        from_address: Some("alice.work@example.test".into()),
        ..base_query
    });
    assert_eq!(bad.unwrap_err().code, ErrorCode::Validation);
}

#[test]
fn contact_book_crud_groups_suggestions_suppressions_and_vcard_work() {
    use crate::contacts::{ContactEmailInput, UpsertContactGroupInput, UpsertContactInput};

    let mut f = setup();
    put(
        &mut f,
        &[
            from_named(
                1,
                Some("History Bob"),
                "bob.history@example.test",
                "2026-10-18T08:00:00.000Z",
                true,
            ),
            from_named(
                2,
                Some("Typo Bob"),
                "bob.typo@example.test",
                "2026-10-18T09:00:00.000Z",
                true,
            ),
        ],
    );

    // Suppress typo address so it disappears from suggestions & collected list.
    f.service
        .set_suggestion_suppression("bob.typo@example.test", true)
        .unwrap();
    assert_eq!(
        f.service.list_suppressed_suggestions().unwrap(),
        vec!["bob.typo@example.test"]
    );
    let collected = f
        .service
        .list_collected_contacts(Some("bob"), Some(20))
        .unwrap();
    assert_eq!(collected.len(), 1);
    assert_eq!(collected[0].address, "bob.history@example.test");

    // Create a group and a contact in that group.
    let (group, _) = f
        .service
        .upsert_contact_group(UpsertContactGroupInput {
            id: None,
            name: "核心团队".into(),
            member_contact_ids: None,
        })
        .unwrap();
    let alice = f
        .service
        .upsert_contact(UpsertContactInput {
            id: None,
            display_name: "张总".into(),
            emails: vec![
                ContactEmailInput {
                    address: "zhang@corp.test".into(),
                    label: "work".into(),
                    is_primary: true,
                },
                ContactEmailInput {
                    address: "zhang.home@example.test".into(),
                    label: "personal".into(),
                    is_primary: false,
                },
            ],
            company: "星海科技".into(),
            title: "财务总监".into(),
            phone: "13800001111".into(),
            notes: "负责华东采购".into(),
            is_starred: true,
            group_ids: vec![group.id.clone()],
        })
        .unwrap();

    // Duplicate email on another contact is rejected with Conflict.
    let dup = f.service.upsert_contact(UpsertContactInput {
        id: None,
        display_name: "Another".into(),
        emails: vec![ContactEmailInput {
            address: "ZHANG@corp.test".into(),
            label: "".into(),
            is_primary: true,
        }],
        ..Default::default()
    });
    assert_eq!(dup.unwrap_err().code, ErrorCode::Conflict);

    // Suggestions include group when `include_groups = true`, omit when false.
    let with_groups = f
        .service
        .mail_contacts_with_options("核心", Some(8), true)
        .unwrap();
    assert_eq!(with_groups.len(), 1);
    assert_eq!(with_groups[0].group_id.as_deref(), Some(group.id.as_str()));
    assert_eq!(with_groups[0].group_members.len(), 1);
    assert_eq!(with_groups[0].group_members[0].address, "zhang@corp.test");
    assert!(
        f.service
            .mail_contacts_with_options("核心", Some(8), false)
            .unwrap()
            .is_empty()
    );

    // Saved contact matches by company name as well.
    let by_company = f.service.mail_contacts("星海", Some(8)).unwrap();
    assert_eq!(by_company[0].contact_id.as_deref(), Some(alice.id.as_str()));
    assert_eq!(by_company[0].name.as_deref(), Some("张总"));
    assert!(by_company[0].is_saved);

    // Export and re-import vCard merges cleanly without duplicating.
    let exported = f.service.export_contacts_vcard(None).unwrap();
    assert_eq!(exported.count, 1);
    let (reimported, _, _) = f
        .service
        .import_contacts_vcard(&exported.vcard_text)
        .unwrap();
    assert_eq!(reimported.imported, 0);
    assert_eq!(reimported.updated, 1);
    assert_eq!(f.service.list_contacts().unwrap().len(), 1);
}

#[test]
fn readonly_address_book_rejects_creating_contact_group() {
    let f = setup();
    let account_id = f.account.id.clone();
    let mut f = f;
    f.db.execute(
        "INSERT INTO address_books(id, kind, account_id, name, read_only, created_at, updated_at)
         VALUES ('readonly-book', 'carddav', ?1, 'ReadOnly', 1, '2026-12-17T00:00:00.000Z', '2026-12-17T00:00:00.000Z')",
        [account_id],
    )
    .unwrap_or_else(|e| panic!("seed read_only address_book failed: {e}"));

    let err = f
        .service
        .storage_mut()
        .upsert_contact_group(crate::storage::contacts_book::ValidatedGroupUpsert {
            id: None,
            book_id: "readonly-book".into(),
            name: "ShouldFail".into(),
            member_contact_ids: None,
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    assert_eq!(err.field.as_deref(), Some("bookId"));

    let missing = f
        .service
        .storage_mut()
        .upsert_contact_group(crate::storage::contacts_book::ValidatedGroupUpsert {
            id: None,
            book_id: "no-such-book".into(),
            name: "MissingBook".into(),
            member_contact_ids: None,
        })
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);
}

#[test]
fn merge_contacts_unions_emails_groups_and_csv_roundtrip() {
    let mut f = setup();
    let g1 = f
        .service
        .upsert_contact_group(UpsertContactGroupInput {
            id: None,
            name: "核心客户".into(),
            member_contact_ids: None,
        })
        .unwrap()
        .0;
    let g2 = f
        .service
        .upsert_contact_group(UpsertContactGroupInput {
            id: None,
            name: "项目组".into(),
            member_contact_ids: None,
        })
        .unwrap()
        .0;

    let c1 = f
        .service
        .upsert_contact(UpsertContactInput {
            id: None,
            display_name: "Alice".into(),
            emails: vec![ContactEmailInput {
                address: "alice@acme.io".into(),
                label: "Work".into(),
                is_primary: true,
            }],
            company: "Acme Corp".into(),
            title: String::new(),
            phone: String::new(),
            notes: "Note A".into(),
            is_starred: false,
            group_ids: vec![g1.id.clone()],
        })
        .unwrap();
    let c2 = f
        .service
        .upsert_contact(UpsertContactInput {
            id: None,
            display_name: "Alice Chen".into(),
            emails: vec![ContactEmailInput {
                address: "alice.personal@gmail.com".into(),
                label: "Personal".into(),
                is_primary: true,
            }],
            company: String::new(),
            title: "Staff Engineer".into(),
            phone: "+1-415-555-0199".into(),
            notes: "Note B".into(),
            is_starred: true,
            group_ids: vec![g2.id.clone()],
        })
        .unwrap();

    let (merged, deleted) = f
        .service
        .merge_contacts(MergeContactsInput {
            target_id: c1.id.clone(),
            source_ids: vec![c2.id.clone()],
            display_name: "Alice Chen".into(),
            primary_address: Some("alice.personal@gmail.com".into()),
            company: "Acme Corp".into(),
            title: "Staff Engineer".into(),
            phone: "+1-415-555-0199".into(),
            notes: "Note A\n\nNote B".into(),
            is_starred: true,
        })
        .unwrap();

    assert_eq!(deleted, vec![c2.id.clone()]);
    assert_eq!(merged.id, c1.id);
    assert_eq!(merged.emails.len(), 2);
    assert_eq!(merged.emails[0].address, "alice.personal@gmail.com");
    assert!(merged.emails[0].is_primary);
    assert_eq!(merged.group_ids.len(), 2);
    assert_eq!(f.service.list_contacts().unwrap().len(), 1);

    // Export CSV and re-import without duplicating.
    let exported = f.service.export_contacts_csv(None).unwrap();
    assert_eq!(exported.count, 1);
    assert!(exported.csv_text.starts_with('\u{feff}'));
    let (res, _, _) = f.service.import_contacts_csv(&exported.csv_text).unwrap();
    assert_eq!(res.imported, 0);
    assert_eq!(res.updated, 1);
    assert_eq!(f.service.list_contacts().unwrap().len(), 1);
}

#[test]
fn email_context_attachments_org_peers_and_offline_signature() {
    let mut f = setup();
    let folders = f
        .service
        .sync_folders(&f.account.id, &f.account.mailbox_source_id)
        .unwrap();
    let sent_id = folders
        .iter()
        .find(|(_, name)| name == "Sent")
        .unwrap()
        .0
        .clone();
    let sent = SyncTarget {
        account_id: f.account.id.clone(),
        mailbox_source_id: f.account.mailbox_source_id.clone(),
        folder_id: sent_id,
        uid_validity: 10,
    };
    f.service
        .ensure_generation(&sent, "2026-09-18")
        .unwrap()
        .unwrap();

    // Seed saved contacts on same corporate domain `@acme.io`
    let alice = f
        .service
        .upsert_contact(UpsertContactInput {
            id: None,
            display_name: "Alice".into(),
            emails: vec![ContactEmailInput {
                address: "alice@acme.io".into(),
                label: "Work".into(),
                is_primary: true,
            }],
            company: "Acme Corp".into(),
            title: String::new(),
            phone: String::new(),
            notes: "Prefers Wednesday meetings".into(),
            is_starred: true,
            group_ids: vec![],
        })
        .unwrap();
    let _bob = f
        .service
        .upsert_contact(UpsertContactInput {
            id: None,
            display_name: "Bob".into(),
            emails: vec![ContactEmailInput {
                address: "bob@acme.io".into(),
                label: "Work".into(),
                is_primary: true,
            }],
            company: "Acme Corp".into(),
            title: "PM".into(),
            phone: String::new(),
            notes: String::new(),
            is_starred: false,
            group_ids: vec![],
        })
        .unwrap();

    // Anchor message (Alice -> me, Cc Bob) in conv-1
    let anchor_rec = MessageRecord {
        subject: "Q4 Launch Plan".into(),
        from_name: Some("Alice".into()),
        from_address: "alice@acme.io".into(),
        to_addresses: vec![MailAddress {
            name: None,
            address: f.account.email_address.clone(),
        }],
        cc_addresses: vec![MailAddress {
            name: Some("Bob".into()),
            address: "bob@acme.io".into(),
        }],
        received_at: "2026-12-20T10:00:00.000Z".into(),
        has_attachment: true,
        message_id_header: Some("<launch-1@acme.io>".into()),
        ..record(101)
    };
    // Same thread reply (must be excluded from context lists!)
    let same_thread_rec = MessageRecord {
        subject: "Re: Q4 Launch Plan".into(),
        from_name: Some("Alice".into()),
        from_address: "alice@acme.io".into(),
        to_addresses: vec![MailAddress {
            name: None,
            address: f.account.email_address.clone(),
        }],
        cc_addresses: vec![MailAddress {
            name: Some("Bob".into()),
            address: "bob@acme.io".into(),
        }],
        received_at: "2026-12-20T11:00:00.000Z".into(),
        in_reply_to: Some("<launch-1@acme.io>".into()),
        ..record(102)
    };
    // Separate co-recipient discussion (Bob -> me, Cc Alice)
    let co_rec = MessageRecord {
        subject: "Budget Signoff".into(),
        from_name: Some("Bob".into()),
        from_address: "bob@acme.io".into(),
        to_addresses: vec![MailAddress {
            name: None,
            address: f.account.email_address.clone(),
        }],
        cc_addresses: vec![MailAddress {
            name: Some("Alice".into()),
            address: "alice@acme.io".into(),
        }],
        received_at: "2026-12-19T09:00:00.000Z".into(),
        ..record(103)
    };
    // Separate inbound from Alice with cached body signature + attachment part
    let other_from_alice_rec = MessageRecord {
        subject: "Contract Draft".into(),
        from_name: Some("Alice".into()),
        from_address: "alice@acme.io".into(),
        to_addresses: vec![MailAddress {
            name: None,
            address: f.account.email_address.clone(),
        }],
        cc_addresses: vec![],
        received_at: "2026-12-18T08:00:00.000Z".into(),
        has_attachment: true,
        ..record(104)
    };
    put(
        &mut f,
        &[anchor_rec, same_thread_rec, co_rec, other_from_alice_rec],
    );

    // Separate outbound to Alice
    let sent_to_alice_rec = MessageRecord {
        subject: "Follow up".into(),
        from_address: f.account.email_address.clone(),
        to_addresses: vec![MailAddress {
            name: Some("Alice".into()),
            address: "alice@acme.io".into(),
        }],
        cc_addresses: vec![],
        received_at: "2026-12-17T08:00:00.000Z".into(),
        ..record(201)
    };
    f.service
        .store_message_batch(&sent, &[sent_to_alice_rec], 201)
        .unwrap()
        .unwrap();

    let id_for_uid = |uid: i64| -> String {
        f.db.query_row("SELECT id FROM messages WHERE uid = ?1", [uid], |r| {
            r.get(0)
        })
        .unwrap()
    };
    let anchor_id = id_for_uid(101);
    let co_id = id_for_uid(103);
    let other_from_alice = id_for_uid(104);
    let sent_to_alice = id_for_uid(201);

    // Cache body + attachment part on `other_from_alice`
    f.db.execute(
        "UPDATE messages SET body_state = 'ready' WHERE id = ?1",
        [&other_from_alice],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_bodies(message_id, raw_sha256, raw_size, plain_text, sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
         VALUES (?1, 'sha', 100, ?2, NULL, 1, '[]', 0, 0, '2026-12-18T08:01:00.000Z')",
        rusqlite::params![
            &other_from_alice,
            "Please review.\n\nBest regards,\nAlice\nDirector of Engineering | Acme Technologies\nMobile: +1 415-555-0142"
        ],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_parts(message_id, part_index, content_id, filename, mime_type, size, is_inline)
         VALUES (?1, 1, NULL, 'contract.pdf', 'application/pdf', 20480, 0),
                (?1, 2, 'logo@cid', 'logo.png', 'image/png', 1024, 1)",
        [&other_from_alice],
    )
    .unwrap();

    // 1. Offline signature extraction
    let sig = f
        .service
        .extract_contact_signature_offline(&["alice@acme.io".into()])
        .unwrap();
    assert_eq!(sig.title.as_deref(), Some("Director of Engineering"));
    assert_eq!(sig.company.as_deref(), Some("Acme Technologies"));
    assert_eq!(sig.phone.as_deref(), Some("+1 415-555-0142"));

    // 2. Correspondent attachments (excludes inline part, counts uncached anchor_id)
    let att_page = f
        .service
        .list_correspondent_attachments(&["alice@acme.io".into()], None, Some(20))
        .unwrap();
    assert_eq!(att_page.items.len(), 1);
    assert_eq!(
        att_page.items[0].attachment.id,
        format!("{other_from_alice}:1")
    );
    assert_eq!(att_page.items[0].attachment.filename, "contract.pdf");
    assert_eq!(att_page.uncached_message_count, 1);

    // 3. Organization peers
    let peers = f
        .service
        .list_organization_peers(
            &["alice@acme.io".into()],
            Some("Acme Corp"),
            None,
            Some(&alice.id),
            Some(8),
        )
        .unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].display_name, "Bob");

    // 4. Anchor-email Context Snapshot (#379)
    let ctx = f
        .service
        .email_context_snapshot(&anchor_id, None, None)
        .unwrap();
    assert_eq!(ctx.anchor_email_id, anchor_id);
    assert_eq!(ctx.focus_address.as_deref(), Some("alice@acme.io"));
    assert!(
        ctx.participants
            .iter()
            .any(|p| p.display_name == "Alice" && p.notes.contains("Wednesday"))
    );
    assert_eq!(ctx.co_recipient_emails.len(), 1);
    assert_eq!(ctx.co_recipient_emails[0].id, co_id);
    assert_eq!(ctx.from_correspondent.len(), 1);
    assert_eq!(ctx.from_correspondent[0].id, other_from_alice);
    assert_eq!(ctx.to_correspondent.len(), 1);
    assert_eq!(ctx.to_correspondent[0].id, sent_to_alice);
    assert_eq!(ctx.shared_attachments.len(), 1);
    assert_eq!(ctx.same_org_peers.len(), 1);
}

#[test]
fn subject_rules_keep_singletons_selectable_and_scope_the_detail() {
    let mut f = setup();
    let address = "notify@example.test";
    let mut records = vec![];
    for (index, title) in [
        "Sale", " Sale ", "sale", "", " ", "Sale", "Re: Sale", "Sale",
    ]
    .iter()
    .enumerate()
    {
        let mut msg = from(
            index as u32 + 1,
            if index == 5 {
                "other@example.test"
            } else {
                address
            },
            T,
            index == 1,
        );
        msg.subject = title.to_string();
        msg.from_name = Some(if index == 7 { "Bob" } else { "Alice" }.into());
        msg.to_addresses[0].address = format!("alias{index}@example.test");
        records.push(msg);
    }
    put(&mut f, &records);
    f.service
        .set_contact_aggregation_scoped_with_mode(
            address,
            Some("Alice"),
            true,
            Some("Shop"),
            Some(true),
        )
        .unwrap();
    let mut query = EmailListQuery {
        limit: Some(1),
        ..grouped()
    };
    let mut items = vec![];
    loop {
        let page = f.service.list_emails(&query).unwrap();
        items.extend(page.items);
        query.cursor = page.next_cursor;
        if query.cursor.is_none() {
            break;
        }
    }
    assert_eq!(items.len(), 7);
    let groups: Vec<_> = items
        .iter()
        .filter_map(|i| i.sender_group.as_ref())
        .collect();
    assert_eq!(groups.len(), 1);
    let group = groups[0];
    assert_eq!(group.subject.as_deref(), Some("Sale"));
    assert_eq!(group.display_name.as_deref(), Some("Shop"));
    assert_eq!((group.total, group.unread), (2, 1));
    let singles: Vec<_> = items
        .iter()
        .filter(|i| i.sender_group.is_none())
        .map(|i| i.id.clone())
        .collect();
    for unread_only in [false, true] {
        let selection = f
            .service
            .select_emails(&EmailListQuery {
                unread: unread_only.then_some(true),
                select_unread_only: Some(unread_only),
                ..grouped()
            })
            .unwrap();
        assert_eq!(
            selection
                .items
                .into_iter()
                .map(|i| i.id)
                .collect::<Vec<_>>(),
            singles
        );
    }
    let query = EmailListQuery {
        from_address: Some(address.into()),
        from_sender_name: Some("Alice".into()),
        exact_subject: Some(" Sale ".into()),
        ..grouped()
    };
    let mut ids = uids(&f, &rows(&f, &query));
    ids.sort();
    assert_eq!(ids, vec![1, 2]);
    assert_eq!(f.service.select_emails(&query).unwrap().items.len(), 2);
    let prior = f
        .service
        .set_contact_aggregation_scoped_with_mode(address, Some("Alice"), true, None, Some(false))
        .unwrap();
    assert!(prior[0].group_by_subject);
    assert_eq!(rows(&f, &grouped()).len(), 3);
}

#[test]
fn invalid_subjects_stay_individual_and_cannot_widen_the_query() {
    let mut f = setup();
    let address = "sender@example.test";
    let mut records = vec![];
    for bad in [" ", "\u{a0}", "a\rb", &"x".repeat(999)] {
        for _ in 0..2 {
            let mut msg = from(records.len() as u32 + 1, address, T, false);
            msg.subject = bad.into();
            records.push(msg);
        }
        let query = EmailListQuery {
            from_address: Some(address.into()),
            exact_subject: Some(bad.into()),
            ..grouped()
        };
        assert_eq!(
            f.service
                .select_emails(&query)
                .unwrap_err()
                .field
                .as_deref(),
            Some("exactSubject")
        );
    }
    put(&mut f, &records);
    f.service
        .set_contact_aggregation_scoped_with_mode(address, None, true, None, Some(true))
        .unwrap();
    assert_eq!(rows(&f, &grouped()).len(), records.len());
    assert!(
        f.service
            .list_emails(&EmailListQuery {
                exact_subject: Some("Sale".into()),
                ..grouped()
            })
            .is_err()
    );
}

#[test]
fn subject_window_seeks_the_sender_index_instead_of_scanning_it() {
    let f = setup();
    let mut args = Vec::new();
    let groups = sender_groups(
        &grouped(),
        &ScopeFilter::empty(),
        "",
        "m.received_at",
        &mut args,
    )
    .unwrap();
    let sql = format!("EXPLAIN QUERY PLAN WITH {groups} SELECT * FROM g");
    let plan =
        f.db.prepare(&sql)
            .unwrap()
            .query_map(params_from_iter(args), |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
    assert!(
        plan.iter().any(
            |line| line.contains("SEARCH m USING") && line.contains("messages_by_sender_scope")
        ),
        "{plan:?}"
    );
    assert!(
        !plan.iter().any(|line| line.starts_with("SCAN m ")),
        "{plan:?}"
    );
}

#[test]
fn list_collected_contacts_unfiltered_fast_path_preserves_ranking_and_exclusions() {
    use crate::SenderRuleState;
    use crate::contacts::{ContactEmailInput, UpsertContactInput};

    let mut f = setup();
    let folders = f
        .service
        .sync_folders(&f.account.id, &f.account.mailbox_source_id)
        .unwrap();
    let sent_id = folders
        .iter()
        .find(|(_, name)| name == "Sent")
        .unwrap()
        .0
        .clone();
    let sent = SyncTarget {
        account_id: f.account.id.clone(),
        mailbox_source_id: f.account.mailbox_source_id.clone(),
        folder_id: sent_id,
        uid_validity: 10,
    };
    f.service
        .ensure_generation(&sent, "2026-09-18")
        .unwrap()
        .unwrap();

    let own_addr = f.account.email_address.clone();
    let sent_to = |uid: u32, to: &str, name: Option<&str>, at: &str| {
        let mut msg = from_named(uid, Some("Me"), &own_addr, at, true);
        msg.to_addresses = vec![MailAddress {
            name: name.map(str::to_owned),
            address: to.to_owned(),
        }];
        msg.cc_addresses.clear();
        msg
    };

    // Sent correspondents:
    // - alice: 1 sent + 3 received => score = 2 + 3 = 5 (must beat bob even though bob has 2 sent)
    // - bob: 2 sent + 0 received => score = 4
    // - saved: excluded because saved in contacts
    // - noreply: excluded
    f.service
        .store_message_batch(
            &sent,
            &[
                sent_to(
                    101,
                    "alice@corp.test",
                    Some("Alice"),
                    "2026-10-18T08:00:00.000Z",
                ),
                sent_to(
                    102,
                    "bob@corp.test",
                    Some("Bob"),
                    "2026-10-18T09:00:00.000Z",
                ),
                sent_to(
                    103,
                    "bob@corp.test",
                    Some("Bob"),
                    "2026-10-18T10:00:00.000Z",
                ),
                sent_to(
                    104,
                    "saved@corp.test",
                    Some("Saved"),
                    "2026-10-18T11:00:00.000Z",
                ),
                sent_to(105, "noreply@corp.test", None, "2026-10-18T11:30:00.000Z"),
            ],
            105,
        )
        .unwrap()
        .unwrap();

    // Received messages: 3 from alice, 4 from carol (received-only), 1 from blocked/suppressed.
    put(
        &mut f,
        &[
            from_named(
                1,
                Some("Alice Latest"),
                "alice@corp.test",
                "2026-10-18T12:00:00.000Z",
                true,
            ),
            from_named(
                2,
                Some("Alice"),
                "alice@corp.test",
                "2026-10-18T11:00:00.000Z",
                true,
            ),
            from_named(
                3,
                Some("Alice"),
                "alice@corp.test",
                "2026-10-18T10:00:00.000Z",
                true,
            ),
            from_named(
                4,
                Some("Carol"),
                "carol@news.test",
                "2026-10-18T12:30:00.000Z",
                true,
            ),
            from_named(
                5,
                Some("Carol"),
                "carol@news.test",
                "2026-10-18T12:20:00.000Z",
                true,
            ),
            from_named(
                6,
                Some("Carol"),
                "carol@news.test",
                "2026-10-18T12:10:00.000Z",
                true,
            ),
            from_named(
                7,
                Some("Carol"),
                "carol@news.test",
                "2026-10-18T12:05:00.000Z",
                true,
            ),
            from_named(
                8,
                Some("Suppressed"),
                "muted@news.test",
                "2026-10-18T13:00:00.000Z",
                true,
            ),
            from_named(
                9,
                Some("Blocked"),
                "spam@news.test",
                "2026-10-18T13:05:00.000Z",
                true,
            ),
        ],
    );

    f.service
        .upsert_contact(UpsertContactInput {
            id: None,
            display_name: "Saved Person".into(),
            emails: vec![ContactEmailInput {
                address: "saved@corp.test".into(),
                label: "work".into(),
                is_primary: true,
            }],
            company: String::new(),
            title: String::new(),
            phone: String::new(),
            notes: String::new(),
            is_starred: false,
            group_ids: vec![],
        })
        .unwrap();
    f.service
        .set_suggestion_suppression("muted@news.test", true)
        .unwrap();
    f.service
        .set_sender_rule(
            "spam@news.test",
            SenderRuleState {
                is_priority: false,
                is_blocked: true,
                category_override: None,
                show_in_main_list: false,
            },
        )
        .unwrap();

    // Limit larger than sent correspondents (2): falls back to include received-only `carol` after sent rows.
    let all = f.service.list_collected_contacts(None, Some(10)).unwrap();
    let addrs: Vec<&str> = all.iter().map(|c| c.address.as_str()).collect();
    assert_eq!(
        addrs,
        vec!["alice@corp.test", "bob@corp.test", "carol@news.test"]
    );
    assert_eq!(all[0].sent_count, 1);
    assert_eq!(all[0].received_count, 3);
    assert_eq!(all[0].name.as_deref(), Some("Alice Latest"));
    assert_eq!(all[1].sent_count, 2);
    assert_eq!(all[1].received_count, 0);
    assert_eq!(all[2].sent_count, 0);
    assert_eq!(all[2].received_count, 4);

    // Limit <= sent correspondents (2): skips received-only scan and still ranks alice ahead of bob.
    let top_two = f.service.list_collected_contacts(None, Some(2)).unwrap();
    let top_addrs: Vec<&str> = top_two.iter().map(|c| c.address.as_str()).collect();
    assert_eq!(top_addrs, vec!["alice@corp.test", "bob@corp.test"]);
}

#[test]
fn list_collected_contacts_recent_mode_includes_saved_and_orders_by_last_sent_then_last_received() {
    use crate::SenderRuleState;
    use crate::contacts::{CollectedContactSort, ContactEmailInput, UpsertContactInput};

    let mut f = setup();
    let folders = f
        .service
        .sync_folders(&f.account.id, &f.account.mailbox_source_id)
        .unwrap();
    let sent_id = folders
        .iter()
        .find(|(_, name)| name == "Sent")
        .unwrap()
        .0
        .clone();
    let sent = SyncTarget {
        account_id: f.account.id.clone(),
        mailbox_source_id: f.account.mailbox_source_id.clone(),
        folder_id: sent_id,
        uid_validity: 20,
    };
    f.service
        .ensure_generation(&sent, "2026-09-18")
        .unwrap()
        .unwrap();

    let own_addr = f.account.email_address.clone();
    let sent_to = |uid: u32, to: &str, name: Option<&str>, at: &str| {
        let mut msg = from_named(uid, Some("Me"), &own_addr, at, true);
        msg.to_addresses = vec![MailAddress {
            name: name.map(str::to_owned),
            address: to.to_owned(),
        }];
        msg.cc_addresses.clear();
        msg
    };

    // Sent messages:
    // - saved_recent: saved contact, 1 sent at 12:00 (must rank #1 despite fewer messages than frequent_old)
    // - unsaved_mid: unsaved correspondent, 1 sent at 10:00 (ranks #2)
    // - frequent_old: unsaved correspondent, 3 sent at 08:00..08:02 (ranks #3 — recency beats frequency)
    // - noreply / own / blocked / suppressed: must still be excluded even when include_saved = true
    f.service
        .store_message_batch(
            &sent,
            &[
                sent_to(
                    201,
                    "frequent@corp.test",
                    Some("Frequent"),
                    "2026-10-18T08:00:00.000Z",
                ),
                sent_to(
                    202,
                    "frequent@corp.test",
                    Some("Frequent"),
                    "2026-10-18T08:01:00.000Z",
                ),
                sent_to(
                    203,
                    "frequent@corp.test",
                    Some("Frequent"),
                    "2026-10-18T08:02:00.000Z",
                ),
                sent_to(
                    204,
                    "mid@corp.test",
                    Some("Mid"),
                    "2026-10-18T10:00:00.000Z",
                ),
                sent_to(
                    205,
                    "saved@corp.test",
                    Some("Saved Old Name"),
                    "2026-10-18T12:00:00.000Z",
                ),
                sent_to(
                    206,
                    "noreply@corp.test",
                    Some("NoReply"),
                    "2026-10-18T13:00:00.000Z",
                ),
                sent_to(207, &own_addr, Some("Me"), "2026-10-18T13:05:00.000Z"),
                sent_to(
                    208,
                    "suppressed@corp.test",
                    Some("Suppressed"),
                    "2026-10-18T13:10:00.000Z",
                ),
            ],
            208,
        )
        .unwrap();

    // Received messages:
    // - newest_inbox: received-only at 15:00 (must still rank AFTER all sent correspondents)
    // - older_inbox: received-only at 14:00 (ranks after newest_inbox)
    // - saved@corp.test: also received at 11:00 (enriches received_count / last_received_at)
    // - blocked@corp.test: received at 16:00 (must be excluded)
    f.service
        .store_message_batch(
            &f.target,
            &[
                from_named(
                    301,
                    Some("Saved Inbox"),
                    "saved@corp.test",
                    "2026-10-18T11:00:00.000Z",
                    false,
                ),
                from_named(
                    302,
                    Some("Older Inbox"),
                    "older@news.test",
                    "2026-10-18T14:00:00.000Z",
                    false,
                ),
                from_named(
                    303,
                    Some("Newest Inbox"),
                    "newest@news.test",
                    "2026-10-18T15:00:00.000Z",
                    false,
                ),
                from_named(
                    304,
                    Some("Blocked"),
                    "blocked@news.test",
                    "2026-10-18T16:00:00.000Z",
                    false,
                ),
            ],
            304,
        )
        .unwrap();

    f.service
        .upsert_contact(UpsertContactInput {
            id: None,
            display_name: "Saved Contact".into(),
            emails: vec![ContactEmailInput {
                address: "saved@corp.test".into(),
                label: "work".into(),
                is_primary: true,
            }],
            company: String::new(),
            title: String::new(),
            phone: String::new(),
            notes: String::new(),
            is_starred: true,
            group_ids: vec![],
        })
        .unwrap();
    f.service
        .set_suggestion_suppression("suppressed@corp.test", true)
        .unwrap();
    f.service
        .set_sender_rule(
            "blocked@news.test",
            SenderRuleState {
                is_priority: false,
                is_blocked: true,
                category_override: None,
                show_in_main_list: false,
            },
        )
        .unwrap();

    // Limit > sent count (3): sent ordered by last_sent_at DESC, then received-only by last_received_at DESC.
    let all = f
        .service
        .list_collected_contacts_with_options(None, Some(10), true, CollectedContactSort::Recent)
        .unwrap();
    let addrs: Vec<&str> = all.iter().map(|c| c.address.as_str()).collect();
    assert_eq!(
        addrs,
        vec![
            "saved@corp.test",
            "mid@corp.test",
            "frequent@corp.test",
            "newest@news.test",
            "older@news.test",
        ]
    );
    assert_eq!(
        all[0].last_sent_at.as_deref(),
        Some("2026-10-18T12:00:00.000Z")
    );
    assert_eq!(
        all[0].last_received_at.as_deref(),
        Some("2026-10-18T11:00:00.000Z")
    );
    assert_eq!(all[0].received_count, 1);
    assert_eq!(all[3].last_sent_at, None);
    assert_eq!(
        all[3].last_received_at.as_deref(),
        Some("2026-10-18T15:00:00.000Z")
    );

    // Limit <= sent count (2): pre-truncates sent correspondents by last_sent_at DESC,
    // excludes received-only senders, and still enriches received_count/last_received_at on winners.
    let top_two = f
        .service
        .list_collected_contacts_with_options(None, Some(2), true, CollectedContactSort::Recent)
        .unwrap();
    let top_addrs: Vec<&str> = top_two.iter().map(|c| c.address.as_str()).collect();
    assert_eq!(top_addrs, vec!["saved@corp.test", "mid@corp.test"]);
    assert_eq!(top_two[0].received_count, 1);
    assert_eq!(
        top_two[0].last_received_at.as_deref(),
        Some("2026-10-18T11:00:00.000Z")
    );

    // Prefix consistency when two sent recipients tie on (last_sent_at, sent_count)
    // but differ in received_count: limit=1 must return the exact first item of limit=2.
    let mut multi = from_named(209, Some("Me"), &own_addr, "2026-10-19T12:00:00.000Z", true);
    multi.to_addresses = vec![
        MailAddress {
            name: Some("Tie A".into()),
            address: "tie-a@corp.test".into(),
        },
        MailAddress {
            name: Some("Tie B".into()),
            address: "tie-b@corp.test".into(),
        },
    ];
    multi.cc_addresses.clear();
    f.service.store_message_batch(&sent, &[multi], 209).unwrap();
    f.service
        .store_message_batch(
            &f.target,
            &[
                from_named(
                    305,
                    Some("Tie B"),
                    "tie-b@corp.test",
                    "2026-10-19T09:00:00.000Z",
                    false,
                ),
                from_named(
                    306,
                    Some("Tie B"),
                    "tie-b@corp.test",
                    "2026-10-19T09:01:00.000Z",
                    false,
                ),
            ],
            306,
        )
        .unwrap();
    let tie_top_two = f
        .service
        .list_collected_contacts_with_options(None, Some(2), true, CollectedContactSort::Recent)
        .unwrap();
    let tie_top_one = f
        .service
        .list_collected_contacts_with_options(None, Some(1), true, CollectedContactSort::Recent)
        .unwrap();
    assert_eq!(tie_top_two.len(), 2);
    assert_eq!(tie_top_one.len(), 1);
    assert_eq!(tie_top_one[0].address, tie_top_two[0].address);
    assert_eq!(tie_top_two[0].address, "tie-a@corp.test");
    assert_eq!(tie_top_two[1].address, "tie-b@corp.test");
}

#[test]
fn auto_group_senders_collapses_multi_keeps_singletons_respects_exemptions_and_pages_cleanly() {
    let mut f = setup();
    put(
        &mut f,
        &[
            from_named(
                1,
                Some("Alice"),
                "alice@example.test",
                "2026-10-18T08:00:00.000Z",
                false,
            ),
            from_named(
                2,
                Some("Alice"),
                "alice@example.test",
                "2026-10-18T10:00:00.000Z",
                true,
            ),
            from_named(
                3,
                Some("Solo"),
                "solo@example.test",
                "2026-10-18T09:00:00.000Z",
                false,
            ),
            from_named(
                4,
                Some("Bot A"),
                "shared@example.test",
                "2026-10-18T11:00:00.000Z",
                false,
            ),
            from_named(
                5,
                Some("Bot B"),
                "shared@example.test",
                "2026-10-18T12:00:00.000Z",
                true,
            ),
        ],
    );

    let auto_query = EmailListQuery {
        auto_group_senders: true,
        ..grouped()
    };
    let items = rows(&f, &auto_query);
    assert_eq!(uids(&f, &items), vec![5, 2, 3]);
    // Multi-sender shared address collapses and uses the address as display_name.
    assert_eq!(
        items[0].sender_group,
        Some(SenderGroup {
            subject: None,
            address: "shared@example.test".into(),
            sender_name: None,
            display_name: Some("shared@example.test".into()),
            custom_name: None,
            total: 2,
            unread: 1,
        })
    );
    // Single-name multi-message sender collapses using its display name.
    assert_eq!(
        items[1].sender_group,
        Some(SenderGroup {
            subject: None,
            address: "alice@example.test".into(),
            sender_name: None,
            display_name: Some("Alice".into()),
            custom_name: None,
            total: 2,
            unread: 1,
        })
    );
    // Singleton stays directly readable (no SenderGroup wrapper).
    assert_eq!(items[2].sender_group, None);

    // Cursor pagination produces the exact same sequence with zero duplicates.
    let mut paged_ids = Vec::new();
    let mut cursor = None;
    loop {
        let page = f
            .service
            .list_emails(&EmailListQuery {
                limit: Some(1),
                cursor: cursor.clone(),
                ..auto_query.clone()
            })
            .unwrap();
        paged_ids.extend(page.items.into_iter().map(|i| i.id));
        if page.next_cursor.is_none() {
            break;
        }
        cursor = page.next_cursor;
    }
    let expected_ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
    assert_eq!(paged_ids, expected_ids);

    // Bulk selection selects only unbundled singletons, skipping auto-collapsed bundles.
    let selected_all = f.service.select_emails(&auto_query).unwrap();
    assert_eq!(selected_all.items.len(), 1);
    assert_eq!(selected_all.items[0].id, items[2].id);

    // Select-unread from the All view also skips hidden unread messages inside bundles.
    let selected_unread_from_all = f
        .service
        .select_emails(&EmailListQuery {
            unread: Some(true),
            select_unread_only: Some(true),
            ..auto_query.clone()
        })
        .unwrap();
    assert_eq!(selected_unread_from_all.items.len(), 1);
    assert_eq!(selected_unread_from_all.items[0].id, items[2].id);

    // In the Unread tab itself, Alice has only 1 unread message so it is shown and selectable as a singleton.
    let unread_items = rows(
        &f,
        &EmailListQuery {
            unread: Some(true),
            ..auto_query.clone()
        },
    );
    assert_eq!(uids(&f, &unread_items), vec![4, 3, 1]);
    assert!(unread_items.iter().all(|i| i.sender_group.is_none()));
    let selected_in_unread_tab = f
        .service
        .select_emails(&EmailListQuery {
            unread: Some(true),
            ..auto_query.clone()
        })
        .unwrap();
    assert_eq!(selected_in_unread_tab.items.len(), 3);

    // Exempting Alice expands her messages flat and returns empty previous rules for undo.
    let prev = f
        .service
        .set_contact_aggregation_scoped_with_options(
            "alice@example.test",
            None,
            false,
            None,
            None,
            true,
        )
        .unwrap();
    assert!(prev.is_empty());
    let listed_rules = f.service.list_contact_aggregations().unwrap();
    assert_eq!(listed_rules.len(), 1);
    assert!(listed_rules[0].exempt);
    assert!(
        f.service
            .rename_contact_aggregation("alice@example.test", None, Some("Nope"))
            .is_err()
    );
    let sub_exempt_err = f
        .service
        .set_contact_aggregation_scoped_with_options(
            "shared@example.test",
            Some("Bot A"),
            false,
            None,
            None,
            true,
        )
        .unwrap_err();
    assert_eq!(sub_exempt_err.code, ErrorCode::Validation);
    assert_eq!(sub_exempt_err.field.as_deref(), Some("senderName"));
    let after_exempt = rows(&f, &auto_query);
    assert_eq!(uids(&f, &after_exempt), vec![5, 2, 3, 1]);
    assert_eq!(after_exempt[1].sender_group, None);
    assert_eq!(after_exempt[3].sender_group, None);

    // Bulk select now includes Alice's expanded messages plus Solo.
    let selected_after_exempt = f.service.select_emails(&auto_query).unwrap();
    assert_eq!(selected_after_exempt.items.len(), 3);

    // Clearing the exemption restores automatic grouping cleanly.
    let removed = f
        .service
        .set_contact_aggregation_scoped_with_options(
            "alice@example.test",
            None,
            false,
            None,
            None,
            false,
        )
        .unwrap();
    assert_eq!(removed.len(), 1);
    assert!(removed[0].exempt);
    assert_eq!(uids(&f, &rows(&f, &auto_query)), vec![5, 2, 3]);
}

#[test]
fn auto_group_senders_coexists_with_conversations_and_contact_view_threads() {
    let mut f = setup();
    // Alice has 2 messages: A0 (standalone) at 08:00 and A1 (in conv_1) at 09:00.
    // Bob replies B1 in conv_1 at 10:00 (newer than A1).
    // Carol has 1 message C1 (in conv_2) at 11:00 and Dave replies D1 in conv_2 at 12:00.
    let mut a0 = from_named(
        1,
        Some("Alice"),
        "alice@example.test",
        "2026-10-18T08:00:00.000Z",
        false,
    );
    a0.subject = "Other topic".into();
    a0.message_id_header = Some("a0@example.test".into());

    let mut a1 = from_named(
        2,
        Some("Alice"),
        "alice@example.test",
        "2026-10-18T09:00:00.000Z",
        false,
    );
    a1.subject = "Project".into();
    a1.message_id_header = Some("a1@example.test".into());

    let mut b1 = from_named(
        3,
        Some("Bob"),
        "bob@example.test",
        "2026-10-18T10:00:00.000Z",
        false,
    );
    b1.subject = "Re: Project".into();
    b1.message_id_header = Some("b1@example.test".into());
    b1.in_reply_to = Some("<a1@example.test>".into());

    let mut c1 = from_named(
        4,
        Some("Carol"),
        "carol@example.test",
        "2026-10-18T11:00:00.000Z",
        false,
    );
    c1.subject = "Lunch".into();
    c1.message_id_header = Some("c1@example.test".into());

    let mut d1 = from_named(
        5,
        Some("Dave"),
        "dave@example.test",
        "2026-10-18T12:00:00.000Z",
        false,
    );
    d1.subject = "Re: Lunch".into();
    d1.message_id_header = Some("d1@example.test".into());
    d1.in_reply_to = Some("<c1@example.test>".into());

    put(&mut f, &[a0, a1, b1, c1, d1]);

    // Primary Inbox with BOTH auto_group_senders and group_conversations:
    // - Alice (>= 2 messages) MUST appear as SenderGroup(total=2) at 09:00 and NOT be swallowed by Bob's reply.
    // - Bob (singleton) appears at 10:00.
    // - Carol + Dave (both singletons in conv_2) collapse into ONE ThreadGroup row at 12:00!
    let combined = rows(
        &f,
        &EmailListQuery {
            auto_group_senders: true,
            group_conversations: true,
            ..grouped()
        },
    );
    assert_eq!(uids(&f, &combined), vec![5, 3, 2]);
    assert!(combined[0].sender_group.is_none());
    assert_eq!(combined[0].thread_group.as_ref().map(|t| t.total), Some(2));
    assert!(combined[1].sender_group.is_none());
    assert_eq!(combined[2].sender_group.as_ref().map(|g| g.total), Some(2));
    assert!(combined[2].thread_group.is_none());

    // Add a reply from Alice to her own "Project" thread so Alice has a 2-message conversation in contactView.
    let mut a2 = from_named(
        6,
        Some("Alice"),
        "alice@example.test",
        "2026-10-18T13:00:00.000Z",
        false,
    );
    a2.subject = "Re: Project".into();
    a2.message_id_header = Some("a2@example.test".into());
    a2.in_reply_to = Some("<b1@example.test>".into());
    a2.references_header = Some("<a1@example.test> <b1@example.test>".into());
    put(&mut f, &[a2]);

    // Inside Alice's contactView (correspondent_addresses) with group_conversations: true,
    // Alice's 2 messages in conv_1 collapse into 1 conversation row alongside her standalone A0.
    let contact_threaded = rows(
        &f,
        &EmailListQuery {
            correspondent_addresses: vec!["alice@example.test".into()],
            exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
            archive: Some(ArchiveScope::Include),
            snooze: Some(SnoozeScope::Include),
            set_aside: Some(SetAsideScope::Include),
            blocked: Some(BlockedScope::Include),
            group_conversations: true,
            ..EmailListQuery::default()
        },
    );
    assert_eq!(uids(&f, &contact_threaded), vec![6, 1]);
    assert!(contact_threaded[0].thread_group.is_some());
    assert!(contact_threaded[1].thread_group.is_none());

    // Same inside from_address drill-down, while exact_subject drill-down stays ungrouped per message.
    let from_threaded = rows(
        &f,
        &EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            from_address: Some("alice@example.test".into()),
            group_conversations: true,
            ..EmailListQuery::default()
        },
    );
    assert_eq!(uids(&f, &from_threaded), vec![6, 1]);

    let exact_subject_flat = rows(
        &f,
        &EmailListQuery {
            folder_role: Some(FolderRole::Inbox),
            from_address: Some("alice@example.test".into()),
            exact_subject: Some("Re: Project".into()),
            group_conversations: true,
            ..EmailListQuery::default()
        },
    );
    assert_eq!(uids(&f, &exact_subject_flat), vec![6]);
    assert!(exact_subject_flat[0].thread_group.is_none());
}
