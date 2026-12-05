use super::*;
use serde_json::Value;

fn folder(s: &AccountService, account: &str, name: &str, role: &str, selectable: bool) -> String {
    let fid = id();
    s.storage
        .db
        .execute(
            "INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,
             attributes,total_count,unread_count,synced_at)
         SELECT ?1,id,mailbox_source_id,?3,?3,?4,?5,'[]',0,0,'' FROM accounts WHERE id=?2",
            rusqlite::params![fid, account, name, role, selectable],
        )
        .unwrap();
    fid
}

fn set_primary(
    s: &mut AccountService,
    account: &str,
    target: Value,
) -> Result<Option<String>, AppError> {
    let mut request = json!({"accountId":account});
    request
        .as_object_mut()
        .unwrap()
        .extend(target.as_object().unwrap().clone());
    Ok(
        s.identity_save_primary(serde_json::from_value(request).unwrap())?
            .into_iter()
            .find(|i| i.account_id == account && i.is_primary)
            .unwrap()
            .sent_folder,
    )
}

fn queue_from(s: &mut AccountService, account: &str, sender: Option<&str>) -> OutboxItem {
    let d = s
        .draft_create(
            serde_json::from_value(json!({
                "accountId":account, "senderAddress":sender, "to":[{"address":"to@example.org"}],
                "subject":"copy", "cc":[], "bcc":[], "bodyHtml":"copy", "clientMutationId":id()
            }))
            .unwrap(),
            "",
            crate::DraftOrigin::User,
        )
        .unwrap();
    s.queue_send(&request(&d), 0, t0()).unwrap().0
}

