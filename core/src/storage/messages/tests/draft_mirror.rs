//! Hidden-message isolation for mirrored draft copies: only a copy in the
//! Drafts folder (or flagged `\Draft`) whose Message-ID exactly matches a
//! recorded copy is hidden; a reused or forged Message-ID stays visible.

use super::*;

fn draft_target(f: &mut Fixture) -> SyncTarget {
    let folders = [
        folder("INBOX", FolderRole::Inbox),
        folder("Sent", FolderRole::Sent),
        folder("Drafts", FolderRole::Drafts),
    ];
    f.service
        .store_folders(&f.account.id, &f.account.mailbox_source_id, &folders)
        .unwrap();
    let target = target_for(f, "Drafts", 20);
    f.service
        .ensure_generation(&target, "2026-09-20")
        .unwrap()
        .unwrap();
    target
}

fn drafts_query(folder_id: &str) -> EmailListQuery {
    EmailListQuery {
        folder_id: Some(folder_id.to_owned()),
        ..Default::default()
    }
}

fn hidden_of(f: &Fixture, folder_id: &str, uid: u32) -> bool {
    f.db.query_row(
        "SELECT hidden FROM messages WHERE folder_id = ?1 AND uid = ?2",
        params![folder_id, uid],
        |row| row.get::<_, bool>(0),
    )
    .unwrap()
}

fn put_drafts(f: &mut Fixture, target: &SyncTarget, records: &[MessageRecord]) {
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

#[test]
fn tracked_copy_in_drafts_folder_is_hidden_but_keeps_its_uid() {
    let mut f = setup();
    let target = draft_target(&mut f);
    track_copy(&f, "draft-1", "<tracked@example.test>");
    let mut mirrored = record(2);
    mirrored.message_id_header = Some("<tracked@example.test>".into());
    mirrored.flags = vec!["\\Draft".into()];
    put_drafts(&mut f, &target, &[record(1), mirrored]);

    assert!(hidden_of(&f, &target.folder_id, 2));
    assert!(!hidden_of(&f, &target.folder_id, 1));

    let listed = f
        .service
        .list_emails(&drafts_query(&target.folder_id))
        .unwrap();
    assert_eq!(listed.items.len(), 1);
    assert_eq!(listed.items[0].subject, "Subject 1");

    // The hidden copy still occupies its UID so sync does not fetch it again.
    assert_eq!(f.service.cached_uids(&target).unwrap().len(), 2);

    let hidden_id: String =
        f.db.query_row(
            "SELECT id FROM messages WHERE folder_id = ?1 AND uid = 2",
            [&target.folder_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        f.service.get_email(&hidden_id).unwrap_err().code,
        ErrorCode::NotFound
    );
    let indexed: i64 =
        f.db.query_row(
            "SELECT count(*) FROM search_docs WHERE email_id = ?1",
            [&hidden_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(indexed, 0);
}

#[test]
fn untracked_copy_in_drafts_folder_stays_visible() {
    let mut f = setup();
    let target = draft_target(&mut f);
    let mut other = record(2);
    other.message_id_header = Some("<not-ours@example.test>".into());
    other.flags = vec!["\\Draft".into()];
    put_drafts(&mut f, &target, &[record(1), other]);
    assert!(!hidden_of(&f, &target.folder_id, 2));
    assert_eq!(
        f.service
            .list_emails(&drafts_query(&target.folder_id))
            .unwrap()
            .items
            .len(),
        2
    );
}

#[test]
fn a_reused_or_forged_message_id_outside_drafts_is_never_hidden() {
    let mut f = setup();
    let _target = draft_target(&mut f);
    track_copy(&f, "draft-1", "<tracked@example.test>");
    // Inbox message carrying the same Message-ID (e.g. the recipient's copy
    // after another client sent the draft) and a forged mailx-draft-* id.
    let mut reused = record(1);
    reused.message_id_header = Some("<tracked@example.test>".into());
    let mut forged = record(2);
    forged.message_id_header =
        Some("<mailx-draft-00000000-0000-4000-8000-000000000001-r1@mailx.local>".into());
    put(&mut f, &[reused, forged]);

    assert!(!hidden_of(&f, &f.target.folder_id, 1));
    assert!(!hidden_of(&f, &f.target.folder_id, 2));
    let listed = f.service.list_emails(&inbox_query()).unwrap();
    assert_eq!(listed.items.len(), 2);
    assert!(
        f.service
            .new_arrivals(&f.target, &[1, 2], "2026-01-01T00:00:00.000Z")
            .unwrap()
            .len()
            == 2
    );

    // A tracked id in the Sent folder (e.g. sent from another client) is visible.
    let sent = target_for(&f, "Sent", 10);
    f.service.ensure_generation(&sent, "2026-09-20").unwrap();
    let mut sent_copy = record(3);
    sent_copy.message_id_header = Some("<tracked@example.test>".into());
    f.service
        .store_message_batch(&sent, &[sent_copy], 3)
        .unwrap();
    assert!(!hidden_of(&f, &sent.folder_id, 3));
}

#[test]
fn hidden_copies_are_excluded_from_offline_export_contacts_and_flags() {
    let mut f = setup();
    let target = draft_target(&mut f);
    track_copy(&f, "draft-1", "<tracked@example.test>");
    let mut mirrored = record(2);
    mirrored.message_id_header = Some("<tracked@example.test>".into());
    mirrored.flags = vec!["\\Draft".into()];
    mirrored.is_read = false;
    put_drafts(&mut f, &target, &[mirrored]);

    let hidden_id: String =
        f.db.query_row("SELECT id FROM messages WHERE uid = 2", [], |row| {
            row.get(0)
        })
        .unwrap();

    // Offline download candidates never include the hidden copy.
    let candidates = f
        .service
        .storage()
        .offline_pending_candidates(&target.folder_id, 10)
        .unwrap();
    assert!(candidates.is_empty(), "offline candidates: {candidates:?}");

    // Export and backup row lists never include it.
    let (_, export) = f
        .service
        .storage()
        .export_folder_ready_rows(&target.folder_id)
        .unwrap();
    assert!(export.is_empty(), "export rows: {}", export.len());
    let backup = f
        .service
        .storage()
        .prepare_folder_backup_data(&target.folder_id)
        .unwrap();
    assert!(backup.rows.is_empty(), "backup rows: {}", backup.rows.len());

    // Contact candidates never suggest the hidden draft's sender.
    let contacts = f
        .service
        .storage()
        .contact_candidates(&crate::storage::contacts::CandidateFilter::All, None)
        .unwrap();
    assert!(contacts.is_empty(), "contact candidates: {contacts:?}");

    // No flag writeback is ever queued for the hidden copy.
    f.service
        .storage_mut()
        .set_message_flag(&hidden_id, crate::storage::Flag::Seen, true)
        .unwrap_err();
    let pending: i64 =
        f.db.query_row("SELECT count(*) FROM flag_changes", [], |row| row.get(0))
            .unwrap();
    assert_eq!(pending, 0);
}
