//! Baseline for the shared (desktop) offline and folder-copy commands.
//! All four inboxes use the same bytes to exercise cross-account file sharing.
use super::*;
use crate::MailxCore;
use crate::accounts::{backend::MailBackend, types::RemoveAccountRequest};
use crate::storage::{
    pop3::{Pop3LedgerState, Pop3MessageStore},
    sequenced::{SequencedBody, SequencedMessage},
};
use crate::tools::{Grant, Principal, RequestContext, Tools};

const MAIL: &[u8] =
    b"From: sender@example.test\r\nSubject: Ownership\r\n\r\nShared synthetic bytes.\r\n";

fn create(service: &mut AccountService, backend: MailBackend) -> Account {
    let config = match backend {
        MailBackend::ImapSmtp => return create_account(service, "mirror"),
        MailBackend::Graph => {
            return crate::graph::tests::create_test_graph_account(
                service,
                &url::Url::parse("http://127.0.0.1:1/v1.0").unwrap(),
            );
        }
        MailBackend::Ews => {
            let mut value = config(json!({"kind":"direct"}));
            value.as_object_mut().unwrap().remove("imap");
            value.as_object_mut().unwrap().remove("smtp");
            value["emailAddress"] = json!("ews@example.test");
            value["backend"] = json!("ews");
            value["ews"] =
                json!({"url":"https://127.0.0.1:1/EWS/Exchange.asmx","username":"synthetic"});
            value
        }
        MailBackend::Pop3 => json!({
            "displayName":"POP3", "emailAddress":"pop@example.test", "backend":"pop3",
            "pop3":{"host":"127.0.0.1","port":110,"tls":"none","username":"pop","leaveOnServer":"keepForever"},
            "authentication":{"kind":"password","mode":"pop3","password":{"action":"replace","value":"synthetic"}},
            "route":{"kind":"direct"}
        }),
        MailBackend::Local => unreachable!(),
    };
    service
        .create(
            serde_json::from_value(json!({"requestId":Uuid::new_v4().to_string(),"config":config}))
                .unwrap(),
        )
        .unwrap()
}

fn seed_owned(service: &mut AccountService, account: &Account) -> (String, String) {
    let folder = service
        .mail_folders(&account.id)
        .unwrap()
        .into_iter()
        .find(|f| f.role == FolderRole::Inbox)
        .unwrap();
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now();
    let row = SequencedMessage {
        message_id: id.clone(),
        header: crate::sync::headers::parse_file_header(MAIL, now),
        body: Some(SequencedBody {
            blob: service.body_blobs().put(MAIL).unwrap(),
            rendered: crate::mail::render::render_stored(MAIL, &id, false).unwrap(),
        }),
        body_failure: None,
    };
    service
        .pop3_store_message(
            &account.id,
            &account.mailbox_source_id,
            &folder.id,
            Pop3MessageStore {
                ledger_id: None,
                uidl: "delivery".into(),
                uidl_kind: "uidl",
                size: Some(MAIL.len() as u64),
                message_id_header: None,
                state: Pop3LedgerState::Fetched,
            },
            row,
            &now.to_rfc3339(),
        )
        .unwrap();
    (folder.id, id)
}

fn seed_mirror(
    service: &mut AccountService,
    account: &Account,
    backend: MailBackend,
) -> (SyncTarget, String) {
    let generation = if backend == MailBackend::ImapSmtp {
        7
    } else {
        crate::mail::PROXY_GENERATION.get()
    };
    let target = seed_folder(service, account, 1, generation);
    let items = [("item-1".to_string(), Some("v1".to_string()))];
    match backend {
        MailBackend::Ews => {
            service.ews_assign(&target, &items).unwrap().unwrap();
        }
        MailBackend::Graph => {
            service.graph_assign(&target, &items).unwrap().unwrap();
        }
        MailBackend::ImapSmtp => (),
        _ => unreachable!(),
    }
    let id = seed_messages(service, &target, &[Some(MAIL.len() as u32)]).remove(0);
    let identity = service.body_identity(&id).unwrap();
    assert!(service.body_can_fetch_remote(&identity).unwrap());
    let before = service.offline_estimate(&target.folder_id).unwrap();
    assert_eq!(
        (
            before.pending,
            before.network_requests,
            before.estimated_bytes
        ),
        (1, 1, MAIL.len() as u64)
    );
    let blob = service.body_blobs().put(MAIL).unwrap();
    let rendered = crate::mail::render::render_stored(MAIL, &id, false).unwrap();
    assert!(service.body_begin(&identity).unwrap());
    assert!(service.body_commit(&identity, &blob, &rendered).unwrap());
    assert!(service.offline_mark_pinned(&id).unwrap());
    (target, id)
}

fn check_readable(core: &MailxCore, ids: &[String]) {
    core.with_accounts_for_test(|s| {
        for id in ids {
            let blob = s.export_message_blob(id).unwrap();
            assert_eq!(s.read_export_blob(&blob).unwrap(), MAIL);
        }
    });
}

