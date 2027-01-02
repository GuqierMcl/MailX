use super::*;
use crate::storage::backup::scheduler;
use chrono::Utc;

async fn finish(core: &MailxCore, max: usize) {
    let (_tx, rx) = tokio::sync::watch::channel(false);
    for _ in 0..max {
        if !core.step_mail_backups(rx.clone()).await.unwrap() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("pending work exceeded bounded test budget")
}

pub(super) fn managed(root: &std::path::Path, secrets: Arc<MemorySecrets>) -> MailxCore {
    MailxCore::open_with_options(
        root,
        secrets,
        Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
        crate::CoreOpenOptions {
            managed_mail_storage: true,
            ..Default::default()
        },
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "10,000 independent deliveries and 6,000 complete protocol reads"]
async fn large_backup_downloads_imap() {
    verify_downloads(MailBackend::ImapSmtp).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "10,000 independent deliveries and 6,000 complete protocol reads"]
async fn large_backup_downloads_ews() {
    verify_downloads(MailBackend::Ews).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "10,000 independent deliveries and 6,000 complete protocol reads"]
async fn large_backup_downloads_graph() {
    verify_downloads(MailBackend::Graph).await;
}

async fn verify_downloads(backend: MailBackend) {
    let dir = TempDir::new().unwrap();
    let core = managed(dir.path(), Arc::new(MemorySecrets::default()));
    let start = std::time::Instant::now();
    let (base, requests) = spawn_mock_graph(|req, _| {
        if req.path.ends_with("/oauth/token") {
            return MockReply::json(
                200,
                json!({"access_token":"fresh","token_type":"Bearer","expires_in":3600}),
            );
        }
        assert!(req.path.ends_with("/$value"));
        MockReply::bytes(200, "message/rfc822", MAIL.to_vec())
    })
    .await;
    let t=core.with_accounts_for_test(|s|{
            let account=if backend==MailBackend::Graph {create_graph_account_expiring_at(s,&base,1)}else{create(s,backend)};
            let t=seed_account_range(s,account,backend,10000);
            let full=s.body_blobs().put(MAIL).unwrap();
            let partial=s.body_blobs().put(&MAIL[..MAIL.len()-10]).unwrap();
            let db=&s.storage().db;
            db.execute_batch("INSERT INTO message_original_dates SELECT id,CASE WHEN uid<=1000 THEN '2026-06-02T00:00:00.000Z' ELSE '2026-01-01T00:00:00.000Z' END,'received' FROM messages").unwrap();
            let limit=if backend==MailBackend::ImapSmtp{4500}else{4000};
            for (lo,hi,blob,part) in [(1,4000,&full,false),(4001,limit,&partial,true)]{
                db.execute("INSERT INTO message_bodies(message_id,raw_sha256,raw_size,sanitizer_version,links,remote_images_blocked,truncated,fetched_at,is_partial)
                    SELECT id,?3,?4,1,'[]',0,0,received_at,?5 FROM messages WHERE uid BETWEEN ?1 AND ?2",
                    params![lo,hi,blob.sha256,blob.size as i64,part]).unwrap();
            }
            db.execute("UPDATE messages SET body_state='ready' WHERE uid<=?1",[limit]).unwrap();t
        });
    let (events, mut imap) = mpsc::unbounded_channel();
    let (conn, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(conn);
    let imap_task = tokio::spawn(async move {
        while let Some(reply) = calls.recv().await {
            let (session, _) = reusable_session_with_raw(events.clone(), MAIL).await;
            assert!(reply.send(Ok(session)).is_ok());
        }
    });
    let (ews, mut reads) = mpsc::unbounded_channel();
    core.body_manager().set_test_ews_fetcher(ews);
    let ews_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = ews_count.clone();
    let ews_task = tokio::spawn(async move {
        while let Some((_, reply)) = reads.recv().await {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            reply.send(Ok(Some(MAIL.to_vec()))).unwrap();
        }
    });
    let mut subset = selection(&core, &t.account_id);
    subset.since = Some("2026-06-01T00:00:00Z".into());
    subset.time_zone = Some("UTC".into());
    let first = core
        .start_mail_backup(&Uuid::new_v4().to_string(), subset)
        .unwrap();
    finish(&core, 1500).await;
    assert_saved(&core, &first, 1000, 1000);
    core.with_accounts_for_test(|s|s.storage().db.execute_batch("DELETE FROM message_bodies WHERE message_id IN (SELECT id FROM messages WHERE uid<=1000);
            UPDATE messages SET body_state='missing' WHERE uid<=1000").unwrap());
    let preview = core
        .preview_mail_backup(selection(&core, &t.account_id))
        .unwrap();
    assert_eq!(
        (
            preview.positions,
            preview.protected,
            preview.local,
            preview.network_requests
        ),
        (10000, 1000, 3000, 6000)
    );
    let run = apply(&core, &t.account_id, Enable).unwrap();
    eprintln!("{backend:?} starting full range at {:?}", start.elapsed());
    core.with_accounts_for_test(|s| {
        for n in 1..=200 {
            assert!(runs::register(&mut s.storage_mut().db).unwrap());
            if n == 100 || n == 200 {
                let registered: i64 = s
                    .storage()
                    .db
                    .query_row(
                        "SELECT count(*) FROM mail_backup_items WHERE run_id=?1",
                        [&run],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(registered, n * 50);
            }
        }
    });
    finish(&core, 11000).await;
    let mut fetches = 0;
    while let Ok(event) = imap.try_recv() {
        if event.starts_with("FETCH ") {
            fetches += 1;
        }
    }
    let actual = [
        fetches,
        ews_count.load(std::sync::atomic::Ordering::SeqCst),
        requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.contains("$value"))
            .count(),
    ];
    eprintln!(
        "{backend:?} complete requests {actual:?} {:?} {:?}",
        core.mail_backup_run(&run).unwrap(),
        start.elapsed()
    );
    assert_eq!(
        actual,
        match backend {
            MailBackend::ImapSmtp => [6000, 0, 0],
            MailBackend::Ews => [0, 6000, 0],
            _ => [0, 0, 6000],
        }
    );
    assert_saved(&core, &run, 10000, 9000);
    assert_eq!(core.mail_backup_sources().unwrap()[0].copies, 10000);
    imap_task.abort();
    ews_task.abort();
}
#[tokio::test]
async fn controlled_deadlines_respect_a_provider_limit_across_restart_and_manual_retry() {
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let open = || managed(dir.path(), secrets.clone());
    let core = open();
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 1));
    let id = begin(&core, &t.account_id);
    let until = core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        let work = runs::claim(db).unwrap().unwrap();
        scheduler::record_limit(db, &work.account, &work.mailbox, Duration::from_secs(120))
            .unwrap();
        let until = scheduler::limit(db, &work.account, &work.mailbox)
            .unwrap()
            .unwrap();
        work.defer(db, "network", Utc::now()).unwrap();
        work.defer(db, "network", Utc::now()).unwrap();
        until
    });
    assert_eq!(
        core.mail_backup_run(&id).unwrap().retry_at.as_ref(),
        Some(&until)
    );
    assert_eq!(count(&core, "SELECT attempt FROM mail_backup_items"), 1);
    drop(core);
    let core = open();
    core.recover_mail_backups().unwrap();
    let (conn, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(conn);
    core.retry_mail_backup(&id).unwrap();
    let local = core.with_accounts_for_test(|s| {
        let a = create(s, MailBackend::Pop3);
        seed_owned(s, &a);
        a
    });
    let pop = begin(&core, &local.id);
    timeout(Duration::from_secs(4), drain_backup(&core))
        .await
        .unwrap();
    assert_saved(&core, &pop, 1, 1);
    assert!(calls.try_recv().is_err());
    let status = core.mail_backup_run(&id).unwrap();
    assert_eq!(status.waiting, 1);
    assert_eq!(status.retry_at, Some(until));
    assert_eq!(
        core.mail_backup_failures(&id, "").unwrap()[0].reason,
        "rateLimited"
    );
    let delay = core.mail_backup_delay().await.unwrap().as_secs();
    assert!((105..=120).contains(&delay));
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        db.execute("UPDATE mail_backup_limits SET retry_at='2000'", [])
            .unwrap();
        db.execute(
            "UPDATE mail_backup_items SET due_at='2000',attempt=0 WHERE state='waiting'",
            [],
        )
        .unwrap();
        for (n, seconds) in [60, 300, 1800, 3600, 3600].into_iter().enumerate() {
            let item = runs::claim(db).unwrap().unwrap();
            assert_eq!(item.attempt, n as u32);
            let now = Utc::now();
            item.defer(db, "protocol", now).unwrap();
            let due: String = db
                .query_row(
                    "SELECT due_at FROM mail_backup_items WHERE id=?1",
                    [item.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(
                due,
                (now + chrono::Duration::seconds(seconds))
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            );
            db.execute(
                "UPDATE mail_backup_items SET due_at='2000' WHERE state='waiting'",
                [],
            )
            .unwrap();
        }
    });
}

#[tokio::test]
async fn four_recent_then_history_and_no_second_slot_on_the_same_account() {
    let (_dir, core) = fixture();
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 0));
    apply(&core, &t.account_id, Enable);
    drain_backup(&core).await;
    core.with_accounts_for_test(|s| {
        let rows = (1..=12)
            .map(|uid| MessageRecord {
                server_received_at: true,
                received_at: if uid < 3 {
                    format!("200{uid}-01-01T00:00:00.000Z")
                } else {
                    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                },
                ..header(uid)
            })
            .collect::<Vec<_>>();
        s.store_message_batch(&t, &rows, 12).unwrap();
        let db = &mut s.storage_mut().db;
        for n in 1..=10 {
            let claim = runs::claim(db).unwrap().unwrap();
            assert!(runs::claim(db).unwrap().is_none());
            if n % 5 == 0 {
                assert_eq!(claim.uid, 3 - n / 5);
            } else {
                assert!(claim.uid > 2);
            }
            claim.settle(db, "failed", Some("tooLarge"), None).unwrap();
        }
    });
}

