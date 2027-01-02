use super::*;
use crate::storage::moves::checks::Observation;

const RAW: &[u8] = b"Subject: Old\r\n\r\nfixed bytes";

fn pin(f: &mut Fixture, message: &str) {
    let identity = f.service.body_identity(message).unwrap();
    let blob = f.service.body_blobs().put(RAW).unwrap();
    let rendered = crate::mail::render::render_stored(RAW, message, false).unwrap();
    assert!(f.service.body_begin(&identity).unwrap());
    assert!(f.service.body_commit(&identity, &blob, &rendered).unwrap());
    assert!(f.service.offline_mark_pinned(message).unwrap());
}

pub(super) fn reopen(f: Fixture) -> Fixture {
    let Fixture {
        service,
        db,
        inbox,
        work,
        drafts,
        _directory,
    } = f;
    drop(service);
    let service =
        AccountService::open(_directory.path(), Arc::new(MemorySecrets::default())).unwrap();
    Fixture {
        service,
        db,
        inbox,
        work,
        drafts,
        _directory,
    }
}

fn assign(f: &mut Fixture, graph: bool, key: Option<&str>) -> u32 {
    let pairs = [("item".to_string(), key.map(str::to_owned))];
    if graph {
        f.service.graph_assign(&f.inbox, &pairs).unwrap().unwrap()[0].uid
    } else {
        f.service.ews_assign(&f.inbox, &pairs).unwrap().unwrap()[0].uid
    }
}

fn assign_observed(f: &mut Fixture, graph: bool, key: Option<&str>, subject: &str) -> u32 {
    let id = "item".to_string();
    let key = key.map(str::to_owned);
    let obs = crate::storage::exchange::Observation {
        subject: Some(subject),
        ..Default::default()
    };
    let items = [(&id, &key, obs)];
    if graph {
        f.service
            .graph_observed(&f.inbox, items.into_iter())
            .unwrap()
            .unwrap()[0]
            .uid
    } else {
        f.service
            .ews_observed(&f.inbox, items.into_iter())
            .unwrap()
            .unwrap()[0]
            .uid
    }
}

fn exchange(graph: bool) -> (Fixture, String) {
    let mut f = setup();
    f.inbox.uid_validity = 1;
    f.service.ensure_generation(&f.inbox, "2026-09-18").unwrap();
    let uid = assign(&mut f, graph, Some("K1"));
    f.service
        .store_message_batch(&f.inbox, &[record(uid, false)], uid)
        .unwrap();
    let message = id(&f, &f.inbox, uid);
    pin(&mut f, &message);
    (f, message)
}

