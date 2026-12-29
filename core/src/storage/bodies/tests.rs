use super::*;
use tempfile::TempDir;

fn fixture() -> (TempDir, Storage, BodyIdentity) {
    let directory = TempDir::new().unwrap();
    let store = Storage::open(directory.path()).unwrap();
    seed(&store.db);
    let identity = store.body_identity("message").unwrap();
    (directory, store, identity)
}

fn seed(db: &Connection) {
    db.execute_batch(
        "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
            VALUES ('account', 1, 'Test', 'test@example.invalid', 'source', '2026-10-19', '2026-10-19');
         INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable,
            attributes, unread_count, total_count, synced_at)
            VALUES ('folder', 'account', 'source', 'INBOX', 'Inbox', 'inbox', 1, '[]', 1, 1, '2026-10-19');
         INSERT INTO folder_sync_cursors(folder_id, uid_validity, window_start, window_capped,
            backfill_done, highest_uid, updated_at)
            VALUES ('folder', 10, '2026-09-19', 0, 1, 7, '2026-10-19');
         INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
            subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
            received_at, is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
            VALUES ('message', 'account', 'source', 'folder', 10, 7, 'Synthetic body test',
            'test@example.invalid', '[]', '[]', '[]', '2026-10-19', 0, 0, '[]', 1, 'present', '2026-10-19');"
    ).unwrap();
}

fn rendered(text: &str) -> Rendered {
    Rendered {
        plain_text: Some(text.into()),
        sanitized_html: Some("<p>synthetic</p>".into()),
        links: vec!["https://example.invalid/body".into()],
        remote_images_blocked: 2,
        truncated: false,
        parts: vec![RenderedPart {
            part_index: 1,
            content_id: Some("synthetic".into()),
            filename: Some("synthetic.txt".into()),
            mime_type: "text/plain".into(),
            size: 9,
            is_inline: false,
        }],
        list_unsubscribe: None,
    }
}

fn body_state(store: &Storage) -> (String, Option<String>, String) {
    store
        .db
        .query_row(
            "SELECT body_state, body_failure, preview FROM messages WHERE id = 'message'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
}

#[test]
fn v3_upgrade_preserves_headers_and_previous_migration_history() {
    use crate::storage::migrations::{MIGRATIONS, apply};

    let directory = TempDir::new().unwrap();
    let mut db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    apply(&mut db, &MIGRATIONS[..3]).unwrap();
    seed(&db);
    let history = |db: &Connection| {
        db.prepare(
            "SELECT version, checksum FROM schema_migrations WHERE version <= 3 ORDER BY version",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
    };
    let before = history(&db);
    drop(db);
    let store = Storage::open(directory.path()).unwrap();
    assert_eq!(history(&store.db), before);
    assert_eq!(
        store
            .db
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        MIGRATIONS.last().unwrap().version
    );
    assert_eq!(store.body_identity("message").unwrap().uid, 7);
    assert_eq!(body_state(&store), ("missing".into(), None, String::new()));
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT subject FROM messages WHERE id = 'message'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "Synthetic body test"
    );
}

#[test]
fn blobs_are_hashed_reused_bounded_and_not_referenced_by_partial_writes() {
    let directory = TempDir::new().unwrap();
    let blobs = BlobStore::open(directory.path()).unwrap();
    let raw = b"Content-Type: text/plain\r\n\r\nsynthetic";
    let reference = blobs.put(raw).unwrap();
    assert_eq!(reference.sha256, format!("{:x}", Sha256::digest(raw)));
    assert_eq!(reference.size, raw.len() as u64);
    assert_eq!(blobs.read(&reference).unwrap(), raw);
    let path = blobs
        .root
        .join(&reference.sha256[..2])
        .join(&reference.sha256);
    let modified = SystemTime::now() - std::time::Duration::from_secs(600);
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(blobs.clone().put(raw).unwrap(), reference);
    assert!(fs::metadata(&path).unwrap().modified().unwrap() > modified);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);

    fs::write(&path, b"changed").unwrap();
    assert_eq!(
        blobs.read(&reference).unwrap_err().code,
        ErrorCode::StorageUnavailable
    );
    assert_eq!(
        blobs.put(raw).unwrap_err().code,
        ErrorCode::StorageUnavailable
    );
    let invalid = StoredBlob {
        sha256: "../not-a-blob".into(),
        size: 0,
    };
    assert!(blobs.read(&invalid).is_err());
    let invalid = StoredBlob {
        sha256: reference.sha256,
        size: MAX_MESSAGE_BYTES as u64 + 1,
    };
    assert!(blobs.read(&invalid).is_err());
}

