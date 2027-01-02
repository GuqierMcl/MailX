//! A single delivery through ordinary reading, policy, move, detachment and trash.
use super::*;
mod absorption;
use crate::storage::moves::{
    MoveMode,
    journal::{Command, Receipt},
    settlement::{Decision, Outcome},
};
use chrono::{Duration as Delta, Utc};

pub(super) fn label(s: &mut AccountService, t: &SyncTarget, name: &str) -> String {
    let id = Uuid::new_v4().to_string();
    s.storage()
        .db
        .execute("INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at,origin)
         SELECT ?2,account_id,mailbox_source_id,?3,?3,'other',1,'[]',0,0,synced_at,'remote' FROM folders WHERE id=?1", params![t.folder_id, id, name])
        .unwrap();
    s.ensure_generation(
        &SyncTarget {
            folder_id: id.clone(),
            ..t.clone()
        },
        "2026-09-19",
    )
    .unwrap();
    id
}

fn move_and_confirm(s: &mut AccountService, account: &Account, id: &str, target: &str) {
    move_to_uid(s, account, id, target, 51);
}

fn move_to_uid(s: &mut AccountService, account: &Account, id: &str, target: &str, uid: u32) {
    assert!(matches!(
        land_receipt(s, account, id, target, uid, Decision::Land(uid)),
        Outcome::Confirmed(_)
    ));
}

fn land_receipt(
    s: &mut AccountService,
    account: &Account,
    id: &str,
    target: &str,
    uid: u32,
    decision: Decision,
) -> Outcome {
    let now = Utc::now();
    s.schedule_move(
        &[id.to_owned()],
        target,
        MoveMode::All,
        now,
        Delta::seconds(5),
    )
    .unwrap();
    let (mut rows, abandoned, _) = s
        .claim_due_moves(&account.id, now + Delta::seconds(6))
        .unwrap();
    assert_eq!((rows.len(), abandoned), (1, 0));
    rows[0].target_uid_validity = Some(7);
    rows[0].target_uid_next = Some(uid);
    let store = s.storage_mut();
    assert!(
        store
            .prepare_move_command(&mut rows, Command::Move)
            .unwrap()
    );
    assert_eq!(
        store
            .save_move_receipts(&mut rows, &[Receipt::Target(uid)])
            .unwrap(),
        [true]
    );
    store.settle_move(&rows[0], decision).unwrap()
}

#[tokio::test]
async fn same_delivery_survives_shared_download_landing_detachment_and_restore() {
    let root = TempDir::new().unwrap();
    let core = super::super::scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
    let (a, id, work, contract) = core.with_accounts_for_test(|s| {
        let a = create_account_at(s, "joint", "imap.gmail.com");
        let (t, ids) = seed(s, &a, &[Some(MAIL.len() as u32); 2]);
        let work = label(s, &t, "Work");
        let contract = label(s, &t, "Contract");
        s.storage()
            .db
            .execute("UPDATE messages SET folder_id=?2 WHERE id=?1", [&ids[1], &work])
            .unwrap();
        s.storage().db.execute("INSERT INTO message_provider_identities(message_id,account_id,mailbox_source_id,kind,value)
            SELECT id,account_id,mailbox_source_id,'gmail_message_id','900001' FROM messages", []).unwrap();
        (a, ids[0].clone(), work, contract)
    });
    let (conn, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(conn);
    let read = tokio::spawn({
        let core = core.clone();
        let id = id.clone();
        async move { core.fetch_body(id).await }
    });
    let reply = timeout(Duration::from_secs(4), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let mut policy = request(&core, &a.id, Enable);
    policy.selection.folder_ids.push(contract.clone());
    let run = core.update_mail_backup_policy(policy).unwrap().unwrap();
    let job = tokio::spawn({
        let core = core.clone();
        async move { drain_backup(&core).await }
    });
    wait_until(|| {
        core.body_manager()
            .shared
            .flights
            .lock()
            .unwrap()
            .messages
            .get(&id)
            .is_some_and(|f| f.result.receiver_count() >= 2)
    })
    .await;
    let (session, release, server) = session(1, 7, MAIL).await;
    assert!(reply.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    server.await.unwrap();
    assert!(finished(read).await.unwrap().body.is_some());
    job.await.unwrap();
    assert_saved(&core, &run, 1, 1);
    let mut manual = selection(&core, &a.id);
    manual.folder_ids = vec![work];
    let extra = core
        .start_mail_backup(&Uuid::new_v4().to_string(), manual)
        .unwrap();
    drain_backup(&core).await;
    assert_saved(&core, &extra, 1, 0);
    core.with_accounts_for_test(|s| move_and_confirm(s, &a, &id, &contract));
    drain_backup(&core).await;
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 1);
    assert_eq!(
        count(
            &core,
            "SELECT count(DISTINCT folder_id) FROM mail_backup_memberships"
        ),
        3
    );
    assert!(calls.try_recv().is_err());
    let impact = core
        .mail_backup_impact(&a.id, crate::BackupChange::Remove)
        .unwrap();
    core.remove_account_checked(
        RemoveAccountRequest {
            account_id: a.id,
            expected_revision: a.revision,
            confirm_authoritative_destroy: true,
        },
        Some(impact.confirmation),
    )
    .unwrap();
    let p = preview(&core);
    assert_eq!((p.present, p.unknown), (0, 1));
    let decision = CleanupDecision {
        present: false,
        unknown: true,
        count: 1,
        ..trash(&p)
    };
    core.confirm_backup_cleanup("owner", decision).unwrap();
    finish_cleanup(&core);
    let batch = latest(&core);
    assert_eq!(batch.remaining, 1);
    restore(&core, &batch);
    assert_eq!(latest(&core).restored, 1);
    let source = core.mail_backup_sources().unwrap().remove(0);
    assert!(source.detached_at.is_some());
    assert_eq!(source.folders.len(), 3);
    let query = crate::BackupQuery {
        collection_id: source.collection_id,
        source_id: source.source_id,
        source_version: source.source_version,
        ..Default::default()
    };
    let page = core.mail_backup_library(query).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(core.mail_backup_eml(&page.items[0].copy).unwrap(), MAIL);
    assert_eq!(
        count(&core, "SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
    assert!(calls.try_recv().is_err());
}
#[tokio::test]
async fn pending_delete_protects_a_registered_original_until_undo_or_completion() {
    for undo in [true, false] {
        let (_root, core) = fixture();
        let (a, id) = core.with_accounts_for_test(|s| {
            let a = create(s, MailBackend::ImapSmtp);
            let (_, ids) = seed(s, &a, &[Some(MAIL.len() as u32)]);
            fill(s);
            (a, ids[0].clone())
        });
        let run = apply(&core, &a.id, Enable).unwrap();
        let batch = core.with_accounts_for_test(|s| {
            let db = s.storage_mut();
            while runs::register(&mut db.db).unwrap() {}
            db.schedule_deletion_with(
                std::slice::from_ref(&id),
                true,
                false,
                Utc::now(),
                Delta::seconds(5),
            )
            .unwrap()
            .batch_id
        });
        drain_backup(&core).await;
        assert_eq!(core.mail_backup_run(&run).unwrap().waiting, 1);
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_blob_holds WHERE owner_kind='item'"
            ),
            1
        );
        core.with_accounts_for_test(|s| {
            let store = s.storage_mut();
            if undo {
                store.cancel_deletion(&batch).unwrap();
            } else {
                store.finish_deletions(std::slice::from_ref(&id)).unwrap();
            }
            store
                .db
                .execute(
                    "UPDATE mail_backup_items SET due_at='' WHERE reason='pendingPosition'",
                    [],
                )
                .unwrap();
        });
        drain_backup(&core).await;
        assert_saved(&core, &run, 1, 1);
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
            0
        );
    }
}

#[tokio::test]
async fn narrowing_after_a_confirmed_move_drops_the_old_held_position() {
    let (_root, core) = fixture();
    let (a, id, target) = core.with_accounts_for_test(|s| {
        let a = create(s, MailBackend::ImapSmtp);
        let (t, ids) = seed(s, &a, &[Some(MAIL.len() as u32)]);
        fill(s);
        (a, ids[0].clone(), label(s, &t, "Other"))
    });
    let mut update = request(&core, &a.id, Enable);
    update.selection.folder_ids.push(target.clone());
    core.update_mail_backup_policy(update).unwrap();
    apply(&core, &a.id, Pause);
    core.with_accounts_for_test(|s| {
        while runs::register(&mut s.storage_mut().db).unwrap() {}
        move_and_confirm(s, &a, &id, &target);
    });
    assert!(count(&core, "SELECT count(*) FROM mail_backup_blob_holds") > 0);
    apply(&core, &a.id, Enable);
    apply(&core, &a.id, Resume);
    let (conn, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(conn);
    drain_backup(&core).await;
    assert!(calls.try_recv().is_err());
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 0);
}
#[tokio::test]
async fn task_history_pages_keep_older_manual_work_and_check_the_source() {
    let (_root, core) = fixture();
    let a = core.with_accounts_for_test(|s| create(s, MailBackend::Pop3));
    let mut ids = std::collections::HashSet::new();
    for _ in 0..26 {
        ids.insert(begin(&core, &a.id));
    }
    ids.insert(apply(&core, &a.id, Enable).unwrap());
    let mut binding = core.mail_backup_scope(&a.id).unwrap().binding.unwrap();
    let mut page = core.mail_backup_runs(&binding, None).unwrap();
    assert_eq!(page.len(), 25);
    let tail = core.mail_backup_runs(&binding, Some(&page[24].id)).unwrap();
    page.extend(tail);
    assert_eq!(page.len(), 27);
    assert_eq!(page.iter().filter(|r| r.automatic).count(), 1);
    assert!(page.iter().all(|r| ids.remove(&r.id)));
    assert!(core.mail_backup_runs(&binding, Some("unknown")).is_err());
    let older = &page.last().unwrap().id;
    core.cancel_mail_backup(older).unwrap();
    assert_eq!(core.mail_backup_run(older).unwrap().state, "cancelled");
    binding.version += 1;
    assert!(core.mail_backup_runs(&binding, None).is_err());
}

#[tokio::test]
async fn pop3_rechecks_restored_bytes_before_reusing_a_damaged_copy() {
    let (_root, core, a) = samples(MailBackend::Pop3, 1).await;
    let p = preview(&core);
    core.confirm_backup_cleanup("owner", trash(&p)).unwrap();
    finish_cleanup(&core);
    begin(&core, &a.id);
    drain_backup(&core).await;
    let path = core.with_accounts_for_test(|s| {
        let hash: String = s
            .storage()
            .db
            .query_row("SELECT raw_sha256 FROM message_bodies", [], |r| r.get(0))
            .unwrap();
        s.body_blobs().root_path().join(&hash[..2]).join(hash)
    });
    let source = core.mail_backup_sources().unwrap().remove(0);
    let query = crate::BackupQuery {
        collection_id: source.collection_id,
        source_id: source.source_id,
        source_version: source.source_version,
        ..Default::default()
    };
    let page = core.mail_backup_library(query).unwrap();
    let hidden = path.with_extension("offline");
    std::fs::rename(&path, &hidden).unwrap();
    assert!(core.mail_backup_eml(&page.items[0].copy).is_err());
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM messages WHERE body_state='failed'"
        ),
        1
    );
    std::fs::rename(hidden, &path).unwrap();
    let run = begin(&core, &a.id);
    drain_backup(&core).await;
    assert_saved(&core, &run, 1, 0);
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM messages WHERE body_state='ready'"
        ),
        1
    );
    restore(&core, &latest(&core));
    assert_eq!(latest(&core).existing, 1);
    assert_eq!(core.mail_backup_sources().unwrap()[0].damaged, 0);
}

