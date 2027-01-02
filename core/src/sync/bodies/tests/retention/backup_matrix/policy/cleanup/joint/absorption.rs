//! A receipt may join two otherwise unnumbered, independently backed up deliveries.
use super::*;

struct Pair {
    core: MailxCore,
    account: Account,
    source: SyncTarget,
    dest: SyncTarget,
    ids: [String; 2],
    _root: TempDir,
}

impl Pair {
    fn new(same: bool) -> Self {
        let root = TempDir::new().unwrap();
        let core = scheduling::managed(root.path(), Arc::new(MemorySecrets::default()));
        let (source, dest, account) = core
            .with_accounts_for_test(|s| super::super::expiry::pair_at(s, same, "imap.example.com"));
        let ids = core.with_accounts_for_test(|s| {
            let db = &s.storage().db;
            db.execute(
                "UPDATE folders SET role='archive' WHERE id=?1",
                [&dest.folder_id],
            )
            .unwrap();
            [1, 2].map(|uid| {
                db.query_row("SELECT id FROM messages WHERE uid=?1", [uid], |r| r.get(0))
                    .unwrap()
            })
        });
        Self {
            core,
            account,
            source,
            dest,
            ids,
            _root: root,
        }
    }
    fn start(&self, folder: &SyncTarget) -> String {
        let mut req = selection(&self.core, &self.account.id);
        req.folder_ids = vec![folder.folder_id.clone()];
        self.core
            .start_mail_backup(&Uuid::new_v4().to_string(), req)
            .unwrap()
    }
    fn register(&self) {
        self.core
            .with_accounts_for_test(|s| while runs::register(&mut s.storage_mut().db).unwrap() {});
    }
    fn land(&self) {
        self.core.with_accounts_for_test(|s| {
            move_to_uid(s, &self.account, &self.ids[0], &self.dest.folder_id, 2)
        });
    }
    async fn save(&self, folder: &SyncTarget) {
        let run = self.start(folder);
        drain_backup(&self.core).await;
        assert_saved(&self.core, &run, 1, 1);
    }
    fn check(&self, run: &str, same: bool) {
        let result = self.core.mail_backup_run(run).unwrap();
        assert_eq!(
            (result.registered, result.saved),
            (1, u64::from(same)),
            "{run}"
        );
        let conflicts: u32 = self.core.with_accounts_for_test(|s| {
            s.storage().db.query_row(
                "SELECT count(*) FROM mail_backup_items WHERE run_id=?1 AND state='failed' AND reason='conflict'",
                [run], |r| r.get(0),
            ).unwrap()
        });
        assert_eq!(conflicts, u32::from(!same));
        assert_eq!(
            count(&self.core, "SELECT count(*) FROM mail_backup_links"),
            u32::from(same)
        );
    }
}

