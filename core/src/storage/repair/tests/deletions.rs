use chrono::TimeDelta;

use super::*;
use crate::{
    accounts::backend::MailBackend,
    storage::{deletions::TrashCopy, local::SavedCopies},
};

fn seed_remote(dir: &Path) -> (Storage, String, String) {
    let (account, id) = seed_sample_profile(dir);
    let store = Storage::open(dir).unwrap();
    store.db.execute_batch(
        "INSERT INTO folder_sync_cursors(folder_id,uid_validity,window_start,window_capped,backfill_done,highest_uid,updated_at)
         SELECT folder_id,uid_validity,'2026-12-01',0,1,uid,updated_at FROM messages;",
    ).unwrap();
    (store, account, id)
}

fn assert_returned(db: &Connection) {
    let returned: bool = db
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM message_deletions)
            AND NOT EXISTS(SELECT 1 FROM saved_copy_deletions)
            AND NOT EXISTS(SELECT 1 FROM unverified_deletions)
            AND EXISTS(SELECT 1 FROM folders WHERE role='inbox' AND unread_count=1)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(returned);
}

fn repair(dir: &Path, damaged_table: &str) -> DatabaseRepairReport {
    corrupt_table_rootpage(&dir.join("mailx.sqlite3"), damaged_table);
    let report = repair_profile_database(dir, None).unwrap();
    assert!(!report.backup_dir.is_empty());
    report
}

#[test]
fn tier2_upgrades_v93_and_returns_deletions_without_spending_move_claims() {
    let (dir, db) = migrations::tests::upstream_mailbox();
    db.execute_batch(
        "INSERT INTO message_moves(message_id,batch_id,account_id,mailbox_source_id,folder_id,
             uid_validity,uid,target_folder_id,due_at,started,created_at)
         SELECT id,'move','a','src','f',7,uid,'g','later',uid=1,'t' FROM messages WHERE uid<3;
         UPDATE messages SET is_read=0 WHERE id='m3';
         INSERT INTO message_deletions(message_id,batch_id,account_id,mailbox_source_id,folder_id,
             uid_validity,uid,permanent,due_at,started,created_at)
         VALUES('m3','delete','a','src','f',7,3,1,'2026-01-01T00:00:00Z',1,'t');",
    )
    .unwrap();
    drop(db);
    assert!(repair(dir.path(), "message_thread_refs").salvaged_rows > 0);

    // Check the actual replacement before ordinary startup can touch the queue.
    let recovered =
        open_source_readonly(&dir.path().join("mailx.sqlite3"), SourceRead::Rebuild).unwrap();
    migrations::verify_existing_schema(&recovered).unwrap();
    assert_returned(&recovered);
    let kept: bool = recovered.query_row(
        "SELECT EXISTS(SELECT 1 FROM message_move_batches WHERE batch_id='move' AND account_id='a'
             AND mailbox_source_id='src' AND total=2 AND executing=2 AND result_version=1)
         AND (SELECT count(*) FROM message_moves WHERE batch_id='move' AND account_id='a'
             AND mailbox_source_id='src' AND folder_id='f' AND target_folder_id='g' AND uid_validity=7
             AND attempt_id IS NULL AND receipt_uid IS NULL
             AND ((message_id='m1' AND uid=1 AND started=1 AND step='unknown')
               OR (message_id='m2' AND uid=2 AND started=0 AND step='unsent')))=2
         AND NOT EXISTS(SELECT 1 FROM message_move_resolutions)
         AND EXISTS(SELECT 1 FROM messages WHERE id='m3' AND folder_id='f' AND remote_state='present')",
        [], |r| r.get(0),
    ).unwrap();
    assert!(kept);
}

#[test]
fn tier2_never_reclaims_a_permanent_deletion_after_losing_its_guard() {
    let dir = TempDir::new().unwrap();
    let (mut store, account, id) = seed_remote(dir.path());
    let now = Utc::now();
    let ids = [id];
    let old = store
        .schedule_deletion_with(&ids, true, false, now, TimeDelta::zero())
        .unwrap();
    assert!(old.permanent);
    assert_eq!(store.claim_due_deletions(&account, now).unwrap().0.len(), 1);
    store
        .db
        .execute_batch("INSERT INTO unverified_deletions SELECT message_id FROM message_deletions")
        .unwrap();
    store.checkpoint_for_shutdown();
    drop(store);

    let report = repair(dir.path(), "unverified_deletions");
    assert!(report.salvaged_rows > 0);
    let mut recovered = Storage::open(dir.path()).unwrap();
    assert_returned(&recovered.db);
    assert!(!recovered.deletion_current(&ids[0], &old.batch_id).unwrap());
    assert!(
        recovered
            .claim_due_deletions(&account, now)
            .unwrap()
            .0
            .is_empty()
    );

    let new = recovered
        .schedule_deletion_with(&ids, true, false, now, TimeDelta::zero())
        .unwrap();
    let (due, _) = recovered.claim_due_deletions(&account, now).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].batch_id, new.batch_id);
}

