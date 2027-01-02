use super::*;
use crate::{
    CleanupAction, CleanupDecision, CleanupPreview, CleanupScope, CleanupSelection,
    storage::backup::cleanup::fence,
};

fn all() -> CleanupSelection {
    CleanupSelection {
        scope: CleanupScope::All,
        action: CleanupAction::Trash,
        since: None,
        until: None,
        time_zone: None,
    }
}
fn trash(p: &CleanupPreview) -> CleanupDecision {
    CleanupDecision {
        id: p.id.clone(),
        version: p.version,
        action: CleanupAction::Trash,
        present: true,
        deleted: false,
        unknown: false,
        adjust: false,
        count: p.present,
    }
}
fn execute(core: &MailxCore, sql: &str) {
    core.with_accounts_for_test(|s| s.storage().db.execute_batch(sql).unwrap())
}
fn preview(core: &MailxCore) -> CleanupPreview {
    core.preview_backup_cleanup("owner", all()).unwrap()
}
async fn samples(backend: MailBackend, n: u32) -> (TempDir, MailxCore, Account) {
    let (root, core) = fixture();
    let a = core.with_accounts_for_test(|s| {
        let a = create(s, backend);
        if backend == MailBackend::Pop3 {
            seed_owned(s, &a);
        } else {
            seed_account_range(s, a.clone(), backend, n);
            fill(s);
        }
        a
    });
    let id = begin(&core, &a.id);
    if n < 300 {
        drain_backup(&core).await
    } else {
        let (_sender, stop) = tokio::sync::watch::channel(false);
        for _ in 0..n + 2000 {
            if !core.step_mail_backups(stop.clone()).await.unwrap() {
                break;
            }
        }
    }
    assert_saved(&core, &id, n.into(), n.into());
    (root, core, a)
}
#[tokio::test]
async fn cleanup_originals_require_current_locations_and_independent_pop_bytes() {
    for backend in [
        MailBackend::ImapSmtp,
        MailBackend::Ews,
        MailBackend::Graph,
        MailBackend::Pop3,
    ] {
        let (_root, core, _) = samples(backend, 1).await;
        let p = preview(&core);
        assert_eq!((p.present, p.deleted, p.unknown), (1, 0, 0), "{backend:?}");
        execute(&core, "UPDATE folders SET role='trash' WHERE role='inbox'");
        assert_eq!(preview(&core).unknown, 1);
        assert!(core.confirm_backup_cleanup("owner", trash(&p)).is_err());
        execute(
            &core,
            r#"UPDATE folders SET role='inbox' WHERE role='trash' AND id IN (SELECT folder_id FROM messages);UPDATE messages SET flags='["\\Deleted"]'"#,
        );
        assert_eq!(preview(&core).unknown, 1);
        execute(
            &core,
            "UPDATE messages SET flags='[]'; UPDATE folders SET role='other' WHERE role='inbox'",
        );
        assert_eq!(preview(&core).unknown, 1);
        execute(
            &core,
            "UPDATE folders SET role='inbox' WHERE id IN (SELECT folder_id FROM messages)",
        );
        match backend {
            MailBackend::ImapSmtp => execute(
                &core,
                "UPDATE folder_sync_cursors SET uid_validity=uid_validity+1",
            ),
            MailBackend::Ews => execute(&core, "DELETE FROM ews_items"),
            MailBackend::Graph => execute(&core, "DELETE FROM graph_items"),
            MailBackend::Pop3 => execute(&core, "DELETE FROM message_bodies"),
            _ => unreachable!(),
        }
        assert_eq!(preview(&core).unknown, 1);
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 1);
    }
}
fn risks(core: &MailxCore, n: u32) {
    execute(
        core,
        &format!(
            "UPDATE messages SET remote_state='deleted' WHERE uid>{} AND uid<={};UPDATE messages SET remote_state='stale' WHERE uid>{}",
            n * 6,
            n * 9,
            n * 9
        ),
    );
}
#[tokio::test]
async fn cleanup_preview_is_bound_to_one_session_policy_and_manifest() {
    let (_root, core, a) = samples(MailBackend::ImapSmtp, 10).await;
    apply(&core, &a.id, Enable);
    risks(&core, 1);
    let old = preview(&core);
    assert_eq!((old.present, old.deleted, old.unknown), (6, 3, 1));
    assert_eq!(old.policies[0].count, 6);
    assert!(core.confirm_backup_cleanup("other", trash(&old)).is_err());
    apply(&core, &a.id, Pause);
    assert!(core.confirm_backup_cleanup("owner", trash(&old)).is_err());
    let p = preview(&core);
    assert!(p.policies[0].paused);
    let mut decision = trash(&p);
    decision.adjust = true;
    decision.deleted = true;
    assert!(
        core.confirm_backup_cleanup("owner", decision.clone())
            .is_err()
    );
    decision.count = 9;
    execute(
        &core,
        "CREATE TRIGGER fail_clean BEFORE UPDATE ON mail_backup_cleanups WHEN NEW.state='running' BEGIN SELECT RAISE(ABORT,'injected'); END;",
    );
    assert!(
        core.confirm_backup_cleanup("owner", decision.clone())
            .is_err()
    );
    assert_eq!(core.mail_backup_policy(&a.id).unwrap().state, "paused");
    execute(&core, "DROP TRIGGER fail_clean");
    for _ in 0..2 {
        assert_eq!(
            core.confirm_backup_cleanup("owner", decision.clone())
                .unwrap(),
            p.id
        )
    }
    assert_eq!(core.mail_backup_policy(&a.id).unwrap().state, "off");
    assert!(core.confirm_backup_cleanup("owner", trash(&p)).is_err());
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NULL"
        ),
        10
    );
}
#[tokio::test]
async fn cleanup_fences_cover_unregistered_work_and_late_callbacks() {
    let (_root, core, a) = samples(MailBackend::ImapSmtp, 1).await;
    let first = begin(&core, &a.id);
    let (claim, prepared) = core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        let c = runs::claim(db).unwrap().unwrap();
        let p = c.prepare(s.storage()).unwrap();
        (c, p)
    });
    let second = begin(&core, &a.id);
    let p = preview(&core);
    let batch = core.confirm_backup_cleanup("owner", trash(&p)).unwrap();
    let id = core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .query_row("SELECT id FROM mail_backup_copies", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
    });
    assert!(fence::check_only(&core, &id).unwrap());
    core.with_accounts_for_test(|s| {
        assert!(claim.commit(s.storage_mut(), prepared).is_err());
        fence::finish(&s.storage().db, &batch, true).unwrap();
    });
    let third = begin(&core, &a.id);
    drain_backup(&core).await;
    for run in [first, second] {
        assert_eq!(core.mail_backup_run(&run).unwrap().stopped, 1)
    }
    assert_saved(&core, &third, 1, 0);
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_fences"), 0);
}
#[tokio::test]
#[ignore = "10,000 durable originals with independent deletion evidence"]
async fn cleanup_third_sample() {
    let (_root, core, a) = samples(MailBackend::ImapSmtp, 10_000).await;
    risks(&core, 1000);
    apply(&core, &a.id, Enable);
    let start = std::time::Instant::now();
    let p = preview(&core);
    assert_eq!((p.present, p.deleted, p.unknown), (6000, 3000, 1000));
    eprintln!("cleanup preview {:?}", start.elapsed());
    core.confirm_backup_cleanup("owner", trash(&p)).unwrap();
    eprintln!("preview plus confirmation {:?}", start.elapsed());
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_cleanup_items i JOIN mail_backup_cleanups b ON b.id=i.batch_id WHERE (i.risk & b.selected)<>0"
        ),
        6000
    );
    finish_cleanup(&core);
    let first = latest(&core);
    eprintln!("moved {:?}", start.elapsed());
    let reads = std::time::Instant::now();
    for _ in 0..100 {
        let current = core.mail_backup_batch(&first.id).unwrap().remove(0);
        assert_eq!(
            (current.remaining, current.stored_bytes),
            (6000, first.stored_bytes)
        );
    }
    eprintln!("100 progress reads {:?}", reads.elapsed());
    assert_eq!(
        (first.moved, first.remaining, first.retained),
        (6000, 6000, 4000)
    );
    execute(
        &core,
        "UPDATE messages SET remote_state='deleted' WHERE uid BETWEEN 4001 AND 6000",
    );
    apply(&core, &a.id, Recheck);
    let (_sender, stop) = tokio::sync::watch::channel(false);
    for _ in 0..6000 {
        if !core.step_mail_backups(stop.clone()).await.unwrap() {
            break;
        }
    }
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NULL"
        ),
        8000
    );
    eprintln!("refilled {:?}", start.elapsed());
    restore(&core, &first);
    let last = latest(&core);
    assert_eq!(
        (last.existing, last.restored, last.remaining),
        (4000, 2000, 0)
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NULL"
        ),
        10000
    );
    eprintln!("restored {:?}", start.elapsed());
    let p = core
        .preview_backup_cleanup("owner", permanent(None))
        .unwrap();
    assert_eq!((p.present, p.deleted, p.unknown), (4000, 5000, 1000));
    core.confirm_backup_cleanup(
        "owner",
        CleanupDecision {
            adjust: true,
            ..purge(&p)
        },
    )
    .unwrap();
    let mut pages = Vec::new();
    loop {
        let start = std::time::Instant::now();
        if !core.step_backup_cleanup(&stop).unwrap() {
            break;
        }
        pages.push(start.elapsed());
        assert!(pages.len() < 1010);
    }
    pages.sort_unstable();
    eprintln!(
        "permanent pages {} median {:?}, p95 {:?}, max {:?}",
        pages.len(),
        pages[pages.len() / 2],
        pages[pages.len() * 95 / 100],
        pages.last().unwrap()
    );
    let batch = latest(&core);
    assert_eq!(
        (
            batch.deleted,
            batch.skipped,
            batch.retained,
            batch.released_bytes
        ),
        (4000, 0, 6000, 0)
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_copies"),
        6000
    );
    assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 10_000);
}
fn latest(core: &MailxCore) -> crate::BackupBatch {
    core.mail_backup_batches(None).unwrap().remove(0)
}
fn finish_cleanup(core: &MailxCore) {
    let (_sender, stop) = tokio::sync::watch::channel(false);
    for _ in 0..3000 {
        if !core.step_backup_cleanup(&stop).unwrap() {
            return;
        }
    }
    panic!("cleanup stalled");
}
fn restore(core: &MailxCore, batch: &crate::BackupBatch) {
    let request_id = Uuid::new_v4().to_string();
    for _ in 0..2 {
        core.restore_mail_backup(
            "owner",
            crate::RestoreBatch {
                request_id: request_id.clone(),
                id: batch.id.clone(),
                version: batch.version,
            },
        )
        .unwrap();
        finish_cleanup(core);
    }
}
#[tokio::test]
async fn fix5_batch_summaries_match_legacy_across_resume_and_restore() {
    for legacy in [false, true] {
        let (_root, core, _) = samples(MailBackend::ImapSmtp, 40).await;
        let p = preview(&core);
        core.confirm_backup_cleanup("owner", trash(&p)).unwrap();
        let (_sender, stop) = tokio::sync::watch::channel(false);
        assert!(core.step_backup_cleanup(&stop).unwrap());
        let running = latest(&core);
        assert!(running.running);
        assert_eq!(running.stored_bytes, MAIL.len() as i64);
        assert_eq!(
            count(&core, "SELECT refs FROM mail_backup_batch_blobs"),
            running.moved
        );
        if legacy {
            // Simulate a running batch without a summary.
            execute(&core, "DELETE FROM mail_backup_batch_stats");
        }
        finish_cleanup(&core);
        let done = core.mail_backup_batch(&p.id).unwrap().remove(0);
        assert_eq!(
            (done.remaining, done.stored_bytes, done.logical_bytes),
            (40, MAIL.len() as i64, 40 * MAIL.len() as i64)
        );
        assert!(core.mail_backup_batches(Some(&done.id)).unwrap().is_empty());
        restore(&core, &done);
        let end = latest(&core);
        assert_eq!((end.restored, end.remaining, end.stored_bytes), (40, 0, 0));
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_batch_blobs"),
            0
        );
    }
}

