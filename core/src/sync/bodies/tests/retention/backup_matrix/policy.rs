use super::*;
use crate::{
    BackupPolicyAction::{self, *},
    BackupPolicyUpdate,
    storage::backup::runs,
};

fn request(core: &MailxCore, id: &str, action: BackupPolicyAction) -> BackupPolicyUpdate {
    BackupPolicyUpdate {
        request_id: Uuid::new_v4().to_string(),
        version: core.mail_backup_policy(id).unwrap().version,
        selection: selection(core, id),
        action,
        from_now: false,
    }
}
fn apply(core: &MailxCore, id: &str, action: BackupPolicyAction) -> Option<String> {
    core.update_mail_backup_policy(request(core, id, action))
        .unwrap()
}
async fn notified(core: &MailxCore) {
    timeout(Duration::from_secs(1), core.mail_backup_notified())
        .await
        .unwrap();
}
fn count(core: &MailxCore, sql: &str) -> u32 {
    core.with_accounts_for_test(|s| s.storage().db.query_row(sql, [], |r| r.get(0)).unwrap())
}
fn header(uid: u32) -> MessageRecord {
    let mut message = crate::sync::headers::parse_file_header(MAIL, chrono::Utc::now());
    message.uid = uid;
    message.size = Some(MAIL.len() as u32);
    message
}
fn fill(s: &AccountService) {
    let blob = s.body_blobs().put(MAIL).unwrap();
    let db = &s.storage().db;
    db.execute("INSERT INTO message_bodies(message_id,raw_sha256,raw_size,sanitizer_version,links,remote_images_blocked,truncated,fetched_at)
        SELECT id,?1,?2,0,'[]',0,0,'t' FROM messages WHERE NOT EXISTS (SELECT 1 FROM message_bodies WHERE message_id=messages.id)",params![blob.sha256,blob.size as i64]).unwrap();
    db.execute("UPDATE messages SET body_state='ready' WHERE id NOT IN (SELECT message_id FROM message_content_pending)", [])
        .unwrap();
}

#[tokio::test]
async fn pop3_pause_still_protects_a_delivery_and_records_a_skip_across_restart() {
    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let open = || {
        MailxCore::open(
            dir.path(),
            secrets.clone(),
            Handle::current(),
            Arc::new(|_: &crate::CoreEvent| {}),
        )
        .unwrap()
    };
    let core = open();
    let account = core.with_accounts_for_test(|s| create(s, MailBackend::Pop3));
    let id = &account.id;
    assert_eq!(core.mail_backup_policy(id).unwrap().state, "off");
    let enable = request(&core, id, Enable);
    let run = core
        .update_mail_backup_policy(enable.clone())
        .unwrap()
        .unwrap();
    assert_eq!(
        core.update_mail_backup_policy(enable).unwrap().as_deref(),
        Some(run.as_str())
    );
    let stale = request(&core, id, Disable);
    apply(&core, id, Pause);
    assert_eq!(
        core.update_mail_backup_policy(stale).unwrap_err().code,
        ErrorCode::Conflict
    );
    notified(&core).await;
    core.with_accounts_for_test(|s| {
        let (_, message) = seed_owned(s, &account);
        s.storage()
            .db
            .execute("DELETE FROM messages WHERE id=?1", [message])
            .unwrap();
    });
    notified(&core).await;
    core.with_accounts_for_test(|s| {
        let ledger = Pop3MessageStore {
            ledger_id: None,
            uidl: "skipped".into(),
            uidl_kind: "uidl",
            size: None,
            message_id_header: None,
            state: Pop3LedgerState::BodySkipped,
        };
        s.record_pop3_skipped(
            id,
            &account.mailbox_source_id,
            ledger,
            &chrono::Utc::now().to_rfc3339(),
        )
        .unwrap();
        s.storage()
            .db
            .execute("DELETE FROM pop3_uidl_state", [])
            .unwrap();
    });
    notified(&core).await;
    drain_backup(&core).await;
    let status = core.mail_backup_run(&run).unwrap();
    assert_eq!((status.registered, status.reception_gaps), (0, 1));
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
        1
    );
    drop(core);
    let core = open();
    core.recover_mail_backups().unwrap();
    drain_backup(&core).await;
    let p = core.mail_backup_policy(id).unwrap();
    assert_eq!((p.state.as_str(), p.pending), ("paused", 1));
    let preview = core.preview_mail_backup(selection(&core, id)).unwrap();
    assert_eq!(
        (
            preview.positions,
            preview.reception_gaps,
            preview.network_requests
        ),
        (0, 1, 0)
    );
    apply(&core, id, Resume);
    drain_backup(&core).await;
    assert_eq!(core.mail_backup_sources().unwrap()[0].copies, 1);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 0);
}

