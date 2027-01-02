//! Reconciliation order, provider evidence, and upgrades of already-cached Sent mail.

use super::*;
use crate::send::types::{ResolveUnknownRequest, ServerReplyInfo, UnknownResolution};

fn qq_account(f: &Fixture) {
    // Selection uses the actual endpoint, including manually configured accounts.
    f.db.execute(
        "UPDATE mail_connections SET host = 'imap.qq.com' WHERE account_id = ?1 AND protocol = 'imap'",
        [&f.account.id],
    )
    .unwrap();
}

fn qq_policy() -> &'static str {
    crate::providers::for_imap_host("imap.qq.com").policy_key()
}

fn rewritten(uid: u32, original: &str) -> MessageRecord {
    let raw = format!(
        "From: me@example.test\r\nTo: a@example.test\r\nSubject: Same subject\r\n\
         Message-ID: <server-{uid}@qq.com>\r\nX-OQ-MSGID: <{original}>\r\n\r\n"
    );
    crate::sync::headers::parse_header(
        &crate::imap::RemoteHeader {
            provider_identity: None,
            uid,
            flags: vec![],
            internal_date: None,
            size: Some(500),
            header: raw.into_bytes(),
        },
        chrono::Utc::now(),
        crate::providers::for_imap_host("imap.qq.com"),
    )
}

fn copy(f: &Fixture, n: u32) -> String {
    local_copy(f, n, "2026-11-04T05:00:00.000Z", "Same subject", 0)
}

fn awaiting(f: &Fixture, n: u32, state: &str) {
    copy(f, n);
    f.db.execute(
        "UPDATE outbox SET state = ?2, accepted_at = NULL WHERE id = ?1",
        params![local_id(n), state],
    )
    .unwrap();
    crate::storage::search_index::refresh_local(&f.db, &local_id(n)).unwrap();
}

fn matched(f: &Fixture, n: u32) -> bool {
    f.service
        .outbox_read(&local_id(n))
        .unwrap()
        .server_copy_message_id
        .is_some()
}

fn accept(f: &Fixture, n: u32) {
    f.service
        .outbox_accept(
            &local_id(n),
            &ServerReplyInfo {
                code: Some(250),
                text: "accepted".into(),
            },
            chrono::Utc::now(),
        )
        .unwrap()
        .unwrap();
}

fn pending(f: &Fixture, target: &SyncTarget) -> Vec<u32> {
    f.service
        .sent_identity_refresh_uids(
            &target.account_id,
            &target.mailbox_source_id,
            &target.folder_id,
            qq_policy(),
        )
        .unwrap()
}

#[test]
fn explicit_target_reconciles_only_in_that_folder_and_retains_hidden_snapshot_until_match() {
    for status in ["pending", "failed", "written"] {
        let mut f = setup();
        let local = copy(&f, 1);
        f.db.execute(
            "UPDATE outbox SET copy_status=?1, copy_folder_id=?2, copy_source_id=?3 WHERE id=?4",
            params![
                status,
                f.target.folder_id,
                f.target.mailbox_source_id,
                local_id(1)
            ],
        )
        .unwrap();
        // A provider can file its own copy in Sent even when the user chose another folder.
        put_sent(&mut f, &[sent_copy("local-1@mailx.test", 1)]);
        assert!(!matched(&f, 1));
        if status != "written" {
            f.service
                .remove_local_copy(&local, chrono::Utc::now())
                .unwrap();
            assert!(snapshot_of(&f, &local_id(1)).0.is_some());
        }
        put(&mut f, &[sent_copy("local-1@mailx.test", 2)]);
        if status != "written" {
            // Delivery back to this Inbox cannot confirm the requested APPEND.
            assert!(!matched(&f, 1));
            assert!(snapshot_of(&f, &local_id(1)).0.is_some());
            if status == "failed" {
                continue;
            }
            let crate::accounts::sent_copies::NextCopy::Job(job) = f
                .service
                .claim_sent_copy(&f.account.id, chrono::Utc::now())
                .unwrap()
            else {
                panic!("incoming delivery must leave an APPEND due");
            };
            assert!(!job.search_first);
            f.service
                .finish_sent_copy(
                    &job.id,
                    job.attempt,
                    crate::accounts::sent_copies::CopyResult::Written(None),
                    chrono::Utc::now(),
                )
                .unwrap();
            f.service
                .reconcile_sent_folder(
                    &f.account.id,
                    &f.account.mailbox_source_id,
                    &f.target.folder_id,
                )
                .unwrap();
        }
        assert!(matched(&f, 1));
        assert!(snapshot_of(&f, &local_id(1)).0.is_none());
        assert_eq!(
            f.service.outbox_read(&local_id(1)).unwrap().copy_status,
            crate::SentCopyStatus::Written
        );
    }
}

