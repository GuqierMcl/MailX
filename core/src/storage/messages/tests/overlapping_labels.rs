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

fn gmail_folders() -> Vec<FolderRecord> {
    vec![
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
    ]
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
            &gmail_folders(),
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
                undo_version: None,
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
    msg.provider_identity = Some(crate::mail::compatibility::ProviderIdentity::Gmail(42));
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

#[test]
fn provider_evidence_survives_missing_values_and_quarantines_conflicts() {
    use crate::mail::compatibility::ProviderIdentity::{EmailId, Gmail};
    let mut g = setup_gmail("imap.gmail.com");
    let mut row = record(42);
    let read = |f: &Fixture| {
        f.db.query_row(
            "SELECT kind,value,conflicted FROM message_provider_identities",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            },
        )
        .unwrap()
    };
    for (identity, kind, text, conflict) in [
        (Some(EmailId("aBc".into())), "imap_emailid", "aBc", false),
        (
            Some(Gmail(u64::MAX)),
            "gmail_message_id",
            "18446744073709551615",
            false,
        ),
        (None, "gmail_message_id", "18446744073709551615", false),
        (
            Some(EmailId("other".into())),
            "gmail_message_id",
            "18446744073709551615",
            false,
        ),
        (
            Some(Gmail(1)),
            "gmail_message_id",
            "18446744073709551615",
            true,
        ),
        (
            Some(Gmail(u64::MAX)),
            "gmail_message_id",
            "18446744073709551615",
            true,
        ),
    ] {
        row.provider_identity = identity;
        put_in(&mut g.f, &g.inbox, std::slice::from_ref(&row));
        assert_eq!(read(&g.f), (kind.into(), text.into(), conflict));
    }
    g.f.db
        .execute("DELETE FROM messages WHERE uid=42", [])
        .unwrap();
    assert_eq!(count(&g.f.db, "message_provider_identities"), 0);
}

#[test]
fn provider_repair_is_bounded_and_rechecks_source_revision_generation_and_position() {
    use crate::mail::compatibility::{IdentityCapability::EmailId, ProviderIdentity};
    let mut f = setup();
    put(&mut f, &(1..=40).map(record).collect::<Vec<_>>());
    let target = &f.target;
    let revision = f.account.revision;
    let store = f.service.storage_mut();
    let page = store.identity_page(target, i64::MAX, EmailId).unwrap();
    assert_eq!(page.positions.len(), 32);
    assert_eq!(
        store
            .identity_page(target, page.before, EmailId)
            .unwrap()
            .positions
            .len(),
        8
    );
    let id = &page.positions[&40].0;
    let priority = store
        .priority_identities(
            &target.account_id,
            &target.mailbox_source_id,
            revision,
            &[id],
            EmailId,
        )
        .unwrap();
    assert_eq!(priority[0].positions.len(), 1);
    let values = [
        (40, ProviderIdentity::EmailId("AbC".into())),
        (39, ProviderIdentity::EmailId("abc".into())),
    ];
    for stale in [
        SyncTarget {
            uid_validity: 11,
            ..target.clone()
        },
        SyncTarget {
            mailbox_source_id: "changed".into(),
            ..target.clone()
        },
    ] {
        assert!(
            !store
                .save_provider_ids(&stale, revision, &page.positions, &values)
                .unwrap()
        );
    }
    assert!(
        !store
            .save_provider_ids(target, revision + 1, &page.positions, &values)
            .unwrap()
    );
    f.db.execute(
        "INSERT INTO message_versions(message_id,position_version) SELECT id,1 FROM messages WHERE uid=39 ON CONFLICT(message_id) DO UPDATE SET position_version=position_version+1",
        [],
    )
    .unwrap();
    assert!(
        store
            .save_provider_ids(target, revision, &page.positions, &values)
            .unwrap()
    );
    assert!(
        !store
            .save_provider_ids(target, revision, &page.positions, &values)
            .unwrap()
    );
    assert_eq!(count(&f.db, "message_provider_identities"), 1);
    assert!(
        store
            .priority_identities(
                &target.account_id,
                &target.mailbox_source_id,
                revision,
                &[id],
                EmailId
            )
            .unwrap()
            .is_empty()
    );
    assert_eq!(count(&f.db, "messages"), 40);
}

#[test]
fn other_backends_do_not_accept_imap_evidence() {
    use crate::accounts::backend::MailBackend;
    for backend in [MailBackend::Pop3, MailBackend::Graph, MailBackend::Ews] {
        let mut f = setup();
        f.service
            .storage_mut()
            .set_test_backend(&f.account.id, backend);
        let mut row = record(1);
        row.provider_identity = Some(crate::mail::compatibility::ProviderIdentity::Gmail(9));
        put(&mut f, &[row]);
        assert_eq!(count(&f.db, "message_provider_identities"), 0);
    }
}

fn four_positions(host: &str, gmail: bool) -> (GmailFixture, [String; 4]) {
    use crate::mail::compatibility::ProviderIdentity::{EmailId, Gmail};
    let mut g = setup_gmail(host);
    for (target, uid, object) in [
        (&g.inbox, 105, 900001),
        (&g.work, 328, 900001),
        (&g.all_mail, 891, 900001),
        (&g.work, 329, 900002),
    ] {
        let mut row = record(1);
        row.uid = uid;
        row.subject = "Contract".into();
        row.provider_identity = Some(if gmail {
            Gmail(object)
        } else {
            EmailId(format!("case_{object}"))
        });
        put_in(&mut g.f, target, &[row]);
    }
    let ids = [
        id_in(&g.f, &g.inbox.folder_id, 105),
        id_in(&g.f, &g.work.folder_id, 328),
        id_in(&g.f, &g.all_mail.folder_id, 891),
        id_in(&g.f, &g.work.folder_id, 329),
    ];
    (g, ids)
}

#[test]
fn provider_targets_keep_delivery_object_and_content_separate() {
    use crate::storage::message_identity::{positions, resolve_message_targets};
    for (host, gmail) in [
        ("imap.gmail.com", true),
        ("imap.mail.yahoo.com", false),
        ("imap.aol.com", false),
        ("imap.example.test", false),
    ] {
        let (g, ids) = four_positions(host, gmail);
        let scope = &g.inbox;
        let rows = positions(
            &g.f.db,
            &scope.account_id,
            &scope.mailbox_source_id,
            &ids.each_ref().map(String::as_str),
            false,
        )
        .unwrap();
        assert_eq!(rows.len(), 4);
        let targets = resolve_message_targets(&g.f.db, &rows[&ids[1]]).unwrap();
        assert_eq!(targets.local.len(), if gmail { 3 } else { 1 });
        assert_eq!(targets.remote.as_ref(), Some(&ids[1]));
        assert!(!targets.local.contains(&ids[3]));
        assert_eq!(targets.content.len(), 2);
        assert!(
            targets
                .content
                .iter()
                .all(|p| p.id == ids[0] || p.id == ids[2])
        );
        assert!(
            positions(&g.f.db, &scope.account_id, "old", &[&ids[1]], false)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn four_position_flags_preserve_selection_across_replay_and_late_ack() {
    let (mut g, [a, b, c, d]) = four_positions("imap.gmail.com", true);
    let s = &mut g.f.service;
    let stars =
        |s: &AccountService| [&a, &b, &c, &d].map(|id| s.get_email(id).unwrap().summary.is_starred);
    let acc = &g.inbox.account_id;
    assert_eq!(stars(s), [false; 4]);
    s.set_messages_flags(std::slice::from_ref(&b), None, Some(true))
        .unwrap();
    assert_eq!(stars(s), [true, true, true, false]);
    let first = s.pending_flag_changes(acc, 10).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].message_id, b);
    s.apply_flags(&g.inbox, &[(105, vec![])]).unwrap();
    let mut header = record(1);
    header.uid = 891;
    s.store_message_batch(&g.all_mail, &[header], 891).unwrap();
    assert_eq!(stars(s), [true, true, true, false]);
    let result = s
        .set_messages_flags(&[a.clone(), b.clone()], None, Some(false))
        .unwrap();
    assert_eq!(result.results.len(), 2);
    assert_eq!(stars(s), [false; 4]);
    assert!(!s.flag_change_current(&first[0]).unwrap());
    assert_eq!(s.finish_flag_changes(&first).unwrap(), 0);
    let second = s.pending_flag_changes(acc, 10).unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].message_id, a);
    assert!(second[0].operation_version > first[0].operation_version);
    assert!(!second[0].wanted);
}

