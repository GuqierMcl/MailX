use super::*;
use crate::{
    BackupChange,
    accounts::{AccountService, sync_plan::tests::config},
    secrets::test_support::MemorySecrets,
};
use serde_json::json;
use std::sync::Arc;
use tempfile::TempDir;
use uuid::Uuid;

fn fixture() -> (TempDir, Storage) {
    let dir = TempDir::new().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    let db = &storage.db;
    db.execute_batch(
        "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
         VALUES('a',1,'Test','test@example.invalid','box','t','t');
         INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,
             attributes,unread_count,total_count,synced_at)
         VALUES('f','a','box','INBOX','Inbox','inbox',1,'[]',0,1,'t');
         INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,
             subject,from_address,to_addresses,cc_addresses,reply_to_addresses,
             received_at,is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
         VALUES('m','a','box','f',7,1,'Test','test@example.invalid','[]','[]','[]','t',1,0,'[]',0,'present','t');
         INSERT INTO mail_backup_collections(id,created_at) VALUES('c','t'),('other','t');
         INSERT INTO mail_backup_sources(id,collection_id,account_id,mailbox_source_id,backend,display_name,address,attached_at)
         VALUES('s','c','a','box','imapSmtp','Test','test@example.invalid','t');"
    ).unwrap();
    db.execute_batch(
        "INSERT INTO mail_backup_copies(id,source_id,original_id,content_version,object_key,raw_sha256,raw_size,header_json,received_at,time_basis,saved_at)
         VALUES('copy','s','m',0,'gmail:1',lower(hex(zeroblob(32))),100,'{}','t','unknown','t');
         INSERT INTO mail_backup_memberships(copy_id,source_id,original_id,folder_id,folder_path,generation,uid,position_version,content_version)
         VALUES('copy','s','m','f','INBOX',7,1,0,0);
         INSERT INTO mail_backup_parts(copy_id,part_index,mime_type,size,is_inline) VALUES('copy',1,'text/plain',4,0);
         INSERT INTO mail_backup_links(message_id,source_id,copy_id,position_version,content_version) VALUES('m','s','copy',0,0);"
    ).unwrap();
    (dir, storage)
}

#[test]
fn backup_confirmation_is_not_required_for_the_local_container() {
    let (_dir, mut storage) = fixture();
    let local = storage.ensure_local_account().unwrap();
    assert!(backup::scope(&storage.db, &local).is_err());
    backup::check_change(&storage.db, &local, BackupChange::Remove, Some("")).unwrap();
    assert_eq!(
        backup::check_change(&storage.db, "a", BackupChange::Remove, Some(""))
            .unwrap_err()
            .code,
        ErrorCode::ConfirmationRequired
    );
}