#[test]
fn appenduid_matches_rewritten_header_only_in_the_recorded_uid_generation() {
    let mut f = setup();
    copy(&f, 1);
    f.db.execute(
        "UPDATE outbox SET copy_status='written',copy_folder_id=?1,copy_source_id=?2,
         copy_uid_validity=11,copy_uid=3 WHERE id=?3",
        params![f.target.folder_id, f.target.mailbox_source_id, local_id(1)],
    )
    .unwrap();
    put(&mut f, &[sent_copy("server@rewritten.test", 3)]);
    assert!(!matched(&f, 1));
    f.target.uid_validity = 11;
    f.service
        .ensure_generation(&f.target, "2026-09-20")
        .unwrap();
    put(&mut f, &[sent_copy("server@rewritten.test", 3)]);
    assert!(matched(&f, 1));
}

#[test]
fn provider_original_id_replaces_the_local_copy_and_removes_its_search_entry() {
    let mut f = setup();
    qq_account(&f);
    let local = copy(&f, 1);
    put_sent(&mut f, &[rewritten(1, "local-1@mailx.test")]);

    assert!(matched(&f, 1));
    let page = f.service.list_emails(&sent_query(&f)).unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(!page.items[0].local_only);
    assert_ne!(page.items[0].id, local);
    let (held, released): (bool, bool) = f
        .db
        .query_row(
            "SELECT snapshot_hash IS NOT NULL, snapshot_released_at IS NOT NULL FROM outbox WHERE id = ?1",
            [local_id(1)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((held, released), (false, true));
    let indexed: bool =
        f.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM search_docs WHERE email_id = ?1)",
            [&local],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!indexed);
}

#[test]
fn server_copy_arriving_before_smtp_acceptance_is_reconciled_on_acceptance() {
    for provider_alias in [false, true] {
        let mut f = setup();
        if provider_alias {
            qq_account(&f);
        }
        awaiting(&f, 1, "sending");
        let remote = if provider_alias {
            rewritten(1, "local-1@mailx.test")
        } else {
            sent_copy("local-1@mailx.test", 1)
        };
        put_sent(&mut f, &[remote]);
        assert!(!matched(&f, 1));
        accept(&f, 1);
        assert!(matched(&f, 1), "provider_alias={provider_alias}");
        assert_eq!(listed(&f, &sent_query(&f)).len(), 1);
    }
}

#[test]
fn unknown_keeps_its_snapshot_until_the_user_marks_it_sent_then_reconciles() {
    let mut f = setup();
    qq_account(&f);
    awaiting(&f, 1, "unknown");
    put_sent(&mut f, &[rewritten(1, "local-1@mailx.test")]);
    assert!(!matched(&f, 1));
    let held: bool =
        f.db.query_row(
            "SELECT snapshot_hash IS NOT NULL FROM outbox WHERE id = ?1",
            [local_id(1)],
            |row| row.get(0),
        )
        .unwrap();
    assert!(held);
    f.service
        .resolve_unknown(
            &ResolveUnknownRequest {
                id: local_id(1),
                resolution: UnknownResolution::MarkSent,
                client_mutation_id: Uuid::new_v4().to_string(),
            },
            chrono::Utc::now(),
        )
        .unwrap()
        .unwrap();
    assert!(matched(&f, 1));
    assert_eq!(listed(&f, &sent_query(&f)).len(), 1);
}

#[test]
fn native_message_id_takes_precedence_over_a_conflicting_provider_alias() {
    let mut f = setup();
    qq_account(&f);
    copy(&f, 1);
    copy(&f, 2);
    let mut remote = rewritten(1, "local-2@mailx.test");
    remote.message_id_header = Some("local-1@mailx.test".into());
    put_sent(&mut f, &[remote]);
    assert!(matched(&f, 1));
    assert!(!matched(&f, 2));
    assert_eq!(listed(&f, &sent_query(&f)).len(), 2);
}