fn fill_numbers(g: &mut GmailFixture) {
    use crate::mail::compatibility::{IdentityCapability, ProviderIdentity};
    for target in [&g.inbox, &g.work, &g.all_mail] {
        let store = g.f.service.storage_mut();
        let page = store
            .identity_page(target, i64::MAX, IdentityCapability::Gmail)
            .unwrap();
        let values = page
            .positions
            .keys()
            .map(|uid| {
                (
                    *uid,
                    ProviderIdentity::Gmail(if *uid == 329 { 900002 } else { 900001 }),
                )
            })
            .collect::<Vec<_>>();
        if !values.is_empty() {
            assert!(
                store
                    .save_provider_ids(target, g.f.account.revision, &page.positions, &values)
                    .unwrap()
            );
        }
    }
}

#[test]
fn late_numbers_keep_the_newer_selection_through_restart() {
    let (mut g, [a, b, c, d]) = four_positions("imap.gmail.com", true);
    g.f.db
        .execute("DELETE FROM message_provider_identities", [])
        .unwrap();
    let s = &mut g.f.service;
    for (id, wanted) in [(&a, true), (&b, true), (&b, false)] {
        s.set_messages_flags(std::slice::from_ref(id), None, Some(wanted))
            .unwrap();
    }
    let early = s.pending_flag_changes(&g.inbox.account_id, 10).unwrap();
    assert_eq!(early.len(), 2);
    assert!(s.get_email(&a).unwrap().summary.is_starred);
    fill_numbers(&mut g);
    drop(g.f.service);
    g.f.service = AccountService::open(g.f.directory.path(), g.f.secrets.clone()).unwrap();
    let s = &mut g.f.service;
    let acc = &g.inbox.account_id;
    let pending = s.pending_flag_changes(acc, 10).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].message_id, b);
    assert!(!pending[0].wanted);
    assert!(
        !s.flag_change_current(early.iter().find(|v| v.message_id == a).unwrap())
            .unwrap()
    );
    s.apply_flags(
        &g.work,
        &[
            (328, vec!["\\Flagged".into()]),
            (329, vec!["\\Flagged".into()]),
        ],
    )
    .unwrap();
    s.apply_flags(&g.inbox, &[(105, vec!["\\Flagged".into()])])
        .unwrap();
    for id in [&a, &b, &c] {
        assert!(!s.get_email(id).unwrap().summary.is_starred);
    }
    assert!(s.get_email(&d).unwrap().summary.is_starred);
    g.f.db
        .execute(
            "UPDATE messages SET remote_state='deleted' WHERE id=?1",
            [&b],
        )
        .unwrap();
    assert!(!s.flag_change_current(&pending[0]).unwrap());
    assert!(s.pending_flag_changes(acc, 10).unwrap().is_empty());
}

#[test]
fn reply_headers_are_only_threading_evidence_and_forwards_require_a_source() {
    use crate::storage::flag_changes::record_accepted_draft_response;
    let (mut g, [a, b, c, d]) = four_positions("imap.gmail.com", true);
    let mut reply = record(7);
    reply.in_reply_to = record(1).message_id_header;
    put_in(&mut g.f, &g.sent, &[reply]);
    let id = &g.inbox.account_id;
    let db = &g.f.db;
    for (kind, source, detached, expected) in [
        ("reply", None, false, 0),
        ("reply", Some(&b), true, 0),
        ("forward", None, false, 0),
        ("reply", Some(&b), false, 3),
        ("forward", Some(&a), false, 3),
    ] {
        let draft = uuid::Uuid::new_v4().to_string();
        db.execute("INSERT INTO drafts(id,account_id,kind,source_email_id,to_addresses,cc_addresses,bcc_addresses,
            subject,body_text,created_at,updated_at,client_mutation_id,create_canonical,in_reply_to,thread_detached)
            VALUES (?1,?2,?3,?4,'[]','[]','[]','','','t','t',?1,'','<message-1@example.test>',?5)",params![draft,id,kind,source,detached]).unwrap();
        let tx = db.unchecked_transaction().unwrap();
        let (marked, queued) = record_accepted_draft_response(&tx, id, &draft, "now").unwrap();
        tx.commit().unwrap();
        assert_eq!(queued, expected != 0);
        assert_eq!(marked.len(), expected);
        if expected != 0 {
            assert!(marked.contains(&a) && marked.contains(&b) && marked.contains(&c));
        }
    }
    let pending = g.f.service.pending_flag_changes(id, 10).unwrap();
    assert_eq!(pending.len(), 2);
    let m = g.f.service.get_email(&d).unwrap().summary;
    assert!(!m.is_replied && !m.is_forwarded);
}

#[test]
fn independent_instances_converge_only_after_their_own_writebacks_finish() {
    let (mut g, [a, b, _, _]) = four_positions("imap.gmail.com", true);
    let (mut h, [x, y, _, _]) = four_positions("imap.gmail.com", true);
    for (instance, id) in [(&mut g, &a), (&mut h, &x)] {
        instance
            .f
            .service
            .set_messages_flags(std::slice::from_ref(id), None, Some(true))
            .unwrap();
    }
    h.f.service
        .set_messages_flags(std::slice::from_ref(&y), None, Some(false))
        .unwrap();
    let remote =
        g.f.service
            .pending_flag_changes(&g.inbox.account_id, 10)
            .unwrap();
    assert_eq!(g.f.service.finish_flag_changes(&remote).unwrap(), 1);
    h.f.service
        .apply_flags(&h.inbox, &[(105, vec!["\\Flagged".into()])])
        .unwrap();
    assert!(!h.f.service.get_email(&x).unwrap().summary.is_starred);
    assert!(g.f.service.get_email(&b).unwrap().summary.is_starred);
    let last =
        h.f.service
            .pending_flag_changes(&h.inbox.account_id, 10)
            .unwrap();
    assert_eq!(h.f.service.finish_flag_changes(&last).unwrap(), 1);
    g.f.service.apply_flags(&g.work, &[(328, vec![])]).unwrap();
    assert!(!g.f.service.get_email(&b).unwrap().summary.is_starred);
}

