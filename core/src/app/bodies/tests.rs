use std::{io::Cursor, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use rusqlite::{Connection, params};
use tempfile::TempDir;

use super::*;

fn synthetic_mail(color: [u8; 3], marker: &str, cid: &str) -> (Vec<u8>, Vec<u8>) {
    let mut image = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(RgbImage::from_pixel(1, 1, Rgb(color)))
        .write_to(&mut image, ImageFormat::Png)
        .unwrap();
    let image = image.into_inner();
    let raw = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=fixture\r\n\r\n\
         --fixture\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <p>{marker}</p><img src=\"cid:{cid}\"><a href=\"https://example.invalid/{marker}\">link</a>\
         <script>window.syntheticUnsafe=true</script>\r\n\
         --fixture\r\nContent-Type: image/png\r\nContent-Disposition: inline\r\n\
         Content-ID: <{cid}>\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n\
         --fixture--\r\n", STANDARD.encode(&image),
    ).into_bytes();
    (raw, image)
}

fn fixture(raws: &[&[u8]]) -> (TempDir, MailxCore, Vec<String>, Connection) {
    let directory = TempDir::new().unwrap();
    let (core, ids) =
        MailxCore::body_test_fixture(directory.path(), tokio::runtime::Handle::current(), raws)
            .unwrap();
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    (directory, core, ids, db)
}

fn assert_missing<T>(result: Result<T, AppError>) {
    match result {
        Ok(_) => panic!("unavailable body resource unexpectedly succeeded"),
        Err(error) => assert_eq!(error.code, ErrorCode::NotFound),
    }
}

#[tokio::test]
async fn same_cid_stays_with_its_opaque_message_binding() {
    let (raw_a, image_a) = synthetic_mail([255, 0, 0], "first", "shared");
    let (raw_b, image_b) = synthetic_mail([0, 0, 255], "second", "shared");
    let (_directory, core, ids, _db) = fixture(&[&raw_a, &raw_b]);
    assert!(
        core.sync_states().is_empty(),
        "fixture starts no account worker"
    );
    let first = core.body_document(ids[0].clone()).await.unwrap();
    let second = core.body_document(ids[1].clone()).await.unwrap();
    assert!(first.html.contains("first") && !first.html.contains("syntheticUnsafe"));
    assert_eq!(first.binding.email_id(), ids[0]);
    assert_eq!(
        core.body_part(first.binding.clone(), "shared".into())
            .await
            .unwrap()
            .bytes,
        image_a
    );
    assert_eq!(
        core.body_part(second.binding.clone(), "shared".into())
            .await
            .unwrap()
            .bytes,
        image_b
    );
    assert_missing(
        core.body_part(first.binding.clone(), "unknown".into())
            .await,
    );
    assert_missing(
        core.body_link(ids[1].clone(), 0, Some(first.binding.clone()))
            .await,
    );
    assert_eq!(
        core.body_link(ids[0].clone(), 0, Some(first.binding.clone()))
            .await
            .unwrap(),
        "https://example.invalid/first"
    );
    assert_missing(core.body_link(ids[0].clone(), 1, None).await);
    assert_missing(core.body_link(ids[0].clone(), usize::MAX, None).await);

    // Only this private module can manufacture a mixed binding. The public API
    // gives hosts no setter for identity/raw/version; mismatched storage rejects it.
    let mut forged = first.binding;
    forged.identity = second.binding.identity;
    assert_missing(core.body_part(forged, "shared".into()).await);
}

#[tokio::test]
async fn old_bindings_fail_after_every_visibility_or_account_identity_change() {
    for mutation in [
        "UPDATE accounts SET revision = revision + 1",
        "UPDATE accounts SET mailbox_source_id = 'changed-source'",
        "UPDATE folders SET selectable = 0",
        "UPDATE folder_sync_cursors SET uid_validity = 18; UPDATE messages SET remote_state = 'stale'",
        "UPDATE messages SET remote_state = 'deleted'",
        "UPDATE messages SET remote_state = 'stale'",
    ] {
        let (raw, _image) = synthetic_mail([10, 20, 30], "bound", "logo");
        let (_directory, core, ids, db) = fixture(&[&raw]);
        let document = core.body_document(ids[0].clone()).await.unwrap();
        db.execute_batch(mutation).unwrap();
        assert_missing(core.body_document_bound(document.binding.clone()).await);
        assert_missing(
            core.body_links(ids[0].clone(), Some(document.binding.clone()))
                .await,
        );
        if !mutation.starts_with("UPDATE accounts SET revision") {
            assert_missing(core.body_links(ids[0].clone(), None).await);
        }
        assert_missing(
            core.body_part(document.binding.clone(), "logo".into())
                .await,
        );
        assert_missing(
            core.body_link(ids[0].clone(), 0, Some(document.binding))
                .await,
        );
    }
}

#[tokio::test]
async fn replacement_raw_and_sanitizer_invalidate_existing_bindings() {
    let (raw, _image) = synthetic_mail([1, 2, 3], "bound", "logo");
    for mutation in [
        "UPDATE message_bodies SET raw_sha256 = printf('%064d', 0)",
        "UPDATE message_bodies SET raw_size = raw_size + 1",
        "UPDATE message_bodies SET sanitizer_version = 0",
    ] {
        let (_directory, core, ids, db) = fixture(&[&raw]);
        let document = core.body_document(ids[0].clone()).await.unwrap();
        db.execute(mutation, []).unwrap();
        assert_missing(core.body_document_bound(document.binding.clone()).await);
        assert_missing(
            core.body_links(ids[0].clone(), Some(document.binding.clone()))
                .await,
        );
        assert_missing(
            core.body_part(document.binding.clone(), "logo".into())
                .await,
        );
        assert_missing(
            core.body_link(ids[0].clone(), 0, Some(document.binding))
                .await,
        );
    }
}

