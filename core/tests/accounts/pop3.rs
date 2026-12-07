//! POP3 account configuration: the stored shape, the credential pairing and
//! the mailbox-source rules. No server is involved.

use super::*;

fn pop3_config() -> Value {
    let mut value = config();
    let fields = value.as_object_mut().unwrap();
    fields.remove("imap");
    fields.remove("smtp");
    fields.insert("backend".into(), json!("pop3"));
    fields.insert(
        "pop3".into(),
        json!({
            "host":"pop3.example.com",
            "port":995,
            "tls":"implicit",
            "username":"alice-pop3"
        }),
    );
    fields.insert(
        "authentication".into(),
        json!({
            "kind":"password",
            "mode":"pop3",
            "password":{"action":"replace","value":"pop3-secret"}
        }),
    );
    value
}

fn receive_only() -> Value {
    pop3_config()
}

fn with_smtp() -> Value {
    let mut value = pop3_config();
    let fields = value.as_object_mut().unwrap();
    fields.insert(
        "smtp".into(),
        json!({"host":"smtp.example.com","port":587,"tls":"startTls","username":"alice-smtp"}),
    );
    fields["authentication"]["smtpPassword"] = json!({"action":"replace","value":"smtp-secret"});
    value
}

fn create_value(service: &mut AccountService, value: Value) -> Account {
    service
        .create(create_request(&Uuid::new_v4().to_string(), value))
        .unwrap()
}

fn field(error: AppError) -> Option<String> {
    assert_eq!(error.code, ErrorCode::Validation);
    error.field
}

#[test]
fn pop3_account_stores_the_receive_endpoint_and_the_optional_smtp_row() {
    let (directory, secrets, mut service) = setup();
    let account = create_value(&mut service, with_smtp());
    assert_eq!(
        account.connection.backend(),
        mailx_core::accounts::backend::MailBackend::Pop3
    );
    let pop3 = account.connection.pop3().unwrap();
    assert_eq!(pop3.host, "pop3.example.com");
    assert_eq!(pop3.port, 995);
    assert_eq!(pop3.username, "alice-pop3");
    // The SMTP endpoint keeps its own row and its own summary.
    assert_eq!(account.connection.smtp().unwrap().username, "alice-smtp");
    let summary = match &account.authentication {
        AccountAuthenticationSummary::Pop3(summary) => summary,
        other => panic!("unexpected authentication summary: {other:?}"),
    };
    assert_eq!(summary.pop3.id, account.authentication.receive().id);
    assert_ne!(
        summary.pop3.id,
        summary.smtp.as_ref().unwrap().id,
        "receive and send credentials must stay separate profiles"
    );
    assert!(account.can_send());

    let database = db(directory.path());
    assert_eq!(count(&database, "pop3_connections"), 1);
    assert_eq!(count(&database, "mail_connections"), 1);
    assert_eq!(count(&database, "auth_profiles"), 2);
    assert_eq!(secrets.len(), 2);

    let json = serde_json::to_value(&account).unwrap();
    assert_eq!(json["backend"], "pop3");
    assert!(json.get("imap").is_none());
    assert_eq!(json["pop3"]["username"], "alice-pop3");
    assert!(!json.to_string().contains("pop3-secret"));
    assert!(!json.to_string().contains("smtp-secret"));

    drop(service);
    let service = AccountService::open(directory.path(), secrets).unwrap();
    assert_eq!(service.get(&account.id).unwrap(), account);
}

#[test]
fn receive_only_pop3_account_has_one_credential_and_cannot_send() {
    let (directory, secrets, mut service) = setup();
    let account = create_value(&mut service, receive_only());
    assert!(!account.can_send());
    assert_eq!(
        account.connection.smtp().unwrap_err().code,
        ErrorCode::Unsupported
    );
    let summary = match &account.authentication {
        AccountAuthenticationSummary::Pop3(summary) => summary,
        other => panic!("unexpected authentication summary: {other:?}"),
    };
    assert!(summary.smtp.is_none());
    assert!(summary.pop3.credential_configured);
    // No submit credential exists, so the shared accessor reports none rather
    // than borrowing the receive one.
    assert!(!account.authentication.submit().credential_configured);

    let database = db(directory.path());
    assert_eq!(count(&database, "pop3_connections"), 1);
    assert_eq!(count(&database, "mail_connections"), 0);
    assert_eq!(count(&database, "auth_profiles"), 1);
    assert_eq!(secrets.len(), 1);
}

