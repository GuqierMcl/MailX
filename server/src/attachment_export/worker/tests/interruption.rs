use super::*;

#[tokio::test]
async fn one_large_core_chunk_stops_after_cancellation() {
    let data = vec![5; 3 * 1024 * 1024];
    let mut written = vec![];
    let mut checks = 0;
    let mut sink = Sink {
        file: &mut written,
        error: None,
        check: &mut || {
            checks += 1;
            if checks == 1 {
                Ok(())
            } else {
                Err(Failure::Conflict)
            }
        },
    };
    assert!(sink.on_chunk(&data).await.is_err());
    assert_eq!(sink.error, Some(Failure::Conflict));
    assert_eq!(written, &data[..64 * 1024]);
}

fn enqueue_targets(service: &Service, names: &[&str], independent: bool) -> Result<()> {
    let mut inputs = vec![];
    for name in names {
        let d = service.root()?.create(name)?;
        service.db(|db| {
            db.execute(
                "INSERT INTO attachment_export_directories VALUES (?,?)",
                params![d.id, d.path],
            )?;
            Ok(())
        })?;
        inputs.push(Input {
            account: "owner".into(),
            email: "deleted".into(),
            attachment: "gone:1".into(),
            base: "a.txt".into(),
            folder: d.id,
            independent,
            follow: false,
            source: None,
            original: None,
        });
    }
    service.db(|db| jobs::enqueue(db, "job", "fp", &inputs, false))
}

#[tokio::test]
async fn expired_backup_at_read_time_is_a_changed_source() {
    let data = instance_dir();
    let config = ServerConfig::from_lookup(|key| {
        (key == "MAILX_DATA_DIR").then(|| data.path().to_string_lossy().into_owned())
    })
    .unwrap();
    let state = AppState::new(config).unwrap();
    let _session = state.test_owner().await;
    let runtime = state.ready_runtime().unwrap();
    // Exercise the read itself, after the worker's initial eligibility check.
    let item = Item {
        id: 1,
        job: "job".into(),
        input: Input {
            account: "backup:source".into(),
            email: "gone".into(),
            attachment: "backup:1".into(),
            base: "invoice.txt".into(),
            folder: "archive".into(),
            follow: false,
            independent: false,
            source: None,
            original: None,
        },
        pending: None,
        backup: Some(mailx_core::BackupCopyRef {
            collection_id: "collection".into(),
            source_id: "source".into(),
            source_version: 1,
            copy_id: "gone".into(),
            version: 1,
        }),
        cancelling: false,
    };
    let mut bytes = Vec::new();
    let mut interrupt = Interrupt::new(&state.exports);
    assert_eq!(
        item.stream(&runtime, &mut bytes, &mut interrupt),
        Err(Failure::Changed)
    );
    assert!(bytes.is_empty());
}

#[tokio::test]
async fn recovery_skips_lost_sources_and_retries_conflicting_names() -> Result<()> {
    let data = instance_dir();
    let root = instance_dir();
    let config = ServerConfig::from_lookup(|key| match key {
        "MAILX_DATA_DIR" => Some(data.path().to_string_lossy().into_owned()),
        "MAILX_EXPORT_DIR" => Some(root.path().to_string_lossy().into_owned()),
        _ => None,
    })
    .unwrap();
    let state = AppState::new(config).unwrap();
    let _session = state.test_owner().await;
    let runtime = state.ready_runtime().unwrap();
    let service = &state.exports;
    let guard = service.worker.exclusive.lock().await;
    enqueue_targets(service, &["first", "second", "last"], true)?;
    for _ in 0..2 {
        let item = service.db(Item::claim)?.unwrap();
        let dir = service.directory(&item.input.folder)?;
        let mut staged = dir.stage()?;
        staged.write_all(b"source")?;
        let p = staged.publish(
            "a.txt",
            |p| item.try_reserve(service, p),
            |w| item.record(service, w),
        )?;
        service.db(|db| item.complete(db, Ok(Outcome::New(p))))?;
    }
    std::fs::remove_file(root.path().join("second/a.txt"))?;
    let last = root.path().join("last");
    let moved = root.path().join("moved");
    std::fs::write(last.join("a.txt"), b"other")?;
    let item = service.db(Item::claim)?.unwrap();
    let target = service.directory(&item.input.folder)?;
    let mut stage = target.stage()?;
    stage.write_all(b"source")?;
    let result = stage.publish(
        "a.txt",
        |p| {
            if p.name == "a (1).txt" {
                std::fs::rename(&last, &moved)?;
            }
            item.try_reserve(service, p)
        },
        |w| item.record(service, w),
    );
    assert!(matches!(result, Err(Failure::Offline)));
    assert_eq!(item.discard_failed_write(service), Err(Failure::Offline));
    service.db(|db| item.complete(db, result.map(Outcome::New)))?;
    std::fs::rename(moved, &last)?;
    service.db(|db| {
        let sql =
            "SELECT json_type(pending,'$.writing') IS 'text' AND status='waiting' FROM attachment_export_items WHERE id=?";
        assert!(db.query_row(sql, [item.id], |r| r.get::<_, bool>(0))?);
        db.execute(
            "UPDATE attachment_export_items SET wake=0 WHERE id=?",
            [item.id],
        )?;
        Ok(())
    })?;
    // The latest saved file and the source message are unavailable. The first
    // destination still contains a verified copy from this exact request.
    assert!(service.process(&runtime)?);
    assert_eq!(std::fs::read(last.join("a.txt"))?, b"other");
    assert_eq!(std::fs::read(last.join("a (1).txt"))?, b"source");
    assert_eq!(std::fs::read_dir(&last)?.count(), 2);
    drop(guard);
    drop(runtime);
    assert!(state.shutdown().await);
    Ok(())
}