fn target(s: &AccountService, item: &OutboxItem) -> Option<String> {
    s.storage
        .db
        .query_row(
            "SELECT copy_folder_id FROM outbox WHERE id=?1",
            [&item.id],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn identity_folders_validate_account_source_role_and_selectability_and_support_keep_and_clear() {
    let directory = TempDir::new().unwrap();
    let mut s = service(&directory);
    let a = account(&mut s, "me@example.test");
    let b = account(&mut s, "other@example.test");
    let eligible = folder(&s, &a, "all mail", "archive", true);
    let stale = folder(&s, &a, "old", "other", true);
    s.storage
        .db
        .execute(
            "UPDATE folders SET mailbox_source_id='old' WHERE id=?1",
            [&stale],
        )
        .unwrap();
    for bad in [
        id(),
        folder(&s, &b, "elsewhere", "sent", true),
        stale,
        folder(&s, &a, "parent", "other", false),
        folder(&s, &a, "trash", "trash", true),
        folder(&s, &a, "junk", "junk", true),
    ] {
        let error = set_primary(&mut s, &a, json!({"sentFolder":bad})).unwrap_err();
        assert_eq!(error, AppError::validation("sentFolder"));
        let error = s
            .identity_save(
                serde_json::from_value(
                    json!({"accountId":a,"address":"alias@example.test","sentFolder":bad}),
                )
                .unwrap(),
            )
            .unwrap_err();
        assert_eq!(error, AppError::validation("sentFolder"));
    }
    assert_eq!(
        set_primary(&mut s, &a, json!({"sentFolder":eligible}))
            .unwrap()
            .as_deref(),
        Some(eligible.as_str())
    );
    assert_eq!(
        set_primary(&mut s, &a, json!({})).unwrap().as_deref(),
        Some(eligible.as_str())
    );
    assert_eq!(
        set_primary(&mut s, &a, json!({"sentFolder":null})).unwrap(),
        None
    );

    let mut req = json!({"accountId":a,"address":"alias@example.test","sentFolder":eligible});
    let alias = s
        .identity_save(serde_json::from_value(req.clone()).unwrap())
        .unwrap()
        .into_iter()
        .find(|i| !i.is_primary)
        .unwrap();
    assert_eq!(alias.sent_folder.as_deref(), Some(eligible.as_str()));
    req["id"] = json!(alias.id);
    req.as_object_mut().unwrap().remove("sentFolder");
    for expected in [Some(eligible.as_str()), None] {
        if expected.is_none() {
            req["sentFolder"] = Value::Null;
        }
        let saved = s
            .identity_save(serde_json::from_value(req.clone()).unwrap())
            .unwrap();
        assert_eq!(
            saved
                .into_iter()
                .find(|i| i.id == alias.id)
                .unwrap()
                .sent_folder
                .as_deref(),
            expected
        );
    }
}

#[test]
fn queue_freezes_imap_target_and_preserves_it_after_alias_deletion() {
    let directory = TempDir::new().unwrap();
    let mut s = service(&directory);
    let a = account(&mut s, "me@example.test");
    let implicit = queue_from(&mut s, &a, None);
    assert_eq!(implicit.copy_status, SentCopyStatus::NotNeeded);
    assert!(target(&s, &implicit).is_none());
    let custom = folder(&s, &a, "Receipts", "other", true);
    s.storage
        .db
        .execute("UPDATE folders SET uid_validity=123 WHERE id=?1", [&custom])
        .unwrap();
    set_primary(&mut s, &a, json!({"sentFolder":custom})).unwrap();
    let explicit = queue_from(&mut s, &a, None);
    assert_eq!(explicit.copy_status, SentCopyStatus::Pending);
    assert_eq!(target(&s, &explicit).as_deref(), Some(custom.as_str()));
    let frozen: (String, u32) = s
        .storage
        .db
        .query_row(
            "SELECT copy_remote_name, copy_target_uid_validity FROM outbox WHERE id=?1",
            [&explicit.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(frozen, ("Receipts".to_owned(), 123));

    let mut alias_request = json!({"accountId":a,"address":"*@work.test"});
    let alias = s
        .identity_save(serde_json::from_value(alias_request.clone()).unwrap())
        .unwrap()
        .into_iter()
        .find_map(|i| i.id)
        .unwrap();
    s.identity_save_smtp(serde_json::from_value(json!({
        "accountId":a,"identityId":alias,"smtp":{"host":"smtp.work.test","port":465,"username":"me","tls":"implicit"},
        "password":{"action":"replace","value":"alias-password"}
    })).unwrap()).unwrap();
    let missing = queue_from(&mut s, &a, Some("desk@work.test"));
    assert_eq!(missing.copy_status, SentCopyStatus::Failed);
    assert_eq!(missing.copy_error.as_deref(), Some("noFolder"));
    let sent = folder(&s, &a, "Sent", "sent", true);
    let default_sent = queue_from(&mut s, &a, Some("desk@work.test"));
    assert_eq!(default_sent.copy_status, SentCopyStatus::Pending);
    assert_eq!(target(&s, &default_sent).as_deref(), Some(sent.as_str()));
    alias_request["id"] = json!(alias);
    alias_request["sentFolder"] = json!(custom);
    s.identity_save(serde_json::from_value(alias_request).unwrap())
        .unwrap();
    let chosen = queue_from(&mut s, &a, Some("desk@work.test"));
    assert_eq!(chosen.copy_status, SentCopyStatus::Pending);
    s.identity_delete(&alias).unwrap();
    assert_eq!(target(&s, &chosen).as_deref(), Some(custom.as_str()));
}

#[test]
fn retry_of_unknown_delivery_keeps_the_frozen_copy_destination() {
    let directory = TempDir::new().unwrap();
    let mut s = service(&directory);
    let a = account(&mut s, "me@example.test");
    let fid = folder(&s, &a, "Filed", "other", true);
    set_primary(&mut s, &a, json!({"sentFolder":fid})).unwrap();
    let original = queue_from(&mut s, &a, None);
    assert!(is_job(&s.outbox_step(&a, t0(), None).unwrap()));
    s.outbox_unknown(&original.id, &OutboxError::reason("unknown"), t0())
        .unwrap()
        .unwrap();
    set_primary(&mut s, &a, json!({"sentFolder":null})).unwrap();
    let resent = s
        .resolve_unknown(
            &ResolveUnknownRequest {
                id: original.id,
                resolution: UnknownResolution::Resend,
                client_mutation_id: id(),
            },
            t0(),
        )
        .unwrap()
        .unwrap()
        .item;
    assert_eq!(resent.copy_status, SentCopyStatus::Pending);
    assert_eq!(target(&s, &resent).as_deref(), Some(fid.as_str()));
}

#[test]
fn ews_send_plan_uses_remote_id_of_frozen_folder_and_refuses_a_lost_target() {
    use crate::accounts::sync_plan::SubmitPlan;
    let directory = TempDir::new().unwrap();
    let mut s = service(&directory);
    let a = s.create(serde_json::from_value(json!({"requestId":id(),"config":{
        "displayName":"Exchange","emailAddress":"me@example.test","providerId":"exchange-self-hosted",
        "backend":"ews","ews":{"url":"https://mail.example.com/EWS/Exchange.asmx","username":"me"},
        "authentication":{"kind":"password","mode":"shared","password":{"action":"replace","value":"secret"}},
        "route":{"kind":"direct"}
    }})).unwrap()).unwrap().id;
    let default = queue_from(&mut s, &a, None);
    assert_eq!(default.copy_status, SentCopyStatus::NotNeeded);
    assert!(matches!(
        s.submit_plan(&a, &default.sender_email_address, &default.id),
        Ok(SubmitPlan::Ews {
            saved_folder: None,
            ..
        })
    ));
    let fid = folder(&s, &a, "ews-remote-token", "other", true);
    set_primary(&mut s, &a, json!({"sentFolder":fid})).unwrap();
    let chosen = queue_from(&mut s, &a, None);
    set_primary(&mut s, &a, json!({"sentFolder":null})).unwrap();
    assert_eq!(chosen.copy_status, SentCopyStatus::NotNeeded);
    assert!(
        matches!(s.submit_plan(&a,&chosen.sender_email_address,&chosen.id), Ok(SubmitPlan::Ews { saved_folder: Some(id), .. }) if id=="ews-remote-token")
    );
    s.storage
        .db
        .execute("DELETE FROM folders WHERE id=?1", [fid])
        .unwrap();
    assert!(
        matches!(s.submit_plan(&a,&chosen.sender_email_address,&chosen.id), Err(PlanError::Account(e)) if e == AppError::validation("sentFolder"))
    );

    // Trusting a rejected certificate is not a mailbox switch.
    let before = s.get(&a).unwrap();
    let trusted = s.update_connection(serde_json::from_value(json!({
        "accountId":a, "expectedRevision":before.revision, "connection":{
            "emailAddress":"me@example.test","providerId":"exchange-self-hosted","backend":"ews",
            "ews":{"url":"https://mail.example.com/EWS/Exchange.asmx","username":"me",
                   "trustedCertificate":"ab".repeat(32)},
            "authentication":{"kind":"password","mode":"shared","password":{"action":"keep"}},
            "route":{"kind":"direct"}
        }
    })).unwrap()).unwrap();
    assert_eq!(trusted.mailbox_source_id, before.mailbox_source_id);

    // A different server is a mailbox switch: the frozen folder token no longer applies.
    let before = s.get(&a).unwrap();
    let updated = s.update_connection(serde_json::from_value(json!({
        "accountId":a, "expectedRevision":before.revision, "connection":{
            "emailAddress":"me@example.test","providerId":"exchange-self-hosted","backend":"ews",
            "ews":{"url":"https://mail2.example.com/EWS/Exchange.asmx","username":"me",
                   "trustedCertificate":"ab".repeat(32)},
            "authentication":{"kind":"password","mode":"shared","password":{"action":"replace","value":"secret2"}},
            "route":{"kind":"direct"}
        }
    })).unwrap()).unwrap();
    assert_ne!(updated.mailbox_source_id, before.mailbox_source_id);
    assert!(matches!(
        s.submit_plan(&a, &default.sender_email_address, &default.id),
        Ok(SubmitPlan::Ews {
            saved_folder: None,
            ..
        })
    ));
    assert!(
        matches!(s.submit_plan(&a,&chosen.sender_email_address,&chosen.id),
        Err(PlanError::Account(e)) if e.code == ErrorCode::SenderUnavailable)
    );
}
