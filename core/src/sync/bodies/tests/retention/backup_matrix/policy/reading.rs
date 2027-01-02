use super::{scheduling::managed, *};

const MIXED: &[u8]=b"From: sender@example.test\r\nSubject: Ownership\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=one\r\n\r\n--one\r\nContent-Type: text/html\r\n\r\n<p>unusualphrase <a href=\"https://example.test/\">test</a></p>\r\n--one\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=invoice.txt\r\n\r\npaid\r\n--one--\r\n";

async fn linked_original(core: &MailxCore) -> (SyncTarget, String) {
    let (target, id) = core.with_accounts_for_test(|s| {
        let t = seed_range(s, MailBackend::ImapSmtp, 1);
        let id: String = s
            .storage()
            .db
            .query_row("SELECT id FROM messages", [], |r| r.get(0))
            .unwrap();
        let identity = s.body_identity(&id).unwrap();
        let raw = s.body_blobs().put(MIXED).unwrap();
        let rendered = crate::mail::render::render_stored(MIXED, &id, false).unwrap();
        assert!(s.storage_mut().body_begin(&identity).unwrap());
        assert!(
            s.storage_mut()
                .body_commit(&identity, &raw, &rendered)
                .unwrap()
        );
        (t, id)
    });
    let run = begin(core, &target.account_id);
    drain_backup(core).await;
    assert_saved(core, &run, 1, 1);
    core.with_accounts_for_test(|s| {
        s.storage().db.execute_batch("DELETE FROM message_parts; DELETE FROM message_bodies; UPDATE messages SET body_state='missing',preview=''").unwrap();
        crate::storage::search_index::refresh_message(&s.storage().db,&id).unwrap();
    });
    (target, id)
}

