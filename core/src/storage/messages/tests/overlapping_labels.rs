//! Virtual summary/mirror folder governance (`\All`, `\Flagged`, `\Important`)
//! and overlapping-label deduplication + local sibling state consistency.

use std::collections::HashSet;

use chrono::{Duration, Utc};

use super::*;
use crate::mail::{CreateMailTagRequest, MarkReadScope, SetEmailTagsRequest};
use crate::storage::search_index::refresh_message;

struct GmailFixture {
    f: Fixture,
    inbox: SyncTarget,
    work: SyncTarget,
    all_mail: SyncTarget,
    starred_mirror: SyncTarget,
    important_mirror: SyncTarget,
    sent: SyncTarget,
    trash: SyncTarget,
}

fn folder_with_attrs(
    remote: &str,
    parent: Option<&str>,
    name: &str,
    role: FolderRole,
    selectable: bool,
    attrs: &[&str],
    unseen: u32,
) -> FolderRecord {
    FolderRecord {
        remote_name: remote.into(),
        parent_remote_name: parent.map(str::to_owned),
        name: name.into(),
        delimiter: Some("/".into()),
        role,
        selectable,
        attributes: attrs.iter().map(|s| (*s).to_owned()).collect(),
        status: selectable.then_some(FolderStatus {
            messages: unseen,
            unseen,
            uid_next: Some(1),
            uid_validity: Some(10),
            highest_modseq: None,
        }),
    }
}

fn setup_gmail(host: &str) -> GmailFixture {
    let mut f = setup();
    f.db.execute(
        "UPDATE mail_connections SET host = ?1 WHERE account_id = ?2 AND protocol = 'imap'",
        params![host, f.account.id],
    )
    .unwrap();
    f.service
        .store_folders(
            &f.account.id,
            &f.account.mailbox_source_id,
            &[
                folder_with_attrs("INBOX", None, "INBOX", FolderRole::Inbox, true, &[], 5),
                folder_with_attrs("Work", None, "Work", FolderRole::Other, true, &[], 5),
                folder_with_attrs(
                    "[Gmail]",
                    None,
                    "[Gmail]",
                    FolderRole::Other,
                    false,
                    &["\\Noselect"],
                    0,
                ),
                folder_with_attrs(
                    "[Gmail]/All Mail",
                    Some("[Gmail]"),
                    "All Mail",
                    FolderRole::Other,
                    true,
                    &["\\All"],
                    5,
                ),
                folder_with_attrs(
                    "[Gmail]/Starred",
                    Some("[Gmail]"),
                    "Starred",
                    FolderRole::Other,
                    true,
                    &["\\Flagged"],
                    5,
                ),
                folder_with_attrs(
                    "[Gmail]/Important",
                    Some("[Gmail]"),
                    "Important",
                    FolderRole::Other,
                    true,
                    &["\\Important"],
                    5,
                ),
                folder_with_attrs(
                    "[Gmail]/Sent Mail",
                    Some("[Gmail]"),
                    "Sent Mail",
                    FolderRole::Sent,
                    true,
                    &["\\Sent"],
                    0,
                ),
                folder_with_attrs(
                    "[Gmail]/Trash",
                    Some("[Gmail]"),
                    "Trash",
                    FolderRole::Trash,
                    true,
                    &["\\Trash"],
                    0,
                ),
            ],
        )
        .unwrap();

    let folders = f.service.mail_folders(&f.account.id).unwrap();
    let target_for = |name: &str| {
        let id = folders
            .iter()
            .find(|folder| folder.name == name)
            .unwrap()
            .id
            .clone();
        SyncTarget {
            account_id: f.account.id.clone(),
            mailbox_source_id: f.account.mailbox_source_id.clone(),
            folder_id: id,
            uid_validity: 10,
        }
    };
    let inbox = target_for("INBOX");
    let work = target_for("Work");
    let all_mail = target_for("All Mail");
    let starred_mirror = target_for("Starred");
    let important_mirror = target_for("Important");
    let sent = target_for("Sent Mail");
    let trash = target_for("Trash");

    // Initialize sync cursors for all normally polled folders (deliberately
    // leaving Starred and Important without cursors to mirror real polling).
    for target in [&inbox, &work, &all_mail, &sent, &trash] {
        f.service
            .ensure_generation(target, "2026-09-18")
            .unwrap()
            .unwrap();
        f.service.finish_backfill(target, false).unwrap().unwrap();
    }
    f.target = inbox.clone();

    GmailFixture {
        f,
        inbox,
        work,
        all_mail,
        starred_mirror,
        important_mirror,
        sent,
        trash,
    }
}

