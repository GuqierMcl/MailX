use super::*;
use crate::{
    RetentionChoice, RetentionConfirmation, storage::backup::cleanup::evidence::Observation,
};

const BEFORE: &str = "2024-01-07T23:59:59.999Z";
const DUE: &str = "2024-01-08T00:00:00.000Z";
const LATER: &str = "2024-01-08T00:15:00.000Z";

pub(super) async fn aged(backend: MailBackend, n: u32) -> (TempDir, MailxCore, SyncTarget) {
    let root = TempDir::new().unwrap();
    let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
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
    let run = begin(&core, &a.id);
    drain_backup(&core).await;
    assert_saved(&core, &run, n.into(), n.into());
    let p = preview(&core);
    core.confirm_backup_cleanup("owner", trash(&p)).unwrap();
    finish_cleanup(&core);
    assert_eq!(latest(&core).remaining, n);
    execute(
        &core,
        "UPDATE mail_backup_copies SET trashed_at='2024-01-01T00:00:00.000Z'",
    );
    let target = core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .query_row(
                "SELECT account_id,mailbox_source_id,folder_id,uid_validity FROM messages LIMIT 1",
                [],
                |r| {
                    Ok(SyncTarget {
                        account_id: r.get(0)?,
                        mailbox_source_id: r.get(1)?,
                        folder_id: r.get(2)?,
                        uid_validity: r.get(3)?,
                    })
                },
            )
            .unwrap()
    });
    (root, core, target)
}
fn configure(core: &MailxCore, days: u32) {
    execute(
        core,
        &format!(
            "UPDATE mail_backup_retention SET days={days},version=version+1,effective_at='2024-01-01T00:00:00.000Z',local_time='',local_id='',next_local_check=''"
        ),
    );
}
fn expire(core: &MailxCore, at: &str) -> u32 {
    let reader = core.read_accounts().unwrap();
    core.expire_backups_at(reader.storage(), at).unwrap();
    drop(reader);
    count(
        core,
        "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NOT NULL",
    )
}
fn imap(
    core: &MailxCore,
    t: &SyncTarget,
    at: &str,
    window: &[u32],
    flags: &[(u32, Vec<String>)],
    capped: bool,
) {
    core.with_accounts_for_test(|s| {
        let mut obs = Observation::begin(s.storage(), t, at.into()).unwrap();
        obs.flags(&[1, 2, 3], flags);
        obs.finish_imap(s.storage(), t, capped, window).unwrap();
    });
}
#[tokio::test]
async fn expiry_requires_fresh_window_and_flags_and_the_same_policy_and_batch() {
    let (_root, core, t) = aged(MailBackend::ImapSmtp, 3).await;
    assert_eq!(expire(&core, "2025-01-01T00:00:00.000Z"), 3);
    configure(&core, 7);
    let flags = [(1, vec![]), (2, vec!["\\Deleted".into()])];
    imap(&core, &t, BEFORE, &[1], &flags, false);
    assert_eq!(expire(&core, BEFORE), 3);
    assert_eq!(expire(&core, DUE), 3);
    imap(&core, &t, DUE, &[2, 3], &flags, false);
    imap(&core, &t, DUE, &[1], &flags, true);
    assert_eq!(expire(&core, DUE), 3);
    imap(&core, &t, DUE, &[1], &flags, false);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
        1
    );
    configure(&core, 0);
    assert_eq!(expire(&core, LATER), 3);
    configure(&core, 7);
    assert_eq!(expire(&core, LATER), 3);
    imap(&core, &t, DUE, &[1], &flags, false);
    execute(
        &core,
        "UPDATE folders SET role='trash' WHERE role='inbox'; UPDATE folders SET role='inbox' WHERE id IN (SELECT folder_id FROM messages)",
    );
    assert_eq!(expire(&core, LATER), 3);
    imap(
        &core,
        &t,
        "2099-01-01T00:00:00.000Z",
        &[1, 2, 3],
        &flags,
        false,
    );
    assert_eq!(expire(&core, "2099-01-01T00:00:01.000Z"), 2);
    assert_eq!(count(&core, "SELECT count(*) FROM messages"), 3);
    imap(
        &core,
        &t,
        "2099-01-01T00:00:02.000Z",
        &[3],
        &[(3, vec![])],
        false,
    );
    configure(&core, 0);
    restore(&core, &latest(&core));
    assert_eq!(preview(&core).present, 2);
    let p = preview(&core);
    core.confirm_backup_cleanup("owner", trash(&p)).unwrap();
    finish_cleanup(&core);
    configure(&core, 7);
    assert_eq!(expire(&core, "2099-01-02T00:00:00.000Z"), 2);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
        0
    );
}
#[tokio::test]
async fn expiry_list_hits_bind_item_version_and_recheck_risk() {
    for backend in [MailBackend::Ews, MailBackend::Graph] {
        let (_root, core, t) = aged(backend, 3).await;
        configure(&core, 7);
        let observe = |at: &str, key: &str| {
            core.with_accounts_for_test(|s| {
                let obs = Observation::begin(s.storage(), &t, at.into()).unwrap();
                obs.finish_list(
                    s.storage(),
                    &t,
                    [("item-1", key), ("item-2", key), ("item-3", key)].into_iter(),
                )
                .unwrap();
            })
        };
        observe(BEFORE, "v1");
        observe(DUE, "old");
        assert_eq!(expire(&core, DUE), 3);
        observe(DUE, "v1");
        execute(
            &core,
            "UPDATE messages SET remote_state='deleted' WHERE uid=2; UPDATE messages SET remote_state='stale' WHERE uid=3",
        );
        assert_eq!(expire(&core, LATER), 2, "{backend:?}");
        let impact = core.backup_expired_counts().unwrap();
        assert_eq!((impact.eligible, impact.deleted, impact.unknown), (0, 1, 1));
    }
}
#[tokio::test]
async fn expiry_pop_requires_an_independent_body_and_full_days() {
    for (days, before, due) in [
        (7, BEFORE, LATER),
        (30, "2024-01-30T23:59:59.999Z", "2024-01-31T00:15:00.000Z"),
        (90, "2024-03-30T23:59:59.999Z", "2024-03-31T00:15:00.000Z"),
    ] {
        let (_root, core, _) = aged(MailBackend::Pop3, 1).await;
        configure(&core, days);
        assert_eq!(expire(&core, before), 1);
        assert_eq!(expire(&core, due), 0);
        assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 1);
    }
    for missing in [true, false] {
        let (_root, core, _) = aged(MailBackend::Pop3, 1).await;
        configure(&core, 7);
        if missing {
            execute(&core, "DELETE FROM message_bodies");
        } else {
            core.with_accounts_for_test(|s| {
                let hash = s.body_blobs().put(MAIL).unwrap().sha256;
                std::fs::write(
                    s.body_blobs().root_path().join(&hash[..2]).join(&hash),
                    vec![0; MAIL.len()],
                )
                .unwrap();
            });
        }
        assert_eq!(expire(&core, DUE), 1);
    }
}
#[tokio::test]
async fn expiry_retention_preview_is_scoped_versioned_and_replay_safe() {
    let (_root, core, t) = aged(MailBackend::ImapSmtp, 3).await;
    execute(
        &core,
        "UPDATE messages SET remote_state='deleted' WHERE uid=2; UPDATE messages SET remote_state='stale' WHERE uid=3",
    );
    let first = core.backup_retention().unwrap();
    let preview = |session, days| {
        core.preview_backup_retention(
            session,
            RetentionChoice {
                version: first.version,
                days,
            },
        )
    };
    assert!(preview("a", 1).is_err());
    let a = preview("a", 7).unwrap();
    let b = preview("b", 30).unwrap();
    assert_eq!(
        (a.impact.eligible, a.impact.deleted, a.impact.unknown),
        (1, 1, 1)
    );
    assert_eq!(core.backup_retention().unwrap().days, 0);
    let confirm = |session, p: &crate::RetentionPreview| {
        core.confirm_backup_retention(
            session,
            RetentionConfirmation {
                id: p.id.clone(),
                version: p.version,
                days: p.days,
            },
            |commit| commit(),
        )
    };
    assert!(confirm("b", &a).is_err());
    let updated = confirm("a", &a).unwrap();
    assert_eq!(confirm("a", &a).unwrap(), updated);
    assert!(confirm("b", &b).is_err());
    imap(&core, &t, DUE, &[1], &[(1, vec![])], false);
    assert_eq!(expire(&core, "2099-01-01T00:00:00.000Z"), 3);
}
#[tokio::test]
async fn shared_damage_revokes_old_expiry_proof_but_exact_repair_permits_restore() {
    for temporary in [true, false] {
        let (_root, core, t) = aged(MailBackend::ImapSmtp, 1).await;
        // A different delivery shares the exact bytes with the copy in trash.
        let (_id,path)=core.with_accounts_for_test(|s|{
            s.store_message_batch(&t,&[header(2)],2).unwrap();
            fill(s);
            let (id,hash):(String,String)=s.storage().db.query_row(
                "SELECT message_id,raw_sha256 FROM message_bodies JOIN messages ON id=message_id WHERE uid=2",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
            (id,s.body_blobs().root_path().join(&hash[..2]).join(hash))
        });
        let mut q = selection(&core, &t.account_id);
        q.since = None;
        execute(
            &core,
            "UPDATE messages SET remote_state='deleted' WHERE uid=1",
        );
        core.start_mail_backup(&Uuid::new_v4().to_string(), q)
            .unwrap();
        drain_backup(&core).await;
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 2);
        execute(
            &core,
            "UPDATE messages SET remote_state='present' WHERE uid=1; UPDATE mail_backup_trash_links SET invalidated_at='' ",
        );
        configure(&core, 7);
        imap(&core, &t, DUE, &[1], &[(1, vec![])], false);
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
            1
        );
        let saved = path.with_extension("aside");
        std::fs::rename(&path, &saved).unwrap();
        if temporary {
            std::fs::create_dir(&path).unwrap()
        } else {
            std::fs::write(&path, vec![0; MAIL.len()]).unwrap()
        }
        let source = core.mail_backup_sources().unwrap().remove(0);
        let query = crate::BackupQuery {
            collection_id: source.collection_id,
            source_id: source.source_id,
            source_version: source.source_version,
            ..Default::default()
        };
        let page = core.mail_backup_library(query).unwrap();
        assert_eq!(page.items.len(), 1);
        assert!(core.mail_backup_eml(&page.items[0].copy).is_err());
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NULL AND health<>'healthy'"
            ),
            1
        );
        if temporary {
            std::fs::remove_dir(&path).unwrap()
        } else {
            std::fs::remove_file(&path).unwrap()
        }
        std::fs::rename(saved, &path).unwrap();
        assert_eq!(expire(&core, LATER), 1);
        restore(&core, &latest(&core));
        let b = latest(&core);
        assert_eq!((b.restored, b.conflicts, b.remaining), (1, 0, 0));
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
            0
        );
    }
}
#[tokio::test]
async fn changed_original_invalidates_trash_proof_even_after_clearing_cache() {
    let (_root, core, t) = aged(MailBackend::ImapSmtp, 1).await;
    configure(&core, 7);
    imap(&core, &t, DUE, &[1], &[(1, vec![])], false);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
        1
    );
    let id = core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .query_row("SELECT id FROM messages", [], |r| r.get::<_, String>(0))
            .unwrap()
    });
    let (conn, mut calls) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(conn);
    let job = tokio::spawn({
        let core = core.clone();
        async move { core.refetch_body(id).await }
    });
    let reply = timeout(Duration::from_secs(4), calls.recv())
        .await
        .unwrap()
        .unwrap();
    let changed =
        b"From: sender@example.test\r\nSubject: Ownership\r\n\r\nOther synthetic bytes.\r\n";
    let (session, release, server) = session(1, 7, changed).await;
    assert!(reply.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    server.await.unwrap();
    assert!(
        finished(job)
            .await
            .unwrap()
            .body
            .unwrap()
            .text
            .unwrap()
            .contains("Other synthetic")
    );
    core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
    assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 0);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
        0
    );
    imap(&core, &t, LATER, &[1], &[(1, vec![])], false);
    assert_eq!(expire(&core, LATER), 1);
    restore(&core, &latest(&core));
    assert_eq!(latest(&core).restored, 1);
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 0);
    assert_eq!(preview(&core).unknown, 1);
}
fn supply_number(s: &mut AccountService, t: &SyncTarget, revision: u32, uid: u32) {
    use crate::mail::compatibility::{IdentityCapability, ProviderIdentity};
    let db = s.storage_mut();
    let page = db
        .identity_page(t, i64::MAX, IdentityCapability::Gmail)
        .unwrap();
    assert!(page.positions.contains_key(&uid));
    assert!(
        db.save_provider_ids(
            t,
            revision,
            &page.positions,
            &[(uid, ProviderIdentity::Gmail(900001))]
        )
        .unwrap()
    );
}