#[tokio::test]
async fn a_changed_exchange_mapping_cannot_use_held_old_bytes() {
    let root = TempDir::new().unwrap();
    let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
    let (base, graph) = spawn_mock_graph(|req, _| {
        if req.path.contains("/oauth/token") {
            return MockReply::json(
                200,
                json!({"access_token":"fresh","token_type":"Bearer","expires_in":3600}),
            );
        }
        MockReply::bytes(200, "message/rfc822", MAIL.to_vec())
    })
    .await;
    let (g, e) = core.with_accounts_for_test(|s| {
        let a = create_graph_account_expiring_at(s, &base, 1);
        let g = seed_folder(s, &a, 1, crate::mail::PROXY_GENERATION.get());
        s.graph_assign(&g, &[("current".into(), Some("v1".into()))])
            .unwrap();
        seed_messages(s, &g, &[Some(MAIL.len() as u32)]);
        let e = seed_range(s, MailBackend::Ews, 1);
        fill(s);
        (g, e)
    });
    let (sender, mut ews) = mpsc::unbounded_channel();
    core.body_manager().set_test_ews_fetcher(sender);
    for target in [&g, &e] {
        let run = apply(&core, &target.account_id, Enable).unwrap();
        apply(&core, &target.account_id, Pause);
        core.with_accounts_for_test(|s| {
            while runs::register(&mut s.storage_mut().db).unwrap() {}
            if target.account_id == g.account_id {
                s.graph_assign(target, &[("current".into(), Some("v2".into()))])
                    .unwrap();
            } else {
                s.ews_assign(target, &[("item-1".into(), Some("v2".into()))])
                    .unwrap();
            }
        });
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
            1
        );
        apply(&core, &target.account_id, Resume);
        let job = tokio::spawn({
            let core = core.clone();
            async move { drain_backup(&core).await }
        });
        if target.account_id == e.account_id {
            let (_, reply) = timeout(Duration::from_secs(6), ews.recv())
                .await
                .unwrap()
                .unwrap();
            reply.send(Ok(Some(MAIL.to_vec()))).unwrap();
        }
        job.await.unwrap();
        assert_saved(&core, &run, 1, 1);
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
            0
        );
    }
    assert!(ews.try_recv().is_err());
    assert_eq!(
        graph
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.ends_with("/$value"))
            .count(),
        1
    );
}