#[test]
fn pop3_connection_json_round_trips_and_rejects_unknown_fields() {
    let account: MailConnection = serde_json::from_value(json!({
        "backend":"pop3",
        "pop3":{"host":"pop3.example.com","port":995,"tls":"implicit","username":"alice"}
    }))
    .unwrap();
    assert!(matches!(account, MailConnection::Pop3 { smtp: None, .. }));
    let output = serde_json::to_value(&account).unwrap();
    assert_eq!(output["backend"], "pop3");
    assert!(output.get("smtp").is_none(), "absent SMTP stays absent");
    assert_eq!(
        serde_json::from_value::<MailConnection>(output).unwrap(),
        account
    );

    // A stray IMAP field cannot ride along in a POP3 object.
    let unknown = json!({
        "backend":"pop3",
        "pop3":{"host":"pop3.example.com","port":995,"tls":"implicit","username":"alice"},
        "imap":{"host":"imap.example.com","port":993,"tls":"implicit","username":"alice"}
    });
    assert!(serde_json::from_value::<MailConnection>(unknown).is_err());
    let unknown = json!({
        "backend":"pop3",
        "pop3":{"host":"pop3.example.com","port":995,"tls":"implicit","username":"alice",
                "password":"leak"}
    });
    assert!(serde_json::from_value::<MailConnection>(unknown).is_err());
}

#[test]
fn pop3_endpoint_validation_rejects_empty_host_bad_port_and_unusable_pins() {
    let (_, _, mut service) = setup();
    let cases = [
        ("pop3.host", json!({"host":"  "})),
        ("pop3.port", json!({"port":0})),
        (
            "pop3.trustedCertificate",
            json!({"tls":"none","trustedCertificate":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}),
        ),
        (
            "pop3.trustedCertificate",
            json!({"trustedCertificate":"not-a-fingerprint"}),
        ),
        (
            "pop3.trustedCertificate",
            json!({"trustedCertificate":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}),
        ),
    ];
    for (expected, patch) in cases {
        let mut value = pop3_config();
        for (key, field) in patch.as_object().unwrap() {
            value["pop3"][key] = field.clone();
        }
        let error = service
            .create(create_request(&Uuid::new_v4().to_string(), value))
            .unwrap_err();
        assert_eq!(field(error), Some(expected.to_owned()), "{patch}");
    }
}

#[test]
fn pop3_accounts_refuse_imap_shared_and_separate_credentials() {
    let (_, _, mut service) = setup();
    // A POP3 connection with IMAP's shared mode would build a profile the
    // account could not use.
    let mut value = pop3_config();
    value["authentication"] = json!({
        "kind":"password","mode":"shared","password":{"action":"replace","value":"secret"}
    });
    let error = service
        .create(create_request(&Uuid::new_v4().to_string(), value))
        .unwrap_err();
    assert_eq!(field(error), Some("authentication".into()));

    // The reverse: POP3 credentials cannot be attached to an IMAP account.
    let mut value = config();
    value["authentication"] = json!({
        "kind":"password","mode":"pop3","password":{"action":"replace","value":"secret"}
    });
    let error = service
        .create(create_request(&Uuid::new_v4().to_string(), value))
        .unwrap_err();
    assert_eq!(field(error), Some("authentication".into()));
}

#[test]
fn pop3_smtp_endpoint_and_password_must_appear_together() {
    let (_, _, mut service) = setup();
    // SMTP endpoint without its password.
    let mut value = with_smtp();
    value["authentication"]
        .as_object_mut()
        .unwrap()
        .remove("smtpPassword");
    let error = service
        .create(create_request(&Uuid::new_v4().to_string(), value))
        .unwrap_err();
    assert_eq!(field(error), Some("authentication".into()));

    // SMTP password without an SMTP endpoint.
    let mut value = pop3_config();
    value["authentication"]["smtpPassword"] = json!({"action":"replace","value":"orphan"});
    let error = service
        .create(create_request(&Uuid::new_v4().to_string(), value))
        .unwrap_err();
    assert_eq!(field(error), Some("authentication".into()));
}