#[tokio::test]
async fn trashed_delivery_is_negative_evidence_only_during_absorption() {
    for source_first in [false, true] {
        for same in [false, true] {
            let pair = Pair::new(same);
            let core = &pair.core;
            let (saved, held) = if source_first {
                (&pair.source, &pair.dest)
            } else {
                (&pair.dest, &pair.source)
            };
            pair.save(saved).await;
            core.confirm_backup_cleanup("owner", trash(&preview(core)))
                .unwrap();
            finish_cleanup(core);
            let batch = latest(core);
            assert_eq!(batch.remaining, 1);
            // A complete pre-move sync is real evidence, but it cannot
            // authorize automatic expiry after this delivery changes.
            execute(
                core,
                "UPDATE mail_backup_retention SET days=7,version=version+1,effective_at='2024-01-01T00:00:00.000Z'",
            );
            let due = "2099-01-08T00:00:00.000Z";
            let uid = if source_first { 1 } else { 2 };
            core.with_accounts_for_test(|s| {
                use crate::storage::backup::cleanup::evidence::Observation;
                let mut obs = Observation::begin(s.storage(), saved, due.into()).unwrap();
                obs.flags(&[uid], &[(uid, vec![])]);
                obs.finish_imap(s.storage(), saved, false, &[uid]).unwrap();
            });
            assert_eq!(
                count(core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
                1
            );
            let run = pair.start(held);
            pair.register();
            for folder in [saved, held] {
                core.clear_folder_offline_cache(&folder.folder_id)
                    .await
                    .unwrap();
            }
            pair.land();
            drain_backup(core).await;
            pair.check(&run, same);
            {
                let reader = core.read_accounts().unwrap();
                core.expire_backups_at(reader.storage(), due).unwrap();
            }
            assert_eq!(latest(core).version, batch.version);
            assert_eq!(
                count(
                    core,
                    "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NOT NULL AND conflict_key IS NULL"
                ),
                1
            );
            let p = preview(core);
            assert_eq!((p.present, p.unknown), if same { (1, 0) } else { (0, 1) });
            restore(core, &batch);
            assert_eq!(
                count(core, "SELECT count(*) FROM mail_backup_links"),
                u32::from(same)
            );
            if same {
                assert_eq!(latest(core).existing, 1);
                assert_eq!(count(core, "SELECT count(*) FROM mail_backup_copies"), 1);
                assert_eq!(preview(core).unknown, 0);
            } else {
                assert_eq!(
                    count(
                        core,
                        "SELECT count(DISTINCT raw_sha256) FROM mail_backup_copies WHERE trashed_at IS NULL"
                    ),
                    2
                );
                assert_eq!(preview(core).unknown, 2);
            }
        }
    }
}

#[tokio::test]
async fn a_withdrawn_link_still_reserves_its_delivery_during_absorption() {
    let pair = Pair::new(false);
    let core = &pair.core;
    pair.save(&pair.dest).await;
    core.clear_folder_offline_cache(&pair.dest.folder_id)
        .await
        .unwrap();
    core.with_accounts_for_test(|s| {
        let id = &pair.ids[1];
        let m = s.body_identity(id).unwrap();
        let blob = s.body_blobs().put(MAIL).unwrap();
        let doc = crate::mail::render::render_stored(MAIL, id, false).unwrap();
        assert!(s.body_begin(&m).unwrap());
        assert!(s.body_commit(&m, &blob, &doc).unwrap());
    });
    assert_eq!(count(core, "SELECT count(*) FROM mail_backup_links"), 0);
    let run = pair.start(&pair.source);
    pair.register();
    for folder in [&pair.source, &pair.dest] {
        core.clear_folder_offline_cache(&folder.folder_id)
            .await
            .unwrap();
    }
    pair.land();
    drain_backup(core).await;
    pair.check(&run, false);
    assert_eq!(
        count(
            core,
            "SELECT count(DISTINCT raw_sha256) FROM mail_backup_copies WHERE conflict_key IS NOT NULL"
        ),
        2
    );
    assert_eq!(preview(core).unknown, 2);
}

async fn later_manual(saved: bool, same: bool) {
    let pair = Pair::new(same);
    let core = &pair.core;
    let policy = |action| {
        let mut req = request(core, &pair.account.id, action);
        req.selection.folder_ids = vec![pair.dest.folder_id.clone()];
        core.update_mail_backup_policy(req).unwrap()
    };
    let initial = policy(Enable).unwrap();
    pair.register();
    if saved {
        drain_backup(core).await;
        assert_saved(core, &initial, 1, 1);
    }
    policy(Pause);
    core.clear_folder_offline_cache(&pair.dest.folder_id)
        .await
        .unwrap();
    let run = pair.start(&pair.dest);
    pair.register();
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_blob_holds"),
        u32::from(!saved)
    );
    pair.land();
    drain_backup(core).await;
    pair.check(&run, same);
    policy(Resume);
    drain_backup(core).await;
    if !saved {
        pair.check(&initial, same);
    }
    let retry = pair.start(&pair.dest);
    drain_backup(core).await;
    pair.check(&retry, same);
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
    assert_eq!(
        count(
            core,
            "SELECT count(*) FROM mail_backup_items WHERE state IN ('waiting','queued','working')"
        ),
        0
    );
    if !same {
        assert_eq!(count(core, "SELECT count(*) FROM mail_backup_copies"), 2);
        core.with_accounts_for_test(|s| {
            let db = &s.storage().db;
            use sha2::Digest;
            let other = b"Subject: Different\r\n\r\nAnother message";
            for (id, raw) in [(&pair.ids[0], MAIL), (&pair.ids[1], other.as_slice())] {
                let (digest, size, uid): (String, i64, u32) = db.query_row(
                    "SELECT c.raw_sha256,c.raw_size,h.uid FROM mail_backup_copies c
                     JOIN mail_backup_memberships h ON h.copy_id=c.id
                     WHERE h.original_id=?1 AND c.original_id=?1 AND c.conflict_key IS NOT NULL AND h.folder_path='Work'",
                    [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                ).unwrap();
                assert_eq!(digest, format!("{:x}", sha2::Sha256::digest(raw)));
                assert_eq!((size, uid), (raw.len() as i64, 2));
            }
        });
        assert_eq!(preview(core).unknown, 2);
        assert_eq!(preview(core).present, 0);
    }
}

#[tokio::test]
async fn manual_work_cannot_take_the_delivery_of_a_paused_hold() {
    for same in [false, true] {
        later_manual(false, same).await;
    }
}

#[tokio::test]
async fn manual_work_cannot_reassign_a_saved_target_to_the_incoming_bytes() {
    for same in [false, true] {
        later_manual(true, same).await;
    }
}

#[tokio::test]
async fn an_item_registered_during_verification_cannot_borrow_disputed_bytes() {
    use crate::storage::moves::checks::Observation;
    let pair = Pair::new(false);
    let core = &pair.core;
    pair.save(&pair.dest).await;
    // A1 keeps both complete caches until the contradiction is resolved.
    core.with_accounts_for_test(|s| {
        assert_eq!(
            land_receipt(
                s,
                &pair.account,
                &pair.ids[0],
                &pair.dest.folder_id,
                2,
                Decision::Verify {
                    reason: "unknown",
                    pending: true,
                    source_gone: false
                }
            ),
            Outcome::Pending
        );
    });
    core.clear_folder_offline_cache(&pair.dest.folder_id)
        .await
        .unwrap();
    let run = pair.start(&pair.source);
    pair.register();
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
    core.with_accounts_for_test(|s| {
        let db = s.storage_mut();
        let check = db
            .move_checks(&pair.account.id, &pair.source.mailbox_source_id, "")
            .unwrap()
            .pop()
            .unwrap();
        assert!(matches!(
            db.finish_move_check(
                &check,
                Observation::SourceAbsent {
                    target_verified: true
                }
            )
            .unwrap(),
            Outcome::Confirmed(_)
        ));
    });
    drain_backup(core).await;
    pair.check(&run, false);
}

#[tokio::test]
async fn a_disputed_landing_stays_blocked_after_restart_and_cache_eviction() {
    let pair = Pair::new(false);
    pair.save(&pair.dest).await;
    pair.core
        .clear_folder_offline_cache(&pair.dest.folder_id)
        .await
        .unwrap();
    pair.land();
    drop(pair.core);
    for _ in 0..2 {
        let core = scheduling::managed(pair._root.path(), Arc::new(MemorySecrets::default()));
        core.clear_folder_offline_cache(&pair.dest.folder_id)
            .await
            .unwrap();
        let mut req = selection(&core, &pair.account.id);
        req.folder_ids = vec![pair.dest.folder_id.clone()];
        let run = core
            .start_mail_backup(&Uuid::new_v4().to_string(), req)
            .unwrap();
        drain_backup(&core).await;
        let state = core.mail_backup_run(&run).unwrap();
        assert_eq!((state.registered, state.failed, state.saved), (1, 1, 0));
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM mail_backup_items WHERE reason='conflict'"
            ),
            count(
                &core,
                "SELECT count(*) FROM mail_backup_items WHERE state='failed'"
            )
        );
        assert!(core.retry_mail_backup(&run).is_err());
        assert_eq!(count(&core, "SELECT count(*) FROM mail_backup_links"), 0);
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
            0
        );
        assert_eq!(preview(&core).unknown, 1);
    }
}

