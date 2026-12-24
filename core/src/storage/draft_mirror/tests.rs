use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use crate::accounts::{AccountService, sync_plan::tests::config, types::Account};
use crate::drafts::types::{CreateDraftRequest, DraftOrigin, UpdateDraftRequest};
use crate::imap::FolderStatus;
use crate::mail::FolderRole;
use crate::secrets::test_support::MemorySecrets;
use crate::sync::folders::FolderRecord;

struct Fixture {
    service: AccountService,
    account: Account,
    _directory: TempDir,
}

fn folder(name: &str, role: FolderRole) -> FolderRecord {
    FolderRecord {
        remote_name: name.into(),
        parent_remote_name: None,
        name: name.into(),
        delimiter: Some("/".into()),
        role,
        selectable: true,
        attributes: vec![],
        status: Some(FolderStatus {
            messages: 0,
            unseen: 0,
            uid_next: Some(1),
            uid_validity: Some(10),
            highest_modseq: None,
        }),
    }
}

fn fixture() -> Fixture {
    let directory = TempDir::new().unwrap();
    let mut service =
        AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
    let account = service
        .create(
            serde_json::from_value(json!({
                "requestId": Uuid::new_v4().to_string(),
                "config": config(json!({"kind": "direct"}))
            }))
            .unwrap(),
        )
        .unwrap();
    service
        .store_folders(
            &account.id,
            &account.mailbox_source_id,
            &[
                folder("INBOX", FolderRole::Inbox),
                folder("Drafts", FolderRole::Drafts),
            ],
        )
        .unwrap();
    Fixture {
        service,
        account,
        _directory: directory,
    }
}

fn draft(service: &mut AccountService, account_id: &str) -> String {
    service
        .draft_create(
            CreateDraftRequest {
                sender_address: None,
                account_id: Some(account_id.to_owned()),
                to: vec![crate::MailAddress {
                    name: None,
                    address: "to@example.test".into(),
                }],
                cc: vec![],
                bcc: vec![],
                subject: "Hi".into(),
                body_html: "<p>hello</p>".into(),
                client_mutation_id: Uuid::new_v4().to_string(),
                signature: None,
                template: None,
            },
            "",
            DraftOrigin::User,
        )
        .unwrap()
        .id
}

fn bump(service: &mut AccountService, draft_id: &str, subject: &str) -> u32 {
    let current = service.get_draft(draft_id).unwrap();
    service
        .draft_update(UpdateDraftRequest {
            id: draft_id.to_owned(),
            expected_revision: current.revision,
            account_id: None,
            sender_address: None,
            to: current.to.clone(),
            cc: current.cc.clone(),
            bcc: current.bcc.clone(),
            subject: subject.into(),
            body_html: current.body_html.clone(),
            detach_thread: None,
        })
        .unwrap()
        .revision
}

#[test]
fn new_draft_is_queued_and_revision_changes_keep_it_pending() {
    let mut f = fixture();
    let id = draft(&mut f.service, &f.account.id);
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert_eq!(job.desired_revision, Some(1));
    assert_eq!(job.synced_revision, None);

    let revision = bump(&mut f.service, &id, "Updated");
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert_eq!(job.desired_revision, Some(revision));
    assert!(
        f.service
            .draft_mirror_due("9999-12-31T00:00:00.000Z", 10)
            .unwrap()
            .iter()
            .any(|job| job.draft_id == id)
    );
}

