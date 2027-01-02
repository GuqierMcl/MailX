//! Independently count provider requests, delivery records and retained copies.
use super::*;
use crate::graph::tests::{MockReply, create_graph_account_expiring_at, spawn_mock_graph};
use crate::mail::BodyFailureCode;
use rusqlite::params;

fn fixture() -> (TempDir, MailxCore) {
    let root = TempDir::new().unwrap();
    let core = MailxCore::open(
        root.path(),
        Arc::new(MemorySecrets::default()),
        Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    (root, core)
}
fn begin(core: &MailxCore, id: &str) -> String {
    core.start_mail_backup(&Uuid::new_v4().to_string(), selection(core, id))
        .unwrap()
}
fn assert_saved(core: &MailxCore, run: &str, saved: u64, added: u64) {
    let status = core.mail_backup_run(run).unwrap();
    assert_eq!(
        (status.saved, status.added, status.failed),
        (saved, added, 0),
        "{status:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn graph_and_ews_only_use_current_item_and_never_fall_back_to_imap() {
    let (_dir, core) = fixture();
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
        let account = create_graph_account_expiring_at(s, &base, 1);
        let g = seed_folder(s, &account, 1, crate::mail::PROXY_GENERATION.get());
        s.graph_assign(&g, &[("current-id".into(), Some("change-1".into()))])
            .unwrap()
            .unwrap();
        seed_messages(s, &g, &[Some(MAIL.len() as u32)]);
        let e = seed_range(s, MailBackend::Ews, 1);
        s.storage()
            .db
            .execute_batch(
                "CREATE TEMP TABLE prior_ews AS SELECT * FROM ews_items; DELETE FROM ews_items",
            )
            .unwrap();
        (g, e)
    });
    let (connector, mut imap) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(connector);
    let (sender, mut ews) = mpsc::unbounded_channel();
    core.body_manager().set_test_ews_fetcher(sender);
    let preview = core
        .preview_mail_backup(selection(&core, &e.account_id))
        .unwrap();
    assert_eq!((preview.unavailable, preview.network_requests), (1, 0));
    let refused = begin(&core, &e.account_id);
    let saved = begin(&core, &g.account_id);
    timeout(Duration::from_secs(6), drain_backup(&core))
        .await
        .unwrap();
    assert_eq!(core.mail_backup_run(&refused).unwrap().failed, 1);
    assert_saved(&core, &saved, 1, 1);
    assert!(ews.try_recv().is_err() && imap.try_recv().is_err());
    core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .execute_batch("INSERT INTO ews_items SELECT * FROM prior_ews")
            .unwrap()
    });
    let saved = begin(&core, &e.account_id);
    let worker = tokio::spawn({
        let core = core.clone();
        async move { drain_backup(&core).await }
    });
    let (_, reply) = timeout(Duration::from_secs(6), ews.recv())
        .await
        .unwrap_or_else(|_| panic!("EWS failed: {:?}", core.mail_backup_failures(&saved, "")))
        .unwrap();
    reply.send(Ok(Some(MAIL.to_vec()))).unwrap();
    worker.await.unwrap();
    assert_saved(&core, &saved, 1, 1);
    core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .execute_batch("DELETE FROM message_bodies; UPDATE messages SET body_state='missing'")
            .unwrap()
    });
    for id in [&g.account_id, &e.account_id] {
        let repeat = begin(&core, id);
        drain_backup(&core).await;
        assert_saved(&core, &repeat, 1, 0);
    }
    let requests = graph.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.path.ends_with("/oauth/token"))
            .count(),
        1
    );
    assert!(
        requests
            .iter()
            .filter(|r| r.path.contains("$value"))
            .all(|r| r.headers["authorization"] == "Bearer fresh")
    );
    let paths = requests
        .iter()
        .filter(|r| r.path.contains("$value"))
        .map(|r| r.path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(paths.len(), 1);
    assert!(paths[0].contains("current-id"));
    assert!(ews.try_recv().is_err() && imap.try_recv().is_err());
    assert_eq!(core.mail_backup_sources().unwrap().len(), 2);
}