#[tokio::test]
async fn cached_exchange_dates_resolve_pending_policy_membership_once() {
    for backend in [MailBackend::Ews, MailBackend::Graph] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let target = core.with_accounts_for_test(|s| {
            let t = seed_range(s, backend, 2);
            fill(s);
            t
        });
        let id = &target.account_id;
        let mut enable = request(&core, id, Enable);
        enable.selection.since = Some("2020-01-01T00:00:00Z".into());
        enable.selection.time_zone = Some("UTC".into());
        core.update_mail_backup_policy(enable).unwrap();
        drain_backup(&core).await;
        assert_eq!(core.mail_backup_policy(id).unwrap().unknown_date, 2);
        let keys = ["item-1".to_owned(), "item-2".to_owned()];
        let key = Some("v1".into());
        core.with_accounts_for_test(|s| {
            for _ in 0..2 {
                let rows = keys
                    .iter()
                    .zip(["2019-12-31T23:59:59Z", "2020-01-01T00:00:00Z"])
                    .map(|(name, date)| {
                        (
                            name,
                            &key,
                            crate::storage::exchange::Observation {
                                received_at: Some(date.parse().unwrap()),
                                ..Default::default()
                            },
                        )
                    });
                if backend == MailBackend::Graph {
                    s.graph_observed(&target, rows).unwrap().unwrap();
                } else {
                    s.ews_observed(&target, rows).unwrap().unwrap();
                }
            }
        });
        let policy = core.mail_backup_policy(id).unwrap();
        assert_eq!((policy.unknown_date, policy.pending), (0, 1));
        drain_backup(&core).await;
        assert_eq!(core.mail_backup_sources().unwrap()[0].copies, 1);
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_memberships WHERE uid=2"
            ),
            1
        );
    }
}