#[tokio::test]
async fn a_disputed_landing_cannot_supply_a_third_delivery_by_emailid() {
    for early in [true, false] {
        for same in [false, true] {
            let pair = Pair::new(same);
            let core = &pair.core;
            if early {
                core.with_accounts_for_test(|s| {
                    content_id(s, &pair.dest, pair.account.revision, 2)
                });
            }
            pair.save(&pair.dest).await;
            core.clear_folder_offline_cache(&pair.dest.folder_id)
                .await
                .unwrap();
            pair.land();
            core.with_accounts_for_test(|s| {
                if !early {
                    content_id(s, &pair.dest, pair.account.revision, 2);
                }
                s.store_message_batch(&pair.source, &[header(3)], 3)
                    .unwrap();
                content_id(s, &pair.source, pair.account.revision, 3);
                let db = &s.storage().db;
                let id: String = db
                    .query_row("SELECT id FROM messages WHERE uid=3", [], |r| r.get(0))
                    .unwrap();
                let m = s.body_identity(&id).unwrap();
                let plan = s.storage().original_plan(&m).unwrap();
                assert_eq!(plan.local.is_some(), same, "early={early}");
                let isolated: bool = db
                    .query_row(
                        "SELECT conflicted FROM message_provider_identities WHERE message_id=?1",
                        [&pair.ids[0]],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(isolated, !same);
            });
            assert_eq!(preview(core).present, u32::from(same));
        }
    }
}

const OTHER: &[u8] = b"Subject: Different\r\n\r\nAnother message";

fn refill(pair: &Pair) {
    put_landing(pair, OTHER)
}

fn put_landing(pair: &Pair, raw: &[u8]) {
    pair.core.with_accounts_for_test(|s| {
        let id = &pair.ids[0];
        let m = s.body_identity(id).unwrap();
        let blob = s.body_blobs().put(raw).unwrap();
        let doc = crate::mail::render::render_stored(raw, id, false).unwrap();
        assert!(s.body_begin(&m).unwrap());
        assert!(s.body_commit(&m, &blob, &doc).unwrap());
    });
}

#[tokio::test]
async fn a_damaged_disputed_hold_cannot_be_retried_with_another_original() {
    for arrive_again in [false, true] {
        let pair = Pair::new(false);
        let core = &pair.core;
        pair.save(&pair.dest).await;
        core.clear_folder_offline_cache(&pair.dest.folder_id)
            .await
            .unwrap();
        pair.land();
        let run = pair.start(&pair.dest);
        pair.register();
        let file = core.with_accounts_for_test(|s| {
            let digest: String = s
                .storage()
                .db
                .query_row(
                    "SELECT raw_sha256 FROM mail_backup_blob_holds WHERE disputed=1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            s.body_blobs().root_path().join(&digest[..2]).join(digest)
        });
        core.clear_folder_offline_cache(&pair.dest.folder_id)
            .await
            .unwrap();
        refill(&pair);
        std::fs::write(file, b"invalid").unwrap();
        drain_backup(core).await;
        assert_eq!(core.mail_backup_run(&run).unwrap().failed, 1);
        assert_eq!(
            count(core, "SELECT count(*) FROM mail_backup_blob_holds"),
            0
        );
        if arrive_again {
            core.clear_folder_offline_cache(&pair.dest.folder_id)
                .await
                .unwrap();
        }
        assert_eq!(
            count(
                core,
                "SELECT count(*) FROM mail_backup_items WHERE reason='corrupt'"
            ),
            1
        );
        assert_eq!(core.mail_backup_run(&run).unwrap().retryable, 0);
        assert!(core.retry_mail_backup(&run).is_err());
        if arrive_again {
            refill(&pair);
        }
        drain_backup(core).await;
        assert!(core.retry_mail_backup(&run).is_err());
        assert_eq!(core.mail_backup_run(&run).unwrap().saved, 0);
        assert_eq!(count(core, "SELECT count(*) FROM mail_backup_links"), 0);
        assert_eq!(
            count(
                core,
                "SELECT count(*) FROM mail_backup_items WHERE reason='corrupt'"
            ),
            1
        );
        assert_eq!(count(core, "SELECT count(*) FROM mail_backup_copies"), 1);
        assert_eq!(preview(core).present, 0);
    }
}

#[tokio::test]
async fn restore_before_saving_the_landing_reserves_the_confirmed_delivery() {
    let pair = Pair::new(true);
    let core = &pair.core;
    pair.save(&pair.dest).await;
    core.confirm_backup_cleanup("owner", trash(&preview(core)))
        .unwrap();
    finish_cleanup(core);
    let batch = latest(core);
    let run = pair.start(&pair.source);
    pair.register();
    for folder in [&pair.source, &pair.dest] {
        core.clear_folder_offline_cache(&folder.folder_id)
            .await
            .unwrap();
    }
    pair.land();
    restore(core, &batch);
    assert_eq!(count(core, "SELECT count(*) FROM mail_backup_links"), 0);
    drain_backup(core).await;
    assert_saved(core, &run, 1, 0);
    assert_eq!(count(core, "SELECT count(*) FROM mail_backup_copies"), 1);
    assert_eq!(preview(core).present, 1);
}

#[tokio::test]
async fn a_late_original_rechecks_the_confirmed_destination_before_restore() {
    for same in [true, false] {
        let pair = Pair::new(false);
        let core = &pair.core;
        pair.save(&pair.dest).await;
        core.confirm_backup_cleanup("owner", trash(&preview(core)))
            .unwrap();
        finish_cleanup(core);
        let batch = latest(core);
        for folder in [&pair.source, &pair.dest] {
            core.clear_folder_offline_cache(&folder.folder_id)
                .await
                .unwrap();
        }
        pair.land();
        let run = pair.start(&pair.dest);
        pair.register();
        if same {
            refill(&pair);
        } else {
            core.with_accounts_for_test(|s| {
                let id = &pair.ids[0];
                let m = s.body_identity(id).unwrap();
                let blob = s.body_blobs().put(MAIL).unwrap();
                let doc = crate::mail::render::render_stored(MAIL, id, false).unwrap();
                assert!(s.body_begin(&m).unwrap());
                assert!(s.body_commit(&m, &blob, &doc).unwrap());
            });
        }
        drain_backup(core).await;
        pair.check(&run, same);
        restore(core, &batch);
        assert_eq!(latest(core).existing, u32::from(same));
        assert_eq!(
            count(core, "SELECT count(*) FROM mail_backup_copies"),
            if same { 1 } else { 2 }
        );
        assert_eq!(preview(core).present, u32::from(same));
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Library {
    Active,
    RestoreFirst,
    RestoreLast,
}

async fn late_delivery(source: bool, library: Library, same: bool, registered: bool) {
    use sha2::Digest;
    let pair = Pair::new(false);
    let core = &pair.core;
    let saved = if source { &pair.source } else { &pair.dest };
    core.with_accounts_for_test(|s| content_id(s, &pair.dest, pair.account.revision, 2));
    pair.save(saved).await;
    let batch = if library != Library::Active {
        core.confirm_backup_cleanup("owner", trash(&preview(core)))
            .unwrap();
        finish_cleanup(core);
        Some(latest(core))
    } else {
        None
    };
    for folder in [&pair.source, &pair.dest] {
        core.clear_folder_offline_cache(&folder.folder_id)
            .await
            .unwrap();
    }
    pair.land();
    if library == Library::RestoreFirst {
        restore(core, batch.as_ref().unwrap());
    }
    let start = || {
        let run = pair.start(&pair.dest);
        pair.register();
        run
    };
    let run = registered.then(start);
    put_landing(&pair, if same == source { MAIL } else { OTHER });
    core.with_accounts_for_test(|s| {
        s.store_message_batch(&pair.source, &[header(3)], 3)
            .unwrap();
        content_id(s, &pair.source, pair.account.revision, 3);
        let id: String = s
            .storage()
            .db
            .query_row("SELECT id FROM messages WHERE uid=3", [], |r| r.get(0))
            .unwrap();
        let m = s.body_identity(&id).unwrap();
        assert_eq!(
            s.storage().original_plan(&m).unwrap().local.is_some(),
            same,
            "{library:?} source={source}"
        );
    });
    let run = run.unwrap_or_else(start);
    core.clear_folder_offline_cache(&pair.dest.folder_id)
        .await
        .unwrap();
    drain_backup(core).await;
    pair.check(&run, same);
    if library == Library::RestoreLast {
        restore(core, batch.as_ref().unwrap());
    }
    let n = if same { 1 } else { 2 };
    assert_eq!(
        count(
            core,
            "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NULL"
        ),
        n,
        "{library:?} source={source} registered={registered}"
    );
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
    let p = preview(core);
    assert_eq!((p.present, p.unknown), if same { (1, 0) } else { (0, 2) });
    if !same {
        core.with_accounts_for_test(|s|{
            let db=&s.storage().db;
            for (i,raw) in [MAIL,OTHER].into_iter().enumerate(){
                let (digest,size,path,uid):(String,u32,String,u32)=db.query_row(
                    "SELECT c.raw_sha256,c.raw_size,h.folder_path,h.uid FROM mail_backup_copies c
                     JOIN mail_backup_memberships h ON h.copy_id=c.id WHERE c.original_id=?1 AND h.original_id=?1",
                    [&pair.ids[i]],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
                assert_eq!(digest,format!("{:x}",sha2::Sha256::digest(raw)));
                assert_eq!(size as usize,raw.len());
                assert_eq!((path.as_str(),uid),if source && i==0 {("INBOX",1)}else{("Work",2)});
            }
        });
        assert_eq!(
            count(core, "SELECT count(*) FROM mail_backup_memberships"),
            2
        );
    }
}

#[tokio::test]
async fn transferred_target_cache_does_not_preempt_a_missing_source() {
    transferred_cache(false).await;
}

#[tokio::test]
async fn backing_up_a_transferred_cache_cannot_discard_the_late_source() {
    transferred_cache(true).await;
}

async fn transferred_cache(save_cache: bool) {
    let pair = Pair::new(false);
    let core = &pair.core;
    pair.save(&pair.dest).await;
    core.clear_folder_offline_cache(&pair.source.folder_id)
        .await
        .unwrap();
    pair.land();
    if save_cache {
        let early = pair.start(&pair.dest);
        drain_backup(core).await;
        assert_saved(core, &early, 1, 0);
    }
    core.clear_folder_offline_cache(&pair.dest.folder_id)
        .await
        .unwrap();
    let run = pair.start(&pair.dest);
    pair.register();
    put_landing(&pair, MAIL);
    drain_backup(core).await;
    pair.check(&run, false);
    assert_eq!(
        count(
            core,
            "SELECT count(DISTINCT raw_sha256) FROM mail_backup_copies"
        ),
        2
    );
    assert_eq!(preview(core).unknown, 2);
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_memberships"),
        2
    );
    core.with_accounts_for_test(|s|{
        use sha2::Digest;
        for (id,raw) in pair.ids.iter().zip([MAIL,OTHER]){
            let digest:String=s.storage().db.query_row(
                "SELECT raw_sha256 FROM mail_backup_copies c JOIN mail_backup_memberships h ON c.id=h.copy_id
                 WHERE c.original_id=?1 AND h.original_id=?1 AND h.uid=2 AND h.folder_path='Work' AND c.conflict_key IS NOT NULL",
                [id],|r|r.get(0)).unwrap();
            assert_eq!(digest,format!("{:x}",sha2::Sha256::digest(raw)));
        }
    });
}

#[tokio::test]
async fn a_transferred_hold_and_a_late_source_settle_under_their_own_ids() {
    let pair = Pair::new(false);
    let core = &pair.core;
    pair.save(&pair.dest).await;
    core.clear_folder_offline_cache(&pair.source.folder_id)
        .await
        .unwrap();
    pair.land();
    let first = pair.start(&pair.dest);
    pair.register();
    core.clear_folder_offline_cache(&pair.dest.folder_id)
        .await
        .unwrap();
    put_landing(&pair, MAIL);
    drain_backup(core).await;
    pair.check(&first, false);
    let late = pair.start(&pair.dest);
    drain_backup(core).await;
    pair.check(&late, false);
    assert_eq!(
        count(
            core,
            "SELECT count(DISTINCT raw_sha256) FROM mail_backup_copies"
        ),
        2
    );
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_held_positions"),
        0
    );
    assert_eq!(preview(core).unknown, 2);
}

#[tokio::test]
async fn late_delivery_after_target_restore() {
    late_delivery(false, Library::RestoreFirst, false, true).await;
}

#[tokio::test]
async fn late_delivery_after_source_cleanup() {
    late_delivery(true, Library::RestoreLast, false, true).await;
}

#[tokio::test]
async fn late_delivery_independent_of_library_and_registration_order() {
    for library in [Library::Active, Library::RestoreFirst, Library::RestoreLast] {
        for source in [false, true] {
            for registered in [true, false] {
                for same in [false, true] {
                    late_delivery(source, library, same, registered).await;
                }
            }
        }
    }
}

#[tokio::test]
async fn move_conflict_vetoes_a_new_sync_hit_and_a_preexisting_expiry_receipt() {
    for before in [true, false] {
        let pair = Pair::new(true);
        let core = &pair.core;
        pair.save(&pair.source).await;
        core.confirm_backup_cleanup("owner", trash(&preview(core)))
            .unwrap();
        finish_cleanup(core);
        let batch = latest(core);
        execute(
            core,
            "UPDATE mail_backup_retention SET days=7,version=version+1,effective_at='2024-01-01T00:00:00.000Z'",
        );
        let conflict = || {
            execute(
                core,
                "INSERT INTO mail_backup_move_conflicts(message_id,source_id,content_version) SELECT message_id,source_id,t.content_version FROM mail_backup_trash_links t JOIN mail_backup_copies c ON c.id=t.copy_id",
            )
        };
        let due = "2099-01-08T00:00:00.000Z";
        if before {
            conflict();
        }
        core.with_accounts_for_test(|s| {
            use crate::storage::backup::cleanup::evidence::Observation;
            let mut obs = Observation::begin(s.storage(), &pair.source, due.into()).unwrap();
            obs.flags(&[1], &[(1, vec![])]);
            obs.finish_imap(s.storage(), &pair.source, false, &[1])
                .unwrap();
        });
        assert_eq!(
            count(core, "SELECT count(*) FROM mail_backup_expiry_evidence"),
            u32::from(!before)
        );
        if !before {
            conflict();
        }
        {
            let reader = core.read_accounts().unwrap();
            core.expire_backups_at(reader.storage(), due).unwrap();
        }
        assert_eq!(latest(core).remaining, 1);
        restore(core, &batch);
        assert_eq!(preview(core).unknown, 1);
        assert_eq!(count(core, "SELECT count(*) FROM mail_backup_links"), 0);
    }
}

async fn move_while_held(remove_folder: bool, register_first: bool) {
    let pair = Pair::new(false);
    let core = &pair.core;
    pair.save(&pair.source).await;
    for folder in [&pair.source, &pair.dest] {
        core.clear_folder_offline_cache(&folder.folder_id)
            .await
            .unwrap();
    }
    pair.land();
    let start = || {
        let run = pair.start(&pair.dest);
        pair.register();
        run
    };
    let run = register_first.then(start);
    refill(&pair);
    let run = run.unwrap_or_else(start);
    assert_eq!(
        count(
            core,
            "SELECT count(*) FROM mail_backup_held_positions WHERE uid=2 AND folder_path='Work'"
        ),
        1
    );
    core.with_accounts_for_test(|s| {
        if remove_folder {
            assert_eq!(
                s.storage()
                    .db
                    .execute("DELETE FROM folders WHERE id=?1", [&pair.dest.folder_id])
                    .unwrap(),
                1
            );
        } else {
            move_to_uid(s, &pair.account, &pair.ids[0], &pair.source.folder_id, 3);
        }
    });
    drain_backup(core).await;
    pair.check(&run, false);
    assert_eq!(
        count(
            core,
            "SELECT count(DISTINCT raw_sha256) FROM mail_backup_copies"
        ),
        2
    );
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_memberships"),
        2
    );
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_held_positions"),
        0
    );
    core.with_accounts_for_test(|s|{
        let db=&s.storage().db;
        for (i,(path,raw)) in [("INBOX",MAIL),("Work",OTHER)].into_iter().enumerate(){
            use sha2::Digest;
            let digest:String=db.query_row("SELECT raw_sha256 FROM mail_backup_copies c JOIN mail_backup_memberships h ON h.copy_id=c.id
                WHERE c.original_id=?1 AND h.original_id=?1 AND h.folder_path=?2 AND h.uid=?3 AND c.conflict_key IS NOT NULL",
                rusqlite::params![pair.ids[i],path,i as u32+1],|r|r.get(0)).unwrap();
            assert_eq!(digest,format!("{:x}",sha2::Sha256::digest(raw)));
        }
    });
}
#[tokio::test]
async fn a_disputed_hold_keeps_its_target_across_a_second_move() {
    for first in [true, false] {
        move_while_held(false, first).await;
    }
}
#[tokio::test]
async fn a_disputed_hold_keeps_its_target_when_the_folder_disappears() {
    for first in [true, false] {
        move_while_held(true, first).await;
    }
}
#[tokio::test]
async fn restoring_both_frozen_deliveries_is_order_independent() {
    for target_first in [true, false] {
        restore_matched_pair(target_first, false).await;
    }
}

#[tokio::test]
async fn restoring_both_deliveries_cannot_recreate_a_deleted_position() {
    for target_first in [true, false] {
        restore_matched_pair(target_first, true).await;
    }
}

async fn restore_matched_pair(target_first: bool, removed: bool) {
    let pair = Pair::new(true);
    let core = &pair.core;
    let freeze = || {
        core.confirm_backup_cleanup("owner", trash(&preview(core)))
            .unwrap();
        finish_cleanup(core);
        let b = latest(core);
        assert_eq!(b.remaining, 1);
        b
    };
    pair.save(&pair.source).await;
    let source = freeze();
    pair.save(&pair.dest).await;
    let target = freeze();
    for folder in [&pair.source, &pair.dest] {
        core.clear_folder_offline_cache(&folder.folder_id)
            .await
            .unwrap();
    }
    pair.land();
    let (first, second) = if target_first {
        (&target, &source)
    } else {
        (&source, &target)
    };
    if removed {
        execute(core, "DELETE FROM messages");
    }
    restore(core, first);
    restore(core, second);
    let risk = preview(core);
    assert_eq!(
        (risk.present, risk.unknown),
        if removed { (0, 1) } else { (1, 0) }
    );
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_links"),
        u32::from(!removed)
    );
    if !removed {
        let mut req = selection(core, &pair.account.id);
        req.folder_ids = vec![pair.dest.folder_id.clone()];
        let coverage = core.preview_mail_backup(req).unwrap();
        assert_eq!(
            (
                coverage.positions,
                coverage.protected,
                coverage.missing_membership,
                coverage.network_requests
            ),
            (1, 1, 0, 0)
        );
    }
    assert_eq!(count(core, "SELECT count(*) FROM mail_backup_copies"), 1);
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_deliveries"),
        2
    );
    assert_eq!(
        count(
            core,
            "SELECT count(DISTINCT original_id) FROM mail_backup_memberships"
        ),
        2
    );
    assert_eq!(
        count(
            core,
            "SELECT count(*) FROM mail_backup_cleanup_items WHERE result='existing'"
        ),
        1
    );
}

