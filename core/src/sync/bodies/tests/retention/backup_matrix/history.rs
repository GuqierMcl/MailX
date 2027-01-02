use super::*;
use crate::{BackupChange, BackupChoice, BackupPolicyAction, BackupPolicyUpdate};

fn add(core: &MailxCore) -> Account {
    core.with_accounts_for_test(|s| {
        let a = create(s, MailBackend::Pop3);
        seed_owned(s, &a);
        a
    })
}
fn remove(core: &MailxCore, a: &Account) {
    let impact = core
        .mail_backup_impact(&a.id, BackupChange::Remove)
        .unwrap();
    core.remove_account_checked(
        RemoveAccountRequest {
            account_id: a.id.clone(),
            expected_revision: a.revision,
            confirm_authoritative_destroy: true,
        },
        Some(impact.confirmation),
    )
    .unwrap();
}
fn choose(a: &Account) -> BackupChoice {
    BackupChoice {
        request_id: Uuid::new_v4().to_string(),
        account_id: a.id.clone(),
        mailbox_source_id: a.mailbox_source_id.clone(),
        previous_source_id: None,
        history: None,
    }
}

#[tokio::test]
async fn choosing_one_of_two_histories_is_idempotent_and_never_reuses_a_delivery() {
    let (_root, core) = fixture();
    let first = add(&core);
    let first_run = begin(&core, &first.id);
    drain_backup(&core).await;
    let original = core.mail_backup_run(&first_run).unwrap();
    remove(&core, &first);
    let second = add(&core);
    let fresh = choose(&second);
    let other = core.choose_mail_backup(fresh.clone()).unwrap();
    assert_ne!(other.collection_id, original.collection_id);
    assert_eq!(core.choose_mail_backup(fresh.clone()).unwrap(), other);
    begin(&core, &second.id);
    drain_backup(&core).await;
    remove(&core, &second);
    assert!(core.choose_mail_backup(fresh).is_err());
    let current = add(&core);
    let sources = core.mail_backup_sources().unwrap();
    let initial = selection(&core, &current.id);
    let scope = core.mail_backup_scope(&current.id).unwrap();
    let options = scope.destinations.unwrap();
    assert_eq!(options.candidates.len(), 2);
    assert_eq!(options.previous_source_id, None);
    assert!(
        core.start_mail_backup(&Uuid::new_v4().to_string(), initial.clone())
            .is_err()
    );
    assert!(
        core.update_mail_backup_policy(BackupPolicyUpdate {
            request_id: Uuid::new_v4().to_string(),
            version: 0,
            action: BackupPolicyAction::Enable,
            selection: initial.clone(),
            from_now: false
        })
        .is_err()
    );
    let history = options
        .candidates
        .into_iter()
        .find(|b| b.collection_id == original.collection_id)
        .unwrap();
    let mut request = choose(&current);
    request.history = Some(history.clone());
    let mut stale = request.clone();
    stale.history.as_mut().unwrap().version += 1;
    assert!(core.choose_mail_backup(stale).is_err());
    assert_eq!(core.mail_backup_sources().unwrap().len(), sources.len());
    let active = core.choose_mail_backup(request.clone()).unwrap();
    assert_eq!(active.collection_id, original.collection_id);
    assert_ne!(active.source_id, history.source_id);
    assert_eq!(core.choose_mail_backup(request.clone()).unwrap(), active);
    request.history = None;
    assert!(core.choose_mail_backup(request).is_err());
    assert!(core.choose_mail_backup(choose(&current)).is_err());
    assert!(
        core.start_mail_backup(&Uuid::new_v4().to_string(), initial)
            .is_err()
    );
    assert_eq!(core.mail_backup_policy(&current.id).unwrap().state, "off");
    let latest = selection(&core, &current.id);
    let preview = core.preview_mail_backup(latest.clone()).unwrap();
    assert_eq!(
        (preview.protected, preview.local, preview.network_requests),
        (0, 1, 0)
    );
    let active_source = core
        .mail_backup_sources()
        .unwrap()
        .into_iter()
        .find(|s| s.source_id == active.source_id)
        .unwrap();
    assert!(active_source.latest_run.is_none());
    assert_eq!(active_source.copies, 0);
    let new = begin(&core, &current.id);
    drain_backup(&core).await;
    assert_saved(&core, &new, 1, 1);
    let sources = core.mail_backup_sources().unwrap();
    assert_eq!(
        sources
            .iter()
            .filter(|s| s.collection_id == active.collection_id)
            .map(|s| s.copies)
            .sum::<u64>(),
        2
    );
    assert_eq!(sources.len(), 3);
    core.with_accounts_for_test(|s| {
        assert_eq!(
            s.storage()
                .db
                .query_row(
                    "SELECT count(DISTINCT raw_sha256) FROM mail_backup_copies",
                    [],
                    |r| r.get::<_, u32>(0)
                )
                .unwrap(),
            1
        );
    });
}
#[tokio::test]
#[ignore = "96,000 independent deliveries with real durable saves"]
async fn joined_history_scale() {
    let (_root, core) = fixture();
    let start = std::time::Instant::now();
    let mut total = 0;
    let mut group = None;
    for size in [56_000_u32, 40_000] {
        let a=core.with_accounts_for_test(|s|{
            let a=create(s,MailBackend::ImapSmtp);
            // Omit the subject to keep the separate conversation fallback
            // out of this test of identical, independent raw messages.
            let raw=b"From: sender@example.test\r\n\r\nRepeated original.\r\n";
            let target=seed_folder(s,&a,size,7);
            let mut header=crate::sync::headers::parse_file_header(raw,chrono::Utc::now());
            header.size=Some(raw.len() as u32);
            for lo in (1..=size).step_by(200){
                let end=(lo+199).min(size);
                let rows=(lo..=end).map(|uid|MessageRecord{uid,..header.clone()}).collect::<Vec<_>>();
                s.store_message_batch(&target,&rows,end).unwrap().unwrap();
            }
            let blob=s.body_blobs().put(raw).unwrap();
            let db=&s.storage().db;
            db.execute("INSERT INTO message_bodies(message_id,raw_sha256,raw_size,sanitizer_version,links,remote_images_blocked,truncated,fetched_at)
                SELECT id,?1,?2,1,'[]',0,0,received_at FROM messages WHERE account_id=?3",params![blob.sha256,blob.size as i64,a.id]).unwrap();
            db.execute("UPDATE messages SET body_state='ready' WHERE account_id=?1",[&a.id]).unwrap();a
        });
        if let Some(ref group) = group {
            let mut choice = choose(&a);
            choice.history = core
                .mail_backup_scope(&a.id)
                .unwrap()
                .destinations
                .unwrap()
                .candidates
                .pop();
            let binding = core.choose_mail_backup(choice).unwrap();
            assert_eq!(&binding.collection_id, group);
        }
        let preview = core.preview_mail_backup(selection(&core, &a.id)).unwrap();
        assert_eq!(
            (preview.local, preview.protected, preview.network_requests),
            (size.into(), 0, 0)
        );
        let id = begin(&core, &a.id);
        let (_tx, stop) = tokio::sync::watch::channel(false);
        eprintln!("{size} start at {:?}", start.elapsed());
        for n in 1..size + 5000 {
            if !core.step_mail_backups(stop.clone()).await.unwrap() {
                break;
            }
            if n % 10000 == 0 {
                eprintln!("{n} at {:?}", start.elapsed());
            }
        }
        assert_saved(&core, &id, size.into(), size.into());
        let collection = core.mail_backup_run(&id).unwrap().collection_id;
        total += u64::from(size);
        assert_eq!(
            core.mail_backup_sources()
                .unwrap()
                .iter()
                .filter(|s| s.collection_id == collection)
                .map(|s| s.copies)
                .sum::<u64>(),
            total
        );
        eprintln!("{total} retained, elapsed {:?}", start.elapsed());
        if group.is_none() {
            remove(&core, &a);
            group = Some(collection);
        }
    }
}
#[tokio::test]
async fn replacing_endpoints_cancels_old_claims_before_new_folders_exist() {
    use crate::storage::backup::runs;
    for backend in [MailBackend::ImapSmtp, MailBackend::Ews, MailBackend::Pop3] {
        let (_root, core) = fixture();
        let a=core.with_accounts_for_test(|s|{
            let a=create(s,backend);
            if backend==MailBackend::Pop3 {seed_owned(s,&a);} else {
                seed_account_range(s,a.clone(),backend,1);
                let blob=s.body_blobs().put(MAIL).unwrap();
                s.storage().db.execute("INSERT INTO message_bodies(message_id,raw_sha256,raw_size,sanitizer_version,links,remote_images_blocked,truncated,fetched_at)
                    SELECT id,?1,?2,1,'[]',0,0,received_at FROM messages",params![blob.sha256,blob.size as i64]).unwrap();
                s.storage().db.execute("UPDATE messages SET body_state='ready'",[]).unwrap();
            }
            a
        });
        let run = begin(&core, &a.id);
        let (claim, prepared) = core.with_accounts_for_test(|s| {
            let db = &mut s.storage_mut().db;
            while runs::register(db).unwrap() {}
            let claim = runs::claim(db).unwrap().unwrap();
            let prepared = claim.prepare(s.storage()).unwrap();
            (claim, prepared)
        });
        let mut data = config(json!({"kind":"direct"}));
        data["emailAddress"] = json!(a.email_address);
        match backend {
            MailBackend::ImapSmtp => {
                data["imap"]["username"] = json!("mirror");
                data["smtp"]["host"] = json!("changed.example.test");
            }
            MailBackend::Ews => {
                data.as_object_mut().unwrap().remove("imap");
                data.as_object_mut().unwrap().remove("smtp");
                data["backend"] = json!("ews");
                data["ews"] =
                    json!({"url":"https://127.0.0.1:1/EWS/Exchange.asmx","username":"synthetic"});
            }
            _ => {
                data.as_object_mut().unwrap().remove("imap");
                data.as_object_mut().unwrap().remove("smtp");
                data["backend"] = json!("pop3");
                data["pop3"] = json!({"host":"127.0.0.1","port":110,"tls":"none","username":"pop","leaveOnServer":"keepForever"});
                data["authentication"]["mode"] = json!("pop3");
            }
        }
        let same = core.with_accounts_for_test(|s| {
            s.update_connection_checked(
                connection_update(&a.id, a.revision, data.clone()),
                Some(String::new()),
            )
            .unwrap()
        });
        assert_eq!(same.mailbox_source_id, a.mailbox_source_id);
        match backend {
            MailBackend::ImapSmtp => data["imap"]["host"] = json!("moved.example.test"),
            MailBackend::Ews => {
                data["ews"]["url"] = json!("https://moved.example.test/EWS/Exchange.asmx")
            }
            _ => data["pop3"]["username"] = json!("another"),
        }
        let mut update = connection_update(&a.id, same.revision, data);
        update.confirm_authoritative_destroy = true;
        let impact = core
            .mail_backup_impact(&a.id, BackupChange::Replace)
            .unwrap();
        let changed = core.with_accounts_for_test(|s| {
            s.update_connection_checked(update, Some(impact.confirmation))
                .unwrap()
        });
        assert_ne!(changed.mailbox_source_id, a.mailbox_source_id);
        assert_eq!(core.mail_backup_run(&run).unwrap().state, "cancelled");
        let scope = core.mail_backup_scope(&a.id).unwrap();
        if backend != MailBackend::Pop3 {
            assert!(scope.folders.is_empty());
        }
        let options = scope.destinations.unwrap();
        let choice = BackupChoice {
            previous_source_id: options.previous_source_id,
            history: options.candidates.first().cloned(),
            ..choose(&changed)
        };
        let active = core.choose_mail_backup(choice).unwrap();
        assert_eq!(active.collection_id, claim.binding.collection_id);
        core.with_accounts_for_test(|s| assert!(claim.commit(s.storage_mut(), prepared).is_err()));
        assert!(
            core.mail_backup_sources()
                .unwrap()
                .iter()
                .all(|s| s.copies == 0)
        );
        assert_eq!(core.mail_backup_policy(&a.id).unwrap().state, "off");
    }
}
#[tokio::test]
async fn graph_backup_survives_verified_renewal_but_never_another_mailbox() {
    let (_root, core) = fixture();
    let url = url::Url::parse("http://127.0.0.1:1/v1.0").unwrap();
    let a = core.with_accounts_for_test(|s| {
        let account = create(s, MailBackend::Graph);
        seed_account_range(s, account.clone(), MailBackend::Graph, 1);
        account
    });
    let run = begin(&core, &a.id);
    let before = core.mail_backup_scope(&a.id).unwrap();
    core.with_accounts_for_test(|s| {
        for field in ["subject", "mailbox"] {
            let (mut grant, provider) = crate::graph::tests::test_graph_grant(&url, u64::MAX / 2);
            match field {
                "subject" => grant.binding.subject.clear(),
                _ => grant.binding.mailbox = "other@example.test".into(),
            }
            assert!(
                s.reauthorize_oauth(&a.id, a.revision, grant, provider)
                    .is_err()
            );
        }
        let (grant, provider) = crate::graph::tests::test_graph_grant(&url, u64::MAX / 2);
        let saved = s
            .reauthorize_oauth(&a.id, a.revision, grant, provider)
            .unwrap();
        assert_eq!(saved.mailbox_source_id, a.mailbox_source_id);
    });
    assert_eq!(
        core.mail_backup_scope(&a.id).unwrap().binding,
        before.binding
    );
    assert_eq!(core.mail_backup_run(&run).unwrap().state, "registering");
}