#[test]
fn tier2_returns_the_original_and_preserves_its_local_copy_even_without_proof() {
    for damage in ["intact", "lost_row", "damaged_table", "lost_table"] {
        let dir = TempDir::new().unwrap();
        let (mut store, _, id) = seed_remote(dir.path());
        let original = store.export_message_blob(&id).unwrap();
        let sources = [store
            .prepare_local_source(store.body_identity(&id).unwrap())
            .unwrap()];
        let target = store.create_local_folder("Saved", None).unwrap().id;
        let copies = store
            .commit_local_copies(&target, &sources, false, || false)
            .unwrap();
        store
            .schedule_checked_deletion(
                std::slice::from_ref(&id),
                true,
                false,
                false,
                (Utc::now(), TimeDelta::minutes(1)),
                Some(SavedCopies {
                    sources: &sources,
                    copies: &copies.ids,
                    target: &target,
                    cancelled: &|| false,
                }),
            )
            .unwrap();
        let table = match damage {
            "lost_row" => {
                assert_eq!(
                    store
                        .db
                        .execute("DELETE FROM saved_copy_deletions", [])
                        .unwrap(),
                    1
                );
                "message_thread_refs"
            }
            "lost_table" => {
                store
                    .db
                    .execute_batch("DROP TABLE saved_copy_deletions")
                    .unwrap();
                "message_thread_refs"
            }
            "damaged_table" => "saved_copy_deletions",
            _ => "message_thread_refs",
        };
        store.checkpoint_for_shutdown();
        drop(store);
        assert!(repair(dir.path(), table).salvaged_rows > 0);
        let reopened = Storage::open(dir.path()).unwrap();
        assert_returned(&reopened.db);
        assert_eq!(reopened.export_message_blob(&id).unwrap(), original);
        assert_eq!(
            reopened.export_message_blob(&copies.ids[0]).unwrap(),
            original
        );
        reopened.blobs.verify_durable(&original).unwrap();
    }
}

#[test]
fn tier2_restores_pop3_and_local_counts_even_if_the_deletion_queue_is_unreadable() {
    for table in ["message_thread_refs", "message_deletions"] {
        let dir = TempDir::new().unwrap();
        let (account, id) = seed_sample_profile(dir.path());
        let mut store = Storage::open(dir.path()).unwrap();
        store.set_test_backend(&account, MailBackend::Pop3);
        store.ensure_pop3_containers().unwrap();
        store.db.execute_batch(
            "UPDATE folders SET synced_at='' WHERE role='inbox';
             INSERT INTO pop3_uidl_state(id,account_id,mailbox_source_id,uidl,uidl_kind,message_id,state,first_seen_at,last_seen_at,fetched_at)
             SELECT 'ledger',account_id,mailbox_source_id,'original','uidl',id,'fetched',updated_at,updated_at,updated_at FROM messages;",
        ).unwrap();
        let folder = store.create_local_folder("Saved", None).unwrap();
        let copies = store
            .copy_messages_to_local(std::slice::from_ref(&id), &folder.id)
            .unwrap();
        let now = Utc::now();
        store
            .schedule_deletion_with(
                &[id, copies[0].clone()],
                false,
                false,
                now,
                TimeDelta::zero(),
            )
            .unwrap();
        // A delivery during the undo window can recount an owned folder
        // with both the pending message and its unread count excluded.
        crate::storage::sequenced::recount_folder(&store.db, &folder.id, "").unwrap();
        store.checkpoint_for_shutdown();
        drop(store);
        assert!(repair(dir.path(), table).salvaged_rows > 0);
        let mut reopened = Storage::open(dir.path()).unwrap();
        assert_returned(&reopened.db);
        for owner in [&account, &folder.account_id] {
            assert_eq!(
                reopened.execute_local_deletions(owner, now).unwrap(),
                Default::default()
            );
        }
        let unchanged: bool = reopened.db.query_row(
            "SELECT state='fetched' AND deleted_locally_at IS NULL FROM pop3_uidl_state WHERE id='ledger'",
            [], |r| r.get(0),
        ).unwrap();
        assert!(unchanged);
        let counts: (i64, i64) = reopened.db.query_row(
            "SELECT f.total_count,f.unread_count FROM folders f JOIN messages m ON f.id=m.folder_id
             WHERE f.id=?1 AND m.id=?2 AND m.remote_state='present'",
            params![folder.id, copies[0]], |r| Ok((r.get(0)?,r.get(1)?)),
        ).unwrap();
        assert_eq!(counts, (1, 1));
    }
}

