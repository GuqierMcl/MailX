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

#[test]
fn gmail_sibling_absorption_upgrades_partial_body_merges_caches_and_preserves_pending_flags() {
    let mut f = gmail();
    let first = id(&f, &f.inbox, 1);
    f.db.execute(
        "INSERT INTO message_provider_identities SELECT id,account_id,mailbox_source_id,'gmail_message_id','123',0 FROM messages WHERE id=?1",
        [&first],
    )
    .unwrap();
    // Source has a partial on-demand body; destination sibling in target has a full offline body.
    let partial_sha = "1111111111111111111111111111111111111111111111111111111111111111";
    let full_sha = "2222222222222222222222222222222222222222222222222222222222222222";
    f.db.execute(
        "UPDATE messages SET body_state='ready', is_read=1 WHERE id=?1",
        [&first],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, is_partial, plain_text,
            sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
         VALUES (?1, ?2, 10, 1, 'partial', '<p>partial</p>', 1, '[]', 0, 0, '2026-10-31T00:00:00.000Z')",
        params![first, partial_sha],
    )
    .unwrap();
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    arrival(&mut f);
    let other = id(&f, &f.work, 51);
    // Give `other` a full offline body, a non-zero position_version (re-archive scenario),
    // overlapping summary/translation/extraction caches, and a matching pending flag change.
    f.db.execute(
        "UPDATE messages SET body_state='ready', body_retention='pinned', is_read=1 WHERE id=?1",
        [&other],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_versions(message_id, position_version, content_version) VALUES (?1, 1, 0)",
        [&other],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, is_partial, plain_text,
            sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
         VALUES (?1, ?2, 200, 0, 'full', '<p>full</p>', 1, '[]', 0, 0, '2026-10-31T00:00:00.000Z')",
        params![other, full_sha],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO flag_changes (message_id, flag, wanted, state, attempts, created_at, updated_at, operation_version)
         VALUES (?1, 'seen', 1, 'pending', 0, 't', 't', 7)",
        [&other],
    )
    .unwrap();
    for (msg, text) in [(&first, "source-summary"), (&other, "other-summary")] {
        f.db.execute(
            "INSERT INTO message_summaries (message_id, style, language, source_sha256, prompt_version, text, created_at)
             VALUES (?1, 'brief', 'en', 'sha', 1, ?2, 't')",
            params![msg, text],
        )
        .unwrap();
        f.db.execute(
            "INSERT INTO message_translations (message_id, target_language, include_quotes, raw_sha256, sanitizer_version, segmenter_version, provider, source_language, subject, segments, partial, created_at)
             VALUES (?1, 'zh-CN', 0, 'sha', 1, 1, 'ai', 'en', 'sub', '[]', 0, 't')",
            [msg],
        )
        .unwrap();
        f.db.execute(
            "INSERT INTO message_action_extractions (message_id, source_sha256, prompt_version, items_json, updated_at)
             VALUES (?1, 'sha', 1, '[]', 't')",
            [msg],
        )
        .unwrap();
    }
    let row = confirmed_row(&mut f, 51);
    let Outcome::Confirmed(change) = f
        .service
        .storage_mut()
        .settle_move(&row, Decision::Land(51))
        .unwrap()
    else {
        panic!("expected gmail sibling absorption to confirm")
    };
    assert_eq!(change.absorbed, Some((other, 1)));
    assert_eq!(id(&f, &f.work, 51), first);
    // Full body won and displaced partial sha was retired; pinned retention was preserved.
    let (kept_sha, kept_partial, retention): (String, bool, String) =
        f.db.query_row(
            "SELECT b.raw_sha256, b.is_partial, m.body_retention
             FROM messages m JOIN message_bodies b ON b.message_id = m.id
             WHERE m.id = ?1",
            [&first],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(kept_sha, full_sha);
    assert!(!kept_partial);
    assert_eq!(retention, "pinned");
    let retired: bool = f
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM blob_retirements WHERE raw_sha256=?1 AND reason='move_absorb')",
            [partial_sha],
            |r| r.get(0),
        )
        .unwrap();
    assert!(retired);
    // Source summary kept on collision; pending flag change transferred from `other`.
    let summary_text: String =
        f.db.query_row(
            "SELECT text FROM message_summaries WHERE message_id=?1",
            [&first],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(summary_text, "source-summary");
    let pending_seen: bool = f
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM flag_changes WHERE message_id=?1 AND flag='seen' AND operation_version=7)",
            [&first],
            |r| r.get(0),
        )
        .unwrap();
    assert!(pending_seen);
}