fn put_in(f: &mut Fixture, target: &SyncTarget, records: &[MessageRecord]) {
    assert!(
        f.service
            .store_message_batch(
                target,
                records,
                records.iter().map(|r| r.uid).max().unwrap_or(0)
            )
            .unwrap()
            .is_some()
    );
}

fn id_in(f: &Fixture, folder_id: &str, uid: u32) -> String {
    f.db.query_row(
        "SELECT id FROM messages WHERE folder_id = ?1 AND uid = ?2 AND remote_state = 'present'",
        params![folder_id, uid],
        |row| row.get(0),
    )
    .unwrap()
}

fn listed_ids(f: &Fixture, query: &EmailListQuery) -> Vec<String> {
    f.service
        .list_emails(query)
        .unwrap()
        .items
        .into_iter()
        .map(|item| item.id)
        .collect()
}

fn selected_ids(f: &Fixture, query: &EmailListQuery) -> Vec<String> {
    f.service
        .select_emails(query)
        .unwrap()
        .items
        .into_iter()
        .map(|item| item.id)
        .collect()
}

#[test]
fn virtual_mirror_folders_skip_background_polling_sync_on_demand_and_do_not_block_coverage() {
    let g = setup_gmail("imap.gmail.com");

    // Automatic background polling includes INBOX, Work, All Mail, Sent, Trash,
    // and excludes pure mirror views (\Flagged, \Important).
    let auto_folders: HashSet<String> =
        g.f.service
            .sync_folders(&g.f.account.id, &g.f.account.mailbox_source_id)
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
    assert!(auto_folders.contains(&g.inbox.folder_id));
    assert!(auto_folders.contains(&g.work.folder_id));
    assert!(auto_folders.contains(&g.all_mail.folder_id));
    assert!(auto_folders.contains(&g.sent.folder_id));
    assert!(!auto_folders.contains(&g.starred_mirror.folder_id));
    assert!(!auto_folders.contains(&g.important_mirror.folder_id));

    // Requesting a virtual mirror folder explicitly includes it for that round.
    let requested = HashSet::from([g.starred_mirror.folder_id.clone()]);
    let on_demand: HashSet<String> = g
        .f
        .service
        .sync_folders_with_requested(&g.f.account.id, &g.f.account.mailbox_source_id, &requested)
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert!(on_demand.contains(&g.starred_mirror.folder_id));
    assert!(!on_demand.contains(&g.important_mirror.folder_id));

    // On-demand detection only matches \Flagged / \Starred / \Important.
    assert_eq!(
        g.f.service
            .on_demand_mirror_folder_account(&g.starred_mirror.folder_id)
            .unwrap()
            .as_deref(),
        Some(g.f.account.id.as_str())
    );
    assert_eq!(
        g.f.service
            .on_demand_mirror_folder_account(&g.important_mirror.folder_id)
            .unwrap()
            .as_deref(),
        Some(g.f.account.id.as_str())
    );
    assert_eq!(
        g.f.service
            .on_demand_mirror_folder_account(&g.all_mail.folder_id)
            .unwrap(),
        None
    );
    assert_eq!(
        g.f.service
            .on_demand_mirror_folder_account(&g.inbox.folder_id)
            .unwrap(),
        None
    );

    // Cross-folder queries report headers_complete = true even though Starred
    // and Important mirrors have no folder_sync_cursors.
    let starred_page =
        g.f.service
            .list_emails(&EmailListQuery {
                starred: Some(true),
                exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
                archive: Some(ArchiveScope::Include),
                snooze: Some(SnoozeScope::Include),
                ..Default::default()
            })
            .unwrap();
    assert!(starred_page.coverage.headers_complete);

    // Direct folder view of an unsynced mirror reports headers_complete = false.
    let mirror_page =
        g.f.service
            .list_emails(&EmailListQuery {
                folder_id: Some(g.starred_mirror.folder_id.clone()),
                ..Default::default()
            })
            .unwrap();
    assert!(!mirror_page.coverage.headers_complete);

    // Conversations do not report possibly_incomplete just because virtual
    // mirrors have no sync cursors.
    let mut msg = record(77);
    msg.in_reply_to = None;
    let mut reply = record(78);
    reply.in_reply_to = msg.message_id_header.clone();
    let mut g = g;
    put_in(&mut g.f, &g.inbox, &[msg, reply]);
    let root_id = id_in(&g.f, &g.inbox.folder_id, 77);
    assert!(
        !g.f.service
            .mail_conversation(&root_id)
            .unwrap()
            .possibly_incomplete
    );
}