#[test]
fn backup_history_outlives_the_account_and_rejects_cross_source_links() {
    let (_dir, storage) = fixture();
    let db = &storage.db;
    db.execute_batch("INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
        VALUES('another',1,'Other','other@example.invalid','box','t','t');").unwrap();
    for (collection, account) in [("c", "another"), ("other", "a")] {
        assert!(db.execute("INSERT INTO mail_backup_sources(id,collection_id,account_id,mailbox_source_id,backend,display_name,address,attached_at)
            VALUES('dup',?1,?2,'box','imapSmtp','Test','test@example.invalid','t')",[collection,account]).is_err());
    }
    db.execute_batch("INSERT INTO mail_backup_sources(id,collection_id,account_id,mailbox_source_id,backend,display_name,address,attached_at)
        VALUES('other','other','another','box','imapSmtp','Other','other@example.invalid','t');
        INSERT INTO mail_backup_copies(id,source_id,original_id,content_version,raw_sha256,raw_size,header_json,received_at,time_basis,saved_at)
        VALUES('foreign','other','x',0,lower(hex(zeroblob(32))),100,'{}','t','unknown','t');").unwrap();
    db.execute("DELETE FROM mail_backup_links", []).unwrap();
    assert!(db.execute("INSERT INTO mail_backup_links(message_id,source_id,copy_id,position_version,content_version) VALUES('m','other','copy',0,0)",[]).is_err());
    assert!(
        db.execute(
            "INSERT INTO mail_backup_links VALUES('m','other','foreign',0,0)",
            []
        )
        .is_err()
    );
    db.execute(
        "INSERT INTO mail_backup_links VALUES('m','s','copy',0,0)",
        [],
    )
    .unwrap();
    db.execute("DELETE FROM accounts WHERE id='a'", []).unwrap();
    assert!(db.query_row("SELECT NOT EXISTS(SELECT 1 FROM mail_backup_links)
        AND EXISTS(SELECT 1 FROM mail_backup_sources WHERE id='s' AND detached_at IS NOT NULL AND version=2)
        AND EXISTS(SELECT 1 FROM mail_backup_memberships WHERE folder_path='INBOX')
        AND EXISTS(SELECT 1 FROM mail_backup_parts WHERE copy_id='copy')
        AND NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",[],|r| r.get::<_,bool>(0)).unwrap());
}

fn add_message(db: &Connection) {
    db.execute_batch("INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,
        subject,from_address,to_addresses,cc_addresses,reply_to_addresses,
        received_at,is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
        VALUES('new','a','box','f',7,2,'New','test@example.invalid','[]','[]','[]','t',1,0,'[]',0,'present','t');").unwrap();
}

#[test]
fn backup_removal_rechecks_originals_and_health_and_rolls_back_detachment() {
    let (_dir, mut storage) = fixture();
    let request = RemoveAccountRequest {
        account_id: "a".into(),
        expected_revision: 1,
        confirm_authoritative_destroy: true,
    };
    let preview =
        |storage: &Storage| backup::impact(&storage.db, "a", BackupChange::Remove).unwrap();
    let first = preview(&storage);
    assert_eq!((first.originals, first.protected), (1, 1));
    let wrong = backup::impact(&storage.db, "a", BackupChange::Replace).unwrap();
    for token in [None, Some(wrong.confirmation.as_str())] {
        assert_eq!(
            storage
                .remove_account_checked(&request, token)
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
    }
    add_message(&storage.db);
    assert_eq!(
        storage
            .remove_account_checked(&request, Some(&first.confirmation))
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let second = preview(&storage);
    assert_eq!((second.originals, second.unprotected), (2, 1));
    storage
        .db
        .execute("UPDATE mail_backup_copies SET health='corrupt'", [])
        .unwrap();
    assert_eq!(
        storage
            .remove_account_checked(&request, Some(&second.confirmation))
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let third = preview(&storage);
    assert_eq!((third.uncertain, third.protected), (1, 0));
    storage
        .db
        .execute_batch(
            "CREATE TRIGGER fail_detach AFTER UPDATE OF detached_at ON mail_backup_sources
        BEGIN SELECT RAISE(ABORT,'injected'); END;",
        )
        .unwrap();
    assert!(
        storage
            .remove_account_checked(&request, Some(&third.confirmation))
            .is_err()
    );
    assert_eq!(preview(&storage).confirmation, third.confirmation);
    storage
        .db
        .execute_batch("DROP TRIGGER fail_detach")
        .unwrap();
    for _ in 0..2 {
        storage
            .remove_account_checked(&request, Some(&third.confirmation))
            .unwrap();
    }
    assert!(
        storage
            .db
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM mail_backup_links)
        AND EXISTS(SELECT 1 FROM mail_backup_sources WHERE detached_at IS NOT NULL AND version=2)
        AND EXISTS(SELECT 1 FROM mail_backup_copies WHERE health='corrupt')",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
    );
}

#[test]
fn backup_impact_and_binding_use_indexed_lookups_without_statistics() {
    let dir = TempDir::new().unwrap();
    let empty = Storage::open(dir.path()).unwrap();
    let (_dir, sparse) = fixture();
    add_message(&sparse.db);
    let (_dir2, full) = fixture();
    for db in [&empty.db, &sparse.db, &full.db] {
        for (sql, args) in [
            (backup::ACTIVE, vec!["a", "box"]),
            (backup::runs::PAGE, vec!["f", "1", "1", "64"]),
            (backup::runs::REGISTER, vec!["r", "f", "1", "1", "1", "64"]),
            (backup::runs::CLAIM, vec!["1"]),
            (backup::IMPACT, vec!["a", "box", "s", "0"]),
        ] {
            let plan = db
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert!(
                plan.iter().all(|x| !x.contains("SCAN ")
                    && !x.contains("TEMP B-TREE")
                    && !x.contains("AUTOMATIC")),
                "{plan:?}"
            );
        }
    }
}

#[test]
fn backup_binding_is_independent_of_profiles_and_recovery_requires_current_consent() {
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let open = || AccountService::open(dir.path(), secrets.clone()).unwrap();
    let mut service = open();
    let account = service
        .create(
            serde_json::from_value(
                json!({"requestId":Uuid::new_v4(),"config":config(json!({"kind":"direct"}))}),
            )
            .unwrap(),
        )
        .unwrap();
    let db = Connection::open(dir.path().join("mailx.sqlite3")).unwrap();
    db.execute("INSERT INTO mail_backup_collections VALUES ('c','t')", [])
        .unwrap();
    db.execute("INSERT INTO mail_backup_sources(id,collection_id,account_id,mailbox_source_id,backend,display_name,address,attached_at)
        SELECT 's','c',id,mailbox_source_id,'imapSmtp',display_name,email_address,'t' FROM accounts WHERE id=?1",[&account.id]).unwrap();
    db.execute_batch("INSERT INTO mail_backup_copies(id,source_id,original_id,content_version,raw_sha256,raw_size,header_json,received_at,time_basis,saved_at)
        VALUES('copy','s','unlinked',0,lower(hex(zeroblob(32))),100,'{}','t','unknown','t');").unwrap();
    let preview = || {
        backup::impact(&db, &account.id, BackupChange::Replace)
            .unwrap()
            .confirmation
    };
    let token = preview();
    let store = crate::settings::SettingsStore::open(dir.path()).unwrap();
    let profiles = ["Home", "Work"].map(
        |name| json!({"id":Uuid::new_v4(),"name":name,"color":"#2563eb","accountIds":[account.id]}),
    );
    for count in [2, 1] {
        let saved = store
            .patch(
                serde_json::from_value(json!({"profiles":{"profiles":&profiles[..count]}}))
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(saved.settings.profiles.profiles.len(), count);
        assert_eq!(preview(), token);
        assert!(db.query_row("SELECT (SELECT count(*) FROM mail_backup_collections)=1 AND (SELECT count(*) FROM mail_backup_copies)=1",[],|r| r.get::<_,bool>(0)).unwrap());
    }
    let update = || {
        let mut conn = config(json!({"kind":"direct"}));
        conn.as_object_mut().unwrap().remove("displayName");
        conn.as_object_mut().unwrap().remove("color");
        conn["imap"]["host"] = json!("other.example.invalid");
        conn["authentication"]["password"] = json!({"action":"replace","value":"synthetic"});
        serde_json::from_value(
            json!({"accountId":account.id,"expectedRevision":account.revision,"connection":conn}),
        )
        .unwrap()
    };
    assert_eq!(
        service.update_connection(update()).unwrap_err().code,
        ErrorCode::Conflict
    );
    db.execute_batch(
        "CREATE TRIGGER interrupt_switch AFTER UPDATE OF detached_at ON mail_backup_sources
        BEGIN SELECT RAISE(ABORT,'injected'); END;",
    )
    .unwrap();
    assert!(
        service
            .update_connection_checked(update(), Some(token.clone()))
            .is_err()
    );
    assert_eq!(preview(), token);
    assert_eq!(service.storage().journals().unwrap().len(), 1);
    drop(service);
    db.execute_batch(
        "DROP TRIGGER interrupt_switch; UPDATE mail_backup_sources SET version=version+1;",
    )
    .unwrap();
    let mut service = open();
    assert_eq!(
        service.get(&account.id).unwrap().mailbox_source_id,
        account.mailbox_source_id
    );
    assert!(service.storage().journals().unwrap().is_empty());
    assert_eq!(
        service
            .update_connection_checked(update(), Some(token))
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let switched = service
        .update_connection_checked(update(), Some(preview()))
        .unwrap();
    assert_ne!(switched.mailbox_source_id, account.mailbox_source_id);
    assert!(db.query_row("SELECT EXISTS(SELECT 1 FROM mail_backup_sources WHERE detached_at IS NOT NULL AND version=3)
        AND EXISTS(SELECT 1 FROM mail_backup_copies WHERE id='copy')",[],|r|r.get::<_,bool>(0)).unwrap());
}

#[test]
fn backup_current_version_and_historical_delivery_are_independent() {
    let (_dir, storage) = fixture();
    let db = &storage.db;
    let add = |id: &str, original: &str, version: i64, key: Option<&str>| {
        db.execute(
        "INSERT INTO mail_backup_copies(id,source_id,original_id,content_version,object_key,raw_sha256,raw_size,header_json,received_at,time_basis,saved_at)
         VALUES(?1,'s',?2,?3,?4,lower(hex(zeroblob(32))),100,'{}','t','unknown','t')",
        params![id,original,version,key])
    };
    db.execute("UPDATE mail_backup_copies SET health='missing'", [])
        .unwrap();
    assert!(add("wrong", "another", 0, Some("gmail:1")).is_err());
    assert!(add("wrong", "m", 0, None).is_err());
    add("independent", "another", 0, None).unwrap();
    db.execute_batch(
        "UPDATE mail_backup_copies SET is_current=0 WHERE id='copy';
        INSERT INTO message_versions(message_id,content_version) VALUES('m',1);",
    )
    .unwrap();
    add("current", "m", 1, Some("gmail:1")).unwrap();
    let preview = || backup::impact(db, "a", BackupChange::Remove).unwrap();
    assert_eq!(preview().uncertain, 1);
    db.execute_batch(
        "INSERT INTO mail_backup_memberships VALUES('current','s','m','f','INBOX',7,1,0,1);
        UPDATE mail_backup_links SET copy_id='current',content_version=1;",
    )
    .unwrap();
    assert_eq!(preview().protected, 1);
    db.execute_batch(
        "DELETE FROM messages;
        INSERT INTO mail_backup_memberships VALUES('current','s','late','label','Label',7,1,0,1);",
    )
    .unwrap();
    assert!(db.execute("INSERT INTO mail_backup_memberships VALUES('independent','s','late','label','Label',7,1,0,1)",[]).is_err());
    assert!(db.query_row("SELECT (SELECT count(*) FROM mail_backup_copies)=3
        AND (SELECT count(*) FROM mail_backup_memberships)=3 AND (SELECT count(*) FROM mail_backup_deliveries)=3
        AND NOT EXISTS(SELECT 1 FROM mail_backup_links)",[],|r|r.get::<_,bool>(0)).unwrap());
}

#[test]
fn backup_only_blobs_survive_runtime_and_startup_reclamation() {
    let (dir, mut storage) = fixture();
    let original = b"Subject: retained\r\n\r\nonly backup copy";
    let blob = storage.blobs.put(original).unwrap();
    storage
        .db
        .execute(
            "UPDATE mail_backup_copies SET raw_sha256=?1,raw_size=?2",
            params![blob.sha256, i64::try_from(blob.size).unwrap()],
        )
        .unwrap();
    storage.db.execute_batch("DELETE FROM accounts;").unwrap();
    for sql in [
        "UPDATE mail_backup_copies SET health='healthy'",
        "UPDATE mail_backup_copies SET health='corrupt'",
        "UPDATE mail_backup_copies SET trashed_at='t',trash_batch_id='trash'",
    ] {
        storage.db.execute(sql, []).unwrap();
        bodies::retire_blob_hashes(
            &storage.db,
            [blob.sha256.as_str()],
            "evict",
            "2000-01-01T00:00:00Z",
        )
        .unwrap();
        assert_eq!(storage.prune_retired_blob_stats(0, 100).unwrap(), (0, 0));
        assert_eq!(storage.blobs.read(&blob).unwrap(), original);
        drop(storage);
        storage = Storage::open(dir.path()).unwrap();
        assert_eq!(storage.blobs.read(&blob).unwrap(), original);
    }
    storage
        .db
        .execute("DELETE FROM mail_backup_copies", [])
        .unwrap();
    assert_eq!(
        storage.prune_retired_blob_stats(0, 100).unwrap(),
        (1, blob.size)
    );
    assert!(storage.blobs.read(&blob).is_err());
}

#[test]
fn frozen_positions_hold_the_file_across_transfer_and_cancellation() {
    let (dir, mut storage) = fixture();
    let file = storage.blobs.put(b"pending").unwrap();
    let hold = |storage: &Storage, kind: &str| {
        storage
            .db
            .execute(
                "INSERT INTO mail_backup_blob_holds(owner_kind,owner_id,source_id,raw_sha256,raw_size) VALUES(?1,'item','s',?2,7)",
                params![kind, file.sha256],
            )
            .unwrap();
    };
    hold(&storage, "scan");
    drop(storage);
    storage = Storage::open(dir.path()).unwrap();
    assert_eq!(storage.blobs.read(&file).unwrap(), b"pending");
    hold(&storage, "item");
    storage
        .db
        .execute(
            "DELETE FROM mail_backup_blob_holds WHERE owner_kind='scan'",
            [],
        )
        .unwrap();
    assert_eq!(storage.prune_retired_blob_stats(0, 100).unwrap(), (0, 0));
    assert_eq!(retirement_count(&storage), 0);
    drop(storage);
    storage = Storage::open(dir.path()).unwrap();
    assert_eq!(storage.blobs.read(&file).unwrap(), b"pending");
    storage.db.execute("DELETE FROM accounts", []).unwrap();
    assert_eq!(storage.prune_retired_blob_stats(0, 100).unwrap(), (1, 7));
}

fn retirement_count(storage: &Storage) -> i64 {
    storage
        .db
        .query_row("SELECT count(*) FROM blob_retirements", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn fix5_held_retirements_drain_across_pages_and_release_again() {
    let (_dir, mut storage) = fixture();
    storage.db.execute_batch("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<500)
        INSERT INTO mail_backup_blob_holds(owner_kind,owner_id,source_id,raw_sha256,raw_size) SELECT 'item',cast(i as text),'s',printf('%064x',i),1 FROM n;
        INSERT INTO blob_retirements SELECT raw_sha256,'cache','2000-01-01' FROM mail_backup_blob_holds;").unwrap();
    for remaining in [372, 244, 116, 0, 0] {
        storage.maintain_blobs(true).unwrap();
        assert_eq!(retirement_count(&storage), remaining);
    }
    storage
        .db
        .execute("DELETE FROM mail_backup_blob_holds", [])
        .unwrap();
    assert_eq!(retirement_count(&storage), 500);
    for remaining in [372, 244, 116, 0] {
        storage.prune_retired_blob_stats(0, 128).unwrap();
        assert_eq!(retirement_count(&storage), remaining);
    }
}

#[test]
fn deferred_orphan_sweep_honors_new_references_and_skips_new_files() {
    let (dir, mut storage) = fixture();
    let files: Vec<_> = (0..300)
        .map(|i| storage.blobs.put(format!("orphan {i}").as_bytes()).unwrap())
        .collect();
    drop(storage);
    storage = Storage::open(dir.path()).unwrap();
    assert!(storage.blob_recovery.is_some());
    let saved = files
        .iter()
        .find(|f| storage.blobs.read(f).is_ok())
        .unwrap();
    storage
        .db
        .execute(
            "UPDATE mail_backup_copies SET raw_sha256=?1,raw_size=?2",
            params![saved.sha256, i64::try_from(saved.size).unwrap()],
        )
        .unwrap();
    let new = storage.blobs.put(b"brand new").unwrap();
    for _ in 0..20 {
        if !storage.maintain_blobs(false).unwrap() {
            break;
        }
    }
    assert!(storage.blob_recovery.is_none());
    assert!(storage.blobs.read(saved).is_ok());
    assert_eq!(storage.blobs.read(&new).unwrap(), b"brand new");
    assert_eq!(
        files
            .iter()
            .filter(|f| storage.blobs.read(f).is_ok())
            .count(),
        1
    );
}

#[test]
#[ignore = "100,000 independent on-disk files and retirement tickets"]
fn backup_reclamation_backlog_survives_two_restarts() {
    use sha2::{Digest, Sha256};
    use std::{fs, time::Instant};
    let (dir, mut storage) = fixture();
    let root = storage.blobs.root_path().to_path_buf();
    for shard in 0..256 {
        fs::create_dir_all(root.join(format!("{shard:02x}"))).unwrap();
    }
    // Synthetic files model a pre-existing volume. The save path's fsync
    // and publication behaviour is exercised separately.
    let tx = storage.db.transaction().unwrap();
    let mut sample = Vec::new();
    {
        let mut copy=tx.prepare("INSERT INTO mail_backup_copies(id,source_id,original_id,content_version,raw_sha256,raw_size,header_json,received_at,time_basis,saved_at)
            VALUES(?1,'s',?1,0,?2,?3,'{}','t','unknown','t')").unwrap();
        let mut ticket = tx
            .prepare("INSERT INTO blob_retirements VALUES(?1,'cache','2000-01-01')")
            .unwrap();
        for i in 0..100_000 {
            let raw = format!("Subject: simulated {i}\r\n\r\nRetained original {i}");
            let hash = format!("{:x}", Sha256::digest(raw.as_bytes()));
            fs::write(root.join(&hash[..2]).join(&hash), &raw).unwrap();
            copy.execute(params![format!("sample-{i}"), hash, raw.len() as i64])
                .unwrap();
            ticket.execute([&hash]).unwrap();
            if i % 10_000 == 0 {
                sample.push((hash, raw));
            }
        }
    }
    tx.commit().unwrap();
    let obsolete = storage.blobs.put(b"old file").unwrap();
    let keep = storage.blobs.put(b"new owner").unwrap();
    bodies::retire_blob_hashes(
        &storage.db,
        [obsolete.sha256.as_str(), keep.sha256.as_str()],
        "cache",
        "2001-01-01",
    )
    .unwrap();
    for restart in 0..2 {
        drop(storage);
        let start = Instant::now();
        storage = Storage::open(dir.path()).unwrap();
        eprintln!("reopen {restart}: {:?}", start.elapsed());
        let remaining = storage
            .db
            .query_row("SELECT count(*) FROM blob_retirements", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap();
        assert_eq!(remaining, 100_002 - 128 * (restart + 1));
        assert_eq!(storage.blobs.read(&keep).unwrap(), b"new owner");
    }
    storage
        .db
        .execute(
            "INSERT INTO mail_backup_blob_holds(owner_kind,owner_id,source_id,raw_sha256,raw_size) VALUES('item','last','s',?1,9)",
            [&keep.sha256],
        )
        .unwrap();
    let mut batches = 0;
    let mut freed = 0;
    let mut durations = Vec::new();
    while storage.blobs.read(&obsolete).is_ok() {
        let start = Instant::now();
        let (_, bytes) = storage.prune_retired_blob_stats(0, 128).unwrap();
        durations.push(start.elapsed());
        freed += bytes;
        batches += 1;
        assert!(batches < 790);
    }
    durations.sort();
    eprintln!(
        "ticket batches {batches}, median {:?}, p95 {:?}, max {:?}, released {freed}",
        durations[batches / 2],
        durations[batches * 95 / 100],
        durations.last().unwrap()
    );
    assert_eq!(freed, obsolete.size);
    let mut pages = 0;
    let start = Instant::now();
    while storage.maintain_blobs(false).unwrap() {
        pages += 1;
        assert!(pages < 810);
    }
    eprintln!(
        "directory batches {}, elapsed {:?}",
        pages + 1,
        start.elapsed()
    );
    assert!(!root.join("orphans").exists());
    assert_eq!(storage.blobs.read(&keep).unwrap(), b"new owner");
    for (hash, raw) in sample {
        assert_eq!(
            fs::read_to_string(root.join(&hash[..2]).join(hash)).unwrap(),
            raw
        );
    }
    storage
        .db
        .execute("DELETE FROM mail_backup_blob_holds", [])
        .unwrap();
    for _ in 0..790 {
        if storage.prune_retired_blob_stats(0, 128).unwrap().1 == keep.size {
            return;
        }
    }
    panic!("the newly released digest was starved");
}