#[test]
fn filesystem_error_does_not_produce_a_body_reference() {
    let (_directory, mut store, identity) = fixture();
    assert!(store.body_begin(&identity).unwrap());
    let raw = b"blocked synthetic write";
    let hash = format!("{:x}", Sha256::digest(raw));
    fs::write(store.blobs.root.join(&hash[..2]), b"not a directory").unwrap();
    assert_eq!(
        store.blobs.put(raw).unwrap_err().code,
        ErrorCode::StorageUnavailable
    );
    assert!(store.body_cache(&identity).unwrap().is_none());
    assert_eq!(body_state(&store).0, "fetching");
    assert!(
        store
            .body_fail(&identity, BodyFailureCode::Storage)
            .unwrap()
    );
    assert_eq!(body_state(&store).1.as_deref(), Some("storage"));
}

#[test]
fn concurrent_identical_puts_share_one_complete_blob() {
    let directory = TempDir::new().unwrap();
    let blobs = BlobStore::open(directory.path()).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(4));
    let writers: Vec<_> = (0..4)
        .map(|_| {
            let blobs = blobs.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                blobs.put(&vec![b'x'; 64 * 1024]).unwrap()
            })
        })
        .collect();
    let references: Vec<_> = writers
        .into_iter()
        .map(|writer| writer.join().unwrap())
        .collect();
    assert!(
        references
            .iter()
            .all(|reference| reference == &references[0])
    );
    assert_eq!(blobs.read(&references[0]).unwrap(), vec![b'x'; 64 * 1024]);
    let shard = blobs.root.join(&references[0].sha256[..2]);
    assert_eq!(fs::read_dir(shard).unwrap().count(), 1);
}

#[test]
fn commit_is_atomic_and_preview_counts_unicode_characters() {
    let (_directory, mut store, identity) = fixture();
    let blob = store.blobs.put(b"synthetic MIME").unwrap();
    let value = rendered(&"字🙂".repeat(120));
    assert!(!store.body_commit(&identity, &blob, &value).unwrap());
    assert!(store.body_begin(&identity).unwrap());
    assert!(!store.body_begin(&identity).unwrap());
    assert!(store.body_commit(&identity, &blob, &value).unwrap());
    let saved = store.body_cache(&identity).unwrap().unwrap();
    assert_eq!(saved.raw, blob);
    assert!(saved.rendered == value);
    assert_eq!(saved.sanitizer_version, SANITIZER_VERSION);
    assert_eq!(
        body_state(&store),
        ("ready".into(), None, "字🙂".repeat(100))
    );
    let preview_state: String = store
        .db
        .query_row("SELECT preview_state FROM messages", [], |row| row.get(0))
        .unwrap();
    assert_eq!(preview_state, "ready");

    let mut invalid = rendered("must roll back");
    invalid.parts.push(invalid.parts[0].clone());
    assert_eq!(
        store
            .body_commit(&identity, &blob, &invalid)
            .unwrap_err()
            .code,
        ErrorCode::StorageUnavailable
    );
    assert!(store.body_cache(&identity).unwrap().unwrap().rendered == value);
    assert_eq!(body_state(&store).2, "字🙂".repeat(100));
    assert!(!store.body_reset(&identity).unwrap());
    assert!(
        !store
            .body_fail(&identity, BodyFailureCode::Protocol)
            .unwrap()
    );

    store
        .db
        .execute("UPDATE message_bodies SET sanitizer_version = 0", [])
        .unwrap();
    assert_eq!(
        store
            .body_cache(&identity)
            .unwrap()
            .unwrap()
            .sanitizer_version,
        0
    );
    assert!(
        store
            .body_commit(&identity, &blob, &rendered("rebuilt"))
            .unwrap()
    );
    assert_eq!(
        store
            .body_cache(&identity)
            .unwrap()
            .unwrap()
            .sanitizer_version,
        SANITIZER_VERSION
    );
}