#[tokio::test]
async fn another_gmail_label_with_different_bytes_revokes_trash_proof() {
    for (first_late, second_late, identical) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let (t, revision) = core.with_accounts_for_test(|s| {
            let a = create_account_at(s, "test", "imap.gmail.com");
            let rev = a.revision;
            let t = seed_account_range(s, a, MailBackend::ImapSmtp, 1);
            fill(s);
            if !first_late {
                supply_number(s, &t, rev, 1);
            }
            (t, rev)
        });
        let run = begin(&core, &t.account_id);
        drain_backup(&core).await;
        assert_saved(&core, &run, 1, 1);
        core.confirm_backup_cleanup("owner", trash(&preview(&core)))
            .unwrap();
        finish_cleanup(&core);
        execute(
            &core,
            "UPDATE mail_backup_copies SET trashed_at='2024-01-01T00:00:00.000Z'",
        );
        configure(&core, 7);
        imap(&core, &t, DUE, &[1], &[(1, vec![])], false);
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
            1
        );
        supply_other_label(&core, &t, revision, first_late, second_late, identical).await;
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
            u32::from(identical),
            "first late {first_late}, second late {second_late}"
        );
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_trash_links"),
            u32::from(identical)
        );
        imap(&core, &t, LATER, &[1], &[(1, vec![])], false);
        assert_eq!(expire(&core, LATER), u32::from(!identical));
    }
}

