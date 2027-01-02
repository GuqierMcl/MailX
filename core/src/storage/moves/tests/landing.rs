use super::*;
use crate::storage::moves::checks::Observation;

fn gmail() -> Fixture {
    let f = setup();
    f.db.execute(
        "UPDATE mail_connections SET host='imap.gmail.com' WHERE protocol='imap'",
        [],
    )
    .unwrap();
    f
}

fn tag(f: &mut Fixture, message: &str) -> String {
    let tag = f
        .service
        .create_mail_tag(&crate::mail::CreateMailTagRequest {
            name: "Important".into(),
            color: "#ff0000".into(),
        })
        .unwrap();
    f.service
        .set_email_tags(
            &crate::mail::SetEmailTagsRequest {
                undo_version: None,
                email_ids: vec![message.into()],
                add_tag_ids: vec![tag.id.clone()],
                remove_tag_ids: vec![],
            },
            false,
        )
        .unwrap();
    tag.id
}

fn arrival(f: &mut Fixture) {
    let mut copy = record(1, false);
    copy.uid = 51;
    copy.provider_identity = Some(crate::mail::compatibility::ProviderIdentity::Gmail(123));
    f.service.store_message_batch(&f.work, &[copy], 51).unwrap();
}

#[test]
fn original_record_keeps_its_local_tag_when_absorbing_a_numbered_target() {
    let mut f = gmail();
    let first = id(&f, &f.inbox, 1);
    let label = tag(&mut f, &first);
    let visible = |f: &Fixture| {
        f.service
            .get_email(&first)
            .unwrap()
            .summary
            .tag_ids
            .contains(&label)
    };
    assert!(visible(&f));
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    arrival(&mut f);
    let row = confirmed_row(&mut f, 51);
    assert!(matches!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Confirmed(_)
    ));
    assert!(visible(&f));
    f = super::verification::reopen(f);
    assert!(visible(&f));
    assert_eq!(id(&f, &f.work, 51), first);
}

#[test]
fn verified_landing_clears_archive_using_the_same_final_identity_as_direct_landing() {
    for late in [false, true] {
        let mut f = gmail();
        f.db.execute("INSERT INTO message_provider_identities SELECT id,account_id,mailbox_source_id,'gmail_message_id','123',0 FROM messages WHERE uid=50",[]).unwrap();
        let source = id(&f, &f.work, 50);
        f.db.execute("INSERT INTO message_archives(account_id,mailbox_source_id,archive_key,archived_at) SELECT account_id,mailbox_source_id,archive_key,'2026-10-30T00:00:00.000Z' FROM messages JOIN organization_keys ON message_id=id WHERE id=?",[&source]).unwrap();
        let target = f.inbox.folder_id.clone();
        schedule(&mut f, std::slice::from_ref(&source), &target);
        let row = confirmed_row(&mut f, 51);
        if late {
            f.db.execute(
                "DELETE FROM folder_sync_cursors WHERE folder_id=?1",
                [&target],
            )
            .unwrap();
        }
        let mut outcome = f
            .service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap();
        if late {
            assert_eq!(outcome, Outcome::Pending);
            f.service.ensure_generation(&f.inbox, "2026-09-01").unwrap();
            let check = checks(&f).pop().unwrap();
            outcome = f
                .service
                .storage_mut()
                .finish_move_check(
                    &check,
                    Observation::SourceAbsent {
                        target_verified: true,
                    },
                )
                .unwrap();
        }
        assert!(matches!(outcome, Outcome::Confirmed(_)));
        let summary = f.service.get_email(&source).unwrap().summary;
        assert_eq!(summary.folder_id, target);
        assert!(!summary.archived);
        assert!(listed(&f, &f.inbox).contains(&"Subject 50".to_string()));
    }
}

#[test]
fn repair_reconnects_only_the_exact_record_with_a_number_and_a_local_decision() {
    let mut f = gmail();
    let first = id(&f, &f.inbox, 1);
    let label = tag(&mut f, &first);
    f.db.execute("INSERT INTO message_provider_identities SELECT id,account_id,mailbox_source_id,'gmail_message_id','123',0 FROM messages WHERE uid IN (1,50)",[]).unwrap();
    let visible = |f: &Fixture, message: &str| {
        f.service
            .get_email(message)
            .unwrap()
            .summary
            .tag_ids
            .contains(&label)
    };
    assert!(!visible(&f, &first));
    while f
        .service
        .storage_mut()
        .repair_organization(std::time::Duration::from_millis(15))
        .unwrap()
        .is_some()
    {}
    assert!(visible(&f, &first));
    assert!(!visible(&f, &id(&f, &f.work, 50)));
}