#[test]
fn unavailable_original_cannot_be_repaired_or_published_as_a_copy() {
    let dir = TempDir::new().unwrap();
    let mut service = AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
    let account = create(&mut service, MailBackend::ImapSmtp);
    let (_, id) = seed_mirror(&mut service, &account, MailBackend::ImapSmtp);
    let identity = service.body_identity(&id).unwrap();
    let blob = service.export_message_blob(&id).unwrap();
    let files = service.body_blobs();
    let path = files.root_path().join(&blob.sha256[..2]).join(&blob.sha256);
    let held = dir.path().join("held");
    std::fs::rename(&path, &held).unwrap();
    assert!(files.read_for_reuse(&blob).unwrap().is_none());
    std::fs::create_dir(&path).unwrap();
    assert_eq!(
        files.read_for_reuse(&blob).unwrap_err().code,
        ErrorCode::StorageUnavailable
    );
    assert!(
        service
            .storage()
            .prepare_local_source(identity.clone())
            .is_err()
    );
    assert!(files.put(MAIL).is_err());
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(held, &path).unwrap();
    service.storage().prepare_local_source(identity).unwrap();
    assert_eq!(files.read_for_reuse(&blob).unwrap().unwrap(), MAIL);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_copies_survive_eviction_deletion_removal_and_reopen_for_each_backend() {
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
    let tools = Tools::new(core.clone(), String::new);
    let context = RequestContext::new(
        Principal::BuiltinAgent {
            run_id: "synthetic".into(),
        },
        Grant::mcp_default(),
        "copy",
    );
    let local = core.create_local_folder("INBOX", None).unwrap();
    let mut copies = Vec::new();
    let mut sources = Vec::new();
    let (imap, mut imap_requests) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(imap);
    let (ews, mut ews_requests) = mpsc::unbounded_channel();
    core.body_manager().set_test_ews_fetcher(ews);
    for backend in [
        MailBackend::ImapSmtp,
        MailBackend::Ews,
        MailBackend::Graph,
        MailBackend::Pop3,
    ] {
        let (account, folder, id, target) = core.with_accounts_for_test(|s| {
            let account = create(s, backend);
            if backend == MailBackend::Pop3 {
                let (folder, id) = seed_owned(s, &account);
                assert!(
                    !s.body_can_fetch_remote(&s.body_identity(&id).unwrap())
                        .unwrap()
                );
                (account, folder, id, None)
            } else {
                let (target, id) = seed_mirror(s, &account, backend);
                (account, target.folder_id.clone(), id, Some(target))
            }
        });
        let scope = core.mail_backup_scope(&account.id).unwrap();
        assert_eq!(scope.backend, backend.as_db_str());
        assert_eq!(scope.can_fetch_original, target.is_some());
        assert_eq!(scope.can_prefetch, target.is_some());
        assert!(scope.binding.is_none());
        assert_eq!(scope.folders.len(), 1);
        assert!(scope.folders[0].selected_by_default);
        scope
            .check_selection(
                &account.mailbox_source_id,
                None,
                std::slice::from_ref(&folder),
            )
            .unwrap();
        for invalid in [
            vec![],
            vec![local.id.clone()],
            vec![folder.clone(), folder.clone()],
        ] {
            assert!(
                scope
                    .check_selection(&account.mailbox_source_id, None, &invalid)
                    .is_err()
            );
        }
        assert!(
            scope
                .check_selection("stale", None, std::slice::from_ref(&folder))
                .is_err()
        );
        let preview = core
            .mail_backup_impact(&account.id, crate::BackupChange::ReplaceKeepingLocalFolders)
            .unwrap();
        assert_eq!((preview.originals, preview.unprotected), (1, 1));
        let estimate = core.folder_offline_estimate(&folder);
        if target.is_some() {
            let e = estimate.unwrap();
            assert_eq!((e.ready, e.network_requests), (1, 0));
            assert!(!e.keep_offline);
        } else {
            assert_eq!(estimate.unwrap_err().code, ErrorCode::Unsupported);
        }
        let saved = core
            .save_emails_to_local(std::slice::from_ref(&id), &local.id, false)
            .await
            .unwrap();
        assert_eq!(saved.copied_ids.len(), 1);
        copies.extend(saved.copied_ids);
        let saved = tools
            .call(
                &context,
                "mail_save_to_local",
                json!({"emailIds":[id],"targetFolderId":local.id}),
            )
            .unwrap();
        copies.push(saved["copiedEmailIds"][0].as_str().unwrap().into());
        let transfer = core.backup_folder_to_local(&folder, None).await.unwrap();
        assert_eq!(transfer.backed_up_count, 1, "{backend:?}");
        let destination = transfer.target_folder.unwrap();
        assert_ne!(destination.id, local.id);
        assert_ne!(destination.name, local.name);
        assert_eq!((destination.unread_count, destination.total_count), (1, 1));
        copies.push(core.with_accounts_for_test(|s| {
            s.list_emails(&EmailListQuery {
                folder_id: Some(destination.id),
                ..Default::default()
            })
            .unwrap()
            .items
            .remove(0)
            .id
        }));
        let mut mbox = Vec::new();
        let outcome = core
            .export_folder_mbox_streaming(&folder, None, |chunk| {
                mbox.extend(chunk);
                async { Ok(()) }
            })
            .await
            .unwrap();
        assert_eq!((outcome.exported_count, outcome.skipped_count), (1, 0));
        assert!(mbox.windows(MAIL.len()).any(|w| w == MAIL));
        sources.push((account, folder, id, target));
    }
    assert_eq!(copies.len(), 12);
    assert_eq!(
        copies
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        12
    );
    check_readable(&core, &copies);
    core.with_accounts_for_test(|s| {
        assert_eq!(s.offline_window_folders(None, None).unwrap().len(), 3);
        let counts = s
            .storage()
            .db
            .query_row(
                "SELECT COUNT(DISTINCT b.raw_sha256), COUNT(*),
                    SUM(m.body_retention='pinned'), SUM(m.body_retention='authoritative')
             FROM message_bodies b JOIN messages m ON m.id=b.message_id",
                [],
                |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, u32>(1)?,
                        r.get::<_, u32>(2)?,
                        r.get::<_, u32>(3)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(counts, (1, 16, 3, 13));
    });
    for (account, folder, id, target) in sources {
        core.with_accounts_for_test(|s| {
            s.offline_clear_folder(&folder).unwrap();
            if let Some(target) = target {
                assert!(s.export_message_blob(&id).is_err());
                assert_eq!(s.mark_deleted(&target, &[1]).unwrap(), Some(1));
            } else {
                let blob = s.export_message_blob(&id).unwrap();
                assert_eq!(s.read_export_blob(&blob).unwrap(), MAIL);
                let now = chrono::Utc::now();
                s.schedule_deletion(
                    std::slice::from_ref(&id),
                    false,
                    now,
                    chrono::Duration::zero(),
                )
                .unwrap();
                assert_eq!(
                    s.execute_local_deletions(&account.id, now)
                        .unwrap()
                        .moved_to_trash,
                    1
                );
            }
        });
        check_readable(&core, &copies);
        core.remove_account(RemoveAccountRequest {
            account_id: account.id,
            expected_revision: account.revision,
            confirm_authoritative_destroy: true,
        })
        .unwrap();
        assert!(core.get_email(&id).is_err());
        check_readable(&core, &copies);
    }
    assert!(imap_requests.try_recv().is_err());
    assert!(ews_requests.try_recv().is_err());
    drop(tools);
    drop(core);
    let reopened = open();
    check_readable(&reopened, &copies);
}

// Same RFC 5322 bytes, no trusted provider object key. Every uid is a
// separate delivery. Sharing the file must never reduce the item count.
fn seed_range(service: &mut AccountService, backend: MailBackend, count: u32) -> SyncTarget {
    let account = create(service, backend);
    seed_account_range(service, account, backend, count)
}
fn seed_account_range(
    service: &mut AccountService,
    account: Account,
    backend: MailBackend,
    count: u32,
) -> SyncTarget {
    let generation = if backend == MailBackend::ImapSmtp {
        7
    } else {
        crate::mail::PROXY_GENERATION.get()
    };
    let target = seed_folder(service, &account, 10000, generation);
    let mut header = crate::sync::headers::parse_file_header(MAIL, chrono::Utc::now());
    header.size = Some(MAIL.len() as u32);
    for start in (1..=count).step_by(200) {
        let end = count.min(start + 199);
        let items = (start..=end)
            .map(|n| (format!("item-{n}"), Some("v1".to_string())))
            .collect::<Vec<_>>();
        match backend {
            MailBackend::Ews => {
                service.ews_assign(&target, &items).unwrap().unwrap();
            }
            MailBackend::Graph => {
                service.graph_assign(&target, &items).unwrap().unwrap();
            }
            MailBackend::ImapSmtp => (),
            _ => unreachable!(),
        }
        let rows = (start..=end)
            .map(|uid| MessageRecord {
                uid,
                ..header.clone()
            })
            .collect::<Vec<_>>();
        service
            .store_message_batch(&target, &rows, end)
            .unwrap()
            .unwrap();
    }
    target
}

#[test]
#[ignore = "real-disk mirror samples with 30,900 independent deliveries"]
fn large_mirror_samples_distinguish_positions_cache_and_wire_requests() {
    for backend in [MailBackend::ImapSmtp, MailBackend::Ews, MailBackend::Graph] {
        for count in [300, 10000] {
            let dir = TempDir::new().unwrap();
            let mut service =
                AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
            let target = seed_range(&mut service, backend, count);
            let folder = &target.folder_id;
            let before = service.offline_estimate(folder).unwrap();
            assert_eq!((before.total, before.network_requests), (count, count));
            if count == 300 {
                assert!(!before.history_complete);
                continue;
            }
            let blob = service.body_blobs().put(MAIL).unwrap();
            let partial = service.body_blobs().put(&MAIL[..MAIL.len() - 10]).unwrap();
            let db = &service.storage().db;
            let partial_count = if backend == MailBackend::ImapSmtp {
                500
            } else {
                0
            };
            // Reserve the first 1,000 complete sources for a later independent
            // save. There are no backup records in this pre-upgrade fixture.
            for (lo, hi, raw, is_partial) in [
                (1, 4000, &blob, false),
                (4001, 4000 + partial_count, &partial, true),
            ] {
                let changed = db.execute(
                    "INSERT INTO message_bodies(message_id,raw_sha256,raw_size,sanitizer_version,
                    links,remote_images_blocked,truncated,fetched_at,is_partial)
                    SELECT id,?4,?5,1,'[]',0,0,received_at,?6 FROM messages
                    WHERE folder_id=?1 AND uid BETWEEN ?2 AND ?3",
                    rusqlite::params![folder, lo, hi, raw.sha256, i64::try_from(raw.size).unwrap(), is_partial],
                ).unwrap();
                assert_eq!(changed, (hi - lo + 1) as usize);
            }
            db.execute(
                "UPDATE messages SET body_state='ready' WHERE folder_id=?1 AND uid<=?2",
                rusqlite::params![folder, 4000 + partial_count],
            )
            .unwrap();
            let after = service.offline_estimate(folder).unwrap();
            assert_eq!(
                (
                    after.total,
                    after.ready,
                    after.fetch_positions,
                    after.network_requests
                ),
                (10000, 0, 6000, 6000)
            );
            assert_eq!(after.estimated_bytes, 6000 * MAIL.len() as u64);
            assert_eq!(service.body_blobs().read(&blob).unwrap(), MAIL);
        }
    }
}

fn bind_backup(s: &mut AccountService, account: &Account) -> crate::BackupBinding {
    let db = &s.storage().db;
    let collection = Uuid::new_v4().to_string();
    let source = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO mail_backup_collections VALUES(?1,'t')",
        [&collection],
    )
    .unwrap();
    db.execute("INSERT INTO mail_backup_sources(id,collection_id,account_id,mailbox_source_id,backend,display_name,address,attached_at)
        SELECT ?1,?2,id,mailbox_source_id,coalesce(protocol_kind,mail_backend),display_name,email_address,'t'
        FROM accounts WHERE id=?3",rusqlite::params![source,collection,account.id]).unwrap();
    crate::BackupBinding {
        collection_id: collection,
        source_id: source,
        version: 1,
    }
}

fn save_prepared(
    core: &MailxCore,
    prepared: &crate::storage::backup::save::Prepared,
) -> Result<crate::storage::backup::save::ResultCopy, crate::AppError> {
    core.with_accounts_for_test(|s| {
        let files = s.body_blobs();
        crate::storage::with_durable_synchronous_mut(&mut s.storage_mut().db, |db| {
            let tx = db.transaction()?;
            let result = prepared.publish(&tx, &files, None)?;
            tx.commit()?;
            Ok(result)
        })
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_backups_survive_removal_for_all_sources_and_rebuild_from_local_bytes() {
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
    let mut copies = Vec::new();
    for backend in [
        MailBackend::ImapSmtp,
        MailBackend::Ews,
        MailBackend::Graph,
        MailBackend::Pop3,
    ] {
        let (account, binding, id) = core.with_accounts_for_test(|s| {
            let account = create(s, backend);
            let id = if backend == MailBackend::Pop3 {
                seed_owned(s, &account).1
            } else {
                seed_mirror(s, &account, backend).1
            };
            let binding = bind_backup(s, &account);
            (account, binding, id)
        });
        let prepare = || {
            let reader = core.read_accounts().unwrap();
            let db = reader.storage();
            db.prepare_backup(db.body_identity(&id).unwrap(), binding.clone(), None)
                .unwrap()
        };
        let first = prepare();
        let concurrent = prepare();
        let run_sql =
            |sql: &str| core.with_accounts_for_test(|s| s.storage().db.execute_batch(sql).unwrap());
        run_sql(
            "CREATE TRIGGER fail_backup BEFORE INSERT ON mail_backup_memberships BEGIN SELECT RAISE(ABORT,'injected'); END;",
        );
        assert!(save_prepared(&core, &first).is_err());
        run_sql("DROP TRIGGER fail_backup;");
        assert_eq!(
            core.mail_backup_impact(&account.id, crate::BackupChange::Remove)
                .unwrap()
                .protected,
            0
        );
        let result = save_prepared(&core, &first).unwrap();
        assert!(result.complete);
        assert_ne!(result.id, id);
        assert_eq!(save_prepared(&core, &concurrent).unwrap().id, result.id);
        core.with_accounts_for_test(|s|{
            let db=&s.storage().db;
            let retention:String=db.query_row("SELECT body_retention FROM messages WHERE id=?1",[&id],|r|r.get(0)).unwrap();
            assert_eq!(retention,if backend==MailBackend::Pop3{"authoritative"}else{"pinned"});
            assert_eq!(db.query_row("SELECT count(*) FROM mail_backup_search_fts WHERE mail_backup_search_fts MATCH 'synthetic'",[],|r|r.get::<_,i64>(0)).unwrap(),copies.len() as i64 + 1);
            assert_eq!(db.query_row("SELECT count(*) FROM messages",[],|r|r.get::<_,i64>(0)).unwrap(),1);
            if backend==MailBackend::Pop3 {
                let ledger=||s.storage().pop3_ledger(&account.id,&account.mailbox_source_id).unwrap().len();
                let count=ledger();
                db.execute_batch("SAVEPOINT remove_backup").unwrap();
                db.execute("DELETE FROM mail_backup_copies WHERE id=?1",[&result.id]).unwrap();
                assert_eq!(ledger(),count);
                assert_eq!(s.read_export_blob(&s.export_message_blob(&id).unwrap()).unwrap(),MAIL);
                db.execute_batch("ROLLBACK TO remove_backup; RELEASE remove_backup;").unwrap();
            }
        });
        let impact = core
            .mail_backup_impact(&account.id, crate::BackupChange::Remove)
            .unwrap();
        assert_eq!(impact.protected, 1);
        core.remove_account_checked(
            RemoveAccountRequest {
                account_id: account.id,
                expected_revision: account.revision,
                confirm_authoritative_destroy: true,
            },
            Some(impact.confirmation),
        )
        .unwrap();
        assert!(save_prepared(&core, &first).is_err());
        copies.push((binding.collection_id, result.id));
    }
    core.with_accounts_for_test(|s|s.storage().db.execute_batch("UPDATE mail_backup_copies SET render_version=0;DELETE FROM mail_backup_search_docs").unwrap());
    drop(core);
    let core = open();
    let (_sender, stop) = tokio::sync::watch::channel(false);
    assert!(!core.step_backup_index(&stop).unwrap());
    for (collection, id) in copies {
        assert!(core.read_backup_copy("wrong", &id, 1).is_err());
        let copy = core.read_backup_copy(&collection, &id, 2).unwrap();
        assert!(copy.complete);
        assert_eq!(copy.version, 2);
        assert_eq!(copy.raw, MAIL);
        assert!(core.read_backup_copy(&collection, &id, 1).is_err());
    }
    assert_eq!(core.read_accounts().unwrap().storage().db.query_row("SELECT count(*) FROM mail_backup_search_fts WHERE mail_backup_search_fts MATCH 'synthetic'",[],|r|r.get::<_,i64>(0)).unwrap(),4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backup_special_mime_keeps_raw_and_distinguishes_incomplete_and_encrypted_messages() {
    use crate::mail::render;
    let dir = TempDir::new().unwrap();
    let core = MailxCore::open(
        dir.path(),
        Arc::new(MemorySecrets::default()),
        Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    let (account, binding, target, first) = core.with_accounts_for_test(|s| {
        let account = create(s, MailBackend::ImapSmtp);
        let (target, id) = seed_mirror(s, &account, MailBackend::ImapSmtp);
        let binding = bind_backup(s, &account);
        (account, binding, target, id)
    });
    let prepare = || {
        let reader = core.read_accounts().unwrap();
        let store = reader.storage();
        store.prepare_backup(store.body_identity(&first).unwrap(), binding.clone(), None)
    };
    let files = core.with_accounts_for_test(|s| s.body_blobs());
    let sql =
        |query: &str| core.with_accounts_for_test(|s| s.storage().db.execute_batch(query).unwrap());
    let replace = |raw: &[u8]| {
        let file = files.put(raw).unwrap();
        core.with_accounts_for_test(|s|{
            let db=&s.storage().db;
            db.execute("UPDATE message_bodies SET raw_sha256=?1,raw_size=?2,is_partial=0,sanitizer_version=0",rusqlite::params![file.sha256,file.size as i64]).unwrap();
            db.execute("INSERT INTO message_versions(message_id,content_version) VALUES(?1,1)
                ON CONFLICT(message_id) DO UPDATE SET content_version=content_version+1",[&first]).unwrap();
        });
        file
    };
    files.inject_failure("cached_sync");
    assert!(prepare().is_err());
    sql("UPDATE message_bodies SET is_partial=1");
    assert!(prepare().is_err());
    let empty = b"From: a@example.test\r\nSubject: Empty\r\n\r\n";
    replace(empty);
    let prepared = prepare().unwrap();
    let saved = save_prepared(&core, &prepared).unwrap();
    assert!(saved.complete);
    assert_eq!(
        core.read_backup_copy(&binding.collection_id, &saved.id, 1)
            .unwrap()
            .raw,
        empty
    );
    replace(empty);
    assert_eq!(
        save_prepared(&core, &prepare().unwrap()).unwrap().id,
        saved.id
    );
    let binary=b"From: a@example.test\r\nSubject: Binary\r\nMIME-Version: 1.0\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=check.bin\r\nContent-Transfer-Encoding: base64\r\n\r\nAP9BgA==\r\n";
    let file = replace(binary);
    assert!(save_prepared(&core, &prepared).is_err());
    let saved = save_prepared(&core, &prepare().unwrap()).unwrap();
    assert!(saved.complete);
    let part = || {
        core.read_accounts()
            .unwrap()
            .storage()
            .db
            .query_row(
                "SELECT part_index,size FROM mail_backup_parts WHERE copy_id=?1",
                [&saved.id],
                |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)),
            )
            .unwrap()
    };
    let (index, len) = part();
    assert_eq!(len, 4);
    let read = |version| core.read_backup_copy(&binding.collection_id, &saved.id, version);
    let raw = read(1).unwrap().raw;
    assert_eq!(raw, binary);
    assert_eq!(
        render::attachment_content(&raw, index as usize)
            .unwrap()
            .bytes,
        [0, 255, 65, 128]
    );
    let path = files.root_path().join(&file.sha256[..2]).join(&file.sha256);
    let held = dir.path().join("held");
    std::fs::rename(&path, &held).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(read(1).err().unwrap().code, ErrorCode::StorageUnavailable);
    std::fs::remove_dir(&path).unwrap();
    assert_eq!(read(2).err().unwrap().code, ErrorCode::StorageCorrupt);
    std::fs::write(&path, vec![0; binary.len()]).unwrap();
    assert_eq!(read(3).err().unwrap().code, ErrorCode::StorageCorrupt);
    assert!(files.put_download(b"wrong", Some(&file)).is_err());
    files.put_download(binary, Some(&file)).unwrap();
    sql("DELETE FROM mail_backup_parts; UPDATE mail_backup_copies SET render_version=0");
    assert_eq!(read(4).unwrap().version, 5);
    assert_eq!(part(), (index, len));
    let encrypted=b"From: a@example.test\r\nSubject: Envelope\r\n\r\n-----BEGIN PGP MESSAGE-----\r\n\r\nciphertextonly\r\n-----END PGP MESSAGE-----\r\n";
    replace(encrypted);
    let pgp = save_prepared(&core, &prepare().unwrap()).unwrap();
    assert!(pgp.complete);
    assert_eq!(
        core.read_backup_copy(&binding.collection_id, &pgp.id, 1)
            .unwrap()
            .raw,
        encrypted
    );
    assert!(core.read_accounts().unwrap().storage().db.query_row("SELECT json_extract(header_json,'$.encrypted') AND json_extract(header_json,'$.preview')='' AND NOT EXISTS(SELECT 1 FROM mail_backup_search_fts WHERE mail_backup_search_fts MATCH 'ciphertextonly') FROM mail_backup_copies WHERE id=?1",[pgp.id],|r|r.get::<_,bool>(0)).unwrap());
    let malformed =
        b"Subject: Broken\r\nContent-Type: multipart/mixed; boundary=absent\r\n\r\nnot a boundary";
    replace(malformed);
    let saved = save_prepared(&core, &prepare().unwrap()).unwrap();
    assert!(!saved.complete);
    let checked = core
        .read_backup_copy(&binding.collection_id, &saved.id, 1)
        .unwrap();
    assert_eq!(checked.raw, malformed);
    assert!(!checked.complete);
    assert_eq!(
        core.mail_backup_impact(&account.id, crate::BackupChange::Remove)
            .unwrap()
            .protected,
        0
    );
    let prepared = prepare().unwrap();
    core.with_accounts_for_test(|s| s.offline_clear_folder(&target.folder_id).unwrap());
    assert!(save_prepared(&core, &prepared).is_err());
}

fn selection(core: &MailxCore, account: &str) -> crate::BackupSelection {
    let scope = core.mail_backup_scope(account).unwrap();
    crate::BackupSelection {
        account_id: scope.account_id,
        mailbox_source_id: scope.mailbox_source_id,
        folder_ids: scope
            .folders
            .into_iter()
            .filter(|f| f.selected_by_default)
            .map(|f| f.id)
            .collect(),
        binding: scope.binding,
        since: None,
        time_zone: None,
    }
}

async fn drain_backup(core: &MailxCore) {
    let (_sender, stop) = tokio::sync::watch::channel(false);
    for _ in 0..350 {
        if !core.step_mail_backups(stop.clone()).await.unwrap() {
            return;
        }
    }
    panic!("manual backup did not finish");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_backup_snapshot_excludes_backfill_preserves_removed_items_and_rejects_old_leases() {
    use crate::storage::backup::runs;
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
    let target=core.with_accounts_for_test(|s|{
        let target=seed_range(s,MailBackend::ImapSmtp,300);
        let blob=s.body_blobs().put(MAIL).unwrap();
        let db=&s.storage().db;
        db.execute_batch("UPDATE messages SET uid=uid+1000;").unwrap();
        db.execute("INSERT INTO message_bodies(message_id,raw_sha256,raw_size,sanitizer_version,links,remote_images_blocked,truncated,fetched_at)
            SELECT id,?1,?2,0,'[]',0,0,'t' FROM messages WHERE uid<>1280",rusqlite::params![blob.sha256,blob.size as i64]).unwrap();
        db.execute("UPDATE messages SET body_state='ready' WHERE uid<>1280",[]).unwrap();
        target
    });
    let request = selection(&core, &target.account_id);
    let preview = core.preview_mail_backup(request.clone()).unwrap();
    assert_eq!(
        (preview.positions, preview.network_requests, preview.local),
        (300, 1, 299)
    );
    assert_eq!(preview.estimated_bytes, MAIL.len() as u64);
    assert!(selection(&core, &target.account_id).binding.is_none());
    let request_id = Uuid::new_v4().to_string();
    let start = || {
        core.start_mail_backup(&request_id, request.clone())
            .unwrap()
    };
    let run = start();
    assert_eq!(start(), run);
    let mut changed = request.clone();
    changed.folder_ids.push("another".into());
    assert_eq!(
        core.start_mail_backup(&request_id, changed)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    core.with_accounts_for_test(|s| {
        for _ in 0..2 {
            assert!(runs::register(&mut s.storage_mut().db).unwrap());
        }
        let mut header = crate::sync::headers::parse_file_header(MAIL, chrono::Utc::now());
        header.uid = 10;
        s.store_message_batch(&target, &[header], 1300)
            .unwrap()
            .unwrap();
        s.storage()
            .db
            .execute("DELETE FROM messages WHERE uid IN (1270,1280)", [])
            .unwrap();
    });
    drop(core);
    let core = open();
    let old = core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        runs::claim(db).unwrap().unwrap()
    });
    assert_eq!(core.mail_backup_run(&run).unwrap().registered, 300);
    core.recover_mail_backups().unwrap();
    assert!(
        !old.valid(&core.read_accounts().unwrap().storage().db)
            .unwrap()
    );
    drain_backup(&core).await;
    let result = core.mail_backup_run(&run).unwrap();
    assert_eq!(
        (
            result.registered,
            result.saved,
            result.failed,
            result.copies
        ),
        (300, 299, 1, 299)
    );
    assert_eq!(result.state, "partial");
    let failures = core.mail_backup_failures(&run, "").unwrap();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].reason, "missingOriginal");
    let source = core.mail_backup_sources().unwrap().remove(0);
    let mut query = crate::BackupQuery {
        collection_id: source.collection_id,
        source_id: source.source_id,
        source_version: source.source_version,
        folder_id: Some(target.folder_id.clone()),
        ..Default::default()
    };
    let snapshot = core.mail_backup_export_selection(query.clone()).unwrap();
    assert_eq!(snapshot.len(), 299);
    let mut observed = Vec::new();
    loop {
        let page = core.mail_backup_library(query.clone()).unwrap();
        assert!(page.items.len() <= 50);
        observed.extend(page.items.into_iter().map(|m| m.copy));
        query.cursor = page.next;
        if query.cursor.is_none() {
            break;
        }
        let mut changed = query.clone();
        changed.text = Some("unrelated".into());
        assert!(
            matches!(core.mail_backup_library(changed), Err(e) if e.code==ErrorCode::Validation)
        );
    }
    assert_eq!(observed, snapshot);
    query.source_version += 1;
    assert!(matches!(core.mail_backup_library(query), Err(e) if e.code==ErrorCode::NotFound));
    assert_eq!(core.start_mail_backup(&request_id, request).unwrap(), run);
    assert!(
        core.read_accounts()
            .unwrap()
            .storage()
            .db
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM mail_backup_blob_holds)
        AND NOT EXISTS(SELECT 1 FROM mail_backup_items WHERE uid=10)
        AND EXISTS(SELECT 1 FROM mail_backup_memberships WHERE uid=1270)
        AND NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_backup_pop3_date_unknown_cancel_replay_and_history_choice() {
    let dir = TempDir::new().unwrap();
    let core = MailxCore::open(
        dir.path(),
        Arc::new(MemorySecrets::default()),
        Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    let account = core.with_accounts_for_test(|s| create(s, MailBackend::Pop3));
    let begin = |request| {
        core.start_mail_backup(&Uuid::new_v4().to_string(), request)
            .unwrap()
    };
    let empty = begin(selection(&core, &account.id));
    drain_backup(&core).await;
    assert_eq!(core.mail_backup_run(&empty).unwrap().state, "empty");
    let (_, id) = core.with_accounts_for_test(|s| seed_owned(s, &account));
    let all = selection(&core, &account.id);
    let mut dated = all.clone();
    dated.since = Some("2026-01-01T00:00:00+08:00".into());
    dated.time_zone = Some("Asia/Shanghai".into());
    let preview = core.preview_mail_backup(dated.clone()).unwrap();
    assert_eq!((preview.unknown_date, preview.network_requests), (1, 0));
    let limited = begin(dated.clone());
    drain_backup(&core).await;
    let result = core.mail_backup_run(&limited).unwrap();
    assert_eq!((result.state.as_str(), result.unknown_date), ("partial", 1));
    core.with_accounts_for_test(|s| {
        s.storage()
            .db
            .execute(
                "INSERT INTO message_original_dates VALUES(?1,'2025-12-31T16:00:00.000Z','header')",
                [id],
            )
            .unwrap()
    });
    assert_eq!(
        core.preview_mail_backup(dated.clone()).unwrap().positions,
        1
    );
    let cancelled = begin(all.clone());
    core.cancel_mail_backup(&cancelled).unwrap();
    core.cancel_mail_backup(&cancelled).unwrap();
    let first = begin(dated);
    drain_backup(&core).await;
    assert_eq!(core.mail_backup_run(&cancelled).unwrap().saved, 0);
    assert_eq!(core.mail_backup_run(&first).unwrap().saved, 1);
    assert_eq!(core.preview_mail_backup(all.clone()).unwrap().protected, 1);
    let again = begin(all.clone());
    drain_backup(&core).await;
    assert_eq!(core.mail_backup_run(&again).unwrap().saved, 1);
    core.with_accounts_for_test(|s| {
        s.record_pop3_skipped(
            &account.id,
            &account.mailbox_source_id,
            Pop3MessageStore {
                ledger_id: None,
                uidl: "skipped".into(),
                uidl_kind: "uidl",
                size: None,
                message_id_header: None,
                state: Pop3LedgerState::BodySkipped,
            },
            &chrono::Utc::now().to_rfc3339(),
        )
        .unwrap()
    });
    let preview = core.preview_mail_backup(all.clone()).unwrap();
    assert_eq!(
        (
            preview.reception_gaps,
            preview.positions,
            preview.network_requests
        ),
        (1, 1, 0)
    );
    let pending = begin(all);
    let impact = core
        .mail_backup_impact(&account.id, crate::BackupChange::Remove)
        .unwrap();
    core.remove_account_checked(
        RemoveAccountRequest {
            account_id: account.id,
            expected_revision: account.revision,
            confirm_authoritative_destroy: true,
        },
        Some(impact.confirmation),
    )
    .unwrap();
    assert_eq!(core.mail_backup_run(&pending).unwrap().state, "cancelled");
    let next = core.with_accounts_for_test(|s| create(s, MailBackend::Pop3));
    let request = selection(&core, &next.id);
    assert!(
        core.preview_mail_backup(request.clone())
            .unwrap()
            .needs_choice
    );
    assert_eq!(
        core.start_mail_backup(&Uuid::new_v4().to_string(), request)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(
        core.read_accounts()
            .unwrap()
            .storage()
            .db
            .query_row("SELECT count(*) FROM mail_backup_copies", [], |r| r
                .get::<_, u32>(0))
            .unwrap(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_backup_claims_one_download_and_reuses_the_copy_after_eviction() {
    let dir = TempDir::new().unwrap();
    let core = MailxCore::open(
        dir.path(),
        Arc::new(MemorySecrets::default()),
        Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    let target = core.with_accounts_for_test(|s| seed_range(s, MailBackend::ImapSmtp, 1));
    let (connector, mut requests) = mpsc::unbounded_channel();
    core.body_manager().set_test_connector(connector);
    let begin = || {
        core.start_mail_backup(
            &Uuid::new_v4().to_string(),
            selection(&core, &target.account_id),
        )
        .unwrap()
    };
    let first = begin();
    let worker = tokio::spawn({
        let core = core.clone();
        async move { drain_backup(&core).await }
    });
    let reply = timeout(Duration::from_secs(5), requests.recv())
        .await
        .unwrap()
        .unwrap();
    let (session, release, server) = session_for(1, 7, 7, MAIL).await;
    assert!(reply.send(Ok(session)).is_ok());
    release.send(()).unwrap();
    server.await.unwrap();
    worker.await.unwrap();
    assert_eq!(core.mail_backup_run(&first).unwrap().saved, 1);
    core.with_accounts_for_test(|s|s.storage().db.execute_batch("DELETE FROM message_bodies;UPDATE messages SET body_state='missing',body_retention='cache';").unwrap());
    let second = begin();
    timeout(Duration::from_secs(5), drain_backup(&core))
        .await
        .unwrap();
    assert_eq!(core.mail_backup_run(&second).unwrap().saved, 1);
    assert!(requests.try_recv().is_err());
    let reader = core.read_accounts().unwrap();
    assert!(reader.storage().db.query_row("SELECT count(*)=1 AND NOT EXISTS(SELECT 1 FROM message_bodies) FROM mail_backup_copies",[],|r|r.get::<_,bool>(0)).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_backup_cancel_or_stop_between_prepare_and_commit_releases_only_its_own_hold() {
    use crate::storage::backup::runs;
    let dir = TempDir::new().unwrap();
    let core = MailxCore::open(
        dir.path(),
        Arc::new(MemorySecrets::default()),
        Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    let account = core.with_accounts_for_test(|s| {
        let a = create(s, MailBackend::Pop3);
        seed_owned(s, &a);
        a
    });
    let start = || {
        core.start_mail_backup(&Uuid::new_v4().to_string(), selection(&core, &account.id))
            .unwrap()
    };
    let run = start();
    let (_stop, shutdown) = tokio::sync::watch::channel(true);
    assert!(!core.step_mail_backups(shutdown).await.unwrap());
    assert_eq!(core.mail_backup_run(&run).unwrap().registered, 0);
    let claim = core.with_accounts_for_test(|s| {
        let db = &mut s.storage_mut().db;
        while runs::register(db).unwrap() {}
        runs::claim(db).unwrap().unwrap()
    });
    let prepared = claim
        .prepare(core.read_accounts().unwrap().storage())
        .unwrap();
    let second = start();
    core.with_accounts_for_test(|s| while runs::register(&mut s.storage_mut().db).unwrap() {});
    core.cancel_mail_backup(&run).unwrap();
    core.with_accounts_for_test(|s|{
        assert_eq!(claim.commit(s.storage_mut(),prepared).unwrap_err().code,ErrorCode::Conflict);
        assert!(s.storage().db.query_row("SELECT count(*)=1 AND NOT EXISTS(SELECT 1 FROM mail_backup_copies) FROM mail_backup_blob_holds",[],|r|r.get::<_,bool>(0)).unwrap());
    });
    drain_backup(&core).await;
    assert_eq!(core.mail_backup_run(&second).unwrap().saved, 1);
    assert_eq!(core.mail_backup_run(&run).unwrap().stopped, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_backup_after_cache_eviction_only_repairs_the_expected_bytes() {
    for correct in [false, true] {
        let dir = TempDir::new().unwrap();
        let core = MailxCore::open(
            dir.path(),
            Arc::new(MemorySecrets::default()),
            Handle::current(),
            Arc::new(|_: &crate::CoreEvent| {}),
        )
        .unwrap();
        let account = core.with_accounts_for_test(|s| {
            let a = create(s, MailBackend::ImapSmtp);
            seed_mirror(s, &a, MailBackend::ImapSmtp);
            a
        });
        let (connector, mut requests) = mpsc::unbounded_channel();
        core.body_manager().set_test_connector(connector);
        let begin = || {
            core.start_mail_backup(&Uuid::new_v4().to_string(), selection(&core, &account.id))
                .unwrap()
        };
        let first = begin();
        drain_backup(&core).await;
        assert_eq!(core.mail_backup_run(&first).unwrap().saved, 1);
        let path=core.with_accounts_for_test(|s| {
            let db=&s.storage().db;
            db.execute_batch("DELETE FROM message_bodies;UPDATE messages SET body_state='missing',body_retention='cache';").unwrap();
            let hash:String=db.query_row("SELECT raw_sha256 FROM mail_backup_copies",[],|r|r.get(0)).unwrap();
            s.body_blobs().root_path().join(&hash[..2]).join(hash)
        });
        std::fs::remove_file(&path).unwrap();
        let run = begin();
        let job = tokio::spawn({
            let core = core.clone();
            async move { drain_backup(&core).await }
        });
        let reply = timeout(Duration::from_secs(5), requests.recv())
            .await
            .unwrap()
            .unwrap();
        let (session, release, server) =
            session_for(1, 7, 7, if correct { MAIL } else { RAW }).await;
        assert!(reply.send(Ok(session)).is_ok());
        release.send(()).unwrap();
        server.await.unwrap();
        timeout(Duration::from_secs(5), job).await.unwrap().unwrap();
        let result = core.mail_backup_run(&run).unwrap();
        assert_eq!(
            (result.saved, result.failed),
            (u64::from(correct), u64::from(!correct))
        );
        if correct {
            assert_eq!(std::fs::read(&path).unwrap(), MAIL)
        } else {
            assert!(!path.exists())
        }
        assert!(requests.try_recv().is_err());
    }
}

mod backup_matrix;