#[tokio::test]
async fn interrupted_collision_does_not_claim_a_user_hard_link() -> Result<()> {
    for fail_journal in [false, true] {
        collision_before_cleanup(fail_journal).await?;
    }
    Ok(())
}

async fn collision_before_cleanup(fail_journal: bool) -> Result<()> {
    let data = instance_dir();
    let root = instance_dir();
    let config = ServerConfig::from_lookup(|key| match key {
        "MAILX_DATA_DIR" => Some(data.path().to_string_lossy().into_owned()),
        "MAILX_EXPORT_DIR" => Some(root.path().to_string_lossy().into_owned()),
        _ => None,
    })
    .unwrap();
    let state = AppState::new(config).unwrap();
    let _session = state.test_owner().await;
    let service = &state.exports;
    let guard = service.worker.exclusive.lock().await;
    let runtime = state.ready_runtime().unwrap();
    enqueue_targets(service, &["source", "target"], false)?;
    let first = service.db(Item::claim)?.unwrap();
    let source = service.directory(&first.input.folder)?;
    let mut stage = source.stage()?;
    stage.write_all(b"payload")?;
    let saved = stage.publish(
        "a.txt",
        |p| first.try_reserve(service, p),
        |w| first.record(service, w),
    )?;
    let stamp = saved.stamp.clone();
    service.db(|db| first.complete(db, Ok(Outcome::New(saved))))?;
    let original = root.path().join("source/a.txt");
    let user_file = root.path().join("target/a.txt");
    std::fs::hard_link(&original, &user_file)?;
    let item = service.db(Item::claim)?.unwrap();
    let target = service.directory(&item.input.folder)?;
    let stage = target.duplicate(
        &source,
        "a.txt",
        &stamp,
        false,
        |w| item.record(service, w),
        || Ok(()),
    )?;
    let result = stage.publish(
        "a.txt",
        |p| {
            if p.name == "a.txt" {
                item.try_reserve(service, p)
            } else {
                Err(Failure::Offline)
            }
        },
        |w| {
            if fail_journal {
                Err(Failure::Storage)
            } else {
                item.record(service, w)
            }
        },
    );
    // A failed journal transition must also leave the temporary name intact.
    let failure = if fail_journal {
        Failure::Unverified
    } else {
        Failure::Offline
    };
    assert_eq!(result.unwrap_err(), failure);
    assert_eq!(
        user_file.metadata()?.nlink(),
        if fail_journal { 3 } else { 2 }
    );
    // Resume at this boundary, before the failed item commits.
    assert!(service.process(&runtime)?);
    let registered = service.db(|db| Location::load(db, 2))?;
    assert_eq!(registered.name, "a (1).txt");
    assert_eq!(original.metadata()?.ino(), user_file.metadata()?.ino());
    assert_eq!(user_file.metadata()?.nlink(), 3);
    assert_eq!(std::fs::read_dir(root.path().join("target"))?.count(), 2);
    state.begin_shutdown();
    drop(guard);
    drop(runtime);
    assert!(state.shutdown().await);
    Ok(())
}