#[tokio::test]
async fn registration_rollback_preserves_a_gap_or_rejects_the_entire_sync() {
    let (_dir, core) = fixture();
    let target = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 0));
    let id = &target.account_id;
    apply(&core, id, Enable);
    drain_backup(&core).await;
    notified(&core).await;
    core.with_accounts_for_test(|s|{
        s.storage().db.execute_batch("CREATE TEMP TRIGGER no_item BEFORE INSERT ON mail_backup_items BEGIN SELECT raise(ABORT,'test'); END;").unwrap();
        assert_eq!(s.store_message_batch(&target,&[header(3)],3).unwrap(),Some(1));
        s.storage().db.execute_batch("CREATE TEMP TRIGGER no_gap BEFORE INSERT ON mail_backup_gaps BEGIN SELECT raise(ABORT,'test'); END;").unwrap();
        assert!(s.store_message_batch(&target,&[header(4)],4).is_err());
        s.storage().db.execute_batch("DROP TRIGGER no_gap; DROP TRIGGER no_item").unwrap();
        fill(s);
    });
    notified(&core).await;
    assert_eq!(count(&core, "SELECT count(*) FROM messages"), 1);
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_items"), 0);
    assert_eq!(core.mail_backup_policy(id).unwrap().coverage_gaps, 1);
    core.recover_mail_backups().unwrap();
    drain_backup(&core).await;
    assert_eq!(core.mail_backup_sources().unwrap()[0].copies, 1);
    assert_eq!(core.mail_backup_policy(id).unwrap().coverage_gaps, 1);
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_gaps WHERE rechecked_at IS NOT NULL"
        ),
        1
    );
}

#[tokio::test]
async fn backfill_before_a_cursor_is_incremental_and_disable_never_cancels_manual() {
    let (_dir, core) = fixture();
    let target = core.with_accounts_for_test(|s| {
        let t = seed_range(s, MailBackend::ImapSmtp, 110);
        s.storage()
            .db
            .execute_batch("UPDATE messages SET uid=uid+1000; UPDATE messages SET uid=uid-900")
            .unwrap();
        fill(s);
        t
    });
    let id = &target.account_id;
    let run = apply(&core, id, Enable).unwrap();
    notified(&core).await;
    let old = core.with_accounts_for_test(|s| {
        assert!(runs::register(&mut s.storage_mut().db).unwrap());
        s.store_message_batch(&target, &[header(5)], 210).unwrap();
        s.store_message_batch(&target, &[header(5)], 210).unwrap();
        s.storage()
            .db
            .execute("DELETE FROM messages WHERE uid=200", [])
            .unwrap();
        fill(s);
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        runs::claim(db).unwrap().unwrap()
    });
    notified(&core).await;
    assert_eq!(core.mail_backup_run(&run).unwrap().registered, 110);
    assert_eq!(core.mail_backup_policy(id).unwrap().pending, 111);
    apply(&core, id, Pause);
    assert!(
        !old.valid(&core.read_accounts().unwrap().storage().db)
            .unwrap()
    );
    apply(&core, id, Resume);
    drain_backup(&core).await;
    assert_eq!(core.mail_backup_sources().unwrap()[0].copies, 111);
    assert_eq!(core.mail_backup_run(&run).unwrap().saved, 110);
    core.with_accounts_for_test(|s| {
        s.store_message_batch(&target, &[header(211)], 211).unwrap();
        fill(s);
    });
    let manual = begin(&core, id);
    apply(&core, id, Disable);
    drain_backup(&core).await;
    assert_saved(&core, &manual, 111, 1);
    assert_eq!(core.mail_backup_policy(id).unwrap().state, "off");
    core.with_accounts_for_test(|s| {
        s.store_message_batch(&target, &[header(212)], 212).unwrap();
        fill(s);
    });
    core.recover_mail_backups().unwrap();
    drain_backup(&core).await;
    assert_eq!(core.mail_backup_sources().unwrap()[0].copies, 112);
}
#[tokio::test]
async fn from_now_replays_once_and_an_expanded_range_keeps_its_disappearing_original() {
    let (_dir, core) = fixture();
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 0));
    let id = &t.account_id;
    let mut enable = request(&core, id, Enable);
    enable.from_now = true;
    enable.selection.time_zone = Some("Asia/Shanghai".into());
    let first = core
        .update_mail_backup_policy(enable.clone())
        .unwrap()
        .unwrap();
    let since = core.mail_backup_policy(id).unwrap().since.unwrap();
    assert_eq!(core.update_mail_backup_policy(enable).unwrap(), Some(first));
    assert_eq!(
        core.mail_backup_policy(id).unwrap().since.as_deref(),
        Some(since.as_str())
    );
    drain_backup(&core).await;
    core.with_accounts_for_test(|s| {
        s.store_message_batch(&t, &[header(1), header(2)], 2)
            .unwrap();
        fill(s);
    });
    drain_backup(&core).await;
    assert_eq!(core.mail_backup_policy(id).unwrap().unknown_date, 2);
    core.with_accounts_for_test(|s| {
        let dated = |uid, received_at| MessageRecord {
            server_received_at: true,
            received_at,
            ..header(uid)
        };
        let rows = [dated(1, since), dated(2, "2001-01-01T00:00:00.000Z".into())];
        s.store_message_batch(&t, &rows, 2).unwrap();
        s.store_message_batch(&t, &rows, 2).unwrap();
    });
    drain_backup(&core).await;
    assert_eq!(core.mail_backup_policy(id).unwrap().unknown_date, 0);
    assert_eq!(core.mail_backup_sources().unwrap()[0].copies, 1);
    let expanded = apply(&core, id, Enable).unwrap();
    core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .execute("DELETE FROM messages WHERE uid=2", [])
            .unwrap();
    });
    drain_backup(&core).await;
    assert_saved(&core, &expanded, 2, 1);
    let policy = core.mail_backup_policy(id).unwrap();
    assert_eq!(policy.coverage_gaps, 0);
    core.with_accounts_for_test(|s| {
        s.ensure_generation(
            &SyncTarget {
                uid_validity: 8,
                ..t.clone()
            },
            "2026-09-19",
        )
        .unwrap();
    });
    assert_eq!(core.mail_backup_policy(id).unwrap().coverage_gaps, 1);
}