#[test]
fn aliases_require_the_current_provider_policy_and_the_frozen_sender() {
    for bad in ["unknown-endpoint", "old-policy", "wrong-sender"] {
        let mut f = setup();
        if bad != "unknown-endpoint" {
            qq_account(&f);
        }
        copy(&f, 1);
        let mut remote = rewritten(1, "local-1@mailx.test");
        if bad == "old-policy" {
            remote.sent_identity_policy = "obsolete-policy";
        }
        if bad == "wrong-sender" {
            remote.from_address = "another@example.test".into();
        }
        put_sent(&mut f, &[remote]);
        assert!(!matched(&f, 1), "{bad}");
        assert_eq!(listed(&f, &sent_query(&f)).len(), 2, "{bad}");
    }
}

#[test]
fn late_acceptance_does_not_match_an_invisible_or_unrelated_server_copy() {
    for hidden in [
        "inbox",
        "old-generation",
        "old-source",
        "deleted",
        "pending-delete",
        "other-account",
    ] {
        let mut f = setup();
        qq_account(&f);
        awaiting(&f, 1, "sending");
        let remote = rewritten(1, "local-1@mailx.test");
        if hidden == "inbox" {
            put(&mut f, &[remote]);
        } else {
            put_sent(&mut f, &[remote]);
        }
        let id = message_id(&f, 1);
        let sent = target_for(&f, "Sent", 10);
        match hidden {
            "old-generation" => {
                f.service
                    .ensure_generation(
                        &SyncTarget {
                            uid_validity: 11,
                            ..sent.clone()
                        },
                        "2026-10-01",
                    )
                    .unwrap();
            }
            "old-source" => {
                f.db.execute(
                    "UPDATE accounts SET mailbox_source_id = 'replacement-source' WHERE id = ?1",
                    [&f.account.id],
                )
                .unwrap();
            }
            "deleted" => {
                f.service.mark_deleted(&sent, &[1]).unwrap();
            }
            "pending-delete" => {
                f.db.execute(
                    "INSERT INTO message_deletions(message_id, batch_id, account_id, mailbox_source_id, folder_id, uid_validity, uid, permanent, due_at, created_at)
                     SELECT id, 'batch', account_id, mailbox_source_id, folder_id, uid_validity, uid, 1, 't', 't' FROM messages WHERE id = ?1",
                    [&id],
                ).unwrap();
            }
            "other-account" => {
                let other = add_account(&mut f.service).0;
                f.db.execute(
                    "UPDATE outbox SET account_id = ?2 WHERE id = ?1",
                    params![local_id(1), other.id],
                )
                .unwrap();
            }
            _ => {}
        }
        accept(&f, 1);
        assert!(!matched(&f, 1), "{hidden}");
    }
}

#[test]
fn identity_backfill_preserves_flags_body_and_existing_message_identity() {
    let mut f = setup();
    qq_account(&f);
    let local = copy(&f, 1);
    let mut old = sent_copy("server-1@qq.com", 1);
    old.from_address = "me@example.test".into();
    put_sent(&mut f, &[old]);
    let target = target_for(&f, "Sent", 10);
    let id = message_id(&f, 1);
    f.db.execute(
        "UPDATE messages SET sent_identity_policy = '', preview = 'cached preview', body_state = 'ready', has_attachment = 1 WHERE id = ?1",
        [&id],
    ).unwrap();
    f.service.set_message_flag(&id, Flag::Seen, true).unwrap();
    f.service
        .set_message_flag(&id, Flag::Flagged, true)
        .unwrap();
    assert_eq!(pending(&f, &target), [1]);

    let mut remote = rewritten(1, "local-1@mailx.test");
    remote.subject = "Must not replace cached metadata".into();
    f.service
        .store_sent_identity_batch(&target, &[remote], &[1], qq_policy())
        .unwrap()
        .unwrap();
    assert!(matched(&f, 1));
    assert!(!listed(&f, &sent_query(&f)).contains(&local));
    assert_eq!(message_id(&f, 1), id);
    assert_eq!(flags_of(&f, &id), (true, true));
    let cached: (String, String, String, bool) =
        f.db.query_row(
            "SELECT subject, preview, body_state, has_attachment FROM messages WHERE id = ?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        cached,
        (
            "Subject 1".into(),
            "cached preview".into(),
            "ready".into(),
            true
        )
    );
    assert_eq!(count(&f.db, "flag_changes"), 2);
    assert!(pending(&f, &target).is_empty());
}