#[test]
fn mark_synced_records_copy_identity_and_queues_previous_copy_for_deletion() {
    let mut f = fixture();
    let id = draft(&mut f.service, &f.account.id);
    let source = f.account.mailbox_source_id.clone();
    f.service
        .draft_mirror_mark_synced(
            &id,
            &f.account.id,
            &source,
            "Drafts",
            1,
            "<a@example.com>",
            Some(10),
            Some(7),
            "2026-12-24T00:00:00.000Z",
        )
        .unwrap();
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert_eq!(job.message_id.as_deref(), Some("<a@example.com>"));
    assert_eq!(job.copy_account_id.as_deref(), Some(f.account.id.as_str()));
    assert_eq!(job.copy_mailbox_source_id.as_deref(), Some(source.as_str()));
    assert_eq!(job.copy_remote_name.as_deref(), Some("Drafts"));
    assert!(job.pending_delete_message_id.is_none());
    // Synced at the desired revision: no longer due.
    assert!(
        f.service
            .draft_mirror_due("9999-12-31T00:00:00.000Z", 10)
            .unwrap()
            .iter()
            .all(|job| job.draft_id != id)
    );

    // A new revision uploads a new Message-ID and queues the old copy with its
    // own account/source/folder identity.
    let revision = bump(&mut f.service, &id, "Second");
    f.service
        .draft_mirror_mark_synced(
            &id,
            &f.account.id,
            &source,
            "Drafts",
            revision,
            "<b@example.com>",
            Some(10),
            Some(9),
            "2026-12-24T00:00:01.000Z",
        )
        .unwrap();
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert_eq!(job.message_id.as_deref(), Some("<b@example.com>"));
    assert_eq!(
        job.pending_delete_message_id.as_deref(),
        Some("<a@example.com>")
    );
    assert_eq!(job.pending_delete_uid_validity, Some(10));
    assert_eq!(job.pending_delete_uid, Some(7));
    assert_eq!(
        job.pending_delete_account_id.as_deref(),
        Some(f.account.id.as_str())
    );
    assert_eq!(job.pending_delete_remote_name.as_deref(), Some("Drafts"));
    // Still pending while the old copy waits for deletion.
    assert!(
        f.service
            .draft_mirror_due("9999-12-31T00:00:00.000Z", 10)
            .unwrap()
            .iter()
            .any(|job| job.draft_id == id)
    );

    f.service
        .draft_mirror_clear_pending_delete(&id, "<a@example.com>", "2026-12-24T00:00:02.000Z")
        .unwrap();
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert!(job.pending_delete_message_id.is_none());
    assert!(
        f.service
            .draft_mirror_due("9999-12-31T00:00:00.000Z", 10)
            .unwrap()
            .iter()
            .all(|job| job.draft_id != id)
    );
}

#[test]
fn deleting_or_sending_a_draft_clears_desired_revision_and_copy_identity() {
    let mut f = fixture();
    let id = draft(&mut f.service, &f.account.id);
    let source = f.account.mailbox_source_id.clone();
    f.service
        .draft_mirror_mark_synced(
            &id,
            &f.account.id,
            &source,
            "Drafts",
            1,
            "<a@example.com>",
            Some(10),
            Some(7),
            "2026-12-24T00:00:00.000Z",
        )
        .unwrap();
    f.service.draft_delete(&id).unwrap();
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert_eq!(job.desired_revision, None);
    assert_eq!(job.message_id.as_deref(), Some("<a@example.com>"));

    // Removing the server copy forgets the row once the draft is gone.
    let removed = f
        .service
        .draft_mirror_clear_copy(&id, "<a@example.com>", "2026-12-24T00:00:01.000Z")
        .unwrap();
    assert!(removed);
    assert!(f.service.draft_mirror_job(&id).unwrap().is_none());
}

#[test]
fn remove_keeps_a_row_whose_desired_revision_changed_meanwhile() {
    let mut f = fixture();
    let id = draft(&mut f.service, &f.account.id);
    let revision = bump(&mut f.service, &id, "Edited");
    // The worker decided about revision 1, but revision 2 is already due.
    let removed = f.service.draft_mirror_remove(&id, Some(1)).unwrap();
    assert!(!removed);
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert_eq!(job.desired_revision, Some(revision));
    // Matching the current revision removes it.
    assert!(f.service.draft_mirror_remove(&id, Some(revision)).unwrap());
    assert!(f.service.draft_mirror_job(&id).unwrap().is_none());
}

#[test]
fn permanent_failure_blocks_retry_until_the_draft_changes() {
    let mut f = fixture();
    let id = draft(&mut f.service, &f.account.id);
    f.service
        .draft_mirror_fail(
            &id,
            "authentication",
            1,
            true,
            None,
            "2026-12-24T00:00:00.000Z",
        )
        .unwrap();
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert_eq!(job.last_error.as_deref(), Some("authentication"));
    assert!(
        f.service
            .draft_mirror_due("9999-12-31T00:00:00.000Z", 10)
            .unwrap()
            .iter()
            .all(|job| job.draft_id != id)
    );

    // Editing the draft queues it again.
    bump(&mut f.service, &id, "Changed");
    assert!(
        f.service
            .draft_mirror_due("9999-12-31T00:00:00.000Z", 10)
            .unwrap()
            .iter()
            .any(|job| job.draft_id == id)
    );
}

#[test]
fn transient_failure_waits_for_its_backoff_time() {
    let mut f = fixture();
    let id = draft(&mut f.service, &f.account.id);
    f.service
        .draft_mirror_fail(
            &id,
            "network",
            1,
            false,
            Some("2026-12-24T00:00:10.000Z"),
            "2026-12-24T00:00:00.000Z",
        )
        .unwrap();
    assert!(
        f.service
            .draft_mirror_due("2026-12-24T00:00:05.000Z", 10)
            .unwrap()
            .iter()
            .all(|job| job.draft_id != id)
    );
    assert!(
        f.service
            .draft_mirror_due("2026-12-24T00:00:10.000Z", 10)
            .unwrap()
            .iter()
            .any(|job| job.draft_id == id)
    );
}