#[test]
fn partial_body_marker_defaults_off_and_full_replacement_clears_it() {
    let (_directory, mut store, identity) = fixture();
    let partial = store.blobs.put(b"synthetic partial MIME").unwrap();
    assert!(store.body_begin(&identity).unwrap());
    assert!(
        store
            .body_commit_download(&identity, &partial, &rendered("partial"), true, false)
            .unwrap()
    );
    let cached = store.body_cache(&identity).unwrap().unwrap();
    assert!(cached.is_partial);
    assert!(store.body_is_partial(&identity).unwrap());

    let complete = store.blobs.put(b"synthetic complete MIME").unwrap();
    assert!(
        store
            .body_commit_download(&identity, &complete, &rendered("complete"), false, false)
            .unwrap()
    );
    let cached = store.body_cache(&identity).unwrap().unwrap();
    assert!(!cached.is_partial);
    assert!(!store.body_is_partial(&identity).unwrap());
    let retired: i64 = store
        .db
        .query_row(
            "SELECT COUNT(*) FROM blob_retirements WHERE raw_sha256 = ?1",
            [&partial.sha256],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(retired, 1);
}

#[test]
fn every_read_and_transition_rejects_a_changed_identity() {
    let mutations = [
        "UPDATE accounts SET revision = revision + 1",
        "UPDATE accounts SET mailbox_source_id = 'another-source'",
        "UPDATE folders SET selectable = 0",
        "UPDATE folders SET remote_name = 'Moved'",
        "UPDATE folder_sync_cursors SET uid_validity = 11; UPDATE messages SET remote_state = 'stale'",
        "UPDATE messages SET remote_state = 'deleted'",
        "UPDATE messages SET remote_state = 'stale'",
        "UPDATE messages SET uid = 8",
    ];
    for mutation in mutations {
        let (_directory, mut store, identity) = fixture();
        let blob = store.blobs.put(b"synthetic MIME").unwrap();
        assert!(store.body_begin(&identity).unwrap());
        store.db.execute_batch(mutation).unwrap();
        assert!(
            !store.body_identity_current(&identity).unwrap(),
            "{mutation}"
        );
        assert!(!store.body_begin(&identity).unwrap(), "{mutation}");
        assert!(
            !store
                .body_commit(&identity, &blob, &rendered("old flight"))
                .unwrap(),
            "{mutation}"
        );
        assert!(
            !store
                .body_fail(&identity, BodyFailureCode::Network)
                .unwrap(),
            "{mutation}"
        );
        assert!(!store.body_reset(&identity).unwrap(), "{mutation}");
        assert!(
            matches!(
                store.body_cache(&identity),
                Err(AppError {
                    code: ErrorCode::NotFound,
                    ..
                })
            ),
            "{mutation}"
        );
        assert_eq!(body_state(&store).0, "fetching", "{mutation}");
    }
}

#[test]
fn changing_header_size_does_not_change_body_identity() {
    let (_directory, mut store, identity) = fixture();
    let blob = store.blobs.put(b"synthetic MIME").unwrap();
    assert!(store.body_begin(&identity).unwrap());
    store
        .db
        .execute("UPDATE messages SET size = 123", [])
        .unwrap();
    assert!(store.body_identity_current(&identity).unwrap());
    assert!(
        store
            .body_commit(&identity, &blob, &rendered("body"))
            .unwrap()
    );
    assert!(store.body_cache(&identity).unwrap().is_some());
}

#[test]
fn failed_writes_report_storage_instead_of_claiming_a_failed_state() {
    let (_directory, mut store, identity) = fixture();
    assert!(store.body_begin(&identity).unwrap());
    store.db.pragma_update(None, "query_only", true).unwrap();
    assert_eq!(
        store
            .body_fail(&identity, BodyFailureCode::Network)
            .unwrap_err()
            .code,
        ErrorCode::StorageUnavailable
    );
    assert_eq!(
        store.body_reset(&identity).unwrap_err().code,
        ErrorCode::StorageUnavailable
    );
    assert_eq!(body_state(&store).0, "fetching");
}

#[test]
fn resource_reads_scope_cids_and_links_to_ready_current_messages() {
    let (_directory, mut store, identity) = fixture();
    assert!(store.body_raw(&identity).unwrap().is_none());
    assert!(store.body_part(&identity, "synthetic").unwrap().is_none());
    assert!(store.body_link(&identity, 0).unwrap().is_none());
    let blob = store.blobs.put(b"synthetic CID MIME").unwrap();
    let mut value = rendered("body");
    value.parts[0].is_inline = true;
    let mut duplicate = value.parts[0].clone();
    duplicate.part_index = 3;
    value.parts.insert(0, duplicate);
    assert!(store.body_begin(&identity).unwrap());
    assert!(store.body_commit(&identity, &blob, &value).unwrap());
    assert_eq!(store.body_raw(&identity).unwrap().unwrap(), blob);
    assert_eq!(
        store.body_stamp(&identity).unwrap().unwrap(),
        (blob.clone(), SANITIZER_VERSION)
    );
    let (saved_blob, part) = store.body_part(&identity, "synthetic").unwrap().unwrap();
    assert_eq!(saved_blob, blob);
    assert_eq!(part.part_index, 1);
    // Content-IDs are compared without ASCII case, as providers disagree on it.
    let (_, case_folded) = store.body_part(&identity, "SyNtHeTiC").unwrap().unwrap();
    assert_eq!(case_folded.part_index, 1);
    assert!(store.body_part(&identity, "unknown").unwrap().is_none());
    assert_eq!(
        store.body_link(&identity, 0).unwrap().as_deref(),
        Some("https://example.invalid/body")
    );
    assert!(store.body_link(&identity, 1).unwrap().is_none());
    assert!(store.body_link(&identity, usize::MAX).unwrap().is_none());
    store
        .db
        .execute("UPDATE accounts SET revision = 2", [])
        .unwrap();
    assert_eq!(
        store.body_raw(&identity).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(matches!(
        store.body_part(&identity, "synthetic"),
        Err(AppError {
            code: ErrorCode::NotFound,
            ..
        })
    ));
    assert_eq!(
        store.body_link(&identity, 0).unwrap_err().code,
        ErrorCode::NotFound
    );
}

#[test]
fn sanitizer_rebuild_withdraws_ready_resources_and_can_fail_or_be_cancelled() {
    let (_directory, mut store, identity) = fixture();
    let blob = store.blobs.put(b"cached MIME").unwrap();
    assert!(!store.body_rebuild(&identity).unwrap());
    assert!(store.body_begin(&identity).unwrap());
    assert!(
        store
            .body_commit(&identity, &blob, &rendered("old"))
            .unwrap()
    );
    store
        .db
        .execute("UPDATE message_bodies SET sanitizer_version = 0", [])
        .unwrap();
    let cached = store.body_cache(&identity).unwrap().unwrap();
    assert_eq!(cached.sanitizer_version, 0);
    assert!(store.body_rebuild(&identity).unwrap());
    assert!(!store.body_rebuild(&identity).unwrap());
    assert!(store.body_cache(&identity).unwrap().is_none());
    assert!(store.body_raw(&identity).unwrap().is_none());
    assert!(
        store
            .body_fail(&identity, BodyFailureCode::Protocol)
            .unwrap()
    );
    assert_eq!(body_state(&store).1.as_deref(), Some("protocol"));
    assert!(store.body_begin(&identity).unwrap());
    assert!(
        store
            .body_commit(&identity, &cached.raw, &rendered("rebuilt"))
            .unwrap()
    );
    assert!(store.body_rebuild(&identity).unwrap());
    assert!(store.body_reset(&identity).unwrap());
    assert_eq!(body_state(&store).0, "missing");
    assert!(store.body_raw(&identity).unwrap().is_none());
}

#[test]
fn ordinary_open_preserves_bound_mail_and_its_referenced_blob() {
    let dir = crate::storage::bound_test_dir();
    let id = uuid::Uuid::new_v4();
    let path = dir.path().join(crate::bound_database_name(id));
    fs::write(&path, []).unwrap();
    crate::initialize_bound_database(&path, id).unwrap();
    let open = || Storage::open_with(dir.path(), Some(id), None, None);
    let mut store = open().unwrap();
    seed(&store.db);
    let identity = store.body_identity("message").unwrap();
    let blob = store.blobs.put(b"retained MIME").unwrap();
    assert!(store.body_begin(&identity).unwrap());
    assert!(
        store
            .body_commit(&identity, &blob, &rendered("cached"))
            .unwrap()
    );
    drop(store);

    let plain = dir.path().join("mailx.sqlite3");
    assert_eq!(
        Storage::open(dir.path()).err().unwrap().code,
        ErrorCode::StorageIncompatible
    );
    assert!(!plain.exists());
    let reopened = open().unwrap();
    assert_eq!(reopened.blobs.read(&blob).unwrap(), b"retained MIME");
    assert_eq!(body_state(&reopened).0, "ready");
    drop(reopened);
    fs::copy(&path, &plain).unwrap();
    assert_eq!(open().err().unwrap().code, ErrorCode::StorageIncompatible);
    fs::remove_file(&path).unwrap();
    assert_eq!(
        Storage::open(dir.path()).err().unwrap().code,
        ErrorCode::StorageIncompatible
    );
    assert!(crate::validate_candidate_database(&plain).is_err());
}

#[test]
fn ordinary_open_rejects_instance_layout_before_creating_files() {
    let dir = TempDir::new().unwrap();
    let auth = dir.path().join("auth");
    let mail = dir.path().join("mail");
    fs::create_dir(&auth).unwrap();
    fs::create_dir(&mail).unwrap();
    fs::write(auth.join("instance.sqlite3"), b"auth").unwrap();
    fs::write(mail.join("vault.enc"), b"vault").unwrap();
    for path in [dir.path(), &auth, &mail] {
        assert_eq!(
            Storage::open(path).err().unwrap().code,
            ErrorCode::StorageIncompatible
        );
        assert!(!path.join("mailx.lock").exists());
        assert!(!path.join("mailx.sqlite3").exists());
    }
}

#[test]
fn startup_recovers_fetching_and_cleans_only_unreferenced_owned_files() {
    let (directory, mut store, identity) = fixture();
    let referenced = store.blobs.put(b"retained MIME").unwrap();
    assert!(store.body_begin(&identity).unwrap());
    assert!(
        store
            .body_commit(&identity, &referenced, &rendered("cached offline"))
            .unwrap()
    );
    let orphan = store.blobs.put(b"orphan MIME").unwrap();
    let orphan_path = store
        .blobs
        .root
        .join(&orphan.sha256[..2])
        .join(&orphan.sha256);
    let shard = orphan_path.parent().unwrap();
    let temporary = shard.join(format!(".mailx-blob-{}.tmp", Uuid::new_v4()));
    fs::write(&temporary, b"unfinished").unwrap();
    let unknown = shard.join("unrelated-user-file");
    fs::write(&unknown, b"keep").unwrap();
    store
        .db
        .execute(
            "UPDATE messages SET body_state = 'fetching', body_failure = 'network'",
            [],
        )
        .unwrap();
    store
        .db
        .execute(
            "INSERT INTO body_inflight (message_id) VALUES (?1)",
            [&identity.message_id],
        )
        .unwrap();
    drop(store);
    let store = Storage::open(directory.path()).unwrap();
    assert_eq!(body_state(&store).0, "missing");
    assert!(body_state(&store).1.is_none());
    assert_eq!(store.blobs.read(&referenced).unwrap(), b"retained MIME");
    assert!(!orphan_path.exists());
    assert!(!temporary.exists());
    assert!(unknown.exists());
    assert_eq!(
        store
            .blobs
            .cleanup(&HashSet::from([referenced.sha256]))
            .unwrap(),
        0
    );
}

#[test]
fn schema_constraints_and_cascades_leave_blob_collection_for_startup() {
    let (directory, mut store, identity) = fixture();
    let blob = store.blobs.put(b"cascade MIME").unwrap();
    assert!(store.body_begin(&identity).unwrap());
    assert!(
        store
            .body_commit(&identity, &blob, &rendered("content"))
            .unwrap()
    );
    assert!(
        store
            .db
            .execute("UPDATE messages SET body_state = 'anything'", [])
            .is_err()
    );
    assert!(
        store
            .db
            .execute("UPDATE message_bodies SET truncated = 2", [])
            .is_err()
    );
    assert!(
        store
            .db
            .execute("UPDATE message_parts SET is_inline = 2", [])
            .is_err()
    );
    assert!(
        store
            .db
            .execute("UPDATE message_bodies SET raw_size = 'text'", [])
            .is_err()
    );
    store
        .db
        .execute("DELETE FROM messages WHERE id = 'message'", [])
        .unwrap();
    for table in ["message_bodies", "message_parts"] {
        assert_eq!(
            store
                .db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                    .get::<_, u32>(0))
                .unwrap(),
            0
        );
    }
    assert!(store.blobs.read(&blob).is_ok());
    drop(store);
    let store = Storage::open(directory.path()).unwrap();
    assert!(store.blobs.read(&blob).is_err());
}

#[cfg(unix)]
#[test]
fn cleanup_and_reads_never_follow_symlinks() {
    use std::os::unix::fs::symlink;

    let directory = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let blobs = BlobStore::open(directory.path()).unwrap();
    let hash = "a".repeat(64);
    let external_file = outside.path().join(&hash);
    fs::write(&external_file, b"outside").unwrap();
    symlink(outside.path(), blobs.root.join("aa")).unwrap();
    symlink(
        &external_file,
        blobs
            .root
            .join(format!(".mailx-blob-{}.tmp", Uuid::new_v4())),
    )
    .unwrap();
    assert_eq!(blobs.cleanup(&HashSet::new()).unwrap(), 0);
    assert_eq!(fs::read(&external_file).unwrap(), b"outside");
    assert!(
        blobs
            .read(&StoredBlob {
                sha256: hash,
                size: 7
            })
            .is_err()
    );

    let raw = b"symlink target";
    let hash = format!("{:x}", Sha256::digest(raw));
    let shard = blobs.root.join(&hash[..2]);
    fs::create_dir(&shard).unwrap();
    let target = outside.path().join("target");
    fs::write(&target, raw).unwrap();
    symlink(&target, shard.join(&hash)).unwrap();
    assert!(blobs.put(raw).is_err());
    assert!(
        blobs
            .read(&StoredBlob {
                sha256: hash,
                size: raw.len() as u64
            })
            .is_err()
    );
    assert_eq!(blobs.cleanup(&HashSet::new()).unwrap(), 0);
    assert_eq!(fs::read(target).unwrap(), raw);
}

fn has_attachment(store: &Storage) -> bool {
    store
        .db
        .query_row(
            "SELECT has_attachment FROM messages WHERE id = 'message'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn part(index: usize, is_inline: bool) -> RenderedPart {
    RenderedPart {
        part_index: index,
        content_id: is_inline.then(|| format!("cid{index}")),
        filename: Some(format!("file{index}")),
        mime_type: "application/octet-stream".into(),
        size: 3,
        is_inline,
    }
}

/// Commits `parts` as a first download, or as a rebuild of an already ready body.
fn commit_parts(store: &mut Storage, identity: &BodyIdentity, parts: Vec<RenderedPart>) {
    let blob = store.blobs.put(b"synthetic MIME").unwrap();
    let mut value = rendered("body");
    value.parts = parts;
    assert!(store.body_begin(identity).unwrap() || store.body_rebuild(identity).unwrap());
    assert!(store.body_commit(identity, &blob, &value).unwrap());
}

#[test]
fn downloading_the_body_replaces_the_header_estimate_with_the_real_attachments() {
    // The fixture message starts out flagged as having an attachment.
    let (_directory, mut store, identity) = fixture();
    assert!(has_attachment(&store));
    // Only an inline image: the estimate was too high.
    commit_parts(&mut store, &identity, vec![part(1, true)]);
    assert!(!has_attachment(&store));
    // A real attachment next to an inline one: the estimate was too low.
    commit_parts(&mut store, &identity, vec![part(1, true), part(2, false)]);
    assert!(has_attachment(&store));
    // No parts at all.
    commit_parts(&mut store, &identity, vec![]);
    assert!(!has_attachment(&store));
}

#[test]
fn a_failed_commit_leaves_the_estimate_alone() {
    let (_directory, mut store, identity) = fixture();
    let blob = store.blobs.put(b"synthetic MIME").unwrap();
    let mut value = rendered("body");
    value.parts = vec![];
    // Not fetching yet, so the commit is refused and nothing changes.
    assert!(!store.body_commit(&identity, &blob, &value).unwrap());
    assert!(has_attachment(&store));
}

#[test]
fn queue_snapshots_move_into_blobs_once_and_the_move_can_rerun() {
    use crate::storage::migrations::{MIGRATIONS, apply};

    let draft = "d".repeat(36);
    let row = "r".repeat(36);
    let directory = TempDir::new().unwrap();
    let mut db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    apply(&mut db, &MIGRATIONS[..8]).unwrap();
    seed(&db);
    db.execute(
        "INSERT INTO drafts(id, account_id, kind, to_addresses, cc_addresses, bcc_addresses,
         subject, body_text, created_at, updated_at, client_mutation_id, create_canonical)
         VALUES (?1, 'account', 'new', '[]', '[]', '[]', 'hi', 'body', 't', 't', ?2, '{}')",
        rusqlite::params![draft, "m".repeat(36)],
    )
    .unwrap();
    let mime = b"Content-Type: text/plain\r\n\r\nlegacy queue snapshot\r\n";
    db.execute(
        "INSERT INTO outbox(id, draft_id, account_id, client_mutation_id, queue_canonical,
         message_id, mime, envelope, subject, recipients_preview, recipient_count, state,
         not_before, accepted_at, first_queued_at, created_at, updated_at)
         VALUES (?2, ?1, 'account', ?4, '{}', '<a@example.invalid>', ?3, '{}', 'hi',
                 '[]', 1, 'accepted', 't', 't', 't', 't', 't')",
        rusqlite::params![draft, row, mime.as_slice(), "c".repeat(36)],
    )
    .unwrap();
    drop(db);

    let store = Storage::open(directory.path()).unwrap();
    let (hash, size, stored): (String, i64, Option<Vec<u8>>) = store
        .db
        .query_row(
            "SELECT snapshot_hash, snapshot_size, mime FROM outbox WHERE id = ?1",
            [&row],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(stored, None, "the column is cleared once the blob exists");
    assert_eq!(size, mime.len() as i64);
    let reference = crate::storage::bodies::StoredBlob {
        sha256: hash.clone(),
        size: size as u64,
    };
    assert_eq!(store.blobs.read(&reference).unwrap(), mime);
    drop(store);

    // Rerunning finds nothing to move and leaves the blob alone.
    let store = Storage::open(directory.path()).unwrap();
    let hash_again: String = store
        .db
        .query_row(
            "SELECT snapshot_hash FROM outbox WHERE id = ?1",
            [&row],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(hash_again, hash);
    assert!(store.blobs.read(&reference).is_ok());
}

#[test]
fn cleanup_keeps_draft_attachment_blobs_and_unreleased_snapshots() {
    let draft = "d".repeat(36);
    let kept_row = "k".repeat(36);
    let old_row = "o".repeat(36);
    let attachment = "a".repeat(36);
    let directory = TempDir::new().unwrap();
    let mut store = Storage::open(directory.path()).unwrap();
    seed(&store.db);
    store
        .db
        .execute(
            "INSERT INTO drafts(id, account_id, kind, to_addresses, cc_addresses, bcc_addresses,
             subject, body_text, created_at, updated_at, client_mutation_id, create_canonical)
             VALUES (?1, 'account', 'new', '[]', '[]', '[]', 'hi', 'body', 't', 't', ?2, '{}')",
            rusqlite::params![draft, "m".repeat(36)],
        )
        .unwrap();
    let attached = store.blobs.put(b"attached").unwrap();
    store
        .db
        .execute(
            "INSERT INTO draft_attachments(draft_id, id, file_name, media_type, size, blob_hash,
             origin, created_at)
             VALUES (?1, ?2, 'a.txt', 'text/plain', ?3, ?4, 'user', 't')",
            rusqlite::params![draft, attachment, attached.size as i64, attached.sha256],
        )
        .unwrap();
    let snapshot = store.blobs.put(b"snapshot").unwrap();
    store
        .db
        .execute(
            "INSERT INTO outbox(id, account_id, client_mutation_id, queue_canonical, message_id,
             snapshot_hash, snapshot_size, envelope, subject, recipients_preview, recipient_count,
             state, not_before, first_queued_at, created_at, updated_at)
             VALUES (?1, 'account', ?4, '{}', '<a@example.invalid>', ?2, ?3, '{}', 'hi',
                     '[]', 1, 'queued', 't', 't', 't', 't')",
            rusqlite::params![
                kept_row,
                snapshot.sha256,
                snapshot.size as i64,
                "c".repeat(36)
            ],
        )
        .unwrap();
    let released = store.blobs.put(b"released").unwrap();
    store
        .db
        .execute(
            "INSERT INTO outbox(id, account_id, client_mutation_id, queue_canonical, message_id,
             envelope, subject, recipients_preview, recipient_count, state, not_before,
             first_queued_at, created_at, updated_at)
             VALUES (?1, 'account', ?2, '{}', '<b@example.invalid>', '{}', 'hi', '[]', 1,
                     'canceled', 't', 't', 't', 't')",
            [&old_row, &"z".repeat(36)],
        )
        .unwrap();
    store.recover_bodies().unwrap();
    assert!(store.blobs.read(&attached).is_ok());
    assert!(store.blobs.read(&snapshot).is_ok());
    assert!(store.blobs.read(&released).is_err());
}

