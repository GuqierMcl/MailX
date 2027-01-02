use chrono::{Duration, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use tempfile::TempDir;

use super::*;
use crate::mail::SubscriptionSenderTarget;

struct Fixture {
    _dir: TempDir,
    core: MailxCore,
    account_id: String,
    source_id: String,
    inbox_id: String,
    db: Connection,
}

fn fixture() -> Fixture {
    let dir = TempDir::new().unwrap();
    let raw = b"From: Newsletter <news@example.test>\r\n\
Subject: Digest\r\n\
List-Unsubscribe: <https://news.example.test/unsub?tok=secret>, <mailto:unsub@example.test>\r\n\
List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\
Content-Type: text/plain; charset=utf-8\r\n\r\nHello subscriber";
    let (core, ids) =
        MailxCore::body_test_fixture(dir.path(), tokio::runtime::Handle::current(), &[raw])
            .unwrap();
    let db = Connection::open(dir.path().join("mailx.sqlite3")).unwrap();
    let (account_id, source_id, inbox_id): (String, String, String) = db
        .query_row(
            "SELECT account_id, mailbox_source_id, folder_id FROM messages WHERE id = ?1",
            [&ids[0]],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    // Clear baseline fixture row so each test inserts exact scenarios cleanly.
    db.execute("DELETE FROM messages", []).unwrap();
    Fixture {
        _dir: dir,
        core,
        account_id,
        source_id,
        inbox_id,
        db,
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_msg(
    db: &Connection,
    account_id: &str,
    source_id: &str,
    folder_id: &str,
    uid: u32,
    from_addr: &str,
    from_name: &str,
    received_at: &str,
    list_unsub: Option<&str>,
    list_unsub_post: Option<i32>,
    is_read: bool,
) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO messages (
            id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
            subject, from_name, from_address, to_addresses, cc_addresses, reply_to_addresses,
            received_at, is_read, is_flagged, flags, has_attachment, remote_state,
            body_state, preview_state, list_unsubscribe, updated_at
        ) VALUES (
            ?1, ?2, ?3, ?4, 1, ?5,
            'Issue', ?6, ?7, '[]', '[]', '[]',
            ?8, ?9, 0, '[]', 0, 'present',
            'missing', 'missing', ?10, ?8
        )",
        params![
            id,
            account_id,
            source_id,
            folder_id,
            uid,
            from_name,
            from_addr,
            received_at,
            i32::from(is_read),
            list_unsub,
        ],
    )
    .unwrap();
    if let Some(val) = list_unsub_post {
        db.execute(
            "INSERT INTO message_unsubscribe_post (message_id, one_click) VALUES (?1, ?2)",
            params![id, val],
        )
        .unwrap();
    }
    id
}

#[tokio::test]
async fn aggregation_includes_unsubscribe_and_newsletter_override_and_excludes_own_and_local() {
    let f = fixture();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let own_email: String =
        f.db.query_row(
            "SELECT email_address FROM accounts WHERE id = ?1",
            [&f.account_id],
            |r| r.get(0),
        )
        .unwrap();

    // 1. Sender with valid List-Unsubscribe + One-Click.
    insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        1,
        "oneclick@news.example.test",
        "OneClick Digest",
        &now,
        Some("<https://news.example.test/leave?tok=1>"),
        Some(1),
        false,
    );
    // 2. Sender without List-Unsubscribe, overridden to `newsletters`.
    insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        2,
        "manual@digest.example.test",
        "Manual Digest",
        &now,
        None,
        None,
        true,
    );
    f.db.execute(
        "INSERT INTO sender_rules (address, is_priority, is_blocked, category_override, updated_at)
         VALUES ('manual@digest.example.test', 0, 0, 'newsletters', ?1)",
        [&now],
    )
    .unwrap();
    // 3. Own sender with List-Unsubscribe must be excluded.
    insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        3,
        &own_email,
        "Me",
        &now,
        Some("<https://me.example.test/leave>"),
        Some(1),
        true,
    );
    // 4. Local-only message must be excluded.
    let local_id = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        4,
        "local@archive.example.test",
        "Local Archive",
        &now,
        Some("<https://local.example.test/leave>"),
        Some(1),
        true,
    );
    f.db.execute(
        "UPDATE messages SET sync_link_state = 'local_only' WHERE id = ?1",
        [&local_id],
    )
    .unwrap();

    let list = f
        .core
        .list_subscriptions(ListSubscriptionsRequest::default())
        .unwrap();
    let addrs: Vec<&str> = list.iter().map(|s| s.sender_address.as_str()).collect();
    assert!(addrs.contains(&"oneclick@news.example.test"), "{addrs:?}");
    assert!(addrs.contains(&"manual@digest.example.test"), "{addrs:?}");
    assert!(!addrs.contains(&own_email.to_ascii_lowercase().as_str()));
    assert!(!addrs.contains(&"local@archive.example.test"));

    let oc = list
        .iter()
        .find(|s| s.sender_address == "oneclick@news.example.test")
        .unwrap();
    assert!(oc.capabilities.one_click);
    assert_eq!(oc.unread_count, 1);
    assert_eq!(oc.state, SubscriptionState::Active);
}