#[test]
fn deleting_two_labels_claims_once_and_leaves_the_unrelated_delivery_alone() {
    let (mut g, [a, b, c, d]) = four_positions("imap.gmail.com", true);
    let ids = [b.clone(), a.clone()];
    let now = Utc::now();
    let counts = || {
        [&g.inbox, &g.work, &g.all_mail].map(|target| {
            g.f.db
                .query_row(
                    "SELECT unread_count FROM folders WHERE id=?1",
                    [&target.folder_id],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
        })
    };
    let before = counts();
    let s = &mut g.f.service;
    let batch = s
        .schedule_deletion_with(&ids, false, false, now, Duration::seconds(5))
        .unwrap();
    for id in [&a, &b, &c] {
        assert_eq!(s.get_email(id).unwrap_err().code, ErrorCode::NotFound);
    }
    assert!(s.get_email(&d).is_ok());
    s.cancel_deletion(&batch.batch_id).unwrap();
    assert_eq!(counts(), before);
    for id in [&a, &b, &c, &d] {
        assert!(s.get_email(id).is_ok());
    }
    s.schedule_deletion_with(&ids, false, false, now, Duration::zero())
        .unwrap();
    let (claimed, returned) = s.claim_due_deletions(&g.inbox.account_id, now).unwrap();
    assert_eq!(returned, 0);
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].message_id, b);
    s.finish_deletions(&[b]).unwrap();
    assert!(s.get_email(&d).is_ok());
    assert_eq!(count(&g.f.db, "message_deletions"), 0);
}

#[test]
fn identical_emailid_stays_independent_for_flags_and_trash() {
    for host in ["imap.mail.yahoo.com", "imap.aol.com", "imap.test"] {
        let (mut g, [a, b, c, d]) = four_positions(host, false);
        let now = Utc::now();
        let s = &mut g.f.service;
        s.set_messages_flags(std::slice::from_ref(&b), None, Some(true))
            .unwrap();
        let schedule = |s: &mut AccountService| {
            s.schedule_deletion_with(
                std::slice::from_ref(&b),
                false,
                false,
                now,
                Duration::seconds(5),
            )
            .unwrap()
        };
        let batch = schedule(s);
        s.cancel_deletion(&batch.batch_id).unwrap();
        assert!(s.get_email(&b).unwrap().summary.is_starred);
        schedule(s);
        s.finish_deletions(&[b]).unwrap();
        for id in [&a, &c, &d] {
            assert!(!s.get_email(id).unwrap().summary.is_starred);
        }
    }
}

#[test]
fn trash_rechecks_the_original_scope_and_permanent_delete_needs_confirmation() {
    let (mut g, [a, b, c, d]) = four_positions("imap.gmail.com", true);
    let mut trash = record(1);
    trash.provider_identity = Some(crate::mail::compatibility::ProviderIdentity::Gmail(900001));
    put_in(&mut g.f, &g.trash, &[trash]);
    let tid = id_in(&g.f, &g.trash.folder_id, 1);
    let s = &mut g.f.service;
    let now = Utc::now();
    let one = std::slice::from_ref(&tid);
    assert_eq!(
        s.schedule_deletion_with(one, false, false, now, Duration::zero())
            .unwrap_err()
            .code,
        ErrorCode::ConfirmationRequired
    );
    s.schedule_deletion_with(
        &[b.clone(), tid.clone()],
        true,
        false,
        now,
        Duration::zero(),
    )
    .unwrap();
    let (claim, _) = s.claim_due_deletions(&g.inbox.account_id, now).unwrap();
    assert_eq!(claim.len(), 1);
    assert!(claim[0].target_remote_name.is_none());
    assert!(s.next_deletion_due(&g.inbox.account_id).unwrap().is_none());
    s.abandon_deletions(one).unwrap();
    for id in [&a, &b, &c, &d, &tid] {
        assert!(s.get_email(id).is_ok());
    }
    s.schedule_deletion_with(one, true, false, now, Duration::zero())
        .unwrap();
    g.f.db
        .execute(
            "UPDATE message_provider_identities SET conflicted=1 WHERE message_id=?1",
            [&b],
        )
        .unwrap();
    s.finish_deletions(one).unwrap();
    for id in [&b, &d] {
        assert!(s.get_email(id).is_ok());
    }
    for id in [&a, &c, &tid] {
        assert_eq!(s.get_email(id).unwrap_err().code, ErrorCode::NotFound);
    }
}

fn tag_contract(g: &mut GmailFixture, id: &str) -> String {
    let tag =
        g.f.service
            .create_mail_tag(&CreateMailTagRequest {
                name: "Contract".into(),
                color: "#2563eb".into(),
            })
            .unwrap();
    g.f.service
        .set_email_tags(
            &SetEmailTagsRequest {
                undo_version: None,
                email_ids: vec![id.into()],
                add_tag_ids: vec![tag.id.clone()],
                remove_tag_ids: vec![],
            },
            false,
        )
        .unwrap();
    tag.id
}

#[test]
fn exact_organization_keeps_unrelated_labels_separate() {
    for (host, gmail) in [("imap.gmail.com", true), ("imap.test", false)] {
        let (mut g, [a, b, c, d]) = four_positions(host, gmail);
        let tag = tag_contract(&mut g, &b);
        let s = &mut g.f.service;
        let tagged = |id: &str| s.get_email(id).unwrap().summary.tag_ids.contains(&tag);
        assert!(tagged(&b));
        assert!(!tagged(&d));
        assert_eq!(tagged(&a), gmail);
        assert_eq!(tagged(&c), gmail);
        let tags = s.list_mail_tags().unwrap();
        assert_eq!((tags[0].total_count, tags[0].unread_count), (1, 1));
        let key: String =
            g.f.db
                .query_row("SELECT archive_key FROM message_tags", [], |r| r.get(0))
                .unwrap();
        assert_eq!(
            key,
            if gmail {
                "p:gmail_message_id:900001".into()
            } else {
                format!("i:{b}")
            }
        );
        s.mark_scope_read(&MarkReadScope::Tag { tag_id: tag }, None)
            .unwrap();
        assert!(s.get_email(&b).unwrap().summary.is_read);
        assert!(!s.get_email(&d).unwrap().summary.is_read);
    }
}