async fn supply_other_label(
    core: &MailxCore,
    t: &SyncTarget,
    revision: u32,
    first_late: bool,
    second_late: bool,
    identical: bool,
) {
    let label = core.with_accounts_for_test(|s| {
        let label = SyncTarget {
            folder_id: super::joint::label(s, t, "Work"),
            ..t.clone()
        };
        s.store_message_batch(&label, &[header(2)], 2).unwrap();
        if !second_late {
            supply_number(s, &label, revision, 2);
        }
        let id: String = s
            .storage()
            .db
            .query_row("SELECT id FROM messages WHERE uid=2", [], |r| r.get(0))
            .unwrap();
        let identity = s.body_identity(&id).unwrap();
        let changed = if identical {
            MAIL
        } else {
            b"Subject: Contradiction\r\n\r\nAnother version\r\n"
        };
        let blob = s.body_blobs().put(changed).unwrap();
        let doc = crate::mail::render::render_stored(changed, &id, false).unwrap();
        assert!(s.body_begin(&identity).unwrap());
        assert!(s.body_commit(&identity, &blob, &doc).unwrap());
        if second_late {
            supply_number(s, &label, revision, 2);
        }
        if first_late {
            supply_number(s, t, revision, 1);
        }
        label
    });
    core.clear_folder_offline_cache(&label.folder_id)
        .await
        .unwrap();
    assert_eq!(
        count(
            core,
            "SELECT count(*) FROM message_bodies b JOIN messages m ON m.id=b.message_id WHERE m.uid=2"
        ),
        0
    );
}