#[tokio::test]
async fn resume_detection_respects_48h_grace_period() {
    let f = fixture();
    let unsub_time = Utc::now() - Duration::hours(72);
    let within_48h =
        (unsub_time + Duration::hours(24)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let after_48h = (unsub_time + Duration::hours(50)).to_rfc3339_opts(SecondsFormat::Millis, true);

    insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        10,
        "grace@example.test",
        "Grace",
        &within_48h,
        Some("<https://grace.example.test/u>"),
        Some(0),
        false,
    );
    insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        11,
        "stubborn@example.test",
        "Stubborn",
        &after_48h,
        Some("<https://stubborn.example.test/u>"),
        Some(0),
        false,
    );

    f.core
        .accounts()
        .unwrap()
        .storage_mut()
        .set_subscription_state(
            &f.account_id,
            "grace@example.test",
            SubscriptionState::Unsubscribed,
            Some(UnsubscribeMethod::OneClickPost),
            unsub_time,
        )
        .unwrap();
    f.core
        .accounts()
        .unwrap()
        .storage_mut()
        .set_subscription_state(
            &f.account_id,
            "stubborn@example.test",
            SubscriptionState::Unsubscribed,
            Some(UnsubscribeMethod::OneClickPost),
            unsub_time,
        )
        .unwrap();

    let list = f
        .core
        .list_subscriptions(ListSubscriptionsRequest::default())
        .unwrap();
    let grace = list
        .iter()
        .find(|s| s.sender_address == "grace@example.test")
        .unwrap();
    let stubborn = list
        .iter()
        .find(|s| s.sender_address == "stubborn@example.test")
        .unwrap();
    assert!(!grace.resumed_after_unsubscribe);
    assert!(stubborn.resumed_after_unsubscribe);
}

