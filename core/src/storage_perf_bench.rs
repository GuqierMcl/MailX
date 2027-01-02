//! Authentic on-disk 60,000-message multi-account / multi-folder SQLite WAL + FTS5
//! benchmark harness for storage query plans and startup recovery.
//!
//! Compiled only when the `test-support` feature is enabled.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

use rusqlite::params;
use serde_json::json;
use tokio::runtime::Handle;
use uuid::Uuid;

use crate::{
    Account, CreateAccountRequest, EmailListQuery, MailOverviewQuery, MailxCore,
    events::{CoreEvent, EventSink},
    mail::{FolderRole, MarkReadScope},
    secrets::{SecretStore, SecretStoreError, SecretValue},
    storage::{
        Storage,
        contacts::CandidateFilter,
        offline::{OfflineFolderScope, OfflineFolderSpec},
    },
    sync::folders::FolderRecord,
};

struct TempBenchDir(PathBuf);

impl TempBenchDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("mailx-storage-perf-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).expect("create storage perf temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempBenchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct MemSecrets(Mutex<HashMap<String, SecretValue>>);

impl SecretStore for MemSecrets {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().insert(key.to_owned(), value.clone());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

struct NoopEvents;
impl EventSink for NoopEvents {
    fn emit(&self, _event: &CoreEvent) {}
}

#[derive(Clone, Debug)]
pub struct PerfRow {
    pub name: String,
    pub runs: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub mean_ms: f64,
    pub note: String,
}

impl PerfRow {
    pub fn markdown_row(&self) -> String {
        format!(
            "| {} | {} | {:.2} | {:.2} | {:.2} | {} |",
            self.name, self.runs, self.p50_ms, self.p95_ms, self.mean_ms, self.note
        )
    }
}

fn measure<F, R>(name: &str, runs: usize, mut f: F) -> PerfRow
where
    F: FnMut() -> (R, String),
{
    let mut samples_ms = Vec::with_capacity(runs);
    let mut last_note = String::new();
    for _ in 0..runs {
        let t0 = Instant::now();
        let (_, note) = f();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        samples_ms.push(ms);
        last_note = note;
    }
    samples_ms.sort_by(|a, b| a.total_cmp(b));
    let mean_ms = samples_ms.iter().sum::<f64>() / samples_ms.len().max(1) as f64;
    let pct = |p: usize| -> f64 {
        let idx = ((samples_ms.len().saturating_sub(1)) * p) / 100;
        samples_ms[idx]
    };
    PerfRow {
        name: name.to_owned(),
        runs,
        p50_ms: pct(50),
        p95_ms: pct(95),
        mean_ms,
        note: last_note,
    }
}

fn create_account_req(name: &str, email: &str) -> CreateAccountRequest {
    serde_json::from_value(json!({
        "requestId": Uuid::new_v4().to_string(),
        "config": {
            "displayName": name,
            "emailAddress": email,
            "providerId": null,
            "imap": { "host": "127.0.0.1", "port": 143, "tls": "none", "username": email },
            "smtp": { "host": "127.0.0.1", "port": 25, "tls": "none", "username": email },
            "authentication": {
                "kind": "password",
                "mode": "shared",
                "password": { "action": "replace", "value": "bench-secret" }
            },
            "route": { "kind": "direct" }
        }
    }))
    .expect("valid bench account config")
}

struct SeededIds {
    acct1: Account,
    acct2: Account,
    acct1_inbox: String,
    acct1_newer_15k: String,
    acct1_older_15k: String,
    acct1_sent: String,
    acct1_archive: String,
    acct2_inbox: String,
    sample_inbox_msg_id: String,
    sample_older_msg_id: String,
    sample_tag_id: String,
}

fn seed_database(core: &MailxCore) -> SeededIds {
    let mut service = core.accounts().expect("lock service");
    let acct1 = service
        .create(create_account_req("Primary Work", "me@work.example.test"))
        .expect("create acct1");
    let acct2 = service
        .create(create_account_req(
            "Secondary Mail",
            "me2@corp.example.test",
        ))
        .expect("create acct2");

    let mk_folder =
        |remote: &str, name: &str, role: FolderRole, count: u32, unseen: u32| FolderRecord {
            remote_name: remote.into(),
            parent_remote_name: None,
            name: name.into(),
            delimiter: Some("/".into()),
            role,
            selectable: true,
            attributes: Vec::new(),
            status: Some(crate::imap::FolderStatus {
                messages: count,
                unseen,
                uid_next: Some(count + 1),
                uid_validity: Some(7),
                highest_modseq: None,
            }),
        };

    service
        .store_folders(
            &acct1.id,
            &acct1.mailbox_source_id,
            &[
                mk_folder("INBOX", "INBOX", FolderRole::Inbox, 106, 24),
                mk_folder("Newer15k", "Newer15k", FolderRole::Other, 15_000, 1_500),
                mk_folder("Older15k", "Older15k", FolderRole::Other, 15_000, 300),
                mk_folder("Sent", "Sent", FolderRole::Sent, 7_500, 0),
                mk_folder("Archive", "Archive", FolderRole::Archive, 7_394, 50),
            ],
        )
        .expect("store acct1 folders");

    service
        .store_folders(
            &acct2.id,
            &acct2.mailbox_source_id,
            &[
                mk_folder("INBOX", "INBOX", FolderRole::Inbox, 15_000, 2_000),
                mk_folder("Sent", "Sent", FolderRole::Sent, 200, 0),
            ],
        )
        .expect("store acct2 folders");

    let f1: HashMap<String, String> = service
        .sync_folders(&acct1.id, &acct1.mailbox_source_id)
        .expect("sync folders 1")
        .into_iter()
        .map(|(id, remote)| (remote, id))
        .collect();
    let f2: HashMap<String, String> = service
        .sync_folders(&acct2.id, &acct2.mailbox_source_id)
        .expect("sync folders 2")
        .into_iter()
        .map(|(id, remote)| (remote, id))
        .collect();

    let acct1_inbox = f1["INBOX"].clone();
    let acct1_newer_15k = f1["Newer15k"].clone();
    let acct1_older_15k = f1["Older15k"].clone();
    let acct1_sent = f1["Sent"].clone();
    let acct1_archive = f1["Archive"].clone();
    let acct2_inbox = f2["INBOX"].clone();
    let acct2_sent = f2["Sent"].clone();

    for (acct, fid) in [
        (&acct1, &acct1_inbox),
        (&acct1, &acct1_newer_15k),
        (&acct1, &acct1_older_15k),
        (&acct1, &acct1_sent),
        (&acct1, &acct1_archive),
        (&acct2, &acct2_inbox),
        (&acct2, &acct2_sent),
    ] {
        let target = crate::accounts::messages::SyncTarget {
            account_id: acct.id.clone(),
            mailbox_source_id: acct.mailbox_source_id.clone(),
            folder_id: fid.clone(),
            uid_validity: 7,
        };
        service
            .ensure_generation(&target, "2025-01-01")
            .expect("ensure generation");
    }

    let db = service.bench_db_mut();
    let tx = db.transaction().expect("seed 60k tx");
    let base_ts = chrono::DateTime::parse_from_rfc3339("2025-01-01T00:00:00.000Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let now_ts = "2026-12-26T08:00:00.000Z";
    let dummy_hash = "a".repeat(64);
    let mut sample_inbox_msg_id = String::new();
    let mut sample_older_msg_id = String::new();
    let sample_tag_id = "00000000-0000-4000-8000-100000000000".to_owned();
    let mut tag_msg_ids: Vec<String> = Vec::new();
    let mut uid_counter = 0u32;

    {
        let mut ins_msg = tx
            .prepare_cached(
                "INSERT INTO messages (
                    id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                    message_id_header, subject, from_name, from_address, to_addresses,
                    cc_addresses, reply_to_addresses, received_at, sent_at, size,
                    is_read, is_flagged, flags, has_attachment, remote_state, updated_at,
                    body_state, preview_state, preview, sync_link_state, body_retention,
                    conversation_id, threading_version, detected_category
                ) VALUES (
                    ?1, ?2, ?3, ?4, 7, ?5,
                    ?6, ?7, ?8, ?9, ?10,
                    ?11, '[]', ?12, ?12, ?13,
                    ?14, ?15, '[]', ?16, 'present', ?12,
                    ?17, ?18, ?19, 'linked', 'cache',
                    ?20, ?21, ?22
                )",
            )
            .unwrap();
        let mut ins_doc = tx
            .prepare_cached("INSERT INTO search_docs (email_id, has_body) VALUES (?1, ?2)")
            .unwrap();
        let mut ins_fts = tx
            .prepare_cached(
                "INSERT INTO search_fts (rowid, subject, people, preview, body, attachments)
                 VALUES (?1, ?2, ?3, ?4, ?5, '')",
            )
            .unwrap();
        let mut ins_body = tx
            .prepare_cached(
                "INSERT INTO message_bodies (
                    message_id, raw_sha256, raw_size, plain_text, sanitized_html,
                    sanitizer_version, links, remote_images_blocked, truncated, fetched_at
                ) VALUES (?1, ?2, 2048, ?3, '<p>cached</p>', ?4, '[]', 0, 0, ?5)",
            )
            .unwrap();

        let mut insert_batch = |acct: &Account,
                                folder_id: &str,
                                count: u32,
                                start_minute: i64,
                                is_sent: bool,
                                folder_tag: &str| {
            for i in 0..count {
                uid_counter += 1;
                let uid = i + 1;
                let id = format!("00000000-0000-4000-8000-{uid_counter:012}");
                let ts = (base_ts + chrono::Duration::minutes(start_minute + i64::from(i) * 5))
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                let sender_slot = i % 250;
                let (from_name, from_addr, to_json, cc_json) = if is_sent {
                    (
                        "Primary Work".to_owned(),
                        acct.email_address.clone(),
                        format!(
                            r#"[{{"name":"Partner {sender_slot}","address":"partner{sender_slot}@vendor.example.test"}}]"#
                        ),
                        if i % 7 == 0 {
                            r#"[{"name":"Alice Chen","address":"alice@partner.example.test"}]"#
                                .to_owned()
                        } else {
                            "[]".to_owned()
                        },
                    )
                } else if sender_slot == 0 {
                    (
                        "Alice Chen".to_owned(),
                        "alice@partner.example.test".to_owned(),
                        format!(r#"[{{"name":"Me","address":"{}"}}]"#, acct.email_address),
                        r#"[{"name":"Bob Li","address":"bob@partner.example.test"}]"#.to_owned(),
                    )
                } else if sender_slot == 1 {
                    (
                        "Spam Promo".to_owned(),
                        "blocked@spam.example.test".to_owned(),
                        format!(r#"[{{"name":"Me","address":"{}"}}]"#, acct.email_address),
                        "[]".to_owned(),
                    )
                } else {
                    (
                        format!("Sender {sender_slot}"),
                        format!(
                            "sender{sender_slot}@company{}.example.test",
                            sender_slot % 25
                        ),
                        format!(r#"[{{"name":"Me","address":"{}"}}]"#, acct.email_address),
                        "[]".to_owned(),
                    )
                };

                // Multi-message conversations: group every 3 messages in the same thread
                // plus cross-folder threads for Inbox + Sent + Archive.
                let conv_id =
                    if folder_tag == "acct1_inbox" || (folder_tag == "acct1_sent" && i < 106) {
                        format!("conv-inbox-{:04}", i / 3)
                    } else {
                        format!("conv-{folder_tag}-{:05}", i / 3)
                    };

                let is_read = if is_sent { true } else { i % 10 != 0 };
                let is_flagged = !is_sent && i % 40 == 0;
                let has_attachment = i % 12 == 0;
                let has_body = i % 6 == 0;
                let body_state = if has_body { "ready" } else { "missing" };
                let preview_state = if has_body { "ready" } else { "missing" };
                let preview = if has_body {
                    if i % 30 == 0 {
                        "本月电子发票及对账单已开具，请查收附件。"
                    } else {
                        "Weekly project status update and quarterly review summary."
                    }
                } else {
                    ""
                };
                let subject = if i % 40 == 0 {
                    format!("电子发票通知 #{uid_counter:06}")
                } else {
                    format!("Re: Project {folder_tag} Thread #{}", i / 3)
                };
                let category = match i % 5 {
                    0..=2 => "personal",
                    3 => "notifications",
                    _ => "newsletters",
                };
                let msg_hdr = format!("msg-{uid_counter}@mail.example.test");

                ins_msg
                    .execute(params![
                        id,
                        acct.id,
                        acct.mailbox_source_id,
                        folder_id,
                        uid,
                        msg_hdr,
                        subject,
                        from_name,
                        from_addr,
                        to_json,
                        cc_json,
                        ts,
                        16_384i64 + i64::from(i % 16_384),
                        is_read,
                        is_flagged,
                        has_attachment,
                        body_state,
                        preview_state,
                        preview,
                        conv_id,
                        crate::storage::conversations::THREADING_VERSION,
                        category,
                    ])
                    .unwrap();

                let people = format!("{from_name} {from_addr} {to_json} {cc_json}");
                ins_doc.execute(params![id, has_body]).unwrap();
                let rowid = tx.last_insert_rowid();
                let fts_body = if has_body {
                    if i % 30 == 0 {
                        "财务部通知：您的2026年第四季度电子发票已生成，请及时下载归档。"
                    } else {
                        "Synthetic indexed email body text for realistic WAL and FTS5 trigram B-tree."
                    }
                } else {
                    ""
                };
                ins_fts
                    .execute(params![rowid, subject, people, preview, fts_body])
                    .unwrap();

                if has_body {
                    ins_body
                        .execute(params![
                            id,
                            dummy_hash,
                            fts_body,
                            crate::mail::render::SANITIZER_VERSION,
                            ts
                        ])
                        .unwrap();
                }

                if folder_tag == "acct1_inbox" && i == 90 {
                    sample_inbox_msg_id = id.clone();
                }
                if folder_tag == "acct1_older_15k" && i == 14_980 {
                    sample_older_msg_id = id.clone();
                }
                if folder_tag == "acct1_newer_15k" && i < 200 {
                    tag_msg_ids.push(id);
                }
            }
        };

        // Older15k has oldest timestamps (simulating the 16s older archive folder!).
        insert_batch(
            &acct1,
            &acct1_older_15k,
            15_000,
            0,
            false,
            "acct1_older_15k",
        );
        insert_batch(
            &acct1,
            &acct1_archive,
            7_394,
            80_000,
            false,
            "acct1_archive",
        );
        insert_batch(&acct1, &acct1_sent, 7_500, 120_000, true, "acct1_sent");
        insert_batch(
            &acct1,
            &acct1_newer_15k,
            15_000,
            160_000,
            false,
            "acct1_newer_15k",
        );
        insert_batch(&acct1, &acct1_inbox, 106, 250_000, false, "acct1_inbox");

        // Account 2: 15,000 Focused Inbox + 200 Sent
        insert_batch(&acct2, &acct2_inbox, 15_000, 100_000, false, "acct2_inbox");
        insert_batch(&acct2, &acct2_sent, 200, 100_000, true, "acct2_sent");

        // Tags (5 tags, 200 message_tags)
        let alt_tag_id = "00000000-0000-4000-8000-100000000001".to_owned();
        for idx in 0..5u32 {
            let tid = format!("00000000-0000-4000-8000-10000000000{idx}");
            tx.execute(
                "INSERT INTO mail_tags (id, name, color, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, '#2563eb', ?3, ?4, ?4)",
                params![tid, format!("Tag {idx}"), idx, now_ts],
            )
            .unwrap();
        }
        for (i, id) in tag_msg_ids.iter().enumerate() {
            let tid = if i < 120 {
                sample_tag_id.as_str()
            } else {
                alt_tag_id.as_str()
            };
            tx.execute(
                "INSERT INTO message_tags (account_id, mailbox_source_id, archive_key, tag_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    acct1.id,
                    acct1.mailbox_source_id,
                    format!("i:{id}"),
                    tid,
                    now_ts
                ],
            )
            .unwrap();
        }

        // Sender rules (blocked + priority)
        tx.execute(
            "INSERT INTO sender_rules (address, is_priority, is_blocked, updated_at)
             VALUES ('blocked@spam.example.test', 0, 1, ?1)",
            params![now_ts],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO sender_rules (address, is_priority, is_blocked, updated_at)
             VALUES ('alice@partner.example.test', 1, 0, ?1)",
            params![now_ts],
        )
        .unwrap();
        for idx in 2..10 {
            tx.execute(
                "INSERT INTO sender_rules (address, is_priority, is_blocked, updated_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    format!("sender{idx}@company{}.example.test", idx % 25),
                    i32::from(idx < 5),
                    i32::from(idx >= 8),
                    now_ts
                ],
            )
            .unwrap();
        }

        // Contact aggregations (15 rules)
        for idx in 0..15 {
            let addr = if idx == 0 {
                "alice@partner.example.test".to_owned()
            } else {
                format!("sender{idx}@company{}.example.test", idx % 25)
            };
            tx.execute(
                "INSERT INTO contact_aggregations (address, sender_name_key, sender_name, custom_name, created_at)
                 VALUES (?1, '', NULL, ?2, ?3)",
                params![addr, format!("Aggregated Contact {idx}"), now_ts],
            )
            .unwrap();
        }

        // Address book contacts (50)
        for idx in 0..50 {
            let cid = Uuid::new_v4().to_string();
            let (name, email) = if idx == 0 {
                (
                    "Alice Chen".to_owned(),
                    "alice@partner.example.test".to_owned(),
                )
            } else {
                (
                    format!("Partner {idx}"),
                    format!("partner{idx}@vendor.example.test"),
                )
            };
            tx.execute(
                "INSERT INTO contacts (id, book_id, uid, display_name, source, created_at, updated_at)
                 VALUES (?1, 'local-default', ?2, ?3, 'manual', ?4, ?4)",
                params![cid, format!("uid-{idx}"), name, now_ts],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO contact_emails (contact_id, book_id, address, label, is_primary, position)
                 VALUES (?1, 'local-default', ?2, 'work', 1, 0)",
                params![cid, email],
            )
            .unwrap();
        }

        // Drafts (20, with 200KB HTML bodies to surface draft_list overhead)
        let big_html = format!("<p>{}</p>", "Draft body paragraph ".repeat(10_000));
        for idx in 0..20 {
            let did = Uuid::new_v4().to_string();
            let mut_id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO drafts (
                    id, account_id, kind, client_mutation_id, create_canonical,
                    to_addresses, cc_addresses, bcc_addresses,
                    subject, body_text, body_html, revision, created_at, updated_at
                ) VALUES (?1, ?2, 'new', ?3, ?4, '[]', '[]', '[]', ?5, 'Short draft text', ?6, 1, ?7, ?7)",
                params![
                    did,
                    acct1.id,
                    mut_id,
                    format!("canon-draft-{idx}"),
                    format!("Draft #{idx}"),
                    big_html,
                    now_ts
                ],
            )
            .unwrap();
        }

        // Outbox (30 rows: 28 reconciled, 2 accepted + unreconciled)
        for idx in 0..30 {
            let oid = Uuid::new_v4().to_string();
            let mid = Uuid::new_v4().to_string();
            let unreconciled = idx < 2;
            let msg_hdr = if unreconciled {
                format!("<unreconciled-{idx}@mail.example.test>")
            } else {
                format!("<reconciled-{idx}@mail.example.test>")
            };
            let server_copy: Option<&str> = if unreconciled {
                None
            } else {
                Some("00000000-0000-4000-8000-000000000001")
            };
            tx.execute(
                "INSERT INTO outbox (
                    id, account_id, client_mutation_id, queue_canonical, message_id,
                    envelope, subject, recipients_preview, recipient_count, state,
                    not_before, first_queued_at, accepted_at, server_copy_message_id,
                    copy_status, conversation_id, created_at, updated_at
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5,
                    '{\"from\":\"me@work.example.test\",\"recipients\":[\"alice@partner.example.test\"]}',
                    'Sent copy test', '[\"alice@partner.example.test\"]', 1, 'accepted',
                    ?6, ?6, ?6, ?7, 'notNeeded', 'conv-inbox-0001', ?6, ?6
                )",
                params![
                    oid,
                    acct1.id,
                    mid,
                    format!("canon-{idx}"),
                    msg_hdr,
                    now_ts,
                    server_copy
                ],
            )
            .unwrap();
        }

        tx.execute(
            "UPDATE search_index_state SET backfill_done = 1, local_done = 1 WHERE id = 1",
            [],
        )
        .unwrap();
        tx.execute(
            "UPDATE threading_state SET rebuild_done = 1, generation = ?1 WHERE id = 1",
            [crate::storage::conversations::THREADING_VERSION],
        )
        .unwrap();
        tx.execute(
            "UPDATE category_backfill_state SET done = 1, version = ?1 WHERE id = 1",
            [crate::storage::category_backfill::VERSION],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO folder_preferences (folder_id, keep_offline, updated_at)
             VALUES (?1, 1, ?2)
             ON CONFLICT(folder_id) DO UPDATE SET keep_offline = 1, updated_at = excluded.updated_at",
            params![&acct1_older_15k, now_ts],
        )
        .unwrap();
    }
    tx.commit().expect("commit 60k seed");
    SeededIds {
        acct1,
        acct2,
        acct1_inbox,
        acct1_newer_15k,
        acct1_older_15k,
        acct1_sent,
        acct1_archive,
        acct2_inbox,
        sample_inbox_msg_id,
        sample_older_msg_id,
        sample_tag_id,
    }
}