#[tokio::test]
async fn exchange_replays_do_not_requeue_but_a_mapping_change_invalidates_coverage() {
    let (_dir, core) = fixture();
    for backend in [MailBackend::Ews, MailBackend::Graph] {
        let t = core.with_accounts_for_test(|s| {
            let target = seed_range(s, backend, 1);
            fill(s);
            target
        });
        let id = &t.account_id;
        let run = apply(&core, id, Enable).unwrap();
        drain_backup(&core).await;
        assert_saved(&core, &run, 1, 1);
        notified(&core).await;
        let mapping = |key: &str| {
            core.with_accounts_for_test(|s| {
                let items = [("item-1".into(), Some(key.into()))];
                if backend == MailBackend::Ews {
                    s.ews_assign(&t, &items).unwrap();
                } else {
                    s.graph_assign(&t, &items).unwrap();
                }
            })
        };
        mapping("v1");
        assert_eq!(core.mail_backup_policy(id).unwrap().pending, 0);
        mapping("v2");
        mapping("v2");
        notified(&core).await;
        assert_eq!(core.mail_backup_policy(id).unwrap().pending, 1);
        assert_eq!(
            core.preview_mail_backup(selection(&core, id))
                .unwrap()
                .protected,
            0
        );
        apply(&core, id, Disable);
        assert_eq!(core.mail_backup_policy(id).unwrap().pending, 0);
    }
}
#[tokio::test]
async fn narrowing_while_paused_revokes_old_work_and_keeps_only_allowed_holds() {
    let (_dir, core) = fixture();
    let t=core.with_accounts_for_test(|s|{
        let t=seed_range(s,MailBackend::ImapSmtp,2);fill(s);
        s.storage().db.execute_batch("INSERT INTO message_original_dates
            SELECT id,CASE uid WHEN 1 THEN '2001-01-01T00:00:00.000Z' ELSE '2026-07-01T00:00:00.000Z' END,'received' FROM messages").unwrap();
        t
    });
    let id = &t.account_id;
    apply(&core, id, Enable);
    let old = core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        let claim = runs::claim(db).unwrap().unwrap();
        db.execute("DELETE FROM messages", []).unwrap();
        claim
    });
    apply(&core, id, Pause);
    let mut narrow = request(&core, id, Enable);
    narrow.selection.since = Some("2026-01-01T00:00:00Z".into());
    narrow.selection.time_zone = Some("UTC".into());
    core.update_mail_backup_policy(narrow).unwrap();
    drain_backup(&core).await;
    assert!(
        !old.valid(&core.read_accounts().unwrap().storage().db)
            .unwrap()
    );
    let state = core.mail_backup_policy(id).unwrap();
    assert_eq!((state.state.as_str(), state.pending), ("paused", 1));
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
        1
    );
    apply(&core, id, Resume);
    drain_backup(&core).await;
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_copies WHERE received_at='2026-07-01T00:00:00.000Z'"
        ),
        1
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
}

