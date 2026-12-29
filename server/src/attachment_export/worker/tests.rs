use super::*;
use crate::test_support::instance_dir;

mod interruption;

#[tokio::test]
async fn partial_retry_and_cancel_only_affect_unpublished_locations() {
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
    let service = &state.exports;
    let guard = service.worker.exclusive.lock().await;
    let item = Input {
        account: "test".into(),
        email: "mail".into(),
        attachment: "mail:1".into(),
        base: "a".into(),
        folder: "fake".into(),
        follow: false,
        independent: false,
        source: None,
        original: None,
    };
    service
        .db(|db| {
            db.execute("UPDATE attachment_export_settings SET enabled=1", [])?;
            jobs::enqueue(db, "test", "key", &[item.clone(), item], false)?;
            db.execute(
                "UPDATE attachment_export_items SET status='done' WHERE id=1",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let item = service.db(Item::claim).unwrap().unwrap();
    service
        .db(|db| item.complete(db, Err(Failure::Full)))
        .unwrap();
    let valid = session.validated();
    let access = Access {
        state: state.clone(),
        session: valid,
        client_ip: "unknown".into(),
    };
    let _ = jobs::retry(
        Extension(access.clone()),
        axum::extract::Path("test".into()),
        Json(Default::default()),
    )
    .await
    .unwrap();
    let retried = service.db(Item::claim).unwrap().unwrap();
    assert_eq!(retried.id, item.id);
    let _ = jobs::cancel(
        Extension(access),
        axum::extract::Path("test".into()),
        Json(Default::default()),
    )
    .await
    .unwrap();
    service
        .db(|db| retried.complete(db, Err(Failure::Missing)))
        .unwrap();
    let states: String = service
        .db(|db| {
            Ok(db.query_row(
                "SELECT group_concat(status ORDER BY id) FROM attachment_export_items",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(states, "done,cancelled");
    state.begin_shutdown();
    drop(guard);
    assert!(state.shutdown().await);
}

#[tokio::test]
async fn restart_finishes_journaled_publish_without_rereading_the_message() {
    let data = instance_dir();
    let root = instance_dir();
    let config = || {
        ServerConfig::from_lookup(|key| match key {
            "MAILX_DATA_DIR" => Some(data.path().to_string_lossy().into_owned()),
            "MAILX_EXPORT_DIR" => Some(root.path().to_string_lossy().into_owned()),
            _ => None,
        })
        .unwrap()
    };
    let state = AppState::new(config()).unwrap();
    let session = state.test_owner().await;
    let service = &state.exports;
    let guard = service.worker.exclusive.lock().await;
    let dir = service.root().unwrap();
    let folder = dir.create("ready").unwrap();
    let input = Input {
        account: "synthetic".into(),
        email: "gone".into(),
        attachment: "gone:2".into(),
        base: "test.txt".into(),
        folder: folder.id.clone(),
        follow: true,
        independent: false,
        source: None,
        original: None,
    };
    service
        .db(|db| {
            db.execute(
                "INSERT INTO attachment_export_directories VALUES(?,?)",
                params![folder.id, folder.path],
            )?;
            jobs::enqueue(db, "job", "test", &[input], false)
        })
        .unwrap();
    let item = service.db(Item::claim).unwrap().unwrap();
    let target = dir.child("ready").unwrap();
    std::fs::write(root.path().join("ready/test.txt"), b"prior").unwrap();
    let mut stage = target.stage().unwrap();
    stage.write_all(b"original").unwrap();
    let result = stage.publish(
        "test.txt",
        |p| {
            item.record(service, p)?;
            if p.name == "test (1).txt" {
                // Simulate a share that already performed the rename before the
                // caller receives an error for the now missing temporary name.
                let dest = root.path().join("ready");
                std::fs::rename(dest.join(&p.temp), dest.join(&p.name)).unwrap();
            }
            Ok(true)
        },
        |w| item.record(service, w),
    );
    assert_eq!(result.as_ref().unwrap_err(), &Failure::Unverified);
    service
        .db(|db| item.complete(db, result.map(Outcome::New)))
        .unwrap();
    let access = Access {
        state: state.clone(),
        session: session.validated(),
        client_ip: "unknown".into(),
    };
    let detail = history::detail(
        Extension(access),
        axum::extract::Path("job".into()),
        axum::extract::Query(Default::default()),
    )
    .await
    .unwrap();
    let body = axum::body::to_bytes(detail.into_body(), 4096)
        .await
        .unwrap();
    let detail: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(detail["data"]["items"][0]["name"], "test (1).txt");
    assert_eq!(detail["data"]["items"][0]["error"], "unverified");
    // A failed post-rename check must preserve the journal across retry and restart.
    service
        .db(|db| {
            db.execute(
                "UPDATE attachment_export_items SET status='queued' WHERE id=?",
                [item.id],
            )?;
            let recovered = Item::claim(db)?.unwrap();
            assert!(
                matches!(recovered.pending, Some(Journal::Publish(p)) if p.name == "test (1).txt")
            );
            Ok(())
        })
        .unwrap();
    // Simulate a stop after rename, before the database marks the location complete.
    state.begin_shutdown();
    drop(guard);
    assert!(state.shutdown().await);
    drop(state);
    let mut offline = config();
    offline.export_dir = None;
    let paused = AppState::new(offline).unwrap();
    let waiting: bool = paused
        .exports
        .db(|db| {
            let sql =
                "SELECT status='waiting' AND pending IS NOT NULL FROM attachment_export_items";
            Ok(db.query_row(sql, [], |r| r.get(0))?)
        })
        .unwrap();
    assert!(waiting);
    assert!(paused.shutdown().await);
    drop(paused);
    let restored = AppState::new(config()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let done: bool = restored.exports.db(|db| {
                let sql = "SELECT status='done' AND location IS NOT NULL FROM attachment_export_items";
                Ok(db.query_row(sql, [], |r| r.get(0))?)
            }).unwrap();
            if done { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    assert_eq!(
        std::fs::read_dir(root.path().join("ready"))
            .unwrap()
            .count(),
        2
    );
    assert_eq!(
        std::fs::read(root.path().join("ready/test.txt")).unwrap(),
        b"prior"
    );
    assert_eq!(
        std::fs::read(root.path().join("ready/test (1).txt")).unwrap(),
        b"original"
    );
    assert!(restored.shutdown().await);
}

#[tokio::test]
async fn cancel_preserves_partial_until_restart_and_only_cleans_verified_bytes() -> Result<()> {
    let data = instance_dir();
    let root = instance_dir();
    let config = || {
        ServerConfig::from_lookup(|key| match key {
            "MAILX_DATA_DIR" => Some(data.path().to_string_lossy().into_owned()),
            "MAILX_EXPORT_DIR" => Some(root.path().to_string_lossy().into_owned()),
            _ => None,
        })
        .unwrap()
    };
    let state = AppState::new(config()).unwrap();
    let session = state.test_owner().await;
    let service = &state.exports;
    let guard = service.worker.exclusive.lock().await;
    let folder = service.root()?.create("work")?;
    let dir = service.root()?.child("work")?;
    service.db(|db| {
        db.execute(
            "INSERT INTO attachment_export_directories VALUES(?,?)",
            params![folder.id, folder.path],
        )?;
        jobs::enqueue(
            db,
            "cancel",
            "key",
            &[Input {
                account: "m".into(),
                email: "gone".into(),
                attachment: "gone:2".into(),
                base: "output.txt".into(),
                folder: folder.id,
                follow: false,
                independent: false,
                source: None,
                original: None,
            }],
            false,
        )
    })?;
    let item = service.db(Item::claim)?.unwrap();
    let mut stage = dir.stage()?;
    item.record(service, &stage.writing())?;
    let mut interrupt = Interrupt::new(service);
    let mut sink = Sink {
        file: &mut stage,
        error: None,
        check: &mut || interrupt.check(item.id),
    };
    assert!(sink.on_chunk(b"not yet published").await.is_ok());
    let path = std::fs::read_dir(root.path().join("work"))?
        .next()
        .unwrap()?
        .path();
    let saved = root.path().join("aside");
    let access = Access {
        state: state.clone(),
        session: session.validated(),
        client_ip: "unknown".into(),
    };
    let _ = jobs::cancel(
        Extension(access),
        axum::extract::Path("cancel".into()),
        Json(Default::default()),
    )
    .await?;
    assert!(sink.on_chunk(b"must never be written").await.is_err());
    assert_eq!(std::fs::read(&path)?, b"not yet published");
    let progress = |service: &Service| -> Result<(String, bool, bool)> {
        service.db(|db| Ok(db.query_row(
        "SELECT status,pending IS NOT NULL,finished IS NULL FROM attachment_export_items i JOIN attachment_export_jobs j ON j.id=i.job",[],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?))
    };
    assert_eq!(progress(service)?, ("cancelling".into(), true, true));
    assert_eq!(
        item.record(service, &stage.writing()),
        Err(Failure::Conflict)
    );
    // Retain the temporary entry as a crash would, without leaking its handle.
    std::fs::rename(&path, &saved)?;
    drop(stage);
    std::fs::write(&path, b"other contents")?;
    service.process(&state.ready_runtime().unwrap())?;
    assert_eq!(progress(service)?, ("cancelling".into(), true, true));
    assert_eq!(std::fs::read(&path)?, b"other contents");
    state.begin_shutdown();
    drop(guard);
    assert!(state.shutdown().await);
    drop(state);
    std::fs::remove_file(&path)?;
    std::fs::rename(&saved, &path)?;
    let restored = AppState::new(config()).unwrap();
    restored.exports.db(|db| {
        db.execute("UPDATE attachment_export_items SET wake=0", [])?;
        Ok(())
    })?;
    restored.exports.worker.wake.notify_one();
    tokio::time::timeout(Duration::from_secs(10), async {
        while progress(&restored.exports).unwrap().0 != "cancelled" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        progress(&restored.exports)?,
        ("cancelled".into(), false, false)
    );
    assert_eq!(std::fs::read_dir(root.path().join("work"))?.count(), 0);
    assert!(restored.shutdown().await);
    Ok(())
}

#[tokio::test]
async fn one_probe_pauses_a_thousand_destinations_but_not_the_healthy_folder() -> Result<()> {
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
    let a = service.root()?.create("lost")?;
    let b = service.root()?.create("healthy")?;
    let input = |folder: &Directory| Input {
        account: "m".into(),
        email: "missing".into(),
        attachment: "z".into(),
        base: "a".into(),
        folder: folder.id.clone(),
        follow: false,
        independent: false,
        source: None,
        original: None,
    };
    service.db(|db| {
        for dir in [&a, &b] {
            db.execute(
                "INSERT INTO attachment_export_directories VALUES (?,?)",
                params![dir.id, dir.path],
            )?;
        }
        jobs::enqueue(db, "a", "key", &vec![input(&a); 1000], false)?;
        jobs::enqueue(db, "b", "key", &[input(&b)], false)
    })?;
    // Simulate a timeout before the share disappears. Both destinations
    // have a previously published file to recover without access to a mailbox.
    for dir in [&a, &b] {
        let target = service.directory(&dir.id)?;
        let mut stage = target.stage()?;
        stage.write_all(b"previous")?;
        let pending = stage.publish("a", |_| Ok(true), |_| Ok(()))?;
        let raw = serde_json::to_string(&pending).unwrap();
        service.db(|db| {
            db.execute("UPDATE attachment_export_items SET pending=?1 WHERE id=(SELECT min(id) FROM attachment_export_items WHERE folder=?2)",params![raw, dir.id])?;
            Ok(())
        })?;
    }
    assert!(service.process_with_probe(&runtime, |folder| {
        assert_eq!(folder, a.id);
        Err(directory::lookup_error(rustix::io::Errno::TIMEDOUT))
    })?);
    std::fs::rename(root.path().join("lost"), root.path().join("detached"))?;
    let count = |s: &str| {
        service.db(|db| {
            Ok(db.query_row(
                "SELECT count(*) FROM attachment_export_items WHERE status=?",
                [s],
                |r| r.get::<_, u32>(0),
            )?)
        })
    };
    assert_eq!(count("waiting")?, 1000);
    assert_eq!(count("queued")?, 1);
    assert!(service.process(&runtime)?);
    assert_eq!(count("done")?, 1);
    assert_eq!(count("failed")?, 0);
    assert!(!service.process(&runtime)?);
    // Every later probe writes only the backoff row, never 1,000 item updates.
    for delay in [30, 60, 120, 240, 300, 300] {
        let writes = service.db(|db| {
            db.execute("UPDATE attachment_export_pauses SET wake=0", [])?;
            Ok(db.total_changes())
        })?;
        assert!(service.process(&runtime)?);
        assert!(!service.process(&runtime)?);
        service.db(|db| {
            assert_eq!(db.total_changes() - writes, 1);
            assert_eq!(
                db.query_row("SELECT delay FROM attachment_export_pauses", [], |r| r
                    .get::<_, u32>(0))?,
                delay
            );
            Ok(())
        })?;
    }
    std::fs::rename(root.path().join("detached"), root.path().join("lost"))?;
    let access = Access {
        state: state.clone(),
        session: session.validated(),
        client_ip: "unknown".into(),
    };
    let _ = settings::probe(
        Extension(access),
        Json(serde_json::from_value(json!({"id":a.id})).unwrap()),
    )
    .await?;
    assert!(service.process(&runtime)?);
    assert_eq!(count("waiting")?, 999);
    assert_eq!(count("done")?, 2);
    state.begin_shutdown();
    drop(guard);
    drop(runtime);
    assert!(state.shutdown().await);
    Ok(())
}

#[tokio::test]
async fn moved_destination_is_rechecked_before_and_after_publication() -> Result<()> {
    let data = instance_dir();
    let root = instance_dir();
    let config = ServerConfig::from_lookup(|key| match key {
        "MAILX_DATA_DIR" => Some(data.path().to_string_lossy().into_owned()),
        "MAILX_EXPORT_DIR" => Some(root.path().to_string_lossy().into_owned()),
        _ => None,
    })
    .unwrap();
    let state = AppState::new(config).unwrap();
    let service = &state.exports;
    let guard = service.worker.exclusive.lock().await;
    let dir = service.root()?.create("out")?;
    let input = Input {
        account: "m".into(),
        email: "e".into(),
        attachment: "p".into(),
        base: "file".into(),
        folder: dir.id.clone(),
        follow: true,
        independent: false,
        source: None,
        original: None,
    };
    service.db(|db| {
        db.execute(
            "INSERT INTO attachment_export_directories VALUES (?,?)",
            params![dir.id, dir.path],
        )?;
        jobs::enqueue(db, "j", "k", &[input], false)
    })?;
    let item = service.db(Item::claim)?.unwrap();
    let target = service.directory(&dir.id)?;
    let out = root.path().join("out");
    let moved = root.path().join("moved");
    let mut stage = target.stage()?;
    stage.write_all(b"first")?;
    std::fs::rename(&out, &moved)?;
    assert!(matches!(
        stage.publish(
            "file",
            |p| item.try_reserve(service, p),
            |w| item.record(service, w)
        ),
        Err(Failure::Offline)
    ));
    assert_eq!(std::fs::read_dir(&moved)?.count(), 0);
    std::fs::rename(&moved, &out)?;
    let mut stage = target.stage()?;
    stage.write_all(b"second")?;
    let published = stage.publish(
        "file",
        |p| item.try_reserve(service, p),
        |w| item.record(service, w),
    )?;
    std::fs::rename(&out, &moved)?;
    std::fs::create_dir(&out)?;
    let result = item.confirmed(service, Outcome::New(published));
    assert!(matches!(&result, Err(Failure::Unverified)));
    service.db(|db|{
        item.complete(db,result)?;
        let sql="SELECT pending IS NOT NULL AND location IS NULL AND status='failed' AND error='unverified' FROM attachment_export_items";
        assert!(db.query_row(sql,[],|r|r.get::<_,bool>(0))?);
        Ok(())
    })?;
    assert_eq!(std::fs::read(moved.join("file"))?, b"second");
    assert_eq!(std::fs::read_dir(&out)?.count(), 0);
    drop(guard);
    assert!(state.shutdown().await);
    Ok(())
}