#[test]
fn tier2_releases_hidden_labels_once_without_replaying_an_interrupted_trash_copy() {
    for lost_selection in [false, true] {
        check_label_recovery(lost_selection);
    }
}

fn check_label_recovery(lost_selection: bool) {
    let dir = TempDir::new().unwrap();
    let (mut store, account, id) = seed_remote(dir.path());
    store.db.execute_batch(
        "INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at)
           SELECT 'work',id,mailbox_source_id,'Work','Work','other',1,'[]',1,1,updated_at FROM accounts
           UNION ALL SELECT 'trash',id,mailbox_source_id,'Trash','Trash','trash',1,'[]',0,0,updated_at FROM accounts;
         INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,subject,from_address,
           to_addresses,cc_addresses,reply_to_addresses,received_at,is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
           SELECT 'label',account_id,mailbox_source_id,'work',1,2,subject,from_address,
           to_addresses,cc_addresses,reply_to_addresses,received_at,is_read,is_flagged,flags,has_attachment,remote_state,updated_at FROM messages;
         INSERT INTO folder_sync_cursors(folder_id,uid_validity,window_start,window_capped,backfill_done,highest_uid,updated_at)
           SELECT 'work',1,'2026-12-01',0,1,2,updated_at FROM accounts;
         INSERT INTO message_provider_identities(message_id,account_id,mailbox_source_id,kind,value)
           SELECT id,account_id,mailbox_source_id,'gmail_message_id','123' FROM messages;",
    ).unwrap();
    let ids = [id];
    let now = Utc::now();
    store
        .schedule_deletion_with(&ids, false, false, now, TimeDelta::zero())
        .unwrap();
    assert_eq!(store.claim_due_deletions(&account, now).unwrap().0.len(), 1);
    store.note_trash_copy(&ids, TrashCopy::Sent).unwrap();
    store.deletion_interrupted(&ids).unwrap();
    assert!(store.body_identity("label").is_err());
    if lost_selection {
        store
            .db
            .execute_batch(
                "PRAGMA foreign_keys=OFF; DELETE FROM message_deletions WHERE selected_id IS NULL;",
            )
            .unwrap();
    }
    store.checkpoint_for_shutdown();
    drop(store);

    let report = repair(dir.path(), "message_thread_refs");
    assert!(report.salvaged_rows > 0);
    let backup = open_source_readonly(
        &Path::new(&report.backup_dir).join("mailx.sqlite3"),
        SourceRead::Rebuild,
    )
    .unwrap();
    let interrupted: bool = backup.query_row(
        "SELECT EXISTS(SELECT 1 FROM message_deletions WHERE started=1 AND trash_copy=1 AND attempts=1)",
        [], |r| r.get(0),
    ).unwrap();
    assert_eq!(interrupted, !lost_selection);
    for _ in 0..2 {
        let mut reopened = Storage::open(dir.path()).unwrap();
        if !lost_selection {
            assert_returned(&reopened.db);
        }
        assert!(reopened.body_identity("label").is_ok());
        let unread: i64 = reopened
            .db
            .query_row(
                "SELECT unread_count FROM folders WHERE id='work'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unread, 1);
        assert!(
            reopened
                .claim_due_deletions(&account, now)
                .unwrap()
                .0
                .is_empty()
        );
    }
}

#[test]
fn healthy_check_and_tier1_reindex_leave_ordinary_deletions_queued() {
    let dir = TempDir::new().unwrap();
    let (mut store, account, id) = seed_remote(dir.path());
    let now = Utc::now();
    let batch = store
        .schedule_deletion_with(&[id], true, false, now, TimeDelta::zero())
        .unwrap();
    store.checkpoint_for_shutdown();
    drop(store);
    assert!(
        repair_profile_database(dir.path(), None)
            .unwrap()
            .backup_dir
            .is_empty()
    );
    // Physical index damage may force a clean rebuild depending on SQLite's
    // reindex strategy. Exercise the lossless staging path independently.
    let stage = TempDir::new().unwrap();
    let latest = migrations::MIGRATIONS.last().unwrap().version;
    try_tier1_reindex(dir.path(), &stage.path().join("mailx.sqlite3"), latest).unwrap();
    let mut reopened = Storage::open(stage.path()).unwrap();
    let (due, _) = reopened.claim_due_deletions(&account, now).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].batch_id, batch.batch_id);
}