mod cleanup;
mod reading;
mod scheduling;
#[tokio::test]
async fn removing_an_account_rechecks_policy_boundaries_even_without_item_changes() {
    let (_root, core) = fixture();
    let a = core.with_accounts_for_test(|s| {
        let a = create(s, MailBackend::Pop3);
        seed_owned(s, &a);
        a
    });
    let impact = || {
        core.mail_backup_impact(&a.id, crate::BackupChange::Remove)
            .unwrap()
    };
    let first = impact();
    assert_eq!(
        (first.in_scope_unprotected, first.outside_unprotected),
        (0, 1)
    );
    apply(&core, &a.id, Enable);
    drain_backup(&core).await;
    let enabled = impact();
    assert_eq!(
        (enabled.in_scope_protected, enabled.outside_protected),
        (1, 0)
    );
    apply(&core, &a.id, Pause);
    let paused = impact();
    assert_eq!(paused.in_scope_protected, 1);
    assert_ne!(enabled.confirmation, paused.confirmation);
    let mut q = request(&core, &a.id, Enable);
    q.selection.since = Some("2099-01-01T00:00:00Z".into());
    q.selection.time_zone = Some("UTC".into());
    core.update_mail_backup_policy(q).unwrap();
    let future = impact();
    assert_eq!(
        (future.in_scope_protected, future.outside_protected),
        (0, 1)
    );
    assert_eq!(future.protected, paused.protected);
    assert!(
        core.remove_account_checked(
            RemoveAccountRequest {
                account_id: a.id.clone(),
                expected_revision: a.revision,
                confirm_authoritative_destroy: true
            },
            Some(paused.confirmation)
        )
        .is_err()
    );
    assert_eq!(impact().confirmation, future.confirmation);
}

#[tokio::test]
async fn fix3_recheck_counts_one_unknown_position_once() {
    let (_root, core) = fixture();
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 1));
    let mut enable = request(&core, &t.account_id, Enable);
    enable.from_now = true;
    enable.selection.time_zone = Some("UTC".into());
    core.update_mail_backup_policy(enable).unwrap();
    drain_backup(&core).await;
    for _ in 0..2 {
        apply(&core, &t.account_id, Recheck);
        drain_backup(&core).await;
        assert_eq!(
            core.mail_backup_policy(&t.account_id).unwrap().unknown_date,
            1
        );
    }
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_items WHERE state='unknown'"
        ),
        3
    );
}

#[tokio::test]
async fn retry_scope_after_narrowing_and_after_old_version_upgrade() {
    let (_dir, core) = fixture();
    let t = core.with_accounts_for_test(|s| {
        let t = seed_range(s, MailBackend::ImapSmtp, 2);
        s.storage().db.execute_batch("INSERT INTO message_original_dates SELECT id,'2026-01-01T00:00:00.000Z','received' FROM messages").unwrap();
        t
    });
    let id = &t.account_id;
    let run = apply(&core, id, Enable).unwrap();
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        runs::claim(db)
            .unwrap()
            .unwrap()
            .settle(db, "failed", Some("unavailable"), None)
            .unwrap();
    });
    assert_eq!(core.mail_backup_run(&run).unwrap().retryable, 1);
    let mut narrow = request(&core, id, Enable);
    narrow.selection.since = Some("2027-01-01T00:00:00Z".into());
    narrow.selection.time_zone = Some("UTC".into());
    core.update_mail_backup_policy(narrow).unwrap();
    assert_eq!(core.mail_backup_run(&run).unwrap().retryable, 0);
    // Emulate a failed item which an earlier build carried into the new epoch.
    core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .execute(
                "UPDATE mail_backup_items SET state='failed',reason='unavailable' WHERE run_id=?1",
                [&run],
            )
            .unwrap();
    });
    assert_eq!(core.mail_backup_policy(id).unwrap().failed, 0);
    assert_eq!(core.mail_backup_run(&run).unwrap().retryable, 0);
    assert!(core.retry_mail_backup(&run).is_err());
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        db.execute(
            "UPDATE mail_backup_items SET state='queued' WHERE run_id=?1",
            [&run],
        )
        .unwrap();
        assert!(runs::claim(db).unwrap().is_none());
    });
}