#[test]
fn saved_accounts_cannot_switch_between_backends() {
    let (_, _, mut service) = setup();
    let account = create_value(&mut service, receive_only());
    let imap = config();
    let ews = {
        let mut value = imap.clone();
        let fields = value.as_object_mut().unwrap();
        fields.remove("imap");
        fields.remove("smtp");
        fields.insert("backend".into(), json!("ews"));
        fields.insert(
            "ews".into(),
            json!({"url":"https://mail.example.com/EWS/Exchange.asmx","username":"alice"}),
        );
        fields["authentication"] = json!({
            "kind":"password","mode":"shared","password":{"action":"keep"}
        });
        value
    };
    for value in [imap, ews] {
        let error = service
            .update_connection(update_request(&account, value))
            .unwrap_err();
        assert_eq!(field(error), Some("backend".into()));
    }
}

#[test]
fn changing_the_pop3_endpoint_creates_a_new_mailbox_source() {
    let (_, _, mut service) = setup();
    let account = create_value(&mut service, receive_only());
    let source = account.mailbox_source_id.clone();

    // Same endpoint and case: same source.
    let same = {
        let mut value = receive_only();
        value["authentication"]["password"] = json!({"action":"keep"});
        value
    };
    let updated = service
        .update_connection(update_request(&account, same.clone()))
        .unwrap();
    assert_eq!(updated.mailbox_source_id, source);

    // Username case is preserved and a case change is a different login.
    let mut value = same.clone();
    value["pop3"]["username"] = json!("Alice-POP3");
    let updated = service
        .update_connection(update_request(&updated, value))
        .unwrap();
    assert_eq!(updated.connection.pop3().unwrap().username, "Alice-POP3");
    assert_ne!(updated.mailbox_source_id, source);

    // A port change is a new source too.
    let source = updated.mailbox_source_id.clone();
    let mut value = same;
    value["pop3"]["username"] = json!("Alice-POP3");
    value["pop3"]["port"] = json!(110);
    let updated = service
        .update_connection(update_request(&updated, value))
        .unwrap();
    assert_ne!(updated.mailbox_source_id, source);
}

#[test]
fn a_pop3_account_keeps_every_leaving_policy_even_without_uidl() {
    // The server's UIDL support is a fact about the server, and the policy is
    // the user's choice: neither implies the other. A probe recorded
    // `supports_uidl = 0` must not stop a deleting policy from being saved.
    let (directory, _, mut service) = setup();
    let mut account = create_value(&mut service, receive_only());
    let database = db(directory.path());
    database
        .execute(
            "UPDATE pop3_connections SET supports_uidl = 0 WHERE account_id = ?1",
            params![account.id],
        )
        .unwrap();

    for (policy, days, expected_days) in [
        ("deleteAfterFetch", None, None),
        ("deleteAfterDays", Some(14), Some(14)),
        ("keepForever", None, None),
    ] {
        let value = {
            let mut value = receive_only();
            value["authentication"]["password"] = json!({"action":"keep"});
            value["pop3"]["leaveOnServer"] = json!(policy);
            if let Some(days) = days {
                value["pop3"]["leaveOnServerDays"] = json!(days);
            }
            value["pop3"]["deleteOnServerWhenDeletedLocally"] = json!(policy != "keepForever");
            value
        };
        let saved = service
            .update_connection(update_request(&account, value))
            .unwrap();
        let pop3 = saved.connection.pop3().unwrap();
        assert_eq!(pop3.leave_on_server.as_db_str(), policy);
        assert_eq!(pop3.leave_on_server_days, expected_days, "{policy}");
        // The stored row, not just the response, holds the choice.
        let stored = service.get(&saved.id).unwrap();
        let stored = stored.connection.pop3().unwrap();
        assert_eq!(stored.leave_on_server.as_db_str(), policy);
        assert_eq!(stored.leave_on_server_days, expected_days, "{policy}");
        // And the probe is still the fact the server reported.
        assert_eq!(stored.supports_uidl, Some(false), "{policy}");
        account = saved;
    }
}