#[tokio::test]
async fn a_held_original_supplies_the_date_even_after_eviction_or_deletion() {
    for delete in [true, false] {
        let (_root, core) = fixture();
        let raw = b"Date: Fri, 1 Jan 2021 03:00:00 +0300\r\nSubject: Ownership\r\n\r\nOriginal";
        let t = core.with_accounts_for_test(|s| {
            let t = seed_range(s, MailBackend::ImapSmtp, 1);
            let blob = s.body_blobs().put(raw).unwrap();
            fill(s);
            s.storage()
                .db
                .execute(
                    "UPDATE message_bodies SET raw_sha256=?1, raw_size=?2",
                    params![blob.sha256, blob.size as i64],
                )
                .unwrap();
            t
        });
        let run = begin(&core, &t.account_id);
        core.with_accounts_for_test(|s| {
            let db = &mut s.storage_mut().db;
            while runs::register(db).unwrap() {}
            if delete {
                db.execute("DELETE FROM messages WHERE uid=1", []).unwrap();
            }
        });
        if !delete {
            core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
        }
        drain_backup(&core).await;
        assert_saved(&core, &run, 1, 1);
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_copies WHERE time_basis='header' AND datetime(received_at)='2021-01-01 00:00:00'"
            ),
            1
        );
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM message_original_dates WHERE basis='header'"
            ),
            u32::from(!delete)
        );
    }
}

#[tokio::test]
async fn better_exchange_dates_protect_pending_and_saved_copies_from_old_cleanup() {
    for backend in [MailBackend::Ews, MailBackend::Graph] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let target = core.with_accounts_for_test(|s| {
            let t = seed_range(s, backend, 1);
            fill(s);
            t
        });
        let observe = |s: &mut AccountService, uid: u32, receipt: bool| {
            exchange_dates(
                s,
                backend,
                &target,
                uid,
                "2024-12-31T00:00:00Z",
                receipt.then_some("2025-01-02T00:00:00Z"),
            )
        };
        core.with_accounts_for_test(|s| observe(s, 1, false));
        apply(&core, &target.account_id, Enable);
        drain_backup(&core).await;
        apply(&core, &target.account_id, Pause);
        let selection = CleanupSelection {
            until: Some("2025-01-01T00:00:00Z".into()),
            time_zone: Some("UTC".into()),
            ..all()
        };
        let previous = core
            .preview_backup_cleanup("owner", selection.clone())
            .unwrap();
        assert_eq!(previous.present, 1);
        core.with_accounts_for_test(|s| {
            let mapping = [("item-2".to_owned(), Some("v1".to_owned()))];
            if backend == MailBackend::Graph {
                s.graph_assign(&target, &mapping).unwrap().unwrap();
            } else {
                s.ews_assign(&target, &mapping).unwrap().unwrap();
            }
            let mut item = header(2);
            item.sent_at = Some("2024-12-31T00:00:00.000Z".into());
            s.store_message_batch(&target, &[item], 2).unwrap();
            fill(s);
            observe(s, 2, false);
            observe(s, 1, true);
            observe(s, 2, true);
        });
        apply(&core, &target.account_id, Resume);
        drain_backup(&core).await;
        assert_eq!(core.mail_backup_sources().unwrap()[0].copies, 2);
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_copies WHERE received_at='2025-01-02T00:00:00.000Z' AND time_basis='received'"
            ),
            2,
            "{backend:?}"
        );
        assert_eq!(
            core.preview_backup_cleanup("owner", selection)
                .unwrap()
                .present,
            0
        );
        assert!(
            core.confirm_backup_cleanup(
                "owner",
                CleanupDecision {
                    adjust: true,
                    ..trash(&previous)
                }
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn clearing_the_cache_before_or_after_preparation_keeps_the_exact_link() {
    for clear_first in [true, false] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let t = core.with_accounts_for_test(|s| {
            let t = seed_range(s, MailBackend::ImapSmtp, 1);
            fill(s);
            t
        });
        let run = begin(&core, &t.account_id);
        let claim = core.with_accounts_for_test(|s| {
            let db = &mut s.storage_mut().db;
            while runs::register(db).unwrap() {}
            runs::claim(db).unwrap().unwrap()
        });
        if clear_first {
            core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
        }
        let prepared = claim
            .prepare(core.read_accounts().unwrap().storage())
            .unwrap();
        if !clear_first {
            core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
        }
        core.with_accounts_for_test(|s| claim.commit(s.storage_mut(), prepared))
            .unwrap();
        drain_backup(&core).await;
        assert_saved(&core, &run, 1, 1);
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 1);
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
            0
        );
        let next = begin(&core, &t.account_id);
        drain_backup(&core).await;
        assert_saved(&core, &next, 1, 0);
    }
}

#[tokio::test]
async fn pop3_expunge_during_registration_or_after_preparation_preserves_the_last_bytes() {
    for early in [false, true] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let (account, id) = core.with_accounts_for_test(|s| {
            let a = create(s, MailBackend::Pop3);
            let (_, id) = seed_owned(s, &a);
            s.storage()
                .db
                .execute("UPDATE folders SET role='other' WHERE role='trash'", [])
                .unwrap();
            (a, id)
        });
        let run = begin(&core, &account.id);
        core.with_accounts_for_test(|s| {
            let store = s.storage_mut();
            let claim = (!early).then(|| {
                while runs::register(&mut store.db).unwrap() {}
                let claim = runs::claim(&mut store.db).unwrap().unwrap();
                let prepared = claim.prepare(store).unwrap();
                (claim, prepared)
            });
            let now = Utc::now();
            store
                .schedule_deletion_with(std::slice::from_ref(&id), true, false, now, Delta::zero())
                .unwrap();
            while runs::register(&mut store.db).unwrap() {}
            store.execute_local_deletions(&account.id, now).unwrap();
            assert!(
                !store
                    .db
                    .query_row("SELECT EXISTS(SELECT 1 FROM message_bodies)", [], |r| r
                        .get::<_, bool>(0))
                    .unwrap()
            );
            if let Some((claim, prepared)) = claim {
                claim.commit(store, prepared).unwrap();
            }
        });
        drain_backup(&core).await;
        assert_saved(&core, &run, 1, 1);
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 0);
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
            0
        );
    }
}