#[test]
fn identity_backfill_tombstones_a_requested_uid_absent_from_a_successful_fetch() {
    let mut f = setup();
    qq_account(&f);
    copy(&f, 1);
    put_sent(&mut f, &[sent_copy("server-1@qq.com", 1)]);
    let target = target_for(&f, "Sent", 10);
    f.db.execute("UPDATE messages SET sent_identity_policy = ''", [])
        .unwrap();
    assert_eq!(pending(&f, &target), [1]);
    f.service
        .store_sent_identity_batch(&target, &[], &[1], qq_policy())
        .unwrap()
        .unwrap();
    assert!(pending(&f, &target).is_empty());
    assert!(!matched(&f, 1));
    let page = f.service.list_emails(&sent_query(&f)).unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(page.items[0].local_only);
}

#[test]
fn identity_backfill_is_bounded_and_its_progress_survives_reopening() {
    let mut f = setup();
    qq_account(&f);
    let records: Vec<_> = (1..=201)
        .map(|uid| sent_copy(&format!("unmatched-{uid}@qq.com"), uid))
        .collect();
    put_sent(&mut f, &records);
    let target = target_for(&f, "Sent", 10);
    f.db.execute("UPDATE messages SET sent_identity_policy = ''", [])
        .unwrap();
    let first = pending(&f, &target);
    assert_eq!(first.len(), 200);
    let refreshed: Vec<_> = first
        .iter()
        .map(|uid| rewritten(*uid, &format!("not-sent-{uid}@example.test")))
        .collect();
    f.service
        .store_sent_identity_batch(&target, &refreshed, &first, qq_policy())
        .unwrap()
        .unwrap();
    let remaining = pending(&f, &target);
    assert_eq!(remaining.len(), 1);
    assert!(!first.contains(&remaining[0]));
    let directory = f.directory.path().to_owned();
    drop(f.service);
    let service = AccountService::open(&directory, f.secrets.clone()).unwrap();
    assert_eq!(
        service
            .sent_identity_refresh_uids(
                &target.account_id,
                &target.mailbox_source_id,
                &target.folder_id,
                qq_policy(),
            )
            .unwrap(),
        remaining
    );
}

#[test]
fn a_late_identity_fetch_cannot_update_a_replaced_uid_generation() {
    let mut f = setup();
    qq_account(&f);
    copy(&f, 1);
    put_sent(&mut f, &[sent_copy("server-1@qq.com", 1)]);
    let old = target_for(&f, "Sent", 10);
    let current = SyncTarget {
        uid_validity: 11,
        ..old.clone()
    };
    f.service.ensure_generation(&current, "2026-10-01").unwrap();
    f.service
        .store_message_batch(&current, &[sent_copy("replacement@qq.com", 1)], 1)
        .unwrap();
    assert!(
        f.service
            .store_sent_identity_batch(
                &old,
                &[rewritten(1, "local-1@mailx.test")],
                &[1],
                qq_policy()
            )
            .unwrap()
            .is_none()
    );
    assert!(!matched(&f, 1));
    let identity: Option<String> = f.db.query_row(
        "SELECT original_message_id FROM messages WHERE folder_id = ?1 AND uid_validity = 11 AND uid = 1",
        [&old.folder_id], |row| row.get(0),
    ).unwrap();
    assert!(identity.is_none());
}

