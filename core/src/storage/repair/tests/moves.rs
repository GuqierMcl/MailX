use super::*;
use migrations::tests::upstream_mailbox;

fn move_queue() -> (TempDir, Connection) {
    let (dir, mut db) = upstream_mailbox();
    db.execute_batch(
        "INSERT INTO message_moves(message_id,batch_id,account_id,mailbox_source_id,folder_id,
             uid_validity,uid,target_folder_id,due_at,started,created_at)
         SELECT id,'batch','a','src','f',7,uid,'g','later',1,'t' FROM messages;",
    )
    .unwrap();
    migrations::apply(&mut db, migrations::MIGRATIONS).unwrap();
    db.execute_batch(
        "UPDATE message_moves SET attempt_id=message_id,step='moved',receipt_uid=uid+10,
             method=CASE uid WHEN 1 THEN 'graph' WHEN 2 THEN 'ews' ELSE 'move' END,
             receipt_remote_id='item',receipt_change_key='change';
         INSERT INTO message_move_resolutions(message_id,batch_id,account_id,mailbox_source_id,folder_id,
             uid_validity,uid,target_folder_id,method,step,attempt_id,position_version,state,reason,
             receipt_uid,receipt_remote_id,receipt_change_key,updated_at)
         SELECT message_id,batch_id,account_id,mailbox_source_id,folder_id,uid_validity,uid,target_folder_id,
             method,step,attempt_id,position_version,CASE uid WHEN 1 THEN 'pending' ELSE 'unresolved' END,
             'unknown',receipt_uid,receipt_remote_id,receipt_change_key,'t' FROM message_moves WHERE uid<3;
         INSERT INTO move_content_evidence(message_id,backend,item_id,change_key,content_version)
             SELECT message_id,method,'original','key',5 FROM message_move_resolutions;
         INSERT INTO move_recovery_copies VALUES('req','a','src','batch','m2','g','gone');
         UPDATE message_move_resolutions SET target_folder_id='removed' WHERE message_id='m2';",
    ).unwrap();
    (dir, db)
}

#[test]
fn tier2_keeps_isolation_receipts_and_batch_counts_across_restarts() {
    let (dir, db) = move_queue();
    drop(db);
    corrupt_table_rootpage(&dir.path().join("mailx.sqlite3"), "message_thread_refs");
    let report = repair_profile_database(dir.path(), None).unwrap();
    assert!(report.salvaged_rows > 0);
    for _ in 0..2 {
        let store = Storage::open(dir.path()).unwrap();
        let preserved: bool = store.db.query_row(
            "SELECT (SELECT count(*) FROM message_move_resolutions r
                JOIN messages m ON m.id=r.message_id AND m.sync_link_state='detached'
                JOIN message_versions v ON v.message_id=m.id AND v.position_version=1
                JOIN move_content_evidence e ON e.message_id=m.id AND e.backend=r.method
                WHERE r.attempt_id=m.id AND r.receipt_remote_id='item' AND r.receipt_change_key='change'
                    AND e.item_id='original' AND e.change_key='key' AND e.content_version=5)=2
             AND EXISTS(SELECT 1 FROM message_move_batches WHERE executing=1 AND pending=1 AND unresolved=1 AND result_version=3)
             AND EXISTS(SELECT 1 FROM message_moves WHERE message_id='m3' AND receipt_uid=13 AND step='moved')
             AND EXISTS(SELECT 1 FROM move_recovery_copies WHERE request_id='req' AND copy_id='gone')",
            [], |r| r.get(0),
        ).unwrap();
        assert!(preserved);
    }
    let store = Storage::open(dir.path()).unwrap();
    store
        .db
        .execute("DELETE FROM message_moves WHERE message_id='m3'", [])
        .unwrap();
    let finished: bool = store
        .db
        .query_row(
            "SELECT executing=0 AND unconfirmed=1 AND result_version=4 FROM message_move_batches",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(finished);
}

#[test]
fn tier2_refuses_to_swap_incomplete_or_inconsistent_move_state() {
    for damage in [
        "DROP TABLE message_move_resolutions",
        "DELETE FROM message_move_resolutions WHERE message_id='m2'",
        "UPDATE message_move_resolutions SET mailbox_source_id='other'",
        "UPDATE message_move_resolutions SET receipt_remote_id=CAST(X'80' AS TEXT)",
        "UPDATE message_moves SET step='unsent'",
        "UPDATE message_moves SET step='copied',target_uid_validity=7,attempt_id=NULL,method='copy'",
        "UPDATE message_moves SET step='invalid'",
        "UPDATE message_moves SET step='marked',target_uid_validity=7,target_uid_next=14,method='copy'",
        "UPDATE message_moves SET step='copied',target_uid_validity=7,method='copy';
         DROP TABLE message_provider_identities",
        "UPDATE message_moves SET step='marked',target_uid_validity=7,method='copy';
         PRAGMA foreign_keys=OFF;
         INSERT INTO message_provider_identities VALUES('gone','a','src','imap_emailid','other',1)",
        "UPDATE message_moves SET step='copied',target_uid_validity=7,method='copy';
         PRAGMA ignore_check_constraints=ON;
         INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,
           subject,from_address,to_addresses,cc_addresses,reply_to_addresses,
           received_at,is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
         SELECT 'dest',account_id,mailbox_source_id,'g',7,13,subject,from_address,to_addresses,
           cc_addresses,reply_to_addresses,received_at,9,is_flagged,flags,has_attachment,
           remote_state,updated_at FROM messages WHERE id='m3'",
        "UPDATE message_moves SET uid=uid+100",
        "UPDATE message_moves SET position_version=position_version+1",
        "UPDATE messages SET sync_link_state='linked' WHERE id='m1'",
        "PRAGMA foreign_keys=OFF; DELETE FROM messages WHERE id='m1'",
        "ALTER TABLE message_moves DROP COLUMN receipt_change_key",
        "PRAGMA ignore_check_constraints=ON; UPDATE message_move_resolutions SET state='broken'",
    ] {
        let (dir, db) = move_queue();
        db.execute_batch(damage).unwrap();
        drop(db);
        let path = dir.path().join("mailx.sqlite3");
        corrupt_table_rootpage(&path, "message_thread_refs");
        let before = fs::read(&path).unwrap();
        let err = repair_profile_database(dir.path(), None).unwrap_err();
        assert_eq!(
            err.field.as_deref(),
            Some("storageRepairUnrecoverable"),
            "{damage}"
        );
        assert!(fs::read(&path).unwrap() == before, "{damage}");
        assert!(!dir.path().join("backups").exists());
    }
}

