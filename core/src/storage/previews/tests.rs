use super::*;
use rusqlite::Connection;
use tempfile::TempDir;

fn fixture() -> (TempDir, Storage) {
    let directory = TempDir::new().unwrap();
    let store = Storage::open(directory.path()).unwrap();
    store
        .db
        .execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
                VALUES ('account', 1, 'Test', 'test@example.invalid', 'source', '2026-10-19', '2026-10-19');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable,
                attributes, unread_count, total_count, synced_at)
                VALUES ('folder', 'account', 'source', 'INBOX', 'Inbox', 'inbox', 1, '[]', 1, 1, '2026-10-19');
             INSERT INTO folder_sync_cursors(folder_id, uid_validity, window_start, window_capped,
                backfill_done, highest_uid, updated_at)
                VALUES ('folder', 10, '2026-09-19', 0, 1, 7, '2026-10-19');",
        )
        .unwrap();
    for uid in 1..=3 {
        add(&store.db, &format!("m{uid}"), uid);
    }
    (directory, store)
}

fn add(db: &Connection, id: &str, uid: u32) {
    db.execute(
        "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
            subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
            received_at, is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
         VALUES (?1, 'account', 'source', 'folder', 10, ?2, 'Synthetic', 'test@example.invalid',
            '[]', '[]', '[]', '2026-10-19', 0, 0, '[]', 0, 'present', '2026-10-19')",
        rusqlite::params![id, uid],
    )
    .unwrap();
}