#[tokio::test]
async fn trash_restore_deduplicates_only_same_delivery_and_verified_bytes() {
    let (_root, core, a) = samples(MailBackend::ImapSmtp, 10).await;
    risks(&core, 1);
    let p = preview(&core);
    core.confirm_backup_cleanup("owner", trash(&p)).unwrap();
    drain_backup(&core).await;
    let b = latest(&core);
    assert_eq!(
        (b.moved, b.remaining, b.retained, b.released_bytes),
        (6, 6, 4, 0)
    );
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 4);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_trash_links"),
        6
    );
    execute(
        &core,
        "UPDATE messages SET remote_state='deleted' WHERE uid BETWEEN 5 AND 6",
    );
    begin(&core, &a.id);
    drain_backup(&core).await;
    assert_eq!(core.mail_backup_sources().unwrap()[0].copies, 8);
    restore(&core, &b);
    let restored = latest(&core);
    assert_eq!(
        (
            restored.restored,
            restored.existing,
            restored.conflicts,
            restored.remaining
        ),
        (2, 4, 0, 0)
    );
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 10);
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 10);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_trash_links"),
        0
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
}
#[tokio::test]
async fn cleanup_uses_original_dates_and_never_widens_a_folder_policy() {
    let (_root, core, a) = samples(MailBackend::ImapSmtp, 4).await;
    let binding = core.mail_backup_scope(&a.id).unwrap().binding.unwrap();
    let inbox = selection(&core, &a.id).folder_ids[0].clone();
    execute(&core,"INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at,origin)
        SELECT 'sent-test',account_id,mailbox_source_id,'Sent','Sent','sent',1,'[]',0,0,synced_at,'remote' FROM folders WHERE role='inbox';
        UPDATE mail_backup_copies SET time_basis='received',received_at='2022-12-31T23:59:59.999Z';
        UPDATE mail_backup_copies SET time_basis='unknown' WHERE original_id IN (SELECT id FROM messages WHERE uid=2);
        UPDATE mail_backup_copies SET received_at='2023-01-01T00:00:00.000Z' WHERE original_id IN (SELECT id FROM messages WHERE uid=3);
        INSERT INTO mail_backup_memberships SELECT copy_id,source_id,original_id,'sent-test','Sent',generation,uid,position_version,content_version
          FROM mail_backup_memberships WHERE uid=4;");
    let mut update = request(&core, &a.id, Enable);
    update.selection.folder_ids = vec![inbox.clone(), "sent-test".to_owned()];
    core.update_mail_backup_policy(update).unwrap();
    apply(&core, &a.id, Pause);
    let scoped = CleanupScope::Source {
        binding: binding.clone(),
        folder_id: Some(inbox.clone()),
    };
    let mut q = CleanupSelection {
        scope: scoped,
        until: Some("2023-01-01T00:00:00Z".into()),
        time_zone: Some("UTC".into()),
        ..all()
    };
    let p = core.preview_backup_cleanup("owner", q.clone()).unwrap();
    assert_eq!(p.present, 1);
    assert_eq!(p.undated, 1);
    assert!(p.policies[0].change.is_none());
    let mut decision = trash(&p);
    decision.adjust = true;
    assert!(core.confirm_backup_cleanup("owner", decision).is_err());
    let folder = core
        .preview_backup_cleanup(
            "owner",
            CleanupSelection {
                scope: q.scope.clone(),
                ..all()
            },
        )
        .unwrap();
    assert_eq!(folder.present, 3);
    assert_eq!(folder.shared, 1);
    assert_eq!(folder.other_folders, ["Sent"]);
    assert_eq!(
        folder.policies[0]
            .change
            .as_ref()
            .unwrap()
            .selection
            .folder_ids,
        ["sent-test"]
    );
    q.scope = CleanupScope::Collection {
        collection_id: binding.collection_id,
    };
    let p = core.preview_backup_cleanup("owner", q.clone()).unwrap();
    assert_eq!(p.present, 2);
    q.since = Some("2022-01-01T00:00:00Z".into());
    assert!(
        core.preview_backup_cleanup("owner", q).unwrap().policies[0]
            .change
            .is_none()
    );
    let mut decision = trash(&p);
    decision.adjust = true;
    core.confirm_backup_cleanup("owner", decision).unwrap();
    let policy = core.mail_backup_policy(&a.id).unwrap();
    assert_eq!(policy.since.as_deref(), Some("2023-01-01T00:00:00.000Z"));
    assert_eq!(policy.state, "paused");
    assert_eq!(policy.folder_ids.len(), 2);
}
#[tokio::test]
async fn cleanup_cannot_expand_on_retry_after_a_risk_or_binding_change() {
    let (_root, core, a) = samples(MailBackend::ImapSmtp, 2).await;
    let old = preview(&core);
    execute(&core, "UPDATE mail_backup_cleanups SET expires_at='2000'");
    assert!(core.confirm_backup_cleanup("owner", trash(&old)).is_err());
    let p = preview(&core);
    core.with_accounts_for_test(|s| {
        seed_account_range(s, a.clone(), MailBackend::ImapSmtp, 3);
        fill(s)
    });
    begin(&core, &a.id);
    drain_backup(&core).await;
    assert_eq!(preview(&core).present, 3);
    let decision = trash(&p);
    core.confirm_backup_cleanup("owner", decision.clone())
        .unwrap();
    execute(
        &core,
        "UPDATE messages SET remote_state='deleted' WHERE uid=1",
    );
    let ids=core.with_accounts_for_test(|s|s.storage().db.prepare("SELECT c.id FROM mail_backup_copies c JOIN messages m ON m.id=c.original_id ORDER BY m.uid")
        .unwrap().query_map([],|r|r.get::<_,String>(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap());
    for (idx, id) in ids.iter().enumerate() {
        assert_eq!(fence::check_only(&core, id).unwrap(), idx == 1);
    }
    core.confirm_backup_cleanup("owner", decision).unwrap();
    let p = preview(&core);
    execute(&core, "UPDATE mail_backup_sources SET version=version+1");
    assert!(core.confirm_backup_cleanup("owner", trash(&p)).is_err());
}
#[tokio::test]
async fn cleanup_and_restore_resume_after_pages_and_protect_a_changed_original() {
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
    let a = core.with_accounts_for_test(|s| {
        let a = create(s, MailBackend::ImapSmtp);
        seed_account_range(s, a.clone(), MailBackend::ImapSmtp, 66);
        fill(s);
        a
    });
    begin(&core, &a.id);
    drain_backup(&core).await;
    apply(&core, &a.id, Enable);
    let decision = CleanupDecision {
        adjust: true,
        ..trash(&preview(&core))
    };
    core.confirm_backup_cleanup("owner", decision.clone())
        .unwrap();
    let (_sender, stop) = tokio::sync::watch::channel(false);
    core.step_backup_cleanup(&stop).unwrap();
    assert_eq!(latest(&core).moved, 32);
    drop(core);
    let core = open();
    assert_eq!(core.mail_backup_policy(&a.id).unwrap().state, "off");
    execute(
        &core,
        "UPDATE messages SET remote_state='deleted' WHERE id=(SELECT original_id FROM mail_backup_copies WHERE trashed_at IS NULL LIMIT 1)",
    );
    core.confirm_backup_cleanup("owner", decision).unwrap();
    finish_cleanup(&core);
    let first = latest(&core);
    assert_eq!((first.moved, first.skipped, first.remaining), (65, 1, 65));
    core.restore_mail_backup(
        "owner",
        crate::RestoreBatch {
            request_id: Uuid::new_v4().to_string(),
            id: first.id.clone(),
            version: first.version,
        },
    )
    .unwrap();
    core.step_backup_cleanup(&stop).unwrap();
    assert_eq!(latest(&core).restored, 32);
    drop(core);
    let core = open();
    finish_cleanup(&core);
    assert_eq!(latest(&core).restored, 65);
    assert_eq!(core.mail_backup_sources().unwrap()[0].copies, 66);
    assert_eq!(core.mail_backup_policy(&a.id).unwrap().state, "off");
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_trash_links"),
        0
    );
    assert!(
        core.restore_mail_backup(
            "owner",
            crate::RestoreBatch {
                request_id: Uuid::new_v4().to_string(),
                id: first.id,
                version: first.version
            }
        )
        .is_err()
    );
}

#[tokio::test]
async fn restoration_keeps_conflicting_content_and_scopes_a_second_batch() {
    let (_root, core, a) = samples(MailBackend::ImapSmtp, 2).await;
    core.confirm_backup_cleanup("owner", trash(&preview(&core)))
        .unwrap();
    finish_cleanup(&core);
    let first = latest(&core);
    begin(&core, &a.id);
    drain_backup(&core).await;
    // Inject a conflicting mapping for one delivery. A second copy has a
    // healthy byte-for-byte match, and should merge independently.
    execute(
        &core,
        "UPDATE mail_backup_copies SET raw_sha256=lower(hex(randomblob(32))) WHERE trashed_at IS NULL AND original_id IN (SELECT id FROM messages WHERE uid=1)",
    );
    restore(&core, &first);
    let b = latest(&core);
    assert_eq!((b.existing, b.conflicts, b.remaining), (1, 1, 1));
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 3);
    let p = preview(&core);
    // The conflicting digest cannot authorize default cleanup. Only an
    // explicit selection of the unknown group includes the second copy.
    assert_eq!((p.present, p.unknown), (1, 1));
    assert_eq!(trash(&p).count, 1);
    core.confirm_backup_cleanup(
        "owner",
        CleanupDecision {
            count: 2,
            unknown: true,
            ..trash(&p)
        },
    )
    .unwrap();
    finish_cleanup(&core);
    let list = core.mail_backup_batches(None).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list.iter().map(|b| b.remaining).sum::<u32>(), 3);
    assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 2);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_trash_links"),
        3
    );
}

