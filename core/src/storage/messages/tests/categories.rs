//! Focused Inbox folding, category sub-views, passthrough rules, sender rules, and overview.

use chrono::{Duration, SecondsFormat, Utc};

use super::*;
use crate::mail::{MailCategory, SenderRuleState};

#[allow(clippy::too_many_arguments)]
fn rec(
    uid: u32,
    name: Option<&str>,
    address: &str,
    subject: &str,
    received_at: &str,
    is_read: bool,
    category: MailCategory,
    is_code_candidate: bool,
) -> MessageRecord {
    MessageRecord {
        from_name: name.map(str::to_owned),
        from_address: address.into(),
        subject: subject.into(),
        received_at: received_at.into(),
        is_read,
        detected_category: category,
        is_code_candidate,
        ..record(uid)
    }
}

fn focused_query() -> EmailListQuery {
    EmailListQuery {
        focused_inbox: Some(true),
        group_senders: true,
        ..inbox_query()
    }
}

fn id_by_uid(f: &Fixture, uid: u32) -> String {
    f.db.query_row("SELECT id FROM messages WHERE uid = ?1", [uid], |r| {
        r.get(0)
    })
    .unwrap()
}

#[test]
fn focused_inbox_folds_notifications_and_newsletters_with_counts_senders_and_pagination() {
    let mut f = setup();
    put(
        &mut f,
        &[
            rec(
                1,
                Some("Alice"),
                "alice@example.test",
                "Lunch tomorrow?",
                "2026-10-18T12:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            ),
            rec(
                2,
                Some("GitHub"),
                "notifications@github.com",
                "PR #101 merged",
                "2026-10-18T11:30:00.000Z",
                false,
                MailCategory::notifications(),
                false,
            ),
            rec(
                3,
                Some("Linear"),
                "notifications@linear.app",
                "Issue updated",
                "2026-10-18T11:00:00.000Z",
                true,
                MailCategory::notifications(),
                false,
            ),
            rec(
                4,
                Some("Stripe"),
                "receipts@stripe.com",
                "Receipt #42",
                "2026-10-18T10:30:00.000Z",
                false,
                MailCategory::notifications(),
                false,
            ),
            rec(
                5,
                Some("Vercel"),
                "notifications@vercel.com",
                "Deploy succeeded",
                "2026-10-18T10:00:00.000Z",
                false,
                MailCategory::notifications(),
                false,
            ),
            rec(
                6,
                Some("Bob"),
                "bob@example.test",
                "Design review",
                "2026-10-18T09:30:00.000Z",
                true,
                MailCategory::personal(),
                false,
            ),
            rec(
                7,
                Some("Substack Weekly"),
                "weekly@substack.com",
                "Issue #10",
                "2026-10-18T09:00:00.000Z",
                true,
                MailCategory::newsletters(),
                false,
            ),
        ],
    );

    let page = f.service.list_emails(&focused_query()).unwrap();
    // Order: Alice (12:00), Notifications group (11:30), Bob (09:30), Newsletters group (09:00).
    assert_eq!(page.items.len(), 4);
    assert!(page.items[0].category_group.is_none());
    assert_eq!(page.items[0].from.address, "alice@example.test");

    let notif = page.items[1]
        .category_group
        .as_ref()
        .expect("notifications group");
    assert_eq!(notif.category, MailCategory::notifications());
    assert_eq!(notif.total, 4);
    assert_eq!(notif.unread, 3);
    assert_eq!(notif.senders, vec!["GitHub", "Linear", "Stripe"]);
    assert_eq!(page.items[1].subject, "PR #101 merged");

    assert!(page.items[2].category_group.is_none());
    assert_eq!(page.items[2].from.address, "bob@example.test");

    let news = page.items[3]
        .category_group
        .as_ref()
        .expect("newsletters group");
    assert_eq!(news.category, MailCategory::newsletters());
    assert_eq!(news.total, 1);
    assert_eq!(news.unread, 0);
    assert_eq!(news.senders, vec!["Substack Weekly"]);

    // Cursor pagination with limit = 2 across regular + category_group rows returns the exact same 4 rows.
    let mut paged = Vec::new();
    let mut cursor = None;
    loop {
        let p = f
            .service
            .list_emails(&EmailListQuery {
                limit: Some(2),
                cursor,
                ..focused_query()
            })
            .unwrap();
        paged.extend(p.items);
        cursor = p.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(paged.len(), 4);
    assert_eq!(
        paged.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        page.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>()
    );

    // Unread filter hides read-only Newsletters group and shows only unread Notifications + unread Alice.
    let unread_page = f
        .service
        .list_emails(&EmailListQuery {
            unread: Some(true),
            ..focused_query()
        })
        .unwrap();
    assert_eq!(unread_page.items.len(), 2);
    assert_eq!(unread_page.items[0].from.address, "alice@example.test");
    let unread_notif = unread_page.items[1].category_group.as_ref().unwrap();
    assert_eq!(unread_notif.category, MailCategory::notifications());
    assert_eq!(unread_notif.total, 3);
    assert_eq!(unread_notif.unread, 3);

    // select_emails in Focused Inbox only selects main-list items (never hidden folded category items).
    let selected = f.service.select_emails(&focused_query()).unwrap();
    assert_eq!(selected.items.len(), 2);
    assert!(
        selected
            .items
            .iter()
            .any(|item| item.id == id_by_uid(&f, 1))
    );
    assert!(
        selected
            .items
            .iter()
            .any(|item| item.id == id_by_uid(&f, 6))
    );
}

#[test]
fn focused_inbox_passthrough_rules_never_double_count_and_respect_code_window() {
    let mut f = setup();
    let now = Utc::now();
    let fresh_code_ts = (now - Duration::minutes(5)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let old_code_ts = (now - Duration::minutes(30)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let base_ts = (now - Duration::minutes(20)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let older_ts = (now - Duration::minutes(25)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let oldest_ts = (now - Duration::minutes(40)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let awakened_ts = (now - Duration::minutes(1)).to_rfc3339_opts(SecondsFormat::Millis, true);

    put(
        &mut f,
        &[
            // 1. Overridden from Notifications -> Personal
            rec(
                1,
                Some("Ops"),
                "ops@company.test",
                "Manual personal override",
                &base_ts,
                false,
                MailCategory::notifications(),
                false,
            ),
            // 2. Notifications sender with show_in_main_list = true
            rec(
                2,
                Some("Bank"),
                "alerts@bank.test",
                "Card charge",
                &base_ts,
                false,
                MailCategory::notifications(),
                false,
            ),
            // 3. Newsletters sender marked priority
            rec(
                3,
                Some("VIP Digest"),
                "vip@newsletter.test",
                "Weekly brief",
                &older_ts,
                false,
                MailCategory::newsletters(),
                false,
            ),
            // 4. Awakened snooze reminder awaiting dismissal (Notifications)
            rec(
                4,
                Some("Jira"),
                "jira@atlassian.test",
                "Ticket assigned",
                &oldest_ts,
                false,
                MailCategory::notifications(),
                false,
            ),
            // 5a. Fresh verification code candidate (< 15 min) -> main list
            rec(
                5,
                Some("Auth"),
                "noreply@auth.test",
                "Your verification code is 123456",
                &fresh_code_ts,
                false,
                MailCategory::notifications(),
                true,
            ),
            // 5b. Expired verification code candidate (> 15 min) -> folded into Notifications
            rec(
                6,
                Some("Auth"),
                "noreply@auth.test",
                "Your verification code is 654321",
                &old_code_ts,
                false,
                MailCategory::notifications(),
                true,
            ),
            // Regular folded newsletter
            rec(
                7,
                Some("Promo"),
                "promo@shop.test",
                "Spring sale",
                &oldest_ts,
                false,
                MailCategory::newsletters(),
                false,
            ),
        ],
    );

    f.service
        .set_sender_rule(
            "ops@company.test",
            SenderRuleState {
                is_priority: false,
                is_blocked: false,
                category_override: Some(MailCategory::personal()),
                show_in_main_list: false,
            },
        )
        .unwrap();
    f.service
        .set_sender_rule(
            "alerts@bank.test",
            SenderRuleState {
                is_priority: false,
                is_blocked: false,
                category_override: None,
                show_in_main_list: true,
            },
        )
        .unwrap();
    f.service
        .set_sender_rule(
            "vip@newsletter.test",
            SenderRuleState {
                is_priority: true,
                is_blocked: false,
                category_override: None,
                show_in_main_list: false,
            },
        )
        .unwrap();
    let jira_id = id_by_uid(&f, 4);
    f.db.execute(
        "INSERT INTO message_snoozes (account_id, mailbox_source_id, archive_key, snoozed_at, snoozed_until, awakened_at, reminder_dismissed)
         SELECT account_id, mailbox_source_id, 'i:' || id, ?2, NULL, ?2, 0
         FROM messages WHERE id = ?1",
        rusqlite::params![jira_id, awakened_ts],
    )
    .unwrap();

    let page = f.service.list_emails(&focused_query()).unwrap();
    // 5 main-list passthrough items + 1 Notifications group (only uid 6) + 1 Newsletters group (only uid 7) = 7 rows.
    let regular_ids: Vec<String> = page
        .items
        .iter()
        .filter(|i| i.category_group.is_none())
        .map(|i| i.id.clone())
        .collect();
    assert_eq!(regular_ids.len(), 5);
    for uid in [1, 2, 3, 4, 5] {
        assert!(
            regular_ids.contains(&id_by_uid(&f, uid)),
            "uid {uid} must be in main list"
        );
    }

    let notif = page
        .items
        .iter()
        .find_map(|i| {
            i.category_group
                .as_ref()
                .filter(|g| g.category == MailCategory::notifications())
        })
        .expect("notifications group");
    assert_eq!(notif.total, 1);
    assert_eq!(notif.unread, 1);

    let news = page
        .items
        .iter()
        .find_map(|i| {
            i.category_group
                .as_ref()
                .filter(|g| g.category == MailCategory::newsletters())
        })
        .expect("newsletters group");
    assert_eq!(news.total, 1);
    assert_eq!(news.unread, 1);

    // Overview focused_unread returns only the 5 main-list unread messages; category_unread counts the 2 folded ones.
    let code_since = (now - Duration::minutes(15)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let focused_unread = f
        .service
        .overview_focused_unread(&Default::default(), &code_since, 6)
        .unwrap();
    let (category_unread, category_unreads) = f
        .service
        .overview_category_unread(&Default::default(), &code_since)
        .unwrap();
    assert_eq!(focused_unread.len(), 5);
    assert_eq!(category_unread.notifications, 1);
    assert_eq!(category_unread.newsletters, 1);
    assert_eq!(category_unreads.len(), 2);

    // mail_folders_with_options on a full AccountService excludes folded unread when main_list_only is true.
    f.db.execute(
        "UPDATE folders SET unread_count = 7, synced_at = '2026-10-18T12:00:00Z' WHERE account_id = ?1 AND role = 'inbox'",
        [&f.account.id],
    )
    .unwrap();
    let all_unread = f
        .service
        .mail_folders_with_options(&f.account.id, false)
        .unwrap()
        .into_iter()
        .find(|fl| fl.role == FolderRole::Inbox)
        .unwrap()
        .unread_count;
    let main_only_unread = f
        .service
        .mail_folders_with_options(&f.account.id, true)
        .unwrap()
        .into_iter()
        .find(|fl| fl.role == FolderRole::Inbox)
        .unwrap()
        .unread_count;
    assert_eq!(all_unread, 7);
    assert_eq!(main_only_unread, 5);
}

#[test]
fn category_subview_supports_contact_aggregation_and_sender_rule_persistence() {
    let mut f = setup();
    put(
        &mut f,
        &[
            rec(
                1,
                Some("GitHub"),
                "notifications@github.com",
                "PR #1",
                "2026-10-18T11:00:00.000Z",
                false,
                MailCategory::notifications(),
                false,
            ),
            rec(
                2,
                Some("GitHub"),
                "notifications@github.com",
                "PR #2",
                "2026-10-18T10:00:00.000Z",
                true,
                MailCategory::notifications(),
                false,
            ),
            rec(
                3,
                Some("Linear"),
                "notifications@linear.app",
                "Issue #9",
                "2026-10-18T09:00:00.000Z",
                false,
                MailCategory::notifications(),
                false,
            ),
            rec(
                4,
                Some("Substack"),
                "news@substack.com",
                "Digest",
                "2026-10-18T08:00:00.000Z",
                false,
                MailCategory::newsletters(),
                false,
            ),
        ],
    );
    f.service
        .set_contact_aggregation("notifications@github.com", true)
        .unwrap();

    let sub = f
        .service
        .list_emails(&EmailListQuery {
            category: Some(MailCategory::notifications()),
            group_senders: true,
            ..inbox_query()
        })
        .unwrap();
    assert_eq!(sub.items.len(), 2);
    let gh = sub.items[0]
        .sender_group
        .as_ref()
        .expect("github aggregated inside notifications");
    assert_eq!(gh.total, 2);
    assert_eq!(gh.unread, 1);
    assert_eq!(sub.items[1].from.address, "notifications@linear.app");

    let sel = f
        .service
        .select_emails(&EmailListQuery {
            category: Some(MailCategory::notifications()),
            ..inbox_query()
        })
        .unwrap();
    assert_eq!(sel.items.len(), 3);

    // SenderRule persistence & mutual exclusion: set_sender_rule returns the previous state; blocking clears priority & show_in_main_list.
    let prev_initial = f
        .service
        .set_sender_rule(
            "news@substack.com",
            SenderRuleState {
                is_priority: false,
                is_blocked: false,
                category_override: Some(MailCategory::notifications()),
                show_in_main_list: true,
            },
        )
        .unwrap();
    assert_eq!(prev_initial, SenderRuleState::default());

    let snapshot_mid = f.service.list_sender_rules().unwrap();
    let rule_mid = snapshot_mid
        .rules
        .iter()
        .find(|r| r.address == "news@substack.com")
        .unwrap();
    assert_eq!(
        rule_mid.category_override,
        Some(MailCategory::notifications())
    );
    assert!(rule_mid.show_in_main_list);

    // Blocking a sender while passing is_priority = true is rejected by mutual exclusion;
    // blocking with is_priority = false succeeds and clears show_in_main_list.
    let prev_before_block = f
        .service
        .set_sender_rule(
            "news@substack.com",
            SenderRuleState {
                is_priority: false,
                is_blocked: true,
                category_override: Some(MailCategory::notifications()),
                show_in_main_list: true,
            },
        )
        .unwrap();
    assert_eq!(
        prev_before_block.category_override,
        Some(MailCategory::notifications())
    );
    assert!(prev_before_block.show_in_main_list);

    let snapshot = f.service.list_sender_rules().unwrap();
    let rule = snapshot
        .rules
        .iter()
        .find(|r| r.address == "news@substack.com")
        .unwrap();
    assert!(rule.is_blocked);
    assert!(!rule.is_priority);
    assert!(!rule.show_in_main_list);
    assert_eq!(rule.detected_category, MailCategory::newsletters());
}

#[test]
fn category_backfill_reclassifies_bulk_sender_subdomains_once() {
    let mut f = setup();
    put(
        &mut f,
        &[
            rec(
                1,
                Some("服务号"),
                "contact@message.example.com",
                "Monthly statement notice",
                "2026-10-18T12:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            ),
            rec(
                2,
                Some("编辑"),
                "editor@news.example.com",
                "第 3 期",
                "2026-10-18T11:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            ),
            rec(
                3,
                Some("Alice"),
                "alice@example.com",
                "Lunch tomorrow?",
                "2026-10-18T10:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            ),
            rec(
                4,
                Some("GitHub"),
                "notifications@github.com",
                "PR #101 merged",
                "2026-10-18T09:00:00.000Z",
                false,
                MailCategory::notifications(),
                false,
            ),
            rec(
                5,
                Some("Weekly"),
                "alice@example.com",
                "Weekly notes",
                "2026-10-18T08:00:00.000Z",
                true,
                MailCategory::newsletters(),
                false,
            ),
        ],
    );
    let category = |uid: u32| -> String {
        f.db.query_row(
            "SELECT detected_category FROM messages WHERE uid = ?1",
            [uid],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(category(1), "personal");
    assert_eq!(category(2), "personal");

    // One batch leaves the pass open; the next call finds no rows left.
    let first = f.service.category_backfill_step().unwrap();
    assert!(!first.finished);
    assert_eq!(first.updated, 2);
    assert_eq!(first.account_ids, vec![f.account.id.clone()]);
    let second = f.service.category_backfill_step().unwrap();
    assert!(second.finished);
    assert_eq!(second.updated, 0);
    assert!(second.account_ids.is_empty());
    assert_eq!(category(1), "notifications");
    assert_eq!(category(2), "newsletters");
    assert_eq!(category(3), "personal");
    assert_eq!(category(4), "notifications");
    // A stored classification is never downgraded because the header
    // signature that produced it was not persisted.
    assert_eq!(category(5), "newsletters");

    let (done, cursor): (i64, String) =
        f.db.query_row(
            "SELECT done, cursor FROM category_backfill_state WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(done, 1);
    assert!(!cursor.is_empty());
    // A finished pass is a no-op for later calls.
    let done_again = f.service.category_backfill_step().unwrap();
    assert!(done_again.finished);
    assert_eq!(done_again.updated, 0);
}

/// Runs the background pass to its end and returns the rows it rewrote.
fn finish_backfill(f: &mut Fixture) -> usize {
    let mut updated = 0;
    // A slow machine may end a batch early, one row at the least.
    for _ in 0..50 {
        let step = f.service.category_backfill_step().unwrap();
        updated += step.updated;
        if step.finished {
            return updated;
        }
    }
    panic!("the pass does not finish");
}

#[test]
fn backfill_decodes_stored_names_and_keeps_search_and_grouping_in_step() {
    const RAW: &str = "Example=?UTF-8?B?5a6i5pyN?=";
    let named = |name: &str, address: &str| MailAddress {
        name: Some(name.into()),
        address: address.into(),
    };
    let mut f = setup();
    // What a version without the decoding stored.
    let old = MessageRecord {
        from_name: Some(RAW.into()),
        from_address: "service@example.com".into(),
        to_addresses: vec![
            named("Me=?UTF-8?Q?=2E?=", "me@example.test"),
            named("Lin", "lin@example.test"),
        ],
        cc_addresses: vec![named(RAW, "cc@example.test")],
        reply_to_addresses: vec![named(RAW, "reply@example.test")],
        ..record(1)
    };
    // Only looks like an encoded word.
    let invalid = MessageRecord {
        from_name: Some("What=?".into()),
        ..record(2)
    };
    put(&mut f, &[old, invalid, record(3)]);
    f.service
        .set_contact_aggregation_scoped("service@example.com", Some(RAW), true, Some("客服组"))
        .unwrap();
    let search = |f: &Fixture| {
        f.service
            .list_emails(&EmailListQuery {
                text: Some("客服".into()),
                ..inbox_query()
            })
            .unwrap()
            .items
            .len()
    };
    assert_eq!(search(&f), 0);

    assert_eq!(finish_backfill(&mut f), 1);

    let row = |uid: u32| -> (Option<String>, String, String, String) {
        f.db.query_row(
            "SELECT from_name, to_addresses, cc_addresses, reply_to_addresses
             FROM messages WHERE uid = ?1",
            [uid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
    };
    let (from, to, cc, reply_to) = row(1);
    let list = |json: &str| serde_json::from_str::<Vec<MailAddress>>(json).unwrap();
    assert_eq!(from.as_deref(), Some("Example客服"));
    assert_eq!(
        list(&to),
        [
            named("Me.", "me@example.test"),
            named("Lin", "lin@example.test")
        ]
    );
    assert_eq!(list(&cc), [named("Example客服", "cc@example.test")]);
    assert_eq!(
        list(&reply_to),
        [named("Example客服", "reply@example.test")]
    );
    assert_eq!(row(2).0.as_deref(), Some("What=?"));
    assert_eq!(row(3).0.as_deref(), Some("林女士"));
    assert_eq!(search(&f), 1);

    // The grouping rule still covers the message, with its settings intact.
    let rules = f.service.list_contact_aggregations().unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].sender_name.as_deref(), Some("Example客服"));
    assert_eq!(rules[0].custom_name.as_deref(), Some("客服组"));
    assert_eq!(rules[0].message_count, 1);
    f.service
        .rename_contact_aggregation("service@example.com", Some("Example客服"), None)
        .unwrap();

    assert_eq!(
        finish_backfill(&mut f),
        0,
        "a finished pass changes nothing"
    );
}

#[test]
fn backfill_keeps_the_rule_already_saved_under_the_decoded_name() {
    let mut f = setup();
    for (name, custom) in [
        ("Example=?UTF-8?B?5a6i5pyN?=", "旧"),
        ("Example客服", "新"),
        ("Other=?", "其他"),
    ] {
        f.service
            .set_contact_aggregation_scoped("service@example.com", Some(name), true, Some(custom))
            .unwrap();
    }
    // Rules are moved even when no message is stored.
    assert_eq!(finish_backfill(&mut f), 0);
    let mut rules: Vec<_> = f
        .service
        .list_contact_aggregations()
        .unwrap()
        .into_iter()
        .map(|rule| (rule.sender_name.unwrap(), rule.custom_name.unwrap()))
        .collect();
    rules.sort();
    assert_eq!(
        rules,
        [
            ("Example客服".to_owned(), "新".to_owned()),
            ("Other=?".to_owned(), "其他".to_owned())
        ]
    );
}

#[test]
fn backfill_marks_rekeyed_aggregations_dirty_when_e2ee_sync_is_configured() {
    const RAW: &str = "Example=?UTF-8?B?5a6i5pyN?=";
    // Unconfigured database: rekeying must not create e2ee_sync_state or dirty rows.
    let mut unconfigured = setup();
    unconfigured
        .service
        .set_contact_aggregation_scoped("service@example.com", Some(RAW), true, Some("客服组"))
        .unwrap();
    let step = unconfigured.service.category_backfill_step().unwrap();
    assert_eq!(step.rules_rekeyed, 1);
    assert!(
        unconfigured
            .service
            .storage()
            .load_e2ee_sync_state()
            .unwrap()
            .is_none()
    );
    assert_eq!(
        unconfigured
            .service
            .storage()
            .count_e2ee_dirty_records()
            .unwrap(),
        0
    );

    // Configured database with contacts sync enabled: both old tombstone and new
    // live aggregation rule are marked dirty so probe fast-paths push them.
    let mut configured = setup();
    configured
        .service
        .set_contact_aggregation_scoped("service@example.com", Some(RAW), true, Some("客服组"))
        .unwrap();
    {
        let mut state = configured
            .service
            .storage()
            .ensure_e2ee_sync_state()
            .unwrap();
        state.config.backend = Some(crate::e2ee_sync::model::StoredBackendConfig::Webdav {
            url: "https://dav.example.com/sync".into(),
            remote_path: String::new(),
            username: "user".into(),
            allow_insecure_http: false,
            trusted_certificate: None,
        });
        state.config.categories.contacts = true;
        configured
            .service
            .storage()
            .save_e2ee_sync_state(&state)
            .unwrap();
    }
    let step = configured.service.category_backfill_step().unwrap();
    assert_eq!(step.rules_rekeyed, 1);
    let records = configured
        .service
        .storage()
        .list_e2ee_sync_records()
        .unwrap();
    let old_key = format!(
        "contact_aggregation:raw:service@example.com\n{}",
        RAW.to_ascii_lowercase()
    );
    let new_key = "contact_aggregation:raw:service@example.com\nexample客服";
    let old_row = records.iter().find(|r| r.record_key == old_key).unwrap();
    assert!(old_row.deleted);
    assert!(old_row.dirty);
    let new_row = records.iter().find(|r| r.record_key == new_key).unwrap();
    assert!(!new_row.deleted);
    assert!(new_row.dirty);
}

#[test]
fn backfill_passes_over_an_unreadable_address_list() {
    let mut f = setup();
    put(&mut f, &[record(1), record(2)]);
    f.db.execute_batch(
        "UPDATE messages SET to_addresses = '[\"=?' WHERE uid = 1;
         UPDATE messages SET from_name = 'A=?UTF-8?Q?=42?=';",
    )
    .unwrap();
    assert_eq!(finish_backfill(&mut f), 2);
    let names: Vec<String> =
        f.db.prepare("SELECT from_name FROM messages")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
    assert_eq!(names, ["AB", "AB"]);
}

#[test]
fn category_backfill_pages_by_cursor_while_rows_change() {
    let mut f = setup();
    let records: Vec<_> = (1..=205u32)
        .map(|uid| {
            rec(
                uid,
                Some("服务号"),
                "contact@message.example.com",
                "Monthly statement notice",
                "2026-10-18T12:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            )
        })
        .collect();
    put(&mut f, &records);
    // Deterministic ids so the cursor order is known across batches.
    f.db.execute("UPDATE messages SET id = printf('row-%03d', uid)", [])
        .unwrap();

    let first = f.service.category_backfill_step().unwrap();
    assert!(!first.finished);
    assert_eq!(first.updated, 200);
    assert_eq!(first.account_ids, vec![f.account.id.clone()]);
    let (cursor, done): (String, i64) =
        f.db.query_row(
            "SELECT cursor, done FROM category_backfill_state WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(cursor, "row-200");
    assert_eq!(done, 0);

    // Between batches a scanned row and an unscanned row are deleted and a new
    // mail lands ahead of the cursor. The pass must pick up exactly the rows
    // still ahead of it and leave the deleted rows alone.
    f.db.execute(
        "DELETE FROM messages WHERE id IN ('row-001', 'row-203')",
        [],
    )
    .unwrap();
    put(
        &mut f,
        &[rec(
            300,
            Some("服务号"),
            "contact@message.example.com",
            "A new statement",
            "2026-10-18T13:00:00.000Z",
            false,
            MailCategory::personal(),
            false,
        )],
    );
    f.db.execute("UPDATE messages SET id = 'row-201b' WHERE uid = 300", [])
        .unwrap();

    let second = f.service.category_backfill_step().unwrap();
    assert!(!second.finished);
    assert_eq!(second.updated, 5);
    assert_eq!(second.account_ids, vec![f.account.id.clone()]);
    let third = f.service.category_backfill_step().unwrap();
    assert!(third.finished);
    assert_eq!(third.updated, 0);

    let (total, upgraded): (i64, i64) =
        f.db.query_row(
            "SELECT COUNT(*), SUM(detected_category = 'notifications') FROM messages",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(total, 204);
    assert_eq!(upgraded, 204);
}

#[test]
fn category_backfill_keeps_user_and_rule_overrides() {
    let mut f = setup();
    put(
        &mut f,
        &[
            rec(
                1,
                Some("服务号"),
                "contact@message.example.com",
                "Statement",
                "2026-10-18T12:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            ),
            rec(
                2,
                Some("服务号"),
                "quote@notify.example.com",
                "Notice",
                "2026-10-18T11:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            ),
        ],
    );
    f.service
        .set_sender_rule(
            "contact@message.example.com",
            SenderRuleState {
                category_override: Some(MailCategory::personal()),
                ..Default::default()
            },
        )
        .unwrap();
    f.db.execute(
        "UPDATE messages SET rule_category = 'personal' WHERE uid = 2",
        [],
    )
    .unwrap();

    let step = f.service.category_backfill_step().unwrap();
    assert_eq!(step.updated, 2);
    assert!(!step.finished);
    assert!(f.service.category_backfill_step().unwrap().finished);

    // The stored detection is upgraded for future rules, but the matches and
    // the sender's own override still take precedence in every view.
    let stored = |uid: u32| -> String {
        f.db.query_row(
            "SELECT detected_category FROM messages WHERE uid = ?1",
            [uid],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(stored(1), "notifications");
    assert_eq!(stored(2), "notifications");
    let category_of = |address: &str| {
        f.service
            .list_emails(&inbox_query())
            .unwrap()
            .items
            .into_iter()
            .find(|item| item.from.address == address)
            .unwrap()
            .category
    };
    assert_eq!(
        category_of("contact@message.example.com"),
        MailCategory::personal()
    );
    assert_eq!(
        category_of("quote@notify.example.com"),
        MailCategory::personal()
    );
}

#[tokio::test]
async fn category_backfill_announces_actual_changes() {
    use crate::events::{CoreEvent, MailChangeSource, MailStateChangeKind, MailStateChanged};
    use std::sync::Mutex;

    let mut f = setup();
    put(
        &mut f,
        &[
            rec(
                1,
                Some("服务号"),
                "contact@message.example.com",
                "Monthly statement notice",
                "2026-10-18T12:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            ),
            rec(
                2,
                Some("Alice"),
                "alice@example.com",
                "Lunch tomorrow?",
                "2026-10-18T11:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            ),
        ],
    );
    let recorded: Arc<Mutex<Vec<MailStateChanged>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&recorded);
    let events: crate::events::Events = Arc::new(move |event: &CoreEvent| {
        if let CoreEvent::MailStateChanged(change) = event {
            sink.lock().unwrap().push(change.clone());
        }
    });
    let Fixture {
        service,
        db,
        account,
        ..
    } = f;
    let service = Arc::new(Mutex::new(service));
    let task = crate::accounts::messages::spawn_category_backfill(
        &service,
        &tokio::runtime::Handle::current(),
        &events,
    );
    let mut waited = 0;
    while recorded.lock().unwrap().is_empty() && waited < 200 {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        waited += 1;
    }
    task.abort();
    let changes = recorded.lock().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].changed_count, 1);
    assert_eq!(changes[0].account_ids, vec![account.id.clone()]);
    assert!(changes[0].email_ids.is_empty());
    assert_eq!(changes[0].source, MailChangeSource::User);
    assert_eq!(changes[0].kind, MailStateChangeKind::SenderRule);
    assert!(changes[0].undo_token.is_none());
    assert_eq!(
        db.query_row(
            "SELECT detected_category FROM messages WHERE uid = 1",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "notifications"
    );
}

#[test]
fn category_backfill_version_bump_restarts_a_finished_pass() {
    let mut f = setup();
    put(
        &mut f,
        &[rec(
            1,
            Some("服务号"),
            "contact@message.example.com",
            "Monthly statement notice",
            "2026-10-18T12:00:00.000Z",
            false,
            MailCategory::personal(),
            false,
        )],
    );
    f.db.execute(
        "UPDATE category_backfill_state SET version = 0, done = 1, cursor = 'row-999' WHERE id = 1",
        [],
    )
    .unwrap();
    let Fixture {
        service,
        db,
        directory,
        secrets,
        ..
    } = f;
    drop(db);
    drop(service);
    let mut service = AccountService::open(directory.path(), secrets).unwrap();
    let step = service.category_backfill_step().unwrap();
    assert_eq!(step.updated, 1);
    assert!(service.category_backfill_step().unwrap().finished);
    let restored: (i64, i64, String) = {
        let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
        db.query_row(
            "SELECT version, done, cursor FROM category_backfill_state WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    };
    assert_eq!(restored.0, crate::storage::category_backfill::VERSION);
    assert_eq!(restored.1, 1);
    assert!(!restored.2.is_empty());
}

#[test]
fn category_backfill_protects_replies_with_in_reply_to() {
    let mut f = setup();
    let reply_rec = |uid: u32, address: &str, in_reply_to: Option<&str>| MessageRecord {
        in_reply_to: in_reply_to.map(str::to_owned),
        ..rec(
            uid,
            Some("服务号"),
            address,
            "Monthly statement notice",
            "2026-10-18T12:00:00.000Z",
            false,
            MailCategory::personal(),
            false,
        )
    };
    put(
        &mut f,
        &[
            reply_rec(
                1,
                "contact@message.example.com",
                Some("<orig-1@example.com>"),
            ),
            reply_rec(2, "contact@message.example.com", None),
            reply_rec(3, "contact@message.example.com", Some("   \t\n  ")),
            reply_rec(4, "contact@message.example.com", Some("")),
            reply_rec(5, "editor@news.example.com", Some("orig-2@example.com")),
            reply_rec(6, "editor@news.example.com", None),
            reply_rec(7, "editor@news.example.com", Some("  ")),
            reply_rec(
                8,
                "noreply@message.example.com",
                Some("<orig-3@example.com>"),
            ),
        ],
    );

    let first = f.service.category_backfill_step().unwrap();
    assert!(!first.finished);
    assert_eq!(first.updated, 6);
    assert_eq!(first.account_ids, vec![f.account.id.clone()]);
    let second = f.service.category_backfill_step().unwrap();
    assert!(second.finished);
    assert_eq!(second.updated, 0);

    let category = |uid: u32| -> String {
        f.db.query_row(
            "SELECT detected_category FROM messages WHERE uid = ?1",
            [uid],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(category(1), "personal");
    assert_eq!(category(2), "notifications");
    assert_eq!(category(3), "notifications");
    assert_eq!(category(4), "notifications");
    assert_eq!(category(5), "personal");
    assert_eq!(category(6), "newsletters");
    assert_eq!(category(7), "newsletters");
    assert_eq!(category(8), "notifications");
}

#[tokio::test]
async fn category_backfill_flushes_committed_events_before_error_exit() {
    use crate::events::{CoreEvent, MailChangeSource, MailStateChangeKind, MailStateChanged};
    use std::sync::Mutex;
    use std::time::Duration;

    let mut f = setup();
    let records: Vec<_> = (1..=405u32)
        .map(|uid| {
            rec(
                uid,
                Some("服务号"),
                "contact@message.example.com",
                "Monthly statement notice",
                "2026-10-18T12:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            )
        })
        .collect();
    put(&mut f, &records);
    f.db.execute("UPDATE messages SET id = printf('row-%03d', uid)", [])
        .unwrap();
    // Persistent trigger (not TEMP) so it fires on AccountService's connection
    // when the third batch attempts to advance past row-400.
    f.db.execute_batch(
        "CREATE TRIGGER fail_third_category_backfill_batch
         BEFORE UPDATE OF cursor ON category_backfill_state
         WHEN OLD.cursor = 'row-400'
         BEGIN
             SELECT RAISE(ABORT, 'simulated batch failure');
         END;",
    )
    .unwrap();

    let recorded: Arc<Mutex<Vec<MailStateChanged>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&recorded);
    let events: crate::events::Events = Arc::new(move |event: &CoreEvent| {
        if let CoreEvent::MailStateChanged(change) = event {
            sink.lock().unwrap().push(change.clone());
        }
    });
    let Fixture {
        service,
        db,
        account,
        ..
    } = f;
    let service = Arc::new(Mutex::new(service));
    let task = crate::accounts::messages::spawn_category_backfill_with(
        &service,
        &tokio::runtime::Handle::current(),
        &events,
        Duration::from_millis(1),
        Duration::from_secs(60),
    );
    let mut waited = 0;
    while !task.is_finished() && waited < 500 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        waited += 1;
    }
    assert!(task.is_finished());

    let changes = recorded.lock().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].changed_count, 400);
    assert_eq!(changes[0].account_ids, vec![account.id.clone()]);
    assert!(changes[0].email_ids.is_empty());
    assert_eq!(changes[0].source, MailChangeSource::User);
    assert_eq!(changes[0].kind, MailStateChangeKind::SenderRule);
    assert!(changes[0].undo_token.is_none());

    let (notifications, personal): (i64, i64) = db
        .query_row(
            "SELECT SUM(detected_category = 'notifications'), SUM(detected_category = 'personal')
             FROM messages",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(notifications, 400);
    assert_eq!(personal, 5);
    let (cursor, done): (String, i64) = db
        .query_row(
            "SELECT cursor, done FROM category_backfill_state WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(cursor, "row-400");
    assert_eq!(done, 0);
}

#[test]
fn custom_category_crud_precedence_folding_mute_and_safe_delete() {
    use crate::mail::{
        CategoryAutoRule, CategoryIcon, CreateMailCategoryRequest, RestoreEmailsCategoryRequest,
        SetEmailsCategoryRequest, UpdateMailCategoryRequest,
    };

    let mut f = setup();
    put(
        &mut f,
        &[
            rec(
                1,
                Some("Prof"),
                "prof@univ.edu",
                "Paper review invitation",
                "2026-10-18T12:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            ),
            rec(
                2,
                Some("Billing"),
                "billing@cloud.example",
                "Monthly invoice #42",
                "2026-10-18T11:00:00.000Z",
                false,
                MailCategory::notifications(),
                false,
            ),
            rec(
                3,
                Some("Alice"),
                "alice@example.com",
                "Lunch plans",
                "2026-10-18T10:00:00.000Z",
                false,
                MailCategory::personal(),
                false,
            ),
        ],
    );
    let m1 = id_by_uid(&f, 1);
    let m2 = id_by_uid(&f, 2);
    let m3 = id_by_uid(&f, 3);

    // 1. Create custom category with auto-rule & retroactive application.
    let research = f
        .service
        .create_mail_category(&CreateMailCategoryRequest {
            name: "学术".into(),
            icon: CategoryIcon::Academic,
            color: "#7c3aed".into(),
            fold_in_focused: Some(true),
            mute_notifications: Some(true),
            auto_rule: Some(CategoryAutoRule {
                senders_and_domains: vec!["@univ.edu".into()],
                subject_keywords: vec![],
                account_ids: vec![],
            }),
            apply_to_existing: Some(true),
        })
        .unwrap();
    assert!(!research.is_builtin);
    assert_eq!(research.inbox_unread_count, 1);
    assert_eq!(research.inbox_total_count, 1);

    // Duplicate name rejected with Conflict; invalid color & built-in deletion rejected.
    assert!(
        f.service
            .create_mail_category(&CreateMailCategoryRequest {
                name: " 学术 ".into(),
                icon: CategoryIcon::Academic,
                color: "#7c3aed".into(),
                fold_in_focused: Some(true),
                mute_notifications: Some(false),
                auto_rule: None,
                apply_to_existing: Some(false),
            })
            .is_err()
    );
    assert!(
        f.service
            .create_mail_category(&CreateMailCategoryRequest {
                name: "BadColor".into(),
                icon: CategoryIcon::Folder,
                color: "not-a-color".into(),
                fold_in_focused: Some(true),
                mute_notifications: Some(false),
                auto_rule: None,
                apply_to_existing: Some(false),
            })
            .is_err()
    );
    assert!(f.service.delete_mail_category("personal").is_err());
    assert!(f.service.delete_mail_category("notifications").is_err());

    // Mute notification check follows effective category.
    let mut checks = crate::events::NotificationChecks::default();
    f.service
        .storage()
        .check_category_mutes([m1.as_str(), m3.as_str()].into_iter(), &mut checks);
    assert!(checks.suppressed.contains(&m1));
    assert!(!checks.suppressed.contains(&m3));
    assert!(checks.unverified.is_empty());

    // Dynamic Focused Inbox folds custom category with fold_in_focused = true.
    let focused_page = f.service.list_emails(&focused_query()).unwrap();
    assert!(
        focused_page
            .items
            .iter()
            .any(|row| row.category_group.as_ref().map(|g| &g.category) == Some(&research.id))
    );

    // Overview category_unreads includes the custom category alongside built-in notifications.
    let (legacy_counts, dynamic_unreads) = f
        .service
        .storage()
        .overview_category_unread(
            &crate::storage::messages::OverviewScope::default(),
            "2026-10-18T11:45:00.000Z",
        )
        .unwrap();
    assert_eq!(legacy_counts.notifications, 1);
    assert!(
        dynamic_unreads
            .iter()
            .any(|item| item.category == research.id && item.unread == 1)
    );

    // Toggling fold_in_focused = false keeps the custom category directly in main list.
    f.service
        .update_mail_category(&UpdateMailCategoryRequest {
            id: research.id.clone(),
            name: None,
            icon: None,
            color: None,
            enabled: None,
            fold_in_focused: Some(false),
            mute_notifications: None,
            auto_rule: None,
            apply_to_existing: Some(false),
        })
        .unwrap();
    let unfolded_page = f.service.list_emails(&focused_query()).unwrap();
    assert!(
        unfolded_page
            .items
            .iter()
            .any(|row| row.id == m1 && row.category_group.is_none())
    );
    assert!(
        !unfolded_page
            .items
            .iter()
            .any(|row| row.category_group.as_ref().map(|g| &g.category) == Some(&research.id))
    );

    // 2. Five-tier precedence: per-message override beats sender_rule, which beats auto-rule.
    f.service
        .set_sender_rule(
            "prof@univ.edu",
            SenderRuleState {
                is_priority: false,
                is_blocked: false,
                category_override: Some(MailCategory::newsletters()),
                show_in_main_list: false,
            },
        )
        .unwrap();
    let after_sender_rule = f
        .service
        .list_emails(&EmailListQuery {
            category: Some(MailCategory::newsletters()),
            ..inbox_query()
        })
        .unwrap();
    assert!(after_sender_rule.items.iter().any(|item| item.id == m1));

    // Manual per-message override wins over sender rule.
    let (override_outcome, _) = f
        .service
        .set_emails_category(&SetEmailsCategoryRequest {
            email_ids: vec![m1.clone()],
            category: Some(research.id.clone()),
        })
        .unwrap();
    assert_eq!(override_outcome.changed_count, 1);
    assert_eq!(override_outcome.previous_overrides.len(), 1);
    assert_eq!(override_outcome.previous_overrides[0].category, None);
    let after_manual = f
        .service
        .list_emails(&EmailListQuery {
            category: Some(research.id.clone()),
            ..inbox_query()
        })
        .unwrap();
    assert!(after_manual.items.iter().any(|item| item.id == m1));

    // Undo restores previous per-message override (None -> back to sender rule newsletters).
    f.service
        .restore_emails_category(&RestoreEmailsCategoryRequest {
            entries: override_outcome.previous_overrides,
        })
        .unwrap();
    let after_undo = f
        .service
        .list_emails(&EmailListQuery {
            category: Some(MailCategory::newsletters()),
            ..inbox_query()
        })
        .unwrap();
    assert!(after_undo.items.iter().any(|item| item.id == m1));

    // Reorder keeps personal pinned first.
    let reordered = f
        .service
        .reorder_mail_categories(&[
            research.id.clone(),
            MailCategory::newsletters(),
            MailCategory::notifications(),
        ])
        .unwrap();
    assert_eq!(reordered[0].id, MailCategory::personal());
    assert_eq!(reordered[1].id, research.id);

    // 3. Disabling a category falls back its messages to personal without deleting them.
    f.service
        .set_emails_category(&SetEmailsCategoryRequest {
            email_ids: vec![m2.clone()],
            category: Some(research.id.clone()),
        })
        .unwrap();
    f.service
        .update_mail_category(&UpdateMailCategoryRequest {
            id: research.id.clone(),
            name: None,
            icon: None,
            color: None,
            enabled: Some(false),
            fold_in_focused: None,
            mute_notifications: None,
            auto_rule: None,
            apply_to_existing: Some(false),
        })
        .unwrap();
    let disabled_check = f
        .service
        .list_emails(&EmailListQuery {
            category: Some(MailCategory::notifications()),
            ..inbox_query()
        })
        .unwrap();
    // m2's manual override pointed to disabled custom category, so it falls through to detected_category ('notifications').
    assert!(disabled_check.items.iter().any(|item| item.id == m2));

    // 4. Deleting custom category cleans overrides safely and never deletes messages.
    f.service.delete_mail_category(&research.id.0).unwrap();
    let remaining = f.service.list_emails(&inbox_query()).unwrap();
    assert_eq!(remaining.items.len(), 3);
    let categories_after = f
        .service
        .list_mail_categories(&crate::mail::ListMailCategoriesRequest::default())
        .unwrap();
    assert_eq!(categories_after.len(), 3);
}

#[test]
fn update_mail_category_json_null_clears_auto_rule_and_respects_sort_order() {
    use crate::mail::{
        CategoryAutoRule, CategoryIcon, CreateMailCategoryRequest, UpdateMailCategoryRequest,
    };

    let mut f = setup();
    put(
        &mut f,
        &[rec(
            1,
            Some("Prof"),
            "prof@univ.edu",
            "Urgent conference review",
            "2026-10-18T12:00:00.000Z",
            false,
            MailCategory::personal(),
            false,
        )],
    );
    let m1 = id_by_uid(&f, 1);

    // Higher-ranked category A (matches @univ.edu) and lower-ranked category B (matches "conference").
    let cat_a = f
        .service
        .create_mail_category(&CreateMailCategoryRequest {
            name: "学术".into(),
            icon: CategoryIcon::Academic,
            color: "#7c3aed".into(),
            fold_in_focused: Some(true),
            mute_notifications: Some(false),
            auto_rule: Some(CategoryAutoRule {
                senders_and_domains: vec!["@univ.edu".into()],
                subject_keywords: vec![],
                account_ids: vec![],
            }),
            apply_to_existing: Some(true),
        })
        .unwrap();
    let cat_b = f
        .service
        .create_mail_category(&CreateMailCategoryRequest {
            name: "会议".into(),
            icon: CategoryIcon::Calendar,
            color: "#0891b2".into(),
            fold_in_focused: Some(true),
            mute_notifications: Some(false),
            auto_rule: Some(CategoryAutoRule {
                senders_and_domains: vec![],
                subject_keywords: vec!["conference".into()],
                account_ids: vec![],
            }),
            apply_to_existing: Some(true),
        })
        .unwrap();

    // Even after creating/recomputing B (lower sort_order), higher-ranked A keeps m1.
    let in_a = f
        .service
        .list_emails(&EmailListQuery {
            category: Some(cat_a.id.clone()),
            ..inbox_query()
        })
        .unwrap();
    assert!(in_a.items.iter().any(|row| row.id == m1));

    // Reordering B above A immediately flips m1 to B.
    f.service
        .reorder_mail_categories(&[cat_b.id.clone(), cat_a.id.clone()])
        .unwrap();
    let in_b = f
        .service
        .list_emails(&EmailListQuery {
            category: Some(cat_b.id.clone()),
            ..inbox_query()
        })
        .unwrap();
    assert!(in_b.items.iter().any(|row| row.id == m1));

    // Clearing B's autoRule via JSON `null` must deserialize as Some(None), clear the rule,
    // and let m1 fall through to A automatically!
    let clear_req: UpdateMailCategoryRequest = serde_json::from_value(serde_json::json!({
        "id": cat_b.id.0,
        "autoRule": null,
        "applyToExisting": true
    }))
    .unwrap();
    assert_eq!(clear_req.auto_rule, Some(None));
    let updated_b = f.service.update_mail_category(&clear_req).unwrap();
    assert!(updated_b.auto_rule.is_none());

    let back_in_a = f
        .service
        .list_emails(&EmailListQuery {
            category: Some(cat_a.id.clone()),
            ..inbox_query()
        })
        .unwrap();
    assert!(back_in_a.items.iter().any(|row| row.id == m1));

    // Omitting autoRule in JSON deserializes as None (leaves existing auto_rule intact).
    let keep_req: UpdateMailCategoryRequest = serde_json::from_value(serde_json::json!({
        "id": cat_a.id.0,
        "color": "#2563eb"
    }))
    .unwrap();
    assert_eq!(keep_req.auto_rule, None);
    let updated_a = f.service.update_mail_category(&keep_req).unwrap();
    assert!(updated_a.auto_rule.is_some());
}

#[tokio::test]
async fn organization_repair_retries_after_rollback_and_bounds_persistent_failures() {
    use crate::diagnostics::DiagnosticEvent;
    use std::sync::Mutex;
    use std::time::Duration;
    for persistent in [false, true] {
        let mut f = setup();
        f.db.execute_batch(
            "UPDATE organization_repair SET table_index=1;
             CREATE TRIGGER interrupt_repair BEFORE DELETE ON organization_repair
             BEGIN SELECT RAISE(ABORT, 'test interruption'); END;",
        )
        .unwrap();
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        f.service.set_diagnostics(Some(Arc::new(move |event| {
            if let DiagnosticEvent::CategoryBackfillFailure { code, retrying } = event {
                send.send((code, retrying)).unwrap();
            }
        })));
        let service = Arc::new(Mutex::new(f.service));
        let task = crate::accounts::messages::spawn_background_maintenance(
            &service,
            Arc::new(|_: &crate::events::CoreEvent| {}),
            Arc::default(),
            &tokio::runtime::Handle::current(),
        );
        let progress = || {
            f.db.query_row("SELECT table_index FROM organization_repair", [], |row| {
                row.get::<_, i64>(0)
            })
            .optional()
            .unwrap()
        };
        tokio::time::timeout(Duration::from_secs(8), async {
            let mut failures = 0;
            loop {
                let (code, retrying) = receive.recv().await.unwrap();
                assert_eq!(code, crate::ErrorCode::StorageUnavailable);
                assert_eq!(progress(), Some(1));
                failures += 1;
                assert_eq!(retrying, failures <= 3);
                if !retrying {
                    assert!(persistent);
                    break;
                }
                if !persistent && failures == 1 {
                    f.db.execute_batch("DROP TRIGGER interrupt_repair").unwrap();
                    while progress().is_some() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    break;
                }
            }
            if persistent {
                // Exhausting this stage must still let subsequent maintenance run.
                while !f
                    .db
                    .query_row(
                        "SELECT legacy_fetching_swept FROM storage_perf_state",
                        [],
                        |r| r.get::<_, bool>(0),
                    )
                    .unwrap()
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert_eq!(progress(), Some(1));
            }
        })
        .await
        .unwrap();
        task.abort();
    }
}