#[tokio::test]
async fn summarize_only_trouble_free_runs_and_replay_the_original_request() {
    let (_dir, core) = fixture();
    let t = core.with_accounts_for_test(|s| {
        let t = seed_range(s, MailBackend::ImapSmtp, 1);
        fill(s);
        t
    });
    let request = selection(&core, &t.account_id);
    let key = Uuid::new_v4().to_string();
    let original = core.start_mail_backup(&key, request.clone()).unwrap();
    drain_backup(&core).await;
    for _ in 0..103 {
        begin(&core, &t.account_id);
    }
    let (_tx, rx) = tokio::sync::watch::channel(false);
    for _ in 0..4 {
        assert!(core.step_mail_backups(rx.clone()).await.unwrap());
    }
    assert!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_runs WHERE state='complete'"
        ) > 1
    );
    assert!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_runs WHERE state='registering'"
        ) > 0
    );
    finish(&core, 500).await;
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_summaries"),
        4
    );
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_items"), 100);
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 1);
    assert_eq!(core.start_mail_backup(&key, request).unwrap(), original);
    assert_saved(&core, &original, 1, 1);
}

#[tokio::test]
async fn a_managed_host_never_starts_the_legacy_window_or_keep_offline_worker() {
    let dir = TempDir::new().unwrap();
    let core = managed(dir.path(), Arc::new(MemorySecrets::default()));
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 1));
    let (conn, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(conn);
    core.set_offline_window(crate::settings::OfflineWindow::All, 55)
        .unwrap();
    let manager = core.body_manager();
    manager.notify_offline(&t.account_id);
    manager.wake_offline(&t.account_id);
    manager.retry_offline(&t.account_id, true);
    manager.retry_network_paused_offline();
    tokio::task::yield_now().await;
    assert!(
        manager
            .shared
            .flights
            .lock()
            .unwrap()
            .offline_workers
            .is_empty()
    );
    assert!(calls.try_recv().is_err());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn two_background_accounts_yield_to_a_reader_without_counting_a_failure() {
    let (_dir, core) = fixture();
    let (t, e, other) = core.with_accounts_for_test(|s| {
        let t = seed_range(s, MailBackend::ImapSmtp, 2);
        let e = seed_range(s, MailBackend::Ews, 1);
        let other = create(s, MailBackend::Pop3);
        seed_owned(s, &other);
        (t, e, other)
    });
    let (connector, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(connector);
    let (sender, mut ews) = mpsc::unbounded_channel();
    core.body_manager().set_test_ews_fetcher(sender);
    let first = begin(&core, &t.account_id);
    let exchange = begin(&core, &e.account_id);
    core.with_accounts_for_test(
        |s| {
            while runs::register(&mut s.storage_mut().db).unwrap() {}
        },
    );
    let (_stop, rx) = tokio::sync::watch::channel(false);
    let work = || {
        let core = core.clone();
        let rx = rx.clone();
        tokio::spawn(async move { core.step_mail_backups(rx).await.unwrap() })
    };
    let slot1 = work();
    let slot2 = work();
    let original = timeout(Duration::from_secs(5), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let (_, reply) = timeout(Duration::from_secs(5), ews.recv())
        .await
        .unwrap()
        .unwrap();
    let local = begin(&core, &other.id);
    let (uid, id) = core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        assert!(runs::claim(db).unwrap().is_none());
        db.query_row(
            "SELECT uid,id FROM messages WHERE account_id=?1 AND id NOT IN
            (SELECT current_id FROM mail_backup_items WHERE state='working')",
            [&t.account_id],
            |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap()
    });
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_items WHERE state='working'"
        ),
        2
    );
    assert_eq!(core.mail_backup_run(&local).unwrap().saved, 0);
    let manager = core.body_manager().clone();
    let reader = tokio::spawn(async move { manager.fetch(id).await });
    let read = timeout(Duration::from_secs(5), calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(original.is_closed());
    let (session, release, server) = session_for(uid, 7, 7, MAIL).await;
    assert!(read.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    server.await.unwrap();
    reader.await.unwrap().unwrap();
    reply.send(Ok(Some(MAIL.to_vec()))).unwrap();
    assert!(slot1.await.unwrap() && slot2.await.unwrap());
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_items WHERE state='waiting' AND reason='foreground' AND attempt=0"
        ),
        1
    );
    core.cancel_mail_backup(&first).unwrap();
    drain_backup(&core).await;
    assert_saved(&core, &exchange, 1, 1);
    assert_saved(&core, &local, 1, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_manual_keeps_the_same_download_for_an_automatic_claim() {
    let (_dir, core) = fixture();
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 1));
    let (connector, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(connector);
    let manual = begin(&core, &t.account_id);
    let worker = tokio::spawn({
        let core = core.clone();
        async move { drain_backup(&core).await }
    });
    let request = timeout(Duration::from_secs(5), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let automatic = apply(&core, &t.account_id, Enable).unwrap();
    core.with_accounts_for_test(
        |s| {
            while runs::register(&mut s.storage_mut().db).unwrap() {}
        },
    );
    core.cancel_mail_backup(&manual).unwrap();
    tokio::time::sleep(Duration::from_millis(350)).await;
    let (session, release, server) = session_for(1, 7, 7, MAIL).await;
    assert!(request.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    server.await.unwrap();
    timeout(Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap();
    assert!(calls.try_recv().is_err());
    assert_saved(&core, &automatic, 1, 1);
    assert_eq!(core.mail_backup_run(&manual).unwrap().saved, 0);
}
#[tokio::test]
async fn periodic_review_resumes_a_ten_thousand_position_cursor_after_loss_of_wakeup() {
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let open = || managed(dir.path(), secrets.clone());
    let core = open();
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 0));
    apply(&core, &t.account_id, Enable);
    drain_backup(&core).await;
    core.with_accounts_for_test(|s|{
        let db=&mut s.storage_mut().db;
        db.execute("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<10000)
            INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,
                subject,from_address,to_addresses,cc_addresses,reply_to_addresses,received_at,is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
            SELECT 'item-'||i,?1,?2,?3,7,i,'synthetic','test@example.test','[]','[]','[]','t',1,0,'[]',0,'present','t' FROM n",
            params![t.account_id,t.mailbox_source_id,t.folder_id]).unwrap();
        db.execute("UPDATE mail_backup_review_cursor SET due_at=''",[]).unwrap();
        for _ in 0..100 {assert!(scheduler::review(db).unwrap())}
    });
    assert_eq!(
        count(&core, "SELECT uid FROM mail_backup_review_cursor"),
        5000
    );
    drop(core);
    let core = open();
    core.recover_mail_backups().unwrap();
    assert_eq!(
        count(&core, "SELECT uid FROM mail_backup_review_cursor"),
        5000
    );
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        for _ in 0..100 {
            assert!(scheduler::review(db).unwrap())
        }
        assert!(scheduler::review(db).unwrap());
        assert!(!scheduler::review(db).unwrap());
    });
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_items"),
        10000
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(DISTINCT current_id) FROM mail_backup_items"
        ),
        10000
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_runs WHERE state='running'"
        ),
        200
    );
}