#[tokio::test]
async fn a_late_gmail_number_revokes_live_cleanup_before_trash() {
    let root = TempDir::new().unwrap();
    let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
    let (t, rev) = core.with_accounts_for_test(|s| {
        let a = create_account_at(s, "live", "imap.gmail.com");
        let rev = a.revision;
        let t = seed_account_range(s, a, MailBackend::ImapSmtp, 1);
        fill(s);
        supply_number(s, &t, rev, 1);
        (t, rev)
    });
    let run = begin(&core, &t.account_id);
    drain_backup(&core).await;
    assert_saved(&core, &run, 1, 1);
    let before = preview(&core);
    assert_eq!(before.present, 1);
    core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
    supply_other_label(&core, &t, rev, false, true, false).await;
    assert!(
        core.confirm_backup_cleanup("owner", trash(&before))
            .is_err()
    );
    assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 0);
    let p = preview(&core);
    assert_eq!((p.present, p.unknown), (0, 1));
    core.confirm_backup_cleanup(
        "owner",
        CleanupDecision {
            present: false,
            unknown: true,
            count: 1,
            ..trash(&p)
        },
    )
    .unwrap();
    finish_cleanup(&core);
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_trash_links"),
        0
    );
}

fn pair(s: &mut AccountService, same: bool) -> (SyncTarget, SyncTarget, u32) {
    let (t, label, a) = pair_at(s, same, "imap.gmail.com");
    (t, label, a.revision)
}

