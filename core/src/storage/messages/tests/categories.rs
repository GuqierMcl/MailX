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
                MailCategory::Personal,
                false,
            ),
            rec(
                2,
                Some("GitHub"),
                "notifications@github.com",
                "PR #101 merged",
                "2026-10-18T11:30:00.000Z",
                false,
                MailCategory::Notifications,
                false,
            ),
            rec(
                3,
                Some("Linear"),
                "notifications@linear.app",
                "Issue updated",
                "2026-10-18T11:00:00.000Z",
                true,
                MailCategory::Notifications,
                false,
            ),
            rec(
                4,
                Some("Stripe"),
                "receipts@stripe.com",
                "Receipt #42",
                "2026-10-18T10:30:00.000Z",
                false,
                MailCategory::Notifications,
                false,
            ),
            rec(
                5,
                Some("Vercel"),
                "notifications@vercel.com",
                "Deploy succeeded",
                "2026-10-18T10:00:00.000Z",
                false,
                MailCategory::Notifications,
                false,
            ),
            rec(
                6,
                Some("Bob"),
                "bob@example.test",
                "Design review",
                "2026-10-18T09:30:00.000Z",
                true,
                MailCategory::Personal,
                false,
            ),
            rec(
                7,
                Some("Substack Weekly"),
                "weekly@substack.com",
                "Issue #10",
                "2026-10-18T09:00:00.000Z",
                true,
                MailCategory::Newsletters,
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
    assert_eq!(notif.category, MailCategory::Notifications);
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
    assert_eq!(news.category, MailCategory::Newsletters);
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
    assert_eq!(unread_notif.category, MailCategory::Notifications);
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
                MailCategory::Notifications,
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
                MailCategory::Notifications,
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
                MailCategory::Newsletters,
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
                MailCategory::Notifications,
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
                MailCategory::Notifications,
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
                MailCategory::Notifications,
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
                MailCategory::Newsletters,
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
                category_override: Some(MailCategory::Personal),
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
         SELECT account_id, mailbox_source_id, CASE WHEN COALESCE(message_id_header, '') <> '' THEN 'm:' || message_id_header ELSE 'i:' || id END, ?2, NULL, ?2, 0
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
                .filter(|g| g.category == MailCategory::Notifications)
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
                .filter(|g| g.category == MailCategory::Newsletters)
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
    let category_unread = f
        .service
        .overview_category_unread(&Default::default(), &code_since)
        .unwrap();
    assert_eq!(focused_unread.len(), 5);
    assert_eq!(category_unread.notifications, 1);
    assert_eq!(category_unread.newsletters, 1);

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
                MailCategory::Notifications,
                false,
            ),
            rec(
                2,
                Some("GitHub"),
                "notifications@github.com",
                "PR #2",
                "2026-10-18T10:00:00.000Z",
                true,
                MailCategory::Notifications,
                false,
            ),
            rec(
                3,
                Some("Linear"),
                "notifications@linear.app",
                "Issue #9",
                "2026-10-18T09:00:00.000Z",
                false,
                MailCategory::Notifications,
                false,
            ),
            rec(
                4,
                Some("Substack"),
                "news@substack.com",
                "Digest",
                "2026-10-18T08:00:00.000Z",
                false,
                MailCategory::Newsletters,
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
            category: Some(MailCategory::Notifications),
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
            category: Some(MailCategory::Notifications),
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
                category_override: Some(MailCategory::Notifications),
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
        Some(MailCategory::Notifications)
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
                category_override: Some(MailCategory::Notifications),
                show_in_main_list: true,
            },
        )
        .unwrap();
    assert_eq!(
        prev_before_block.category_override,
        Some(MailCategory::Notifications)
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
    assert_eq!(rule.detected_category, MailCategory::Newsletters);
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
                MailCategory::Personal,
                false,
            ),
            rec(
                2,
                Some("编辑"),
                "editor@news.example.com",
                "第 3 期",
                "2026-10-18T11:00:00.000Z",
                false,
                MailCategory::Personal,
                false,
            ),
            rec(
                3,
                Some("Alice"),
                "alice@example.com",
                "Lunch tomorrow?",
                "2026-10-18T10:00:00.000Z",
                false,
                MailCategory::Personal,
                false,
            ),
            rec(
                4,
                Some("GitHub"),
                "notifications@github.com",
                "PR #101 merged",
                "2026-10-18T09:00:00.000Z",
                false,
                MailCategory::Notifications,
                false,
            ),
            rec(
                5,
                Some("Weekly"),
                "alice@example.com",
                "Weekly notes",
                "2026-10-18T08:00:00.000Z",
                true,
                MailCategory::Newsletters,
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
    assert!(!f.service.category_backfill_step().unwrap());
    assert!(f.service.category_backfill_step().unwrap());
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
    assert!(f.service.category_backfill_step().unwrap());
}