#[test]
fn reopening_reconciles_accepted_copies_against_headers_cached_by_older_builds() {
    let mut f = setup();
    put_sent(&mut f, &[sent_copy("local-1@mailx.test", 1)]);
    let local = copy(&f, 1);
    assert_eq!(listed(&f, &sent_query(&f)).len(), 2);
    let directory = f.directory.path().to_owned();
    drop(f.service);
    for _ in 0..2 {
        let service = AccountService::open(&directory, f.secrets.clone()).unwrap();
        let page = service
            .list_emails(&EmailListQuery {
                folder_role: Some(FolderRole::Sent),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert!(!page.items[0].local_only);
        assert_ne!(page.items[0].id, local);
        assert!(
            service
                .outbox_read(&local_id(1))
                .unwrap()
                .server_copy_message_id
                .is_some()
        );
    }
}

#[test]
fn undoing_a_deletion_reconciles_identity_that_finished_refreshing_while_hidden() {
    let mut f = setup();
    qq_account(&f);
    copy(&f, 1);
    let mut old = sent_copy("server-1@qq.com", 1);
    old.from_address = "me@example.test".into();
    put_sent(&mut f, &[old]);
    let target = target_for(&f, "Sent", 10);
    let id = message_id(&f, 1);
    let deletion = f
        .service
        .schedule_deletion(
            &[id],
            true,
            chrono::Utc::now(),
            chrono::Duration::seconds(30),
        )
        .unwrap();
    // This fetch was already in flight when the user asked to delete the row.
    f.service
        .store_sent_identity_batch(
            &target,
            &[rewritten(1, "local-1@mailx.test")],
            &[1],
            qq_policy(),
        )
        .unwrap()
        .unwrap();
    assert!(!matched(&f, 1));
    f.service.cancel_deletion(&deletion.batch_id).unwrap();
    assert!(pending(&f, &target).is_empty());
    assert_eq!(listed(&f, &sent_query(&f)).len(), 2);
    assert_eq!(
        f.service
            .reconcile_sent_folder(
                &target.account_id,
                &target.mailbox_source_id,
                &target.folder_id,
            )
            .unwrap(),
        Some(1)
    );
    assert!(matched(&f, 1));
    assert_eq!(listed(&f, &sent_query(&f)).len(), 1);
}

#[test]
fn a_folder_newly_recognized_as_sent_reconciles_its_already_current_headers() {
    let mut f = setup();
    qq_account(&f);
    copy(&f, 1);
    let folders = |role| [folder("INBOX", FolderRole::Inbox), folder("Sent", role)];
    f.service
        .store_folders(
            &f.account.id,
            &f.account.mailbox_source_id,
            &folders(FolderRole::Other),
        )
        .unwrap();
    put_sent(&mut f, &[rewritten(1, "local-1@mailx.test")]);
    assert!(!matched(&f, 1));
    f.service
        .store_folders(
            &f.account.id,
            &f.account.mailbox_source_id,
            &folders(FolderRole::Sent),
        )
        .unwrap();
    let target = target_for(&f, "Sent", 10);
    assert!(pending(&f, &target).is_empty());
    assert_eq!(
        f.service
            .reconcile_sent_folder(
                &target.account_id,
                &target.mailbox_source_id,
                &target.folder_id,
            )
            .unwrap(),
        Some(1)
    );
    assert!(matched(&f, 1));
}

#[test]
fn a_sent_folder_round_does_not_reconcile_another_folders_cached_copy() {
    let mut f = setup();
    qq_account(&f);
    f.service
        .store_folders(
            &f.account.id,
            &f.account.mailbox_source_id,
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Sent", FolderRole::Sent),
                folder("Other Sent", FolderRole::Sent),
            ],
        )
        .unwrap();
    let other = target_for(&f, "Other Sent", 10);
    f.service.ensure_generation(&other, "2026-09-20").unwrap();
    f.service
        .store_message_batch(&other, &[rewritten(99, "local-1@mailx.test")], 99)
        .unwrap();
    copy(&f, 1);
    assert!(!matched(&f, 1));

    // Neither a new header, identity refresh, nor an unchanged-status round in
    // this folder may use potentially stale cache belonging to the other one.
    put_sent(&mut f, &[sent_copy("unrelated@example.test", 1)]);
    let target = target_for(&f, "Sent", 10);
    assert!(!matched(&f, 1));
    f.service
        .store_sent_identity_batch(
            &target,
            &[rewritten(1, "unrelated@example.test")],
            &[1],
            qq_policy(),
        )
        .unwrap();
    assert!(!matched(&f, 1));
    assert_eq!(
        f.service
            .reconcile_sent_folder(
                &target.account_id,
                &target.mailbox_source_id,
                &target.folder_id,
            )
            .unwrap(),
        Some(0)
    );
    assert!(!matched(&f, 1));
    assert_eq!(
        f.service
            .reconcile_sent_folder(
                &other.account_id,
                &other.mailbox_source_id,
                &other.folder_id,
            )
            .unwrap(),
        Some(1)
    );
    assert!(matched(&f, 1));
}

fn legacy_watch(db: &Connection, account: &str, source: &str) {
    db.execute(
        "INSERT INTO message_reply_watches(account_id, mailbox_source_id, archive_key, watched_at, due_at)
         VALUES(?1,?2,'m:local-1@mailx.test','2026-11-04T05:00:00.000Z','2026-11-05T05:00:00.000Z')",
        params![account, source],
    ).unwrap();
}

#[test]
fn legacy_watch_follows_mark_sent_after_the_v93_repair_finished() {
    use crate::storage::migrations::{MIGRATIONS, apply};
    let directory = TempDir::new().unwrap();
    let mut db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    apply(&mut db, &MIGRATIONS[..93]).unwrap();
    db.execute_batch("INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
        VALUES('a',1,'Work','me@example.test','src','t','t');").unwrap();
    let blob = crate::storage::bodies::BlobStore::open(directory.path())
        .unwrap()
        .put(&sent_mime("Legacy", 0))
        .unwrap();
    db.execute(
        "INSERT INTO outbox(id,account_id,client_mutation_id,queue_canonical,message_id,
            snapshot_hash,snapshot_size,envelope,subject,recipients_preview,recipient_count,
            state,not_before,first_queued_at,created_at,updated_at,preview,attachment_count)
         VALUES(?1,'a',?2,'{}','<local-1@mailx.test>',?3,?4,
            json_object('from','me@example.test','recipients',json_array('you@example.test')),
            'Legacy',json_array('you@example.test'),1,'unknown','t','t','t','t','Legacy',0)",
        params![
            local_id(1),
            local_id(2),
            blob.sha256,
            i64::try_from(blob.size).unwrap()
        ],
    )
    .unwrap();
    legacy_watch(&db, "a", "src");
    drop(db);
    let mut store = Storage::open(directory.path()).unwrap();
    while store
        .repair_organization(std::time::Duration::MAX)
        .unwrap()
        .is_some()
    {}
    store
        .mark_sent(&local_id(1), &local_id(3), chrono::Utc::now())
        .unwrap();
    let now = "2099-02-01T00:00:00.000Z";
    let (items, _, _) = store.wake_and_collect_due_reminders(now).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].email_id, format!("local-sent:{}", local_id(1)));
    drop(store);
    let mut reopened = Storage::open(directory.path()).unwrap();
    assert!(
        reopened
            .wake_and_collect_due_reminders(now)
            .unwrap()
            .0
            .is_empty()
    );
}

