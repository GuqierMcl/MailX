//! Deterministic `EXPLAIN QUERY PLAN` and functional regression tests for
//! holistic SQLite storage performance optimizations (migration 0091 and
//! query-plan pinning).
//!
//! All query-plan assertions run on a freshly migrated, un-`ANALYZE`d database
//! so index selection never relies on `sqlite_stat1`.

use std::sync::Arc;

use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, params};
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use super::Storage;
use super::contacts::CandidateFilter;
use super::messages::{
    OverviewScope, QueryTablePresence, SyncTarget, indexed_bodies_query, sender_pinned_source,
};
use crate::accounts::AccountService;
use crate::accounts::types::CreateAccountRequest;
use crate::mail::{
    CreateMailTagRequest, EmailListQuery, FolderRole, ListMailCategoriesRequest, MailAddress,
    MailCategory,
};
use crate::secrets::test_support::MemorySecrets;
use crate::sync::folders::FolderRecord;
use crate::sync::headers::MessageRecord;

struct Fixture {
    _dir: TempDir,
    service: AccountService,
    account_id: String,
    inbox_id: String,
    archive_id: String,
    inbox_target: SyncTarget,
    archive_target: SyncTarget,
}

fn setup() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let secrets: Arc<dyn crate::secrets::SecretStore> = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(dir.path(), secrets).expect("open service");
    let req: CreateAccountRequest = serde_json::from_value(json!({
        "requestId": Uuid::new_v4().to_string(),
        "config": {
            "displayName": "Perf Test",
            "emailAddress": "me@example.test",
            "providerId": null,
            "imap": { "host": "127.0.0.1", "port": 143, "tls": "none", "username": "me@example.test" },
            "smtp": { "host": "127.0.0.1", "port": 25, "tls": "none", "username": "me@example.test" },
            "authentication": {
                "kind": "password",
                "mode": "shared",
                "password": { "action": "replace", "value": "secret" }
            },
            "route": { "kind": "direct" }
        }
    }))
    .expect("valid CreateAccountRequest");
    let account = service.create(req).expect("create account");

    let mk_folder = |remote: &str, name: &str, role: FolderRole, unseen: u32| FolderRecord {
        remote_name: remote.into(),
        parent_remote_name: None,
        name: name.into(),
        delimiter: Some("/".into()),
        role,
        selectable: true,
        attributes: Vec::new(),
        status: Some(crate::imap::FolderStatus {
            messages: unseen,
            unseen,
            uid_next: Some(unseen + 1),
            uid_validity: Some(7),
            highest_modseq: None,
        }),
    };
    service
        .store_folders(
            &account.id,
            &account.mailbox_source_id,
            &[
                mk_folder("INBOX", "Inbox", FolderRole::Inbox, 3),
                mk_folder("Archive", "Archive", FolderRole::Archive, 3),
                mk_folder("Sent", "Sent", FolderRole::Sent, 0),
            ],
        )
        .expect("store_folders");

    let folders = service.mail_folders(&account.id).expect("mail_folders");
    let inbox_id = folders
        .iter()
        .find(|f| f.role == FolderRole::Inbox)
        .unwrap()
        .id
        .clone();
    let archive_id = folders
        .iter()
        .find(|f| f.role == FolderRole::Archive)
        .unwrap()
        .id
        .clone();

    let inbox_target = SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id: inbox_id.clone(),
        uid_validity: 7,
    };
    let archive_target = SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id: archive_id.clone(),
        uid_validity: 7,
    };
    service
        .ensure_generation(&inbox_target, "2026-01-01")
        .unwrap()
        .unwrap();
    service
        .ensure_generation(&archive_target, "2026-01-01")
        .unwrap()
        .unwrap();

    Fixture {
        _dir: dir,
        service,
        account_id: account.id,
        inbox_id,
        archive_id,
        inbox_target,
        archive_target,
    }
}

fn eqp(db: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = db
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap_or_else(|err| panic!("EXPLAIN failed for:\n{sql}\nerror: {err}"));
    stmt.query_map([], |row| row.get::<_, String>(3))
        .expect("query_map eqp")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect eqp")
}

fn make_record(uid: u32, from: &str, subject: &str, received_at: &str) -> MessageRecord {
    MessageRecord {
        uid,
        message_id_header: Some(format!("msg-{uid}@example.test")),
        original_message_id: None,
        provider_identity: None,
        sent_identity_policy: crate::providers::for_imap_host("").policy_key(),
        in_reply_to: None,
        references_header: None,
        subject: subject.into(),
        from_name: Some("Sender".into()),
        from_address: from.into(),
        to_addresses: vec![MailAddress {
            name: Some("Me".into()),
            address: "me@example.test".into(),
        }],
        cc_addresses: Vec::new(),
        reply_to_addresses: Vec::new(),
        received_at: received_at.into(),
        sent_at: Some(received_at.into()),
        size: Some(2048),
        is_read: false,
        is_flagged: false,
        flags: Vec::new(),
        has_attachment: false,
        detected_category: MailCategory::personal(),
        is_code_candidate: false,
        list_unsubscribe: None,
        list_unsubscribe_post: None,
    }
}

#[test]
fn migration_0091_objects_and_fk_cascade_index_exist() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Storage::open(dir.path()).expect("open storage");

    for table in ["body_inflight", "storage_perf_state", "message_thread_refs"] {
        let exists: bool = storage
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert!(exists, "missing table {table}");
    }

    for index in [
        "drafts_by_source_email",
        "drafts_by_account_source_email",
        "outbox_unreconciled_sent",
        "outbox_by_conversation",
        "folder_sync_cursors_active_history",
        "blob_retirements_by_time",
        "message_thread_refs_by_message",
    ] {
        let exists: bool = storage
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)",
                [index],
                |r| r.get(0),
            )
            .unwrap();
        assert!(exists, "missing index {index}");
    }

    // Deleting a message triggers ON DELETE SET NULL check on `drafts(source_email_id)`.
    let delete_plan = eqp(&storage.db, "DELETE FROM messages WHERE id = 'nonexistent'");
    assert!(
        delete_plan
            .iter()
            .any(|line| line.contains("drafts_by_source_email")),
        "DELETE FROM messages must use drafts_by_source_email for FK check: {delete_plan:?}"
    );
    assert!(
        !delete_plan.iter().any(|line| line.contains("SCAN drafts")),
        "DELETE FROM messages must not full-scan drafts: {delete_plan:?}"
    );
}

#[test]
fn explain_query_plans_pin_expected_indexes_without_analyze() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Storage::open(dir.path()).expect("open storage");

    // 1. Folder list & body_prefetch_neighbors -> messages_by_folder, zero temp B-tree.
    let folder_plan = eqp(
        &storage.db,
        "SELECT m.id FROM messages m INDEXED BY messages_by_folder
         WHERE m.folder_id = 'f1' AND m.remote_state = 'present'
         ORDER BY m.received_at DESC, m.id DESC LIMIT 50",
    );
    assert!(
        folder_plan.iter().any(|l| l.contains("messages_by_folder")),
        "folder list plan: {folder_plan:?}"
    );
    assert!(
        !folder_plan.iter().any(|l| l.contains("TEMP B-TREE")),
        "folder list should not sort via temp B-tree: {folder_plan:?}"
    );

    // 2. Conversation sibling query -> messages_by_conversation.
    let conv_plan = eqp(
        &storage.db,
        "SELECT m.id FROM messages m INDEXED BY messages_by_conversation
         WHERE m.account_id = 'a1' AND m.conversation_id = 'c1' AND m.remote_state = 'present'",
    );
    assert!(
        conv_plan
            .iter()
            .any(|l| l.contains("messages_by_conversation")),
        "conversation sibling plan: {conv_plan:?}"
    );

    // A confirmed object tag looks up members, then positions by primary key.
    let tag_plan = eqp(&storage.db,
        "SELECT m.id FROM message_tags mt INDEXED BY message_tags_by_tag
         CROSS JOIN organization_objects obj ON obj.account_id=mt.account_id
           AND obj.mailbox_source_id=mt.mailbox_source_id AND obj.kind='gmail_message_id'
           AND obj.value=substr(mt.archive_key,20)
         CROSS JOIN messages m ON m.id=obj.message_id
         WHERE mt.tag_id='t1' AND mt.archive_key GLOB 'p:gmail_message_id:*' AND m.remote_state='present'");
    assert!(
        tag_plan.iter().any(|l| l.contains("message_tags_by_tag"))
            && tag_plan
                .iter()
                .any(|l| l.contains("provider_identity_members")),
        "tag view plan: {tag_plan:?}"
    );
    assert!(
        !tag_plan.iter().any(|l| l.contains("SCAN m")),
        "tag view must not scan messages: {tag_plan:?}"
    );

    // 4. Contact drill-down & list_sender_rules -> messages_by_sender.
    let sender_plan = eqp(
        &storage.db,
        "SELECT m.id FROM messages m INDEXED BY messages_by_sender
         WHERE lower(m.from_address) = 'alice@example.test' AND m.remote_state = 'present'
         ORDER BY m.received_at DESC, m.id DESC LIMIT 50",
    );
    assert!(
        sender_plan.iter().any(|l| l.contains("messages_by_sender")),
        "contact drill-down plan: {sender_plan:?}"
    );

    // 5. list_contact_aggregations -> messages_by_sender_scope.
    let agg_plan = eqp(
        &storage.db,
        "SELECT r.address,
                (SELECT COUNT(*) FROM messages m INDEXED BY messages_by_sender_scope
                 WHERE lower(m.from_address) = +r.address
                   AND lower(trim(COALESCE(m.from_name, ''), ' ' || char(9, 10, 13))) = +r.sender_name_key
                   AND m.remote_state = 'present')
         FROM contact_aggregations r",
    );
    assert!(
        agg_plan
            .iter()
            .any(|l| l.contains("messages_by_sender_scope")),
        "contact_aggregations plan: {agg_plan:?}"
    );

    // 6. Global contact_candidates -> USING COVERING INDEX messages_by_sender_name.
    let cand_plan = eqp(
        &storage.db,
        "SELECT m.from_address, m.from_name
         FROM messages m INDEXED BY messages_by_sender_name
         WHERE m.from_address <> ''",
    );
    assert!(
        cand_plan
            .iter()
            .any(|l| l.contains("COVERING INDEX messages_by_sender_name")),
        "global contact_candidates must use covering index: {cand_plan:?}"
    );

    // 7. Overview starred unread -> messages_starred_unread; folder_counts blocked -> messages_unread_by_sender.
    let starred_plan = eqp(
        &storage.db,
        "SELECT m.id FROM messages m INDEXED BY messages_starred_unread
         WHERE m.is_flagged = 1 AND m.is_read = 0 AND m.remote_state = 'present'",
    );
    assert!(
        starred_plan
            .iter()
            .any(|l| l.contains("messages_starred_unread")),
        "starred unread plan: {starred_plan:?}"
    );

    let unread_sender_plan = eqp(
        &storage.db,
        "SELECT m.folder_id, COUNT(*)
         FROM sender_rules sr
         JOIN messages m INDEXED BY messages_unread_by_sender
           ON lower(m.from_address) = +sr.address
         WHERE sr.is_blocked = 1 AND m.is_read = 0 AND m.remote_state = 'present'
         GROUP BY m.folder_id",
    );
    assert!(
        unread_sender_plan
            .iter()
            .any(|l| l.contains("messages_unread_by_sender")),
        "folder_counts blocked unread plan: {unread_sender_plan:?}"
    );

    // 8. offline_pending_candidates -> messages_by_folder without temp B-tree.
    let offline_plan = eqp(
        &storage.db,
        "SELECT m.id FROM messages m INDEXED BY messages_by_folder
         WHERE m.folder_id = 'f1' AND m.remote_state = 'present'
           AND m.received_at >= '' AND m.body_state <> 'failed'
         ORDER BY m.received_at DESC, m.id DESC LIMIT 20",
    );
    assert!(
        offline_plan
            .iter()
            .any(|l| l.contains("messages_by_folder"))
            && !offline_plan.iter().any(|l| l.contains("TEMP B-TREE")),
        "offline_pending_candidates plan: {offline_plan:?}"
    );

    // 9. prune_retired_blobs -> blob_retirements_by_time.
    let prune_plan = eqp(
        &storage.db,
        "SELECT DISTINCT r.raw_sha256
         FROM blob_retirements r INDEXED BY blob_retirements_by_time
         WHERE r.retired_at <= '2026-01-01T00:00:00.000Z' LIMIT 100",
    );
    assert!(
        prune_plan
            .iter()
            .any(|l| l.contains("blob_retirements_by_time")),
        "prune_retired_blobs plan: {prune_plan:?}"
    );

    // 10. reconcile_sent_copies -> outbox_unreconciled_sent.
    let outbox_plan = eqp(
        &storage.db,
        "SELECT o.id FROM outbox o INDEXED BY outbox_unreconciled_sent
         WHERE o.account_id = 'a1' AND o.state = 'accepted'
           AND o.server_copy_message_id IS NULL
           AND o.copy_status IN ('notNeeded', 'written')",
    );
    assert!(
        outbox_plan
            .iter()
            .any(|l| l.contains("outbox_unreconciled_sent")),
        "reconcile_sent_copies plan: {outbox_plan:?}"
    );

    // 11. Manual rule preview / scoped execution -> per-folder messages_by_folder scan
    //     with zero SCAN m and zero USE TEMP B-TREE FOR ORDER BY.
    let rule_per_folder_plan = eqp(
        &storage.db,
        "SELECT m.id, m.account_id
         FROM messages m INDEXED BY messages_by_folder
         WHERE m.folder_id = 'f-inbox' AND m.remote_state = 'present'
           AND m.account_id = 'a1' AND m.mailbox_source_id = 'src-1'
         ORDER BY m.received_at DESC, m.id DESC",
    );
    assert!(
        rule_per_folder_plan
            .iter()
            .any(|l| l.contains("SEARCH m USING INDEX messages_by_folder"))
            && !rule_per_folder_plan.iter().any(|l| l.contains("SCAN m"))
            && !rule_per_folder_plan
                .iter()
                .any(|l| l.contains("TEMP B-TREE")),
        "per-folder manual rule candidates plan: {rule_per_folder_plan:?}"
    );
}