#[test]
fn conflicting_organization_keeps_both_positions_for_verification() {
    let mut f = gmail();
    let first = id(&f, &f.inbox, 1);
    tag(&mut f, &first);
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    arrival(&mut f);
    let other = id(&f, &f.work, 51);
    f.db.execute("INSERT INTO message_archives(account_id,mailbox_source_id,archive_key,archived_at) SELECT account_id,mailbox_source_id,archive_key,'t' FROM messages JOIN organization_keys ON message_id=id WHERE id=?",[&other]).unwrap();
    let row = confirmed_row(&mut f, 51);
    assert_eq!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Unresolved
    );
    assert_eq!(id(&f, &f.work, 51), other);
    assert_eq!(id(&f, &f.inbox, 1), first);
}

#[test]
fn repair_never_hides_a_numbered_removal_with_an_older_record_tag() {
    let mut f = gmail();
    let first = id(&f, &f.inbox, 1);
    let label = tag(&mut f, &first);
    f.db.execute("INSERT INTO message_provider_identities SELECT id,account_id,mailbox_source_id,'gmail_message_id','123',0 FROM messages WHERE uid=1",[]).unwrap();
    f.service
        .set_email_tags(
            &crate::mail::SetEmailTagsRequest {
                undo_version: None,
                email_ids: vec![first.clone()],
                add_tag_ids: vec![label.clone()],
                remove_tag_ids: vec![],
            },
            false,
        )
        .unwrap();
    f.service
        .set_email_tags(
            &crate::mail::SetEmailTagsRequest {
                undo_version: None,
                email_ids: vec![first.clone()],
                add_tag_ids: vec![],
                remove_tag_ids: vec![label.clone()],
            },
            false,
        )
        .unwrap();
    while f
        .service
        .storage_mut()
        .repair_organization(std::time::Duration::from_millis(15))
        .unwrap()
        .is_some()
    {}
    f = super::verification::reopen(f);
    assert!(
        !f.service
            .get_email(&first)
            .unwrap()
            .summary
            .tag_ids
            .contains(&label)
    );
}

#[test]
fn landing_failure_rolls_back_the_receipt_position_and_archive_together() {
    let mut f = gmail();
    let source = id(&f, &f.work, 50);
    f.db.execute("INSERT INTO message_archives(account_id,mailbox_source_id,archive_key,archived_at) SELECT account_id,mailbox_source_id,'i:'||id,'t' FROM messages WHERE id=?",[&source]).unwrap();
    let target = f.inbox.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&source), &target);
    let row = confirmed_row(&mut f, 51);
    f.db.execute_batch("CREATE TRIGGER fail_landing BEFORE DELETE ON message_archives BEGIN SELECT RAISE(ABORT,'landing'); END;").unwrap();
    assert!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .is_err()
    );
    assert_eq!(id(&f, &f.work, 50), source);
    f.db.execute_batch("DROP TRIGGER fail_landing").unwrap();
    assert!(matches!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Confirmed(_)
    ));
    assert!(!f.service.get_email(&source).unwrap().summary.archived);
}