fn legacy_tag(f: &mut Fixture) -> String {
    let tag = f
        .service
        .create_mail_tag(&crate::mail::CreateMailTagRequest {
            name: "Old".into(),
            color: "#2563eb".into(),
        })
        .unwrap();
    f.db.execute(
        "INSERT INTO message_tags VALUES(?1,?2,'m:local-1@mailx.test',?3,'then')",
        params![f.account.id, f.account.mailbox_source_id, tag.id],
    )
    .unwrap();
    tag.id
}

#[test]
fn legacy_watch_and_tag_follow_rewritten_sent_copy_on_startup() {
    let mut f = setup();
    qq_account(&f);
    put_sent(&mut f, &[rewritten(1, "local-1@mailx.test")]);
    let id = message_id(&f, 1);
    copy(&f, 1);
    legacy_watch(&f.db, &f.account.id, &f.account.mailbox_source_id);
    let tag_id = legacy_tag(&mut f);
    drop(f.service);
    f.service = AccountService::open(f.directory.path(), f.secrets.clone()).unwrap();
    assert!(matched(&f, 1));
    finish_repair(&mut f);
    let summary = f.service.get_email(&id).unwrap().summary;
    assert_eq!(summary.tag_ids, [tag_id]);
    assert_eq!(
        summary.watch_reply_until.as_deref(),
        Some("2026-11-05T05:00:00.000Z")
    );
}

fn finish_repair(f: &mut Fixture) {
    while f
        .service
        .storage_mut()
        .repair_organization(std::time::Duration::MAX)
        .unwrap()
        .is_some()
    {}
}