#[tokio::test]
async fn bulk_archive_and_trash_handle_over_500_messages_with_undo_and_skipped_no_trash() {
    let f = fixture();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let total = 1_205u32;
    let tx = f.db.unchecked_transaction().unwrap();
    for uid in 1..=total {
        let id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO messages (
                id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                subject, from_name, from_address, to_addresses, cc_addresses, reply_to_addresses,
                received_at, is_read, is_flagged, flags, has_attachment, remote_state,
                body_state, preview_state, list_unsubscribe, updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, 1, ?5,
                'Bulk', 'Bulk News', 'bulk@example.test', '[]', '[]', '[]',
                ?6, 0, 0, '[]', 0, 'present',
                'missing', 'missing', '<https://bulk.example.test/u>', ?6
            )",
            params![id, f.account_id, f.source_id, f.inbox_id, uid, now],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO message_unsubscribe_post (message_id, one_click) VALUES (?1, 1)",
            [&id],
        )
        .unwrap();
    }
    tx.commit().unwrap();

    let targets = vec![SubscriptionSenderTarget {
        account_id: f.account_id.clone(),
        sender_address: "bulk@example.test".into(),
    }];

    // 1. Uncapped >1200 archive across 3 bounded 500-row transactions + single-token undo.
    let archived = f
        .core
        .cleanup_subscriptions(CleanupSubscriptionsRequest {
            targets: targets.clone(),
            action: SubscriptionCleanupAction::Archive,
        })
        .unwrap();
    assert_eq!(archived.changed_count, total);
    let token = archived.archive_undo_token.expect("undo token");
    f.core.undo_archive(&token).unwrap();

    // 2. Ensure a selectable remote Trash folder exists, then test uncapped >1200 trash + single batch undo.
    let trash_exists: bool = f
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM folders WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'trash' AND origin = 'remote' AND selectable = 1)",
            params![f.account_id, f.source_id],
            |r| r.get(0),
        )
        .unwrap();
    if !trash_exists {
        f.db.execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, name, role, origin, selectable, attributes, unread_count, total_count, synced_at)
             VALUES (?1, ?2, ?3, 'Trash', 'Trash', 'trash', 'remote', 1, '[]', 0, 0, ?4)",
            params![uuid::Uuid::new_v4().to_string(), f.account_id, f.source_id, now],
        )
        .unwrap();
    }
    let trashed = f
        .core
        .cleanup_subscriptions(CleanupSubscriptionsRequest {
            targets: targets.clone(),
            action: SubscriptionCleanupAction::Trash,
        })
        .unwrap();
    assert_eq!(trashed.changed_count, total);
    assert_eq!(trashed.skipped_no_trash_count, 0);
    let batch_id = trashed.deletion.expect("deletion receipt").batch_id;
    f.core.undo_delete(&batch_id).unwrap();

    // 3. When no selectable Trash folder exists, rows are skipped instead of permanently expunged.
    f.db.execute(
        "UPDATE folders SET selectable = 0 WHERE account_id = ?1 AND role = 'trash'",
        [&f.account_id],
    )
    .unwrap();
    let skipped = f
        .core
        .cleanup_subscriptions(CleanupSubscriptionsRequest {
            targets,
            action: SubscriptionCleanupAction::Trash,
        })
        .unwrap();
    assert_eq!(skipped.changed_count, 0);
    assert_eq!(skipped.skipped_no_trash_count, total);
    assert!(skipped.deletion.is_none());
}

#[tokio::test]
async fn gmail_overlapping_labels_and_virtual_mirrors_deduplicate_counts_and_prefer_inbox() {
    let f = fixture();
    let now = Utc::now();
    let earlier = (now - Duration::minutes(5)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let later = now.to_rfc3339_opts(SecondsFormat::Millis, true);

    let all_mail_id = uuid::Uuid::new_v4().to_string();
    let important_id = uuid::Uuid::new_v4().to_string();
    f.db.execute(
        "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, name, role, origin, selectable, attributes, unread_count, total_count, synced_at)
         VALUES (?1, ?2, ?3, '[Gmail]/All Mail', 'All Mail', 'other', 'remote', 1, '[\"\\\\All\"]', 0, 1, ?4)",
        params![all_mail_id, f.account_id, f.source_id, later],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, name, role, origin, selectable, attributes, unread_count, total_count, synced_at)
         VALUES (?1, ?2, ?3, '[Gmail]/Important', 'Important', 'other', 'remote', 1, '[\"\\\\Important\"]', 0, 1, ?4)",
        params![important_id, f.account_id, f.source_id, later],
    )
    .unwrap();

    // All Mail copy arrives first in DESC scan order (unread), Inbox copy is slightly older (read),
    // and virtual mirror Important copy shares the same gmail_message_id.
    let all_mail_msg = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &all_mail_id,
        200,
        "gmail@news.example.test",
        "Gmail Digest",
        &later,
        Some("<https://gmail.news.example.test/u>"),
        Some(1),
        false,
    );
    let inbox_msg = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        100,
        "gmail@news.example.test",
        "Gmail Digest",
        &earlier,
        Some("<https://gmail.news.example.test/u>"),
        Some(1),
        true,
    );
    let important_msg = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &important_id,
        300,
        "gmail@news.example.test",
        "Gmail Digest",
        &later,
        Some("<https://gmail.news.example.test/u>"),
        Some(1),
        false,
    );
    // An unrelated message appearing only in the virtual mirror folder must be excluded completely.
    insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &important_id,
        301,
        "mirroronly@news.example.test",
        "Mirror Only",
        &later,
        Some("<https://mirror.news.example.test/u>"),
        Some(1),
        false,
    );
    for (mid, gid) in [
        (&all_mail_msg, "gm-42"),
        (&inbox_msg, "gm-42"),
        (&important_msg, "gm-42"),
    ] {
        f.db.execute(
            "INSERT INTO message_provider_identities (message_id, account_id, mailbox_source_id, kind, value, conflicted)
             VALUES (?1, ?2, ?3, 'gmail_message_id', ?4, 0)",
            params![mid, f.account_id, f.source_id, gid],
        )
        .unwrap();
    }

    let list = f
        .core
        .list_subscriptions(ListSubscriptionsRequest::default())
        .unwrap();
    assert!(
        !list
            .iter()
            .any(|s| s.sender_address == "mirroronly@news.example.test")
    );
    let gmail = list
        .iter()
        .find(|s| s.sender_address == "gmail@news.example.test")
        .unwrap();
    assert_eq!(gmail.total_count, 1);
    assert_eq!(gmail.recent_30d_count, 1);
    assert_eq!(gmail.unread_count, 1);
    assert_eq!(gmail.sample_email_id.as_deref(), Some(inbox_msg.as_str()));
}