#[test]
fn folder_counts_main_list_only_handles_pending_moves_accurately() {
    let mut f = setup();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);

    let mut newsletter_stay = make_record(3, "news-stay@example.test", "Weekly Digest", &now);
    newsletter_stay.detected_category = MailCategory::newsletters();
    let mut newsletter_in = make_record(12, "news-in@example.test", "Monthly Digest", &now);
    newsletter_in.detected_category = MailCategory::newsletters();

    f.service
        .store_message_batch(
            &f.inbox_target,
            &[
                make_record(1, "normal@example.test", "Normal Inbox", &now),
                make_record(2, "blocked@example.test", "Blocked Inbox", &now),
                newsletter_stay,
                make_record(4, "moving-out@example.test", "Moving Out", &now),
            ],
            4,
        )
        .unwrap();
    f.service
        .store_message_batch(
            &f.archive_target,
            &[
                make_record(10, "arch@example.test", "Archive Stay", &now),
                make_record(11, "blocked@example.test", "Blocked Moving In", &now),
                newsletter_in,
            ],
            12,
        )
        .unwrap();

    f.service
        .storage()
        .db
        .execute(
            "INSERT INTO sender_rules (address, is_priority, is_blocked, updated_at)
             VALUES ('blocked@example.test', 0, 1, ?1)",
            [&now],
        )
        .expect("block sender");

    let db = &f.service.storage().db;
    let id_for = |uid: u32| -> String {
        db.query_row("SELECT id FROM messages WHERE uid = ?1", [uid], |r| {
            r.get(0)
        })
        .unwrap()
    };
    let moving_out_id = id_for(4);
    let blocked_in_id = id_for(11);
    let news_in_id = id_for(12);

    // Reflect pending local moves on both `message_moves` and stored `folders.unread_count`
    // (as `schedule_move` does): Inbox 4 - 1 + 2 = 5; Archive 3 - 2 + 1 = 2.
    for (msg_id, src_folder, uid, target) in [
        (&moving_out_id, &f.inbox_id, 4u32, &f.archive_id),
        (&blocked_in_id, &f.archive_id, 11u32, &f.inbox_id),
        (&news_in_id, &f.archive_id, 12u32, &f.inbox_id),
    ] {
        db.execute(
            "INSERT INTO message_moves (
                message_id, batch_id, account_id, mailbox_source_id, folder_id,
                uid_validity, uid, target_folder_id, due_at, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, 7, ?6, ?7, ?8, ?8)",
            params![
                msg_id,
                Uuid::new_v4().to_string(),
                f.account_id,
                f.inbox_target.mailbox_source_id,
                src_folder,
                uid,
                target,
                now
            ],
        )
        .unwrap();
    }
    db.execute(
        "UPDATE folders SET unread_count = 5 WHERE id = ?1",
        [&f.inbox_id],
    )
    .unwrap();
    db.execute(
        "UPDATE folders SET unread_count = 2 WHERE id = ?1",
        [&f.archive_id],
    )
    .unwrap();

    // `main_list_only = false`: subtracts blocked senders (uid 2 stationary + uid 11 moving in) -> 5 - 2 = 3.
    let raw = f
        .service
        .mail_folders_with_options(&f.account_id, false)
        .unwrap();
    let inbox_raw = raw
        .iter()
        .find(|x| x.id == f.inbox_id)
        .unwrap()
        .unread_count;
    let arch_raw = raw
        .iter()
        .find(|x| x.id == f.archive_id)
        .unwrap()
        .unread_count;
    assert_eq!(inbox_raw, 3);
    assert_eq!(arch_raw, 2);

    // `main_list_only = true`: also subtracts folded newsletters (uid 3 stationary + uid 12 moving in) -> 3 - 2 = 1.
    let main = f
        .service
        .mail_folders_with_options(&f.account_id, true)
        .unwrap();
    let inbox_main = main
        .iter()
        .find(|x| x.id == f.inbox_id)
        .unwrap()
        .unread_count;
    let arch_main = main
        .iter()
        .find(|x| x.id == f.archive_id)
        .unwrap()
        .unread_count;
    assert_eq!(inbox_main, 1);
    assert_eq!(arch_main, 2);
}

#[test]
fn summary_and_search_coverage_use_keyed_body_lookups_without_analyze() {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    let db = &storage.db;
    let presence = QueryTablePresence::load(db).unwrap();
    let columns = presence.summary_columns();
    let visible = presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
    let page = eqp(
        db,
        &format!(
            "SELECT {columns} {visible} AND m.folder_id = 'inbox'
         ORDER BY m.received_at DESC, m.id DESC LIMIT 51"
        ),
    );
    assert!(
        page.iter()
            .any(|line| line.contains("SEARCH b ") && line.contains("message_id=?")),
        "{page:?}"
    );
    assert!(
        !page
            .iter()
            .any(|line| line.contains("SCAN b ") || line.contains("TEMP B-TREE")),
        "{page:?}"
    );

    let coverage = |query| {
        let (sql, _) = indexed_bodies_query(&query).unwrap();
        eqp(db, &sql.replace('?', "NULL"))
    };
    let folder = coverage(EmailListQuery {
        folder_id: Some("inbox".into()),
        ..Default::default()
    });
    assert!(
        folder
            .iter()
            .any(|line| line.contains("SEARCH m ") && line.contains("messages_by_folder")),
        "{folder:?}"
    );
    assert!(
        folder
            .iter()
            .any(|line| line.contains("SEARCH s ") && line.contains("search_docs_with_body")),
        "{folder:?}"
    );
    assert!(
        !folder.iter().any(|line| line.contains("TEMP B-TREE")),
        "{folder:?}"
    );

    let unified = coverage(EmailListQuery {
        folder_role: Some(FolderRole::Inbox),
        ..Default::default()
    });
    assert!(
        unified
            .iter()
            .any(|line| line.contains("search_docs_with_body")),
        "{unified:?}"
    );
}