fn exchange_dates(
    s: &mut AccountService,
    backend: MailBackend,
    target: &SyncTarget,
    uid: u32,
    sent: &str,
    receipt: Option<&str>,
) {
    let name = format!("item-{uid}");
    let key = Some("v1".to_owned());
    let rows = std::iter::once((
        &name,
        &key,
        crate::storage::exchange::Observation {
            sent_at: Some(sent.parse().unwrap()),
            received_at: receipt.map(|r| r.parse().unwrap()),
            ..Default::default()
        },
    ));
    if backend == MailBackend::Graph {
        s.graph_observed(target, rows).unwrap().unwrap();
    } else {
        s.ews_observed(target, rows).unwrap().unwrap();
    }
}

#[tokio::test]
async fn an_earlier_exchange_receipt_disarms_old_failed_and_inflight_work() {
    for backend in [MailBackend::Ews, MailBackend::Graph] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let t = core.with_accounts_for_test(|s| {
            let t = seed_range(s, backend, 2);
            fill(s);
            for uid in [1, 2] {
                exchange_dates(s, backend, &t, uid, "2025-01-02T00:00:00Z", None);
            }
            t
        });
        let mut enable = request(&core, &t.account_id, Enable);
        enable.selection.since = Some("2025-01-01T00:00:00Z".into());
        enable.selection.time_zone = Some("UTC".into());
        let run = core.update_mail_backup_policy(enable).unwrap().unwrap();
        core.with_accounts_for_test(|s| {
            let db = &mut s.storage_mut().db;
            while runs::register(db).unwrap() {}
            runs::claim(db)
                .unwrap()
                .unwrap()
                .settle(db, "failed", Some("protocol"), None)
                .unwrap();
            let stale = runs::claim(db).unwrap().unwrap();
            let prepared = stale.prepare(s.storage()).unwrap();
            for uid in [1, 2] {
                exchange_dates(
                    s,
                    backend,
                    &t,
                    uid,
                    "2025-01-02T00:00:00Z",
                    Some("2024-12-31T23:59:59Z"),
                );
            }
            assert!(stale.commit(s.storage_mut(), prepared).is_err());
        });
        drain_backup(&core).await;
        assert!(core.retry_mail_backup(&run).is_err());
        assert_eq!(core.mail_backup_run(&run).unwrap().stopped, 2);
        assert_eq!(core.mail_backup_sources().unwrap()[0].copies, 0);
    }
}

#[tokio::test]
async fn restored_exchange_copy_adopts_verified_receipt_before_date_cleanup() {
    for backend in [MailBackend::Ews, MailBackend::Graph] {
        let (_dir, core, t) = super::expiry::aged(backend, 1).await;
        core.with_accounts_for_test(|s| {
            exchange_dates(
                s,
                backend,
                &t,
                1,
                "2024-12-31T00:00:00Z",
                Some("2025-01-02T00:00:00Z"),
            )
        });
        restore(&core, &latest(&core));
        assert_eq!(latest(&core).restored, 1);
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_copies WHERE received_at='2025-01-02T00:00:00.000Z' AND time_basis='received'"
            ),
            1
        );
    }
}

#[tokio::test]
async fn revalidated_exchange_version_refreshes_dates_on_identical_bytes() {
    for backend in [MailBackend::Ews, MailBackend::Graph] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let t = core.with_accounts_for_test(|s| {
            let t = seed_range(s, backend, 1);
            fill(s);
            exchange_dates(s, backend, &t, 1, "2024-12-31T00:00:00Z", None);
            t
        });
        let run = begin(&core, &t.account_id);
        drain_backup(&core).await;
        assert_saved(&core, &run, 1, 1);
        let selection = CleanupSelection {
            until: Some("2025-01-01T00:00:00Z".into()),
            time_zone: Some("UTC".into()),
            ..all()
        };
        let p = core
            .preview_backup_cleanup("owner", selection.clone())
            .unwrap();
        assert_eq!(p.present, 1);
        refresh_exchange(&core, backend, &t, MAIL);
        let repeat = begin(&core, &t.account_id);
        drain_backup(&core).await;
        assert_saved(&core, &repeat, 1, 0);
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_copies WHERE received_at='2025-01-02T00:00:00.000Z' AND time_basis='received'"
            ),
            1
        );
        assert_eq!(
            core.preview_backup_cleanup("owner", selection)
                .unwrap()
                .present,
            0
        );
        assert!(core.confirm_backup_cleanup("owner", trash(&p)).is_err());
    }
}

pub(super) fn content_id(s: &mut AccountService, t: &SyncTarget, revision: u32, uid: u32) {
    use crate::mail::compatibility::{IdentityCapability, ProviderIdentity};
    let db = s.storage_mut();
    let page = db
        .identity_page(t, i64::MAX, IdentityCapability::EmailId)
        .unwrap();
    assert!(page.positions.contains_key(&uid));
    assert!(
        db.save_provider_ids(
            t,
            revision,
            &page.positions,
            &[(uid, ProviderIdentity::EmailId("sharedContent".into()))]
        )
        .unwrap()
    );
}

#[derive(Clone, Copy)]
enum Landing {
    Original,
    Moved,
    FirstBodyAfterMove,
    AlreadySavedAtDestination,
    CachedBeforeReceipt,
    DifferentBeforeReceipt,
}