pub(super) fn pair_at(
    s: &mut AccountService,
    same: bool,
    host: &str,
) -> (SyncTarget, SyncTarget, Account) {
    let a = create_account_at(s, "both", host);
    let t = seed_account_range(s, a.clone(), MailBackend::ImapSmtp, 1);
    fill(s);
    let second = SyncTarget {
        folder_id: super::joint::label(s, &t, "Work"),
        ..t.clone()
    };
    s.store_message_batch(&second, &[header(2)], 2).unwrap();
    let raw = if same {
        MAIL
    } else {
        b"Subject: Different\r\n\r\nAnother message"
    };
    let id: String = s
        .storage()
        .db
        .query_row("SELECT id FROM messages WHERE uid=2", [], |r| r.get(0))
        .unwrap();
    let m = s.body_identity(&id).unwrap();
    let blob = s.body_blobs().put(raw).unwrap();
    let doc = crate::mail::render::render_stored(raw, &id, false).unwrap();
    assert!(s.body_begin(&m).unwrap());
    assert!(s.body_commit(&m, &blob, &doc).unwrap());
    (t, second, a)
}

#[tokio::test]
async fn two_uncached_gmail_copies_check_each_other_after_numbering() {
    for both in [true, false] {
        for same in [false, true] {
            let dir = TempDir::new().unwrap();
            let core = scheduling::managed(dir.path(), Arc::new(MemorySecrets::default()));
            let (t, label, rev) = core.with_accounts_for_test(|s| pair(s, same));
            let mut req = selection(&core, &t.account_id);
            req.folder_ids = vec![t.folder_id.clone(), label.folder_id.clone()];
            let run = core
                .start_mail_backup(&Uuid::new_v4().to_string(), req)
                .unwrap();
            drain_backup(&core).await;
            assert_saved(&core, &run, 2, 2);
            let scope = if both {
                CleanupScope::All
            } else {
                CleanupScope::Source {
                    binding: core
                        .mail_backup_scope(&t.account_id)
                        .unwrap()
                        .binding
                        .unwrap(),
                    folder_id: Some(t.folder_id.clone()),
                }
            };
            let p = core
                .preview_backup_cleanup("owner", CleanupSelection { scope, ..all() })
                .unwrap();
            let n = if both { 2 } else { 1 };
            assert_eq!(p.unknown + p.present, n);
            core.confirm_backup_cleanup(
                "owner",
                CleanupDecision {
                    unknown: p.unknown > 0,
                    count: n,
                    ..trash(&p)
                },
            )
            .unwrap();
            finish_cleanup(&core);
            core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
            core.clear_folder_offline_cache(&label.folder_id)
                .await
                .unwrap();
            assert_eq!(count(&core, "SELECT count(*) FROM message_bodies"), 0);
            core.with_accounts_for_test(|s| {
                supply_number(s, &t, rev, 1);
                supply_number(s, &label, rev, 2);
            });
            assert_eq!(
                count(&core, "SELECT count(*) FROM mail_backup_trash_links"),
                if same { n } else { 0 }
            );
            assert_eq!(
                count(&core, "SELECT count(*) FROM mail_backup_links"),
                u32::from(same && !both)
            );
            if !same {
                configure(&core, 7);
                execute(
                    &core,
                    "UPDATE mail_backup_copies SET trashed_at='2024-01-01T00:00:00.000Z' WHERE trashed_at IS NOT NULL",
                );
                imap(&core, &t, DUE, &[1], &[(1, vec![])], false);
                assert_eq!(expire(&core, LATER), n);
                restore(&core, &latest(&core));
                assert_eq!(latest(&core).restored, n);
                assert_eq!(preview(&core).unknown, 2);
            } else {
                restore(&core, &latest(&core));
                let batch = latest(&core);
                assert_eq!(
                    (batch.restored, batch.existing, batch.remaining),
                    (n - 1, 1, 0)
                );
                assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 1);
                assert_eq!(
                    count(
                        &core,
                        "SELECT count(*) FROM mail_backup_copies WHERE object_key='gmail:900001'"
                    ),
                    1
                );
                for table in ["memberships", "deliveries", "links"] {
                    assert_eq!(
                        count(&core, &format!("SELECT count(*) FROM mail_backup_{table}")),
                        2
                    );
                }
                assert_saved(&core, &run, 2, 1);
                assert_eq!(core.mail_backup_run(&run).unwrap().copies, 1);
                let mut req = selection(&core, &t.account_id);
                req.folder_ids = vec![t.folder_id.clone(), label.folder_id.clone()];
                let rerun = core
                    .start_mail_backup(&Uuid::new_v4().to_string(), req)
                    .unwrap();
                drain_backup(&core).await;
                assert_saved(&core, &rerun, 2, 0);
                assert_eq!(core.mail_backup_run(&rerun).unwrap().copies, 1);
            }
        }
    }
}