#[test]
fn gmail_sibling_absorption_keeps_source_full_body_and_blocks_dual_action_states() {
    // Part 1: source full body beats destination partial body and retires destination sha.
    let mut f = gmail();
    let first = id(&f, &f.inbox, 1);
    f.db.execute(
        "INSERT INTO message_provider_identities SELECT id,account_id,mailbox_source_id,'gmail_message_id','123',0 FROM messages WHERE id=?1",
        [&first],
    )
    .unwrap();
    let full_sha = "3333333333333333333333333333333333333333333333333333333333333333";
    let partial_sha = "4444444444444444444444444444444444444444444444444444444444444444";
    f.db.execute(
        "UPDATE messages SET body_state='ready' WHERE id=?1",
        [&first],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, is_partial, plain_text,
            sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
         VALUES (?1, ?2, 200, 0, 'full', '<p>full</p>', 1, '[]', 0, 0, '2026-10-31T00:00:00.000Z')",
        params![first, full_sha],
    )
    .unwrap();
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    arrival(&mut f);
    let other = id(&f, &f.work, 51);
    f.db.execute(
        "UPDATE messages SET body_state='ready' WHERE id=?1",
        [&other],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, is_partial, plain_text,
            sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
         VALUES (?1, ?2, 10, 1, 'partial', '<p>partial</p>', 1, '[]', 0, 0, '2026-10-31T00:00:00.000Z')",
        params![other, partial_sha],
    )
    .unwrap();
    let row = confirmed_row(&mut f, 51);
    assert!(matches!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Confirmed(_)
    ));
    let kept_sha: String =
        f.db.query_row(
            "SELECT raw_sha256 FROM message_bodies WHERE message_id=?1",
            [&first],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kept_sha, full_sha);
    let retired: bool = f
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM blob_retirements WHERE raw_sha256=?1 AND reason='move_absorb')",
            [partial_sha],
            |r| r.get(0),
        )
        .unwrap();
    assert!(retired);

    // Part 2: conflicting user action_states on both rows conservatively stay unresolved.
    let mut f2 = gmail();
    let first2 = id(&f2, &f2.inbox, 1);
    f2.db.execute(
        "INSERT INTO message_provider_identities SELECT id,account_id,mailbox_source_id,'gmail_message_id','123',0 FROM messages WHERE id=?1",
        [&first2],
    )
    .unwrap();
    f2.db
        .execute(
            "INSERT INTO message_action_states VALUES (?1, 'k1', 'added', 't')",
            [&first2],
        )
        .unwrap();
    let target2 = f2.work.folder_id.clone();
    schedule(&mut f2, std::slice::from_ref(&first2), &target2);
    arrival(&mut f2);
    let other2 = id(&f2, &f2.work, 51);
    f2.db
        .execute(
            "INSERT INTO message_action_states VALUES (?1, 'k2', 'dismissed', 't')",
            [&other2],
        )
        .unwrap();
    let row2 = confirmed_row(&mut f2, 51);
    assert_eq!(
        f2.service
            .storage_mut()
            .settle_move(&row2, Decision::Land(51))
            .unwrap(),
        Outcome::Unresolved
    );
}

#[test]
fn gmail_sibling_absorption_protects_usable_body_clears_pending_and_keeps_action_extraction() {
    // Part 1: invalidated (`message_content_pending`) full body on target must NOT overwrite
    // source's usable ready partial body.
    let mut f = gmail();
    let first = id(&f, &f.inbox, 1);
    let partial_sha = "1111111111111111111111111111111111111111111111111111111111111111";
    let invalid_sha = "2222222222222222222222222222222222222222222222222222222222222222";
    f.db.execute(
        "INSERT INTO message_provider_identities SELECT id,account_id,mailbox_source_id,'gmail_message_id','123',0 FROM messages WHERE id=?1",
        [&first],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET body_state='ready', offline_failure='tooLarge' WHERE id=?1",
        [&first],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, is_partial, plain_text,
            sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
         VALUES (?1, ?2, 10, 1, 'partial', '<p>partial</p>', 1, '[]', 0, 0, '2026-10-31T00:00:00.000Z')",
        params![first, partial_sha],
    )
    .unwrap();
    let target = f.work.folder_id.clone();
    schedule(&mut f, std::slice::from_ref(&first), &target);
    arrival(&mut f);
    let other = id(&f, &f.work, 51);
    f.db.execute(
        "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, is_partial, plain_text,
            sanitized_html, sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
         VALUES (?1, ?2, 200, 0, 'stale', '<p>stale</p>', 2, '[]', 0, 0, '2026-10-31T00:00:00.000Z')",
        params![other, invalid_sha],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_content_pending(message_id, rebound) VALUES (?1, 0)",
        [&other],
    )
    .unwrap();
    // Source has an action extraction while target has only an action state (no extraction).
    f.db.execute(
        "INSERT INTO message_action_extractions (message_id, source_sha256, prompt_version, items_json, updated_at)
         VALUES (?1, ?2, 1, '[]', '2026-10-31T00:00:00.000Z')",
        params![first, partial_sha],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_action_states VALUES (?1, 'ics-1', 'added', 't')",
        [&other],
    )
    .unwrap();

    let row = confirmed_row(&mut f, 51);
    assert!(matches!(
        f.service
            .storage_mut()
            .settle_move(&row, Decision::Land(51))
            .unwrap(),
        Outcome::Confirmed(_)
    ));
    let (body_state, kept_sha): (String, String) = f
        .db
        .query_row(
            "SELECT m.body_state, b.raw_sha256 FROM messages m JOIN message_bodies b ON b.message_id = m.id WHERE m.id = ?1",
            [&first],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(body_state, "ready");
    assert_eq!(kept_sha, partial_sha);
    let extraction_kept: bool =
        f.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_action_extractions WHERE message_id = ?1)",
            [&first],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        extraction_kept,
        "source action extraction must not be deleted when target has no extraction"
    );
    let state_moved: bool = f
        .db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM message_action_states WHERE message_id = ?1 AND item_key = 'ics-1')",
            [&first],
            |r| r.get(0),
        )
        .unwrap();
    assert!(state_moved);
}