#[tokio::test]
async fn auth_blocks_remote_reads_until_revision_change_but_never_resumes_a_user_pause() {
    let (_dir, core) = fixture();
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 3));
    apply(&core, &t.account_id, Enable);
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        let first = runs::claim(db).unwrap().unwrap();
        let revision: u32 = db
            .query_row(
                "SELECT revision FROM accounts WHERE id=?1",
                [&t.account_id],
                |r| r.get(0),
            )
            .unwrap();
        first
            .defer_download(db, "authentication", revision, Utc::now())
            .unwrap();
        let another = runs::claim(db).unwrap().unwrap();
        assert!(another.wait_if_limited(db).unwrap());
        assert_eq!(
            scheduler::blocked(db, &t.account_id, &t.mailbox_source_id)
                .unwrap()
                .unwrap()
                .1,
            "authentication"
        );
    });
    apply(&core, &t.account_id, Pause);
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        db.execute(
            "UPDATE accounts SET revision=revision+1 WHERE id=?1",
            [&t.account_id],
        )
        .unwrap();
        assert!(
            scheduler::blocked(db, &t.account_id, &t.mailbox_source_id)
                .unwrap()
                .is_none()
        );
        assert!(runs::claim(db).unwrap().is_none());
    });
    assert_eq!(
        core.mail_backup_policy(&t.account_id).unwrap().state,
        "paused"
    );
    apply(&core, &t.account_id, Resume);
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        let claim = runs::claim(db).unwrap().unwrap();
        claim.defer(db, "storage", Utc::now()).unwrap();
        assert!(scheduler::writes_paused(db).unwrap());
    });
    let (_tx, rx) = tokio::sync::watch::channel(false);
    assert!(!core.step_mail_backups(rx).await.unwrap());
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_items WHERE state='working'"
        ),
        0
    );
}
#[cfg(unix)]
#[tokio::test]
#[ignore = "holds real synthetic files unreadable across restart for one production backoff"]
async fn two_inaccessible_files_delay_only_their_own_items_across_restart() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let core = managed(dir.path(), secrets.clone());
    let targets = core.with_accounts_for_test(|s| {
        let targets = [MailBackend::Graph, MailBackend::Ews, MailBackend::ImapSmtp]
            .map(|backend| seed_range(s, backend, 60));
        fill(s);
        targets
    });
    let mut paths = Vec::new();
    for (n, t) in targets.iter().take(2).enumerate() {
        let path = core.with_accounts_for_test(|s| {
            let mime =
                format!("From: sender@example.test\r\nSubject: Isolated {n}\r\n\r\nContents {n}");
            let blob = s.body_blobs().put(mime.as_bytes()).unwrap();
            assert_eq!(
                s.storage()
                    .db
                    .execute(
                        "UPDATE message_bodies SET raw_sha256=?1,raw_size=?2 WHERE message_id IN (
                SELECT id FROM messages WHERE account_id=?3 AND uid=1)",
                        params![blob.sha256, blob.size as i64, t.account_id]
                    )
                    .unwrap(),
                1
            );
            s.body_blobs()
                .root_path()
                .join(&blob.sha256[..2])
                .join(blob.sha256)
        });
        let mode = path.metadata().unwrap().permissions();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert!(std::fs::File::open(&path).is_err());
        paths.push((path, mode));
    }
    let jobs = targets
        .iter()
        .map(|t| begin(&core, &t.account_id))
        .collect::<Vec<_>>();
    let started = std::time::Instant::now();
    finish(&core, 250).await;
    for id in jobs.iter().take(2) {
        let run = core.mail_backup_run(id).unwrap();
        assert_eq!((run.saved, run.waiting, run.failed), (59, 1, 0));
        assert_eq!(
            core.mail_backup_failures(id, "").unwrap()[0].reason,
            "fileUnavailable"
        );
    }
    assert_saved(&core, &jobs[2], 60, 60);
    assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 180);
    drop(core);
    let core = managed(dir.path(), secrets);
    core.recover_mail_backups().unwrap();
    finish(&core, 20).await;
    assert_eq!(
        count(&core, "SELECT sum(attempt) FROM mail_backup_items"),
        2
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_blob_holds WHERE owner_kind='item'"
        ),
        2
    );
    let release = std::time::Instant::now();
    for (path, mode) in paths {
        std::fs::set_permissions(&path, mode).unwrap();
    }
    let mut completed = [false; 2];
    timeout(Duration::from_secs(78), async {
        while completed.contains(&false) {
            let delay = core.mail_backup_delay().await.unwrap();
            tokio::time::sleep(delay).await;
            finish(&core, 20).await;
            for (i, job) in jobs.iter().take(2).enumerate() {
                if !completed[i] && core.mail_backup_run(job).unwrap().saved == 60 {
                    completed[i] = true;
                    eprintln!(
                        "{} elapsed={:?}, automatic recovery after release={:?}",
                        ["graph", "ews"][i],
                        started.elapsed(),
                        release.elapsed()
                    );
                }
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        count(&core, "SELECT sum(attempt) FROM mail_backup_items"),
        2
    );
    for id in jobs {
        assert_saved(&core, &id, 60, 60);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fix1_uncached_unparseable_original_remains_exportable() {
    const RAW: &[u8] =
        b"Subject: Broken\r\nContent-Type: multipart/mixed; boundary=absent\r\n\r\nnot a boundary";
    for backend in [MailBackend::ImapSmtp, MailBackend::Ews, MailBackend::Graph] {
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let core = managed(dir.path(), secrets.clone());
        let (base, _requests) = spawn_mock_graph(|req, _| {
            if req.path.ends_with("/oauth/token") {
                return MockReply::json(
                    200,
                    json!({"access_token":"fresh","token_type":"Bearer","expires_in":3600}),
                );
            }
            MockReply::bytes(200, "message/rfc822", RAW.to_vec())
        })
        .await;
        let account = core.with_accounts_for_test(|s| {
            let a = if backend == MailBackend::Graph {
                create_graph_account_expiring_at(s, &base, 1)
            } else {
                create(s, backend)
            };
            seed_account_range(s, a.clone(), backend, 1);
            if backend == MailBackend::Ews {
                s.storage()
                    .db
                    .execute_batch("UPDATE ews_items SET change_key='v2'")
                    .unwrap();
            }
            a
        });
        let (events, _imap) = mpsc::unbounded_channel();
        let (conn, mut calls) = mpsc::unbounded_channel();
        core.body_manager().set_test_connector(conn);
        let (ews, mut reads) = mpsc::unbounded_channel();
        core.body_manager().set_test_ews_fetcher(ews);
        let provider = tokio::spawn(async move {
            match backend {
                MailBackend::ImapSmtp => {
                    let reply = calls.recv().await.unwrap();
                    let (session, _) = reusable_session_with_raw(events, RAW).await;
                    assert!(reply.send(Ok(session)).is_ok());
                }
                MailBackend::Ews => {
                    reads
                        .recv()
                        .await
                        .unwrap()
                        .1
                        .send(Ok(Some(RAW.to_vec())))
                        .unwrap();
                }
                _ => {}
            }
        });
        let run = begin(&core, &account.id);
        timeout(Duration::from_secs(8), drain_backup(&core))
            .await
            .unwrap();
        provider.await.unwrap();
        let status = core.mail_backup_run(&run).unwrap();
        assert_eq!((status.failed, status.saved), (1, 0));
        let (collection,id,version):(String,String,i64)=core.with_accounts_for_test(|s|s.storage().db.query_row("SELECT s.collection_id,c.id,c.version FROM mail_backup_copies c JOIN mail_backup_sources s ON s.id=c.source_id WHERE c.health='unverified'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap());
        let impact = core
            .mail_backup_impact(&account.id, crate::BackupChange::Remove)
            .unwrap();
        assert_eq!(impact.protected, 0);
        core.remove_account_checked(
            RemoveAccountRequest {
                account_id: account.id,
                expected_revision: account.revision,
                confirm_authoritative_destroy: true,
            },
            Some(impact.confirmation),
        )
        .unwrap();
        drop(core);
        let core = managed(dir.path(), secrets);
        let copy = core.read_backup_copy(&collection, &id, version).unwrap();
        assert_eq!(copy.raw, RAW);
        assert!(!copy.complete);
    }
}

#[tokio::test]
async fn fix3_short_limit_defers_sibling_work_but_not_foreground_reads() {
    for attempt in [0, 1] {
        let dir = TempDir::new().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let core = managed(dir.path(), secrets.clone());
        let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 2));
        let run = begin(&core, &t.account_id);
        let (a, m, due) = core.with_accounts_for_test(|s| {
            let db = &mut s.storage_mut().db;
            while runs::register(db).unwrap() {}
            let mut job = runs::claim(db).unwrap().unwrap();
            job.attempt = attempt;
            scheduler::record_limit(db, &job.account, &job.mailbox, Duration::from_secs(1))
                .unwrap();
            let at = Utc::now();
            job.defer(db, "network", at).unwrap();
            let due = (at + chrono::Duration::seconds(if attempt == 0 { 60 } else { 300 }))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            assert!(
                scheduler::limit(db, &job.account, &job.mailbox)
                    .unwrap()
                    .unwrap()
                    < due
            );
            let next = runs::claim(db).unwrap().unwrap();
            assert!(next.wait_if_limited(db).unwrap());
            assert_eq!(
                scheduler::blocked(db, &job.account, &job.mailbox)
                    .unwrap()
                    .unwrap()
                    .0,
                due
            );
            (job.account, job.mailbox, due)
        });
        drop(core);
        let core = managed(dir.path(), secrets.clone());
        core.recover_mail_backups().unwrap();
        core.retry_mail_backup(&run).unwrap();
        assert_eq!(
            core.mail_backup_run(&run).unwrap().retry_at,
            Some(due.clone())
        );
        core.with_accounts_for_test(|s| {
            assert_eq!(
                scheduler::blocked(&s.storage().db, &a, &m)
                    .unwrap()
                    .unwrap()
                    .0,
                due
            )
        });
    }
}

#[tokio::test]
async fn stale_authentication_after_credential_change_requeues_only_the_matching_lease() {
    let (_dir, core) = fixture();
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 3));
    apply(&core, &t.account_id, Enable);
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        let first = runs::claim(db).unwrap().unwrap();
        let old: u32 = db
            .query_row(
                "SELECT revision FROM accounts WHERE id=?1",
                [&t.account_id],
                |r| r.get(0),
            )
            .unwrap();
        db.execute(
            "UPDATE accounts SET revision=revision+1 WHERE id=?1",
            [&t.account_id],
        )
        .unwrap();
        assert!(!scheduler::current_connection(db, &first.account, &first.mailbox, old).unwrap());
        assert!(!scheduler::current_connection(db, &first.account, "replaced", old + 1).unwrap());
        first
            .defer_download(db, "authentication", old, Utc::now())
            .unwrap();
        assert!(
            scheduler::blocked(db, &t.account_id, &t.mailbox_source_id)
                .unwrap()
                .is_none()
        );
        let (state, attempt, due): (String, u32, String) = db
            .query_row(
                "SELECT state,attempt,due_at FROM mail_backup_items WHERE id=?1",
                [&first.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (state.as_str(), attempt, due.as_str()),
            ("queued", first.attempt, "")
        );
        let next = runs::claim(db).unwrap().unwrap();
        assert!(!next.wait_if_limited(db).unwrap());
        first
            .defer_download(db, "authentication", old + 1, Utc::now())
            .unwrap();
        assert!(next.valid(db).unwrap());
        assert!(
            scheduler::blocked(db, &first.account, &first.mailbox)
                .unwrap()
                .is_none()
        );
        next.defer_download(db, "authentication", old + 1, Utc::now())
            .unwrap();
        assert_eq!(
            scheduler::blocked(db, &first.account, &first.mailbox)
                .unwrap()
                .unwrap()
                .1,
            "authentication"
        );
    });
}

#[tokio::test]
async fn stale_authentication_from_prefetch_never_blocks_current_credentials() {
    use crate::mail::BodyFailureCode::Authentication;
    let (_dir, core) = fixture();
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 1));
    core.with_accounts_for_test(|s| {
        let db = &s.storage().db;
        let old: u32 = db
            .query_row(
                "SELECT revision FROM accounts WHERE id=?1",
                [&t.account_id],
                |r| r.get(0),
            )
            .unwrap();
        db.execute(
            "UPDATE accounts SET revision=revision+1 WHERE id=?1",
            [&t.account_id],
        )
        .unwrap();
        let record = |revision| {
            scheduler::record_window_failure(
                db,
                &t.account_id,
                &t.mailbox_source_id,
                Authentication,
                revision,
            )
            .unwrap()
        };
        let blocked = || scheduler::blocked(db, &t.account_id, &t.mailbox_source_id).unwrap();
        record(Some(old));
        record(None);
        assert!(blocked().is_none());
        record(Some(old + 1));
        assert_eq!(blocked().unwrap().1, "authentication");
    });
}