#[test]
fn body_prefetch_neighbors_returns_missing_linked_adjacent_rows_in_same_folder() {
    let (_directory, store, _) = fixture();
    store
        .db
        .execute_batch(
            "DELETE FROM messages;
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role,
                selectable, attributes, unread_count, total_count, synced_at)
                VALUES ('other', 'account', 'source', 'Archive', 'Archive', 'archive', 1, '[]', 0, 1, '2026-10-19');
             INSERT INTO folder_sync_cursors(folder_id, uid_validity, window_start, window_capped,
                backfill_done, highest_uid, updated_at)
                VALUES ('other', 10, '2026-09-19', 0, 1, 1, '2026-10-19');",
        )
        .unwrap();
    let rows = [
        (
            "m0",
            "folder",
            1,
            "2026-10-19T00:00:00.000Z",
            "missing",
            "linked",
        ),
        (
            "m1",
            "folder",
            2,
            "2026-10-19T00:01:00.000Z",
            "missing",
            "linked",
        ),
        (
            "m2",
            "folder",
            3,
            "2026-10-19T00:02:00.000Z",
            "ready",
            "linked",
        ),
        (
            "m3",
            "folder",
            4,
            "2026-10-19T00:03:00.000Z",
            "ready",
            "linked",
        ),
        (
            "m4",
            "folder",
            5,
            "2026-10-19T00:04:00.000Z",
            "missing",
            "detached",
        ),
        (
            "m5",
            "folder",
            6,
            "2026-10-19T00:05:00.000Z",
            "missing",
            "linked",
        ),
        (
            "m6",
            "folder",
            7,
            "2026-10-19T00:06:00.000Z",
            "missing",
            "linked",
        ),
        (
            "other1",
            "other",
            1,
            "2026-10-19T00:03:30.000Z",
            "missing",
            "linked",
        ),
    ];
    for (id, folder, uid, received_at, body_state, link_state) in rows {
        store
            .db
            .execute(
                "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                    subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
                    received_at, is_read, is_flagged, flags, has_attachment, remote_state,
                    body_state, sync_link_state, updated_at)
                 VALUES (?1, 'account', 'source', ?2, 10, ?3, ?1, 'test@example.invalid',
                    '[]', '[]', '[]', ?4, 0, 0, '[]', 0, 'present', ?5, ?6, '2026-10-19')",
                params![id, folder, uid, received_at, body_state, link_state],
            )
            .unwrap();
    }

    // Immediate 2 older of m3 are m2 (ready, skipped) and m1 (missing, included); m0 is distance 3.
    // Immediate 2 newer of m3 are m4 (detached, skipped) and m5 (missing, included); m6 is distance 3.
    assert_eq!(
        store.body_prefetch_neighbors("m3").unwrap(),
        vec!["m1".to_string(), "m5".to_string()]
    );
    assert!(store.body_prefetch_neighbors("m4").unwrap().is_empty());
    assert!(store.body_prefetch_neighbors("unknown").unwrap().is_empty());
}