pub fn run_storage_perf_suite(handle: &Handle) -> Vec<PerfRow> {
    let dir = TempBenchDir::new();
    let core = MailxCore::open(
        dir.path(),
        Arc::new(MemSecrets::default()),
        handle.clone(),
        Arc::new(NoopEvents),
    )
    .expect("open core");

    let seed_t0 = Instant::now();
    let ids = seed_database(&core);
    let seed_ms = seed_t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "Seeded 60,200 messages + FTS5 + bodies + metadata on disk at {} in {:.1} ms",
        dir.path().display(),
        seed_ms
    );

    let mut rows = Vec::new();

    // 1. 106-msg Inbox (Conversation + Focused) on 45k account
    rows.push(measure("1. 106-msg Inbox (Conv + Focused)", 5, || {
        let page = core
            .list_emails(&EmailListQuery {
                account_ids: Some(vec![ids.acct1.id.clone()]),
                folder_id: Some(ids.acct1_inbox.clone()),
                focused_inbox: Some(true),
                group_conversations: true,
                limit: Some(50),
                ..Default::default()
            })
            .expect("list acct1 inbox");
        let n = page.items.len();
        (n, format!("items={n}"))
    }));

    // 2. 15k Newer Folder (Conversation)
    rows.push(measure("2. 15k Newer Folder (Conv)", 5, || {
        let page = core
            .list_emails(&EmailListQuery {
                account_ids: Some(vec![ids.acct1.id.clone()]),
                folder_id: Some(ids.acct1_newer_15k.clone()),
                group_conversations: true,
                limit: Some(50),
                ..Default::default()
            })
            .expect("list newer 15k");
        let n = page.items.len();
        (n, format!("items={n}"))
    }));

    // 3. 15k Older Archive Folder (Conversation — 16s user symptom)
    rows.push(measure("3. 15k Older Archive Folder (Conv)", 5, || {
        let page = core
            .list_emails(&EmailListQuery {
                account_ids: Some(vec![ids.acct1.id.clone()]),
                folder_id: Some(ids.acct1_older_15k.clone()),
                group_conversations: true,
                limit: Some(50),
                ..Default::default()
            })
            .expect("list older 15k");
        let n = page.items.len();
        (n, format!("items={n}"))
    }));

    // 4. 15k Focused Inbox (Account 2)
    rows.push(measure("4. 15k Focused Inbox (Account 2)", 5, || {
        let page = core
            .list_emails(&EmailListQuery {
                account_ids: Some(vec![ids.acct2.id.clone()]),
                folder_id: Some(ids.acct2_inbox.clone()),
                focused_inbox: Some(true),
                group_conversations: true,
                limit: Some(50),
                ..Default::default()
            })
            .expect("list acct2 focused inbox");
        let n = page.items.len();
        (n, format!("items={n}"))
    }));

    // 5a. mail_conversation
    rows.push(measure("5a. mail_conversation (thread load)", 10, || {
        let conv = core
            .mail_conversation(&ids.sample_older_msg_id)
            .expect("mail_conversation");
        let n = conv.messages.len();
        (n, format!("msgs={n}"))
    }));

    // 5b. body_prefetch_neighbors
    rows.push(measure("5b. body_prefetch_neighbors", 10, || {
        let svc = core.accounts().expect("lock");
        let neighbors = svc
            .bench_storage()
            .body_prefetch_neighbors(&ids.sample_older_msg_id)
            .expect("prefetch neighbors");
        let n = neighbors.len();
        (n, format!("neighbors={n}"))
    }));

    // 6a. Tag view
    rows.push(measure("6a. list_emails Tag view", 5, || {
        let page = core
            .list_emails(&EmailListQuery {
                tag_id: Some(ids.sample_tag_id.clone()),
                limit: Some(50),
                ..Default::default()
            })
            .expect("tag view");
        let n = page.items.len();
        assert_eq!(n, 50, "tag benchmark must measure a full page");
        (n, format!("items={n}"))
    }));

    // 6b. Contact drill-down (from_address)
    rows.push(measure("6b. list_emails Contact drill-down", 5, || {
        let page = core
            .list_emails(&EmailListQuery {
                from_address: Some("alice@partner.example.test".into()),
                limit: Some(50),
                ..Default::default()
            })
            .expect("from_address view");
        let n = page.items.len();
        (n, format!("items={n}"))
    }));

    // 6c. Contact view (correspondent_addresses)
    rows.push(measure("6c. list_emails Correspondent view", 5, || {
        let page = core
            .list_emails(&EmailListQuery {
                correspondent_addresses: vec!["alice@partner.example.test".into()],
                limit: Some(50),
                ..Default::default()
            })
            .expect("correspondent view");
        let n = page.items.len();
        (n, format!("items={n}"))
    }));

    // 6d. Short 2-char CJK search in folder
    rows.push(measure("6d. Short CJK search ('发票')", 5, || {
        let page = core
            .list_emails(&EmailListQuery {
                account_ids: Some(vec![ids.acct1.id.clone()]),
                folder_id: Some(ids.acct1_inbox.clone()),
                text: Some("发票".into()),
                limit: Some(50),
                ..Default::default()
            })
            .expect("cjk search");
        let n = page.items.len();
        (n, format!("items={n}"))
    }));

    // 7a. mail_folders_with_options(true)
    rows.push(measure(
        "7a. folder_counts (main_list_only=true)",
        5,
        || {
            let svc = core.accounts().expect("lock");
            let folders = svc
                .bench_storage()
                .mail_folders_with_options(&ids.acct1.id, true)
                .expect("folders true");
            let n = folders.len();
            (n, format!("folders={n}"))
        },
    ));

    // 7b. badge_inboxes(true)
    rows.push(measure("7b. badge_inboxes (badge_only)", 5, || {
        let svc = core.accounts().expect("lock");
        let folders = svc
            .bench_storage()
            .badge_inboxes(&ids.acct1.id, true)
            .expect("badge inboxes");
        let n = folders.len();
        (n, format!("inboxes={n}"))
    }));

    // 8a. mail_overview
    rows.push(measure("8a. mail_overview", 5, || {
        let ov = core
            .mail_overview(&MailOverviewQuery {
                since: Some("2026-12-20T00:00:00.000Z".into()),
                day_starts: None,
                account_ids: None,
            })
            .expect("mail_overview");
        (
            ov.starred_unread,
            format!("starred_unread={}", ov.starred_unread),
        )
    }));

    // 8b. list_mail_categories (category_inbox_counts)
    rows.push(measure("8b. list_mail_categories (counts)", 5, || {
        let cats = core
            .list_mail_categories(&crate::mail::ListMailCategoriesRequest::default())
            .expect("list_mail_categories");
        let n = cats.len();
        (n, format!("cats={n}"))
    }));

    // 9a. list_contact_aggregations
    rows.push(measure("9a. list_contact_aggregations", 5, || {
        let aggs = core
            .list_contact_aggregations()
            .expect("list_contact_aggregations");
        let n = aggs.len();
        (n, format!("aggs={n}"))
    }));

    // 9b. list_sender_rules
    rows.push(measure("9b. list_sender_rules", 5, || {
        let rules = core.list_sender_rules().expect("list_sender_rules");
        let n = rules.rules.len();
        (n, format!("rules={n}"))
    }));

    // 9c. contact_candidates
    rows.push(measure("9c. contact_candidates ('alice')", 5, || {
        let svc = core.accounts().expect("lock");
        let cand = svc
            .bench_storage()
            .contact_candidates(
                &CandidateFilter::Prefix {
                    text: "alice".into(),
                    pinyin: false,
                },
                None,
            )
            .expect("contact_candidates");
        let n = cand.len();
        (n, format!("matches={n}"))
    }));

    // 9d. email_context_snapshot
    rows.push(measure("9d. email_context_snapshot", 5, || {
        let snap = core
            .email_context_snapshot(&ids.sample_inbox_msg_id, None, None)
            .expect("email_context_snapshot");
        (
            snap.participants.len(),
            format!(
                "participants={}, co_recip={}",
                snap.participants.len(),
                snap.co_recipient_emails.len()
            ),
        )
    }));

    // 10a. reconcile_sent_copies (with 2 unreconciled accepted rows)
    rows.push(measure("10a. reconcile_sent_copies", 5, || {
        let svc = core.accounts().expect("lock");
        let matched = crate::storage::outbox::reconcile_sent_copies(
            &svc.bench_storage().db,
            &ids.acct1.id,
            None,
            "2026-12-26T08:00:00.000Z",
        )
        .expect("reconcile_sent_copies");
        (matched, format!("matched={matched}"))
    }));

    // 10b. offline_pending_candidates
    rows.push(measure("10b. offline_pending_candidates", 5, || {
        let svc = core.accounts().expect("lock");
        let spec = OfflineFolderSpec {
            folder_id: ids.acct1_older_15k.clone(),
            account_id: ids.acct1.id.clone(),
            role: FolderRole::Other,
            keep_offline: true,
            sync_paused: false,
            eligible_for_window: true,
            scope: OfflineFolderScope::Explicit,
        };
        let cands = svc
            .bench_storage()
            .offline_pending_candidates_scoped(&spec, 50)
            .expect("offline_pending_candidates");
        let n = cands.len();
        (n, format!("cands={n}"))
    }));

    // 10c. mark_scope_read (Folder: acct1_archive)
    rows.push(measure("10c. mark_scope_read (Folder)", 3, || {
        let mut svc = core.accounts().expect("lock");
        // Ensure a few unread rows exist for repeatable measurement
        svc.bench_db_mut()
            .execute(
                "UPDATE messages SET is_read = 0 WHERE folder_id = ?1 AND uid <= 100",
                [&ids.acct1_archive],
            )
            .unwrap();
        let (count, _, _) = svc
            .bench_storage_mut()
            .mark_scope_read(
                &MarkReadScope::Folder {
                    folder_id: ids.acct1_archive.clone(),
                },
                None,
            )
            .expect("mark_scope_read");
        (count, format!("marked={count}"))
    }));

    // 10d. Cold Storage::open_with (startup recover_bodies + sent reconciliation)
    drop(core);
    rows.push(measure("10d. Storage::open_with (startup)", 3, || {
        let storage = Storage::open_with(dir.path(), None, None, None).expect("reopen storage");
        drop(storage);
        (1usize, "reopened".into())
    }));

    let _ = ids.acct1_sent;
    rows
}