async fn check_held_emailid(same: bool, prepare_first: bool, landing: Landing) {
    let move_first = !matches!(landing, Landing::Original);
    let late_body = matches!(landing, Landing::FirstBodyAfterMove);
    let root = TempDir::new().unwrap();
    let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
    let (mut t, label, account) =
        core.with_accounts_for_test(|s| super::expiry::pair_at(s, same, "imap.example.com"));
    let arrived = matches!(landing, Landing::CachedBeforeReceipt);
    let changed = matches!(landing, Landing::DifferentBeforeReceipt);
    if late_body || arrived {
        core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
    }
    let mut req = selection(&core, &t.account_id);
    req.folder_ids = vec![t.folder_id.clone()];
    let run = core
        .start_mail_backup(&Uuid::new_v4().to_string(), req)
        .unwrap();
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
    });
    if changed {
        core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
    }
    let (claim, prepared, held) = core.with_accounts_for_test(|s| {
        if move_first {
            let to = self::label(s, &t, "Moved");
            let id: String = s
                .storage()
                .db
                .query_row("SELECT id FROM messages WHERE uid=1", [], |r| r.get(0))
                .unwrap();
            let cache = |s: &mut AccountService, key: &str| {
                let m = s.body_identity(key).unwrap();
                let raw = if changed {
                    b"Subject: replacement\r\n\r\nY"
                } else {
                    MAIL
                };
                let blob = s.body_blobs().put(raw).unwrap();
                let doc = crate::mail::render::render_stored(raw, key, false).unwrap();
                assert!(s.body_begin(&m).unwrap());
                assert!(s.body_commit(&m, &blob, &doc).unwrap());
            };
            t.folder_id = to;
            if arrived || changed {
                s.store_message_batch(&t, &[header(51)], 51)
                    .unwrap()
                    .unwrap();
                let other: String = s
                    .storage()
                    .db
                    .query_row("SELECT id FROM messages WHERE uid=51", [], |r| r.get(0))
                    .unwrap();
                cache(s, &other);
            }
            move_and_confirm(s, &account, &id, &t.folder_id);
            if late_body {
                cache(s, &id);
            }
        }
        let db = &mut s.storage_mut().db;
        let claim = runs::claim(db).unwrap().unwrap();
        let held: String = db
            .query_row(
                "SELECT raw_sha256 FROM mail_backup_blob_holds WHERE owner_kind='item'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let prepared = prepare_first.then(|| claim.prepare(s.storage()).unwrap());
        (claim, prepared, held)
    });
    if matches!(landing, Landing::AlreadySavedAtDestination) {
        // Another run may already have recorded the landing, without
        // knowing the original location frozen by this manual request.
        let at_destination = core.with_accounts_for_test(|s| claim.prepare(s.storage()).unwrap());
        assert!(save_prepared(&core, &at_destination).unwrap().complete);
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_memberships WHERE folder_path='INBOX'"
            ),
            0
        );
    }
    core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
    assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 1);
    core.with_accounts_for_test(|s| {
        if !changed {
            content_id(s, &t, account.revision, if move_first { 51 } else { 1 });
            content_id(s, &label, account.revision, 2);
        }
        let prepared = prepared.unwrap_or_else(|| claim.prepare(s.storage()).unwrap());
        claim.commit(s.storage_mut(), prepared).unwrap();
        let saved: String = s
            .storage()
            .db
            .query_row("SELECT raw_sha256 FROM mail_backup_copies", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(held, saved);
    });
    drain_backup(&core).await;
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_copies WHERE object_key IS NOT NULL"
        ),
        0
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_links"),
        u32::from(same)
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_copies WHERE conflict_key IS NOT NULL"
        ),
        u32::from(!same)
    );
    assert_eq!(core.mail_backup_run(&run).unwrap().saved, u64::from(same));
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_memberships WHERE folder_path='INBOX' AND uid=1"
        ),
        1
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_memberships WHERE folder_path='Moved' AND uid=51"
        ),
        u32::from(move_first)
    );
    let mut req = selection(&core, &t.account_id);
    req.folder_ids = vec![label.folder_id];
    let other = core
        .start_mail_backup(&Uuid::new_v4().to_string(), req)
        .unwrap();
    drain_backup(&core).await;
    assert_saved(&core, &other, 1, 1);
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 2);
    assert_eq!(
        count(
            &core,
            "SELECT count(DISTINCT raw_sha256) FROM mail_backup_copies"
        ),
        if same { 1 } else { 2 }
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
}

#[tokio::test]
async fn an_emailid_never_substitutes_another_delivery_for_held_bytes() {
    for same in [false, true] {
        for early in [false, true] {
            check_held_emailid(same, early, Landing::Original).await;
        }
    }
}

#[tokio::test]
async fn held_bytes_follow_a_confirmed_move_before_emailid_repair() {
    for same in [false, true] {
        for early in [false, true] {
            check_held_emailid(same, early, Landing::Moved).await;
        }
    }
}

#[tokio::test]
async fn a_first_body_observed_after_landing_is_held_at_the_new_position() {
    for same in [false, true] {
        for early in [false, true] {
            check_held_emailid(same, early, Landing::FirstBodyAfterMove).await;
        }
    }
}

#[tokio::test]
async fn a_matching_copy_saved_at_the_landing_keeps_the_frozen_path_even_on_conflict() {
    for same in [false, true] {
        check_held_emailid(same, false, Landing::AlreadySavedAtDestination).await;
    }
}