#[tokio::test]
async fn retry_scope_tracks_pause_resume_and_disable() {
    let (_dir, core) = fixture();
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 1));
    let id = &t.account_id;
    let run = apply(&core, id, Enable).unwrap();
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        runs::claim(db)
            .unwrap()
            .unwrap()
            .settle(db, "failed", Some("corrupt"), None)
            .unwrap();
    });
    for (action, expected) in [(Pause, 0), (Resume, 1), (Disable, 0)] {
        apply(&core, id, action);
        let status = core.mail_backup_run(&run).unwrap();
        assert_eq!((status.failed, status.retryable), (1, expected));
        assert_eq!(
            status.retry_blocked_reason.as_deref(),
            match action {
                Pause => Some("paused"),
                Disable => Some("disabled"),
                _ => None,
            }
        );
        if expected == 0 {
            assert!(core.retry_mail_backup(&run).is_err());
        }
    }
}

#[tokio::test]
async fn retry_scope_excludes_deselected_folder_in_a_mixed_run() {
    let (_dir, core) = fixture();
    let t = core.with_accounts_for_test(|s| {
        let t=seed_range(s, MailBackend::ImapSmtp, 2);
        s.storage().db.execute("INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at,origin)
            SELECT 'keep',account_id,mailbox_source_id,'Projects','Projects','other',1,'[]',0,0,synced_at,'remote' FROM folders WHERE id=?1",[&t.folder_id]).unwrap();
        t
    });
    let id = &t.account_id;
    let mut enable = request(&core, id, Enable);
    enable.selection.folder_ids.push("keep".into());
    let run = core.update_mail_backup_policy(enable).unwrap().unwrap();
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        runs::claim(db)
            .unwrap()
            .unwrap()
            .settle(db, "failed", Some("corrupt"), None)
            .unwrap();
    });
    let mut narrow = request(&core, id, Enable);
    narrow.selection.folder_ids = vec!["keep".into()];
    core.update_mail_backup_policy(narrow).unwrap();
    let status = core.mail_backup_run(&run).unwrap();
    assert_eq!((status.stopped, status.retryable), (2, 0));
    assert!(core.retry_mail_backup(&run).is_err());
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_items WHERE reason='corrupt'"
        ),
        1
    );
}

#[tokio::test]
async fn retry_scope_requires_an_original_and_releases_a_moved_lease() {
    let (_dir, core) = fixture();
    let t = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 3));
    let run = apply(&core, &t.account_id, Enable).unwrap();
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        let first = runs::claim(db).unwrap().unwrap();
        first
            .settle(db, "failed", Some("unavailable"), None)
            .unwrap();
        db.execute(
            "UPDATE messages SET remote_state='deleted' WHERE id=?1",
            [&first.current],
        )
        .unwrap();
    });
    assert_eq!(core.mail_backup_run(&run).unwrap().retryable, 0);
    assert!(core.retry_mail_backup(&run).is_err());
    core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .execute("DELETE FROM messages WHERE remote_state='deleted'", [])
            .unwrap();
    });
    assert_eq!(core.mail_backup_run(&run).unwrap().retryable, 0);
    assert!(core.retry_mail_backup(&run).is_err());
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        let second = runs::claim(db).unwrap().unwrap();
        db.execute_batch("INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at,origin)
            SELECT 'hidden',account_id,mailbox_source_id,'Pending','Pending','other',0,'[]',0,0,synced_at,'remote' FROM folders WHERE role='inbox'; UPDATE folders SET move_retention=1 WHERE id='hidden'").unwrap();
        db.execute("UPDATE messages SET folder_id='hidden' WHERE id=?1", [&second.current]).unwrap();
        assert!(!second.valid(db).unwrap());
        let third = runs::claim(db).unwrap().unwrap();
        assert_ne!(third.current, second.current);
        assert_eq!(db.query_row("SELECT state FROM mail_backup_items WHERE id=?1", [&second.id], |r|r.get::<_,String>(0)).unwrap(),"stopped");
    });
}