#[tokio::test]
async fn shutdown_during_directory_probe_does_not_take_the_next_item() -> Result<()> {
    let data = instance_dir();
    let root = instance_dir();
    let config = ServerConfig::from_lookup(|key| match key {
        "MAILX_DATA_DIR" => Some(data.path().to_string_lossy().into_owned()),
        "MAILX_EXPORT_DIR" => Some(root.path().to_string_lossy().into_owned()),
        _ => None,
    })
    .unwrap();
    let state = AppState::new(config.clone()).unwrap();
    let service = &state.exports;
    let guard = service.worker.exclusive.lock().await;
    let dir = service.root()?.create("target")?;
    let next=service.db(|db|{
        db.execute("INSERT INTO attachment_export_directories VALUES (?,?)",params![dir.id,dir.path])?;
        db.execute("INSERT INTO attachment_export_jobs VALUES ('j','x',1,0,NULL)",[])?;
        db.execute("INSERT INTO attachment_export_items(job,account,email,attachment,base,folder,follow_default,independent,status) VALUES('j','m','e','p','x',?,0,0,'queued')",[&dir.id])?;
        Ok(Next::select(db)?.unwrap())
    })?;
    let mut interrupt = Interrupt::new(service);
    state.begin_shutdown();
    assert_eq!(interrupt.check(next.id), Err(Failure::Busy));
    assert!(service.claim_after_probe(&next)?.is_none());
    assert_eq!(std::fs::read_dir(root.path().join("target"))?.count(), 0);
    drop(guard);
    assert!(state.shutdown().await);
    drop(state);
    let restored = AppState::new(config).unwrap();
    let item = restored.exports.claim_after_probe(&next)?.unwrap();
    assert_eq!(item.id, next.id);
    assert!(restored.shutdown().await);
    Ok(())
}

#[tokio::test]
async fn verified_numbered_rename_retires_only_its_previous_owner() -> Result<()> {
    let data = instance_dir();
    let root = instance_dir();
    let config = ServerConfig::from_lookup(|key| match key {
        "MAILX_DATA_DIR" => Some(data.path().to_string_lossy().into_owned()),
        "MAILX_EXPORT_DIR" => Some(root.path().to_string_lossy().into_owned()),
        _ => None,
    })
    .unwrap();
    let state = AppState::new(config).unwrap();
    let _session = state.test_owner().await;
    let runtime = state.ready_runtime().unwrap();
    let service = &state.exports;
    let guard = service.worker.exclusive.lock().await;
    let d = service.root()?.create("target")?;
    let dir = service.root()?.child("target")?;
    let input = |attachment: &str| Input {
        account: "m".into(),
        email: "e".into(),
        attachment: attachment.into(),
        base: "a.txt".into(),
        folder: d.id.clone(),
        follow: false,
        independent: false,
        source: None,
        original: None,
    };
    service.db(|db| {
        db.execute(
            "INSERT INTO attachment_export_directories VALUES (?,?)",
            params![d.id, d.path],
        )?;
        jobs::enqueue(
            db,
            "job",
            "key",
            &[input("first"), input("second"), input("new")],
            false,
        )
    })?;
    let path = root.path().join("target/a (1).txt");
    for bytes in [b"first".as_slice(), b"second", b"replacement"] {
        let item = service.db(Item::claim)?.unwrap();
        if item.input.attachment == "new" {
            std::fs::remove_file(&path)?;
        }
        let mut staged = dir.stage()?;
        staged.write_all(bytes)?;
        let done = staged.publish(
            "a.txt",
            |p| item.try_reserve(service, p),
            |w| item.record(service, w),
        )?;
        if item.input.attachment == "new" {
            assert_eq!(done.name, "a (1).txt");
            break; // Leave the actual publication journal in place.
        }
        service.db(|db| item.complete(db, Ok(Outcome::New(done))))?;
    }
    let old = service.db(|db| Location::load(db, 2))?;
    assert_eq!(service.check(&old), Err(Failure::Unverified));
    assert!(service.process(&runtime)?);
    assert!(matches!(
        service.db(|db| Location::load(db, 2)),
        Err(Failure::Missing)
    ));
    for (id, expected) in [(1, "first"), (3, "new")] {
        let location = service.db(|db| Location::load(db, id))?;
        service.check(&location)?;
        assert_eq!(location.input.attachment, expected);
    }
    assert_eq!(std::fs::read(path)?, b"replacement");
    assert_eq!(std::fs::read_dir(root.path().join("target"))?.count(), 2);
    state.begin_shutdown();
    drop(guard);
    drop(runtime);
    assert!(state.shutdown().await);
    Ok(())
}