fn clean_only_copy(core: &MailxCore, purge_now: bool) {
    let scope = if purge_now { permanent(None) } else { all() };
    let p = core.preview_backup_cleanup("owner", scope).unwrap();
    assert_eq!(p.unknown + p.present, 1);
    let mut choice = if purge_now { purge(&p) } else { trash(&p) };
    choice.unknown = true;
    choice.count = 1;
    core.confirm_backup_cleanup("owner", choice).unwrap();
    finish_cleanup(core);
}

#[tokio::test]
async fn cleanup_follows_the_frozen_target_for_queued_and_claimed_work() {
    for purge_now in [false, true] {
        for working in [false, true] {
            for late in [false, true] {
                let pair = Pair::new(false);
                let core = &pair.core;
                pair.save(&pair.dest).await;
                core.clear_folder_offline_cache(&pair.source.folder_id)
                    .await
                    .unwrap();
                pair.land();
                let run = pair.start(&pair.dest);
                pair.register();
                core.clear_folder_offline_cache(&pair.dest.folder_id)
                    .await
                    .unwrap();
                if !late {
                    put_landing(&pair, MAIL);
                }
                let claim = working.then(|| {
                    core.with_accounts_for_test(|s| {
                        let c = runs::claim(&mut s.storage_mut().db).unwrap().unwrap();
                        let p = c.prepare(s.storage()).unwrap();
                        (c, p)
                    })
                });
                clean_only_copy(core, purge_now);
                if late {
                    put_landing(&pair, MAIL);
                }
                if let Some((c, p)) = claim {
                    core.with_accounts_for_test(|s| assert!(c.commit(s.storage_mut(), p).is_err()));
                }
                drain_backup(core).await;
                assert_eq!(
                    core.mail_backup_run(&run).unwrap().stopped,
                    1,
                    "permanent={purge_now} working={working} late={late}"
                );
                assert_eq!(
                    count(
                        core,
                        "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NULL"
                    ),
                    0
                );
                assert_eq!(
                    count(core, "SELECT count(*) FROM mail_backup_copies"),
                    u32::from(!purge_now)
                );
                assert_eq!(
                    count(core, "SELECT count(*) FROM mail_backup_blob_holds"),
                    0
                );
            }
        }
    }
}

