use super::*;

fn identified(sizes: &[Option<u32>]) -> Fixture {
    let f = fixture(sizes);
    f.service.lock().unwrap().storage().db.execute_batch(
        "INSERT INTO message_provider_identities(message_id,account_id,mailbox_source_id,kind,value)
         SELECT id,account_id,mailbox_source_id,'imap_emailid','Exact' FROM messages;"
    ).unwrap();
    f
}

async fn prime(f: &mut Fixture) {
    let job = fetch(f, 0);
    let request = connection(f).await;
    let (session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(job).await.unwrap());
    server.await.unwrap();
}

fn path(f: &Fixture, index: usize) -> std::path::PathBuf {
    let service = f.service.lock().unwrap();
    let identity = service.body_identity(&f.messages[index]).unwrap();
    let reference = service.storage().body_raw(&identity).unwrap().unwrap();
    service
        .body_blobs()
        .root_path()
        .join(&reference.sha256[..2])
        .join(&reference.sha256)
}

#[tokio::test]
async fn independent_deliveries_reuse_the_verified_original_without_network() {
    let mut f = identified(&[None, None]);
    prime(&mut f).await;
    let id = f.messages[1].clone();
    let job = f.manager.fetch_full(id.clone());
    let detail = tokio::select! {
        result=job=>result.unwrap(),
        _=f.connections.recv()=>panic!("second delivery attempted a network request"),
    };
    assert_ready(&detail);
    assert_eq!(detail.summary.id, id);
    assert_eq!(path(&f, 0), path(&f, 1));
    let service = f.service.lock().unwrap();
    let db = &service.storage().db;
    assert_eq!(
        db.query_row("SELECT count(*) FROM message_bodies", [], |r| r
            .get::<_, u32>(0))
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn estimate_combines_requests_and_distinguishes_an_unpinned_cache() {
    let mut f = identified(&[Some(1024), Some(1024)]);
    let estimate = |f: &Fixture| {
        f.service
            .lock()
            .unwrap()
            .storage()
            .offline_estimate(&f.target.folder_id, None)
            .unwrap()
    };
    let before = estimate(&f);
    assert_eq!(
        (before.total, before.pending, before.estimated_bytes),
        (2, 2, 1024)
    );
    prime(&mut f).await;
    let after = estimate(&f);
    assert_eq!(
        (after.ready, after.pending, after.estimated_bytes),
        (0, 2, 0)
    );
    assert!(f.connections.try_recv().is_err());
}

#[tokio::test]
async fn corrupted_cache_must_be_verified_and_repaired_before_export() {
    let mut f = fixture(&[None]);
    prime(&mut f).await;
    let original = path(&f, 0);
    std::fs::write(&original, vec![0; RAW.len()]).unwrap();
    let manager = f.manager.clone();
    let id = f.messages[0].clone();
    let mut job = tokio::spawn(async move { manager.fetch_full(id).await });
    let request = tokio::select! {
        _=&mut job=>panic!("corruption did not trigger repair"),
        req=connection(&mut f)=>req,
    };
    let (session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(job).await.unwrap());
    server.await.unwrap();
    assert_eq!(std::fs::read(original).unwrap(), RAW);
}

#[tokio::test]
async fn estimates_distinguish_unknown_sizes_conflicts_and_exact_ids() {
    let f = identified(&[None, Some(0), Some(510)]);
    let svc = f.service.lock().unwrap();
    let db = &svc.storage().db;
    let estimate = || {
        svc.storage()
            .offline_estimate(&f.target.folder_id, None)
            .unwrap()
    };
    db.execute(
        "UPDATE message_provider_identities SET value='exact' WHERE message_id=?1",
        [&f.messages[2]],
    )
    .unwrap();
    let mixed = estimate();
    assert_eq!(
        (
            mixed.fetch_positions,
            mixed.network_requests,
            mixed.estimated_bytes,
            mixed.unknown_size_requests
        ),
        (3, 2, 510, 1)
    );
    db.execute("UPDATE messages SET size=NULL", []).unwrap();
    db.execute(
        "UPDATE message_provider_identities SET conflicted=1 WHERE message_id=?1",
        [&f.messages[0]],
    )
    .unwrap();
    let unknown = estimate();
    assert_eq!(
        (
            unknown.network_requests,
            unknown.estimated_bytes,
            unknown.unknown_size_requests
        ),
        (3, 0, 3)
    );
}

#[tokio::test]
async fn repairs_never_replace_a_corrupt_file_with_different_bytes_or_use_cache_only_network() {
    let mut f = fixture(&[None]);
    prime(&mut f).await;
    let original = path(&f, 0);
    std::fs::write(&original, b"damaged").unwrap();
    let id = f.messages[0].clone();
    f.manager.refresh(id.clone()).await.unwrap();
    assert!(f.connections.try_recv().is_err());
    let manager = f.manager.clone();
    let job = tokio::spawn(async move { manager.fetch_full_outcome(id).await });
    let request = connection(&mut f).await;
    let (session, release, server) = session(1, 7, b"From: other@example.test\r\n\r\nother").await;
    assert!(request.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    assert!(matches!(
        job.await.unwrap().unwrap(),
        FullBodyFetchOutcome::PermanentFailure(BodyFailureCode::Corrupt)
    ));
    server.await.unwrap();
    assert_eq!(std::fs::read(&original).unwrap(), b"damaged");
    assert_eq!(path(&f, 0), original);
    assert_ready(&f.manager.fetch(f.messages[0].clone()).await.unwrap());
}

#[tokio::test]
async fn explicit_refresh_is_serial_and_never_joins_an_ordinary_full_download() {
    let mut f = fixture(&[None]);
    let id = f.messages[0].clone();
    let m = f.manager.clone();
    let start = |mode| m.register(id.clone(), mode, Instant::now());
    let (first, _) = start(ReadMode::Full).await.unwrap().unwrap();
    let request = connection(&mut f).await;
    let (initial, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(initial)).is_ok());
    let (refresh, _) = start(ReadMode::ForceReload).await.unwrap().unwrap();
    let (again, _) = start(ReadMode::ForceReload).await.unwrap().unwrap();
    let (reader, _) = start(ReadMode::Foreground).await.unwrap().unwrap();
    drop(first);
    assert!(f.connections.try_recv().is_err());
    release.send(()).unwrap();
    assert!(matches!(wait_for_body(reader).await, FlightOutcome::Ready));
    server.await.unwrap();
    let request = tokio::select! {_=wait_for_body(refresh)=>panic!("refresh reused the ordinary request"),r=connection(&mut f)=>r};
    let (fresh, release, server) = session(1, 7, b"From: a@example.test\r\n\r\nupdated").await;
    assert!(request.send(Ok(fresh)).is_ok());
    release.send(()).unwrap();
    assert!(matches!(wait_for_body(again).await, FlightOutcome::Ready));
    server.await.unwrap();
    assert_eq!(
        f.manager
            .fetch(f.messages[0].clone())
            .await
            .unwrap()
            .body
            .unwrap()
            .text
            .as_deref(),
        Some("updated")
    );
    assert!(f.connections.try_recv().is_err());
    assert!(f.manager.shared.flights.lock().unwrap().messages.is_empty());
}

#[tokio::test]
async fn three_positions_share_failure_budget_and_can_each_cancel() {
    let mut f = identified(&[None, None, None]);
    let mut readers = Vec::new();
    for id in &f.messages {
        readers.push(
            f.manager
                .register(id.clone(), ReadMode::Full, Instant::now())
                .await
                .unwrap()
                .unwrap()
                .0,
        );
    }
    let req = connection(&mut f).await;
    drop(readers.remove(0));
    assert!(req.send(Err(ImapError::Timeout)).is_ok());
    for _ in 1..MAX_BODY_FETCH_ATTEMPTS {
        assert!(
            connection(&mut f)
                .await
                .send(Err(ImapError::Timeout))
                .is_ok()
        );
    }
    for reader in readers {
        tokio::select! {
            result=wait_for_body(reader)=>assert!(matches!(result,FlightOutcome::RecordedFailure(BodyFailureCode::Network, _))),
            _=f.connections.recv()=>panic!("a second waiter restarted the shared retry budget"),
        }
    }
    assert!(f.manager.shared.flights.lock().unwrap().messages.is_empty());
}

#[tokio::test]
async fn conflicting_refresh_quarantines_the_number_and_keeps_original_bytes() {
    let mut f = identified(&[None, None]);
    prime(&mut f).await;
    let id = f.messages[0].clone();
    let manager = f.manager.clone();
    let job = tokio::spawn(async move { manager.refetch(id).await });
    let request = connection(&mut f).await;
    let (session, release, server) = session(1, 7, b"From: other@example.test\r\n\r\nother").await;
    assert!(request.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    let detail = finished(job).await.unwrap();
    server.await.unwrap();
    assert_eq!(detail.body_failure, Some(BodyFailureCode::Corrupt));
    assert_eq!(std::fs::read(path(&f, 0)).unwrap(), RAW);
    let service = f.service.lock().unwrap();
    for id in &f.messages {
        let p = service
            .storage()
            .original_plan(&service.body_identity(id).unwrap())
            .unwrap();
        if id == &f.messages[0] {
            assert!(p.key.is_none());
        } else {
            assert!(p.local.is_none());
        }
    }
}

#[tokio::test]
async fn cancel_all_positions_releases_the_source_and_all_indexes() {
    let mut f = identified(&[None, None, None]);
    let mut readers = Vec::new();
    for id in &f.messages {
        readers.push(
            f.manager
                .register(id.clone(), ReadMode::Full, Instant::now())
                .await
                .unwrap()
                .unwrap()
                .0,
        );
    }
    let req = connection(&mut f).await;
    drop(readers);
    // Index removal is serialized with new subscribers. Transport teardown
    // completes when the async worker resumes after that blocking section.
    wait_until(|| req.is_closed() && f.manager.shared.flights.lock().unwrap().messages.is_empty())
        .await;
    for i in 0..3 {
        assert_eq!(state(&f, i), BodyState::Missing);
    }
}

#[tokio::test]
async fn three_positions_one_wire_request_with_independent_delivery_and_cancellation() {
    let mut f = identified(&[None, None, None]);
    let mut readers = Vec::new();
    for id in &f.messages {
        readers.push(
            f.manager
                .register(id.clone(), ReadMode::Full, Instant::now())
                .await
                .unwrap()
                .unwrap()
                .0,
        );
    }
    let request = connection(&mut f).await;
    let (session, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(session)).is_ok());
    drop(readers.pop());
    wait_until(|| state(&f, 2) == BodyState::Missing).await;
    release.send(()).unwrap();
    for waiter in readers {
        tokio::select! {
            r=wait_for_body(waiter)=>assert!(matches!(r,FlightOutcome::Ready)),
            _=f.connections.recv()=>panic!("duplicate download"),
        }
    }
    server.await.unwrap();
    assert_eq!(path(&f, 0), path(&f, 1));
    assert_eq!(state(&f, 2), BodyState::Missing);
    assert!(f.manager.shared.flights.lock().unwrap().messages.is_empty());
}

#[tokio::test]
async fn stale_source_discards_late_content_and_restarts_from_the_surviving_delivery() {
    let mut f = identified(&[None, None]);
    let (first, _) = f
        .manager
        .register(f.messages[0].clone(), ReadMode::Full, Instant::now())
        .await
        .unwrap()
        .unwrap();
    let request = connection(&mut f).await;
    let (client, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(client)).is_ok());
    let (reader, _) = f
        .manager
        .register(f.messages[1].clone(), ReadMode::Full, Instant::now())
        .await
        .unwrap()
        .unwrap();
    {
        let mut service = f.service.lock().unwrap();
        let tx = service.storage_mut().db.transaction().unwrap();
        crate::storage::moves::isolate_for_test(&tx, "held", &f.messages[0]);
        tx.commit().unwrap();
    }
    release.send(()).unwrap();
    assert!(matches!(wait_for_body(first).await, FlightOutcome::Err(_)));
    server.await.unwrap();
    let request = connection(&mut f).await;
    let (client, release, server) = session(2, 7, RAW).await;
    assert!(request.send(Ok(client)).is_ok());
    release.send(()).unwrap();
    assert!(matches!(wait_for_body(reader).await, FlightOutcome::Ready));
    server.await.unwrap();
    assert_eq!(state(&f, 1), BodyState::Ready);
}

#[tokio::test]
async fn losing_the_last_original_after_render_reselects_the_requested_delivery() {
    let mut f = identified(&[None, None]);
    prime(&mut f).await;
    let service = f.service.clone();
    let folder = f.target.folder_id.clone();
    *f.manager.shared.before_reuse.lock().unwrap() = Some(Box::new(move || {
        service
            .lock()
            .unwrap()
            .offline_clear_folder(&folder)
            .unwrap();
    }));
    let mut job = fetch(&f, 1);
    let request = tokio::select! {
        _=&mut job=>panic!("stale reference stranded the reader"),
        req=connection(&mut f)=>req,
    };
    let (client, release, server) = session(2, 7, RAW).await;
    assert!(request.send(Ok(client)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(job).await.unwrap());
    server.await.unwrap();
    assert_eq!(state(&f, 0), BodyState::Missing);
    assert_eq!(state(&f, 1), BodyState::Ready);
}

#[tokio::test]
async fn subscriber_arriving_during_retirement_keeps_the_original_task() {
    let mut f = fixture(&[None]);
    let id = f.messages[0].clone();
    let (first, _) = f
        .manager
        .register(id.clone(), ReadMode::Full, Instant::now())
        .await
        .unwrap()
        .unwrap();
    let request = connection(&mut f).await;
    let (token, sender, replacement) = {
        let flights = f.manager.shared.flights.lock().unwrap();
        let flight = flights.messages.get(&id).unwrap();
        drop(first);
        (
            flight.token.clone(),
            flight.result.clone(),
            flight.result.subscribe(),
        )
    };
    assert!(!retire_unobserved(&f.manager.shared, &token, sender).await);
    let (client, release, server) = session(1, 7, RAW).await;
    assert!(request.send(Ok(client)).is_ok());
    release.send(()).unwrap();
    assert!(matches!(
        wait_for_body(replacement).await,
        FlightOutcome::Ready
    ));
    server.await.unwrap();
    assert_eq!(state(&f, 0), BodyState::Ready);
}

#[tokio::test]
async fn three_labels_one_ten_mib_original_pins_restart_and_final_collection() {
    use crate::storage::offline::NetworkScope;
    const SIZE: u32 = 10 * 1024 * 1024;
    let mut f = fixture_at(&[Some(SIZE); 3], "imap.gmail.com");
    let mut folders = vec![f.target.folder_id.clone()];
    {
        let mut service = f.service.lock().unwrap();
        for (i, name) in [(1, "Work"), (2, "Contracts")] {
            let id = Uuid::new_v4().to_string();
            service.storage().db.execute("INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at,origin)
                SELECT ?2,account_id,mailbox_source_id,?3,?3,'other',1,'[]',1,1,synced_at,'remote' FROM folders WHERE id=?1",
                rusqlite::params![folders[0], id, name]).unwrap();
            let target = SyncTarget {
                folder_id: id.clone(),
                ..f.target.clone()
            };
            service.ensure_generation(&target, "2026-09-19").unwrap();
            service
                .storage()
                .db
                .execute(
                    "UPDATE messages SET folder_id=?2 WHERE id=?1",
                    [&f.messages[i], &id],
                )
                .unwrap();
            folders.push(id);
        }
        service.storage().db.execute_batch("
            INSERT INTO message_provider_identities(message_id,account_id,mailbox_source_id,kind,value)
            SELECT id,account_id,mailbox_source_id,'gmail_message_id','900001' FROM messages;").unwrap();
        let mut scope = NetworkScope::default();
        let mut total = (0, 0, 0);
        for folder in &folders {
            service
                .set_folder_preferences(&crate::mail::FolderPreferencePatch {
                    folder_id: folder.clone(),
                    keep_offline: Some(true),
                    ..Default::default()
                })
                .unwrap();
            let spec = service.offline_folder_spec(folder).unwrap().unwrap();
            let mut m = service
                .storage()
                .offline_folder_metrics_scoped(&spec)
                .unwrap();
            scope
                .count(&service.storage().db, folder, None, &mut m, |_| false)
                .unwrap();
            total.0 += m.fetch_positions;
            total.1 += m.network_requests;
            total.2 += m.estimated_bytes;
        }
        assert_eq!(total, (3, 1, u64::from(SIZE)));
    }
    let mut waiters = vec![];
    for id in &f.messages {
        waiters.push(
            f.manager
                .register(id.clone(), ReadMode::Offline { pin: true }, Instant::now())
                .await
                .unwrap()
                .unwrap()
                .0,
        );
    }
    let request = tokio::select! {r=connection(&mut f)=>r, _=wait_for_body(waiters[0].clone())=>panic!("early result {:?}",f.diagnostics.lock().unwrap())};
    let mut raw=b"From: a@example.test\r\nSubject: Contract\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=test.bin\r\n\r\n".to_vec();
    raw.resize(SIZE as usize, b'X');
    let (client, release, server) = session_with_updates(1, 7, 7, raw, "").await;
    assert!(request.send(Ok(client)).is_ok());
    release.send(()).unwrap();
    for waiter in waiters {
        tokio::select! {
            result=wait_for_body(waiter)=>assert!(matches!(result,FlightOutcome::Ready)),
            _=f.connections.recv()=>panic!("duplicate download"),
        }
    }
    server.await.unwrap();
    let file = path(&f, 0);
    assert_eq!(file, path(&f, 1));
    assert_eq!(file, path(&f, 2));
    assert_eq!(file.metadata().unwrap().len(), u64::from(SIZE));
    let directory = f._directory;
    drop(f.manager);
    let mut service = Arc::try_unwrap(f.service)
        .ok()
        .unwrap()
        .into_inner()
        .unwrap();
    for folder in &folders {
        let metrics = service.storage().offline_estimate(folder, None).unwrap();
        assert_eq!(
            (metrics.ready, metrics.pending, metrics.estimated_bytes),
            (1, 0, 0)
        );
    }
    let summary = service.offline_storage_summary().unwrap();
    assert_eq!(
        (summary.total_messages, summary.total_bytes),
        (3, u64::from(SIZE))
    );
    service.offline_clear_folder(&folders[0]).unwrap();
    assert_eq!(
        service
            .storage_mut()
            .prune_retired_blob_stats(0, 100)
            .unwrap(),
        (0, 0)
    );
    drop(service);
    let mut service =
        AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
    let blob = service.export_message_blob(&f.messages[1]).unwrap();
    assert_eq!(
        service.read_export_blob(&blob).unwrap().len(),
        SIZE as usize
    );
    assert_eq!(
        service.offline_storage_summary().unwrap().total_bytes,
        u64::from(SIZE)
    );
    service.offline_clear_folder(&folders[1]).unwrap();
    assert_eq!(
        service
            .storage_mut()
            .prune_retired_blob_stats(0, 100)
            .unwrap(),
        (0, 0)
    );
    assert!(file.is_file());
    service.offline_clear_folder(&folders[2]).unwrap();
    assert_eq!(
        service
            .storage_mut()
            .prune_retired_blob_stats(0, 100)
            .unwrap(),
        (1, u64::from(SIZE))
    );
    assert!(!file.exists());
}

#[tokio::test]
async fn ews_read_and_export_share_one_request_and_reject_a_changed_key() {
    use crate::sync::ews::tests::{emails, fixture_with_ews, item, store};
    for stale in [false, true] {
        let mut f = fixture_with_ews(Some("https://127.0.0.1:1/EWS/Exchange.asmx"));
        let remote = item("contract", f.now);
        store(&mut f, &[remote], false);
        let id = emails(&f).remove(0).id;
        let service = Arc::new(Mutex::new(f.service));
        let manager = BodyManager::new(&service, Handle::current(), None);
        let (connector, mut imap) = mpsc::unbounded_channel();
        manager.set_test_connector(connector);
        let (send, mut ews) = mpsc::unbounded_channel();
        manager.set_test_ews_fetcher(send);
        let (reader, _) = manager
            .register(id.clone(), ReadMode::Foreground, Instant::now())
            .await
            .unwrap()
            .unwrap();
        let (_, reply) = timeout(Duration::from_secs(3), ews.recv())
            .await
            .unwrap()
            .unwrap();
        let (export, _) = manager
            .register(id.clone(), ReadMode::Full, Instant::now())
            .await
            .unwrap()
            .unwrap();
        if stale {
            service
                .lock()
                .unwrap()
                .storage()
                .db
                .execute("UPDATE ews_items SET change_key='later'", [])
                .unwrap();
        }
        reply.send(Ok(Some(RAW.to_vec()))).unwrap();
        for waiter in [reader, export] {
            assert_eq!(
                matches!(wait_for_body(waiter).await, FlightOutcome::Ready),
                !stale
            );
        }
        assert_eq!(
            service.lock().unwrap().export_message_blob(&id).is_ok(),
            !stale
        );
        service
            .lock()
            .unwrap()
            .storage()
            .db
            .execute("DELETE FROM ews_items", [])
            .unwrap();
        assert!(manager.fetch_full(id).await.is_err());
        assert!(ews.try_recv().is_err() && imap.try_recv().is_err());
    }
}

#[tokio::test]
async fn missing_borrowed_blob_is_repaired_from_the_requested_position_once() {
    let mut f = identified(&[None, None]);
    prime(&mut f).await;
    let original = path(&f, 0);
    std::fs::remove_file(&original).unwrap();
    let mut job = fetch(&f, 1);
    let request = tokio::select! {
        _ = &mut job => panic!("missing original was not repaired"),
        request = connection(&mut f) => request,
    };
    let (client, release, server) = session(2, 7, RAW).await;
    assert!(request.send(Ok(client)).is_ok());
    release.send(()).unwrap();
    assert_ready(&finished(job).await.unwrap());
    server.await.unwrap();
    assert_eq!(path(&f, 1), original);
    assert_eq!(std::fs::read(original).unwrap(), RAW);
    assert!(f.connections.try_recv().is_err());
}

#[tokio::test]
async fn isolation_releases_a_stalled_reader_without_waiting_for_the_server() {
    let mut f = identified(&[None, None]);
    let (first, _) = f
        .manager
        .register(f.messages[0].clone(), ReadMode::Full, Instant::now())
        .await
        .unwrap()
        .unwrap();
    let stalled = connection(&mut f).await;
    let (second, _) = f
        .manager
        .register(f.messages[1].clone(), ReadMode::Full, Instant::now())
        .await
        .unwrap()
        .unwrap();
    {
        let mut service = f.service.lock().unwrap();
        let tx = service.storage_mut().db.transaction().unwrap();
        crate::storage::moves::isolate_for_test(&tx, "held", &f.messages[0]);
        tx.commit().unwrap();
    }
    f.manager.retire_moved(&f.account.id);
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(5), wait_for_body(first))
            .await
            .unwrap(),
        FlightOutcome::Err(_)
    ));
    drop(stalled);
    let request = connection(&mut f).await;
    let (client, release, server) = session(2, 7, RAW).await;
    assert!(request.send(Ok(client)).is_ok());
    release.send(()).unwrap();
    assert!(matches!(wait_for_body(second).await, FlightOutcome::Ready));
    server.await.unwrap();
}

#[tokio::test]
async fn joined_backup_observes_the_readers_actual_connection_revision() {
    let mut f = fixture(&[None]);
    let id = f.messages[0].clone();
    let m = f.manager.clone();
    let (reader, _) = m
        .register(id.clone(), ReadMode::Full, Instant::now())
        .await
        .unwrap()
        .unwrap();
    let request = connection(&mut f).await;
    let backup = tokio::spawn(async move { m.backup_original(id).await });
    wait_until(|| {
        f.manager
            .shared
            .flights
            .lock()
            .unwrap()
            .messages
            .get(&f.messages[0])
            .is_some_and(|f| f.result.receiver_count() == 2)
    })
    .await;
    assert!(
        request
            .send(Err(ImapError::Authentication("fixture".into())))
            .is_ok()
    );
    let revision = f.account.revision;
    assert!(
        matches!(wait_for_body(reader).await,FlightOutcome::RecordedFailure(BodyFailureCode::Authentication, rev) if rev == revision)
    );
    assert_eq!(
        backup.await.unwrap().unwrap(),
        FullBodyFetchOutcome::TransientFailure(BodyFailureCode::Authentication, revision)
    );
    assert!(f.connections.try_recv().is_err());
}