#[test]
fn diagnostic_event_redacts_urls_tokens_domains_and_senders() {
    let event = DiagnosticEvent::UnsubscribeOneClick {
        outcome: UnsubscribeDiagnosticOutcome::HttpStatus,
        http_status: Some(403),
    };
    let json = serde_json::to_string(&event).unwrap();
    assert_eq!(
        json,
        r#"{"event":"unsubscribe_one_click","outcome":"http_status","http_status":403}"#
    );
    assert!(!json.contains("http://"));
    assert!(!json.contains("https://"));
    assert!(!json.contains("token"));
    assert!(!json.contains('@'));
}

#[tokio::test]
async fn zero_network_blob_backfill_populates_list_unsubscribe_post() {
    let f = fixture();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let raw_yes = b"From: A <a@example.test>\r\n\
Subject: Yes\r\n\
List-Unsubscribe: <https://a.example.test/leave?t=1>\r\n\
List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\r\nbody";
    let raw_no = b"From: B <b@example.test>\r\n\
Subject: No\r\n\
List-Unsubscribe: <https://b.example.test/leave?t=2>\r\n\r\nbody";

    let svc = f.core.accounts().unwrap();
    let blob_yes = svc.storage().blobs.put(raw_yes).unwrap();
    let blob_no = svc.storage().blobs.put(raw_no).unwrap();
    drop(svc);
    let id_yes = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        20,
        "a@example.test",
        "A",
        &now,
        Some("<https://a.example.test/leave?t=1>"),
        None,
        false,
    );
    let id_no = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        21,
        "b@example.test",
        "B",
        &now,
        Some("<https://b.example.test/leave?t=2>"),
        None,
        false,
    );
    for (id, blob) in [(&id_yes, &blob_yes), (&id_no, &blob_no)] {
        f.db.execute(
            "UPDATE messages SET body_state = 'ready' WHERE id = ?1",
            [id],
        )
        .unwrap();
        f.db.execute(
            "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, plain_text, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
             VALUES (?1, ?2, ?3, 'body', 1, '[]', 0, 0, ?4)",
            params![id, blob.sha256, blob.size as i64, now],
        )
        .unwrap();
    }
    f.db.execute(
        "UPDATE storage_perf_state SET unsubscribe_post_backfill_done = 0, unsubscribe_post_cursor_id = '' WHERE id = 1",
        [],
    )
    .unwrap();

    // Run until backfill reports complete.
    for _ in 0..10 {
        if crate::accounts::AccountService::unsubscribe_post_backfill_step(
            &f.core.service,
            16,
            std::time::Duration::from_millis(50),
        )
        .unwrap()
        {
            break;
        }
    }
    let post_of = |id: &str| -> Option<i32> {
        f.db.query_row(
            "SELECT one_click FROM message_unsubscribe_post WHERE message_id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(post_of(&id_yes), Some(1));
    assert_eq!(post_of(&id_no), Some(0));
}

#[tokio::test]
async fn trash_cleanup_refreshes_due_at_after_chunking_for_full_undo_window() {
    let f = fixture();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let total = 1_100u32;
    let tx = f.db.unchecked_transaction().unwrap();
    for uid in 1..=total {
        let id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO messages (
                id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                subject, from_name, from_address, to_addresses, cc_addresses, reply_to_addresses,
                received_at, is_read, is_flagged, flags, has_attachment, remote_state,
                body_state, preview_state, list_unsubscribe, updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, 1, ?5,
                'Issue', 'Refresh News', 'refresh@example.test', '[]', '[]', '[]',
                ?6, 0, 0, '[]', 0, 'present',
                'missing', 'missing', '<https://refresh.example.test/u>', ?6
            )",
            params![id, f.account_id, f.source_id, f.inbox_id, uid, now],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    let trash_exists: bool = f
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM folders WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = 'trash' AND origin = 'remote' AND selectable = 1)",
            params![f.account_id, f.source_id],
            |r| r.get(0),
        )
        .unwrap();
    if !trash_exists {
        f.db.execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, name, role, origin, selectable, attributes, unread_count, total_count, synced_at)
             VALUES (?1, ?2, ?3, 'Trash', 'Trash', 'trash', 'remote', 1, '[]', 0, 0, ?4)",
            params![uuid::Uuid::new_v4().to_string(), f.account_id, f.source_id, now],
        )
        .unwrap();
    }

    let before_call = Utc::now();
    let outcome = f
        .core
        .cleanup_subscriptions(CleanupSubscriptionsRequest {
            targets: vec![SubscriptionSenderTarget {
                account_id: f.account_id.clone(),
                sender_address: "refresh@example.test".into(),
            }],
            action: SubscriptionCleanupAction::Trash,
        })
        .unwrap();
    assert_eq!(outcome.changed_count, total);
    let deletion = outcome.deletion.expect("deletion receipt");
    let undo_until = chrono::DateTime::parse_from_rfc3339(&deletion.undo_until)
        .unwrap()
        .with_timezone(&Utc);
    assert!(
        undo_until >= before_call + DELETE_UNDO_WINDOW,
        "expected refreshed undo_until ({undo_until}) >= before_call + window ({})",
        before_call + DELETE_UNDO_WINDOW
    );
    let stored_due: String =
        f.db.query_row(
            "SELECT MIN(due_at) FROM message_deletions WHERE batch_id = ?1",
            [&deletion.batch_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored_due, deletion.undo_until);
    let max_due: String =
        f.db.query_row(
            "SELECT MAX(due_at) FROM message_deletions WHERE batch_id = ?1",
            [&deletion.batch_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(max_due, deletion.undo_until);
}

#[tokio::test]
async fn resolve_one_click_by_id_rejects_junk_and_trash_folders() {
    let f = fixture();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let junk_id = uuid::Uuid::new_v4().to_string();
    let trash_id = uuid::Uuid::new_v4().to_string();
    for (fid, name, role) in [(&junk_id, "Junk", "junk"), (&trash_id, "Trash", "trash")] {
        let exists: bool = f
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM folders WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = ?3)",
                params![f.account_id, f.source_id, role],
                |r| r.get(0),
            )
            .unwrap();
        if exists {
            f.db.execute(
                "DELETE FROM folders WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = ?3",
                params![f.account_id, f.source_id, role],
            )
            .unwrap();
        }
        f.db.execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, name, role, origin, selectable, attributes, unread_count, total_count, synced_at)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5, 'remote', 1, '[]', 0, 1, ?6)",
            params![fid, f.account_id, f.source_id, name, role, now],
        )
        .unwrap();
    }
    let junk_msg = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &junk_id,
        501,
        "spam@bad.example.test",
        "Spam",
        &now,
        Some("<https://bad.example.test/leave>"),
        Some(1),
        false,
    );
    let trash_msg = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &trash_id,
        502,
        "spam@bad.example.test",
        "Spam",
        &now,
        Some("<https://bad.example.test/leave>"),
        Some(1),
        false,
    );

    for eid in [junk_msg, trash_msg] {
        let outcome = f
            .core
            .unsubscribe_one_click(OneClickUnsubscribeRequest {
                account_id: f.account_id.clone(),
                sender_address: "spam@bad.example.test".into(),
                email_id: Some(eid),
            })
            .await
            .unwrap();
        assert_eq!(outcome.status, OneClickUnsubscribeStatus::Failed);
        assert_eq!(outcome.failure, Some(UnsubscribeFailureKind::NotSupported));
    }
}