#[tokio::test]
async fn an_already_cached_destination_supplies_the_original_when_absorbed() {
    for same in [false, true] {
        for early in [false, true] {
            check_held_emailid(same, early, Landing::CachedBeforeReceipt).await;
        }
    }
}

#[tokio::test]
async fn absorbing_different_bytes_does_not_recognize_old_bytes_as_current() {
    check_held_emailid(false, false, Landing::DifferentBeforeReceipt).await;
}

#[tokio::test]
async fn a_verified_return_resumes_the_accepted_backup_at_the_original_uid() {
    use crate::storage::moves::checks::Observation;
    for during in [false, true] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let (t, other, _) =
            core.with_accounts_for_test(|s| super::expiry::pair_at(s, false, "imap.example.com"));
        core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
        let mut req = selection(&core, &t.account_id);
        req.folder_ids = vec![t.folder_id.clone()];
        let run = core
            .start_mail_backup(&Uuid::new_v4().to_string(), req)
            .unwrap();
        core.with_accounts_for_test(|s| {
            let id: String = s
                .storage()
                .db
                .query_row("SELECT id FROM messages WHERE uid=1", [], |r| r.get(0))
                .unwrap();
            if !during {
                while runs::register(&mut s.storage_mut().db).unwrap() {}
            }
            let now = Utc::now();
            s.schedule_move(
                std::slice::from_ref(&id),
                &other.folder_id,
                MoveMode::All,
                now,
                Delta::seconds(5),
            )
            .unwrap();
            let (rows, _, _) = s
                .claim_due_moves(&t.account_id, now + Delta::seconds(6))
                .unwrap();
            let db = s.storage_mut();
            assert_eq!(
                db.settle_move(
                    &rows[0],
                    Decision::Verify {
                        reason: "unknown",
                        pending: true,
                        source_gone: false
                    }
                )
                .unwrap(),
                Outcome::Pending
            );
            while runs::register(&mut db.db).unwrap() {}
            let stale = runs::claim(&mut db.db).unwrap().unwrap();
            assert!(stale.wait_for_position(&db.db).unwrap());
            let check = db
                .move_checks(&t.account_id, &t.mailbox_source_id, "")
                .unwrap()
                .pop()
                .unwrap();
            assert_eq!(
                db.finish_move_check(&check, Observation::SourceUsable)
                    .unwrap(),
                Outcome::Returned
            );
            assert!(!stale.valid(&db.db).unwrap());
            let claim = runs::claim(&mut db.db).unwrap().unwrap();
            let identity = s.body_identity(&id).unwrap();
            assert_eq!(claim.position, identity.position_version);
            let blob = s.body_blobs().put(MAIL).unwrap();
            let doc = crate::mail::render::render_stored(MAIL, &id, false).unwrap();
            assert!(s.body_begin(&identity).unwrap());
            assert!(s.body_commit(&identity, &blob, &doc).unwrap());
            let prepared = claim.prepare(s.storage()).unwrap();
            claim.commit(s.storage_mut(), prepared).unwrap();
        });
        assert_saved(&core, &run, 1, 1);
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 1);
    }
}

async fn absorb_uncached_deliveries(saved_source: Option<bool>, same: bool) {
    let root = TempDir::new().unwrap();
    let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
    let (source, dest, account) =
        core.with_accounts_for_test(|s| super::expiry::pair_at(s, same, "imap.example.com"));
    let start = |folders| {
        let mut req = selection(&core, &account.id);
        req.folder_ids = folders;
        core.start_mail_backup(&Uuid::new_v4().to_string(), req)
            .unwrap()
    };
    // The destination must qualify for cleanup with matching evidence.
    core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .execute(
                "UPDATE folders SET role='archive' WHERE id=?1",
                [&dest.folder_id],
            )
            .unwrap();
    });
    let (a, b) = (source.folder_id.clone(), dest.folder_id.clone());
    let run = if let Some(source_first) = saved_source {
        let (saved, held) = if source_first { (a, b) } else { (b, a) };
        let previous = start(vec![saved]);
        drain_backup(&core).await;
        assert_saved(&core, &previous, 1, 1);
        start(vec![held])
    } else {
        start(vec![a, b])
    };
    core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
    });
    for folder in [&source.folder_id, &dest.folder_id] {
        core.clear_folder_offline_cache(folder).await.unwrap();
    }
    assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 0);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
        if saved_source.is_some() { 1 } else { 2 }
    );
    core.with_accounts_for_test(|s| {
        let id: String = s
            .storage()
            .db
            .query_row("SELECT id FROM messages WHERE uid=1", [], |r| r.get(0))
            .unwrap();
        move_to_uid(s, &account, &id, &dest.folder_id, 2);
    });
    drain_backup(&core).await;
    let result = core.mail_backup_run(&run).unwrap();
    assert_eq!(result.saved, if same { result.registered } else { 0 });
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_links"),
        u32::from(same)
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(*) FROM mail_backup_copies WHERE conflict_key IS NOT NULL"
        ),
        if same { 0 } else { 2 }
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_copies"),
        if same { 1 } else { 2 }
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(DISTINCT raw_sha256) FROM mail_backup_copies"
        ),
        if same { 1 } else { 2 }
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
    let cleanup = preview(&core);
    assert_eq!(
        (cleanup.present, cleanup.unknown),
        if same { (1, 0) } else { (0, 2) }
    );
}

#[tokio::test]
async fn a_saved_destination_cannot_override_a_held_source_after_both_evictions() {
    for same in [false, true] {
        absorb_uncached_deliveries(Some(false), same).await;
    }
}