#[test]
fn enqueue_existing_queues_old_drafts_only_when_asked() {
    let mut f = fixture();
    let id = draft(&mut f.service, &f.account.id);
    // Simulate a draft that predates the migration row.
    f.service
        .storage_mut()
        .draft_mirror_remove(&id, Some(1))
        .unwrap();
    assert!(f.service.draft_mirror_job(&id).unwrap().is_none());
    f.service
        .draft_mirror_enqueue_existing("2026-12-24T00:00:00.000Z")
        .unwrap();
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert_eq!(job.desired_revision, Some(1));
}

#[test]
fn waiting_and_reschedule_do_not_drop_the_row() {
    let mut f = fixture();
    let id = draft(&mut f.service, &f.account.id);
    f.service
        .draft_mirror_reschedule(&id, "2026-12-24T00:00:30.000Z", "2026-12-24T00:00:00.000Z")
        .unwrap();
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert_eq!(job.desired_revision, Some(1));
    assert!(
        f.service
            .draft_mirror_due("2026-12-24T00:00:10.000Z", 10)
            .unwrap()
            .iter()
            .all(|job| job.draft_id != id)
    );
    assert!(
        f.service
            .draft_mirror_due("2026-12-24T00:00:30.000Z", 10)
            .unwrap()
            .iter()
            .any(|job| job.draft_id == id)
    );
}

#[test]
fn changing_account_or_drafts_folder_queues_the_old_copy_with_its_own_identity() {
    let mut f = fixture();
    let id = draft(&mut f.service, &f.account.id);
    let source = f.account.mailbox_source_id.clone();
    f.service
        .draft_mirror_mark_synced(
            &id,
            &f.account.id,
            &source,
            "Drafts",
            1,
            "<a@example.com>",
            Some(10),
            Some(7),
            "2026-12-24T00:00:00.000Z",
        )
        .unwrap();
    // The same revision is now stored under another account / source / folder
    // (for example after moving the draft or changing the Drafts mapping).
    let revision = bump(&mut f.service, &id, "Moved");
    f.service
        .draft_mirror_mark_synced(
            &id,
            "other-account",
            "other-source",
            "[Gmail]/Drafts",
            revision,
            "<b@example.com>",
            Some(20),
            Some(3),
            "2026-12-24T00:00:01.000Z",
        )
        .unwrap();
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert_eq!(job.copy_account_id.as_deref(), Some("other-account"));
    assert_eq!(job.copy_mailbox_source_id.as_deref(), Some("other-source"));
    assert_eq!(job.copy_remote_name.as_deref(), Some("[Gmail]/Drafts"));
    // The superseded copy keeps the identity of where it actually lives.
    assert_eq!(
        job.pending_delete_message_id.as_deref(),
        Some("<a@example.com>")
    );
    assert_eq!(job.pending_delete_uid_validity, Some(10));
    assert_eq!(job.pending_delete_uid, Some(7));
    assert_eq!(
        job.pending_delete_account_id.as_deref(),
        Some(f.account.id.as_str())
    );
    assert_eq!(
        job.pending_delete_mailbox_source_id.as_deref(),
        Some(source.as_str())
    );
    assert_eq!(job.pending_delete_remote_name.as_deref(), Some("Drafts"));
}

#[test]
fn clearing_a_copy_keeps_a_row_that_still_has_a_desired_revision() {
    let mut f = fixture();
    let id = draft(&mut f.service, &f.account.id);
    let source = f.account.mailbox_source_id.clone();
    f.service
        .draft_mirror_mark_synced(
            &id,
            &f.account.id,
            &source,
            "Drafts",
            1,
            "<a@example.com>",
            Some(10),
            Some(7),
            "2026-12-24T00:00:00.000Z",
        )
        .unwrap();
    // The draft is edited while the delete runs: the newer revision must stay queued.
    let revision = bump(&mut f.service, &id, "Edited while deleting");
    let removed = f
        .service
        .draft_mirror_clear_copy(&id, "<a@example.com>", "2026-12-24T00:00:01.000Z")
        .unwrap();
    assert!(!removed);
    let job = f.service.draft_mirror_job(&id).unwrap().unwrap();
    assert!(job.message_id.is_none());
    assert_eq!(job.desired_revision, Some(revision));
    assert!(
        f.service
            .draft_mirror_due("9999-12-31T00:00:00.000Z", 10)
            .unwrap()
            .iter()
            .any(|job| job.draft_id == id)
    );
}