fn first_page(f: &Fixture) -> EmailListQuery {
    let mut q = EmailListQuery {
        account_ids: Some(vec![f.inbox.account_id.clone()]),
        limit: Some(1),
        ..Default::default()
    };
    let page = f.service.list_emails(&q).unwrap();
    assert_eq!(page.items[0].id, id(f, &f.work, 50));
    q.cursor = Some(page.next_cursor.unwrap());
    q
}
fn prepare_groups(f: &Fixture, numbers: &str) {
    f.db.execute("UPDATE messages SET received_at=CASE uid WHEN 50 THEN '2026-10-20T09:00:00.000Z' WHEN 1 THEN '2026-10-19T09:00:00.000Z' ELSE '2026-10-01T00:00:00.000Z' END",[]).unwrap();
    f.db.execute("INSERT INTO message_provider_identities SELECT id,account_id,mailbox_source_id,'gmail_message_id','123',0 FROM messages WHERE uid IN (SELECT value FROM json_each(?1))",[numbers]).unwrap();
}
fn expect_regroup(f: &Fixture, q: &EmailListQuery) {
    assert_eq!(
        f.db.query_row("SELECT count(*) FROM label_display_links", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert!(
        matches!(f.service.list_emails(q),Err(e) if e.field.as_deref()==Some("cursorGrouping"))
    );
}

#[test]
fn release_of_isolation_invalidates_the_cursor_of_a_different_label() {
    let mut f = gmail();
    prepare_groups(&f, "[1,50]");
    let a = id(&f, &f.inbox, 1);
    enter_recovery(&mut f, &a);
    let q = first_page(&f);
    let check = checks(&f).pop().unwrap();
    assert_eq!(
        f.service
            .storage_mut()
            .finish_move_check(&check, Observation::SourceUsable)
            .unwrap(),
        Outcome::Returned
    );
    expect_regroup(&f, &q);
}

#[test]
fn removal_of_last_numbered_header_restores_a_legacy_group() {
    for sql in [
        "DELETE FROM messages WHERE uid=2",
        "UPDATE messages SET remote_state='deleted' WHERE uid=2",
    ] {
        let f = gmail();
        f.db.execute(
            "UPDATE messages SET message_id_header='shared' WHERE uid IN(1,2,50)",
            [],
        )
        .unwrap();
        prepare_groups(&f, "[2]");
        let q = first_page(&f);
        f.db.execute(sql, []).unwrap();
        expect_regroup(&f, &q);
    }
}

#[test]
fn removing_a_duplicate_in_the_same_folder_restores_other_labels() {
    let f = gmail();
    prepare_groups(&f, "[1,2,50]");
    let q = first_page(&f);
    f.db.execute("DELETE FROM messages WHERE uid=2", [])
        .unwrap();
    expect_regroup(&f, &q);
}

#[test]
fn numbered_barrier_must_be_the_last_one_and_have_two_other_folders() {
    let mut f = gmail();
    f.db.execute("UPDATE messages SET message_id_header='shared'", [])
        .unwrap();
    prepare_groups(&f, "[2]");
    f.db.execute("INSERT INTO message_provider_identities SELECT id,account_id,mailbox_source_id,'gmail_message_id','321',0 FROM messages WHERE uid=3",[]).unwrap();
    let q = first_page(&f);
    f.db.execute("UPDATE messages SET remote_state='deleted' WHERE uid=2", [])
        .unwrap();
    assert!(f.service.list_emails(&q).is_ok());
    f.db.execute("UPDATE messages SET remote_state='deleted' WHERE uid=3", [])
        .unwrap();
    expect_regroup(&f, &q);
    f.service
        .store_message_batch(&f.inbox, &[record(4, false)], 4)
        .unwrap();
    let mut fresh = q.clone();
    fresh.cursor = None;
    fresh.cursor = Some(f.service.list_emails(&fresh).unwrap().next_cursor.unwrap());
    f.db.execute("UPDATE messages SET remote_state='present' WHERE uid=2", [])
        .unwrap();
    assert!(
        matches!(f.service.list_emails(&fresh),Err(e) if e.field.as_deref()==Some("cursorGrouping"))
    );
}

#[test]
fn record_tag_survives_disambiguation_and_restart() {
    let mut f = gmail();
    prepare_groups(&f, "[1,2,50]");
    while f
        .service
        .storage_mut()
        .repair_organization(std::time::Duration::from_millis(15))
        .unwrap()
        .is_some()
    {}
    let a = id(&f, &f.inbox, 1);
    let label = tag(&mut f, &a);
    let visible = |f: &Fixture| {
        f.service
            .get_email(&a)
            .unwrap()
            .summary
            .tag_ids
            .contains(&label)
    };
    assert!(visible(&f));
    let before = crate::storage::organization::key(&f.db, &a).unwrap();
    f.service.mark_deleted(&f.inbox, &[2]).unwrap();
    let after = crate::storage::organization::key(&f.db, &a).unwrap();
    let shown = visible(&f);
    f = super::verification::reopen(f);
    let reopened = visible(&f);
    assert_eq!(before, after);
    assert!(shown && reopened);
    let other = id(&f, &f.work, 50);
    assert!(
        !f.service
            .get_email(&other)
            .unwrap()
            .summary
            .tag_ids
            .contains(&label)
    );
}