#[tokio::test]
async fn gmail_number_between_prepare_and_publish_rechecks_the_available_bytes() {
    for clear_first in [false, true] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let (t, label, rev) = core.with_accounts_for_test(|s| pair(s, true));
        let mut enable = request(&core, &t.account_id, Enable);
        enable.selection.folder_ids = vec![t.folder_id.clone()];
        let run = core.update_mail_backup_policy(enable).unwrap().unwrap();
        let (claim, prepared) = core.with_accounts_for_test(|s| {
            let db = &mut s.storage_mut().db;
            while runs::register(db).unwrap() {}
            let claim = runs::claim(db).unwrap().unwrap();
            let prepared = claim.prepare(s.storage()).unwrap();
            supply_number(s, &t, rev, 1);
            if clear_first {
                supply_number(s, &label, rev, 2);
            }
            (claim, prepared)
        });
        if clear_first {
            core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
        }
        core.with_accounts_for_test(|s| claim.commit(s.storage_mut(), prepared))
            .unwrap();
        drain_backup(&core).await;
        assert_saved(&core, &run, 1, 1);
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 1);
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_copies WHERE object_key='gmail:900001'"
            ),
            1
        );
    }
}

#[tokio::test]
async fn a_gmail_sibling_cannot_replace_a_held_delivery_after_eviction() {
    for (prepare_early, backup_other, numbered_before_registration) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (true, true, false),
        (false, false, true),
    ] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let (t, label, rev) = core.with_accounts_for_test(|s| pair(s, false));
        let number = || {
            core.with_accounts_for_test(|s| {
                supply_number(s, &t, rev, 1);
                supply_number(s, &label, rev, 2);
            })
        };
        if numbered_before_registration {
            number();
        }
        if backup_other {
            let mut req = selection(&core, &t.account_id);
            req.folder_ids = vec![label.folder_id.clone()];
            let run = core
                .start_mail_backup(&Uuid::new_v4().to_string(), req)
                .unwrap();
            drain_backup(&core).await;
            assert_saved(&core, &run, 1, 1);
            core.clear_folder_offline_cache(&label.folder_id)
                .await
                .unwrap();
        }
        let mut enable = request(&core, &t.account_id, Enable);
        enable.selection.folder_ids = vec![t.folder_id.clone()];
        let run = core.update_mail_backup_policy(enable).unwrap().unwrap();
        let (claim, prepared, held) = core.with_accounts_for_test(|s| {
            let db = &mut s.storage_mut().db;
            while runs::register(db).unwrap() {}
            let claim = runs::claim(db).unwrap().unwrap();
            let held: String = db
                .query_row(
                    "SELECT raw_sha256 FROM mail_backup_blob_holds WHERE owner_kind='item'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            let prepared = prepare_early.then(|| claim.prepare(s.storage()).unwrap());
            (claim, prepared, held)
        });
        core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
        if !numbered_before_registration {
            number();
        }
        let (_sender, stop) = tokio::sync::watch::channel(false);
        if !prepare_early {
            assert!(!claim.reusable(&core, &stop).unwrap());
        }
        core.with_accounts_for_test(|s| {
            let prepared = prepared.unwrap_or_else(|| claim.prepare(s.storage()).unwrap());
            claim.commit(s.storage_mut(), prepared).unwrap();
            let saved: String = s.storage().db.query_row(
                "SELECT c.raw_sha256 FROM mail_backup_copies c JOIN messages m ON m.id=c.original_id WHERE m.uid=1",
                [], |r| r.get(0),
            ).unwrap();
            assert_eq!(held, saved);
        });
        drain_backup(&core).await;
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
            0
        );
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 0);
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_copies WHERE conflict_key IS NOT NULL"
            ),
            1 + u32::from(backup_other)
        );
        let status = core.mail_backup_run(&run).unwrap();
        assert_eq!((status.saved, status.failed), (0, 1));
        let p = preview(&core);
        assert_eq!((p.present, p.unknown), (0, 1 + u32::from(backup_other)));
    }
}