#[test]
fn email_coverage_skips_indexed_bodies_without_search_and_counts_with_search() {
    let mut f = setup();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    f.service
        .store_message_batch(
            &f.inbox_target,
            &[make_record(1, "alice@example.test", "Invoice 2026", &now)],
            1,
        )
        .unwrap();
    f.service
        .storage()
        .db
        .execute("UPDATE search_docs SET has_body = 1", [])
        .unwrap();

    // Non-search browse omits `indexed_bodies` scan and reports 0.
    let browse = f
        .service
        .list_emails(&EmailListQuery {
            folder_id: Some(f.inbox_id.clone()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(browse.items.len(), 1);
    assert_eq!(browse.coverage.indexed_bodies, 0);

    // Search query computes `indexed_bodies` accurately.
    let search = f
        .service
        .list_emails(&EmailListQuery {
            folder_id: Some(f.inbox_id.clone()),
            text: Some("Invoice".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(search.coverage.indexed_bodies, 1);

    // Pure header/attachment field queries skip `indexed_bodies`, while `body_query` counts it.
    let subject_only = f
        .service
        .list_emails(&EmailListQuery {
            folder_id: Some(f.inbox_id.clone()),
            subject_query: Some("Invoice".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(subject_only.items.len(), 1);
    assert_eq!(subject_only.coverage.indexed_bodies, 0);

    let from_only = f
        .service
        .list_emails(&EmailListQuery {
            folder_id: Some(f.inbox_id.clone()),
            from_query: Some("alice".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(from_only.items.len(), 1);
    assert_eq!(from_only.coverage.indexed_bodies, 0);

    let body_only = f
        .service
        .list_emails(&EmailListQuery {
            folder_id: Some(f.inbox_id.clone()),
            body_query: Some("Invoice".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(body_only.coverage.indexed_bodies, 1);
}

#[test]
fn field_search_query_plans_stay_indexed_without_analyze() {
    let f = setup();
    let db = &f.service.storage().db;

    // 1. Long (>=3 char) field query narrows through FTS5 virtual table index without scanning messages.
    let long_plan = eqp(
        db,
        "SELECT m.id FROM messages m
         JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
         WHERE m.remote_state = 'present' AND f.selectable = 1 AND f.id = 'f1'
           AND m.id IN (
               SELECT d.email_id FROM search_fts
               JOIN search_docs d ON d.rowid = search_fts.rowid
               WHERE search_fts MATCH '(subject : \"invoice\") AND (people : \"alice\")'
           )
           AND (mailx_match_text(m.from_name, 'alice') OR mailx_match_text(m.from_address, 'alice'))
         ORDER BY m.received_at DESC, m.id DESC LIMIT 50",
    );
    assert!(
        long_plan.iter().any(|l| l.contains("search_fts")),
        "long field search should probe search_fts: {long_plan:?}"
    );
    assert!(
        !long_plan.iter().any(|l| l.contains("SCAN messages")),
        "long field search must not full-scan messages: {long_plan:?}"
    );

    // 2. Short-only (<3 char) field query drives from `messages_by_folder` and probes `search_docs` + `search_fts` by key.
    let short_plan = eqp(
        db,
        "SELECT m.id FROM messages m INDEXED BY messages_by_folder
         JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
         WHERE m.remote_state = 'present' AND f.selectable = 1 AND m.folder_id = 'f1'
           AND EXISTS (
               SELECT 1 FROM search_docs d
               JOIN search_fts ON search_fts.rowid = d.rowid
               WHERE d.email_id = m.id AND search_fts.subject LIKE '%发票%' ESCAPE '\\'
           )
         ORDER BY m.received_at DESC, m.id DESC LIMIT 50",
    );
    assert!(
        short_plan.iter().any(|l| l.contains("messages_by_folder")),
        "short field search must drive from messages_by_folder: {short_plan:?}"
    );
    assert!(
        short_plan
            .iter()
            .any(|l| l.contains("VIRTUAL TABLE INDEX 0:=")),
        "short field search must probe search_fts by rowid (=), not full-scan: {short_plan:?}"
    );
    assert!(
        !short_plan
            .iter()
            .any(|l| l.ends_with("VIRTUAL TABLE INDEX 0:")),
        "short field search must not full-scan search_fts: {short_plan:?}"
    );
    assert!(
        !short_plan.iter().any(|l| l.contains("TEMP B-TREE")),
        "short field search must not sort via temp B-tree: {short_plan:?}"
    );
}

#[test]
fn startup_recovers_body_inflight_in_o1_and_defers_legacy_fetching_sweep() {
    let f = setup();
    let dir_path = f._dir.path().to_path_buf();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut service = f.service;
    service
        .store_message_batch(
            &f.inbox_target,
            &[
                make_record(1, "a@example.test", "Legacy Fetching", &now),
                make_record(2, "b@example.test", "Inflight Fetching", &now),
            ],
            2,
        )
        .unwrap();
    let legacy_id: String = service
        .storage()
        .db
        .query_row("SELECT id FROM messages WHERE uid = 1", [], |r| r.get(0))
        .unwrap();
    let inflight_id: String = service
        .storage()
        .db
        .query_row("SELECT id FROM messages WHERE uid = 2", [], |r| r.get(0))
        .unwrap();
    service
        .storage()
        .db
        .execute(
            "UPDATE messages SET body_state = 'fetching' WHERE id IN (?1, ?2)",
            params![legacy_id, inflight_id],
        )
        .unwrap();
    service
        .storage()
        .db
        .execute(
            "INSERT INTO body_inflight (message_id) VALUES (?1)",
            [&inflight_id],
        )
        .unwrap();
    service
        .storage()
        .db
        .execute(
            "UPDATE storage_perf_state SET legacy_fetching_swept = 0 WHERE id = 1",
            [],
        )
        .unwrap();
    drop(service);

    // Reopening recovers `body_inflight` immediately without scanning all `messages`.
    let mut reopened = Storage::open(&dir_path).expect("reopen storage");
    let state_of = |db: &Connection, id: &str| -> String {
        db.query_row("SELECT body_state FROM messages WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    };
    assert_eq!(state_of(&reopened.db, &inflight_id), "missing");
    assert_eq!(state_of(&reopened.db, &legacy_id), "fetching");

    // Deferred background sweep cleans legacy rows and sets `legacy_fetching_swept = 1`.
    assert!(reopened.sweep_legacy_fetching_bodies().unwrap());
    assert_eq!(state_of(&reopened.db, &legacy_id), "missing");
    assert!(!reopened.sweep_legacy_fetching_bodies().unwrap());
}

#[test]
fn optimized_storage_queries_smoke_execute_cleanly() {
    let mut f = setup();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    f.service
        .store_message_batch(
            &f.inbox_target,
            &[
                make_record(1, "alice@example.test", "Hello Alpha", &now),
                make_record(2, "bob@example.test", "Hello Beta", &now),
            ],
            2,
        )
        .unwrap();

    let tag = f
        .service
        .create_mail_tag(&CreateMailTagRequest {
            name: "Important".into(),
            color: "#ff0000".into(),
        })
        .unwrap();
    let _ = f
        .service
        .list_emails(&EmailListQuery {
            tag_id: Some(tag.id),
            ..Default::default()
        })
        .unwrap();
    let _ = f
        .service
        .list_emails(&EmailListQuery {
            from_address: Some("alice@example.test".into()),
            ..Default::default()
        })
        .unwrap();
    let _ = f
        .service
        .list_emails(&EmailListQuery {
            correspondent_addresses: vec!["alice@example.test".into()],
            ..Default::default()
        })
        .unwrap();
    let _ = f
        .service
        .list_mail_categories(&ListMailCategoriesRequest::default())
        .unwrap();
    let _ = f.service.storage().list_contact_aggregations().unwrap();
    let _ = f.service.storage().list_sender_rules().unwrap();
    let acct_slice = [f.account_id.clone()];
    for filter in [
        CandidateFilter::All,
        CandidateFilter::Contains {
            text: "alice".into(),
            pinyin: false,
        },
        CandidateFilter::Contains {
            text: "alice".into(),
            pinyin: true,
        },
        CandidateFilter::Prefix {
            text: "alice".into(),
            pinyin: false,
        },
        CandidateFilter::Prefix {
            text: "alice".into(),
            pinyin: true,
        },
    ] {
        let _ = f
            .service
            .storage()
            .contact_candidates(&filter, None)
            .unwrap();
        let _ = f
            .service
            .storage()
            .contact_candidates(&filter, Some(&acct_slice))
            .unwrap();
    }
    let _ = f
        .service
        .storage()
        .offline_pending_candidates(&f.account_id, 20)
        .unwrap();
    let scope = OverviewScope::new(None).unwrap();
    let _ = f.service.storage().overview_starred_unread(&scope).unwrap();
    let _ = f
        .service
        .storage()
        .overview_priority_unread(&scope)
        .unwrap();
    let _ = f
        .service
        .storage()
        .overview_inbox_unread(
            &scope,
            "2020-01-01T00:00:00.000Z",
            "2099-01-01T00:00:00.000Z",
        )
        .unwrap();
    let _ = f
        .service
        .storage()
        .overview_awaiting_replies(&scope, "2020-01-01T00:00:00.000Z", 20)
        .unwrap();
    let _ = f.service.prune_retired_blobs(300, 100).unwrap();
}

#[test]
fn dual_review_edge_cases_quoted_addresses_multi_tag_blank_draft_and_inflight_clear() {
    let mut f = setup();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);

    // 1. Quoted RFC 5322 recipient address (`"john doe"@example.test`) must not be
    //    dropped by the JSON `instr()` prefilter in correspondent queries (Claude P2-1).
    let mut sent_quoted = make_record(101, "me@example.test", "Quoted To", &now);
    sent_quoted.to_addresses = vec![MailAddress {
        name: Some("John Doe".into()),
        address: "\"john doe\"@example.test".into(),
    }];
    let folders = f.service.mail_folders(&f.account_id).unwrap();
    let sent_id = folders
        .iter()
        .find(|fld| fld.role == FolderRole::Sent)
        .unwrap()
        .id
        .clone();
    let sent_target = SyncTarget {
        account_id: f.account_id.clone(),
        mailbox_source_id: f.inbox_target.mailbox_source_id.clone(),
        folder_id: sent_id,
        uid_validity: 7,
    };
    f.service
        .ensure_generation(&sent_target, "2026-01-01")
        .unwrap()
        .unwrap();
    f.service
        .store_message_batch(&sent_target, &[sent_quoted], 101)
        .unwrap();
    let corr_page = f
        .service
        .list_emails(&EmailListQuery {
            correspondent_addresses: vec!["\"john doe\"@example.test".into()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(corr_page.items.len(), 1);
    assert_eq!(corr_page.items[0].subject, "Quoted To");

    // 2. Multi-tag AND filter (`tag_ids`) via indexed `tag_driven` path (#863 integration).
    f.service
        .store_message_batch(
            &f.inbox_target,
            &[
                make_record(201, "alice@example.test", "Both Tags", &now),
                make_record(202, "bob@example.test", "One Tag Only", &now),
            ],
            202,
        )
        .unwrap();
    let id_both: String = f
        .service
        .storage()
        .db
        .query_row("SELECT id FROM messages WHERE uid = 201", [], |r| r.get(0))
        .unwrap();
    let id_one: String = f
        .service
        .storage()
        .db
        .query_row("SELECT id FROM messages WHERE uid = 202", [], |r| r.get(0))
        .unwrap();
    let tag_a = f
        .service
        .create_mail_tag(&CreateMailTagRequest {
            name: "Alpha".into(),
            color: "#ff0000".into(),
        })
        .unwrap();
    let tag_b = f
        .service
        .create_mail_tag(&CreateMailTagRequest {
            name: "Beta".into(),
            color: "#00ff00".into(),
        })
        .unwrap();
    f.service
        .set_email_tags(
            &crate::mail::SetEmailTagsRequest {
                undo_version: None,
                email_ids: vec![id_both.clone()],
                add_tag_ids: vec![tag_a.id.clone(), tag_b.id.clone()],
                remove_tag_ids: Vec::new(),
            },
            false,
        )
        .unwrap();
    f.service
        .set_email_tags(
            &crate::mail::SetEmailTagsRequest {
                undo_version: None,
                email_ids: vec![id_one],
                add_tag_ids: vec![tag_a.id.clone()],
                remove_tag_ids: Vec::new(),
            },
            false,
        )
        .unwrap();
    let multi_tag_page = f
        .service
        .list_emails(&EmailListQuery {
            tag_ids: vec![tag_a.id, tag_b.id],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(multi_tag_page.items.len(), 1);
    assert_eq!(multi_tag_page.items[0].id, id_both);

    // 3. `draft_list` filters out whitespace-only (`\n\t`) and signature-only drafts
    //    even when `untouched_fingerprint IS NULL` (Subagent P2-1 + Claude P3-1).
    let blank_ws_id = Uuid::new_v4().to_string();
    let blank_sig_id = Uuid::new_v4().to_string();
    f.service
        .storage()
        .db
        .execute(
            "INSERT INTO drafts (
                id, account_id, kind, client_mutation_id, create_canonical,
                to_addresses, cc_addresses, bcc_addresses, subject,
                body_text, body_html, revision, created_at, updated_at, untouched_fingerprint
             ) VALUES (?1, ?2, 'new', ?3, 'c1', '[]', '[]', '[]', '', '\n\t  \n', '<p><br></p>', 1, ?4, ?4, NULL)",
            params![blank_ws_id, f.account_id, Uuid::new_v4().to_string(), now],
        )
        .unwrap();
    f.service
        .storage()
        .db
        .execute(
            "INSERT INTO drafts (
                id, account_id, kind, client_mutation_id, create_canonical,
                to_addresses, cc_addresses, bcc_addresses, subject,
                body_text, body_html, revision, created_at, updated_at, untouched_fingerprint
             ) VALUES (?1, ?2, 'new', ?3, 'c2', '[]', '[]', '[]', '', '-- My Sig', '<div data-mailx-signature=\"1\">-- My Sig</div>', 1, ?4, ?4, NULL)",
            params![blank_sig_id, f.account_id, Uuid::new_v4().to_string(), now],
        )
        .unwrap();
    let listed_drafts = f.service.storage().draft_list(Some(&f.account_id)).unwrap();
    assert!(
        listed_drafts.is_empty(),
        "whitespace-only and signature-only drafts must be filtered out: {listed_drafts:?}"
    );

    // 4. Clearing offline cache must NOT delete `body_inflight` for rows still in `fetching` (Subagent P2-2).
    f.service
        .storage()
        .db
        .execute(
            "UPDATE messages SET body_state = 'fetching', offline_failure = 'tooLarge' WHERE id = ?1",
            [&id_both],
        )
        .unwrap();
    f.service
        .storage()
        .db
        .execute(
            "INSERT INTO body_inflight (message_id) VALUES (?1)",
            [&id_both],
        )
        .unwrap();
    let _ = f.service.offline_clear_folder(&f.inbox_id).unwrap();
    let still_inflight: bool = f
        .service
        .storage()
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM body_inflight WHERE message_id = ?1)",
            [&id_both],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        still_inflight,
        "clear_cached_rows must preserve body_inflight when body_state remains fetching"
    );
}

fn quote_sql_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn leading_cols_cover_fk(leading_cols: &[String], fk_cols: &[String]) -> bool {
    if fk_cols.is_empty() || leading_cols.len() < fk_cols.len() {
        return false;
    }
    let mut prefix: Vec<&str> = leading_cols[..fk_cols.len()]
        .iter()
        .map(String::as_str)
        .collect();
    let mut target: Vec<&str> = fk_cols.iter().map(String::as_str).collect();
    prefix.sort_unstable();
    target.sort_unstable();
    prefix == target
}

fn partial_index_only_excludes_null_fk(
    db: &Connection,
    index_name: &str,
    fk_cols: &[String],
) -> bool {
    let sql: Option<String> = db
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = ?1",
            [index_name],
            |r| r.get(0),
        )
        .unwrap_or(None);
    let Some(sql) = sql else {
        return false;
    };
    let lower = sql.to_ascii_lowercase();
    let Some((_, where_clause)) = lower.split_once(" where ") else {
        return false;
    };
    let predicates: Vec<String> = where_clause
        .split(" and ")
        .map(|part| {
            part.trim()
                .trim_matches(|c| c == '(' || c == ')')
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    !predicates.is_empty()
        && predicates.iter().all(|pred| {
            fk_cols.iter().any(|col| {
                let unquoted = format!("{col} is not null");
                let quoted = format!("\"{col}\" is not null");
                pred == &unquoted || pred == &quoted
            })
        })
}

fn eqp_line_scans_table(line: &str, table: &str) -> bool {
    let needle = format!("SCAN {table}");
    let Some(pos) = line.find(&needle) else {
        return false;
    };
    let rest = &line[pos + needle.len()..];
    rest.is_empty() || rest.starts_with(' ') || rest.starts_with('(')
}

#[test]
fn all_foreign_keys_to_messages_are_indexed_and_cascades_never_scan_large_tables() {
    use std::collections::BTreeMap;

    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Storage::open(dir.path()).expect("open storage");
    let db = &storage.db;

    let mut table_stmt = db
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY name",
        )
        .unwrap();
    let tables: Vec<String> = table_stmt
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();

    let mut checked_message_fks = 0usize;
    let mut unindexed_fks = Vec::new();

    for table in &tables {
        let quoted_table = quote_sql_ident(table);
        let mut fk_stmt = db
            .prepare(&format!("PRAGMA foreign_key_list({quoted_table})"))
            .unwrap();
        let fk_rows: Vec<(i64, i64, String, String)> = fk_stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        let mut grouped: BTreeMap<i64, (String, Vec<(i64, String)>)> = BTreeMap::new();
        for (id, seq, parent, from_col) in fk_rows {
            let entry = grouped.entry(id).or_insert_with(|| (parent, Vec::new()));
            entry.1.push((seq, from_col.to_ascii_lowercase()));
        }

        let mut message_fks: Vec<Vec<String>> = Vec::new();
        for (_id, (parent, mut cols)) in grouped {
            if parent.eq_ignore_ascii_case("messages") {
                cols.sort_by_key(|(seq, _)| *seq);
                message_fks.push(cols.into_iter().map(|(_, col)| col).collect());
            }
        }
        if message_fks.is_empty() {
            continue;
        }

        // Collect primary-key columns in PK order.
        let mut pk_stmt = db
            .prepare(&format!("PRAGMA table_info({quoted_table})"))
            .unwrap();
        let mut pk_pairs: Vec<(i64, String)> = pk_stmt
            .query_map([], |row| {
                Ok((row.get::<_, i64>(5)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
            .into_iter()
            .filter(|(pk, _)| *pk > 0)
            .map(|(pk, name)| (pk, name.to_ascii_lowercase()))
            .collect();
        pk_pairs.sort_by_key(|(pk, _)| *pk);
        let pk_cols: Vec<String> = pk_pairs.into_iter().map(|(_, name)| name).collect();

        // Collect all indexes and their leading column lists.
        let mut idx_list_stmt = db
            .prepare(&format!("PRAGMA index_list({quoted_table})"))
            .unwrap();
        let indexes: Vec<(String, bool)> = idx_list_stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(1)?, row.get::<_, i64>(4)? != 0))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        let mut index_columns: Vec<(String, bool, Vec<String>)> = Vec::new();
        for (idx_name, is_partial) in indexes {
            let quoted_idx = quote_sql_ident(&idx_name);
            let mut info_stmt = db
                .prepare(&format!("PRAGMA index_info({quoted_idx})"))
                .unwrap();
            let mut cols: Vec<(i64, String)> = info_stmt
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(2)?))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
                .into_iter()
                .filter_map(|(seqno, name)| name.map(|n| (seqno, n.to_ascii_lowercase())))
                .collect();
            cols.sort_by_key(|(seqno, _)| *seqno);
            index_columns.push((
                idx_name,
                is_partial,
                cols.into_iter().map(|(_, n)| n).collect(),
            ));
        }

        for fk_cols in message_fks {
            checked_message_fks += 1;
            let covered_by_pk = leading_cols_cover_fk(&pk_cols, &fk_cols);
            let covered_by_idx = index_columns.iter().any(|(idx_name, is_partial, cols)| {
                leading_cols_cover_fk(cols, &fk_cols)
                    && (!*is_partial || partial_index_only_excludes_null_fk(db, idx_name, &fk_cols))
            });
            if !covered_by_pk && !covered_by_idx {
                unindexed_fks.push(format!("{table}({})", fk_cols.join(", ")));
            }
        }
    }

    assert!(
        checked_message_fks >= 10,
        "expected at least 10 foreign keys referencing messages, found {checked_message_fks}"
    );
    assert!(
        unindexed_fks.is_empty(),
        "every foreign key referencing `messages` must have a leading-column index or PK; missing on: {unindexed_fks:?}"
    );

    // Deleting a row from `messages` must never trigger a full table SCAN on any child table.
    let delete_msg_plan = eqp(db, "DELETE FROM messages WHERE id = '__fk_probe__'");
    let msg_scans: Vec<&String> = delete_msg_plan
        .iter()
        .filter(|line| line.contains("SCAN "))
        .collect();
    assert!(
        msg_scans.is_empty(),
        "DELETE FROM messages must not full-scan any table: {msg_scans:?}\nfull plan: {delete_msg_plan:#?}"
    );

    // Parent deletes on folders/accounts/drafts must never full-scan unbounded mail/content tables.
    // (Transient pending-writeback queues `flag_changes`, `message_deletions`, and `message_moves`
    // are tiny short-lived tables already indexed by `message_id` for `DELETE FROM messages`.)
    const LARGE_TABLES: &[&str] = &[
        "messages",
        "message_bodies",
        "message_parts",
        "search_docs",
        "ews_items",
        "graph_items",
        "pop3_uidl_state",
        "drafts",
        "draft_attachments",
        "message_thread_refs",
        "message_tags",
        "message_archives",
        "message_snoozes",
        "message_set_aside",
        "message_reply_watches",
    ];
    // Pre-existing legacy exception: `ews_items` is indexed by `(folder_id, item_id)` for
    // folder cascades, while its `account_id REFERENCES accounts(id)` check runs only on
    // rare manual account removal. Do not add new entries to this allowlist.
    const KNOWN_LEGACY_PARENT_SCANS: &[(&str, &str)] = &[("accounts", "ews_items")];
    for parent in ["folders", "accounts", "drafts"] {
        let plan = eqp(
            db,
            &format!("DELETE FROM {parent} WHERE id = '__fk_probe__'"),
        );
        let bad_scans: Vec<String> = plan
            .iter()
            .filter_map(|line| {
                LARGE_TABLES
                    .iter()
                    .find(|tbl| {
                        eqp_line_scans_table(line, tbl)
                            && !KNOWN_LEGACY_PARENT_SCANS.contains(&(parent, *tbl))
                    })
                    .map(|tbl| format!("{parent} -> SCAN {tbl}: {line}"))
            })
            .collect();
        assert!(
            bad_scans.is_empty(),
            "DELETE FROM {parent} must not full-scan large tables: {bad_scans:?}\nfull plan: {plan:#?}"
        );
    }
}

#[test]
fn folder_scoped_sender_and_subject_drilldown_pins_sender_index_and_handles_moves() {
    let mut f = setup();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);

    // Add a custom folder (`role = other`) under the account, matching #779.
    let mk_folder =
        |remote: &str, parent: Option<&str>, name: &str, role: FolderRole| FolderRecord {
            remote_name: remote.into(),
            parent_remote_name: parent.map(str::to_owned),
            name: name.into(),
            delimiter: Some("/".into()),
            role,
            selectable: true,
            attributes: Vec::new(),
            status: None,
        };
    f.service
        .store_folders(
            &f.account_id,
            &f.inbox_target.mailbox_source_id,
            &[
                mk_folder("INBOX", None, "Inbox", FolderRole::Inbox),
                mk_folder("Archive", None, "Archive", FolderRole::Archive),
                mk_folder("Sent", None, "Sent", FolderRole::Sent),
                mk_folder("INBOX/Orders", Some("INBOX"), "Orders", FolderRole::Other),
            ],
        )
        .unwrap();
    let orders_id = f
        .service
        .mail_folders(&f.account_id)
        .unwrap()
        .into_iter()
        .find(|folder| folder.name == "Orders")
        .unwrap()
        .id;
    let orders_target = SyncTarget {
        account_id: f.account_id.clone(),
        mailbox_source_id: f.inbox_target.mailbox_source_id.clone(),
        folder_id: orders_id.clone(),
        uid_validity: 7,
    };
    f.service
        .ensure_generation(&orders_target, "2026-01-01")
        .unwrap()
        .unwrap();

    // 1. Verify `sender_pinned_source` keeps sender index pinning even with `folder_id: Some(...)`.
    let folder_sender_query = EmailListQuery {
        folder_id: Some(orders_id.clone()),
        from_address: Some("alice@example.test".into()),
        ..EmailListQuery::default()
    };
    let sender_src = sender_pinned_source(&folder_sender_query, false, false);
    assert_eq!(sender_src, "FROM messages m INDEXED BY messages_by_sender");

    let folder_scope_query = EmailListQuery {
        folder_id: Some(orders_id.clone()),
        from_address: Some("alice@example.test".into()),
        from_sender_name: Some("Alice Bot".into()),
        ..EmailListQuery::default()
    };
    let scope_src = sender_pinned_source(&folder_scope_query, false, false);
    assert_eq!(
        scope_src,
        "FROM messages m INDEXED BY messages_by_sender_scope"
    );

    // 2. Verify un-ANALYZEd EQP hits `messages_by_sender` / `messages_by_sender_scope`
    //    (not `messages_by_account` and no TEMP B-TREE) when `f.id = ?` and `f.account_id IN (?)`
    //    are combined with `lower(m.from_address) = ?` and keyset cursor.
    let presence = QueryTablePresence::load(&f.service.storage().db).unwrap();
    let vis_sender = presence.visible_messages(sender_src);
    let sender_plan = eqp(
        &f.service.storage().db,
        &format!(
            "SELECT m.id {vis_sender}
             AND f.account_id IN ('{acct}') AND f.id = '{orders_id}'
             AND lower(m.from_address) = 'alice@example.test'
             AND trim(m.subject) = 'Order shipped'
             AND (m.received_at, m.id) < ('2026-12-26T00:00:00.000Z', 'm9')
             ORDER BY m.received_at DESC, m.id DESC LIMIT 51",
            acct = f.account_id
        ),
    );
    assert!(
        sender_plan.iter().any(|l| l.contains("messages_by_sender")),
        "folder+sender drilldown must hit messages_by_sender: {sender_plan:?}"
    );
    assert!(
        !sender_plan
            .iter()
            .any(|l| l.contains("messages_by_account") || l.contains("TEMP B-TREE")),
        "folder+sender drilldown must not fall back to messages_by_account or temp B-tree: {sender_plan:?}"
    );

    let vis_scope = presence.visible_messages(scope_src);
    let scope_plan = eqp(
        &f.service.storage().db,
        &format!(
            "SELECT m.id {vis_scope}
             AND f.account_id IN ('{acct}') AND f.id = '{orders_id}'
             AND lower(m.from_address) = 'alice@example.test'
             AND lower(trim(COALESCE(m.from_name, ''), ' ' || char(9, 10, 13))) = 'alice bot'
             ORDER BY m.received_at DESC, m.id DESC LIMIT 51",
            acct = f.account_id
        ),
    );
    assert!(
        scope_plan
            .iter()
            .any(|l| l.contains("messages_by_sender_scope")),
        "folder+senderName drilldown must hit messages_by_sender_scope: {scope_plan:?}"
    );
    assert!(
        !scope_plan
            .iter()
            .any(|l| l.contains("messages_by_account") || l.contains("TEMP B-TREE")),
        "folder+senderName drilldown must not fall back to messages_by_account or temp B-tree: {scope_plan:?}"
    );

    // 3. End-to-end `list_emails` + `select_emails` with custom folder + sender + exactSubject
    //    and pending `message_moves` both into and out of `Orders`.
    let mut rec_stay = make_record(
        101,
        "alice@example.test",
        "Order shipped",
        "2026-12-26T01:00:00.000Z",
    );
    rec_stay.from_name = Some("Alice Bot".into());
    let mut rec_other_subj = make_record(
        102,
        "alice@example.test",
        "Invoice",
        "2026-12-26T02:00:00.000Z",
    );
    rec_other_subj.from_name = Some("Alice Bot".into());
    let mut rec_moving_out = make_record(
        103,
        "alice@example.test",
        "Order shipped",
        "2026-12-26T03:00:00.000Z",
    );
    rec_moving_out.from_name = Some("Alice Bot".into());
    f.service
        .store_message_batch(
            &orders_target,
            &[rec_stay, rec_other_subj, rec_moving_out],
            103,
        )
        .unwrap();

    let mut rec_inbox_stay = make_record(
        201,
        "alice@example.test",
        "Order shipped",
        "2026-12-26T04:00:00.000Z",
    );
    rec_inbox_stay.from_name = Some("Alice Bot".into());
    let mut rec_moving_in = make_record(
        202,
        "alice@example.test",
        "Order shipped",
        "2026-12-26T05:00:00.000Z",
    );
    rec_moving_in.from_name = Some("Alice Bot".into());
    f.service
        .store_message_batch(&f.inbox_target, &[rec_inbox_stay, rec_moving_in], 202)
        .unwrap();

    let id_for = |uid: u32| -> String {
        f.service
            .storage()
            .db
            .query_row("SELECT id FROM messages WHERE uid = ?1", [uid], |r| {
                r.get(0)
            })
            .unwrap()
    };
    let stay_id = id_for(101);
    let moving_out_id = id_for(103);
    let moving_in_id = id_for(202);
    for (msg_id, src_folder, uid, target) in [
        (&moving_out_id, &orders_id, 103u32, &f.inbox_id),
        (&moving_in_id, &f.inbox_id, 202u32, &orders_id),
    ] {
        f.service
            .storage()
            .db
            .execute(
                "INSERT INTO message_moves (
                    message_id, batch_id, account_id, mailbox_source_id, folder_id,
                    uid_validity, uid, target_folder_id, due_at, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 7, ?6, ?7, ?8, ?8)",
                params![
                    msg_id,
                    Uuid::new_v4().to_string(),
                    f.account_id,
                    f.inbox_target.mailbox_source_id,
                    src_folder,
                    uid,
                    target,
                    now
                ],
            )
            .unwrap();
    }

    let query = EmailListQuery {
        folder_id: Some(orders_id),
        from_address: Some("alice@example.test".into()),
        from_sender_name: Some("Alice Bot".into()),
        exact_subject: Some("Order shipped".into()),
        ..EmailListQuery::default()
    };
    let listed: Vec<String> = f
        .service
        .list_emails(&query)
        .unwrap()
        .items
        .into_iter()
        .map(|item| item.id)
        .collect();
    assert_eq!(listed, vec![moving_in_id.clone(), stay_id.clone()]);

    let selected: Vec<String> = f
        .service
        .select_emails(&query)
        .unwrap()
        .items
        .into_iter()
        .map(|item| item.id)
        .collect();
    assert_eq!(selected, vec![moving_in_id, stay_id]);
}

#[test]
fn notification_header_uses_primary_keys_only_without_analyze() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Storage::open(dir.path()).expect("open storage");
    let sql = format!(
        "SELECT m.subject, m.received_at, m.is_read {} AND m.id = 'msg-1' AND f.role = 'inbox' AND {} AND NOT {} AND NOT ({})",
        super::messages::VISIBLE_MESSAGES,
        super::messages::NOT_MOVING,
        super::messages::archived_sql!(),
        super::messages::blocked_sql!()
    );
    let plan = eqp(&storage.db, &sql);
    assert!(
        !plan.iter().any(|line| line.contains("SCAN ")),
        "notification_header must not full-scan any table: {plan:?}"
    );
    assert!(
        !plan.iter().any(|line| line.contains("TEMP B-TREE")),
        "notification_header must not build a temp B-tree: {plan:?}"
    );
}

#[test]
fn auto_group_senders_and_contact_conversations_stay_indexed_without_analyze() {
    let mut f = setup();
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut r1 = make_record(
        1,
        "alice@example.test",
        "Topic 1",
        "2026-12-28T08:00:00.000Z",
    );
    r1.message_id_header = Some("m1@example.test".into());
    let mut r2 = make_record(
        2,
        "alice@example.test",
        "Re: Topic 1",
        "2026-12-28T09:00:00.000Z",
    );
    r2.message_id_header = Some("m2@example.test".into());
    r2.in_reply_to = Some("<m1@example.test>".into());
    let r3 = make_record(3, "bob@example.test", "Solo", &now);
    f.service
        .store_message_batch(&f.inbox_target, &[r1, r2, r3], 3)
        .unwrap();

    // 1. Verify un-ANALYZEd EQP of AutoSenderSiblingSpec winner & grouped probes and batch count.
    let db = &f.service.storage().db;
    let winner_plan = eqp(
        db,
        "SELECT m.id
         FROM messages m INDEXED BY messages_by_folder
         JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
         WHERE m.remote_state = 'present' AND f.selectable = 1 AND m.folder_id = 'f1'
           AND (lower(m.from_address) = '' OR NOT EXISTS (
               SELECT 1
               FROM messages agm INDEXED BY messages_by_sender
               JOIN accounts aga ON aga.id = agm.account_id AND aga.mailbox_source_id = agm.mailbox_source_id
               JOIN folders agf ON agf.id = agm.folder_id AND agf.account_id = agm.account_id AND agf.mailbox_source_id = agm.mailbox_source_id
               WHERE lower(agm.from_address) = +lower(m.from_address)
                 AND agm.remote_state = 'present'
                 AND agf.selectable = 1
                 AND agf.role = 'inbox'
                 AND (agm.received_at > m.received_at OR (agm.received_at = m.received_at AND agm.id > m.id))
           ))
         ORDER BY m.received_at DESC, m.id DESC LIMIT 51",
    );
    assert!(
        winner_plan
            .iter()
            .any(|l| l.contains("SEARCH m USING INDEX messages_by_folder")),
        "auto-group outer query must drive via messages_by_folder: {winner_plan:?}"
    );
    assert!(
        winner_plan
            .iter()
            .any(|l| l.contains("SEARCH agm USING INDEX messages_by_sender (<expr>=?")),
        "auto-group sibling probe must seek messages_by_sender expression index: {winner_plan:?}"
    );
    assert!(
        !winner_plan
            .iter()
            .any(|l| l.contains("SCAN m") || l.contains("SCAN agm") || l.contains("TEMP B-TREE")),
        "auto-group query must not scan messages or build a temp B-tree: {winner_plan:?}"
    );

    let batch_count_plan = eqp(
        db,
        "SELECT lower(agm.from_address), COUNT(*), SUM(CASE WHEN agm.is_read = 0 THEN 1 ELSE 0 END)
         FROM messages agm INDEXED BY messages_by_sender
         JOIN accounts aga ON aga.id = agm.account_id AND aga.mailbox_source_id = agm.mailbox_source_id
         JOIN folders agf ON agf.id = agm.folder_id AND agf.account_id = agm.account_id AND agf.mailbox_source_id = agm.mailbox_source_id
         WHERE lower(agm.from_address) IN ('alice@example.test', 'bob@example.test')
           AND agm.remote_state = 'present'
           AND agf.selectable = 1
           AND agf.role = 'inbox'
         GROUP BY lower(agm.from_address)",
    );
    assert!(
        batch_count_plan
            .iter()
            .any(|l| l.contains("SEARCH agm USING INDEX messages_by_sender (<expr>=?)")),
        "batch count must seek messages_by_sender: {batch_count_plan:?}"
    );
    assert!(
        !batch_count_plan
            .iter()
            .any(|l| l.contains("SCAN agm") || l.contains("TEMP B-TREE")),
        "batch count must not scan messages or build a temp B-tree: {batch_count_plan:?}"
    );

    let single_count_plan = eqp(
        db,
        "SELECT COUNT(*), COALESCE(SUM(CASE WHEN agm.is_read = 0 THEN 1 ELSE 0 END), 0)
         FROM messages agm INDEXED BY messages_by_sender
         JOIN accounts aga ON aga.id = agm.account_id AND aga.mailbox_source_id = agm.mailbox_source_id
         JOIN folders agf ON agf.id = agm.folder_id AND agf.account_id = agm.account_id AND agf.mailbox_source_id = agm.mailbox_source_id
         WHERE lower(agm.from_address) = 'alice@example.test'
           AND agm.remote_state = 'present'
           AND agf.selectable = 1
           AND agf.role = 'inbox'",
    );
    assert!(
        single_count_plan
            .iter()
            .any(|l| l.contains("SEARCH agm USING INDEX messages_by_sender (<expr>=?)")),
        "single-address count must seek messages_by_sender: {single_count_plan:?}"
    );
    assert!(
        !single_count_plan
            .iter()
            .any(|l| l.contains("SCAN agm") || l.contains("TEMP B-TREE")),
        "single-address count must not scan or build a temp B-tree: {single_count_plan:?}"
    );

    let corr_member_plan = eqp(
        db,
        "SELECT sm.id
         FROM messages sm INDEXED BY messages_by_conversation
         JOIN accounts sa ON sa.id = sm.account_id AND sa.mailbox_source_id = sm.mailbox_source_id
         JOIN folders sf ON sf.id = sm.folder_id AND sf.account_id = sm.account_id AND sf.mailbox_source_id = sm.mailbox_source_id
         WHERE sm.account_id = 'a1' AND sm.conversation_id = 'c1' AND sm.conversation_id IS NOT NULL
           AND sm.remote_state = 'present' AND sf.selectable = 1
           AND (lower(sm.from_address) IN (SELECT value FROM json_each('[\"alice@example.test\"]'))
             OR ((sf.role = 'sent' OR lower(sm.from_address) IN (SELECT value FROM json_each('[\"me@example.test\"]')))
                 AND (instr(lower(sm.to_addresses), 'alice@example.test') > 0 OR instr(lower(sm.cc_addresses), 'alice@example.test') > 0 OR instr(sm.to_addresses, '\\u') > 0 OR instr(sm.cc_addresses, '\\u') > 0)
                 AND (
                   EXISTS (SELECT 1 FROM json_each(sm.to_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each('[\"alice@example.test\"]')))
                   OR EXISTS (SELECT 1 FROM json_each(sm.cc_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each('[\"alice@example.test\"]')))
                 )))",
    );
    assert!(
        corr_member_plan
            .iter()
            .any(|l| l.contains("SEARCH sm USING INDEX messages_by_conversation")),
        "correspondent thread-member query must seek messages_by_conversation: {corr_member_plan:?}"
    );
    assert!(
        !corr_member_plan.iter().any(|l| l.contains("COMPOUND QUERY")
            || l.contains("SCAN sm")
            || l.contains("SCAN sf")
            || l.contains("TEMP B-TREE")),
        "correspondent thread-member query must avoid compound UNION scans and temp B-trees: {corr_member_plan:?}"
    );

    // 2. Smoke-execute real list_emails and select_emails with empty and populated contact_aggregations,
    //    plus correspondent_addresses with group_conversations: true.
    let auto_query = EmailListQuery {
        folder_role: Some(FolderRole::Inbox),
        group_senders: true,
        auto_group_senders: true,
        group_conversations: true,
        ..Default::default()
    };
    let page_empty = f.service.list_emails(&auto_query).unwrap();
    assert_eq!(page_empty.items.len(), 2);
    let sel_empty = f.service.select_emails(&auto_query).unwrap();
    assert_eq!(sel_empty.items.len(), 1);

    f.service
        .set_contact_aggregation_scoped_with_options(
            "alice@example.test",
            None,
            false,
            None,
            None,
            true,
        )
        .unwrap();
    let page_exempt = f.service.list_emails(&auto_query).unwrap();
    assert_eq!(page_exempt.items.len(), 2);
    let sel_exempt = f.service.select_emails(&auto_query).unwrap();
    assert_eq!(sel_exempt.items.len(), 3);

    let corr_conv = f
        .service
        .list_emails(&EmailListQuery {
            correspondent_addresses: vec!["alice@example.test".into()],
            group_conversations: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(corr_conv.items.len(), 1);
    assert!(corr_conv.items[0].thread_group.is_some());
}

#[test]
fn header_backfill_pages_through_the_primary_key_without_temp_btree() {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    let plan = eqp(
        &storage.db,
        &super::category_backfill::PAGE_SQL
            .replace("?1", "'row-1'")
            .replace("?2", "200"),
    );
    assert!(
        plan.iter()
            .any(|line| line.contains("SEARCH messages") && line.contains("(id>?)")),
        "{plan:?}"
    );
    assert!(
        !plan.iter().any(|line| line.contains("SCAN messages")
            || line.contains("SCAN message_move_resolutions")
            || line.contains("TEMP B-TREE")),
        "{plan:?}"
    );
}

#[test]
fn flag_receipt_checks_use_position_and_queue_keys_without_analyze() {
    let mut f = setup();
    for n in [0, 1, 32] {
        if n > 0 {
            let records: Vec<_> = (1..=n)
                .map(|uid| make_record(uid, "a@example.test", "Flag", "2026-01-01T00:00:00Z"))
                .collect();
            f.service
                .store_message_batch(&f.inbox_target, &records, n)
                .unwrap();
            f.service.storage().db.execute("INSERT OR IGNORE INTO flag_changes(message_id, flag, wanted, created_at, updated_at) SELECT id, 'seen', 1, 't', 't' FROM messages WHERE folder_id=?1",[&f.inbox_id]).unwrap();
        }
        let db = &f.service.storage().db;
        let mut sql = super::flag_changes::CURRENT_CHANGE.to_owned();
        for param in (1..=12).rev() {
            sql = sql.replace(&format!("?{param}"), "1");
        }
        let plan = eqp(db, &sql);
        for table in ["c", "m", "a", "s", "v", "f"] {
            assert!(
                plan.iter()
                    .any(|line| line.contains(&format!("SEARCH {table} USING"))),
                "{plan:?}"
            );
        }
        assert!(
            !plan.iter().any(|line| line.contains("TEMP B-TREE")),
            "{plan:?}"
        );
    }
}

#[test]
fn pending_move_overrides_archive_only_until_undo_and_uses_point_lookups() {
    let mut f = setup();
    let sql = format!(
        "SELECT {}, {}, {} FROM messages m JOIN folders f ON f.id=m.folder_id WHERE m.id='test'",
        super::messages::archived_sql!(),
        super::messages::snoozed_sql!(),
        super::messages::set_aside_sql!(),
    );
    let check_plan = |f: &Fixture| {
        let plan = eqp(&f.service.storage().db, &sql);
        assert!(
            plan.iter().any(|line| line.contains("SEARCH moving USING")),
            "{plan:?}"
        );
        assert!(
            !plan
                .iter()
                .any(|line| line.contains("SCAN ") || line.contains("TEMP B-TREE")),
            "{plan:?}"
        );
    };
    check_plan(&f);
    let now = Utc::now();
    let rows = [1, 2].map(|uid| make_record(uid, "sender@example.test", "work", &now.to_rfc3339()));
    f.service
        .store_message_batch(&f.inbox_target, &rows, 2)
        .unwrap();
    let ids: Vec<String> = f
        .service
        .list_emails(&EmailListQuery {
            folder_id: Some(f.inbox_id.clone()),
            ..Default::default()
        })
        .unwrap()
        .items
        .into_iter()
        .map(|item| item.id)
        .collect();
    assert_eq!(ids.len(), 2);
    f.service.archive_messages(&ids).unwrap();
    let archived = |f: &Fixture| {
        f.service
            .mail_folders(&f.account_id)
            .unwrap()
            .into_iter()
            .find(|folder| folder.id == f.inbox_id)
            .unwrap()
            .archived_count
    };
    assert_eq!(archived(&f), 2);
    let mut batches = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        let batch = f
            .service
            .schedule_move(
                std::slice::from_ref(id),
                &f.archive_id,
                super::moves::MoveMode::All,
                now,
                chrono::Duration::seconds(5),
            )
            .unwrap();
        batches.push(batch.batch_id);
        check_plan(&f);
        assert_eq!(archived(&f), 1 - index as u32);
        assert!(!f.service.get_email(id).unwrap().summary.archived);
    }
    for batch in batches {
        f.service.cancel_move(&batch).unwrap();
    }
    assert_eq!(archived(&f), 2);
}

#[test]
fn clean_rebuild_checks_probe_messages_by_primary_key() {
    let f = setup();
    let db = &f.service.storage().db;
    for sql in [
        super::repair::moves::INVALID_OWNERS,
        super::deletions::REBUILD_SELECTIONS,
    ] {
        let plan = eqp(db, sql);
        assert!(
            plan.iter()
                .any(|line| line.contains("SEARCH m USING INDEX sqlite_autoindex_messages_1")),
            "{plan:?}"
        );
        assert!(
            !plan
                .iter()
                .any(|line| eqp_line_scans_table(line, "m") || line.contains("TEMP B-TREE")),
            "{plan:?}"
        );
    }
    let counts = eqp(db, super::repair::moves::INVALID_COUNTS);
    for index in ["move_executions_page", "move_resolutions_batch"] {
        assert!(counts.iter().any(|line| line.contains(index)), "{counts:?}");
    }
}

#[test]
fn move_history_and_claims_stay_indexed_without_analyze() {
    let mut f = setup();
    for n in [0, 1, 32] {
        if n > 0 {
            let rows: Vec<_> = (1..=n)
                .map(|uid| make_record(uid, "a@example.test", "Move", "2026-01-01T00:00:00Z"))
                .collect();
            f.service
                .store_message_batch(&f.inbox_target, &rows, n)
                .unwrap();
            let db = &f.service.storage().db;
            db.execute_batch(
                "INSERT OR IGNORE INTO message_move_batches(batch_id,account_id,mailbox_source_id,total,executing,updated_at)
                 SELECT id,account_id,mailbox_source_id,1,1,'t' FROM messages;",
            ).unwrap();
            db.execute(
                "INSERT OR IGNORE INTO message_moves(message_id,batch_id,account_id,mailbox_source_id,folder_id,uid_validity,uid,target_folder_id,due_at,created_at)
                 SELECT id,id,account_id,mailbox_source_id,folder_id,uid_validity,uid,?1,'t','t'
                 FROM messages WHERE id NOT IN (SELECT message_id FROM message_move_resolutions)", [&f.archive_id],
            ).unwrap();
            db.execute_batch(
                "INSERT INTO message_move_resolutions(message_id,batch_id,account_id,mailbox_source_id,folder_id,uid_validity,uid,target_folder_id,step,position_version,state,reason,updated_at)
                 SELECT message_id,batch_id,account_id,mailbox_source_id,folder_id,uid_validity,uid,target_folder_id,step,position_version,'pending','unknown','t'
                 FROM message_moves WHERE uid%2=1;
                 INSERT OR IGNORE INTO move_recovery_copies(request_id,account_id,mailbox_source_id,batch_id,message_id,target_folder_id,copy_id)
                 SELECT message_id,account_id,mailbox_source_id,batch_id,message_id,target_folder_id,message_id FROM message_move_resolutions;",
            ).unwrap();
        }
        let sparse = eqp(
            &f.service.storage().db,
            "SELECT coalesce(mv.position_version,0),coalesce(mv.content_version,0)
             FROM messages m LEFT JOIN message_versions mv ON mv.message_id=m.id
             WHERE m.id='held' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
               AND m.id NOT IN (SELECT message_id FROM message_content_pending)",
        );
        for probe in [
            "SEARCH mv USING PRIMARY KEY",
            "message_move_resolutions",
            "message_content_pending",
        ] {
            assert!(sparse.iter().any(|line| line.contains(probe)), "{sparse:?}");
        }
        assert!(
            !sparse
                .iter()
                .any(|line| line.contains("SCAN ") || line.contains("TEMP B-TREE")),
            "{sparse:?}"
        );
        use super::moves::batches::{ACTIONS, CONTENT, EXPIRY, ITEMS, PAGE};
        use super::moves::checks::{DUE, REMOTE_CLAIMED, SNAPSHOT, TARGET_SEEN};
        for (template, index) in [
            (PAGE, "move_batches_account"),
            (ITEMS, "move_executions_page"),
            (ITEMS, "move_resolutions_batch"),
            (CONTENT, "sqlite_autoindex_messages_1"),
            (ACTIONS, "sqlite_autoindex_message_action_states_1"),
            (
                super::moves::recovery::RELEASE_PAGE,
                "sqlite_autoindex_message_move_resolutions_1",
            ),
            (
                super::moves::recovery::LINKED,
                "sqlite_autoindex_message_move_resolutions_1",
            ),
            (EXPIRY, "move_batch_expiry"),
            (DUE, "move_checks_due"),
            (SNAPSHOT, "SEARCH r USING INDEX move_checks_due"),
            (SNAPSHOT, "SEARCH e USING PRIMARY KEY"),
            (REMOTE_CLAIMED, "move_checks_remote"),
            (TARGET_SEEN, "move_checks_location"),
        ] {
            let mut sql = template.to_owned();
            for n in 1..=4 {
                sql = sql.replace(&format!("?{n}"), "'x'");
            }
            let plan = eqp(&f.service.storage().db, &sql);
            assert!(plan.iter().any(|l| l.contains(index)), "{plan:?}");
            assert!(
                !plan
                    .iter()
                    .any(|l| (l.contains("SCAN ") && l != "SCAN CONSTANT ROW")
                        || l.contains("TEMP B-TREE")),
                "{plan:?}"
            );
        }
        use super::moves::recovery::{COPY_RECEIPT, CURRENT, RELEASABLE};
        use super::moves::{
            settlement::{CURRENT_RECEIPT, REMOTE_MAPPING, TARGET_CLAIMED},
            transfer::COMPATIBLE,
        };
        for template in [
            CURRENT,
            RELEASABLE,
            COMPATIBLE,
            TARGET_CLAIMED,
            REMOTE_MAPPING,
            CURRENT_RECEIPT,
            COPY_RECEIPT,
        ] {
            let mut sql = template.to_owned();
            for n in (1..=12).rev() {
                sql = sql.replace(&format!("?{n}"), "'x'");
            }
            let plan = eqp(&f.service.storage().db, &sql);
            let expected = if template == TARGET_CLAIMED {
                "move_checks_location"
            } else if template == COPY_RECEIPT {
                "sqlite_autoindex_move_recovery_copies_1"
            } else if template == REMOTE_MAPPING || template == CURRENT_RECEIPT {
                "sqlite_autoindex_message_moves_1"
            } else {
                "sqlite_autoindex_messages_1"
            };
            assert!(
                plan.iter().any(|l| l.contains(expected)
                    || (expected == "sqlite_autoindex_message_moves_1"
                        && l.contains("move_executions_page (batch_id=? AND message_id=?)"))),
                "{plan:?}"
            );
            assert!(
                !plan
                    .iter()
                    .any(|l| (l.contains("SCAN ") && l != "SCAN CONSTANT ROW")
                        || l.contains("TEMP B-TREE")),
                "{plan:?}"
            );
        }
        use super::moves::journal::{HANDOFF, PREPARE, SAVE_RECEIPT};
        for query in [PREPARE, SAVE_RECEIPT, HANDOFF] {
            let mut sql = query.to_owned();
            for param in (1..=21).rev() {
                sql = sql.replace(&format!("?{param}"), "1");
            }
            let plan = eqp(&f.service.storage().db, &sql);
            for index in [
                "sqlite_autoindex_message_moves_1",
                "sqlite_autoindex_messages_1",
            ] {
                assert!(
                    plan.iter().any(|l| l.contains(index)
                        || (index == "sqlite_autoindex_message_moves_1"
                            && l.contains("move_executions_page (batch_id=? AND message_id=?)"))),
                    "{sql}: {plan:?}"
                );
            }
            assert!(
                !plan
                    .iter()
                    .any(|l| l.contains("SCAN ") || l.contains("TEMP B-TREE")),
                "{sql}: {plan:?}"
            );
        }
        for (sql, index) in [
            (
                "SELECT m.id FROM messages m WHERE m.folder_id='f' AND m.remote_state='present'
                 AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) ORDER BY m.received_at DESC,m.id DESC LIMIT 50",
                "messages_by_folder",
            ),
            (
                "UPDATE message_move_resolutions SET evidence_version=evidence_version+1,source_seen=1 WHERE folder_id='f'
                 AND uid_validity=1 AND uid=1 AND source_seen=0",
                "move_resolutions_source",
            ),
            (
                "SELECT b.raw_sha256 FROM message_bodies b JOIN messages m ON m.id=b.message_id
                 WHERE m.id='m' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.body_state='ready' AND b.is_partial=0",
                "sqlite_autoindex_messages_1",
            ),
            (
                "SELECT * FROM message_moves WHERE account_id='a' AND (started=1 OR due_at<='t') ORDER BY due_at,folder_id,uid",
                "message_moves_due_order",
            ),
            (
                "SELECT b.raw_sha256,b.raw_size FROM message_bodies b JOIN messages m ON m.id=b.message_id
                 WHERE m.id='m' AND m.body_state='ready' AND m.id IN (SELECT message_id FROM message_move_resolutions) AND b.is_partial=0 AND b.raw_size>0",
                "sqlite_autoindex_message_bodies_1",
            ),
            (
                "DELETE FROM flag_changes WHERE message_id='m' AND flag='seen' AND operation_version=2 AND state='pending'",
                "sqlite_autoindex_flag_changes_1",
            ),
            (
                "SELECT message_id FROM message_moves WHERE folder_id='f' OR target_folder_id='f'",
                "message_moves_target",
            ),
            (
                "SELECT message_id,batch_id,state FROM message_move_resolutions WHERE folder_id='f' OR target_folder_id='f'",
                "move_checks_remote",
            ),
            (
                "SELECT 1 FROM messages m JOIN message_deletions d ON d.message_id=m.id WHERE m.folder_id='f' AND d.started=1",
                "sqlite_autoindex_message_deletions_1",
            ),
            (
                "DELETE FROM message_move_batches WHERE account_id='a' AND mailbox_source_id='s'",
                "move_batches_account",
            ),
            (
                "SELECT * FROM message_moves WHERE folder_id='f'",
                "message_moves_source",
            ),
            (
                "SELECT * FROM message_move_batches WHERE account_id='a' AND mailbox_source_id='s' ORDER BY updated_at DESC,batch_id DESC LIMIT 100",
                "move_batches_account",
            ),
            (
                "SELECT * FROM message_move_resolutions WHERE batch_id='b' ORDER BY message_id",
                "move_resolutions_batch",
            ),
            (
                "SELECT * FROM message_move_resolutions WHERE account_id='a' AND mailbox_source_id='s' AND state='pending' ORDER BY message_id",
                "move_resolutions_account",
            ),
            (
                "SELECT * FROM message_move_resolutions WHERE target_folder_id='f' AND state='pending' ORDER BY message_id",
                "move_resolutions_target",
            ),
            (
                "SELECT * FROM message_move_resolutions WHERE folder_id='f' AND uid_validity=1 AND uid=1",
                "move_resolutions_source",
            ),
            (
                "SELECT id FROM folders WHERE account_id='a' AND mailbox_source_id='s' AND move_retention=1",
                "move_retention_per_source",
            ),
        ] {
            let plan = eqp(&f.service.storage().db, sql);
            assert!(plan.iter().any(|l| l.contains(index)), "{sql}: {plan:?}");
            assert!(
                !plan
                    .iter()
                    .any(|l| l.contains("SCAN ") || l.contains("TEMP B-TREE")),
                "{sql}: {plan:?}"
            );
        }
    }
}

#[test]
fn provider_evidence_uses_position_and_member_indexes_at_every_fill_level() {
    use super::messages::provider::{PAGE, PRIORITY};
    let mut f = setup();
    let rows = (1..=4)
        .map(|uid| make_record(uid, "a@example.test", "Test", "2026-10-18T09:00:00.000Z"))
        .collect::<Vec<_>>();
    f.service
        .store_message_batch(&f.inbox_target, &rows, 4)
        .unwrap()
        .unwrap();
    let db = &f.service.storage().db;
    for filled in [0, 1, 4] {
        db.execute("INSERT OR IGNORE INTO message_provider_identities SELECT id,account_id,mailbox_source_id,'imap_emailid','Case',0 FROM messages WHERE uid<=?1",[filled]).unwrap();
        for sql in [
            PAGE,
            PRIORITY,
            super::message_identity::POSITIONS,
            super::message_identity::RELATED,
            super::organization::HEADER_CANDIDATES,
            super::organization::PIN_RECORD,
            super::organization::SENT_BINDINGS,
            super::organization::REPAIR_RECORD,
            super::organization::HEADER_MEMBERS,
            "SELECT sibling_id FROM message_object_links WHERE message_id=?1",
            super::deletions::BATCH_MEMBERS,
            super::deletions::BATCH_FILES,
            super::deletions::SAVED_PROOF,
            super::exchange::PREVIOUS,
            super::exchange::LEGACY,
            super::messages::label_groups::SOURCES,
            "SELECT 1 FROM label_folder_effects WHERE folder_id=?1",
            super::messages::label_groups::PREVIOUS,
            super::messages::label_groups::PAIRS,
            super::originals::MEMBERS,
            super::originals::REFERENCES,
            "SELECT sibling_id FROM label_display_links WHERE message_id=?1",
            "SELECT delivery_key FROM delivery_groups WHERE message_id=?1",
            "SELECT id FROM label_header_barriers WHERE id=?1",
            "SELECT id FROM label_membership_changes WHERE id=?1",
        ] {
            let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let plan = stmt
                .query_map(
                    rusqlite::params_from_iter(vec![0; stmt.parameter_count()]),
                    |r| r.get::<_, String>(3),
                )
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
                .join("\n");
            assert!(
                !plan.lines().any(|line| line.contains("TEMP B-TREE")
                    && !(sql.contains("label_membership_changes")
                        && line.contains("count(DISTINCT)")))
                    && !plan
                        .lines()
                        .any(|line| line.starts_with("SCAN ") && !line.contains(" VIRTUAL TABLE ")),
                "{plan}"
            );
            if sql == super::organization::HEADER_CANDIDATES {
                assert!(plan.contains("messages_by_message_id"), "{plan}");
                assert!(plan.contains("messages_by_original_message_id"), "{plan}");
                assert!(plan.contains("outbox_by_message_id"), "{plan}");
            }
            if sql == super::organization::HEADER_MEMBERS {
                // One indexed expansion from the seed position, with no
                // nested member probes for each label in the same group.
                assert_eq!(
                    plan.matches("provider_identity_members").count(),
                    1,
                    "{plan}"
                );
            }
            if sql.starts_with("SELECT message_id") {
                assert!(plan.contains("provider_identity_members"), "{plan}");
            }
        }
    }
}

#[test]
fn cache_usage_groups_by_blob_index_without_scanning_headers() {
    let mut f = setup();
    let rows = (1..=4)
        .map(|uid| make_record(uid, "a@example.test", "Test", "2026-10-18T09:00:00.000Z"))
        .collect::<Vec<_>>();
    f.service
        .store_message_batch(&f.inbox_target, &rows, 4)
        .unwrap()
        .unwrap();
    let db = &f.service.storage().db;
    for filled in [0, 1, 4] {
        db.execute("INSERT OR IGNORE INTO message_bodies
            (message_id,raw_sha256,raw_size,sanitizer_version,links,remote_images_blocked,truncated,fetched_at)
            SELECT id,'shared',42,1,'[]',0,0,received_at FROM messages WHERE uid<=?1", [filled]).unwrap();
        db.execute(
            "UPDATE messages SET body_state='ready', body_retention='cache' WHERE uid<=?1",
            [filled],
        )
        .unwrap();
        let sql = super::offline::CACHE_BYTES;
        let plan = eqp(db, sql).join("\n");
        assert!(
            plan.contains("message_bodies_raw_sha256")
                && plan.contains("SEARCH m ")
                && !plan.contains("TEMP B-TREE"),
            "{plan}"
        );
        let bytes: i64 = db.query_row(sql, [], |r| r.get(0)).unwrap();
        assert_eq!(bytes, if filled == 0 { 0 } else { 42 });
    }
}

#[test]
fn calendar_items_candidate_query_uses_messages_by_account_without_temp_btree() {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    let db = &storage.db;
    let empty_presence = QueryTablePresence::load(db).unwrap();
    let mut full_presence = QueryTablePresence::load(db).unwrap();
    full_presence.has_deletions = true;
    full_presence.has_pending_flag_changes = true;
    full_presence.has_moves = true;
    full_presence.has_archives = true;
    full_presence.has_active_snoozes = true;
    full_presence.has_set_aside = true;
    full_presence.has_priority_senders = true;
    full_presence.has_blocked_senders = true;

    for (label, presence) in [("empty", &empty_presence), ("overlays", &full_presence)] {
        for (include_archived, has_parts) in
            [(true, true), (true, false), (false, true), (false, false)]
        {
            let sql =
                super::action_items::calendar_candidate_sql(include_archived, presence, has_parts);
            let plan = eqp(
                db,
                &sql.replace("?1", "'acct-1'")
                    .replace("?2", "'2026-01-01T00:00:00.000Z'")
                    .replace("?3", "150"),
            );
            assert!(
                plan.iter()
                    .any(|line| line.contains("SEARCH m ") && line.contains("messages_by_account")),
                "calendar candidate query ({label}, archived={include_archived}, parts={has_parts}) must drive from messages_by_account: {plan:?}"
            );
            assert!(
                !plan.iter().any(|line| line.contains("SCAN m ")
                    || line.contains("SCAN message_parts")
                    || line.contains("SCAN message_bodies")
                    || line.contains("SCAN message_archives")
                    || line.contains("SCAN message_snoozes")
                    || line.contains("SCAN message_set_aside")
                    || line.contains("SCAN message_deletions")
                    || line.contains("SCAN message_moves")
                    || line.contains("SCAN sender_rules")),
                "calendar candidate query ({label}, archived={include_archived}, parts={has_parts}) must not SCAN large or overlay tables: {plan:?}"
            );
            assert!(
                !plan.iter().any(|line| line.contains("TEMP B-TREE")),
                "calendar candidate query ({label}, archived={include_archived}, parts={has_parts}) must avoid TEMP B-TREE: {plan:?}"
            );
        }
    }
}

#[test]
fn upstream_body_recovery_only_probes_the_mailbox_by_primary_key() {
    let f = setup();
    let db = &f.service.storage().db;
    let sql = include_str!("migrations/0094_mail_identity_and_content.sql");
    let statement = |prefix: &str| sql[sql.find(prefix).unwrap()..].split_once(';').unwrap().0;
    for query in [
        statement("INSERT OR IGNORE INTO body_inflight(message_id)"),
        statement("UPDATE body_inflight SET rebuilding=1"),
        super::bodies::RECOVER_INFLIGHT,
    ] {
        let plan = eqp(db, query);
        for table in ["m", "b", "messages", "message_bodies"] {
            assert!(
                !plan.iter().any(|line| eqp_line_scans_table(line, table)),
                "{query}: {plan:?}"
            );
        }
        assert!(
            plan.iter()
                .any(|line| line.contains("SEARCH m ") && line.contains("id=?")),
            "{query}: {plan:?}"
        );
    }
}

#[test]
fn label_representative_visits_only_linked_positions_without_analyze() {
    let dir = TempDir::new().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    let sql = super::messages::label_representative_sql();
    let mut stmt = storage
        .db
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap();
    let plan: Vec<String> = stmt
        .query_map(
            rusqlite::params_from_iter(std::iter::repeat_n("account", stmt.parameter_count())),
            |row| row.get(3),
        )
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|line| line.starts_with("SEARCH cm ") && line.contains("(id=?)")),
        "{plan:?}"
    );
    assert!(
        plan.iter()
            .any(|line| line.contains("provider_identity_members")),
        "{plan:?}"
    );
    for table in ["cf", "v"] {
        assert!(
            plan.iter()
                .any(|line| line.starts_with(&format!("SEARCH {table} "))),
            "{table}: {plan:?}"
        );
    }
    assert!(
        !plan.iter().any(|line| {
            line.contains("sqlite_autoindex_messages_2 (folder_id=? AND uid_validity=?)")
                || line.contains("SCAN m")
        }),
        "label_representative_sql must not scan a folder via messages_2: {plan:?}"
    );
    for query in [
        "SELECT archive_key FROM organization_keys WHERE message_id = ?1",
        "SELECT sibling_id FROM label_display_links WHERE message_id = ?1",
        "SELECT 1 FROM label_membership_changes WHERE id = ?1",
    ] {
        let mut qstmt = storage
            .db
            .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
            .unwrap();
        let qplan: Vec<String> = qstmt
            .query_map(["msg-1"], |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            !qplan.iter().any(|line| {
                line.contains("sqlite_autoindex_messages_2 (folder_id=? AND uid_validity=?)")
                    || line.contains("SCAN m")
            }),
            "{query} must not scan a folder via messages_2: {qplan:?}"
        );
    }
}

#[test]
fn server_archive_all_mail_list_stays_indexed_without_analyze() {
    let f = setup();
    let db = &f.service.storage().db;
    db.execute(
        "UPDATE mail_connections SET host = 'imap.gmail.com' WHERE account_id = ?1 AND protocol = 'imap'",
        [&f.account_id],
    )
    .unwrap();
    db.execute(
        "UPDATE folders SET role = 'other', attributes = '[\"\\\\All\"]' WHERE id = ?1",
        [&f.archive_id],
    )
    .unwrap();
    let sql = "SELECT m.id
        FROM folders f
        JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
        CROSS JOIN messages m INDEXED BY messages_by_folder ON m.folder_id = f.id
        WHERE f.selectable = 1 AND f.id IN (?1)
          AND m.account_id = f.account_id AND m.mailbox_source_id = f.mailbox_source_id
          AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
          AND (f.id NOT IN (?2) OR NOT EXISTS (
              SELECT 1 FROM label_display_links al_l
              CROSS JOIN messages al_m ON al_m.id = al_l.sibling_id
              CROSS JOIN folders al_f ON al_f.id = COALESCE((SELECT al_v.target_folder_id FROM message_moves al_v WHERE al_v.message_id = al_m.id), al_m.folder_id)
                   AND al_f.account_id = al_m.account_id AND al_f.mailbox_source_id = al_m.mailbox_source_id
              WHERE al_l.message_id = m.id
                AND al_m.remote_state = 'present'
                AND al_m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                AND NOT EXISTS (SELECT 1 FROM message_deletions al_d WHERE al_d.message_id = al_m.id)
                AND al_f.selectable = 1 AND al_f.move_retention = 0
                AND al_f.role IN ('inbox', 'sent', 'drafts', 'trash', 'junk')
          ))
        ORDER BY m.received_at DESC, m.id DESC
        LIMIT 50";
    let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    let plan: Vec<String> = stmt
        .query_map(params![f.archive_id, f.archive_id], |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        plan.iter().any(|line| line.contains("messages_by_folder")),
        "server_archive query must drive from messages_by_folder: {plan:?}"
    );
    assert!(
        !plan.iter().any(|line| eqp_line_scans_table(line, "m")
            || eqp_line_scans_table(line, "al_l")
            || line.contains("TEMP B-TREE")),
        "server_archive query must not scan messages/label_display_links or create temp B-tree without ANALYZE: {plan:?}"
    );

    // Regression (Round 2 H1): verify ConversationSiblingSpec (`sm`/`sf`) correlated subquery
    // uses non-colliding `al_*` aliases and stays indexed on `label_display_links` without ANALYZE.
    let conv_sql = "SELECT m.id
        FROM folders f
        JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
        CROSS JOIN messages m INDEXED BY messages_by_folder ON m.folder_id = f.id
        WHERE f.selectable = 1 AND f.id IN (?1)
          AND m.account_id = f.account_id AND m.mailbox_source_id = f.mailbox_source_id
          AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
          AND NOT EXISTS (
              SELECT 1 FROM messages sm INDEXED BY messages_by_conversation
              JOIN accounts sa ON sa.id = sm.account_id AND sa.mailbox_source_id = sm.mailbox_source_id
              JOIN folders sf ON sf.id = sm.folder_id AND sf.account_id = sm.account_id AND sf.mailbox_source_id = sm.mailbox_source_id
              WHERE sm.account_id = m.account_id
                AND sm.conversation_id = m.conversation_id
                AND sm.conversation_id IS NOT NULL
                AND sm.id != m.id
                AND sm.remote_state = 'present'
                AND sf.selectable = 1 AND sf.id IN (?2)
                AND (sf.id NOT IN (?3) OR NOT EXISTS (
                    SELECT 1 FROM label_display_links al_l
                    CROSS JOIN messages al_m ON al_m.id = al_l.sibling_id
                    CROSS JOIN folders al_f ON al_f.id = al_m.folder_id
                         AND al_f.account_id = al_m.account_id AND al_f.mailbox_source_id = al_m.mailbox_source_id
                    WHERE al_l.message_id = sm.id
                      AND al_m.remote_state = 'present'
                      AND al_f.selectable = 1 AND al_f.move_retention = 0
                      AND al_f.role IN ('inbox', 'sent', 'drafts', 'trash', 'junk')
                ))
                AND (sm.received_at > m.received_at OR (sm.received_at = m.received_at AND sm.id > m.id))
          )
        ORDER BY m.received_at DESC, m.id DESC
        LIMIT 50";
    let mut conv_stmt = db
        .prepare(&format!("EXPLAIN QUERY PLAN {conv_sql}"))
        .unwrap();
    let conv_plan: Vec<String> = conv_stmt
        .query_map(params![f.archive_id, f.archive_id, f.archive_id], |row| {
            row.get(3)
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        !conv_plan.iter().any(|line| eqp_line_scans_table(line, "m")
            || eqp_line_scans_table(line, "sm")
            || eqp_line_scans_table(line, "al_l")
            || line.contains("TEMP B-TREE")),
        "conversation-grouped server_archive must keep label_display_links & sibling lookups indexed: {conv_plan:?}"
    );

    // Also verify `migrate_local_archives` stays indexed without ANALYZE and uses no temp B-tree.
    let inbox_id: String = db
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = 'inbox' LIMIT 1",
            [&f.account_id],
            |r| r.get(0),
        )
        .unwrap();
    let source_id: String = db
        .query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [&f.account_id],
            |r| r.get(0),
        )
        .unwrap();
    let migrate_sql = "SELECT m.id, (SELECT archive_key FROM organization_keys WHERE message_id = m.id)
        FROM messages m INDEXED BY messages_by_folder
        WHERE m.folder_id = ?1
          AND m.account_id = ?2
          AND m.mailbox_source_id = ?3
          AND m.remote_state = 'present'
          AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
          AND EXISTS (SELECT 1 FROM message_archives ma
              WHERE ma.account_id = m.account_id AND ma.mailbox_source_id = m.mailbox_source_id
                AND ma.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id = m.id))
        ORDER BY m.received_at DESC, m.id DESC
        LIMIT 501";
    let mut migrate_stmt = db
        .prepare(&format!("EXPLAIN QUERY PLAN {migrate_sql}"))
        .unwrap();
    let migrate_plan: Vec<String> = migrate_stmt
        .query_map(params![inbox_id, f.account_id, source_id], |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        migrate_plan
            .iter()
            .any(|line| line.contains("messages_by_folder")),
        "migrate_local_archives must drive from messages_by_folder: {migrate_plan:?}"
    );
    assert!(
        !migrate_plan
            .iter()
            .any(|line| eqp_line_scans_table(line, "m") || line.contains("TEMP B-TREE")),
        "migrate_local_archives must not scan messages or use temp B-tree without ANALYZE: {migrate_plan:?}"
    );
}

#[test]
fn subscriptions_scan_sql_uses_messages_by_sender_without_temp_btree() {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    let db = &storage.db;
    let empty_presence = QueryTablePresence::load(db).unwrap();
    let mut full_presence = QueryTablePresence::load(db).unwrap();
    full_presence.has_deletions = true;
    full_presence.has_moves = true;

    for (label, presence) in [("empty", &empty_presence), ("overlays", &full_presence)] {
        for account_count in [None, Some(2)] {
            let sql = super::subscriptions::subscriptions_scan_sql(presence, account_count);
            let sql_bound = match account_count {
                Some(2) => sql.replace("(?,?)", "('acct-1','acct-2')"),
                _ => sql,
            };
            let plan = eqp(db, &sql_bound);
            assert!(
                plan.iter()
                    .any(|line| line.contains("SCAN m USING INDEX messages_by_sender")),
                "{label}/{account_count:?} must scan via messages_by_sender: {plan:?}"
            );
            assert!(
                !plan.iter().any(|line| line.contains("USE TEMP B-TREE")),
                "{label}/{account_count:?} must not use TEMP B-TREE: {plan:?}"
            );
            assert!(
                !plan
                    .iter()
                    .any(|line| line == "SCAN m" || line.contains("SCAN messages")),
                "{label}/{account_count:?} must not full-scan messages: {plan:?}"
            );
        }
    }
}

fn eqp_params(db: &Connection, sql: &str, values: impl rusqlite::Params) -> Vec<String> {
    let mut stmt = db
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap_or_else(|err| panic!("EXPLAIN failed for:\n{sql}\nerror: {err}"));
    stmt.query_map(values, |row| row.get::<_, String>(3))
        .expect("query_map eqp")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect eqp")
}

#[test]
fn subscription_cleanup_resolution_and_backfill_queries_avoid_full_scans_and_temp_btrees() {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    let db = &storage.db;
    let empty_presence = QueryTablePresence::load(db).unwrap();
    let mut full_presence = QueryTablePresence::load(db).unwrap();
    full_presence.has_deletions = true;
    full_presence.has_moves = true;
    full_presence.has_archives = true;

    for (label, presence) in [("empty", &empty_presence), ("overlays", &full_presence)] {
        let sql = super::archives::archive_inbox_senders_chunk_sql(presence);
        let plan = eqp_params(db, &sql, params!["news@example.test", "acc-1", 500i64]);
        assert!(
            plan.iter()
                .any(|l| l.contains("USING INDEX messages_by_sender")),
            "archive_inbox_senders_chunk/{label} must use messages_by_sender: {plan:?}"
        );
        assert!(
            !plan.iter().any(|l| l.contains("USE TEMP B-TREE")),
            "archive_inbox_senders_chunk/{label} must not use TEMP B-TREE: {plan:?}"
        );
        assert!(
            !plan
                .iter()
                .any(|l| l == "SCAN m" || l.contains("SCAN messages")),
            "archive_inbox_senders_chunk/{label} must not full-scan messages: {plan:?}"
        );
    }

    for filter in [
        "",
        " AND NOT (f.origin = 'remote' AND m.sync_link_state = 'linked')",
        " AND f.origin = 'remote' AND m.sync_link_state = 'linked'",
    ] {
        let count_sql = super::deletions::sender_trash_count_sql(filter);
        let count_plan = eqp_params(db, &count_sql, params!["news@example.test", "acc-1"]);
        assert!(
            count_plan
                .iter()
                .any(|l| l.contains("USING INDEX messages_by_sender")),
            "sender_trash_count ({filter}) must use messages_by_sender: {count_plan:?}"
        );
        assert!(
            !count_plan.iter().any(|l| l.contains("USE TEMP B-TREE")),
            "sender_trash_count ({filter}) must not use TEMP B-TREE: {count_plan:?}"
        );
        assert!(
            !count_plan
                .iter()
                .any(|l| l == "SCAN m" || l.contains("SCAN messages")),
            "sender_trash_count ({filter}) must not full-scan messages: {count_plan:?}"
        );

        let chunk_sql = super::deletions::sender_trash_chunk_sql(filter);
        let chunk_plan = eqp_params(
            db,
            &chunk_sql,
            params!["news@example.test", "acc-1", 500i64],
        );
        assert!(
            chunk_plan
                .iter()
                .any(|l| l.contains("USING INDEX messages_by_sender")),
            "sender_trash_chunk ({filter}) must use messages_by_sender: {chunk_plan:?}"
        );
        assert!(
            !chunk_plan.iter().any(|l| l.contains("USE TEMP B-TREE")),
            "sender_trash_chunk ({filter}) must not use TEMP B-TREE: {chunk_plan:?}"
        );
        assert!(
            !chunk_plan
                .iter()
                .any(|l| l == "SCAN m" || l.contains("SCAN messages")),
            "sender_trash_chunk ({filter}) must not full-scan messages: {chunk_plan:?}"
        );
    }

    let refresh_plan = eqp_params(
        db,
        super::deletions::refresh_deletion_batch_due_at_sql(),
        params!["batch-1", "2026-12-30T00:00:00.000Z"],
    );
    assert!(
        refresh_plan
            .iter()
            .any(|l| l.contains("message_deletions_batch")),
        "refresh_deletion_batch_due_at must use message_deletions_batch: {refresh_plan:?}"
    );
    assert!(
        !refresh_plan
            .iter()
            .any(|l| l.contains("SCAN message_deletions")),
        "refresh_deletion_batch_due_at must not full-scan message_deletions: {refresh_plan:?}"
    );
    assert!(
        !refresh_plan.iter().any(|l| l.contains("USE TEMP B-TREE")),
        "refresh_deletion_batch_due_at must not use TEMP B-TREE: {refresh_plan:?}"
    );

    let move_refresh_plan = eqp_params(
        db,
        super::moves::refresh_move_batch_due_at_sql(),
        params!["batch-1", "2026-12-30T00:00:00.000Z"],
    );
    assert!(
        move_refresh_plan.iter().any(|l| {
            (l.contains("message_moves_batch") || l.contains("move_executions_page"))
                && l.contains("(batch_id=?)")
        }),
        "refresh_move_batch_due_at must seek a batch_id index: {move_refresh_plan:?}"
    );
    assert!(
        !move_refresh_plan
            .iter()
            .any(|l| l.contains("SCAN message_moves")),
        "refresh_move_batch_due_at must not full-scan message_moves: {move_refresh_plan:?}"
    );
    assert!(
        !move_refresh_plan
            .iter()
            .any(|l| l.contains("USE TEMP B-TREE")),
        "refresh_move_batch_due_at must not use TEMP B-TREE: {move_refresh_plan:?}"
    );

    let by_id_plan = eqp_params(
        db,
        super::subscriptions::resolve_one_click_by_id_sql(),
        params!["msg-1", "acc-1", "news@example.test"],
    );
    assert!(
        by_id_plan
            .iter()
            .any(|l| l.contains("sqlite_autoindex_messages_1")),
        "resolve_one_click_by_id must probe messages PK: {by_id_plan:?}"
    );
    assert!(
        !by_id_plan
            .iter()
            .any(|l| l == "SCAN m" || l.contains("SCAN messages") || l.contains("USE TEMP B-TREE")),
        "resolve_one_click_by_id must not full-scan or TEMP B-TREE: {by_id_plan:?}"
    );

    let by_sender_plan = eqp_params(
        db,
        super::subscriptions::resolve_one_click_by_sender_sql(),
        params!["news@example.test", "acc-1", 10i64],
    );
    assert!(
        by_sender_plan
            .iter()
            .any(|l| l.contains("USING INDEX messages_by_sender")),
        "resolve_one_click_by_sender must use messages_by_sender: {by_sender_plan:?}"
    );
    assert!(
        !by_sender_plan
            .iter()
            .any(|l| l == "SCAN m" || l.contains("SCAN messages") || l.contains("USE TEMP B-TREE")),
        "resolve_one_click_by_sender must not full-scan or TEMP B-TREE: {by_sender_plan:?}"
    );

    let backfill_plan = eqp_params(
        db,
        super::bodies::prepare_unsubscribe_post_backfill_sql(),
        params!["", 128i64],
    );
    assert!(
        backfill_plan
            .iter()
            .any(|l| l.contains("sqlite_autoindex_messages_1")),
        "prepare_unsubscribe_post_backfill must scan messages PK cursor: {backfill_plan:?}"
    );
    assert!(
        !backfill_plan
            .iter()
            .any(|l| l == "SCAN m" || l.contains("SCAN messages") || l.contains("USE TEMP B-TREE")),
        "prepare_unsubscribe_post_backfill must not full-scan or TEMP B-TREE: {backfill_plan:?}"
    );
}