#[tokio::test]
async fn old_sanitizer_rebuilds_from_local_mime_without_credentials_or_workers() {
    let (raw, expected_image) = synthetic_mail([32, 64, 128], "locally-rebuilt", "logo");
    let (_directory, core, ids, db) = fixture(&[&raw]);
    let old_binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    db.execute("UPDATE message_bodies SET sanitizer_version = 0, sanitized_html = '<p>OLD_UNSAFE_CACHE</p>', links = '[\"https://example.invalid/obsolete\"]'", []).unwrap();
    assert_missing(core.body_links(ids[0].clone(), Some(old_binding)).await);
    assert_eq!(
        db.query_row("SELECT sanitizer_version FROM message_bodies", [], |row| {
            row.get::<_, u32>(0)
        })
        .unwrap(),
        0,
        "a stale document binding must not rebuild and silently rebind"
    );
    let links = tokio::time::timeout(
        Duration::from_secs(5),
        core.body_links(ids[0].clone(), None),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(links.links, ["https://example.invalid/locally-rebuilt"]);
    let document = tokio::time::timeout(Duration::from_secs(5), core.body_document(ids[0].clone()))
        .await
        .unwrap()
        .unwrap();
    assert!(document.html.contains("locally-rebuilt"));
    assert!(!document.html.contains("OLD_UNSAFE_CACHE"));
    assert!(!document.html.contains("syntheticUnsafe"));
    assert_eq!(
        db.query_row("SELECT sanitizer_version FROM message_bodies", [], |row| {
            row.get::<_, u32>(0)
        })
        .unwrap(),
        SANITIZER_VERSION
    );
    assert_eq!(
        core.body_part(document.binding, "logo".into())
            .await
            .unwrap()
            .bytes,
        expected_image
    );
    assert!(core.sync_states().is_empty());
}

#[tokio::test]
async fn concurrent_unbound_body_links_join_in_flight_sanitizer_rebuild_without_not_found() {
    let (raw, _image) = synthetic_mail([8, 16, 24], "concurrent-rebuild", "logo");
    let (_directory, core, ids, db) = fixture(&[&raw]);
    db.execute(
        "UPDATE message_bodies SET sanitizer_version = 0, sanitized_html = '<p>OLD</p>', links = '[]'",
        [],
    )
    .unwrap();

    // Deterministically pause the first rebuild right after `body_rebuild` flips
    // `messages.body_state` to `'fetching'` so subsequent callers must hit the
    // exact race window where `body_stamp` returns `None`.
    let gate = core.body_manager().rebuild_gate();
    let permits = gate.available_permits() as u32;
    let held_permits = gate.acquire_many_owned(permits).await.unwrap();

    let first_core = core.clone();
    let first_id = ids[0].clone();
    let first = tokio::spawn(async move { first_core.body_links(first_id, None).await });

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let state: String = db
            .query_row(
                "SELECT body_state FROM messages WHERE id = ?1",
                [&ids[0]],
                |row| row.get(0),
            )
            .unwrap();
        if state == "fetching" {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for body_rebuild to enter fetching state"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let mut followers = tokio::task::JoinSet::new();
    for _ in 0..4 {
        let core = core.clone();
        let id = ids[0].clone();
        followers.spawn(async move { core.body_links(id, None).await });
    }
    // Give follower tasks a chance to run their initial `read_links` while
    // `body_state` is still `'fetching'` and subscribe to the in-flight rebuild.
    tokio::time::sleep(Duration::from_millis(20)).await;
    drop(held_permits);

    let first_links = tokio::time::timeout(Duration::from_secs(5), first)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        first_links.links,
        ["https://example.invalid/concurrent-rebuild"]
    );
    while let Some(joined) = tokio::time::timeout(Duration::from_secs(5), followers.join_next())
        .await
        .unwrap()
    {
        let links = joined.unwrap().unwrap();
        assert_eq!(links.links, ["https://example.invalid/concurrent-rebuild"]);
    }
    assert_eq!(
        db.query_row("SELECT sanitizer_version FROM message_bodies", [], |row| {
            row.get::<_, u32>(0)
        })
        .unwrap(),
        SANITIZER_VERSION
    );
    assert!(core.sync_states().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_a_cached_body_never_waits_for_the_writer() {
    let (raw, _) = synthetic_mail([4, 5, 6], "writer-busy", "busy@example.test");
    let (_directory, core, ids, _db) = fixture(&[&raw]);
    let id = ids[0].clone();
    // Synchronization holds this lock for whole write transactions; hold it on
    // another thread until the reads below finish.
    let (locked, wait_locked) = std::sync::mpsc::channel();
    let (release, wait_release) = std::sync::mpsc::channel::<()>();
    let writer = {
        let core = core.clone();
        std::thread::spawn(move || {
            let _writer = core.accounts().unwrap();
            locked.send(()).unwrap();
            let _ = wait_release.recv();
        })
    };
    wait_locked.recv().unwrap();
    let served = tokio::time::timeout(Duration::from_secs(5), async {
        let blocked = {
            let core = core.clone();
            let id = id.clone();
            tokio::task::spawn_blocking(move || core.is_email_sender_blocked(&id))
                .await
                .unwrap()
                .unwrap()
        };
        let links = core.body_links(id.clone(), None).await.unwrap();
        let document = core.body_document_bound(links.binding).await.unwrap();
        let context = core.email_l1_context(id.clone()).await.unwrap();
        (blocked, document, context)
    })
    .await
    .expect("reading a cached body must not wait for the writer lock");
    release.send(()).unwrap();
    writer.join().unwrap();
    let (blocked, document, (_, received_at)) = served;
    assert!(!blocked);
    assert!(document.html.contains("writer-busy"));
    assert!(received_at.is_some());
}

#[tokio::test]
async fn non_ready_document_reads_cannot_start_a_network_fetch() {
    let (raw, _image) = synthetic_mail([1, 1, 1], "cache", "logo");
    let (_directory, core, ids, db) = fixture(&[&raw]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    for state in ["missing", "fetching", "failed"] {
        db.execute("UPDATE messages SET body_state = ?1", [state])
            .unwrap();
        assert_missing(
            tokio::time::timeout(Duration::from_secs(1), core.body_document(ids[0].clone()))
                .await
                .unwrap(),
        );
        for binding in [None, Some(binding.clone())] {
            assert_missing(
                tokio::time::timeout(
                    Duration::from_secs(1),
                    core.body_links(ids[0].clone(), binding),
                )
                .await
                .unwrap(),
            );
        }
        assert_eq!(
            db.query_row("SELECT body_state FROM messages", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            state
        );
    }
    assert!(core.sync_states().is_empty());
    assert_missing(core.body_document(uuid::Uuid::new_v4().to_string()).await);
    assert_missing(
        core.body_links(uuid::Uuid::new_v4().to_string(), None)
            .await,
    );
}

#[tokio::test]
async fn numbered_links_preserve_indices_without_loading_html() {
    let (raw, _image) = synthetic_mail([3, 3, 3], "numbered", "logo");
    let (_directory, core, ids, db) = fixture(&[&raw, &raw]);
    let document = core.body_document(ids[0].clone()).await.unwrap();
    let expected = [
        "https://example.invalid/first",
        "mailto:fixture@example.invalid",
        "http://example.invalid/third",
        "https://example.invalid/first",
    ];
    db.execute(
        "UPDATE message_bodies SET sanitized_html = NULL, links = ?1 WHERE message_id = ?2",
        params![serde_json::to_string(&expected).unwrap(), ids[0]],
    )
    .unwrap();
    let links = core
        .body_links(ids[0].clone(), Some(document.binding))
        .await
        .unwrap();
    assert_eq!(links.links, expected);
    assert_eq!(links.binding.email_id(), ids[0]);
    assert_eq!(
        core.body_links(ids[0].clone(), None).await.unwrap().links,
        expected
    );
    assert_missing(core.body_document(ids[0].clone()).await);
    assert_missing(
        core.body_links(ids[1].clone(), Some(links.binding.clone()))
            .await,
    );
    for (index, url) in expected.iter().enumerate() {
        assert_eq!(
            core.body_link(ids[0].clone(), index, Some(links.binding.clone()))
                .await
                .unwrap(),
            *url
        );
    }
    db.execute(
        "UPDATE message_bodies SET links = '[]' WHERE message_id = ?1",
        [&ids[0]],
    )
    .unwrap();
    assert!(
        core.body_links(ids[0].clone(), Some(links.binding))
            .await
            .unwrap()
            .links
            .is_empty()
    );
}

#[tokio::test]
async fn numbered_links_reject_invalid_members_without_renumbering() {
    let (raw, _image) = synthetic_mail([4, 4, 4], "numbered", "logo");
    let (_directory, core, ids, db) = fixture(&[&raw]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    for blocked in [
        "javascript:alert(1)",
        "file:///private",
        "data:text/html,bad",
        "mailx-body://localhost/link/other/0",
    ] {
        db.execute(
            "UPDATE message_bodies SET links = ?1",
            [serde_json::to_string(&[
                "https://example.invalid/first",
                blocked,
                "https://example.invalid/third",
            ])
            .unwrap()],
        )
        .unwrap();
        assert_missing(core.body_links(ids[0].clone(), None).await);
        assert_missing(core.body_links(ids[0].clone(), Some(binding.clone())).await);
        // The existing single-link API still addresses the original index.
        assert_eq!(
            core.body_link(ids[0].clone(), 2, Some(binding.clone()))
                .await
                .unwrap(),
            "https://example.invalid/third"
        );
    }
}

#[tokio::test]
async fn links_recheck_current_database_value_and_allowed_scheme() {
    let (raw, _image) = synthetic_mail([2, 2, 2], "link", "logo");
    let (_directory, core, ids, db) = fixture(&[&raw]);
    let document = core.body_document(ids[0].clone()).await.unwrap();
    for blocked in [
        "javascript:alert(1)",
        "file:///private",
        "data:text/html,bad",
        "mailx-body://localhost/link/other/0",
    ] {
        db.execute(
            "UPDATE message_bodies SET links = ?1",
            [serde_json::to_string(&[blocked]).unwrap()],
        )
        .unwrap();
        assert_missing(
            core.body_link(ids[0].clone(), 0, Some(document.binding.clone()))
                .await,
        );
        assert_missing(core.body_link(ids[0].clone(), 0, None).await);
    }
    for allowed in [
        "https://example.invalid/changed",
        "http://example.invalid/changed",
        "mailto:fixture@example.invalid",
    ] {
        db.execute(
            "UPDATE message_bodies SET links = ?1",
            params![serde_json::to_string(&[allowed]).unwrap()],
        )
        .unwrap();
        assert_eq!(
            core.body_link(ids[0].clone(), 0, None).await.unwrap(),
            allowed
        );
    }
}

#[tokio::test]
async fn fixture_rejects_nonempty_profiles_before_opening_them() {
    let directory = TempDir::new().unwrap();
    std::fs::write(directory.path().join("existing-data"), b"untouched").unwrap();
    let result =
        MailxCore::body_test_fixture(directory.path(), tokio::runtime::Handle::current(), &[]);
    assert!(matches!(
        result,
        Err(AppError {
            code: ErrorCode::Validation,
            ..
        })
    ));
    assert!(!directory.path().join("mailx.sqlite3").exists());
    assert_eq!(
        std::fs::read(directory.path().join("existing-data")).unwrap(),
        b"untouched"
    );
}

#[tokio::test]
async fn remote_cache_is_reading_scoped_and_rechecks_identity() {
    let raw = b"Content-Type: text/html\r\n\r\n<img src=\"https://example.invalid/pixel\">";
    let (_directory, core, ids, db) = fixture(&[raw, raw]);
    let first = core.body_document(ids[0].clone()).await.unwrap();
    let second = core.body_document(ids[1].clone()).await.unwrap();
    let reopened = core.body_document(ids[0].clone()).await.unwrap();
    let (_, bytes) = synthetic_mail([0, 0, 255], "cache", "pixel");
    let image = render::validate_image(&bytes, "image/png").unwrap();
    let url = "https://example.invalid/pixel";
    first
        .binding
        .cache_remote_image(url.into(), &image)
        .unwrap();
    assert!(second.binding.cached_remote_image(url).unwrap().is_none());
    assert!(reopened.binding.cached_remote_image(url).unwrap().is_none());
    for _ in 0..2 {
        assert_eq!(
            core.body_remote_image(first.binding.clone(), 0)
                .await
                .unwrap()
                .bytes,
            bytes
        );
    }
    // Reading must not materialize a persistent image cache. The test measures
    // that by state, not by `PRAGMA data_version`: core startup indexes fixture
    // messages in the background, and those unrelated commits would race any
    // "nothing wrote at all" assertion.
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name='remote_images'",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        0
    );
    assert_missing(core.body_remote_image(first.binding.clone(), 1).await);
    db.execute(
        "UPDATE messages SET remote_state='deleted' WHERE id=?1",
        [&ids[0]],
    )
    .unwrap();
    assert_missing(core.body_remote_image(first.binding, 0).await);
}

#[tokio::test]
async fn ending_a_reading_drops_images_and_rejects_late_cache_writes() {
    let raw = b"Content-Type: text/html\r\n\r\n<img src=\"https://example.invalid/pixel\">";
    let (_directory, core, ids, _db) = fixture(&[raw]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    let pending = binding.clone();
    let (_, bytes) = synthetic_mail([0, 0, 255], "cache", "pixel");
    let image = render::validate_image(&bytes, "image/png").unwrap();
    let url = "https://example.invalid/pixel";
    binding.cache_remote_image(url.into(), &image).unwrap();
    binding.release_remote_images();
    binding.release_remote_images();
    assert!(pending.remote_images.lock().unwrap().images.is_empty());
    assert!(matches!(
        pending.cache_remote_image(url.into(), &image),
        Err(ImageFetchError::Cancelled)
    ));
    assert_missing(core.body_remote_image(pending, 0).await);
    let reopened = core.body_document(ids[0].clone()).await.unwrap().binding;
    assert!(reopened.cached_remote_image(url).unwrap().is_none());
    reopened.cache_remote_image(url.into(), &image).unwrap();
}

#[tokio::test]
async fn downloaded_message_images_persist_across_readings_but_never_bypass_identity() {
    let raw = b"Content-Type: text/html\r\n\r\n<img src=\"https://example.invalid/pixel\">";
    let (_directory, core, ids, db) = fixture(&[raw, raw]);
    let (_, bytes) = synthetic_mail([0, 0, 255], "cache", "pixel");
    let image = render::validate_image(&bytes, "image/png").unwrap();
    // The host fetched and validated this earlier; the host is unreachable now.
    let first = core.body_document(ids[0].clone()).await.unwrap();
    core.images.put(
        &remote_cache_key(&first.binding, "https://example.invalid/pixel"),
        &image,
    );
    assert_eq!(
        core.body_remote_image(first.binding.clone(), 0)
            .await
            .unwrap()
            .bytes,
        bytes
    );
    // Ending the reading drops its in-memory copy, not the persisted one.
    first.binding.release_remote_images();
    let reopened = core.body_document(ids[0].clone()).await.unwrap();
    let other = core.body_document(ids[1].clone()).await.unwrap();
    for binding in [reopened.binding.clone(), other.binding] {
        assert_eq!(
            core.body_remote_image(binding, 0).await.unwrap().bytes,
            bytes
        );
    }

    // A cache hit still requires a current binding and a visible message.
    assert_missing(core.body_remote_image(first.binding, 0).await);
    db.execute(
        "UPDATE messages SET remote_state='deleted' WHERE id=?1",
        [&ids[0]],
    )
    .unwrap();
    assert_missing(core.body_remote_image(reopened.binding, 0).await);

    // Clearing removes what was persisted: with no network the image is gone.
    core.clear_image_cache();
    let after = core.body_document(ids[1].clone()).await.unwrap();
    assert_missing(core.body_remote_image(after.binding, 0).await);
}

#[tokio::test]
async fn image_diagnostics_are_bound_and_never_include_remote_details() {
    let raw = b"Content-Type: text/html\r\n\r\n\
        <img width=\"8\" height=\"8\" src=\"https://127.0.0.1/private?secret=private-marker\">\
        <img width=\"610\" height=\"348\" alt=\"private-alt\" src=\"https://127.0.0.1/private?secret=private-marker\">\
        <img src=\"https://127.0.0.1/unrequested\">";
    let (_directory, core, ids, db) = fixture(&[raw]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    assert!(
        core.body_image_status(binding.clone())
            .await
            .unwrap()
            .is_empty()
    );
    let (first, duplicate) = tokio::join!(
        core.body_remote_image_detailed(binding.clone(), 0),
        core.body_remote_image_detailed(binding.clone(), 0),
    );
    // This cached-only fixture deliberately has no connection profile, so a
    // cache miss fails before any network plan can be opened.
    assert!(matches!(first, Err(ImageFetchError::Cancelled)));
    assert!(matches!(duplicate, Err(ImageFetchError::Cancelled)));
    assert!(
        core.body_remote_image_detailed(binding.clone(), 1)
            .await
            .is_err()
    );
    let status = core.body_image_status(binding.clone()).await.unwrap();
    assert_eq!(
        status,
        vec![
            RemoteImageStatus {
                index: 0,
                group: 0,
                role: RemoteImageRole::Decorative,
                loading: false,
                error: Some(ImageFetchError::Cancelled),
            },
            RemoteImageStatus {
                index: 1,
                group: 0,
                role: RemoteImageRole::Important,
                loading: false,
                error: Some(ImageFetchError::Cancelled),
            },
        ]
    );
    let serialized = serde_json::to_string(&status).unwrap();
    assert!(!serialized.contains("private-marker"));
    assert!(!serialized.contains("private-alt"));
    assert!(!serialized.contains("127.0.0.1"));
    assert!(
        core.body_remote_image_detailed(binding.clone(), usize::MAX)
            .await
            .is_err()
    );
    assert_eq!(
        core.body_image_status(binding.clone()).await.unwrap(),
        status
    );
    db.execute("UPDATE accounts SET revision=revision+1", [])
        .unwrap();
    assert_missing(core.body_image_status(binding.clone()).await);
    binding.release_remote_images();
    assert!(binding.remote_images.lock().unwrap().statuses.is_empty());
}

#[tokio::test]
async fn a_failed_remote_image_records_one_sanitized_diagnostic_event() {
    use crate::diagnostics::{DiagnosticEvent, DiagnosticSink};
    use crate::events::EventSink;

    struct RecordingEvents(std::sync::Arc<std::sync::Mutex<Vec<DiagnosticEvent>>>);
    impl EventSink for RecordingEvents {
        fn emit(&self, _: &crate::events::CoreEvent) {}
        fn diagnostics(&self) -> Option<DiagnosticSink> {
            let recorded = std::sync::Arc::clone(&self.0);
            Some(std::sync::Arc::new(move |event| {
                recorded.lock().unwrap().push(event);
            }))
        }
    }

    let directory = TempDir::new().unwrap();
    let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let url = "https://images.example.invalid/private?secret=private-marker";
    let raw =
        format!("Content-Type: text/html\r\n\r\n<img width=\"610\" height=\"348\" src=\"{url}\">");
    let (core, ids) = MailxCore::body_test_fixture_with_events(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[raw.as_bytes()],
        std::sync::Arc::new(RecordingEvents(std::sync::Arc::clone(&recorded))),
    )
    .unwrap();
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    binding.remote_images.lock().unwrap().failures.insert(
        url.to_owned(),
        ImageFetchFailure {
            code: ImageFetchError::UnsupportedType,
            content_type: Some(crate::net::images::RemoteImageContentType::Heic),
        },
    );
    assert!(matches!(
        core.body_remote_image_detailed(binding.clone(), 0).await,
        Err(ImageFetchError::UnsupportedType)
    ));
    let events = recorded.lock().unwrap();
    let failures: Vec<_> = events
        .iter()
        .filter(|event| matches!(event, DiagnosticEvent::RemoteImageFailure { .. }))
        .collect();
    assert_eq!(failures.len(), 1);
    assert!(matches!(
        failures[0],
        DiagnosticEvent::RemoteImageFailure {
            code: ImageFetchError::UnsupportedType,
            role: RemoteImageRole::Important,
            content_type: Some(crate::net::images::RemoteImageContentType::Heic),
        }
    ));
    // Fixed fields only: no URL, no message content or raw response headers.
    let line = serde_json::to_string(failures[0]).unwrap();
    assert!(line.contains("\"event\":\"remote_image_failure\""));
    assert!(line.contains("\"code\":\"unsupportedType\""));
    assert!(line.contains("\"content_type\":\"image/heic\""));
    assert!(!line.contains("private-marker"));
    assert!(!line.contains("images.example.invalid"));
}

#[tokio::test]
async fn hidden_remote_images_do_not_fetch_or_report_failures() {
    let raw = br#"Content-Type: text/html

<img width="1" height="1" style="display:none" src="https://127.0.0.1/private-pixel">"#;
    let (_directory, core, ids, _db) = fixture(&[raw]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    let image = core
        .body_remote_image_detailed(binding.clone(), 0)
        .await
        .unwrap();
    assert_eq!(image.mime_type, "image/png");
    assert_eq!(image.bytes, HIDDEN_REMOTE_PIXEL_PNG);
    assert!(core.body_image_status(binding).await.unwrap().is_empty());
}

#[tokio::test]
async fn hidden_remote_images_without_declared_size_do_not_fetch_or_report_failures() {
    // Open-tracking beacons: hidden, no width/height anywhere, or only CSS reset bounds.
    let raw = br#"Content-Type: text/html

<img style="display:none" src="https://127.0.0.1/open-beacon">
<img style="display:none;max-width:none" src="https://127.0.0.1/open-beacon-max-width-none">
<img style="display:none;max-height:none" src="https://127.0.0.1/open-beacon-max-height-none">"#;
    let (_directory, core, ids, _db) = fixture(&[raw]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    for index in 0..3 {
        let image = core
            .body_remote_image_detailed(binding.clone(), index)
            .await
            .unwrap();
        assert_eq!(image.bytes, HIDDEN_REMOTE_PIXEL_PNG, "slot {index}");
    }
    assert!(core.body_image_status(binding).await.unwrap().is_empty());
}

#[tokio::test]
async fn tiny_declared_remote_images_do_not_fetch_or_report_failures() {
    let raw = br#"Content-Type: text/html

<img width="0" height="0" src="https://127.0.0.1/stats-pixel">"#;
    let (_directory, core, ids, _db) = fixture(&[raw]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    let image = core
        .body_remote_image_detailed(binding.clone(), 0)
        .await
        .unwrap();
    assert_eq!(image.bytes, HIDDEN_REMOTE_PIXEL_PNG);
    assert!(core.body_image_status(binding).await.unwrap().is_empty());
}

async fn visible_image_after_skipped_first_slot_reports_failure(
    first: impl FnOnce(&str) -> String,
) {
    use crate::diagnostics::{DiagnosticEvent, DiagnosticSink};
    use crate::events::EventSink;

    struct RecordingEvents(std::sync::Arc<std::sync::Mutex<Vec<DiagnosticEvent>>>);
    impl EventSink for RecordingEvents {
        fn emit(&self, _: &crate::events::CoreEvent) {}
        fn diagnostics(&self) -> Option<DiagnosticSink> {
            let recorded = std::sync::Arc::clone(&self.0);
            Some(std::sync::Arc::new(move |event| {
                recorded.lock().unwrap().push(event);
            }))
        }
    }

    let directory = TempDir::new().unwrap();
    let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let url = "https://images.example.invalid/shared";
    let raw = format!(
        "Content-Type: text/html\r\n\r\n{}\
         <img width=\"610\" height=\"348\" src=\"{url}\">",
        first(url)
    );
    let (core, ids) = MailxCore::body_test_fixture_with_events(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[raw.as_bytes()],
        std::sync::Arc::new(RecordingEvents(std::sync::Arc::clone(&recorded))),
    )
    .unwrap();
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    binding.remote_images.lock().unwrap().failures.insert(
        url.to_owned(),
        ImageFetchFailure {
            code: ImageFetchError::UnsupportedType,
            content_type: None,
        },
    );
    // The skipped slot keeps its place but is never requested and never
    // recorded, so the visible copy owns its own group.
    let pixel = core
        .body_remote_image_detailed(binding.clone(), 0)
        .await
        .unwrap();
    assert_eq!(pixel.bytes, HIDDEN_REMOTE_PIXEL_PNG);
    assert!(matches!(
        core.body_remote_image_detailed(binding.clone(), 1).await,
        Err(ImageFetchError::UnsupportedType)
    ));
    let status = core.body_image_status(binding.clone()).await.unwrap();
    assert_eq!(status.len(), 1);
    assert_eq!((status[0].index, status[0].group), (1, 1));
    let events = recorded.lock().unwrap();
    let failures: Vec<_> = events
        .iter()
        .filter(|event| matches!(event, DiagnosticEvent::RemoteImageFailure { .. }))
        .collect();
    assert_eq!(failures.len(), 1);
    assert!(matches!(
        failures[0],
        DiagnosticEvent::RemoteImageFailure {
            code: ImageFetchError::UnsupportedType,
            role: RemoteImageRole::Important,
            ..
        }
    ));
}

#[tokio::test]
async fn a_visible_image_after_a_same_url_tracking_pixel_still_reports_failure() {
    visible_image_after_skipped_first_slot_reports_failure(|url| {
        format!("<img width=\"1\" height=\"1\" src=\"{url}\">")
    })
    .await;
}

#[tokio::test]
async fn a_visible_image_after_a_same_url_hidden_beacon_still_reports_failure() {
    visible_image_after_skipped_first_slot_reports_failure(|url| {
        format!("<img style=\"display:none\" src=\"{url}\">")
    })
    .await;
}

#[tokio::test]
async fn remote_cache_does_not_cross_account_source_or_route_revisions() {
    let raw = b"Content-Type: text/html\r\n\r\n<img src=\"https://127.0.0.1/pixel\">";
    let (_directory, core, ids, db) = fixture(&[raw]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    let (_, bytes) = synthetic_mail([0, 0, 255], "cache", "pixel");
    let image = render::validate_image(&bytes, "image/png").unwrap();
    let url = "https://127.0.0.1/pixel";
    let key = remote_cache_key(&binding, url);
    core.images.put(&key, &image);
    assert!(core.body_remote_image(binding.clone(), 0).await.is_ok());
    let mut other = binding.clone();
    other.identity.account_id.push_str("-other");
    assert_ne!(key, remote_cache_key(&other, url));
    other = binding.clone();
    other.identity.mailbox_source_id.push_str("-other");
    assert_ne!(key, remote_cache_key(&other, url));
    db.execute("UPDATE accounts SET revision=revision+1", [])
        .unwrap();
    let current = core.body_document(ids[0].clone()).await.unwrap().binding;
    assert_ne!(key, remote_cache_key(&current, url));
    core.images.put(&format!("remote:{url}"), &image);
    assert!(matches!(
        core.body_remote_image_detailed(current, 0).await,
        Err(ImageFetchError::Cancelled)
    ));
}

#[tokio::test]
async fn releasing_a_reading_cancels_a_queued_image_before_its_request_slot_opens() {
    let url = "https://images.example.invalid/queued";
    let raw = format!("Content-Type: text/html\r\n\r\n<img src=\"{url}\">");
    let (_directory, core, ids, _db) = fixture(&[raw.as_bytes()]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    let request = Arc::new(tokio::sync::Mutex::new(()));
    binding
        .remote_images
        .lock()
        .unwrap()
        .requests
        .insert(url.into(), request.clone());
    let slot = request.lock_owned().await;
    let pending_core = core.clone();
    let pending_binding = binding.clone();
    let pending = tokio::spawn(async move {
        pending_core
            .body_remote_image_detailed(pending_binding, 0)
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if binding
                .remote_images
                .lock()
                .unwrap()
                .statuses
                .get(&0)
                .is_some_and(|status| status.loading)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    binding.release_remote_images();
    // Still hold the request slot: the whole loader, not merely its eventual
    // cache write, must stop immediately when the capability is revoked.
    let result = tokio::time::timeout(Duration::from_secs(2), pending)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(result, Err(ImageFetchError::Cancelled)));
    drop(slot);
    let cache = binding.remote_images.lock().unwrap();
    assert!(cache.requests.is_empty() && cache.statuses.is_empty());
    assert!(cache.images.is_empty() && cache.failures.is_empty());
}

#[tokio::test]
async fn a_released_binding_cannot_start_a_later_image_request_or_restore_status() {
    let raw = b"Content-Type: text/html\r\n\r\n<img src=\"https://images.example.invalid/late\">";
    let (_directory, core, ids, _db) = fixture(&[raw]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    let late = binding.clone();
    binding.release_remote_images();
    assert!(matches!(
        core.body_remote_image_detailed(late.clone(), 0).await,
        Err(ImageFetchError::Cancelled)
    ));
    assert!(late.start_image(0, 0, RemoteImageRole::Content).is_err());
    assert!(late.remote_images.lock().unwrap().statuses.is_empty());
    let fresh = core.body_document(ids[0].clone()).await.unwrap().binding;
    assert!(!*fresh.remote_cancelled.borrow());
}

#[tokio::test]
async fn retry_keeps_successes_without_disk_and_reopens_only_failed_resources() {
    let good_url = "https://images.example.invalid/good";
    let failed_url = "https://images.example.invalid/failed";
    let raw = format!(
        "Content-Type: text/html\r\n\r\n<img src=\"{good_url}\"><img src=\"{failed_url}\">"
    );
    let (_directory, core, ids, _db) = fixture(&[raw.as_bytes()]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    let (_, bytes) = synthetic_mail([10, 20, 30], "retained", "pixel");
    let image = render::validate_image(&bytes, "image/png").unwrap();
    binding.cache_remote_image(good_url.into(), &image).unwrap();
    assert!(core.body_remote_image(binding.clone(), 0).await.is_ok());
    // Represent a previously attempted download. The next read observes the
    // remembered error instead of opening another network request.
    binding
        .remote_images
        .lock()
        .unwrap()
        .failures
        .insert(failed_url.into(), ImageFetchError::Connect.into());
    assert!(matches!(
        core.body_remote_image_detailed(binding.clone(), 1).await,
        Err(ImageFetchError::Connect)
    ));
    core.clear_image_cache();
    let retry = core.body_retry_images(binding.clone()).await.unwrap();
    assert!(core.body_retry_images(binding.clone()).await.is_err());
    assert!(core.body_retry_images(retry.clone()).await.is_err());
    binding.release_remote_images();
    // A new document has independent cancellation and carries the successful
    // bytes itself. Without that memory, this credential-free fixture fails.
    assert_eq!(
        core.body_remote_image(retry.clone(), 0)
            .await
            .unwrap()
            .bytes,
        bytes
    );
    assert!(!*retry.remote_cancelled.borrow());
    assert!(retry.remote_images.lock().unwrap().failures.is_empty());
    // A recovered source can now be read rather than reusing its old failure.
    core.images
        .put(&remote_cache_key(&retry, failed_url), &image);
    assert_eq!(
        core.body_remote_image(retry.clone(), 1)
            .await
            .unwrap()
            .bytes,
        bytes
    );
    assert!(
        core.body_image_status(retry)
            .await
            .unwrap()
            .iter()
            .all(|status| status.error.is_none() && !status.loading)
    );
}

#[tokio::test]
async fn image_retry_rejects_pending_released_and_stale_readings() {
    let raw = b"Content-Type: text/html\r\n\r\n<img src=\"https://images.example.invalid/pixel\">";
    let (_directory, core, ids, db) = fixture(&[raw]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    binding.start_image(0, 0, RemoteImageRole::Content).unwrap();
    assert!(core.body_retry_images(binding.clone()).await.is_err());
    binding.release_remote_images();
    assert_missing(core.body_retry_images(binding).await);
    let stale = core.body_document(ids[0].clone()).await.unwrap().binding;
    db.execute("UPDATE accounts SET revision=revision+1", [])
        .unwrap();
    assert_missing(core.body_retry_images(stale).await);
}

#[tokio::test]
async fn document_image_budget_rejects_successes_it_cannot_retain_for_retry() {
    let raw = b"Content-Type: text/html\r\n\r\n<p>budget fixture</p>";
    let (_directory, core, ids, _db) = fixture(&[raw]);
    let binding = core.body_document(ids[0].clone()).await.unwrap().binding;
    // Only the retaining budget is under test; network decoding has separate
    // per-image validation. Production cannot hand this helper unvalidated data.
    let image = InlineImage {
        bytes: vec![0; MAX_REMOTE_CACHE_BYTES],
        mime_type: "image/png".into(),
    };
    binding.cache_remote_image("full".into(), &image).unwrap();
    let extra = InlineImage {
        bytes: vec![0],
        mime_type: "image/png".into(),
    };
    assert!(matches!(
        binding.cache_remote_image("overflow".into(), &extra),
        Err(ImageFetchError::TooLarge)
    ));
    let cache = binding.remote_images.lock().unwrap();
    assert_eq!(cache.images.len(), 1);
    assert_eq!(
        cache.failures.get("overflow").map(|failure| failure.code),
        Some(ImageFetchError::TooLarge)
    );
}

fn mail_with_attachments() -> Vec<u8> {
    let encoded = STANDARD.encode(b"%PDF-1.7 synthetic attachment bytes");
    format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n\
         --outer\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>hello</p>\r\n\
         --outer\r\nContent-Type: application/pdf; name=\"..\\\\..\\\\report.pdf\"\r\n\
         Content-Disposition: attachment; filename=\"..\\\\..\\\\report.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{encoded}\r\n\
         --outer\r\nContent-Type: image/png\r\nContent-Disposition: inline\r\n\
         Content-ID: <logo>\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n\
         --outer\r\nContent-Type: text/plain; charset=gbk\r\n\
         Content-Disposition: attachment; filename=\"note.txt\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{}\r\n\
         --outer--\r\n",
        STANDARD.encode(b"not displayed here"),
        STANDARD.encode([0xd5, 0xfd, 0xce, 0xc4]),
    )
    .into_bytes()
}

#[tokio::test]
async fn attachments_are_read_from_the_local_copy_with_a_safe_name() {
    let raw = mail_with_attachments();
    let (_directory, core, ids, _db) = fixture(&[&raw, &raw]);
    // The detail lists only real attachments, with ids this API accepts.
    let detail = core.get_email(&ids[0]).unwrap();
    // The inline logo is listed and flagged; the rest are real attachments.
    let listed: Vec<_> = detail
        .attachments
        .iter()
        .filter(|a| !a.is_inline)
        .map(|a| a.id.clone())
        .collect();
    assert_eq!(listed.len(), 2, "{listed:?}");
    assert!(
        listed
            .iter()
            .all(|id| id.starts_with(&format!("{}:", ids[0])))
    );

    let pdf = core
        .attachment_content(ids[0].clone(), listed[0].clone())
        .await
        .unwrap();
    assert_eq!(pdf.bytes, b"%PDF-1.7 synthetic attachment bytes");
    assert_eq!(pdf.info.file_name, "report.pdf");
    assert_eq!(pdf.info.mime_type, "application/pdf");
    let info = core
        .attachment_info(ids[0].clone(), listed[0].clone())
        .await
        .unwrap();
    assert_eq!(info, pdf.info);

    // Text comes back as UTF-8, whatever charset the sender declared.
    let note = core
        .attachment_content(ids[0].clone(), listed[1].clone())
        .await
        .unwrap();
    assert_eq!(String::from_utf8(note.bytes).unwrap(), "正文");
    assert_eq!(note.info.file_name, "note.txt");
}

#[tokio::test]
async fn names_cached_with_an_undecoded_word_are_repaired_without_a_rebuild() {
    let sent = "发票2026=?GBK?Q?5170=2Epdf?=";
    let raw = String::from_utf8(mail_with_attachments())
        .unwrap()
        .replace("report.pdf", sent);
    let (_directory, core, ids, db) = fixture(&[raw.as_bytes()]);
    // What a version without the repair stored for the same message.
    let updated = db
        .execute(
            "UPDATE message_parts SET filename = ?1 WHERE mime_type = 'application/pdf'",
            [sent],
        )
        .unwrap();
    assert_eq!(updated, 1);

    let detail = core.get_email(&ids[0]).unwrap();
    let listed = detail
        .attachments
        .iter()
        .find(|part| part.mime_type == "application/pdf")
        .unwrap();
    assert_eq!(listed.filename, "发票20265170.pdf");
    let info = core
        .attachment_info(ids[0].clone(), listed.id.clone())
        .await
        .unwrap();
    assert_eq!(info.file_name, "发票20265170.pdf");
    let stored: String = db
        .query_row(
            "SELECT filename FROM message_parts WHERE mime_type = 'application/pdf'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, sent, "reading must not rebuild the cached body");
}

#[tokio::test]
async fn selected_zip_preserves_unicode_names_and_bytes_and_rejects_inline_parts() {
    use std::io::{Cursor, Read};
    let raw = String::from_utf8(mail_with_attachments())
        .unwrap()
        .replace("report.pdf", "报告.txt")
        .replace("note.txt", "报告.txt");
    let (_directory, core, ids, _db) = fixture(&[raw.as_bytes()]);
    let files = core.get_email(&ids[0]).unwrap().attachments;
    let ids_to_save: Vec<_> = files
        .iter()
        .filter(|part| !part.is_inline)
        .map(|part| part.id.clone())
        .collect();
    let bytes = core
        .attachment_archive(ids[0].clone(), ids_to_save.clone())
        .await
        .unwrap();
    assert_ne!(u16::from_le_bytes([bytes[6], bytes[7]]) & (1 << 11), 0);
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert_eq!(zip.len(), 2);
    assert_eq!(zip.by_index(0).unwrap().name().unwrap(), "报告.txt");
    let mut second = zip.by_name("报告 (2).txt").unwrap();
    assert_eq!(second.compression(), zip::CompressionMethod::Stored);
    let mut contents = String::new();
    second.read_to_string(&mut contents).unwrap();
    assert_eq!(contents, "正文");
    let inline = files.iter().find(|part| part.is_inline).unwrap();
    assert!(
        core.attachment_archive(ids[0].clone(), vec![inline.id.clone()])
            .await
            .is_err()
    );
    let single = core
        .attachment_archive(ids[0].clone(), vec![ids_to_save[1].clone()])
        .await
        .unwrap();
    assert_eq!(zip::ZipArchive::new(Cursor::new(single)).unwrap().len(), 1);
}

#[tokio::test]
async fn only_listed_attachments_of_the_named_message_can_be_read() {
    let raw = mail_with_attachments();
    let (_directory, core, ids, _db) = fixture(&[&raw, &raw]);
    let listed = core.get_email(&ids[0]).unwrap().attachments;
    let id = listed[0].id.clone();
    let other = listed[0].id.replace(&ids[0], &ids[1]);
    for bad in [
        // Another message's id with this message's attachment.
        (ids[1].clone(), id.clone()),
        // The inline image is listed now, so saving it is a success; a body
        // part is not an attachment and stays out of reach.
        (ids[0].clone(), format!("{}:1", ids[0])),
        // Malformed or out-of-range ids.
        (ids[0].clone(), format!("{}:{}", ids[0], 999)),
        (ids[0].clone(), format!("{}:-1", ids[0])),
        (ids[0].clone(), format!("{}:", ids[0])),
        (ids[0].clone(), format!("{}: 1", ids[0])),
        (ids[0].clone(), format!("{}:01x", ids[0])),
        (ids[0].clone(), ids[0].clone()),
        (ids[0].clone(), String::new()),
        (ids[0].clone(), "../../x:1".into()),
        ("not-a-uuid".into(), "not-a-uuid:1".into()),
    ] {
        let label = format!("{bad:?}");
        assert_missing_or_invalid(
            core.attachment_content(bad.0.clone(), bad.1.clone()).await,
            &label,
        );
        assert_missing_or_invalid(core.attachment_info(bad.0, bad.1).await.map(|_| ()), &label);
    }
    // Same bytes, but each message answers only for itself.
    assert!(core.attachment_content(ids[1].clone(), other).await.is_ok());
}

fn assert_missing_or_invalid<T>(result: Result<T, AppError>, label: &str) {
    match result {
        Ok(_) => panic!("unexpectedly readable: {label}"),
        Err(error) => assert!(
            matches!(error.code, ErrorCode::NotFound | ErrorCode::Validation),
            "{label}: {:?}",
            error.code
        ),
    }
}

#[tokio::test]
async fn attachments_are_not_handed_out_once_the_message_is_gone() {
    let raw = mail_with_attachments();
    let (_directory, core, ids, db) = fixture(&[&raw]);
    let id = core.get_email(&ids[0]).unwrap().attachments[0].id.clone();
    assert!(
        core.attachment_content(ids[0].clone(), id.clone())
            .await
            .is_ok()
    );
    db.execute(
        "UPDATE messages SET remote_state='deleted' WHERE id=?1",
        [&ids[0]],
    )
    .unwrap();
    assert_missing(core.attachment_content(ids[0].clone(), id.clone()).await);
    assert_missing(core.attachment_info(ids[0].clone(), id).await);
}

#[tokio::test]
async fn partial_to_full_upgrade_preserves_live_bindings_and_cached_translations_while_full_replacement_invalidates()
 {
    let mut image = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(RgbImage::from_pixel(1, 1, Rgb([12, 34, 56])))
        .write_to(&mut image, ImageFormat::Png)
        .unwrap();
    let image = image.into_inner();
    let image_b64 = STANDARD.encode(&image);
    let partial_raw = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n\
         --outer\r\nContent-Type: multipart/related; boundary=rel\r\n\r\n\
         --rel\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <p>Hello world</p><img src=\"cid:logo\"><a href=\"https://example.invalid/doc\">doc</a>\r\n\
         --rel\r\nContent-Type: image/png\r\nContent-Disposition: inline\r\n\
         Content-ID: <logo>\r\nContent-Transfer-Encoding: base64\r\n\r\n{image_b64}\r\n\
         --rel--\r\n\
         --outer\r\nContent-Type: application/pdf; name=\"report.pdf\"\r\n\
         Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
         X-MailX-Deferred-Attachment: 20480\r\n\r\n\
         --outer--\r\n"
    )
    .into_bytes();
    let full_raw = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n\
         --outer\r\nContent-Type: multipart/related; boundary=rel\r\n\r\n\
         --rel\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <p>Hello world</p><img src=\"cid:logo\"><a href=\"https://example.invalid/doc\">doc</a>\r\n\
         --rel\r\nContent-Type: image/png\r\nContent-Disposition: inline\r\n\
         Content-ID: <logo>\r\nContent-Transfer-Encoding: base64\r\n\r\n{image_b64}\r\n\
         --rel--\r\n\
         --outer\r\nContent-Type: application/pdf; name=\"report.pdf\"\r\n\
         Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{}\r\n\
         --outer--\r\n",
        STANDARD.encode(b"%PDF-1.7 full attachment payload")
    )
    .into_bytes();
    let replacement_raw = b"MIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <p>Completely different replacement body</p><a href=\"https://example.invalid/other\">other</a>\r\n"
        .to_vec();

    let (_directory, core, ids, db) = fixture(&[&partial_raw]);
    // Mark the initially seeded body as partial so the subsequent commit runs the
    // transparent `is_partial: 1 -> 0` upgrade path.
    db.execute(
        "UPDATE message_bodies SET is_partial = 1 WHERE message_id = ?1",
        [&ids[0]],
    )
    .unwrap();

    let document = core.body_document(ids[0].clone()).await.unwrap();
    core.body_test_translation(&ids[0], "de", false).unwrap();

    // Commit the full raw body (same sanitized HTML + links, real attachment bytes).
    {
        let mut service = core.accounts().unwrap();
        let identity = service.body_identity(&ids[0]).unwrap();
        let blobs = service.body_blobs();
        let blob = blobs.put(&full_raw).unwrap();
        let rendered = crate::mail::render::render_stored(&full_raw, &ids[0], false).unwrap();
        assert!(
            service
                .body_commit_download(&identity, &blob, &rendered, false, false)
                .unwrap()
        );
    }

    // Live binding captured before the transparent upgrade stays valid across
    // document, link, links, inline part, and cached translation reads.
    let bound_doc = core
        .body_document_bound(document.binding.clone())
        .await
        .unwrap();
    assert!(bound_doc.html.contains("Hello world"));
    assert_eq!(
        core.body_link(ids[0].clone(), 0, Some(document.binding.clone()))
            .await
            .unwrap(),
        "https://example.invalid/doc"
    );
    assert_eq!(
        core.body_links(ids[0].clone(), Some(document.binding.clone()))
            .await
            .unwrap()
            .links,
        vec!["https://example.invalid/doc".to_owned()]
    );
    assert_eq!(
        core.body_part(document.binding.clone(), "logo".into())
            .await
            .unwrap()
            .bytes,
        image
    );
    let translated = core
        .body_translation(&document.binding, "de".into(), false)
        .await
        .unwrap()
        .expect("cached translation must survive transparent partial->full upgrade");
    assert!(
        translated
            .iter()
            .flatten()
            .any(|segment| segment.contains("[de]"))
    );

    // A subsequent full->full replacement must clear upgraded_from_* and invalidate old bindings.
    {
        let mut service = core.accounts().unwrap();
        let identity = service.body_identity(&ids[0]).unwrap();
        let blobs = service.body_blobs();
        let blob = blobs.put(&replacement_raw).unwrap();
        let rendered =
            crate::mail::render::render_stored(&replacement_raw, &ids[0], false).unwrap();
        assert!(
            service
                .body_commit_download(&identity, &blob, &rendered, false, false)
                .unwrap()
        );
    }

    assert_missing(core.body_document_bound(document.binding.clone()).await);
    assert_missing(
        core.body_link(ids[0].clone(), 0, Some(document.binding.clone()))
            .await,
    );
    assert_missing(
        core.body_links(ids[0].clone(), Some(document.binding.clone()))
            .await,
    );
    assert_missing(
        core.body_part(document.binding.clone(), "logo".into())
            .await,
    );
    assert_missing(
        core.body_translation(&document.binding, "de".into(), false)
            .await,
    );
}

#[tokio::test]
async fn body_remote_image_url_reads_cached_slot_without_network_and_checks_bounds() {
    let raw_a = concat!(
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<p>Promo A</p><img src=\"https://cdn.example.test/promo/hero.png\" width=\"300\" height=\"200\">",
    )
    .as_bytes()
    .to_vec();
    let raw_b = concat!(
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<p>Promo B</p><img src=\"https://cdn.example.test/promo/other.png\" width=\"300\" height=\"200\">",
    )
    .as_bytes()
    .to_vec();
    let (_directory, core, ids, db) = fixture(&[&raw_a, &raw_b]);
    let document = core.body_document(ids[0].clone()).await.unwrap();
    let second = core.body_document(ids[1].clone()).await.unwrap();

    assert_eq!(
        core.body_remote_image_url(document.binding.clone(), 0)
            .await
            .unwrap(),
        "https://cdn.example.test/promo/hero.png"
    );
    assert_missing(
        core.body_remote_image_url(document.binding.clone(), 1)
            .await,
    );

    let mut forged = document.binding.clone();
    forged.identity = second.binding.identity;
    assert_missing(core.body_remote_image_url(forged, 0).await);

    db.execute(
        "UPDATE messages SET remote_state = 'deleted' WHERE id = ?1",
        [&ids[0]],
    )
    .unwrap();
    assert_missing(core.body_remote_image_url(document.binding, 0).await);
}

#[tokio::test]
async fn get_email_async_and_attachment_info_self_heal_outdated_cached_binary_pdf_metadata() {
    let mut pdf_bytes = b"%PDF-1.7\n1 0 obj\n<< /Length 256 >>\nstream\n".to_vec();
    for i in 0..256u32 {
        pdf_bytes.push(((i.wrapping_mul(197).wrapping_add(13)) & 0xFF) as u8);
    }
    pdf_bytes.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
    let encoded = STANDARD.encode(&pdf_bytes);
    // Attachment-only message (no HTML body) with missing Content-Type on the PDF part.
    let raw = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n\
         --outer\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n\r\n\
         --outer\r\nContent-Disposition: attachment; filename=\"invoice.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{encoded}\r\n\
         --outer--\r\n"
    );
    let (_directory, core, ids, db) = fixture(&[raw.as_bytes()]);
    let initial = core.get_email(&ids[0]).unwrap();
    assert!(
        !initial.body.as_ref().unwrap().has_html,
        "test requires a message without HTML so body_document is not involved"
    );
    assert_eq!(initial.attachments.len(), 1);
    let attachment_id = initial.attachments[0].id.clone();

    // Simulate a pre-fix SQLite cache (sanitizer_version = 10, inflated 416 KB size & text/plain mime).
    db.execute(
        "UPDATE message_bodies SET sanitizer_version = 10 WHERE message_id = ?1",
        [&ids[0]],
    )
    .unwrap();
    db.execute(
        "UPDATE message_parts SET size = 416000, mime_type = 'text/plain' WHERE message_id = ?1",
        [&ids[0]],
    )
    .unwrap();

    // 1. get_email_async immediately rebuilds from the intact local MIME blob and returns healed metadata.
    let healed = core.get_email_async(ids[0].clone()).await.unwrap();
    assert_eq!(healed.attachments.len(), 1);
    assert_eq!(healed.attachments[0].size, pdf_bytes.len() as u64);
    assert_eq!(healed.attachments[0].mime_type, "application/octet-stream");
    assert_eq!(
        db.query_row(
            "SELECT sanitizer_version FROM message_bodies WHERE message_id = ?1",
            [&ids[0]],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        SANITIZER_VERSION
    );

    // 2. attachment_info also self-heals independently if called first on an outdated cache.
    db.execute(
        "UPDATE message_bodies SET sanitizer_version = 10 WHERE message_id = ?1",
        [&ids[0]],
    )
    .unwrap();
    db.execute(
        "UPDATE message_parts SET size = 416000, mime_type = 'text/plain' WHERE message_id = ?1",
        [&ids[0]],
    )
    .unwrap();
    let info = core
        .attachment_info(ids[0].clone(), attachment_id.clone())
        .await
        .unwrap();
    assert_eq!(info.size, pdf_bytes.len() as u64);
    assert_eq!(info.mime_type, "application/octet-stream");
    assert_eq!(info.file_name, "invoice.pdf");

    // 3. attachment_content returns exact byte-for-byte PDF content.
    let saved = core
        .attachment_content(ids[0].clone(), attachment_id)
        .await
        .unwrap();
    assert_eq!(saved.bytes, pdf_bytes);
    assert_eq!(saved.info.size, pdf_bytes.len() as u64);

    // 4. Synchronous attachment_content_blocking on an unhealed v10 unnamed untyped binary
    //    attachment heals mime_type, file_name, and size directly from the raw MIME blob.
    let unnamed_raw = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n\
         --outer\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nplain\r\n\
         --outer\r\nContent-Disposition: attachment\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{encoded}\r\n\
         --outer--\r\n"
    );
    let (_dir2, core2, ids2, db2) = fixture(&[unnamed_raw.as_bytes()]);
    let unnamed_att_id = core2.get_email(&ids2[0]).unwrap().attachments[0].id.clone();
    db2.execute(
        "UPDATE message_bodies SET sanitizer_version = 10 WHERE message_id = ?1",
        [&ids2[0]],
    )
    .unwrap();
    db2.execute(
        "UPDATE message_parts SET size = 416000, mime_type = 'text/plain', filename = NULL WHERE message_id = ?1",
        [&ids2[0]],
    )
    .unwrap();
    let sync_file = core2
        .attachment_content_blocking(&ids2[0], &unnamed_att_id)
        .unwrap();
    assert_eq!(sync_file.bytes, pdf_bytes);
    assert_eq!(sync_file.info.size, pdf_bytes.len() as u64);
    assert_eq!(sync_file.info.mime_type, "application/octet-stream");
    assert_eq!(sync_file.info.file_name, "attachment");
}