#[tokio::test]
async fn restoring_a_numbered_label_requires_live_proof_before_joining_another_label() {
    for detached in [false, true] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let (t, label, rev) = core.with_accounts_for_test(|s| pair(s, true));
        for (pos, uid) in [(&t, 1), (&label, 2)] {
            core.with_accounts_for_test(|s| supply_number(s, pos, rev, uid));
            let mut req = selection(&core, &t.account_id);
            req.folder_ids = vec![pos.folder_id.clone()];
            let run = core
                .start_mail_backup(&Uuid::new_v4().to_string(), req)
                .unwrap();
            drain_backup(&core).await;
            assert_saved(&core, &run, 1, 1);
            if uid == 1 {
                core.confirm_backup_cleanup("owner", trash(&preview(&core)))
                    .unwrap();
                finish_cleanup(&core);
            }
        }
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_copies WHERE object_key='gmail:900001'"
            ),
            2
        );
        if detached {
            execute(&core, "DELETE FROM messages WHERE uid=1");
        }
        restore(&core, &latest(&core));
        let batch = latest(&core);
        assert_eq!(
            (batch.existing, batch.conflicts, batch.remaining),
            if detached { (0, 1, 1) } else { (1, 0, 0) }
        );
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NULL"
            ),
            1
        );
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_memberships"),
            2
        );
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_links"),
            if detached { 1 } else { 2 }
        );
        assert_eq!(
            count(&core, "SELECT count(*) FROM pragma_foreign_key_check"),
            0
        );
    }
}