fn watch_keys(f: &Fixture) -> Vec<String> {
    f.db.prepare("SELECT archive_key FROM message_reply_watches ORDER BY archive_key")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn legacy_watch_rechecks_only_the_confirmed_native_copy_after_acceptance() {
    for (duplicate, unwatch) in [(false, false), (true, false), (false, true)] {
        let mut f = setup();
        awaiting(&f, 1, "sending");
        legacy_watch(&f.db, &f.account.id, &f.account.mailbox_source_id);
        let mut records = vec![sent_copy("local-1@mailx.test", 1)];
        if duplicate {
            records.push(sent_copy("local-1@mailx.test", 2));
        }
        put_sent(&mut f, &records);
        finish_repair(&mut f);
        assert_eq!(watch_keys(&f), ["m:local-1@mailx.test"]);
        if unwatch {
            f.service
                .change_reply_watch(&[format!("local-sent:{}", local_id(1))], None, false)
                .unwrap();
        }
        accept(&f, 1);
        assert_eq!(matched(&f, 1), !duplicate);
        if duplicate {
            assert_eq!(watch_keys(&f), ["m:local-1@mailx.test"]);
        } else if unwatch {
            assert!(watch_keys(&f).is_empty());
        } else {
            assert_eq!(watch_keys(&f), [format!("i:{}", message_id(&f, 1))]);
        }
    }
}

#[test]
fn legacy_watch_never_overrides_an_explicit_choice_on_the_server_copy() {
    for due in [None, Some("2026-12-01T00:00:00.000Z")] {
        let mut f = setup();
        qq_account(&f);
        awaiting(&f, 1, "sending");
        legacy_watch(&f.db, &f.account.id, &f.account.mailbox_source_id);
        put_sent(&mut f, &[rewritten(1, "local-1@mailx.test")]);
        let id = message_id(&f, 1);
        f.service
            .storage_mut()
            .change_reply_watch(
                std::slice::from_ref(&id),
                due,
                false,
                "2026-11-05T00:00:00.000Z",
            )
            .unwrap();
        accept(&f, 1);
        finish_repair(&mut f);
        assert_eq!(
            f.service
                .get_email(&id)
                .unwrap()
                .summary
                .watch_reply_until
                .as_deref(),
            due
        );
    }
}

#[test]
fn resend_and_retry_keep_one_watch_until_delivery_or_cancellation() {
    for exact in [false, true] {
        for cancel in [false, true] {
            let mut f = setup();
            awaiting(&f, 1, "sending");
            legacy_watch(&f.db, &f.account.id, &f.account.mailbox_source_id);
            let tag_id = legacy_tag(&mut f);
            if exact {
                finish_repair(&mut f);
                assert_eq!(watch_keys(&f), [format!("o:{}", local_id(1))]);
            }
            f.db.execute(
                "UPDATE outbox SET state='unknown' WHERE id=?1",
                [local_id(1)],
            )
            .unwrap();
            finish_repair(&mut f);
            let now = chrono::Utc::now();
            let store = f.service.storage_mut();
            store
                .resend_unknown(&local_id(1), &local_id(3), &local_id(2), "{}", now)
                .unwrap();
            store.retry_now(&local_id(2), now).unwrap();
            assert_eq!(watch_keys(&f), [format!("o:{}", local_id(2))]);
            if cancel {
                f.service
                    .storage_mut()
                    .cancel_queued(&local_id(2), now)
                    .unwrap();
                assert!(watch_keys(&f).is_empty());
            } else {
                f.db.execute(
                    "UPDATE outbox SET state='sending' WHERE id=?1",
                    [local_id(2)],
                )
                .unwrap();
                accept(&f, 2);
                assert_eq!(
                    f.service
                        .get_email(&format!("local-sent:{}", local_id(2)))
                        .unwrap()
                        .summary
                        .tag_ids,
                    [tag_id]
                );
                let store = f.service.storage_mut();
                let stamp = "2099-02-01T00:00:00.000Z";
                let (due, _, _) = store.wake_and_collect_due_reminders(stamp).unwrap();
                assert_eq!(due.len(), 1);
                assert_eq!(due[0].email_id, format!("local-sent:{}", local_id(2)));
                assert!(
                    store
                        .wake_and_collect_due_reminders(stamp)
                        .unwrap()
                        .0
                        .is_empty()
                );
            }
        }
    }
}

#[test]
fn legacy_watch_cancellation_before_repair_preserves_competing_deliveries() {
    for duplicate in [false, true] {
        let mut f = setup();
        awaiting(&f, 1, "queued");
        legacy_watch(&f.db, &f.account.id, &f.account.mailbox_source_id);
        if duplicate {
            put_sent(&mut f, &[sent_copy("local-1@mailx.test", 1)]);
        }
        f.service
            .storage_mut()
            .cancel_queued(&local_id(1), chrono::Utc::now())
            .unwrap();
        if duplicate {
            assert_eq!(watch_keys(&f), ["m:local-1@mailx.test"]);
        } else {
            assert!(watch_keys(&f).is_empty());
        }
    }
}

#[test]
fn legacy_watch_on_native_and_rewritten_copies_is_delivered_once() {
    let mut f = setup();
    qq_account(&f);
    awaiting(&f, 1, "sending");
    legacy_watch(&f.db, &f.account.id, &f.account.mailbox_source_id);
    let header = "local-1@mailx.test";
    put_sent(&mut f, &[sent_copy(header, 1), rewritten(2, header)]);
    finish_repair(&mut f);
    accept(&f, 1);
    assert_eq!(watch_keys(&f), [format!("i:{}", message_id(&f, 1))]);
}

#[test]
fn repaired_watch_is_not_assigned_to_an_arbitrary_sent_delivery() {
    for alias in [false, true] {
        let mut f = setup();
        qq_account(&f);
        awaiting(&f, 1, "sending");
        legacy_watch(&f.db, &f.account.id, &f.account.mailbox_source_id);
        finish_repair(&mut f);
        let owner = format!("o:{}", local_id(1));
        assert_eq!(watch_keys(&f), std::slice::from_ref(&owner));
        let header = "local-1@mailx.test";
        let records = if alias {
            [rewritten(1, header), rewritten(2, header)]
        } else {
            [sent_copy(header, 1), sent_copy(header, 2)]
        };
        put_sent(&mut f, &records);
        accept(&f, 1);
        assert_eq!(watch_keys(&f), [owner]);
        assert!(!matched(&f, 1));
        assert!(snapshot_of(&f, &local_id(1)).0.is_some());
        let sent = target_for(&f, "Sent", 10);
        assert_eq!(
            f.service
                .reconcile_sent_folder(&sent.account_id, &sent.mailbox_source_id, &sent.folder_id)
                .unwrap(),
            Some(0)
        );
        let (due, _, _) = f
            .service
            .wake_and_collect_due_reminders("2099-02-01T00:00:00.000Z")
            .unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].email_id, format!("local-sent:{}", local_id(1)));
        // An exact APPENDUID can settle the same ambiguity later. The watch
        // follows that position and must keep its previous notification.
        f.db.execute(
            "UPDATE outbox SET copy_status='written',copy_folder_id=?1,copy_source_id=?2,
             copy_uid_validity=10,copy_uid=2 WHERE id=?3",
            params![sent.folder_id, sent.mailbox_source_id, local_id(1)],
        )
        .unwrap();
        assert_eq!(
            f.service
                .reconcile_sent_folder(&sent.account_id, &sent.mailbox_source_id, &sent.folder_id)
                .unwrap(),
            Some(1)
        );
        assert!(matched(&f, 1));
        assert_eq!(watch_keys(&f), [format!("i:{}", message_id(&f, 2))]);
        assert!(
            f.service
                .wake_and_collect_due_reminders("2099-02-01T00:00:00.000Z")
                .unwrap()
                .0
                .is_empty()
        );
    }
}