#[test]
fn tier2_retains_zero_target_generation_and_allows_new_moves() {
    use crate::storage::moves::MoveMode;
    let (dir, db) = move_queue();
    db.execute_batch(
        "UPDATE message_moves SET step='copied',method='copy',target_uid_validity=0,target_uid_next=13,
             receipt_remote_id=NULL,receipt_change_key=NULL;",
    ).unwrap();
    drop(db);
    corrupt_table_rootpage(&dir.path().join("mailx.sqlite3"), "message_thread_refs");
    assert!(
        repair_profile_database(dir.path(), None)
            .unwrap()
            .salvaged_rows
            > 0
    );
    let mut store = Storage::open(dir.path()).unwrap();
    let (due, _, _) = store.claim_due_moves("a", Utc::now()).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].target_uid_validity, Some(0));
    assert_eq!(due[0].progress.receipt_uid, Some(13));
    assert_eq!(
        due[0].progress.step,
        crate::storage::moves::journal::Step::Copied
    );
    // Complete the test queue locally, then exercise public storage transitions.
    store
        .db
        .execute("DELETE FROM message_moves WHERE message_id='m3'", [])
        .unwrap();
    let new = store
        .schedule_move(
            &["m3".to_owned()],
            "g",
            MoveMode::All,
            Utc::now(),
            chrono::Duration::seconds(5),
        )
        .unwrap();
    store.cancel_move(&new.batch_id).unwrap();
    let counted: bool = store.db.query_row(
        "SELECT executing=0 AND cancelled=1 AND result_version=2 FROM message_move_batches WHERE batch_id=?1",
        [new.batch_id],
        |r| r.get(0),
    ).unwrap();
    assert!(counted);
}

fn conflicted_copy(step: &str) -> (TempDir, Connection) {
    let (dir, db) = move_queue();
    db.execute(
        "UPDATE message_moves SET step=?1,method='copy',target_uid_validity=7,target_uid_next=13,
             receipt_remote_id=NULL,receipt_change_key=NULL",
        [step],
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO message_provider_identities VALUES('m3','a','src','imap_emailid','original',1)",
    ).unwrap();
    (dir, db)
}

#[test]
fn tier2_keeps_identity_conflicts_blocking_source_removal() {
    use crate::storage::moves::journal::Command;
    for (step, command) in [
        ("copied", Command::MarkDeleted),
        ("marked", Command::Expunge),
    ] {
        let (dir, db) = conflicted_copy(step);
        drop(db);
        let path = dir.path().join("mailx.sqlite3");
        corrupt_table_rootpage(&path, "message_thread_refs");
        assert!(
            repair_profile_database(dir.path(), None)
                .unwrap()
                .salvaged_rows
                > 0
        );
        let mut store = Storage::open(dir.path()).unwrap();
        let (mut due, _, _) = store.claim_due_moves("a", Utc::now()).unwrap();
        assert_eq!(due.len(), 1);
        assert!(crate::storage::message_identity::move_conflict(&store.db, &due[0], 13).unwrap());
        assert!(!store.prepare_move_command(&mut due, command).unwrap());
    }
}

#[test]
fn tier2_requires_identity_evidence_when_a_copy_can_resume_removal() {
    for step in ["copied", "marked", "moved"] {
        let (dir, db) = conflicted_copy(step);
        drop(db);
        let path = dir.path().join("mailx.sqlite3");
        corrupt_table_rootpage(&path, "message_provider_identities");
        let before = fs::read(&path).unwrap();
        let repaired = repair_profile_database(dir.path(), None);
        if step == "moved" {
            assert!(repaired.unwrap().salvaged_rows > 0);
        } else {
            assert_eq!(
                repaired.unwrap_err().field.as_deref(),
                Some("storageRepairUnrecoverable")
            );
            assert!(before == fs::read(&path).unwrap());
            assert!(!dir.path().join("backups").exists());
        }
    }
}

#[test]
fn tier2_refuses_unreadable_move_evidence_even_if_the_batch_is_intact() {
    for table in [
        "message_move_resolutions",
        "move_content_evidence",
        "move_recovery_copies",
    ] {
        let (dir, db) = move_queue();
        drop(db);
        let path = dir.path().join("mailx.sqlite3");
        corrupt_table_rootpage(&path, table);
        let before = fs::read(&path).unwrap();
        let err = repair_profile_database(dir.path(), None).unwrap_err();
        assert_eq!(
            err.field.as_deref(),
            Some("storageRepairUnrecoverable"),
            "{table}"
        );
        assert!(before == fs::read(&path).unwrap());
    }
}