#[tokio::test]
async fn unsubscribe_post_writes_guard_against_deleted_or_invalidated_messages() {
    let f = fixture();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let live_id = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        601,
        "live@example.test",
        "Live",
        &now,
        Some("<https://live.example.test/u>"),
        None,
        false,
    );
    let pending_id = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        602,
        "pending@example.test",
        "Pending",
        &now,
        Some("<https://pending.example.test/u>"),
        None,
        false,
    );
    f.db.execute(
        "INSERT INTO message_content_pending (message_id, rebound) VALUES (?1, 0)",
        [&pending_id],
    )
    .unwrap();
    let missing_id = uuid::Uuid::new_v4().to_string();

    // Backfill commit must succeed cleanly without FK error and write only the live valid message.
    f.core
        .accounts()
        .unwrap()
        .storage_mut()
        .commit_unsubscribe_post_backfill(
            &[
                (missing_id.clone(), true),
                (pending_id.clone(), true),
                (live_id.clone(), true),
            ],
            "cursor-end",
            true,
        )
        .unwrap();

    // Repair path must apply symmetric guards on both `messages.list_unsubscribe` and `message_unsubscribe_post`.
    let repair_ready_id = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        603,
        "ready@example.test",
        "Ready",
        &now,
        None,
        None,
        false,
    );
    let repair_missing_body_id = insert_msg(
        &f.db,
        &f.account_id,
        &f.source_id,
        &f.inbox_id,
        604,
        "nobody@example.test",
        "NoBody",
        &now,
        None,
        None,
        false,
    );
    f.db.execute(
        "UPDATE messages SET body_state = 'ready', list_unsubscribe = NULL WHERE id IN (?1, ?2)",
        params![pending_id, repair_ready_id],
    )
    .unwrap();
    f.core
        .accounts()
        .unwrap()
        .storage_mut()
        .apply_one_click_repairs(&[
            crate::storage::subscriptions::OneClickHeaderRepair {
                message_id: missing_id.clone(),
                list_unsubscribe: "<https://gone.example.test/u>".into(),
                one_click: true,
            },
            crate::storage::subscriptions::OneClickHeaderRepair {
                message_id: pending_id.clone(),
                list_unsubscribe: "<https://pending.example.test/u>".into(),
                one_click: true,
            },
            crate::storage::subscriptions::OneClickHeaderRepair {
                message_id: repair_missing_body_id.clone(),
                list_unsubscribe: "<https://nobody.example.test/u>".into(),
                one_click: true,
            },
            crate::storage::subscriptions::OneClickHeaderRepair {
                message_id: repair_ready_id.clone(),
                list_unsubscribe: "<https://ready.example.test/u>".into(),
                one_click: true,
            },
        ]);

    let post_of = |id: &str| -> Option<i32> {
        f.db.query_row(
            "SELECT one_click FROM message_unsubscribe_post WHERE message_id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
    };
    let header_of = |id: &str| -> Option<String> {
        f.db.query_row(
            "SELECT list_unsubscribe FROM messages WHERE id = ?1",
            [id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .unwrap()
        .flatten()
    };
    assert_eq!(post_of(&missing_id), None);
    assert_eq!(post_of(&pending_id), None);
    assert_eq!(post_of(&live_id), Some(1));
    assert_eq!(post_of(&repair_ready_id), Some(1));
    assert_eq!(header_of(&pending_id), None);
    assert_eq!(header_of(&repair_missing_body_id), None);
    assert_eq!(
        header_of(&repair_ready_id).as_deref(),
        Some("<https://ready.example.test/u>")
    );
}

#[tokio::test]
async fn server_archive_mode_cleanup_chunks_refreshes_due_at_and_undoes() {
    let f = fixture();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let archive_id = uuid::Uuid::new_v4().to_string();
    f.db.execute(
        "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, name, role, origin, selectable, attributes, unread_count, total_count, synced_at)
         VALUES (?1, ?2, ?3, 'Archive', 'Archive', 'archive', 'remote', 1, '[\"\\\\Archive\"]', 0, 0, ?4)",
        params![archive_id, f.account_id, f.source_id, now],
    )
    .unwrap();
    f.core.set_archive_policy(
        crate::ArchiveMode::Server,
        std::collections::BTreeMap::new(),
    );

    let total = 1_050u32;
    let tx = f.db.unchecked_transaction().unwrap();
    for uid in 1..=total {
        let id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO messages (
                id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                subject, from_name, from_address, to_addresses, cc_addresses, reply_to_addresses,
                received_at, is_read, is_flagged, flags, has_attachment, remote_state,
                body_state, preview_state, list_unsubscribe, updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, 1, ?5,
                'Issue', 'Server Arch', 'srvarch@example.test', '[]', '[]', '[]',
                ?6, 0, 0, '[]', 0, 'present',
                'missing', 'missing', '<https://srvarch.example.test/u>', ?6
            )",
            params![id, f.account_id, f.source_id, f.inbox_id, uid, now],
        )
        .unwrap();
    }
    tx.commit().unwrap();

    let before_call = Utc::now();
    let outcome = f
        .core
        .cleanup_subscriptions(CleanupSubscriptionsRequest {
            targets: vec![SubscriptionSenderTarget {
                account_id: f.account_id.clone(),
                sender_address: "srvarch@example.test".into(),
            }],
            action: SubscriptionCleanupAction::Archive,
        })
        .unwrap();
    assert_eq!(outcome.changed_count, total);
    let token = outcome
        .archive_undo_token
        .expect("undo token for server moves");

    let queued: u32 =
        f.db.query_row(
            "SELECT COUNT(*) FROM message_moves WHERE account_id = ?1 AND target_folder_id = ?2",
            params![f.account_id, archive_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(queued, total);

    let batch_count: u32 =
        f.db.query_row(
            "SELECT COUNT(DISTINCT batch_id) FROM message_moves WHERE account_id = ?1",
            [&f.account_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(batch_count >= 3, "expected >=3 chunked move batches");

    let min_due: String =
        f.db.query_row(
            "SELECT MIN(due_at) FROM message_moves WHERE account_id = ?1",
            [&f.account_id],
            |r| r.get(0),
        )
        .unwrap();
    let max_due: String =
        f.db.query_row(
            "SELECT MAX(due_at) FROM message_moves WHERE account_id = ?1",
            [&f.account_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(min_due, max_due);
    let due_dt = chrono::DateTime::parse_from_rfc3339(&min_due)
        .unwrap()
        .with_timezone(&Utc);
    assert!(
        due_dt >= before_call + DELETE_UNDO_WINDOW
            && due_dt < before_call + chrono::Duration::seconds(30),
        "expected refreshed server-archive due_at near DELETE_UNDO_WINDOW, got {due_dt}"
    );

    let local_archives: u32 =
        f.db.query_row(
            "SELECT COUNT(*) FROM message_archives WHERE account_id = ?1",
            [&f.account_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(local_archives, 0);

    // Undo must cancel all chunked move batches cleanly.
    f.core.undo_archive(&token).unwrap();
    let remaining_moves: u32 =
        f.db.query_row(
            "SELECT COUNT(*) FROM message_moves WHERE account_id = ?1",
            [&f.account_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(remaining_moves, 0);
}