fn state(store: &Storage, id: &str) -> (String, String) {
    store
        .db
        .query_row(
            "SELECT preview_state, preview FROM messages WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

fn ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[test]
fn targets_skip_resolved_and_unknown_rows() {
    let (_directory, mut store) = fixture();
    let all = ids(&["m1", "m2", "m3", "unknown"]);
    assert_eq!(store.preview_targets(&all).unwrap().len(), 3);
    let target = store.preview_targets(&ids(&["m1"])).unwrap().remove(0);
    store
        .preview_commit(&[PreviewOutcome {
            identity: target,
            preview: Some("hello".into()),
            list_unsubscribe: None,
            list_unsubscribe_post: None,
        }])
        .unwrap();
    store
        .db
        .execute(
            "UPDATE messages SET preview_state = 'failed' WHERE id = 'm2'",
            [],
        )
        .unwrap();
    let remaining = store.preview_targets(&all).unwrap();
    assert_eq!(
        remaining
            .iter()
            .map(|t| t.message_id.as_str())
            .collect::<Vec<_>>(),
        ["m3"]
    );
    assert_eq!((remaining[0].uid, remaining[0].uid_validity), (3, 10));
    assert_eq!(remaining[0].remote_name, "INBOX");
}

#[test]
fn commit_marks_ready_or_failed_and_reports_each() {
    let (_directory, mut store) = fixture();
    let mut targets = store.preview_targets(&ids(&["m1", "m2"])).unwrap();
    let second = targets.pop().unwrap();
    let first = targets.pop().unwrap();
    let written = store
        .preview_commit(&[
            PreviewOutcome {
                identity: first,
                preview: Some("first line".into()),
                list_unsubscribe: None,
                list_unsubscribe_post: None,
            },
            PreviewOutcome {
                identity: second,
                preview: None,
                list_unsubscribe: None,
                list_unsubscribe_post: None,
            },
        ])
        .unwrap();
    assert_eq!(
        written,
        [
            PreviewWritten {
                message_id: "m1".into(),
                preview: "first line".into(),
                state: PreviewState::Ready
            },
            PreviewWritten {
                message_id: "m2".into(),
                preview: String::new(),
                state: PreviewState::Failed
            },
        ]
    );
    assert_eq!(state(&store, "m1"), ("ready".into(), "first line".into()));
    assert_eq!(state(&store, "m2"), ("failed".into(), String::new()));
}

#[test]
fn partial_preview_never_overwrites_a_full_body_preview() {
    let (_directory, mut store) = fixture();
    let target = store.preview_targets(&ids(&["m1"])).unwrap().remove(0);
    store
        .db
        .execute(
            "UPDATE messages SET body_state = 'ready', preview_state = 'ready', preview = 'full body'
             WHERE id = 'm1'",
            [],
        )
        .unwrap();
    let written = store
        .preview_commit(&[PreviewOutcome {
            identity: target,
            preview: Some("partial".into()),
            list_unsubscribe: None,
            list_unsubscribe_post: None,
        }])
        .unwrap();
    assert!(written.is_empty());
    assert_eq!(state(&store, "m1"), ("ready".into(), "full body".into()));
    assert!(store.preview_targets(&ids(&["m1"])).unwrap().is_empty());
}

#[test]
fn stale_identity_is_skipped() {
    let (_directory, mut store) = fixture();
    let target = store.preview_targets(&ids(&["m1"])).unwrap().remove(0);
    store
        .db
        .execute_batch(
            "UPDATE folder_sync_cursors SET uid_validity = 11;
             UPDATE messages SET remote_state = 'stale'",
        )
        .unwrap();
    assert!(store.preview_targets(&ids(&["m1"])).unwrap().is_empty());
    let written = store
        .preview_commit(&[PreviewOutcome {
            identity: target,
            preview: Some("late".into()),
            list_unsubscribe: None,
            list_unsubscribe_post: None,
        }])
        .unwrap();
    assert!(written.is_empty());
    assert_eq!(state(&store, "m1").0, "missing");
}

#[test]
fn constraint_rejects_unknown_states() {
    let (_directory, store) = fixture();
    assert!(
        store
            .db
            .execute(
                "UPDATE messages SET preview_state = 'bogus' WHERE id = 'm1'",
                []
            )
            .is_err()
    );
}

#[test]
fn stale_cached_base64_preview_is_hidden_and_retried_until_replaced() {
    use base64::Engine;
    let (_directory, mut store) = fixture();
    let stale_b64 =
        base64::engine::general_purpose::STANDARD.encode("42284随机短信验证码，尊敬的用户");
    // m1: unopened row with historical garbled Base64 preview -> lazily self-healed.
    store
        .db
        .execute(
            "UPDATE messages SET body_state = 'missing', preview_state = 'ready', preview = ?1 WHERE id = 'm1'",
            [&stale_b64],
        )
        .unwrap();
    // m2: already downloaded body -> never re-fetched or altered even if preview looks like Base64.
    store
        .db
        .execute(
            "UPDATE messages SET body_state = 'ready', preview_state = 'ready', preview = ?1 WHERE id = 'm2'",
            [&stale_b64],
        )
        .unwrap();
    // m3: normal decoded preview -> stays ready and is not re-fetched.
    store
        .db
        .execute(
            "UPDATE messages SET body_state = 'missing', preview_state = 'ready', preview = '正常摘要' WHERE id = 'm3'",
            [],
        )
        .unwrap();

    // Summary list query hides raw Base64 for m1 and requests re-fetch (Missing), while keeping m2 and m3 intact.
    let page = store
        .list_emails(&crate::storage::messages::ValidatedEmailQuery {
            query: crate::mail::EmailListQuery {
                folder_role: Some(crate::FolderRole::Inbox),
                ..Default::default()
            },
            cursor: None,
            limit: 20,
        })
        .unwrap();
    let by_id: std::collections::HashMap<&str, &crate::mail::EmailSummary> = page
        .items
        .iter()
        .map(|item| (item.id.as_str(), item))
        .collect();
    assert_eq!(by_id["m1"].preview, "");
    assert_eq!(by_id["m1"].preview_state, PreviewState::Missing);
    assert_eq!(by_id["m2"].preview, stale_b64);
    assert_eq!(by_id["m2"].preview_state, PreviewState::Ready);
    assert_eq!(by_id["m3"].preview, "正常摘要");
    assert_eq!(by_id["m3"].preview_state, PreviewState::Ready);

    // preview_targets admits only m1.
    let targets = store.preview_targets(&ids(&["m1", "m2", "m3"])).unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].message_id, "m1");

    // Overview verification-code source decodes m1's stale Base64 instead of passing raw Base64.
    let sources = store
        .overview_code_sources(
            &crate::storage::messages::OverviewScope::default(),
            "2026-01-01",
            10,
            64 * 1024,
        )
        .unwrap();
    let m1_source = sources.iter().find(|s| s.email_id == "m1").unwrap();
    assert_eq!(
        m1_source.text.as_deref(),
        Some("42284随机短信验证码，尊敬的用户")
    );

    // Committing the newly fetched preview heals m1 permanently (stamping preview_version = 1).
    let written = store
        .preview_commit(&[PreviewOutcome {
            identity: targets.into_iter().next().unwrap(),
            preview: Some("42284随机短信验证码，尊敬的用户".into()),
            list_unsubscribe: None,
            list_unsubscribe_post: None,
        }])
        .unwrap();
    assert_eq!(written.len(), 1);
    assert_eq!(
        state(&store, "m1"),
        ("ready".into(), "42284随机短信验证码，尊敬的用户".into())
    );
    assert!(store.preview_targets(&ids(&["m1"])).unwrap().is_empty());
}