#[test]
fn legacy_watch_can_resolve_before_background_repair_only_for_a_newer_unique_reply() {
    for (duplicate, newer) in [(false, true), (true, true), (false, false)] {
        let mut f = setup();
        let header = "local-1@mailx.test";
        let mut records = vec![sent_copy(header, 1)];
        if duplicate {
            records.push(sent_copy(header, 2));
        }
        put_sent(&mut f, &records);
        legacy_watch(&f.db, &f.account.id, &f.account.mailbox_source_id);
        let mut reply = record(3);
        reply.in_reply_to = Some(format!("<{header}>"));
        if newer {
            reply.received_at = "2026-11-05T00:00:00.000Z".into();
        }
        put(&mut f, &[reply]);
        finish_repair(&mut f);
        if duplicate {
            assert_eq!(watch_keys(&f), ["m:local-1@mailx.test"]);
        } else if newer {
            assert!(watch_keys(&f).is_empty());
        } else {
            assert_eq!(watch_keys(&f), [format!("i:{}", message_id(&f, 1))]);
        }
    }
}

#[test]
fn reconciled_alias_blocks_legacy_watch_from_landing_on_unrelated_inbox_mail() {
    let mut f = setup();
    qq_account(&f);
    let header = "local-1@mailx.test";
    awaiting(&f, 1, "sending");
    legacy_watch(&f.db, &f.account.id, &f.account.mailbox_source_id);
    put(&mut f, &[sent_copy(header, 2)]);
    put_sent(&mut f, &[rewritten(1, header)]);
    accept(&f, 1);
    assert!(!matched(&f, 1));
    assert!(snapshot_of(&f, &local_id(1)).0.is_some());
    // 0093 may already have matched and released the snapshot. Its marker
    // contains the original header, never the server record's internal id.
    f.db.execute(
        "UPDATE outbox SET server_copy_message_id=message_id,snapshot_hash=NULL,
        snapshot_size=NULL,snapshot_released_at='t' WHERE id=?1",
        [local_id(1)],
    )
    .unwrap();
    finish_repair(&mut f);
    assert_eq!(watch_keys(&f), ["m:local-1@mailx.test"]);
}