mod expiry;
fn permanent(batch: Option<&crate::BackupBatch>) -> CleanupSelection {
    CleanupSelection {
        action: CleanupAction::Permanent,
        scope: batch.map_or(CleanupScope::All, |b| CleanupScope::TrashBatch {
            batch_id: b.id.clone(),
            version: b.version,
        }),
        ..all()
    }
}
fn purge(p: &CleanupPreview) -> CleanupDecision {
    CleanupDecision {
        action: CleanupAction::Permanent,
        ..trash(p)
    }
}
#[tokio::test]
async fn permanent_commands_freeze_the_action_version_and_risk_across_all_sources() {
    for backend in [
        MailBackend::ImapSmtp,
        MailBackend::Ews,
        MailBackend::Graph,
        MailBackend::Pop3,
    ] {
        let (_dir, core, a) = samples(backend, 1).await;
        let p = preview(&core);
        assert!(core.confirm_backup_cleanup("owner", purge(&p)).is_err());
        core.confirm_backup_cleanup("owner", trash(&p)).unwrap();
        finish_cleanup(&core);
        let old = latest(&core);
        let stale = core
            .preview_backup_cleanup("owner", permanent(Some(&old)))
            .unwrap();
        assert_eq!(stale.present, 1);
        restore(&core, &old);
        assert!(core.confirm_backup_cleanup("owner", purge(&stale)).is_err());
        core.confirm_backup_cleanup("owner", trash(&preview(&core)))
            .unwrap();
        finish_cleanup(&core);
        assert!(
            core.preview_backup_cleanup("owner", permanent(Some(&old)))
                .is_err()
        );
        let new = latest(&core);
        let next = begin(&core, &a.id);
        drain_backup(&core).await;
        assert_saved(&core, &next, 1, 1);
        apply(&core, &a.id, Enable);
        let p = core
            .preview_backup_cleanup("owner", permanent(Some(&new)))
            .unwrap();
        assert!(p.policies.is_empty());
        assert_eq!(p.present, 1);
        core.confirm_backup_cleanup("owner", purge(&p)).unwrap();
        finish_cleanup(&core);
        assert_eq!(latest(&core).deleted, 1);
        assert_eq!(preview(&core).present, 1);
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 1);
        let p = core
            .preview_backup_cleanup("owner", permanent(None))
            .unwrap();
        assert_eq!(p.policies.len(), 1);
        let decision = CleanupDecision {
            adjust: true,
            ..purge(&p)
        };
        core.confirm_backup_cleanup("owner", decision).unwrap();
        execute(&core, "UPDATE messages SET remote_state='stale'");
        finish_cleanup(&core);
        assert_eq!(latest(&core).skipped, 1);
        let p = core
            .preview_backup_cleanup("owner", permanent(None))
            .unwrap();
        assert_eq!(p.unknown, 1);
        for _ in 0..2 {
            core.confirm_backup_cleanup(
                "owner",
                CleanupDecision {
                    unknown: true,
                    count: 1,
                    ..purge(&p)
                },
            )
            .unwrap();
            finish_cleanup(&core);
        }
        assert_eq!(latest(&core).deleted, 1);
        assert_eq!(latest(&core).remaining, 0);
        for table in [
            "mail_backup_copies",
            "mail_backup_memberships",
            "mail_backup_parts",
            "mail_backup_search_docs",
            "mail_backup_search_fts",
        ] {
            assert_eq!(
                count(&core, &format!("SELECT count(*) FROM {table}")),
                0,
                "{table}"
            );
        }
        assert_eq!(count(&core, "SELECT count(*) FROM messages"), 1);
        assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 1);
    }
}