#[test]
fn verified_literal_base64_and_non_imap_previews_do_not_refetch_or_wipe() {
    use base64::Engine;
    let (_directory, mut store) = fixture();
    let literal_b64 =
        base64::engine::general_purpose::STANDARD.encode("42284随机短信验证码，尊敬的用户");

    // 1. Legitimate 7bit IMAP email whose body text really is literal Base64:
    //    once preview_commit stamps preview_version = 1, it is never hidden or refetched again.
    let target = store.preview_targets(&ids(&["m1"])).unwrap().remove(0);
    store
        .preview_commit(&[PreviewOutcome {
            identity: target,
            preview: Some(literal_b64.clone()),
            list_unsubscribe: None,
            list_unsubscribe_post: None,
        }])
        .unwrap();
    assert!(store.preview_targets(&ids(&["m1"])).unwrap().is_empty());

    // 2. Microsoft Graph account with preview_version = 0 and Base64-like preview:
    //    never hidden or re-admitted (so Graph's preview lane can never wipe it).
    store
        .db
        .execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id,
                protocol_kind, mail_backend, created_at, updated_at)
             VALUES ('graph-acc', 1, 'Graph', 'g@example.invalid', 'graph-src', 'graph', 'imapSmtp', '2026-10-19', '2026-10-19');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable,
                attributes, unread_count, total_count, synced_at)
             VALUES ('graph-inbox', 'graph-acc', 'graph-src', 'INBOX', 'Inbox', 'inbox', 1, '[]', 1, 1, '2026-10-19');
             INSERT INTO folder_sync_cursors(folder_id, uid_validity, window_start, window_capped,
                backfill_done, highest_uid, updated_at)
             VALUES ('graph-inbox', 1, '2026-09-19', 0, 1, 1, '2026-10-19');",
        )
        .unwrap();
    store
        .db
        .execute(
            "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
                received_at, is_read, is_flagged, flags, has_attachment, remote_state,
                body_state, preview_state, preview_version, preview, updated_at)
             VALUES ('m-graph', 'graph-acc', 'graph-src', 'graph-inbox', 1, 1, 'Graph Base64',
                'sender@example.invalid', '[]', '[]', '[]', '2026-10-19', 0, 0, '[]', 0, 'present',
                'missing', 'ready', 0, ?1, '2026-10-19')",
            [&literal_b64],
        )
        .unwrap();

    assert!(
        store
            .preview_targets(&ids(&["m-graph"]))
            .unwrap()
            .is_empty()
    );

    let page = store
        .list_emails(&crate::storage::messages::ValidatedEmailQuery {
            query: crate::mail::EmailListQuery {
                folder_role: Some(crate::FolderRole::Inbox),
                ..Default::default()
            },
            cursor: None,
            limit: 20,
        })
        .unwrap();
    let by_id: std::collections::HashMap<&str, &crate::mail::EmailSummary> = page
        .items
        .iter()
        .map(|item| (item.id.as_str(), item))
        .collect();
    assert_eq!(by_id["m1"].preview, literal_b64);
    assert_eq!(by_id["m1"].preview_state, PreviewState::Ready);
    assert_eq!(by_id["m-graph"].preview, literal_b64);
    assert_eq!(by_id["m-graph"].preview_state, PreviewState::Ready);
}

#[test]
fn preview_commit_backfills_missing_unsubscribe_headers_without_clobbering() {
    let (_directory, mut store) = fixture();
    let targets = store.preview_targets(&ids(&["m1", "m2"])).unwrap();
    let t1 = targets
        .iter()
        .find(|t| t.message_id == "m1")
        .unwrap()
        .clone();
    let t2 = targets
        .iter()
        .find(|t| t.message_id == "m2")
        .unwrap()
        .clone();
    store
        .db
        .execute(
            "UPDATE messages SET list_unsubscribe = '<https://keep.example.test/u>' WHERE id = 'm2'",
            [],
        )
        .unwrap();
    store
        .db
        .execute(
            "INSERT INTO message_unsubscribe_post (message_id, one_click) VALUES ('m2', 1)",
            [],
        )
        .unwrap();

    store
        .preview_commit(&[
            PreviewOutcome {
                identity: t1,
                preview: Some("hello".into()),
                list_unsubscribe: Some("<https://new.example.test/u>".into()),
                list_unsubscribe_post: Some(true),
            },
            PreviewOutcome {
                identity: t2,
                preview: Some("world".into()),
                list_unsubscribe: Some("<https://overwrite.example.test/u>".into()),
                list_unsubscribe_post: Some(false),
            },
        ])
        .unwrap();

    let row = |id: &str| -> (Option<String>, Option<i32>) {
        store
            .db
            .query_row(
                "SELECT m.list_unsubscribe, up.one_click
                 FROM messages m
                 LEFT JOIN message_unsubscribe_post up ON up.message_id = m.id
                 WHERE m.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    };
    assert_eq!(
        row("m1"),
        (Some("<https://new.example.test/u>".into()), Some(1))
    );
    assert_eq!(
        row("m2"),
        (Some("<https://keep.example.test/u>".into()), Some(1))
    );
}