#[test]
fn cross_folder_views_deduplicate_gmail_copies_with_priority_pagination_and_body_search() {
    let mut g = setup_gmail("IMAP.GOOGLEMAIL.COM");

    // Msg 1: present in INBOX, Work, All Mail, and Sent -> INBOX wins.
    let mut msg1 = record(1);
    msg1.is_flagged = true;
    msg1.received_at = "2026-10-19T12:00:00.000Z".into();
    msg1.subject = "Quarterly Launch".into();

    // Msg 2: archived from INBOX, present in Work and All Mail -> Work wins.
    let mut msg2 = record(2);
    msg2.is_flagged = true;
    msg2.received_at = "2026-10-19T11:00:00.000Z".into();
    msg2.subject = "Work Only".into();

    // Msg 3: archived with no custom label, present in All Mail and Sent -> All Mail wins.
    let mut msg3 = record(3);
    msg3.is_flagged = true;
    msg3.received_at = "2026-10-19T10:00:00.000Z".into();
    msg3.subject = "Archived Sent".into();

    // Msg 4: no Message-ID in both INBOX and Work -> never merged.
    let mut no_id = record(4);
    no_id.message_id_header = None;
    no_id.is_flagged = true;
    no_id.received_at = "2026-10-19T09:00:00.000Z".into();

    put_in(&mut g.f, &g.inbox, &[msg1.clone(), no_id.clone()]);
    put_in(&mut g.f, &g.work, &[msg1.clone(), msg2.clone(), no_id]);
    put_in(&mut g.f, &g.all_mail, &[msg1.clone(), msg2, msg3.clone()]);
    put_in(&mut g.f, &g.sent, &[msg1, msg3]);

    let inbox_1 = id_in(&g.f, &g.inbox.folder_id, 1);
    let work_1 = id_in(&g.f, &g.work.folder_id, 1);
    let work_2 = id_in(&g.f, &g.work.folder_id, 2);
    let all_3 = id_in(&g.f, &g.all_mail.folder_id, 3);
    let inbox_4 = id_in(&g.f, &g.inbox.folder_id, 4);
    let work_4 = id_in(&g.f, &g.work.folder_id, 4);

    // 1. Starred view + pagination + Select All parity.
    let mut starred_q = EmailListQuery {
        starred: Some(true),
        exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
        archive: Some(ArchiveScope::Include),
        snooze: Some(SnoozeScope::Include),
        ..Default::default()
    };
    let expected = [
        inbox_1.clone(),
        work_2.clone(),
        all_3.clone(),
        inbox_4.clone(),
        work_4.clone(),
    ];
    let got = listed_ids(&g.f, &starred_q);
    assert_eq!(got.len(), 5);
    assert_eq!(&got[..3], &expected[..3]);
    assert!(got.contains(&inbox_4) && got.contains(&work_4));
    assert_eq!(selected_ids(&g.f, &starred_q), got);

    starred_q.limit = Some(2);
    let mut paged = Vec::new();
    let mut cursor = None;
    loop {
        starred_q.cursor = cursor;
        let page = g.f.service.list_emails(&starred_q).unwrap();
        paged.extend(page.items.into_iter().map(|m| m.id));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(paged, got);

    // 2. Unread view deduplicates across INBOX, Work, and All Mail.
    let unread_q = EmailListQuery {
        unread: Some(true),
        exclude_folder_roles: vec![
            FolderRole::Junk,
            FolderRole::Trash,
            FolderRole::Drafts,
            FolderRole::Sent,
        ],
        archive: Some(ArchiveScope::Exclude),
        snooze: Some(SnoozeScope::Exclude),
        blocked: Some(BlockedScope::Exclude),
        ..Default::default()
    };
    let unread_got = listed_ids(&g.f, &unread_q);
    assert_eq!(unread_got, got);
    assert_eq!(selected_ids(&g.f, &unread_q), got);

    // 3. Contact view deduplicates.
    let contact_q = EmailListQuery {
        from_address: Some("sender@example.test".into()),
        exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
        archive: Some(ArchiveScope::Include),
        snooze: Some(SnoozeScope::Include),
        ..Default::default()
    };
    assert_eq!(listed_ids(&g.f, &contact_q), got);

    // 4. Local tag view deduplicates (and tag counts match 1:1).
    let tag =
        g.f.service
            .create_mail_tag(&CreateMailTagRequest {
                name: "Important".into(),
                color: "#2563eb".into(),
            })
            .unwrap();
    g.f.service
        .set_email_tags(
            &SetEmailTagsRequest {
                email_ids: vec![inbox_1.clone()],
                add_tag_ids: vec![tag.id.clone()],
                remove_tag_ids: vec![],
            },
            false,
        )
        .unwrap();
    let tag_q = EmailListQuery {
        tag_id: Some(tag.id.clone()),
        exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
        archive: Some(ArchiveScope::Include),
        snooze: Some(SnoozeScope::Include),
        ..Default::default()
    };
    assert_eq!(listed_ids(&g.f, &tag_q), vec![inbox_1.clone()]);
    let tags = g.f.service.list_mail_tags().unwrap();
    let listed_tag = tags.iter().find(|t| t.id == tag.id).unwrap();
    assert_eq!((listed_tag.total_count, listed_tag.unread_count), (1, 1));

    // 5. Text search: header hit picks INBOX; body-only hit on Work copy still finds Work copy!
    let header_search = EmailListQuery {
        text: Some("Quarterly".into()),
        exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
        archive: Some(ArchiveScope::Include),
        snooze: Some(SnoozeScope::Include),
        ..Default::default()
    };
    assert_eq!(listed_ids(&g.f, &header_search), vec![inbox_1.clone()]);

    g.f.db
        .execute(
            "INSERT OR REPLACE INTO message_bodies(message_id, raw_sha256, raw_size, plain_text,
             sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
             VALUES (?1, ?2, 32, 'UniqueTokenXYZ inside body only', 1, '[]', 0, 0, '2026-10-19')",
            params![work_1, "b".repeat(64)],
        )
        .unwrap();
    g.f.db
        .execute(
            "UPDATE messages SET body_state = 'ready' WHERE id = ?1",
            [&work_1],
        )
        .unwrap();
    refresh_message(&g.f.db, &work_1).unwrap();
    let body_search = EmailListQuery {
        text: Some("UniqueTokenXYZ".into()),
        exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
        archive: Some(ArchiveScope::Include),
        snooze: Some(SnoozeScope::Include),
        ..Default::default()
    };
    let body_page = g.f.service.list_emails(&body_search).unwrap();
    assert_eq!(body_page.items.len(), 1);
    assert_eq!(body_page.items[0].id, work_1);
    assert!(body_page.items[0].match_snippet.is_some());

    // 6. Direct single-folder and single-role views do NOT hide copies in that folder.
    let work_only = listed_ids(
        &g.f,
        &EmailListQuery {
            folder_id: Some(g.work.folder_id.clone()),
            ..Default::default()
        },
    );
    assert_eq!(work_only.len(), 3);
    assert!(work_only.contains(&work_1));
    let sent_only = listed_ids(
        &g.f,
        &EmailListQuery {
            folder_role: Some(FolderRole::Sent),
            ..Default::default()
        },
    );
    assert_eq!(sent_only.len(), 2);
}

#[test]
fn standard_imap_same_folder_uids_and_cross_account_copies_are_never_merged() {
    let mut f = setup();
    let mut m1 = record(1);
    m1.is_flagged = true;
    let mut m1_dup_uid = m1.clone();
    m1_dup_uid.uid = 2;
    put(&mut f, &[m1.clone(), m1_dup_uid]);
    let sent_id = f
        .service
        .mail_folders(&f.account.id)
        .unwrap()
        .into_iter()
        .find(|folder| folder.role == FolderRole::Sent)
        .unwrap()
        .id;
    let sent_target = SyncTarget {
        account_id: f.account.id.clone(),
        mailbox_source_id: f.account.mailbox_source_id.clone(),
        folder_id: sent_id,
        uid_validity: 10,
    };
    f.service
        .ensure_generation(&sent_target, "2026-09-18")
        .unwrap()
        .unwrap();
    put_in(&mut f, &sent_target, std::slice::from_ref(&m1));

    let starred_q = EmailListQuery {
        starred: Some(true),
        ..Default::default()
    };
    // Standard IMAP: all 3 rows remain independent.
    assert_eq!(listed_ids(&f, &starred_q).len(), 3);

    // Switch account to Gmail + add a second Gmail account with same Message-ID.
    let (other_acc, other_inbox) = add_account(&mut f.service);
    f.service
        .ensure_generation(&other_inbox, "2026-09-18")
        .unwrap()
        .unwrap();
    put_in(&mut f, &other_inbox, std::slice::from_ref(&m1));
    f.db.execute(
        "UPDATE mail_connections SET host = 'imap.gmail.com' WHERE protocol = 'imap'",
        [],
    )
    .unwrap();

    // First account collapses Sent copy, keeping both distinct UIDs in INBOX;
    // second account's copy stays separate -> total 3 rows.
    let items = f.service.list_emails(&starred_q).unwrap().items;
    assert_eq!(items.len(), 3);
    assert_eq!(
        items
            .iter()
            .filter(|m| m.account_id == other_acc.id)
            .count(),
        1
    );
}

#[test]
fn unstar_read_archive_snooze_and_delete_never_whack_a_mole_sibling_copies() {
    let mut g = setup_gmail("imap.gmail.com");

    let mut msg = record(1);
    msg.is_flagged = true;
    msg.is_read = false;
    put_in(&mut g.f, &g.inbox, std::slice::from_ref(&msg));
    put_in(&mut g.f, &g.work, std::slice::from_ref(&msg));
    put_in(&mut g.f, &g.all_mail, std::slice::from_ref(&msg));

    let inbox_id = id_in(&g.f, &g.inbox.folder_id, 1);
    let work_id = id_in(&g.f, &g.work.folder_id, 1);
    let all_id = id_in(&g.f, &g.all_mail.folder_id, 1);

    let starred_q = EmailListQuery {
        starred: Some(true),
        exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
        archive: Some(ArchiveScope::Include),
        snooze: Some(SnoozeScope::Include),
        ..Default::default()
    };
    let unread_q = EmailListQuery {
        unread: Some(true),
        exclude_folder_roles: vec![
            FolderRole::Junk,
            FolderRole::Trash,
            FolderRole::Drafts,
            FolderRole::Sent,
        ],
        archive: Some(ArchiveScope::Exclude),
        snooze: Some(SnoozeScope::Exclude),
        blocked: Some(BlockedScope::Exclude),
        ..Default::default()
    };

    // 1. Single unstar clears Starred in one click and queues only ONE server writeback.
    assert_eq!(listed_ids(&g.f, &starred_q), vec![inbox_id.clone()]);
    g.f.service
        .set_messages_flags(std::slice::from_ref(&inbox_id), None, Some(false))
        .unwrap();
    assert!(listed_ids(&g.f, &starred_q).is_empty());
    assert_eq!(count(&g.f.db, "flag_changes"), 1);
    assert!(!g.f.service.get_email(&work_id).unwrap().summary.is_starred);
    assert!(!g.f.service.get_email(&all_id).unwrap().summary.is_starred);

    // Pre-writeback server flags from Work must NOT revert Work while INBOX's
    // flag writeback is still pending.
    g.f.service
        .apply_flags(&g.work, &[(1, vec!["\\Flagged".into()])])
        .unwrap();
    assert!(!g.f.service.get_email(&work_id).unwrap().summary.is_starred);

    // 2. Marking read updates siblings & folder unread counts, works with keepIds,
    // and removes cleanly once keepIds clears.
    assert_eq!(listed_ids(&g.f, &unread_q), vec![inbox_id.clone()]);
    let unread_before = |folder_id: &str| -> u32 {
        g.f.db
            .query_row(
                "SELECT unread_count FROM folders WHERE id = ?1",
                [folder_id],
                |r| r.get(0),
            )
            .unwrap()
    };
    let work_unread_before = unread_before(&g.work.folder_id);
    g.f.service
        .set_messages_flags(std::slice::from_ref(&inbox_id), Some(true), None)
        .unwrap();
    assert!(g.f.service.get_email(&work_id).unwrap().summary.is_read);
    assert_eq!(unread_before(&g.work.folder_id), work_unread_before - 1);
    let kept_q = EmailListQuery {
        keep_ids: vec![inbox_id.clone()],
        ..unread_q.clone()
    };
    assert_eq!(listed_ids(&g.f, &kept_q), vec![inbox_id.clone()]);
    assert!(listed_ids(&g.f, &unread_q).is_empty());

    // Mark unread & starred again for archive / delete checks.
    // Toggling via Work then flipping back via INBOX before writeback completes
    // supersedes Work's pending flag_changes row instead of leaving conflicting
    // writebacks in the queue.
    g.f.service
        .set_messages_flags(std::slice::from_ref(&work_id), Some(false), Some(true))
        .unwrap();
    g.f.service
        .set_messages_flags(std::slice::from_ref(&inbox_id), Some(true), None)
        .unwrap();
    assert!(g.f.service.get_email(&work_id).unwrap().summary.is_read);
    let pending_seen: u32 =
        g.f.db
            .query_row(
                "SELECT COUNT(*) FROM flag_changes WHERE flag = 'seen'",
                [],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(pending_seen, 1);
    g.f.service
        .set_messages_flags(std::slice::from_ref(&inbox_id), Some(false), None)
        .unwrap();
    assert!(!g.f.service.get_email(&work_id).unwrap().summary.is_read);
    assert_eq!(unread_before(&g.work.folder_id), work_unread_before);
    assert_eq!(listed_ids(&g.f, &unread_q), vec![inbox_id.clone()]);

    // 3. Local archive hides the message in ArchiveScope::Exclude queries without
    // leaking Work or All Mail copies.
    g.f.service
        .archive_messages(std::slice::from_ref(&inbox_id))
        .unwrap();
    let excl_archive_starred = EmailListQuery {
        starred: Some(true),
        archive: Some(ArchiveScope::Exclude),
        exclude_folder_roles: vec![FolderRole::Junk, FolderRole::Trash],
        ..Default::default()
    };
    assert!(listed_ids(&g.f, &excl_archive_starred).is_empty());
    g.f.service
        .unarchive_messages(std::slice::from_ref(&inbox_id))
        .unwrap();
    assert_eq!(
        listed_ids(&g.f, &excl_archive_starred),
        vec![inbox_id.clone()]
    );

    // 4. Delete hides all label copies during undo window, undo restores, and
    // finish_deletions tombstones non-Trash siblings so nothing resurfaces.
    let now = Utc::now();
    let scheduled =
        g.f.service
            .schedule_deletion_with(
                std::slice::from_ref(&inbox_id),
                false,
                false,
                now,
                Duration::seconds(5),
            )
            .unwrap();
    assert!(listed_ids(&g.f, &starred_q).is_empty());
    assert!(selected_ids(&g.f, &starred_q).is_empty());

    // Undo brings the canonical INBOX copy back.
    g.f.service.cancel_deletion(&scheduled.batch_id).unwrap();
    assert_eq!(listed_ids(&g.f, &starred_q), vec![inbox_id.clone()]);

    // Complete deletion tombstones INBOX + Work + All Mail siblings (while
    // keeping any copy already present in Trash).
    let mut trash_copy = msg.clone();
    trash_copy.uid = 99;
    put_in(&mut g.f, &g.trash, &[trash_copy]);
    let trash_id = id_in(&g.f, &g.trash.folder_id, 99);

    g.f.service
        .schedule_deletion_with(
            std::slice::from_ref(&inbox_id),
            false,
            false,
            now,
            Duration::seconds(5),
        )
        .unwrap();
    g.f.service
        .finish_deletions(std::slice::from_ref(&inbox_id))
        .unwrap();
    assert!(listed_ids(&g.f, &starred_q).is_empty());
    assert_eq!(
        g.f.service.get_email(&work_id).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        g.f.service.get_email(&all_id).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(g.f.service.get_email(&trash_id).is_ok());
}

#[test]
fn mark_scope_read_account_skips_virtual_summary_folders() {
    let mut g = setup_gmail("imap.gmail.com");
    let mut all_only = record(10);
    all_only.is_read = false;
    put_in(&mut g.f, &g.all_mail, &[all_only]);
    let all_only_id = id_in(&g.f, &g.all_mail.folder_id, 10);

    let (changed, _, _) =
        g.f.service
            .mark_scope_read(
                &MarkReadScope::Account {
                    account_id: g.f.account.id.clone(),
                },
                None,
            )
            .unwrap();
    assert_eq!(changed, 0);
    assert!(!g.f.service.get_email(&all_only_id).unwrap().summary.is_read);

    // Direct MarkReadScope::Folder on All Mail itself still works.
    let (direct_changed, _, _) =
        g.f.service
            .mark_scope_read(
                &MarkReadScope::Folder {
                    folder_id: g.all_mail.folder_id.clone(),
                },
                None,
            )
            .unwrap();
    assert_eq!(direct_changed, 1);
    assert!(g.f.service.get_email(&all_only_id).unwrap().summary.is_read);
}