#[tokio::test]
async fn cleaning_the_source_preserves_a_different_frozen_target() {
    for purge_now in [false, true] {
        for working in [false, true] {
            let pair = Pair::new(false);
            let core = &pair.core;
            pair.save(&pair.source).await;
            for folder in [&pair.source, &pair.dest] {
                core.clear_folder_offline_cache(&folder.folder_id)
                    .await
                    .unwrap();
            }
            pair.land();
            let run = pair.start(&pair.dest);
            pair.register();
            refill(&pair);
            core.clear_folder_offline_cache(&pair.dest.folder_id)
                .await
                .unwrap();
            let claim = working.then(|| {
                core.with_accounts_for_test(|s| {
                    let c = runs::claim(&mut s.storage_mut().db).unwrap().unwrap();
                    let p = c.prepare(s.storage()).unwrap();
                    (c, p)
                })
            });
            clean_only_copy(core, purge_now);
            if let Some((c, p)) = claim {
                core.with_accounts_for_test(|s| c.commit(s.storage_mut(), p).unwrap());
            }
            drain_backup(core).await;
            pair.check(&run, false);
            assert_eq!(
                count(
                    core,
                    "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NULL AND raw_size=37"
                ),
                1
            );
            assert_eq!(
                count(core, "SELECT count(*) FROM mail_backup_blob_holds"),
                0
            );
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Stage {
    BeforeRegistration,
    Queued,
    Claimed,
}

async fn remove_while_transferred(
    stage: Stage,
    cleanup: Option<bool>,
    clean_first: bool,
    tombstone: bool,
) {
    let pair = Pair::new(false);
    let core = &pair.core;
    pair.save(&pair.dest).await;
    core.clear_folder_offline_cache(&pair.source.folder_id)
        .await
        .unwrap();
    pair.land();
    let run = pair.start(&pair.dest);
    if !matches!(stage, Stage::BeforeRegistration) {
        pair.register();
    }
    let claim = matches!(stage, Stage::Claimed).then(|| {
        core.with_accounts_for_test(|s| {
            let claim = runs::claim(&mut s.storage_mut().db).unwrap().unwrap();
            let prepared = claim.prepare(s.storage()).unwrap();
            (claim, prepared)
        })
    });
    let clean = || {
        if let Some(permanent) = cleanup {
            clean_only_copy(core, permanent);
        }
    };
    if clean_first {
        clean();
    }
    core.with_accounts_for_test(|s| {
        let sql = if tombstone {
            "UPDATE messages SET remote_state='deleted' WHERE folder_id=?1"
        } else {
            "DELETE FROM folders WHERE id=?1"
        };
        assert_eq!(
            s.storage().db.execute(sql, [&pair.dest.folder_id]).unwrap(),
            1
        );
    });
    if !clean_first {
        clean();
    }
    if let Some((c, p)) = claim {
        core.with_accounts_for_test(|s| {
            assert_eq!(c.commit(s.storage_mut(), p).is_err(), cleanup.is_some())
        });
    }
    drain_backup(core).await;
    let result = core.mail_backup_run(&run).unwrap();
    assert_eq!(
        result.stopped,
        u64::from(cleanup.is_some()),
        "{stage:?} {cleanup:?} {clean_first} {tombstone}"
    );
    assert_eq!(
        count(
            core,
            "SELECT count(*) FROM mail_backup_copies WHERE trashed_at IS NULL"
        ),
        u32::from(cleanup.is_none())
    );
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_copies"),
        u32::from(cleanup != Some(true))
    );
    if cleanup.is_none() {
        assert_saved(core, &run, 1, 0);
        assert_eq!(
            count(
                core,
                "SELECT count(*) FROM mail_backup_copies WHERE raw_size=37"
            ),
            1
        );
    }
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_held_positions"),
        0
    );
    assert_eq!(
        count(core, "SELECT count(*) FROM mail_backup_held_moves"),
        0
    );
}

#[tokio::test]
async fn removing_the_folder_preserves_cleanup_of_transferred_cache() {
    for stage in [Stage::Queued, Stage::Claimed, Stage::BeforeRegistration] {
        for permanent in [false, true] {
            for first in [false, true] {
                remove_while_transferred(stage, Some(permanent), first, false).await;
            }
        }
    }
}

#[tokio::test]
async fn cleanup_before_registration_blocks_the_transferred_cache_after_removal() {
    remove_while_transferred(Stage::BeforeRegistration, Some(true), true, false).await;
}

#[tokio::test]
async fn removal_deduplicates_the_transferred_history_without_cleanup() {
    for stage in [Stage::Queued, Stage::Claimed, Stage::BeforeRegistration] {
        remove_while_transferred(stage, None, false, false).await;
    }
}

#[tokio::test]
async fn ordinary_tombstones_keep_the_transferred_delivery_fence() {
    for stage in [Stage::Queued, Stage::Claimed, Stage::BeforeRegistration] {
        remove_while_transferred(stage, Some(true), true, true).await;
    }
}

#[tokio::test]
async fn a_pending_transfer_survives_reopen_without_extending_its_owner() {
    for cleanup in [None, Some(true), Some(false)] {
        let pair = Pair::new(false);
        let core = &pair.core;
        pair.save(&pair.dest).await;
        core.clear_folder_offline_cache(&pair.source.folder_id)
            .await
            .unwrap();
        pair.land();
        let run = pair.start(&pair.dest);
        pair.register();
        core.with_accounts_for_test(|s| {
            assert!(runs::claim(&mut s.storage_mut().db).unwrap().is_some());
            s.storage()
                .db
                .execute("DELETE FROM folders WHERE id=?1", [&pair.dest.folder_id])
                .unwrap();
        });
        assert_eq!(
            count(core, "SELECT count(*) FROM mail_backup_held_moves"),
            1
        );
        drop(pair.core);
        let core = scheduling::managed(pair._root.path(), Arc::new(MemorySecrets::default()));
        core.recover_mail_backups().unwrap();
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_held_moves"),
            1
        );
        if let Some(permanent) = cleanup {
            clean_only_copy(&core, permanent);
        }
        drain_backup(&core).await;
        let result = core.mail_backup_run(&run).unwrap();
        assert_eq!(
            (result.saved, result.stopped),
            if cleanup.is_none() { (1, 0) } else { (0, 1) }
        );
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_copies"),
            u32::from(cleanup != Some(true))
        );
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_held_moves"),
            0
        );
        assert_eq!(
            count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
            0
        );
    }
}