#[test]
fn runtime_prune_respects_retirement_age_file_reuse_and_live_references() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = Storage::open(directory.path()).unwrap();
    let account = store.ensure_local_account().unwrap();
    let now = Utc::now();
    let old = now - TimeDelta::minutes(10);

    // Find two distinct payloads that share the same two-hex shard directory to
    // exercise coalesced per-shard directory sync across batch deletion.
    let mut seen_shards = std::collections::HashMap::<String, Vec<u8>>::new();
    let mut same_shard_pair = None;
    for idx in 0_u32..4096 {
        let payload = format!("retired shard collision candidate {idx}").into_bytes();
        let digest = format!("{:x}", Sha256::digest(&payload));
        let shard = digest[..2].to_owned();
        if let Some(prev) = seen_shards.insert(shard, payload.clone()) {
            same_shard_pair = Some((prev, payload));
            break;
        }
    }
    let (shard_payload_a, shard_payload_b) = same_shard_pair.expect("two blobs sharing shard");
    let retired_a = store.blobs.put(&shard_payload_a).unwrap();
    let retired_b = store.blobs.put(&shard_payload_b).unwrap();
    assert_eq!(&retired_a.sha256[..2], &retired_b.sha256[..2]);

    let fresh = store.blobs.put(b"newly retired").unwrap();
    let reused = store.blobs.put(b"recently reused").unwrap();
    let live = store.blobs.put(b"outbox snapshot").unwrap();
    let missing = "f".repeat(64);
    for (hash, retired_at) in [
        (&retired_a.sha256, old),
        (&retired_b.sha256, old),
        (&fresh.sha256, now),
        (&reused.sha256, old),
        (&live.sha256, old),
        (&missing, old),
    ] {
        store
            .db
            .execute(
                "INSERT INTO blob_retirements (raw_sha256, reason, retired_at) VALUES (?1, 'test', ?2)",
                params![hash, retired_at.to_rfc3339_opts(SecondsFormat::Millis, true)],
            )
            .unwrap();
    }
    let root = store.blobs.root.clone();
    let path = |blob: &StoredBlob| root.join(&blob.sha256[..2]).join(&blob.sha256);
    for blob in [&retired_a, &retired_b, &fresh, &reused, &live] {
        OpenOptions::new()
            .write(true)
            .open(path(blob))
            .unwrap()
            .set_modified(old.into())
            .unwrap();
    }
    assert_eq!(store.blobs.put(b"recently reused").unwrap(), reused);
    store
        .db
        .execute(
            "INSERT INTO outbox(id, account_id, client_mutation_id, queue_canonical, message_id,
                 snapshot_hash, snapshot_size, envelope, subject, recipients_preview, recipient_count,
                 state, not_before, first_queued_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, '{}', '<a@example.invalid>', ?4, ?5, '{}', 'hi',
                     '[]', 1, 'queued', 't', 't', 't', 't')",
            params![
                Uuid::new_v4().to_string(),
                account,
                Uuid::new_v4().to_string(),
                live.sha256,
                i64::try_from(live.size).unwrap()
            ],
        )
        .unwrap();

    assert_eq!(store.prune_retired_blobs(300, 100).unwrap(), 3);
    assert_eq!(store.prune_retired_blobs(300, 100).unwrap(), 0);
    assert!(!path(&retired_a).exists());
    assert!(!path(&retired_b).exists());
    let has_ticket = |hash: &str| {
        store
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM blob_retirements WHERE raw_sha256 = ?1)",
                [hash],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
    };
    assert!(!has_ticket(&retired_a.sha256));
    assert!(!has_ticket(&retired_b.sha256));
    assert!(!has_ticket(&missing));
    for blob in [&fresh, &reused, &live] {
        assert!(path(blob).is_file());
        assert!(has_ticket(&blob.sha256));
    }
}

#[test]
fn blob_put_reuses_fresh_readonly_blob_without_failing() {
    let directory = TempDir::new().unwrap();
    let blobs = BlobStore::open(directory.path()).unwrap();
    let raw = b"From: a@example.test\r\nSubject: ReadOnly\r\n\r\nhello";
    let reference = blobs.put(raw).unwrap();
    let path = blobs
        .root
        .join(&reference.sha256[..2])
        .join(&reference.sha256);

    let original_perms = fs::metadata(&path).unwrap().permissions();
    let mut readonly_perms = original_perms.clone();
    readonly_perms.set_readonly(true);
    fs::set_permissions(&path, readonly_perms).unwrap();

    let reused = blobs.put(raw);

    fs::set_permissions(&path, original_perms).unwrap();

    assert_eq!(reused.unwrap(), reference);
}