#[tokio::test]
async fn permanent_releases_twenty_mib_only_after_cache_local_and_trash_across_restart() {
    let root = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let open = || scheduling::managed(root.path(), secrets.clone());
    let core = open();
    let mut raw = MAIL.to_vec();
    raw.resize(20 * 1024 * 1024, b'a');
    let (target, id, blob) = core.with_accounts_for_test(|s| {
        let target = seed_range(s, MailBackend::ImapSmtp, 1);
        fill(s);
        let blob = s.body_blobs().put(&raw).unwrap();
        let db = &s.storage().db;
        db.execute(
            "UPDATE message_bodies SET raw_sha256=?1,raw_size=?2",
            params![blob.sha256, blob.size as i64],
        )
        .unwrap();
        db.execute("UPDATE messages SET size=?1", [blob.size as i64])
            .unwrap();
        let id = db
            .query_row("SELECT id FROM messages", [], |r| r.get::<_, String>(0))
            .unwrap();
        (target, id, blob)
    });
    let folder = core.create_local_folder("saved", None).unwrap();
    let local = core
        .save_emails_to_local(&[id], &folder.id, false)
        .await
        .unwrap();
    assert_eq!(local.copied_ids.len(), 1);
    let run = begin(&core, &target.account_id);
    drain_backup(&core).await;
    assert_saved(&core, &run, 1, 1);
    let verify = |core: &MailxCore| {
        core.with_accounts_for_test(|s| {
            assert_eq!(
                s.storage_mut().prune_retired_blob_stats(0, 128).unwrap().1,
                0
            );
            assert_eq!(s.body_blobs().read(&blob).unwrap(), raw);
        })
    };
    core.with_accounts_for_test(|s| {
        s.offline_clear_folder(&target.folder_id).unwrap();
    });
    assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 1);
    verify(&core);
    core.with_accounts_for_test(|s| {
        s.delete_local_folder_with_strategy(
            &folder.id,
            crate::mail::DeleteFolderStrategy::Permanent,
        )
        .unwrap();
    });
    assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 0);
    verify(&core);
    core.confirm_backup_cleanup("owner", trash(&preview(&core)))
        .unwrap();
    finish_cleanup(&core);
    drop(core);
    let core = open();
    verify(&core);
    let p = core
        .preview_backup_cleanup("owner", permanent(Some(&latest(&core))))
        .unwrap();
    core.confirm_backup_cleanup("owner", purge(&p)).unwrap();
    finish_cleanup(&core);
    assert_eq!(latest(&core).released_bytes, 0);
    drop(core);
    let core = open();
    core.with_accounts_for_test(|s| {
        s.storage_mut().prune_retired_blob_stats(0, 128).unwrap();
        assert!(s.body_blobs().read(&blob).is_err());
    });
    assert_eq!(latest(&core).released_bytes, raw.len() as i64);
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_reclaims"), 0);
}
mod joint;