async fn frozen_pair_after_removal(
    saved: Option<bool>,
    source_first: bool,
    tombstone: bool,
    reopen: bool,
) {
    let pair = Pair::new(true);
    let core = &pair.core;
    let run = match saved {
        Some(true) => {
            pair.save(&pair.source).await;
            pair.start(&pair.dest)
        }
        Some(false) => {
            pair.save(&pair.dest).await;
            pair.start(&pair.source)
        }
        None => {
            let mut req = selection(core, &pair.account.id);
            req.folder_ids = vec![pair.source.folder_id.clone(), pair.dest.folder_id.clone()];
            core.start_mail_backup(&Uuid::new_v4().to_string(), req)
                .unwrap()
        }
    };
    pair.register();
    for folder in [&pair.source, &pair.dest] {
        core.clear_folder_offline_cache(&folder.folder_id)
            .await
            .unwrap();
    }
    pair.land();
    core.with_accounts_for_test(|s| {
        let db = &s.storage().db;
        if saved.is_none() {
            db.execute(
                "UPDATE mail_backup_items SET original_at=CASE WHEN original_id=?1 THEN '2026-01-02' ELSE '2026-01-01' END WHERE run_id=?2",
                [&pair.ids[usize::from(!source_first)], &run],
            ).unwrap();
        }
        let sql = if tombstone {
            "UPDATE messages SET remote_state='deleted' WHERE folder_id=?1"
        } else {
            "DELETE FROM folders WHERE id=?1"
        };
        assert_eq!(db.execute(sql, [&pair.dest.folder_id]).unwrap(), 1);
    });
    let links = count(core, "SELECT count(*) FROM mail_backup_links");
    let core = if reopen {
        drop(pair.core);
        let core = scheduling::managed(pair._root.path(), Arc::new(MemorySecrets::default()));
        core.recover_mail_backups().unwrap();
        core
    } else {
        pair.core
    };
    if saved.is_none() {
        core.with_accounts_for_test(|s| {
            let claim = runs::claim(&mut s.storage_mut().db).unwrap().unwrap();
            assert_eq!(claim.original, pair.ids[usize::from(!source_first)]);
            let prepared = claim.prepare(s.storage()).unwrap();
            claim.commit(s.storage_mut(), prepared).unwrap();
        });
    }
    drain_backup(&core).await;
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_copies"),
        1,
        "saved={saved:?} source_first={source_first} tombstone={tombstone} reopen={reopen}"
    );
    assert_saved(
        &core,
        &run,
        if saved.is_none() { 2 } else { 1 },
        u64::from(saved.is_none()),
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(DISTINCT copy_id) FROM mail_backup_memberships"
        ),
        1
    );
    assert_eq!(
        count(
            &core,
            "SELECT count(DISTINCT original_id) FROM mail_backup_memberships"
        ),
        2
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_deliveries"),
        2
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_blob_holds"),
        0
    );
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_held_moves"),
        0
    );
    // The survivor can also have the confirmed landing position. Check the
    // frozen path of each original independently of that extra membership.
    core.with_accounts_for_test(|s| {
        for (id, (folder, uid)) in pair.ids.iter().zip([("INBOX", 1), ("Work", 2)]) {
            let found: bool = s
                .storage()
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM mail_backup_memberships h
                    JOIN mail_backup_copies c ON c.id=h.copy_id
                    WHERE h.original_id=?1 AND h.folder_path=?2 AND h.uid=?3
                      AND c.trashed_at IS NULL AND c.raw_size=?4 AND c.conflict_key IS NULL)",
                    rusqlite::params![id, folder, uid, MAIL.len() as i64],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(found, "missing original {id} at {folder}#{uid}");
        }
    });
    assert_eq!(
        count(&core, "SELECT count(*) FROM mail_backup_links"),
        if tombstone { links } else { 0 }
    );
}

#[tokio::test]
async fn a_frozen_target_finds_the_saved_source_after_folder_removal() {
    frozen_pair_after_removal(Some(true), false, false, false).await;
}

// Reopening immediately after drop may have to wait for background owners.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_frozen_originals_share_one_copy_after_removal_in_either_order() {
    for tombstone in [false, true] {
        for source_first in [true, false] {
            for reopen in [true, false] {
                frozen_pair_after_removal(None, source_first, tombstone, reopen).await;
                frozen_pair_after_removal(Some(source_first), source_first, tombstone, reopen)
                    .await;
            }
        }
    }
}