#[test]
fn the_first_sync_history_option_round_trips_and_its_stamp_is_not_an_input() {
    let (_directory, _secrets, mut service) = setup();
    let mut value = receive_only();
    value["pop3"]["markHistoryReadOnFirstSync"] = json!(true);
    let account = create_value(&mut service, value.clone());
    let pop3 = account.connection.pop3().unwrap();
    assert!(pop3.mark_history_read_on_first_sync);
    // Nothing has synced yet, so the one-time option is still open.
    assert_eq!(pop3.initial_sync_completed_at, None);

    // A replayed or hostile client cannot claim the first sync already
    // happened: the stamp records the round, never the settings.
    let mut update = receive_only();
    update["authentication"]["password"] = json!({"action":"keep"});
    update["pop3"]["markHistoryReadOnFirstSync"] = json!(true);
    update["pop3"]["initialSyncCompletedAt"] = json!("2026-01-01T00:00:00Z");
    let saved = service
        .update_connection(update_request(&account, update))
        .unwrap();
    assert_eq!(
        saved.connection.pop3().unwrap().initial_sync_completed_at,
        None
    );
    // Turning it off is saved like any other choice.
    let mut off = receive_only();
    off["authentication"]["password"] = json!({"action":"keep"});
    off["pop3"]["markHistoryReadOnFirstSync"] = json!(false);
    let saved = service
        .update_connection(update_request(&saved, off))
        .unwrap();
    assert!(
        !saved
            .connection
            .pop3()
            .unwrap()
            .mark_history_read_on_first_sync
    );
}

#[test]
fn a_settings_save_keeps_the_first_sync_stamp_it_cannot_set() {
    let (directory, _secrets, mut service) = setup();
    let account = create_value(&mut service, receive_only());
    let database = db(directory.path());
    database
        .execute(
            "UPDATE pop3_connections SET initial_sync_completed_at = '2026-11-02T00:00:00Z'
             WHERE account_id = ?1",
            params![account.id],
        )
        .unwrap();

    // The stamp is written only by a sync round; a settings save carries it
    // through untouched and reports it, so the spent option stays spent.
    let mut update = receive_only();
    update["authentication"]["password"] = json!({"action":"keep"});
    update["pop3"]["markHistoryReadOnFirstSync"] = json!(true);
    let saved = service
        .update_connection(update_request(&account, update))
        .unwrap();
    assert_eq!(
        saved.connection.pop3().unwrap().initial_sync_completed_at,
        Some("2026-11-02T00:00:00Z".to_owned())
    );
    assert!(
        saved
            .connection
            .pop3()
            .unwrap()
            .mark_history_read_on_first_sync
    );

    // A new receive server is a new mailbox, where the option may apply again.
    let mut moved = receive_only();
    moved["authentication"]["password"] = json!({"action":"keep"});
    moved["pop3"]["host"] = json!("pop3.other.example.com");
    let saved = service
        .update_connection(UpdateConnectionRequest {
            confirm_authoritative_destroy: true,
            ..update_request(&saved, moved)
        })
        .unwrap();
    assert_eq!(
        saved.connection.pop3().unwrap().initial_sync_completed_at,
        None
    );
}

#[test]
fn a_new_pop3_account_gets_an_inbox_and_its_own_sent_and_trash() {
    let (_, _, mut service) = setup();
    let account = create_value(&mut service, with_smtp());
    let mut folders = service.mail_folders(&account.id).unwrap();
    folders.sort_by_key(|folder| folder.role.as_db_str());
    assert_eq!(
        folders
            .iter()
            .map(|folder| (folder.role, folder.origin))
            .collect::<Vec<_>>(),
        vec![
            (FolderRole::Inbox, FolderOrigin::Remote),
            (FolderRole::Sent, FolderOrigin::Local),
            (FolderRole::Trash, FolderOrigin::Local),
        ]
    );
    // The server Inbox is the only addressable folder: POP3 has no names.
    assert_eq!(folders[0].name, "INBOX");
    assert!(folders.iter().all(|folder| folder.selectable));
    // The server Inbox has no counts until a round stores mail in it; the
    // local folders are theirs from the start.
    assert!(!folders[0].counts_known);
    assert!(folders[1].counts_known && folders[2].counts_known);
}