fn body(f: &Fixture, message: &str) -> (String, i64, bool, String) {
    f.db.query_row("SELECT body_state,coalesce(content_version,0),id IN (SELECT message_id FROM message_content_pending),body_retention
        FROM messages LEFT JOIN message_versions ON messages.id=message_versions.message_id WHERE id=?1", [message],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
}

#[test]
fn exchange_version_change_during_isolation_survives_replay() {
    for graph in [true, false] {
        for isolated in [false, true] {
            let (mut f, message) = exchange(graph);
            if isolated {
                enter_recovery(&mut f, &message);
            }
            let uid = assign(&mut f, graph, Some("K2"));
            if !isolated {
                assert_eq!(
                    body(&f, &message),
                    ("ready".into(), 0, false, "pinned".into())
                );
                assign_observed(&mut f, graph, Some("K2"), "Updated");
            } else {
                f.service
                    .store_message_batch(&f.inbox, &[record(uid, false)], uid)
                    .unwrap();
                f = reopen(f);
                let check = checks(&f).pop().unwrap();
                assert_eq!(check.source_item.as_deref(), Some("item"));
                assert_eq!(
                    f.service
                        .storage_mut()
                        .finish_move_check(&check, Observation::SourceVersion(Some("K2".into())))
                        .unwrap(),
                    Outcome::Returned
                );
            }
            assert_eq!(assign(&mut f, graph, Some("K2")), uid);
            assert_eq!(
                body(&f, &message),
                ("missing".into(), 1, true, "pinned".into())
            );
            assert_eq!(
                f.db.query_row(
                    "SELECT raw_size FROM message_bodies WHERE message_id=?",
                    [&message],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                RAW.len() as i64
            );
        }
    }
}

fn observe(f: &mut Fixture, key: Option<&str>) -> Outcome {
    let check = checks(f).pop().unwrap();
    f.service
        .storage_mut()
        .finish_move_check(&check, Observation::SourceVersion(key.map(str::to_owned)))
        .unwrap()
}

#[test]
fn name_backfill_skips_isolated_mail_and_repairs_it_on_return() {
    let (mut f, message) = exchange(true);
    let ordinary = id(&f, &f.work, 50);
    let encoded = "Example=?UTF-8?B?5a6i5pyN?=";
    f.db.execute(
        "UPDATE messages SET from_name=?1 WHERE id IN (?2, ?3)",
        params![encoded, message, ordinary],
    )
    .unwrap();
    enter_recovery(&mut f, &message);
    let name = |f: &Fixture, id: &str| {
        f.db.query_row("SELECT from_name FROM messages WHERE id=?1", [id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap()
    };
    while !f.service.category_backfill_step().unwrap().finished {}
    assert_eq!(name(&f, &ordinary), "Example客服");
    assert_eq!(name(&f, &message), encoded);
    assert_eq!(
        f.service.get_email(&message).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(observe(&mut f, Some("K1")), Outcome::Returned);
    assert_eq!(name(&f, &message), "Example客服");
}

#[test]
fn exchange_requires_positive_unbroken_version_evidence() {
    for graph in [true, false] {
        for (observed, legacy) in [
            (Some("K1"), false),
            (None, false),
            (Some("K1"), true),
            (Some("K2"), false),
        ] {
            let (mut f, message) = exchange(graph);
            enter_recovery(&mut f, &message);
            if legacy {
                f.db.execute("DELETE FROM move_content_evidence", [])
                    .unwrap();
            }
            assert_eq!(observe(&mut f, observed), Outcome::Returned);
            let unchanged = observed == Some("K1") && !legacy;
            assign(&mut f, graph, observed);
            assert_eq!(body(&f, &message).2, !unchanged);
            assert_eq!(body(&f, &message).1, i64::from(!unchanged));
            assert_eq!(
                f.db.query_row("SELECT count(*) FROM move_content_evidence", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
    }
}

#[test]
fn exchange_late_observation_cannot_restore_a_replaced_mapping() {
    for graph in [true, false] {
        let (mut f, message) = exchange(graph);
        enter_recovery(&mut f, &message);
        let old = checks(&f).pop().unwrap();
        assign(&mut f, graph, Some("K2"));
        assign(&mut f, graph, Some("K1"));
        assert_eq!(
            f.service
                .storage_mut()
                .finish_move_check(&old, Observation::SourceVersion(Some("K1".into())))
                .unwrap(),
            Outcome::Stale
        );
        assert_eq!(observe(&mut f, Some("K1")), Outcome::Returned);
        assert!(body(&f, &message).2);
        let (mut f, message) = exchange(graph);
        enter_recovery(&mut f, &message);
        f.db.execute(
            if graph {
                "UPDATE graph_items SET item_id='other'"
            } else {
                "UPDATE ews_items SET item_id='other'"
            },
            [],
        )
        .unwrap();
        assert_eq!(observe(&mut f, Some("K1")), Outcome::Unresolved);
        assert!(f.service.body_identity(&message).is_err());
    }
}

#[test]
fn saved_copy_cannot_authorize_deletion_after_version_or_position_changes() {
    for graph in [true, false] {
        for isolated in [false, true] {
            let (mut f, message) = exchange(graph);
            let identity = f.service.body_identity(&message).unwrap();
            let source = f
                .service
                .storage()
                .prepare_local_source(identity.clone())
                .unwrap();
            let saved = f
                .service
                .storage_mut()
                .create_local_folder("Saved", None)
                .unwrap();
            let copies = f
                .service
                .storage_mut()
                .commit_local_copies(&saved.id, std::slice::from_ref(&source), false, || false)
                .unwrap();
            source
                .verify_copy(f.service.storage(), &saved.id, &copies.ids[0])
                .unwrap();
            if isolated {
                enter_recovery(&mut f, &message);
                assign(&mut f, graph, Some("K2"));
                assert_eq!(observe(&mut f, Some("K2")), Outcome::Returned);
            } else {
                assign(&mut f, graph, Some("K2"));
                assert!(f.service.body_current(&identity).unwrap());
                assign_observed(&mut f, graph, Some("K2"), "Updated");
            }
            assert!(!f.service.body_current(&identity).unwrap());
            assert!(f.service.export_message_blob(&message).is_err());
            let current = f.service.body_identity(&message).unwrap();
            assert!(f.service.storage().prepare_local_source(current).is_err());
            let rejected = f.service.storage_mut().schedule_checked_deletion(
                std::slice::from_ref(&message),
                false,
                false,
                false,
                (Utc::now(), Duration::seconds(5)),
                Some(crate::storage::local::SavedCopies {
                    sources: std::slice::from_ref(&source),
                    copies: &copies.ids,
                    target: &saved.id,
                    cancelled: &|| false,
                }),
            );
            assert!(rejected.is_err());
            assert_eq!(
                f.db.query_row("SELECT count(*) FROM message_deletions", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
            let export = f.service.export_message_blob(&copies.ids[0]).unwrap();
            assert_eq!(f.service.read_export_blob(&export).unwrap(), RAW);
            let current = f.service.body_identity(&message).unwrap();
            let bytes = b"Subject: Updated\r\n\r\nnew bytes";
            let blob = f.service.body_blobs().put(bytes).unwrap();
            let rendered = crate::mail::render::render_stored(bytes, &message, false).unwrap();
            assert!(f.service.body_begin(&current).unwrap());
            assert!(!f.service.body_commit(&identity, &blob, &rendered).unwrap());
            assert!(f.service.body_commit(&current, &blob, &rendered).unwrap());
            assert!(!body(&f, &message).2);
            let export = f.service.export_message_blob(&message).unwrap();
            assert_eq!(f.service.read_export_blob(&export).unwrap(), bytes);
            let export = f.service.export_message_blob(&copies.ids[0]).unwrap();
            assert_eq!(f.service.read_export_blob(&export).unwrap(), RAW);
        }
    }
}

#[test]
fn isolated_download_cannot_block_manual_confirmation() {
    let mut f = setup();
    let message = id(&f, &f.inbox, 1);
    let target = f.work.folder_id.clone();
    let identity = f.service.body_identity(&message).unwrap();
    assert!(f.service.body_begin(&identity).unwrap());
    schedule(&mut f, std::slice::from_ref(&message), &target);
    let row = confirmed_row(&mut f, 51);
    let mut item = record(1, false);
    item.uid = 51;
    f.service.store_message_batch(&f.work, &[item], 51).unwrap();
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Unresolved
    );
    assert!(!f.service.body_reset(&identity).unwrap());
    if checks(&f).is_empty() {
        let key = recovery_key(&f, &message);
        assert!(f.service.storage_mut().request_move_check(&key).unwrap());
    }
    let check = checks(&f).pop().unwrap();
    assert!(matches!(
        f.service
            .storage_mut()
            .finish_move_check(
                &check,
                Observation::SourceAbsent {
                    target_verified: true
                }
            )
            .unwrap(),
        Outcome::Confirmed(_)
    ));
    let fresh = f.service.body_identity(&message).unwrap();
    assert!(f.service.body_begin(&fresh).unwrap());
    assert!(!f.service.body_reset(&identity).unwrap());
    assert!(f.service.body_reset(&fresh).unwrap());
}

#[test]
fn legacy_pinned_rebuild_does_not_revive_exchange_content_changed_during_isolation() {
    for graph in [true, false] {
        let (mut f, message) = exchange(graph);
        // Pre-0091 rebuilds have no body_inflight entry. The move is new and
        // reaches isolation before deferred maintenance can inspect the file.
        f.db.execute(
            "UPDATE messages SET body_state='fetching' WHERE id=?1",
            [&message],
        )
        .unwrap();
        enter_recovery(&mut f, &message);
        assert_eq!(body(&f, &message).0, "fetching");
        let sweep = f
            .service
            .storage()
            .prepare_legacy_body_sweep()
            .unwrap()
            .unwrap();
        let verified = sweep.verify().unwrap();
        assign(&mut f, graph, Some("K2"));
        assign(&mut f, graph, Some("K1"));
        f.service
            .storage_mut()
            .finish_legacy_body_sweep(verified)
            .unwrap();
        assert_eq!(body(&f, &message).0, "fetching");
        assert!(
            f.service
                .storage_mut()
                .sweep_legacy_fetching_bodies()
                .unwrap()
        );
        assert_eq!(body(&f, &message).0, "missing");
        assert!(
            f.service
                .storage()
                .verified_move_original(&recovery_key(&f, &message))
                .is_err()
        );
        assert_eq!(observe(&mut f, Some("K1")), Outcome::Returned);
        assert_eq!(
            body(&f, &message),
            ("missing".into(), 1, true, "pinned".into())
        );
    }
}

#[test]
fn isolated_rebuild_keeps_the_verified_pinned_original_across_restart() {
    let mut f = setup();
    let message = id(&f, &f.inbox, 1);
    pin(&mut f, &message);
    let identity = f.service.body_identity(&message).unwrap();
    f.db.execute(
        "UPDATE message_bodies SET sanitizer_version=1 WHERE message_id=?",
        [&message],
    )
    .unwrap();
    assert!(f.service.body_rebuild(&identity).unwrap());
    enter_recovery(&mut f, &message);
    for restart in [false, true] {
        if restart {
            f = reopen(f);
        }
        let key = recovery_key(&f, &message);
        let (_, bytes) = f.service.storage().verified_move_original(&key).unwrap();
        assert_eq!(bytes, RAW);
        assert!(f.service.body_identity(&message).is_err());
    }
}

#[test]
fn direct_landing_detaches_a_rebuild_and_preserves_the_original() {
    let mut f = setup();
    let message = id(&f, &f.inbox, 1);
    pin(&mut f, &message);
    let before = f.service.body_identity(&message).unwrap();
    f.db.execute(
        "UPDATE message_bodies SET sanitizer_version=1 WHERE message_id=?",
        [&message],
    )
    .unwrap();
    assert!(f.service.body_rebuild(&before).unwrap());
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&message), &target);
    let row = confirmed_row(&mut f, 51);
    assert!(matches!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Confirmed(_)
    ));
    assert!(!f.service.body_reset(&before).unwrap());
    let state = body(&f, &message);
    let active =
        f.db.query_row(
            "SELECT count(*) FROM body_inflight WHERE message_id=?1",
            [&message],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    let current = f.service.body_identity(&message).unwrap();
    let cache = f.service.body_cache(&current).unwrap().is_some();
    let export = f.service.export_message_blob(&message).is_ok();
    let ready = f.service.offline_estimate(&target).unwrap().ready;
    f = reopen(f);
    let reopened = f.service.export_message_blob(&message).is_ok();
    assert_eq!(state.0, "ready");
    assert_eq!(active, 0);
    assert_eq!(ready, 1);
    assert!(cache && export && reopened);
}

fn saved_delete(graph: bool) -> (Fixture, String, String, String) {
    let (mut f, message) = exchange(graph);
    f.db.execute(
        "UPDATE accounts SET protocol_kind=?1 WHERE id=?2",
        params![if graph { "graph" } else { "ews" }, f.inbox.account_id],
    )
    .unwrap();
    f.db.execute(
        "UPDATE folders SET role='trash' WHERE id=?1",
        [&f.work.folder_id],
    )
    .unwrap();
    let identity = f.service.body_identity(&message).unwrap();
    let source = f
        .service
        .storage()
        .prepare_local_source(identity.clone())
        .unwrap();
    let saved = f
        .service
        .storage_mut()
        .create_local_folder("Saved", None)
        .unwrap();
    let copies = f
        .service
        .storage_mut()
        .commit_local_copies(&saved.id, std::slice::from_ref(&source), false, || false)
        .unwrap();
    source
        .verify_copy(f.service.storage(), &saved.id, &copies.ids[0])
        .unwrap();
    let scheduled = f.service.storage_mut().schedule_checked_deletion(
        std::slice::from_ref(&message),
        false,
        false,
        false,
        (Utc::now(), Duration::seconds(5)),
        Some(crate::storage::local::SavedCopies {
            sources: std::slice::from_ref(&source),
            copies: &copies.ids,
            target: &saved.id,
            cancelled: &|| false,
        }),
    );
    (
        f,
        message,
        copies.ids[0].clone(),
        scheduled.unwrap().batch_id,
    )
}

#[test]
fn saved_copy_delete_checks_content_after_the_undo_window() {
    for graph in [true, false] {
        for scenario in [
            "changed",
            "replayed",
            "valid",
            "missing copy",
            "position",
            "lost trash",
            "undo",
            "claimed",
        ] {
            let (mut f, message, copy, batch) = saved_delete(graph);
            let due = Utc::now() + Duration::seconds(6);
            if scenario == "undo" {
                f.service.storage_mut().cancel_deletion(&batch).unwrap();
            }
            if scenario == "position" {
                f.db.execute("INSERT INTO message_versions VALUES(?1,1,0) ON CONFLICT DO UPDATE SET position_version=position_version+1",[&message]).unwrap();
            }
            if scenario == "lost trash" {
                f.db.execute(
                    "UPDATE folders SET role='other' WHERE id=?1",
                    [&f.work.folder_id],
                )
                .unwrap();
            }
            if scenario == "missing copy" {
                f.db.execute("DELETE FROM messages WHERE id=?1", [&copy])
                    .unwrap();
            }
            if scenario == "claimed" {
                let (jobs, returned) = f
                    .service
                    .claim_due_deletions(&f.inbox.account_id, due)
                    .unwrap();
                assert_eq!((jobs.len(), returned), (1, 0));
                assert!(
                    f.service
                        .storage()
                        .deletion_current(&message, &batch)
                        .unwrap()
                );
                assert!(
                    !f.service
                        .storage()
                        .deletion_current(&message, "other")
                        .unwrap()
                );
            }
            if matches!(scenario, "changed" | "replayed" | "claimed") {
                assign_observed(&mut f, graph, Some("K2"), "Updated");
            }
            if scenario == "replayed" {
                assign(&mut f, graph, Some("K1"));
            }
            if scenario == "claimed" {
                assert!(
                    !f.service
                        .storage()
                        .deletion_current(&message, &batch)
                        .unwrap()
                );
            }
            f = reopen(f);
            let (jobs, returned) = f
                .service
                .claim_due_deletions(&f.inbox.account_id, due)
                .unwrap();
            let expected = match scenario {
                "undo" => (0, 0),
                "valid" => (1, 0),
                _ => (0, 1),
            };
            assert_eq!((jobs.len(), returned), expected, "{graph} {scenario}");
            if scenario != "missing copy" {
                assert!(f.service.export_message_blob(&copy).is_ok());
            }
            if jobs.is_empty() {
                assert!(f.service.get_email(&message).is_ok());
            }
        }
    }
}

fn two_account_save() -> (Fixture, Vec<String>, String, String, String) {
    let mut f = setup();
    f.db.execute(
        "UPDATE folders SET role='trash' WHERE id=?1",
        [&f.work.folder_id],
    )
    .unwrap();
    let first = id(&f, &f.inbox, 1);
    pin(&mut f, &first);
    let mut cfg = config(json!({"kind":"direct"}));
    cfg["emailAddress"] = json!("second@example.test");
    cfg["imap"]["username"] = json!("second");
    let second = f
        .service
        .create(
            serde_json::from_value(json!({"requestId":Uuid::new_v4().to_string(),"config":cfg}))
                .unwrap(),
        )
        .unwrap();
    f.service
        .store_folders(
            &second.id,
            &second.mailbox_source_id,
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Trash", FolderRole::Trash),
            ],
        )
        .unwrap();
    let other = SyncTarget {
        account_id: second.id.clone(),
        mailbox_source_id: second.mailbox_source_id.clone(),
        uid_validity: 10,
        folder_id: f
            .db
            .query_row(
                "SELECT id FROM folders WHERE account_id=?1 AND role='inbox'",
                [&second.id],
                |r| r.get(0),
            )
            .unwrap(),
    };
    f.service.ensure_generation(&other, "2026-09-18").unwrap();
    f.service
        .store_message_batch(&other, &[record(6, false)], 6)
        .unwrap();
    let other_message = id(&f, &other, 6);
    pin(&mut f, &other_message);
    let ids = vec![first, other_message];
    let sources = ids
        .iter()
        .map(|i| {
            f.service
                .storage()
                .prepare_local_source(f.service.body_identity(i).unwrap())
                .unwrap()
        })
        .collect::<Vec<_>>();
    let saved = f
        .service
        .storage_mut()
        .create_local_folder("Saved", None)
        .unwrap();
    let copies = f
        .service
        .storage_mut()
        .commit_local_copies(&saved.id, &sources, false, || false)
        .unwrap();
    let scheduled = f
        .service
        .storage_mut()
        .schedule_checked_deletion(
            &ids,
            false,
            false,
            false,
            (Utc::now(), Duration::seconds(5)),
            Some(crate::storage::local::SavedCopies {
                sources: &sources,
                copies: &copies.ids,
                target: &saved.id,
                cancelled: &|| false,
            }),
        )
        .unwrap();
    let queued: i64 =
        f.db.query_row(
            "SELECT count(*) FROM message_deletions WHERE batch_id=?1",
            [&scheduled.batch_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(queued, 2);
    (f, ids, copies.ids[1].clone(), second.id, scheduled.batch_id)
}

#[test]
fn a_lost_saved_copy_blocks_the_entire_batch_before_either_account_claims() {
    for (reverse, lost_trash) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut f, ids, second_copy, second_account, _) = two_account_save();
        if lost_trash {
            f.db.execute(
                "UPDATE folders SET role='other' WHERE account_id=?1 AND role='trash'",
                [&second_account],
            )
            .unwrap();
        } else {
            f.service
                .schedule_deletion_with(
                    &[second_copy],
                    false,
                    false,
                    Utc::now(),
                    Duration::seconds(5),
                )
                .unwrap();
        }
        let due = Utc::now() + Duration::seconds(6);
        let mut accounts = [f.inbox.account_id.clone(), second_account];
        if reverse {
            accounts.reverse();
        }
        for account in accounts {
            let (jobs, returned) = f.service.claim_due_deletions(&account, due).unwrap();
            assert_eq!(
                (jobs.len(), returned),
                (0, 1),
                "reverse={reverse} trash={lost_trash}"
            );
            f = reopen(f);
        }
        for id in ids {
            assert!(f.service.get_email(&id).is_ok());
        }
    }
}

#[test]
fn invalidating_a_batch_stops_new_dispatch_but_accepts_an_outstanding_receipt() {
    let (mut f, ids, second_copy, second_account, batch) = two_account_save();
    let due = Utc::now() + Duration::seconds(6);
    let (sent, returned) = f
        .service
        .claim_due_deletions(&f.inbox.account_id, due)
        .unwrap();
    assert_eq!((sent.len(), returned), (1, 0));
    assert!(
        f.service
            .storage()
            .deletion_current(&ids[0], &batch)
            .unwrap()
    );
    // The first command has left the device when the other source loses its copy.
    f.service
        .schedule_deletion_with(
            &[second_copy],
            false,
            false,
            Utc::now(),
            Duration::seconds(5),
        )
        .unwrap();
    let (blocked, returned) = f.service.claim_due_deletions(&second_account, due).unwrap();
    assert_eq!((blocked.len(), returned), (0, 1));
    let store = f.service.storage();
    assert!(!store.deletion_current(&ids[0], &batch).unwrap());
    assert!(store.deletion_authorized(&ids[0], &batch, None).unwrap());
    f.service.finish_deletions(&ids[..1]).unwrap();
    f = reopen(f);
    let (retried, returned) = f
        .service
        .claim_due_deletions(&f.inbox.account_id, due)
        .unwrap();
    assert_eq!((retried.len(), returned), (0, 0));
    assert!(f.service.get_email(&ids[0]).is_err());
    assert!(f.service.get_email(&ids[1]).is_ok());
}

#[test]
fn same_length_copy_damage_after_claim_blocks_dispatch() {
    let (mut f, message, copy, batch) = saved_delete(true);
    let hash: String =
        f.db.query_row(
            "SELECT raw_sha256 FROM message_bodies WHERE message_id=?1",
            [&copy],
            |r| r.get(0),
        )
        .unwrap();
    let due = Utc::now() + Duration::seconds(6);
    let (jobs, returned) = f
        .service
        .claim_due_deletions(&f.inbox.account_id, due)
        .unwrap();
    assert_eq!((jobs.len(), returned), (1, 0));
    let file = f
        ._directory
        .path()
        .join("blobs")
        .join(&hash[0..2])
        .join(&hash);
    let mut data = std::fs::read(&file).unwrap();
    data[0] ^= 1;
    std::fs::write(&file, &data).unwrap();
    let stored = f.service.export_message_blob(&copy).unwrap();
    let bytes_ok = f.service.read_export_blob(&stored).is_ok();
    let current = f
        .service
        .storage()
        .deletion_current(&message, &batch)
        .unwrap();
    assert!(!bytes_ok && !current);
}

#[test]
fn a_server_receipt_still_belongs_to_the_same_source_after_the_copy_disappears() {
    let (mut f, message, copy, batch) = saved_delete(true);
    let (jobs, returned) = f
        .service
        .claim_due_deletions(&f.inbox.account_id, Utc::now() + Duration::seconds(6))
        .unwrap();
    assert_eq!((jobs.len(), returned), (1, 0));
    f.db.execute("DELETE FROM messages WHERE id=?1", [&copy])
        .unwrap();
    let store = f.service.storage();
    assert!(!store.deletion_current(&message, &batch).unwrap());
    assert!(store.deletion_authorized(&message, &batch, None).unwrap());
    assert!(
        !store
            .deletion_authorized(&message, "old-batch", None)
            .unwrap()
    );
    assign_observed(&mut f, true, Some("K2"), "Updated");
    assert!(
        !f.service
            .storage()
            .deletion_authorized(&message, &batch, None)
            .unwrap()
    );
}