#[tokio::test]
async fn read_linked_original_without_rebuilding_cache_or_borrowing_backup_ids() {
    let dir = TempDir::new().unwrap();
    let core = managed(dir.path(), Arc::new(MemorySecrets::default()));
    let (conn, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(conn);
    let (_, id) = linked_original(&core).await;
    let detail = core.get_email_async(id.clone()).await.unwrap();
    assert!(detail.body.unwrap().has_html);
    assert_eq!(detail.summary.id, id);
    let attachment = &detail.attachments[0];
    assert!(attachment.id.starts_with(&format!("{id}:")));
    let file = core
        .attachment_content(id.clone(), attachment.id.clone())
        .await
        .unwrap();
    assert_eq!(file.bytes, b"paid");
    let doc = core.body_document(id.clone()).await.unwrap();
    assert!(doc.html.contains("unusualphrase"));
    assert!(core.fetch_body(id.clone()).await.unwrap().body.is_some());
    assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 0);
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM messages WHERE body_retention='pinned'"
        ),
        0
    );
    assert!(calls.try_recv().is_err());
    core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .execute(
                "UPDATE mail_backup_copies SET trashed_at='t',trash_batch_id='b'",
                [],
            )
            .unwrap()
    });
    assert!(core.body_document_bound(doc.binding).await.is_err());
    assert!(core.get_email(&id).unwrap().body.is_none());
}
#[tokio::test]
async fn body_and_filename_search_share_original_scope_and_never_select_tombstones() {
    let dir = TempDir::new().unwrap();
    let core = managed(dir.path(), Arc::new(MemorySecrets::default()));
    let (target, id) = linked_original(&core).await;
    let query = EmailListQuery {
        folder_id: Some(target.folder_id.clone()),
        body_query: Some("unusualphrase".into()),
        ..Default::default()
    };
    let daily = crate::BackupSearch {
        account_ids: vec![target.account_id.clone()],
        folder_ids: vec![target.folder_id.clone()],
        profile_id: "space".into(),
        text: "invoice".into(),
        ..Default::default()
    };
    assert!(
        core.search_removed_mail(daily.clone())
            .unwrap()
            .items
            .is_empty()
    );
    core.with_accounts_for_test(|s| {
        let db = s.storage();
        for q in [
            &query,
            &EmailListQuery {
                body_query: None,
                attachment_query: Some("in".into()),
                ..query.clone()
            },
        ] {
            let list = s.list_emails(q).unwrap();
            if q.body_query.is_some() {
                assert_eq!(list.coverage.indexed_bodies, 1);
            }
            assert_eq!(list.items.len(), 1);
            assert_eq!(list.items[0].id, id);
            assert_eq!(
                list.items[0].offline_state,
                crate::mail::OfflineState::OfflineReady
            );
            assert!(list.items[0].preview.contains("unusualphrase"));
            assert_eq!(db.select_emails(q, 10).unwrap().items.len(), 1);
        }
        assert_eq!(
            s.storage_mut().mark_deleted(&target, &[1]).unwrap(),
            Some(1)
        );
        assert!(
            s.storage()
                .select_emails(&query, 10)
                .unwrap()
                .items
                .is_empty()
        );
    });
    assert_eq!(
        core.search_removed_mail(daily.clone()).unwrap().items.len(),
        1
    );
    assert!(
        core.search_removed_mail(crate::BackupSearch {
            folder_ids: vec!["other".into()],
            ..daily
        })
        .unwrap()
        .items
        .is_empty()
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn window_and_backup_share_ten_requests_for_a_hundred_mixed_messages() {
    use crate::settings::OfflineWindow;
    let dir = TempDir::new().unwrap();
    let core = managed(dir.path(), Arc::new(MemorySecrets::default()));
    let t=core.with_accounts_for_test(|s|{
        let t=seed_range(s,MailBackend::ImapSmtp,100);
        fill(s);
        let db=&s.storage().db;
        db.execute_batch("INSERT INTO message_original_dates SELECT id,CASE WHEN uid<=70 THEN '2026-06-02T00:00:00.000Z' ELSE '2026-01-01T00:00:00.000Z' END,'received' FROM messages;
            INSERT INTO folder_preferences(folder_id,keep_offline,updated_at) SELECT id,1,'now' FROM folders;
            UPDATE messages SET body_retention='pinned' WHERE uid=80;
            DELETE FROM message_bodies WHERE message_id IN (SELECT id FROM messages WHERE uid>90);
            UPDATE messages SET body_state='missing' WHERE uid>90;").unwrap();t
    });
    let mut subset = selection(&core, &t.account_id);
    subset.since = Some("2026-06-01T00:00:00Z".into());
    subset.time_zone = Some("UTC".into());
    let first = core
        .start_mail_backup(&Uuid::new_v4().to_string(), subset)
        .unwrap();
    drain_backup(&core).await;
    assert_saved(&core, &first, 70, 70);
    core.with_accounts_for_test(|s|s.storage().db.execute_batch("DELETE FROM message_bodies WHERE message_id IN (SELECT id FROM messages WHERE uid<=70);UPDATE messages SET body_state='missing' WHERE uid<=70").unwrap());
    core.set_offline_window(OfflineWindow::All, 11).unwrap();
    let status = core
        .reading_cache_status(t.account_id.clone())
        .await
        .unwrap();
    assert_eq!(
        (status.total, status.done, status.network_requests),
        (100, 90, 10)
    );
    assert_eq!(status.estimated_bytes, 10 * MAIL.len() as u64);
    let (events, mut imap) = mpsc::unbounded_channel();
    let (conn, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(conn);
    let server = tokio::spawn(async move {
        while let Some(reply) = calls.recv().await {
            let (session, _) = reusable_session_with_raw(events.clone(), MAIL).await;
            assert!(reply.send(Ok(session)).is_ok());
        }
    });
    let (_tx, rx) = tokio::sync::watch::channel(false);
    assert!(core.step_mail_backups(rx.clone()).await.unwrap());
    let all = begin(&core, &t.account_id);
    tokio::join!(drain_backup(&core), drain_backup(&core));
    assert_saved(&core, &all, 100, 30);
    let repeat = begin(&core, &t.account_id);
    drain_backup(&core).await;
    assert_saved(&core, &repeat, 100, 0);
    let mut requests = 0;
    while let Ok(event) = imap.try_recv() {
        if event.starts_with("FETCH ") {
            requests += 1;
        }
    }
    assert_eq!(requests, 10);
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM messages WHERE body_retention='pinned'"
        ),
        1
    );
    core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
    drain_backup(&core).await;
    assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 0);
    assert_eq!(
        count(&core, "SELECT keep_offline FROM folder_preferences LIMIT 1"),
        1
    );
    let ready = core
        .reading_cache_status(t.account_id.clone())
        .await
        .unwrap();
    assert_eq!(
        (ready.total, ready.done, ready.network_requests),
        (100, 100, 0)
    );
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 100);
    server.abort();
}