#[test]
fn the_pop3_sent_and_trash_are_structural_and_cannot_be_renamed_or_deleted() {
    let (_, _, mut service) = setup();
    let account = create_value(&mut service, with_smtp());
    let folders = service.mail_folders(&account.id).unwrap();
    for folder in folders
        .iter()
        .filter(|folder| folder.origin == FolderOrigin::Local)
    {
        assert_eq!(
            service
                .rename_local_folder(&folder.id, "Renamed")
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service.delete_local_folder(&folder.id).unwrap_err().code,
            ErrorCode::Unsupported
        );
    }
    // The folders are still there, unchanged.
    let after = service.mail_folders(&account.id).unwrap();
    assert_eq!(after.len(), 3);
    assert!(after.iter().all(|folder| folder.name != "Renamed"));
}

#[test]
fn opening_the_service_repairs_a_pop3_account_whose_folders_are_missing() {
    let (directory, secrets, mut service) = setup();
    let account = create_value(&mut service, receive_only());
    {
        let database = db(directory.path());
        database.execute("DELETE FROM folder_seq", []).unwrap();
        database.execute("DELETE FROM folders", []).unwrap();
        assert_eq!(count(&database, "folders"), 0);
    }
    // The first instance holds the directory lock; a restart is a new open.
    drop(service);

    let service = AccountService::open(directory.path(), secrets).unwrap();
    let mut folders = service.mail_folders(&account.id).unwrap();
    folders.sort_by_key(|folder| folder.role.as_db_str());
    assert_eq!(folders.len(), 3);
    assert_eq!(folders[0].role, FolderRole::Inbox);
    assert_eq!(folders[1].role, FolderRole::Sent);
    assert_eq!(folders[2].role, FolderRole::Trash);
}

#[test]
fn removing_a_pop3_account_leaves_no_rows_behind() {
    let (directory, _, mut service) = setup();
    let account = create_value(&mut service, with_smtp());
    let database = db(directory.path());
    assert_eq!(count(&database, "pop3_connections"), 1);
    // A UIDL ledger row would only be written by the message work, so seed one
    // to prove the removal path clears it too.
    database
        .execute(
            "INSERT INTO pop3_uidl_state(id,account_id,mailbox_source_id,uidl,uidl_kind,state,
                first_seen_at,last_seen_at)
             VALUES (?1,?2,?3,'uidl-1','uidl','seen','t','t')",
            params![
                Uuid::new_v4().to_string(),
                account.id,
                account.mailbox_source_id
            ],
        )
        .unwrap();
    assert_eq!(count(&database, "pop3_uidl_state"), 1);
    assert_eq!(count(&database, "folders"), 3);
    assert_eq!(count(&database, "folder_seq"), 3);

    service
        .remove(RemoveAccountRequest {
            account_id: account.id.clone(),
            expected_revision: account.revision,
            confirm_authoritative_destroy: false,
        })
        .unwrap();
    for table in [
        "pop3_connections",
        "pop3_uidl_state",
        "mail_connections",
        "folders",
        "folder_seq",
    ] {
        assert_eq!(count(&database, table), 0, "{table} kept a row");
    }
}

#[test]
fn pop3_username_defaults_to_the_address_and_is_trimmed() {
    let (_, _, mut service) = setup();
    let mut value = receive_only();
    value["pop3"]["username"] = json!("  ");
    let account = create_value(&mut service, value);
    assert_eq!(
        account.connection.pop3().unwrap().username,
        "alice@example.com"
    );

    let mut value = receive_only();
    value["pop3"]["username"] = json!("\u{feff}alice ");
    let account = create_value(&mut service, value);
    assert_eq!(account.connection.pop3().unwrap().username, "alice");
}