#[tokio::test]
async fn a_saved_source_cannot_discard_a_held_destination_after_both_evictions() {
    for same in [false, true] {
        absorb_uncached_deliveries(Some(true), same).await;
    }
}

#[tokio::test]
async fn both_holds_remain_protected_when_a_synced_target_is_absorbed() {
    for same in [false, true] {
        absorb_uncached_deliveries(None, same).await;
    }
}

async fn replace_original_while_preparing(own_arrives_late: bool, evict_again: bool, queued: bool) {
    let root = TempDir::new().unwrap();
    let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
    let (t, other, a) =
        core.with_accounts_for_test(|s| super::expiry::pair_at(s, false, "imap.example.com"));
    if own_arrives_late {
        core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
        core.with_accounts_for_test(|s| {
            content_id(s, &t, a.revision, 1);
            content_id(s, &other, a.revision, 2);
        });
    }
    let mut req = selection(&core, &t.account_id);
    req.folder_ids = vec![t.folder_id.clone()];
    let run = core
        .start_mail_backup(&Uuid::new_v4().to_string(), req)
        .unwrap();
    let work = core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        if queued {
            return None;
        }
        let claim = runs::claim(db).unwrap().unwrap();
        let prepared = claim.prepare(s.storage()).unwrap();
        Some((claim, prepared))
    });
    if !own_arrives_late {
        core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
    }
    let held = core.with_accounts_for_test(|s| {
        let id: String = s
            .storage()
            .db
            .query_row("SELECT id FROM messages WHERE uid=1", [], |r| r.get(0))
            .unwrap();
        let m = s.body_identity(&id).unwrap();
        let raw: &[u8] = if own_arrives_late {
            MAIL
        } else {
            b"Subject: New bytes\r\n\r\nReplacement"
        };
        let blob = s.body_blobs().put(raw).unwrap();
        let doc = crate::mail::render::render_stored(raw, &id, false).unwrap();
        assert!(s.body_begin(&m).unwrap());
        assert!(s.body_commit(&m, &blob, &doc).unwrap());
        s.storage()
            .db
            .query_row(
                "SELECT raw_sha256 FROM mail_backup_blob_holds WHERE owner_kind='item'",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
    });
    if own_arrives_late || evict_again {
        core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
    }
    if let Some((claim, prepared)) = work {
        core.with_accounts_for_test(|s| claim.commit(s.storage_mut(), prepared))
            .unwrap();
    }
    if own_arrives_late {
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
            1
        );
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 0);
    }
    drain_backup(&core).await;
    let saved = core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .query_row("SELECT raw_sha256 FROM mail_backup_copies", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
    });
    assert_eq!(held, saved);
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 0);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
    assert_eq!(preview(&core).unknown, 1);
    assert_eq!(core.mail_backup_run(&run).unwrap().failed, 1);
}

#[tokio::test]
async fn a_new_hold_invalidates_a_prepared_loan_without_losing_the_new_original() {
    replace_original_while_preparing(true, false, false).await;
}

#[tokio::test]
async fn a_changed_uid_cannot_discard_an_already_held_original() {
    replace_original_while_preparing(false, false, false).await;
}

#[tokio::test]
async fn a_refetch_dispute_survives_a_second_eviction_before_claim_or_commit() {
    for queued in [false, true] {
        replace_original_while_preparing(false, true, queued).await;
    }
}

fn refresh_exchange(core: &MailxCore, backend: MailBackend, t: &SyncTarget, raw: &[u8]) {
    core.with_accounts_for_test(|s| {
        let key = Some("v2".to_owned());
        let name = "item-1".to_owned();
        let rows = std::iter::once((
            &name,
            &key,
            crate::storage::exchange::Observation {
                received_at: Some("2025-01-02T00:00:00Z".parse().unwrap()),
                ..Default::default()
            },
        ));
        if backend == MailBackend::Graph {
            s.graph_observed(t, rows).unwrap().unwrap();
        } else {
            s.ews_observed(t, rows).unwrap().unwrap();
        }
        let id: String = s
            .storage()
            .db
            .query_row("SELECT id FROM messages WHERE uid=1", [], |r| r.get(0))
            .unwrap();
        let identity = s.body_identity(&id).unwrap();
        let blob = s.body_blobs().put(raw).unwrap();
        let doc = crate::mail::render::render_stored(raw, &id, false).unwrap();
        assert!(s.body_begin(&identity).unwrap());
        assert!(s.body_commit(&identity, &blob, &doc).unwrap());
    });
}

#[tokio::test]
async fn fix1_restore_after_exchange_refill_uses_verified_delivery() {
    for backend in [MailBackend::Ews, MailBackend::Graph] {
        for same in [true, false] {
            let (_dir, core, t) = super::expiry::aged(backend, 1).await;
            refresh_exchange(
                &core,
                backend,
                &t,
                if same {
                    MAIL
                } else {
                    b"Subject: Other\r\n\r\nchanged"
                },
            );
            let repeat = begin(&core, &t.account_id);
            drain_backup(&core).await;
            assert_saved(&core, &repeat, 1, 1);
            restore(&core, &latest(&core));
            let b = latest(&core);
            assert_eq!(
                (b.existing, b.conflicts, b.restored),
                if same { (1, 0, 0) } else { (0, 1, 0) }
            );
            assert_eq!(
                count(
                    &core,
                    "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NULL"
                ),
                1
            );
            assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 1);
            assert_eq!(
                count(&core, "SELECT count(*) FROM mail_backup_deliveries"),
                if same { 2 } else { 1 }
            );
        }
    }
}