#[tokio::test]
async fn replaced_directory_can_be_shelved_and_cancel_retry_only_cleans_up() -> Result<()> {
    let data = instance_dir();
    let root = instance_dir();
    let config = ServerConfig::from_lookup(|key| match key {
        "MAILX_DATA_DIR" => Some(data.path().to_string_lossy().into_owned()),
        "MAILX_EXPORT_DIR" => Some(root.path().to_string_lossy().into_owned()),
        _ => None,
    })
    .unwrap();
    let state = AppState::new(config).unwrap();
    let session = state.test_owner().await;
    let runtime = state.ready_runtime().unwrap();
    let service = &state.exports;
    let guard = service.worker.exclusive.lock().await;
    enqueue_targets(service, &["work", "cancel"], true)?;
    service.db(|db| {
        db.execute("UPDATE attachment_export_settings SET enabled=1",[])?;
        db.execute("UPDATE attachment_export_items SET pending=?1,status=CASE WHEN id=1 THEN 'running' ELSE 'cancelling' END",
            [json!({"writing":storage::random(),"identity":"test"}).to_string()])?;
        Ok(())
    })?;
    for folder in ["work", "cancel"] {
        std::fs::rename(
            root.path().join(folder),
            root.path().join(format!("old-{folder}")),
        )?;
        std::fs::create_dir(root.path().join(folder))?;
    }
    assert!(service.process(&runtime)?);
    assert!(service.process(&runtime)?);
    assert!(!service.process(&runtime)?);
    let count = |status: &str| {
        service.db(|db| Ok(db.query_row("SELECT count(*) FROM attachment_export_items WHERE status=? AND pending IS NOT NULL",[status], |r|r.get::<_,u32>(0))?))
    };
    assert_eq!(count("failed")?, 2);
    let access = || {
        Extension(Access {
            state: state.clone(),
            session: session.validated(),
            client_ip: "test".into(),
        })
    };
    let path = || axum::extract::Path("job".to_string());
    let selection = |ids: Vec<i64>| Json(serde_json::from_value(json!({"itemIds":ids})).unwrap());
    let _ = shelving::shelve(access(), path(), selection(vec![1, 2])).await?;
    assert_eq!(count("shelved")?, 2);
    std::fs::rename(root.path().join("cancel"), root.path().join("new-cancel"))?;
    std::fs::rename(root.path().join("old-cancel"), root.path().join("cancel"))?;
    let _ = shelving::unshelve(access(), path(), selection(vec![2])).await?;
    let _ = jobs::retry(access(), path(), selection(vec![2])).await?;
    assert_eq!(count("cancelling")?, 1);
    assert!(service.process(&runtime)?);
    assert!(service.db(|db| Ok(db.query_row(
        "SELECT status='cancelled' AND pending IS NULL FROM attachment_export_items WHERE id=2",
        [],
        |r| r.get::<_, bool>(0)
    )?))?);
    state.begin_shutdown();
    drop(guard);
    drop(runtime);
    assert!(state.shutdown().await);
    Ok(())
}

#[tokio::test]
async fn slow_export_drain_does_not_delay_mailbox_shutdown() -> Result<()> {
    let data = instance_dir();
    let root = instance_dir();
    let config = ServerConfig::from_lookup(|key| match key {
        "MAILX_DATA_DIR" => Some(data.path().to_string_lossy().into_owned()),
        "MAILX_EXPORT_DIR" => Some(root.path().to_string_lossy().into_owned()),
        _ => None,
    })
    .unwrap();
    let state = AppState::new(config).unwrap();
    state.test_owner().await;
    let runtime = Arc::downgrade(&state.ready_runtime().unwrap());
    let guard = state.exports.worker.exclusive.lock().await;
    let app = state.clone();
    let shutdown = tokio::spawn(async move { app.shutdown().await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while runtime.upgrade().is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("mailbox should shut down while the export lock is held");
    assert!(!shutdown.is_finished());
    drop(guard);
    assert!(shutdown.await.unwrap());
    Ok(())
}

#[tokio::test]
async fn abandoned_request_keeps_mount_slot_until_io_finishes() -> Result<()> {
    let data = instance_dir();
    let config = ServerConfig::from_lookup(|key| {
        (key == "MAILX_DATA_DIR").then(|| data.path().to_string_lossy().into_owned())
    })
    .unwrap();
    let state = AppState::new(config).unwrap();
    let access = Access {
        state: state.clone(),
        session: state.test_owner().await.validated(),
        client_ip: "test".into(),
    };
    let slots = &state.exports.mount_io;
    let _first = slots.try_acquire().unwrap();
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let request = tokio::spawn(access.clone().on_mount(move |_, _| {
        started.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok(())
    }));
    ready.await.unwrap();
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    assert_eq!(slots.available_permits(), 0);
    let _ = history::summary(Extension(access.clone())).await?;
    assert!(
        tokio::time::timeout(
            Duration::from_millis(20),
            settings::get(Extension(access.clone()))
        )
        .await
        .is_err()
    );
    release.send(()).unwrap();
    let _ = settings::get(Extension(access)).await?;
    assert!(state.shutdown().await);
    Ok(())
}