#[tokio::test]
async fn fix2_custom_folder_overlap_preserves_default_protection() {
    let (_root, core, a) = samples(MailBackend::ImapSmtp, 1).await;
    apply(&core, &a.id, Enable);
    execute(&core, "UPDATE folders SET role='other' WHERE role='inbox'");
    let p = preview(&core);
    assert_eq!((p.present, p.unknown), (0, 1));
    assert_eq!(p.policies.len(), 1);
    let mut d = trash(&p);
    d.present = false;
    d.unknown = true;
    d.adjust = true;
    d.count = 1;
    core.confirm_backup_cleanup("owner", d).unwrap();
    assert_eq!(core.mail_backup_policy(&a.id).unwrap().state, "off");
}

#[tokio::test]
async fn fix2_cleanup_fences_only_relevant_changes_during_confirmation() {
    for related in [true, false] {
        let (_root, core, _) = samples(MailBackend::ImapSmtp, 1).await;
        let p = preview(&core);
        let result = core.confirm_backup_cleanup_checked("owner", trash(&p), |commit| {
            if related {
                execute(&core, "UPDATE messages SET remote_state='deleted'");
            } else {
                std::thread::scope(|s| {
                    s.spawn(|| core.preview_backup_cleanup("other", all()))
                        .join()
                        .unwrap()
                })?;
            }
            commit()
        });
        assert_eq!(result.is_err(), related);
    }
}