#[test]
fn legacy_repair_resumes_without_assigning_an_ambiguous_archive() {
    let (mut g, [a, _, _, d]) = four_positions("imap.gmail.com", true);
    put_in(&mut g.f, &g.inbox, &[record(5)]);
    let fifth = id_in(&g.f, &g.inbox.folder_id, 5);
    for uid in [1, 5] {
        g.f.db.execute("INSERT INTO message_archives SELECT account_id,mailbox_source_id,'m:'||message_id_header,'then' FROM messages WHERE uid=?1",[if uid==1{105}else{uid}]).unwrap();
    }
    let step =
        g.f.service
            .storage_mut()
            .repair_organization(std::time::Duration::MAX)
            .unwrap()
            .unwrap();
    assert_eq!(step.updated, 1);
    drop(g.f.service);
    g.f.service = AccountService::open(g.f.directory.path(), g.f.secrets.clone()).unwrap();
    while g
        .f
        .service
        .storage_mut()
        .repair_organization(std::time::Duration::MAX)
        .unwrap()
        .is_some()
    {}
    assert!(g.f.service.get_email(&fifth).unwrap().summary.archived);
    for id in [&a, &d] {
        assert!(!g.f.service.get_email(id).unwrap().summary.archived);
    }
    assert_eq!(
        g.f.db
            .query_row(
                "SELECT count(*) FROM message_archives WHERE archive_key GLOB 'm:*'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    let receipt =
        g.f.service
            .change_archive(std::slice::from_ref(&a), true, false)
            .unwrap();
    g.f.service
        .change_archive(std::slice::from_ref(&a), true, false)
        .unwrap();
    assert_eq!(
        g.f.service
            .storage_mut()
            .restore_archive(&receipt.entries)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
}

#[test]
fn snooze_and_reply_keep_ambiguous_references_and_hide_provider_numbers() {
    let (mut g, [a, _, _, _]) = four_positions("imap.gmail.com", true);
    let s = &mut g.f.service;
    s.change_snooze(
        std::slice::from_ref(&a),
        Some("2099-01-01T00:00:00.000Z"),
        false,
    )
    .unwrap();
    let mut reply = record(7);
    reply.in_reply_to = record(1).message_id_header;
    reply.received_at = "2098-02-01T00:00:00.000Z".into();
    s.store_message_batch(&g.inbox, &[reply], 7).unwrap();
    assert!(s.get_email(&a).unwrap().summary.snoozed_until.is_some());
    let (items, _, _) = s
        .wake_and_collect_due_reminders("2099-02-01T00:00:00.000Z")
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].email_id, a);
    assert!(!items[0].id.contains("900001"));

    // The tool confirmation and its undo use the same public label handle as the UI.
    let handle = &items[0].id;
    let (_, subject) = s.resolve_tool_reminder_subject(handle).unwrap().unwrap();
    assert_eq!(subject, "Contract");
    let dismissed = s
        .dismiss_reminders_capturing_undo(std::slice::from_ref(handle), &[])
        .unwrap();
    assert_eq!(dismissed.changed_count, 1);
    s.restore_snooze(&dismissed.snooze_entries).unwrap();

    let effects = s
        .dismiss_reminders(std::slice::from_ref(&items[0].id), &[])
        .unwrap();
    assert_eq!(effects.changed_count, 1);
}

#[test]
fn reliable_object_keeps_the_binding_when_folder_generation_changes() {
    let (mut g, [a, _, _, _]) = four_positions("imap.gmail.com", true);
    g.f.service.archive_messages(&[a]).unwrap();
    let next = SyncTarget {
        uid_validity: 11,
        ..g.inbox.clone()
    };
    g.f.service.ensure_generation(&next, "2026-12-31").unwrap();
    let mut new = record(9);
    new.message_id_header = None;
    new.provider_identity = Some(crate::mail::compatibility::ProviderIdentity::Gmail(900001));
    put_in(&mut g.f, &next, &[new]);
    let id = id_in(&g.f, &next.folder_id, 9);
    assert!(g.f.service.get_email(&id).unwrap().summary.archived);
}

#[test]
fn ambiguous_tags_stay_local_across_two_replays_and_source_change() {
    let (mut g, [a, b, _, d]) = four_positions("imap.gmail.com", true);
    g.f.db
        .execute("DELETE FROM message_provider_identities", [])
        .unwrap();
    let tag = tag_contract(&mut g, &b);
    let other = SetEmailTagsRequest {
        undo_version: None,
        email_ids: vec![d.clone()],
        add_tag_ids: vec![tag.clone()],
        remove_tag_ids: vec![],
    };
    g.f.service.set_email_tags(&other, false).unwrap();
    let db = &g.f.db;
    db.execute("INSERT INTO message_tags SELECT account_id,mailbox_source_id,'m:'||message_id_header,?1,'then' FROM messages WHERE id=?2",params![tag,b]).unwrap();
    let remove = SetEmailTagsRequest {
        undo_version: None,
        email_ids: vec![b.clone()],
        add_tag_ids: vec![],
        remove_tag_ids: vec![tag.clone()],
    };
    let mutation =
        g.f.service
            .storage_mut()
            .set_email_tags(&remove, false)
            .unwrap();
    assert!(mutation.e2ee_dirty.is_empty());
    drop(g.f.service);
    g.f.service = AccountService::open(g.f.directory.path(), g.f.secrets.clone()).unwrap();
    fill_numbers(&mut g);
    let header = record(1).message_id_header.unwrap();
    let account = &g.inbox.account_id;
    let payload = crate::storage::e2ee_sync::SyncedMessageTagPayload {
        account_id: account.clone(),
        message_id: header.clone(),
        tag_ids: vec![tag.clone()],
    };
    for _ in 0..2 {
        let s = g.f.service.storage_mut();
        assert!(s.export_synced_message_tags().unwrap().is_empty());
        assert_eq!(
            s.apply_synced_message_tag(&payload, "later")
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        s.delete_synced_message_tag(account, &header).unwrap();
        assert!(
            g.f.service
                .get_email(&b)
                .unwrap()
                .summary
                .tag_ids
                .is_empty()
        );
        assert!(
            g.f.service
                .get_email(&a)
                .unwrap()
                .summary
                .tag_ids
                .is_empty()
        );
        assert_eq!(
            g.f.service.get_email(&d).unwrap().summary.tag_ids,
            vec![tag.clone()]
        );
    }
    let db = &g.f.db;
    db.execute(
        "UPDATE messages SET message_id_header=NULL WHERE id<>?1",
        [&b],
    )
    .unwrap();
    let s = g.f.service.storage_mut();
    s.apply_synced_message_tag(&payload, "later").unwrap();
    assert!(s.export_synced_message_tags().unwrap().is_empty());
    db.execute(
        "UPDATE accounts SET mailbox_source_id='other' WHERE id=?1",
        [account],
    )
    .unwrap();
    db.execute(
        "UPDATE accounts SET mailbox_source_id=?1 WHERE id=?2",
        params![g.inbox.mailbox_source_id, account],
    )
    .unwrap();
    assert_eq!(
        s.apply_synced_message_tag(&payload, "later")
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

#[test]
fn same_header_rules_categories_and_versioned_undo_keep_the_original_owner() {
    use crate::mail::{
        MailCategory, MailRuleActions, MailRuleCondition, MailRuleMatchMode, MailRuleTextOp,
        RestoreEmailsCategoryRequest, SetEmailsCategoryRequest, UpsertMailRuleRequest,
    };
    let (mut g, [a, b, c, d]) = four_positions("imap.gmail.com", true);
    let s = &mut g.f.service;
    let tag = s
        .create_mail_tag(&CreateMailTagRequest {
            name: "Invoice".into(),
            color: "#2563eb".into(),
        })
        .unwrap();
    let store = s.storage_mut();
    store
        .upsert_mail_rule(&UpsertMailRuleRequest {
            id: None,
            name: "Contract".into(),
            enabled: true,
            account_id: None,
            match_mode: MailRuleMatchMode::All,
            conditions: vec![MailRuleCondition::Subject {
                op: MailRuleTextOp::Contains,
                values: vec!["Contract".into()],
            }],
            actions: MailRuleActions {
                tag_ids: vec![tag.id.clone()],
                skip_inbox: true,
                mark_starred: true,
                mute_notification: true,
                set_category: Some(MailCategory::notifications()),
                ..Default::default()
            },
            stop_processing: true,
            keep_unresolved_folder: false,
        })
        .unwrap();
    for count in [1, 0] {
        let effects = store
            .apply_incoming_rules_to_uids(&g.inbox, &[105], Utc::now())
            .unwrap();
        assert_eq!(effects.suppress_notification_ids.len(), count);
    }
    assert_eq!(store.list_mail_rules().unwrap()[0].hit_count, 1);
    for id in [&a, &b, &c, &d] {
        let row = s.get_email(id).unwrap().summary;
        assert_eq!(row.tag_ids.contains(&tag.id), id != &d);
        assert_eq!(row.category.is_notifications(), id != &d);
        assert_eq!(row.archived, id == &a);
    }
    let store = s.storage_mut();
    let category = SetEmailsCategoryRequest {
        email_ids: vec![b.clone()],
        category: Some(MailCategory::newsletters()),
    };
    let (receipt, _) = store.set_emails_category(&category).unwrap();
    store.set_emails_category(&category).unwrap();
    let undo = RestoreEmailsCategoryRequest {
        entries: receipt.previous_overrides,
    };
    assert_eq!(
        store.restore_emails_category(&undo).unwrap_err().code,
        ErrorCode::Conflict
    );
    let mut remove = SetEmailTagsRequest {
        undo_version: None,
        email_ids: vec![a.clone()],
        add_tag_ids: vec![],
        remove_tag_ids: vec![tag.id.clone()],
    };
    let receipt = store.set_email_tags(&remove, false).unwrap();
    store.set_email_tags(&remove, false).unwrap();
    remove.undo_version = Some(receipt.restores[0].undo_version.clone());
    std::mem::swap(&mut remove.add_tag_ids, &mut remove.remove_tag_ids);
    assert!(matches!(store.set_email_tags(&remove,false),Err(e) if e.code==ErrorCode::Conflict));
    g.f.db
        .execute(
            "UPDATE message_provider_identities SET conflicted=1 WHERE message_id=?1",
            [&c],
        )
        .unwrap();
    let independent = s.get_email(&c).unwrap().summary;
    assert!(
        !independent.category.is_notifications()
            && independent.category != MailCategory::newsletters()
    );
    assert!(!s.get_email(&d).unwrap().summary.archived);
}

#[test]
fn an_unowned_legacy_binding_is_rechecked_on_the_matching_header_batch() {
    let mut g = setup_gmail("imap.gmail.com");
    g.f.db
        .execute(
            "INSERT INTO message_archives VALUES(?1,?2,'m:message-7@example.test','then')",
            params![g.inbox.account_id, g.inbox.mailbox_source_id],
        )
        .unwrap();
    while g
        .f
        .service
        .storage_mut()
        .repair_organization(std::time::Duration::MAX)
        .unwrap()
        .is_some()
    {}
    put_in(&mut g.f, &g.inbox, &[record(6), record(7)]);
    for uid in [6, 7] {
        let id = id_in(&g.f, &g.inbox.folder_id, uid);
        assert_eq!(
            g.f.service.get_email(&id).unwrap().summary.archived,
            uid == 7
        );
    }
}
#[test]
fn four_position_query_never_hides_a_different_delivery() {
    let (g, [a, b, _, d]) = four_positions("imap.gmail.com", true);
    let q = EmailListQuery {
        archive: Some(ArchiveScope::Include),
        snooze: Some(SnoozeScope::Include),
        ..Default::default()
    };
    let ids = listed_ids(&g.f, &q);
    assert_eq!(ids, selected_ids(&g.f, &q));
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&a) && ids.contains(&d));
    g.f.db
        .execute("UPDATE messages SET is_flagged=1", [])
        .unwrap();
    assert_eq!(
        g.f.service
            .storage()
            .overview_starred_unread(&OverviewScope::default())
            .unwrap(),
        2
    );
    let work = EmailListQuery {
        folder_id: Some(g.work.folder_id.clone()),
        ..q
    };
    let ids = listed_ids(&g.f, &work);
    assert!(ids.contains(&b) && ids.contains(&d));
}

#[test]
fn unnumbered_labels_never_bridge_known_groups_or_merge_attachments() {
    let (g, [a, b, c, d]) = four_positions("imap.gmail.com", true);
    let q = EmailListQuery {
        archive: Some(ArchiveScope::Include),
        snooze: Some(SnoozeScope::Include),
        ..Default::default()
    };
    let db = &g.f.db;
    db.execute("UPDATE messages SET has_attachment=1", [])
        .unwrap();
    let attachments = || {
        g.f.service
            .storage()
            .list_correspondent_attachments(&["sender@example.test".into()], None, 2)
            .unwrap()
    };
    assert_eq!(attachments().uncached_message_count, 2);
    for id in [&a, &b, &c, &d] {
        db.execute("INSERT INTO message_parts(message_id,part_index,content_id,filename,mime_type,size,is_inline) VALUES(?1,1,NULL,'file.pdf','application/pdf',1,0)",[id]).unwrap();
    }
    db.execute("UPDATE messages SET body_state='ready'", [])
        .unwrap();
    let parts = attachments();
    assert_eq!(parts.items.len(), 2);
    assert!(parts.items.iter().any(|p| p.email_id == d));
    db.execute("INSERT INTO message_bodies(message_id,raw_sha256,raw_size,plain_text,sanitizer_version,links,remote_images_blocked,truncated,fetched_at)
        VALUES(?1,?2,20,'OnlyInWork',1,'[]',0,0,'2026-10-19')",params![b,"b".repeat(64)]).unwrap();
    refresh_message(db, &b).unwrap();
    let search = EmailListQuery {
        text: Some("OnlyInWork".into()),
        ..q.clone()
    };
    assert_eq!(listed_ids(&g.f, &search), vec![b.clone()]);
    assert_eq!(selected_ids(&g.f, &search), vec![b.clone()]);
    db.execute(
        "DELETE FROM message_provider_identities WHERE message_id=?1",
        [&b],
    )
    .unwrap();
    assert_eq!(listed_ids(&g.f, &q).len(), 3);
    db.execute(
        "UPDATE message_provider_identities SET conflicted=1 WHERE message_id=?1",
        [&c],
    )
    .unwrap();
    assert_eq!(listed_ids(&g.f, &q).len(), 4);
    db.execute("DELETE FROM message_provider_identities", [])
        .unwrap();
    assert_eq!(listed_ids(&g.f, &q), vec![a]);
    let (imap, _) = four_positions("imap.test", false);
    assert_eq!(listed_ids(&imap.f, &q).len(), 4);
}

#[test]
fn page_cursor_tracks_only_real_regrouping_in_the_requested_source() {
    let (mut g, [a, _, _, d]) = four_positions("imap.gmail.com", true);
    let q = EmailListQuery {
        account_ids: Some(vec![g.inbox.account_id.clone()]),
        limit: Some(1),
        ..Default::default()
    };
    let next = |g: &GmailFixture| g.f.service.list_emails(&q).unwrap().next_cursor.unwrap();
    let fetch = |g: &GmailFixture, cursor: String| {
        g.f.service.list_emails(&EmailListQuery {
            cursor: Some(cursor),
            ..q.clone()
        })
    };
    let before = next(&g);
    let decoded = String::from_utf8(URL_SAFE_NO_PAD.decode(&before).unwrap()).unwrap();
    assert!(!decoded.contains("900001"));
    let mut row: serde_json::Value = serde_json::from_str(&decoded).unwrap();
    row.as_object_mut().unwrap().remove("g");
    let old = URL_SAFE_NO_PAD.encode(row.to_string());
    assert_eq!(
        fetch(&g, old).unwrap_err().field.as_deref(),
        Some("cursorGrouping")
    );
    let mut single = record(9);
    put_in(&mut g.f, &g.inbox, &[single.clone()]);
    single.provider_identity = Some(crate::mail::compatibility::ProviderIdentity::Gmail(900009));
    put_in(&mut g.f, &g.inbox, &[single]);
    assert!(fetch(&g, before).is_ok());
    let before = next(&g);
    let mut switched = record(1);
    switched.uid = 105;
    switched.provider_identity = Some(crate::mail::compatibility::ProviderIdentity::Gmail(999999));
    put_in(&mut g.f, &g.inbox, &[switched]);
    assert_eq!(
        fetch(&g, before).unwrap_err().field.as_deref(),
        Some("cursorGrouping")
    );
    let ids = listed_ids(&g.f, &EmailListQuery::default());
    assert!(ids.contains(&a) && ids.contains(&d));
}

#[test]
fn repairing_pages_separates_unidentified_deliveries_and_keeps_unrelated_sources() {
    use crate::mail::compatibility::{IdentityCapability, ProviderIdentity};
    let (mut g, [_, b, _, d]) = four_positions("imap.gmail.com", true);
    g.f.db
        .execute("DELETE FROM message_provider_identities", [])
        .unwrap();
    put_in(&mut g.f, &g.inbox, &[record(9)]);
    let q = EmailListQuery {
        limit: Some(1),
        ..Default::default()
    };
    let next = |g: &GmailFixture| g.f.service.list_emails(&q).unwrap().next_cursor.unwrap();
    let fetch = |g: &GmailFixture, cursor: String| {
        g.f.service.list_emails(&EmailListQuery {
            cursor: Some(cursor),
            ..q.clone()
        })
    };
    let before = next(&g);
    g.f.db
        .execute(
            "INSERT INTO label_group_versions VALUES(?1,'retired',42)",
            [&g.inbox.account_id],
        )
        .unwrap();
    assert!(fetch(&g, before.clone()).is_ok());
    let repair = |g: &mut GmailFixture, t: &SyncTarget, uid, value| {
        let store = g.f.service.storage_mut();
        let page = store
            .identity_page(t, i64::MAX, IdentityCapability::Gmail)
            .unwrap();
        store
            .save_provider_ids(
                t,
                g.f.account.revision,
                &page.positions,
                &[(uid, ProviderIdentity::Gmail(value))],
            )
            .unwrap();
    };
    let inbox = g.inbox.clone();
    let work = g.work.clone();
    let all = g.all_mail.clone();
    repair(&mut g, &inbox, 105, 900001);
    assert_eq!(
        fetch(&g, before).unwrap_err().field.as_deref(),
        Some("cursorGrouping")
    );
    let split = next(&g);
    repair(&mut g, &work, 329, 900002);
    assert!(fetch(&g, split.clone()).is_ok());
    repair(&mut g, &work, 328, 900001);
    assert!(fetch(&g, split).is_err());
    let grouped = next(&g);
    repair(&mut g, &all, 891, 900001);
    assert!(fetch(&g, grouped).is_err());
    let mut cursor = None;
    let mut seen = Vec::new();
    loop {
        let page =
            g.f.service
                .list_emails(&EmailListQuery {
                    cursor,
                    ..q.clone()
                })
                .unwrap();
        seen.extend(page.items.into_iter().map(|e| e.id));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 3);
    assert!(seen.contains(&d) && !seen.contains(&b));
}

#[test]
fn unrelated_new_number_can_split_a_previously_unnumbered_header_group() {
    let mut g = setup_gmail("imap.gmail.com");
    put_in(&mut g.f, &g.inbox, &[record(1), record(2)]);
    put_in(&mut g.f, &g.work, &[record(1)]);
    let mut q = EmailListQuery {
        limit: Some(1),
        ..Default::default()
    };
    q.cursor = g.f.service.list_emails(&q).unwrap().next_cursor;
    assert!(q.cursor.is_some());
    let mut extra = record(1);
    extra.provider_identity = Some(crate::mail::compatibility::ProviderIdentity::Gmail(20));
    put_in(&mut g.f, &g.all_mail, &[extra]);
    assert_eq!(
        g.f.service.list_emails(&q).unwrap_err().field.as_deref(),
        Some("cursorGrouping")
    );
}

#[test]
fn losing_a_legacy_representative_invalidates_an_unversioned_source() {
    let mut g = setup_gmail("imap.gmail.com");
    put_in(&mut g.f, &g.inbox, &[record(1), record(2)]);
    put_in(&mut g.f, &g.work, &[record(1)]);
    g.f.db
        .execute("DELETE FROM label_group_versions", [])
        .unwrap();
    let mut q = EmailListQuery {
        limit: Some(1),
        ..Default::default()
    };
    q.cursor = g.f.service.list_emails(&q).unwrap().next_cursor;
    assert!(q.cursor.is_some());
    let id = id_in(&g.f, &g.inbox.folder_id, 1);
    let tx = g.f.db.transaction().unwrap();
    crate::storage::moves::isolate_for_test(&tx, "held", &id);
    tx.commit().unwrap();
    assert_eq!(
        g.f.service.list_emails(&q).unwrap_err().field.as_deref(),
        Some("cursorGrouping")
    );
}

#[test]
fn organization_repair_yields_after_one_key_when_the_budget_is_spent() {
    let mut g = setup_gmail("imap.gmail.com");
    put_in(&mut g.f, &g.inbox, &[record(1), record(2), record(3)]);
    g.f.db.execute("INSERT INTO message_archives SELECT account_id,mailbox_source_id,'m:'||message_id_header,'then' FROM messages", []).unwrap();
    for remaining in (0..3).rev() {
        let step =
            g.f.service
                .storage_mut()
                .repair_organization(std::time::Duration::ZERO)
                .unwrap()
                .unwrap();
        assert_eq!(step.updated, 1);
        assert_eq!(
            g.f.db
                .query_row(
                    "SELECT count(*) FROM message_archives WHERE archive_key GLOB 'm:*'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            remaining
        );
    }
    assert!(
        g.f.service
            .storage_mut()
            .repair_organization(std::time::Duration::ZERO)
            .unwrap()
            .is_none()
    );
}

#[test]
fn legacy_header_requires_every_label_to_have_the_same_live_owner() {
    let (g, [a, b, c, d]) = four_positions("imap.gmail.com", true);
    let db = &g.f.db;
    let owner = || {
        crate::storage::organization::unique_header(
            db,
            &g.inbox.account_id,
            &g.inbox.mailbox_source_id,
            "message-1@example.test",
        )
        .unwrap()
    };
    assert_eq!(owner(), None);
    db.execute(
        "UPDATE messages SET message_id_header='other' WHERE id=?1",
        [&d],
    )
    .unwrap();
    let shared = Some("p:gmail_message_id:900001");
    assert_eq!(owner().as_deref(), shared);
    for id in [&a, &b, &c] {
        db.execute("INSERT INTO organization_local VALUES(?1)", [id])
            .unwrap();
        assert_eq!(owner(), None);
        db.execute("DELETE FROM organization_local WHERE message_id=?1", [id])
            .unwrap();
    }
    db.execute(
        "UPDATE messages SET sync_link_state='detached' WHERE id=?1",
        [&c],
    )
    .unwrap();
    assert_eq!(owner(), None);
    db.execute(
        "UPDATE messages SET sync_link_state='linked' WHERE id=?1",
        [&c],
    )
    .unwrap();
    assert_eq!(owner().as_deref(), shared);
    // An independent decision on an unrelated header does not veto this
    // match, but its position must still count towards folder uniqueness.
    db.execute("INSERT INTO organization_local VALUES(?1)", [&d])
        .unwrap();
    assert_eq!(owner().as_deref(), shared);
    // A second UID in Work invalidates the group even with a different header.
    db.execute(
        "UPDATE message_provider_identities SET value='900001' WHERE message_id=?1",
        [&d],
    )
    .unwrap();
    assert_eq!(owner(), None);
    db.execute("DELETE FROM organization_local WHERE message_id=?1", [&d])
        .unwrap();
    assert_eq!(owner(), None);
    db.execute(
        "UPDATE messages SET sync_link_state='detached' WHERE id=?1",
        [&d],
    )
    .unwrap();
    assert_eq!(owner().as_deref(), shared);
}

fn cross_label_page(g: &GmailFixture) -> EmailListQuery {
    let mut q = EmailListQuery {
        limit: Some(1),
        ..Default::default()
    };
    q.cursor = g.f.service.list_emails(&q).unwrap().next_cursor;
    assert!(q.cursor.is_some());
    q
}

#[test]
fn backfill_on_hidden_position_splits_the_remaining_header_group() {
    use crate::mail::compatibility::{IdentityCapability, ProviderIdentity};
    let mut g = setup_gmail("imap.gmail.com");
    for (target, uid) in [(&g.inbox, 105), (&g.work, 328), (&g.all_mail, 891)] {
        let mut r = record(1);
        r.uid = uid;
        put_in(&mut g.f, target, &[r]);
    }
    put_in(&mut g.f, &g.inbox, &[record(9)]);
    let c = id_in(&g.f, &g.all_mail.folder_id, 891);
    g.f.service
        .schedule_deletion_with(&[c], false, false, Utc::now(), Duration::seconds(5))
        .unwrap();
    let old = cross_label_page(&g);
    let store = g.f.service.storage_mut();
    let page = store
        .identity_page(&g.all_mail, i64::MAX, IdentityCapability::Gmail)
        .unwrap();
    assert!(
        store
            .save_provider_ids(
                &g.all_mail,
                g.f.account.revision,
                &page.positions,
                &[(891, ProviderIdentity::Gmail(900001))]
            )
            .unwrap()
    );
    assert_eq!(
        g.f.service.list_emails(&old).unwrap_err().field.as_deref(),
        Some("cursorGrouping")
    );
}

#[test]
fn conflicting_number_releases_other_positions_from_ambiguity() {
    use crate::mail::compatibility::ProviderIdentity;
    let mut g = setup_gmail("imap.gmail.com");
    for (target, uid) in [(&g.inbox, 105), (&g.work, 328), (&g.work, 329)] {
        let mut r = record(uid);
        r.provider_identity = Some(ProviderIdentity::Gmail(900001));
        put_in(&mut g.f, target, &[r]);
    }
    let old = cross_label_page(&g);
    let mut r = record(329);
    r.provider_identity = Some(ProviderIdentity::Gmail(900002));
    put_in(&mut g.f, &g.work, &[r]);
    assert_eq!(
        g.f.service.list_emails(&old).unwrap_err().field.as_deref(),
        Some("cursorGrouping")
    );
}

#[test]
fn disabling_a_folder_restores_grouping_of_other_labels() {
    use crate::mail::compatibility::ProviderIdentity;
    let mut g = setup_gmail("imap.gmail.com");
    for (target, uid) in [
        (&g.inbox, 105),
        (&g.work, 328),
        (&g.work, 329),
        (&g.all_mail, 891),
    ] {
        let mut r = record(1);
        r.uid = uid;
        r.provider_identity = Some(ProviderIdentity::Gmail(900001));
        put_in(&mut g.f, target, &[r]);
    }
    put_in(&mut g.f, &g.inbox, &[record(9)]);
    let old = cross_label_page(&g);
    g.f.db
        .execute(
            "UPDATE folders SET unread_count=unread_count+1 WHERE id=?1",
            [&g.work.folder_id],
        )
        .unwrap();
    assert!(g.f.service.list_emails(&old).is_ok());
    g.f.service
        .store_folders(
            &g.f.account.id,
            &g.f.account.mailbox_source_id,
            &[
                folder_with_attrs("INBOX", None, "INBOX", FolderRole::Inbox, true, &[], 5),
                folder_with_attrs("Work", None, "Work", FolderRole::Other, false, &[], 5),
                folder_with_attrs("[Gmail]", None, "[Gmail]", FolderRole::Other, false, &[], 0),
                folder_with_attrs(
                    "[Gmail]/All Mail",
                    Some("[Gmail]"),
                    "All Mail",
                    FolderRole::Other,
                    true,
                    &["\\All"],
                    5,
                ),
            ],
        )
        .unwrap();
    assert_eq!(
        g.f.service.list_emails(&old).unwrap_err().field.as_deref(),
        Some("cursorGrouping")
    );
}

#[test]
fn adding_an_empty_remote_folder_keeps_the_page_cursor() {
    let mut g = setup_gmail("imap.gmail.com");
    put_in(&mut g.f, &g.inbox, &[record(1), record(2)]);
    let q = cross_label_page(&g);
    let before = listed_ids(&g.f, &EmailListQuery::default());
    let mut folders = gmail_folders();
    folders.push(folder_with_attrs(
        "Empty",
        None,
        "Empty",
        FolderRole::Other,
        true,
        &[],
        0,
    ));
    g.f.service
        .store_folders(&g.f.account.id, &g.f.account.mailbox_source_id, &folders)
        .unwrap();
    assert_eq!(before, listed_ids(&g.f, &EmailListQuery::default()));
    assert!(g.f.service.list_emails(&q).is_ok());
}

#[test]
fn late_numbers_merge_backup_paths_only_for_matching_bytes_and_deliveries() {
    for conflict in [false, true] {
        let (mut g, ids) = four_positions("imap.gmail.com", true);
        let db = &g.f.db;
        db.execute_batch("DELETE FROM message_provider_identities;
            INSERT INTO mail_backup_collections VALUES ('c','t');
            INSERT INTO mail_backup_sources(id,collection_id,account_id,mailbox_source_id,backend,display_name,address,attached_at)
            SELECT 's','c',id,mailbox_source_id,'imapSmtp',display_name,email_address,'t' FROM accounts;").unwrap();
        for (i, id) in ids.iter().enumerate() {
            let hash = if i == 1 && conflict { "a" } else { "b" }.repeat(64);
            db.execute("INSERT INTO mail_backup_copies(id,source_id,original_id,content_version,raw_sha256,raw_size,header_json,received_at,time_basis,saved_at)
                VALUES(?1,'s',?1,0,?2,123,'{}','t','unknown','t')",params![id,hash]).unwrap();
            db.execute("INSERT INTO mail_backup_memberships SELECT m.id,'s',m.id,m.folder_id,f.remote_name,m.uid_validity,m.uid,0,0
                FROM messages m JOIN folders f ON f.id=m.folder_id WHERE m.id=?1",[id]).unwrap();
            db.execute("INSERT INTO mail_backup_links VALUES(?1,'s',?1,0,0)", [id])
                .unwrap();
        }
        db.execute_batch("INSERT INTO mail_backup_runs(id,source_id,binding_version,request_id,request_hash,created_at,state)
            VALUES('run','s',1,'request','hash','t','complete');
            INSERT INTO mail_backup_items(id,run_id,original_id,folder_id,generation,uid,position_version,content_version,current_id,state,copy_id)
            SELECT original_id,'run',original_id,folder_id,generation,uid,position_version,content_version,original_id,'saved',copy_id
            FROM mail_backup_memberships;
            INSERT INTO mail_backup_receipts SELECT run_id,copy_id,1 FROM mail_backup_items;").unwrap();
        fill_numbers(&mut g);
        let db = &g.f.db;
        let results: u32 = db
            .query_row(
                "SELECT count(DISTINCT copy_id) FROM mail_backup_items WHERE run_id='run'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(results, if conflict { 4 } else { 2 });
        let count = |table: &str| {
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
                r.get::<_, u32>(0)
            })
            .unwrap()
        };
        assert_eq!(count("mail_backup_copies"), if conflict { 4 } else { 2 });
        assert_eq!(count("mail_backup_receipts WHERE added=1"), results);
        assert_eq!(count("mail_backup_memberships"), 4);
        assert_eq!(count("mail_backup_deliveries"), 4);
        if conflict {
            assert_eq!(
                count("mail_backup_copies WHERE conflict_key='gmail:900001'"),
                3
            );
        } else {
            assert_eq!(count("mail_backup_links"), 4);
            assert_eq!(
                count("mail_backup_copies WHERE object_key='gmail:900001'"),
                1
            );
            db.execute(
                "UPDATE message_provider_identities SET conflicted=1 WHERE message_id=?1",
                [&ids[0]],
            )
            .unwrap();
            assert_eq!(count("mail_backup_links"), 1);
        }
        assert_eq!(count("pragma_foreign_key_check"), 0);
    }
}

#[test]
fn legacy_tag_stays_on_its_position_after_undo_and_late_number() {
    use crate::mail::compatibility::{IdentityCapability, ProviderIdentity};
    let mut g = setup_gmail("imap.gmail.com");
    put_in(&mut g.f, &g.inbox, &[record(1)]);
    let id = id_in(&g.f, &g.inbox.folder_id, 1);
    let tag =
        g.f.service
            .create_mail_tag(&CreateMailTagRequest {
                name: "Legacy".into(),
                color: "#2563eb".into(),
            })
            .unwrap();
    g.f.db.execute(
        "INSERT INTO message_tags SELECT account_id,mailbox_source_id,'m:'||message_id_header,?1,'then'
         FROM messages WHERE id=?2",
        params![tag.id, id],
    ).unwrap();
    let batch =
        g.f.service
            .schedule_deletion_with(
                std::slice::from_ref(&id),
                false,
                false,
                Utc::now(),
                Duration::seconds(30),
            )
            .unwrap();
    let store = g.f.service.storage_mut();
    let page = store
        .identity_page(&g.inbox, i64::MAX, IdentityCapability::Gmail)
        .unwrap();
    store
        .save_provider_ids(
            &g.inbox,
            g.f.account.revision,
            &page.positions,
            &[(1, ProviderIdentity::Gmail(900001))],
        )
        .unwrap();
    while store
        .repair_organization(std::time::Duration::MAX)
        .unwrap()
        .is_some()
    {}
    g.f.service.cancel_deletion(&batch.batch_id).unwrap();
    let mut sibling = record(2);
    sibling.provider_identity = Some(ProviderIdentity::Gmail(900001));
    put_in(&mut g.f, &g.work, &[sibling]);
    let other = id_in(&g.f, &g.work.folder_id, 2);
    drop(g.f.service);
    g.f.service = AccountService::open(g.f.directory.path(), g.f.secrets.clone()).unwrap();
    assert_eq!(g.f.service.list_mail_tags().unwrap()[0].total_count, 1);
    assert_eq!(
        g.f.service.get_email(&id).unwrap().summary.tag_ids,
        [tag.id]
    );
    assert!(
        g.f.service
            .get_email(&other)
            .unwrap()
            .summary
            .tag_ids
            .is_empty()
    );
}

#[test]
fn moving_to_an_existing_label_keeps_one_stable_position_across_pages_and_undo() {
    let (mut g, [a, b, _, other]) = four_positions("imap.gmail.com", true);
    g.f.service
        .set_messages_flags(std::slice::from_ref(&b), None, Some(true))
        .unwrap();
    let mut q = EmailListQuery {
        starred: Some(true),
        archive: Some(ArchiveScope::Include),
        snooze: Some(SnoozeScope::Include),
        group_senders: false,
        group_conversations: false,
        ..Default::default()
    };
    assert_eq!(listed_ids(&g.f, &q), std::slice::from_ref(&a));
    let scheduled =
        g.f.service
            .schedule_move(
                std::slice::from_ref(&a),
                &g.work.folder_id,
                crate::storage::moves::MoveMode::All,
                Utc::now(),
                Duration::seconds(5),
            )
            .unwrap();
    let representative = std::cmp::min(&a, &b).clone();
    assert_eq!(listed_ids(&g.f, &q), std::slice::from_ref(&representative));
    assert_eq!(
        selected_ids(&g.f, &q),
        std::slice::from_ref(&representative)
    );
    assert_eq!(
        g.f.service
            .storage()
            .overview_starred_unread(&OverviewScope::default())
            .unwrap(),
        1
    );
    g.f.service
        .set_messages_flags(std::slice::from_ref(&other), None, Some(true))
        .unwrap();
    let selected = selected_ids(&g.f, &q);
    assert_eq!(selected.len(), 2);
    assert!(selected.contains(&representative) && selected.contains(&other));
    q.limit = Some(1);
    let page = g.f.service.list_emails(&q).unwrap();
    q.cursor = Some(page.next_cursor.unwrap());
    let last = g.f.service.list_emails(&q).unwrap();
    assert!(last.next_cursor.is_none());
    assert_eq!(
        vec![page.items[0].id.clone(), last.items[0].id.clone()],
        selected
    );
    g.f.service.cancel_move(&scheduled.batch_id).unwrap();
    q.cursor = None;
    q.limit = None;
    let restored = listed_ids(&g.f, &q);
    assert_eq!(restored, selected_ids(&g.f, &q));
    assert_eq!(restored.len(), 2);
    assert!(restored.contains(&a) && restored.contains(&other));
}