#[tokio::test]
async fn three_readers_share_a_window_flight_with_a_backup_even_after_switching_off() {
    let dir = TempDir::new().unwrap();
    let core = managed(dir.path(), Arc::new(MemorySecrets::default()));
    let (t, id) = core.with_accounts_for_test(|s| {
        let t = seed_range(s, MailBackend::ImapSmtp, 1);
        let id: String = s
            .storage()
            .db
            .query_row("SELECT id FROM messages", [], |r| r.get(0))
            .unwrap();
        (t, id)
    });
    let (conn, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(conn);
    core.set_offline_window(crate::settings::OfflineWindow::All, 2)
        .unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let window = tokio::spawn({
        let core = core.clone();
        async move { core.step_mail_backups(rx).await.unwrap() }
    });
    let reply = timeout(Duration::from_secs(4), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let run = begin(&core, &t.account_id);
    let job = tokio::spawn({
        let core = core.clone();
        async move { drain_backup(&core).await }
    });
    let mut readers = Vec::new();
    for _ in 0..3 {
        let core = core.clone();
        let id = id.clone();
        readers.push(tokio::spawn(async move { core.fetch_body(id).await }));
    }
    wait_until(|| {
        core.body_manager()
            .shared
            .flights
            .lock()
            .unwrap()
            .messages
            .get(&id)
            .is_some_and(|f| f.result.receiver_count() >= 5)
    })
    .await;
    core.set_offline_window(crate::settings::OfflineWindow::Off, 3)
        .unwrap();
    let (session, release, server) = session(1, 7, MAIL).await;
    assert!(reply.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    server.await.unwrap();
    for read in readers {
        assert!(finished(read).await.unwrap().body.is_some());
    }
    window.await.unwrap();
    job.await.unwrap();
    assert_saved(&core, &run, 1, 1);
    assert!(calls.try_recv().is_err());
}
#[tokio::test]
async fn shared_damage_withdraws_both_copies_and_cache_until_exact_repair() {
    let dir = TempDir::new().unwrap();
    let core = managed(dir.path(), Arc::new(MemorySecrets::default()));
    let t = core.with_accounts_for_test(|s| {
        let t = seed_range(s, MailBackend::ImapSmtp, 2);
        fill(s);
        t
    });
    let original = begin(&core, &t.account_id);
    drain_backup(&core).await;
    let (id,path)=core.with_accounts_for_test(|s|{
        let db=&s.storage().db;
        let (id,hash):(String,String)=db.query_row("SELECT message_id,raw_sha256 FROM message_bodies JOIN messages ON id=message_id WHERE uid=1",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        (id,s.body_blobs().root_path().join(&hash[..2]).join(hash))
    });
    std::fs::write(&path, b"not original").unwrap();
    assert!(core.get_email(&id).unwrap().body.is_none());
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_copies WHERE health='corrupt'"
        ),
        2
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM messages WHERE body_state='ready'"
        ),
        0
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM search_docs WHERE has_body=1"),
        0
    );
    assert_saved(&core, &original, 2, 2);
    let (conn, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(conn);
    let job = tokio::spawn({
        let core = core.clone();
        async move { core.fetch_body(id).await }
    });
    let reply = timeout(Duration::from_secs(4), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let (session, release, server) = session(1, 7, MAIL).await;
    assert!(reply.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    server.await.unwrap();
    assert!(finished(job).await.unwrap().body.is_some());
    assert_eq!(std::fs::read(&path).unwrap(), MAIL);
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_readable"), 2);
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM messages WHERE body_state='ready'"
        ),
        2
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_damaged_caches"),
        0
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM search_docs WHERE has_body=1"),
        2
    );
    assert_saved(&core, &original, 2, 2);
}

#[tokio::test]
async fn graph_retry_after_blocks_window_and_manual_retry_across_restart() {
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let (base, requests) = spawn_mock_graph(|req, _| {
        if req.path.ends_with("/oauth/token") {
            return MockReply::json(
                200,
                json!({"access_token":"fresh","token_type":"Bearer","expires_in":3600}),
            );
        }
        assert!(req.path.ends_with("/$value"));
        MockReply::limited(120)
    })
    .await;
    let core = managed(dir.path(), secrets.clone());
    let t = core.with_accounts_for_test(|s| {
        let a = create_graph_account_expiring_at(s, &base, 1);
        seed_account_range(s, a, MailBackend::Graph, 2)
    });
    let run = begin(&core, &t.account_id);
    timeout(Duration::from_secs(6), drain_backup(&core))
        .await
        .unwrap();
    let state = core.mail_backup_run(&run).unwrap();
    assert_eq!(state.waiting, 2, "{state:?}");
    let delay = core.mail_backup_delay().await.unwrap();
    assert!((110..=120).contains(&delay.as_secs()), "{delay:?}");
    drop(core);
    let core = managed(dir.path(), secrets);
    core.recover_mail_backups().unwrap();
    core.set_offline_window(crate::settings::OfflineWindow::All, 3)
        .unwrap();
    core.retry_mail_backup(&run).unwrap();
    drain_backup(&core).await;
    assert_eq!(
        requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.ends_with("/$value"))
            .count(),
        1
    );
    assert_eq!(core.mail_backup_run(&run).unwrap().waiting, 2);
}
#[tokio::test]
async fn forced_reload_uses_original_even_when_linked_and_observes_changed_bytes() {
    let dir = TempDir::new().unwrap();
    let core = managed(dir.path(), Arc::new(MemorySecrets::default()));
    let (_, id) = linked_original(&core).await;
    let (conn, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(conn);
    let job = tokio::spawn({
        let core = core.clone();
        let id = id.clone();
        async move { core.refetch_body(id).await }
    });
    let reply = timeout(Duration::from_secs(4), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let (session, release, server) = session(1, 7, MAIL).await;
    assert!(reply.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    server.await.unwrap();
    assert!(
        finished(job)
            .await
            .unwrap()
            .body
            .unwrap()
            .text
            .unwrap()
            .contains("Shared synthetic")
    );
    assert!(
        core.get_email(&id)
            .unwrap()
            .body
            .unwrap()
            .text
            .unwrap()
            .contains("Shared synthetic")
    );
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_readable"), 0);
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 1);
}

#[tokio::test]
async fn removed_search_cursor_requires_current_scope_and_link_epoch() {
    let dir = TempDir::new().unwrap();
    let core = managed(dir.path(), Arc::new(MemorySecrets::default()));
    let t = core.with_accounts_for_test(|s| {
        let t = seed_range(s, MailBackend::ImapSmtp, 51);
        fill(s);
        t
    });
    let run = begin(&core, &t.account_id);
    drain_backup(&core).await;
    assert_saved(&core, &run, 51, 51);
    core.with_accounts_for_test(|s| {
        s.storage_mut()
            .mark_deleted(&t, &(1..=51).collect::<Vec<_>>())
            .unwrap()
    });
    let mut query = crate::BackupSearch {
        profile_id: "test".into(),
        account_ids: vec![t.account_id],
        folder_ids: vec![t.folder_id],
        text: "synthetic".into(),
        ..Default::default()
    };
    let first = core.search_removed_mail(query.clone()).unwrap();
    assert_eq!(first.items.len(), 50);
    assert!(first.next.is_some());
    query.cursor = first.next;
    let last = core.search_removed_mail(query.clone()).unwrap();
    assert_eq!(last.items.len(), 1);
    assert!(
        first
            .items
            .iter()
            .all(|item| item.copy != last.items[0].copy)
    );
    assert!(
        core.search_removed_mail(crate::BackupSearch {
            profile_id: "other".into(),
            ..query.clone()
        })
        .is_err()
    );
    core.with_accounts_for_test(|s|s.storage().db.execute("DELETE FROM mail_backup_links WHERE message_id=(SELECT message_id FROM mail_backup_links LIMIT 1)",[]).unwrap());
    assert!(core.search_removed_mail(query).is_err());
}

#[tokio::test]
async fn current_scope_is_not_the_completed_run_or_the_retained_library() {
    let dir = TempDir::new().unwrap();
    let core = managed(dir.path(), Arc::new(MemorySecrets::default()));
    let t = core.with_accounts_for_test(|s| {
        let t = seed_range(s, MailBackend::ImapSmtp, 320);
        fill(s);
        s.storage().db.execute_batch("INSERT INTO message_original_dates SELECT id,
            CASE WHEN uid<=300 THEN '2026-06-02T00:00:00.000Z' ELSE '2026-01-01T00:00:00.000Z' END,'received' FROM messages;
            DELETE FROM message_bodies WHERE message_id IN (SELECT id FROM messages WHERE uid>300);
            UPDATE messages SET body_state='missing' WHERE uid>300;
            UPDATE messages SET size=500000000 WHERE uid>315").unwrap();
        t
    });
    let mut subset = selection(&core, &t.account_id);
    subset.since = Some("2026-06-01T00:00:00Z".into());
    subset.time_zone = Some("UTC".into());
    let first = core
        .start_mail_backup(&Uuid::new_v4().to_string(), subset)
        .unwrap();
    drain_backup(&core).await;
    core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .execute(
                "UPDATE messages SET remote_state='deleted' WHERE uid<=20",
                [],
            )
            .unwrap()
    });
    let scope = selection(&core, &t.account_id);
    let p = core.preview_mail_backup(scope.clone()).unwrap();
    assert_eq!(
        (p.positions, p.protected_copies, p.waiting, p.failed),
        (300, 280, 15, 5)
    );
    assert!(!p.more && p.verified_at.is_some());
    assert_eq!(p.details.len(), 20);
    assert_eq!(
        core.mail_backup_coverage(scope, 15).unwrap().details.len(),
        5
    );
    let sources = core.mail_backup_sources().unwrap();
    assert_eq!((sources[0].copies, sources[0].removed), (300, 20));
    assert_saved(&core, &first, 300, 300);
}

#[tokio::test]
async fn fix4_profile_cannot_overwrite_a_managed_window() {
    use crate::settings::OfflineWindow;
    let dir = TempDir::new().unwrap();
    let core = managed(dir.path(), Arc::new(MemorySecrets::default()));
    let a = core.with_accounts_for_test(|s| create(s, MailBackend::ImapSmtp));
    let request = crate::UpdateProfileRequest {
        account_id: a.id.clone(),
        profile: crate::AccountProfileInput {
            display_name: "Updated".into(),
            color: a.color,
            sender_name: a.sender_name,
            use_provider_icon: a.use_provider_icon,
            sync_window: a.sync_window,
            sync_interval: a.sync_interval,
            offline_window: Some(OfflineWindow::All),
        },
    };
    let change = |source, expected, window| {
        core.update_reading_cache_window(&a.id, source, expected, window)
    };
    change(
        &a.mailbox_source_id,
        a.offline_window,
        Some(OfflineWindow::Off),
    )
    .unwrap();
    let changed = core.update_account_profile(request).unwrap();
    assert_eq!(changed.offline_window, Some(OfflineWindow::Off));
    assert!(change("replaced", Some(OfflineWindow::Off), None).is_err());
    assert!(change(&a.mailbox_source_id, Some(OfflineWindow::All), None).is_err());
    change(&a.mailbox_source_id, Some(OfflineWindow::Off), None).unwrap();
    let latest = core.with_accounts_for_test(|s| s.get(&a.id).unwrap());
    assert_eq!(latest.display_name, "Updated");
    assert_eq!(latest.offline_window, None);
}