#[test]
fn fix2_omitting_action_only_defaults_the_preview() {
    let s: CleanupSelection = serde_json::from_value(json!({"scope":{"kind":"all"}})).unwrap();
    assert_eq!(s.action, CleanupAction::Trash);
}

#[tokio::test]
async fn fix3_no_idle_between_pages_of_fenced_jobs() {
    for n in [49, 50, 51, 500] {
        let (_root, core, a) = samples(MailBackend::ImapSmtp, n).await;
        let run = begin(&core, &a.id);
        let p = preview(&core);
        core.confirm_backup_cleanup("owner", trash(&p)).unwrap();
        finish_cleanup(&core);
        core.with_accounts_for_test(|s| while runs::register(&mut s.storage_mut().db).unwrap() {});
        let (_tx, rx) = tokio::sync::watch::channel(false);
        for _ in 0..15 {
            if !core.step_mail_backups(rx.clone()).await.unwrap() {
                break;
            }
        }
        assert_eq!(core.mail_backup_run(&run).unwrap().stopped, u64::from(n));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fix3_window_skips_broken_inbox_delivery_and_prefetches_sent() {
    let root = TempDir::new().unwrap();
    let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
    core.with_accounts_for_test(|s| {
        let t = seed_range(s, MailBackend::Ews, 1);
        let sent = SyncTarget {
            folder_id: joint::label(s, &t, "Sent"),
            ..t
        };
        s.storage()
            .db
            .execute(
                "UPDATE folders SET role='sent' WHERE id=?1",
                [&sent.folder_id],
            )
            .unwrap();
        s.ews_assign(&sent, &[("sent-1".into(), Some("v1".into()))])
            .unwrap()
            .unwrap();
        s.store_message_batch(&sent, &[header(1)], 1).unwrap();
    });
    let (tx, mut reads) = mpsc::unbounded_channel();
    core.body_manager().set_test_ews_fetcher(tx);
    core.set_offline_window(crate::settings::OfflineWindow::All, 2)
        .unwrap();
    let (_stop, rx) = tokio::sync::watch::channel(false);
    let window = core.body_manager().clone();
    for broken in [true, false] {
        let response = async {
            while let Some((_, reply)) = reads.recv().await {
                let result = if broken {
                    Err(ImapError::Protocol("bad delivery".into()))
                } else {
                    Ok(Some(MAIL.to_vec()))
                };
                reply.send(result).unwrap();
            }
        };
        tokio::select! {_ = response=>panic!("channel closed"), ok=timeout(Duration::from_secs(8),window.step_window(rx.clone()))=>assert!(ok.unwrap().unwrap())}
    }
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM messages m JOIN folders f ON f.id=m.folder_id WHERE m.body_state='ready' AND f.role='sent'"
        ),
        1
    );
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_limits"), 0);
}