#[tokio::test]
async fn an_emailid_cannot_substitute_an_uncached_original_in_trash() {
    for same in [false, true] {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let (t, label, a) = core.with_accounts_for_test(|s| pair_at(s, same, "imap.example.com"));
        let mut req = selection(&core, &t.account_id);
        req.folder_ids = vec![t.folder_id.clone()];
        let run = core
            .start_mail_backup(&Uuid::new_v4().to_string(), req.clone())
            .unwrap();
        drain_backup(&core).await;
        assert_saved(&core, &run, 1, 1);
        core.confirm_backup_cleanup("owner", trash(&preview(&core)))
            .unwrap();
        finish_cleanup(&core);
        core.clear_folder_offline_cache(&t.folder_id).await.unwrap();
        configure(&core, 7);
        execute(
            &core,
            "UPDATE mail_backup_copies SET trashed_at='2024-01-01T00:00:00.000Z'",
        );
        imap(&core, &t, DUE, &[1], &[(1, vec![])], false);
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
            1
        );
        core.with_accounts_for_test(|s| {
            super::joint::content_id(s, &t, a.revision, 1);
            super::joint::content_id(s, &label, a.revision, 2);
        });
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
            u32::from(same)
        );
        req.binding = core.mail_backup_scope(&t.account_id).unwrap().binding;
        let rerun = core
            .start_mail_backup(&Uuid::new_v4().to_string(), req)
            .unwrap();
        core.with_accounts_for_test(|s| {
            let db = &mut s.storage_mut().db;
            while runs::register(db).unwrap() {}
            let claim = runs::claim(db).unwrap().unwrap();
            match claim.prepare(s.storage()) {
                Ok(prepared) if same => claim.commit(s.storage_mut(), prepared).unwrap(),
                Err(e) if !same => assert_eq!(e.code, crate::ErrorCode::BodyNotCached),
                _ => panic!("unexpected cross-delivery loan"),
            }
        });
        if same {
            assert_saved(&core, &rerun, 1, 1);
        } else {
            assert_eq!(
                count(
                    &core,
                    "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NULL"
                ),
                0
            );
            imap(&core, &t, LATER, &[1], &[(1, vec![])], false);
            assert_eq!(expire(&core, LATER), 1);
        }
        restore(&core, &latest(&core));
        assert_eq!(latest(&core).existing, u32::from(same));
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_copies"), 1);
        assert_eq!(preview(&core).unknown, u32::from(!same));
    }
}

#[tokio::test]
async fn fix2_expiry_conflicts_are_protected_and_other_previews_do_not_invalidate() {
    let (_dir, core, _) = aged(MailBackend::ImapSmtp, 1).await;
    execute(
        &core,
        "UPDATE mail_backup_cleanup_items SET result='conflict'",
    );
    let version = core.backup_retention().unwrap().version;
    let p = core
        .preview_backup_retention("owner", RetentionChoice { version, days: 7 })
        .unwrap();
    assert_eq!((p.impact.eligible, p.impact.unknown), (0, 1));
    core.confirm_backup_retention(
        "owner",
        RetentionConfirmation {
            id: p.id,
            version,
            days: 7,
        },
        |commit| {
            std::thread::scope(|s| {
                s.spawn(|| {
                    core.preview_backup_retention("other", RetentionChoice { version, days: 30 })
                })
                .join()
                .unwrap()
            })?;
            commit()
        },
    )
    .unwrap();
}