#[tokio::test]
async fn pop3_two_local_originals_one_header_and_a_separate_skip() {
    let (_dir, core) = fixture();
    let id = core.with_accounts_for_test(|s| {
        let account = create(s, MailBackend::Pop3);
        let (folder, _) = seed_owned(s, &account);
        let now = chrono::Utc::now();
        for uidl in ["second", "header", "skip"] {
            let full = uidl == "second";
            let ledger = Pop3MessageStore {
                ledger_id: None,
                uidl: uidl.into(),
                uidl_kind: "uidl",
                size: Some(if full {
                    MAIL.len() as u64
                } else {
                    crate::mail::render::MAX_MESSAGE_BYTES as u64 + 1
                }),
                message_id_header: None,
                state: if full {
                    Pop3LedgerState::Fetched
                } else {
                    Pop3LedgerState::BodySkipped
                },
            };
            if uidl == "skip" {
                s.record_pop3_skipped(
                    &account.id,
                    &account.mailbox_source_id,
                    ledger,
                    &now.to_rfc3339(),
                )
                .unwrap();
                continue;
            }
            let message_id = Uuid::new_v4().to_string();
            let row = SequencedMessage {
                body: full.then(|| SequencedBody {
                    blob: s.body_blobs().put(MAIL).unwrap(),
                    rendered: crate::mail::render::render_stored(MAIL, &message_id, false).unwrap(),
                }),
                message_id,
                header: crate::sync::headers::parse_file_header(MAIL, now),
                body_failure: (!full).then_some(BodyFailureCode::TooLarge),
            };
            s.pop3_store_message(
                &account.id,
                &account.mailbox_source_id,
                &folder,
                ledger,
                row,
                &now.to_rfc3339(),
            )
            .unwrap();
        }
        account.id
    });
    for expected in [2, 0] {
        let preview = core.preview_mail_backup(selection(&core, &id)).unwrap();
        assert_eq!(
            (
                preview.positions,
                preview.expected_copies,
                preview.unavailable,
                preview.reception_gaps,
                preview.network_requests
            ),
            (3, expected, 1, 1, 0)
        );
        let run = begin(&core, &id);
        drain_backup(&core).await;
        let result = core.mail_backup_run(&run).unwrap();
        assert_eq!(
            core.mail_backup_failures(&run, "").unwrap()[0].reason,
            "tooLarge"
        );
        assert_eq!(
            (
                result.registered,
                result.saved,
                result.copies,
                result.added,
                result.failed,
                result.reception_gaps
            ),
            (3, 2, 2, expected, 1, 1)
        );
    }
}

#[tokio::test]
async fn gmail_labels_share_one_copy_and_emailid_only_shares_bytes() {
    for gmail in [true, false] {
        let (_dir, core) = fixture();
        let account=core.with_accounts_for_test(|s|{
            let account=create_account_at(s,"alias",if gmail{"imap.gmail.com"}else{"imap.example.com"});
            let (target,ids)=seed(s,&account,&[Some(MAIL.len() as u32);3]);
            for (i,name) in [(1,"Work"),(2,"Contract")] {
                let folder=Uuid::new_v4().to_string();
                s.storage().db.execute("INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at,origin)
                SELECT ?2,account_id,mailbox_source_id,?3,?3,'other',1,'[]',1,1,synced_at,'remote' FROM folders WHERE id=?1",params![target.folder_id,folder,name]).unwrap();
                s.ensure_generation(&SyncTarget{folder_id:folder.clone(),..target.clone()},"2026-09-19").unwrap();
                s.storage().db.execute("UPDATE messages SET folder_id=?2 WHERE id=?1",[&ids[i],&folder]).unwrap();
            }
            s.storage().db.execute("INSERT INTO message_provider_identities(message_id,account_id,mailbox_source_id,kind,value) SELECT id,account_id,mailbox_source_id,?1,'900001' FROM messages",[if gmail{"gmail_message_id"}else{"imap_emailid"}]).unwrap();
            let m=s.body_identity(&ids[0]).unwrap();let blob=s.body_blobs().put(MAIL).unwrap();
            s.body_begin(&m).unwrap();s.body_commit(&m,&blob,&crate::mail::render::render_stored(MAIL,&ids[0],false).unwrap()).unwrap();account
        });
        let expected = if gmail { 1 } else { 3 };
        for added in [expected, 0] {
            let mut req = selection(&core, &account.id);
            req.folder_ids = core
                .mail_backup_scope(&account.id)
                .unwrap()
                .folders
                .into_iter()
                .map(|f| f.id)
                .collect();
            let preview = core.preview_mail_backup(req.clone()).unwrap();
            assert_eq!(
                (
                    preview.positions,
                    preview.expected_copies,
                    preview.network_requests
                ),
                (3, added, 0),
                "{preview:?}"
            );
            let run = core
                .start_mail_backup(&Uuid::new_v4().to_string(), req)
                .unwrap();
            drain_backup(&core).await;
            assert_saved(&core, &run, 3, added);
            let source = core.mail_backup_sources().unwrap().remove(0);
            assert_eq!((source.copies, source.folders.len()), (expected, 3));
        }
    }
}

mod history;
mod policy;