#[tokio::test]
async fn review_cleanup_revalidates_damage_before_relink() {
    for health in ["unavailable", "corrupt", "missing"] {
        let (_root, core, _) = samples(MailBackend::ImapSmtp, 1).await;
        execute(
            &core,
            &format!("UPDATE mail_backup_copies SET health='{health}',version=version+1"),
        );
        let p = preview(&core);
        core.confirm_backup_cleanup("owner", trash(&p)).unwrap();
        finish_cleanup(&core);
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_trash_links"),
            1
        );
        restore(&core, &latest(&core));
        assert_eq!(latest(&core).restored, 1);
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_copies WHERE health='healthy'"
            ),
            1
        );
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_readable"), 1);
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_trash_links"),
            0
        );
    }
}

#[tokio::test]
async fn review_cleanup_invalid_remaining_folder_blocks_adjustment_only() {
    let (_root, core, a) = samples(MailBackend::ImapSmtp, 1).await;
    execute(&core,"INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at,origin)
        SELECT 'old',account_id,mailbox_source_id,'Projects','Projects','other',1,'[]',0,0,synced_at,'remote' FROM folders WHERE role='inbox'");
    let mut update = request(&core, &a.id, Enable);
    let folder_id = Some(update.selection.folder_ids[0].clone());
    let binding = update.selection.binding.clone().unwrap();
    update.selection.folder_ids.push("old".to_string());
    core.update_mail_backup_policy(update).unwrap();
    apply(&core, &a.id, Pause);
    execute(&core, "DELETE FROM folders WHERE id='old'");
    let p = core
        .preview_backup_cleanup(
            "owner",
            CleanupSelection {
                scope: CleanupScope::Source { binding, folder_id },
                ..all()
            },
        )
        .unwrap();
    assert!(p.policies[0].change.is_none());
    assert_eq!(
        p.policies[0].adjust_blocked_reason.as_deref(),
        Some("folderUnavailable")
    );
    let mut decision = trash(&p);
    decision.adjust = true;
    assert!(core.confirm_backup_cleanup("owner", decision).is_err());
    core.confirm_backup_cleanup("owner", trash(&p)).unwrap();
    finish_cleanup(&core);
    assert_eq!(latest(&core).moved, 1);
    assert_eq!(core.mail_backup_policy(&a.id).unwrap().folder_ids.len(), 2);
}

#[tokio::test]
async fn review_cleanup_restores_withdrawn_cache_and_detached_pop_link() {
    let (_root, core) = fixture();
    let a = core.with_accounts_for_test(|s| {
        let a = create(s, MailBackend::Pop3);
        seed_owned(s, &a);
        a
    });
    // A change of sync state advances the position epoch. Back up the
    // already detached POP3 delivery, not an earlier position.
    execute(&core, "UPDATE messages SET sync_link_state='detached'");
    begin(&core, &a.id);
    drain_backup(&core).await;
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_readable"), 1);
    let (id, file) = core.with_accounts_for_test(|s| {
        let (id, hash): (String, String) = s
            .storage()
            .db
            .query_row(
                "SELECT message_id,raw_sha256 FROM message_bodies",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        (id, s.body_blobs().root_path().join(&hash[..2]).join(hash))
    });
    let bytes = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let (collection,copy,version):(String,String,i64)=core.with_accounts_for_test(|s|s.storage().db.query_row("SELECT s.collection_id,c.id,c.version FROM mail_backup_copies c JOIN mail_backup_sources s ON s.id=c.source_id",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap());
    assert!(core.read_backup_copy(&collection, &copy, version).is_err());
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_damaged_caches"),
        1
    );
    let p = preview(&core);
    core.confirm_backup_cleanup(
        "owner",
        CleanupDecision {
            unknown: true,
            deleted: true,
            count: 1,
            ..trash(&p)
        },
    )
    .unwrap();
    finish_cleanup(&core);
    std::fs::write(file, bytes).unwrap();
    restore(&core, &latest(&core));
    assert_eq!(latest(&core).restored, 1);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_damaged_caches"),
        0
    );
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_readable"), 1);
    assert!(core.get_email(&id).unwrap().body.is_some());
}
