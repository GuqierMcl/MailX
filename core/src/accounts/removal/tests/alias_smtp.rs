use super::*;
use crate::{CredentialTrust, IdentitySmtpTarget, SaveIdentitySmtpRequest};

fn add_alias(service: &mut AccountService, account: &str, address: &str) -> String {
    service
        .identity_save(
            serde_json::from_value(json!({"accountId":account,"address":address})).unwrap(),
        )
        .unwrap()
        .into_iter()
        .find(|i| i.account_id == account && i.address == address)
        .unwrap()
        .id
        .unwrap()
}

fn save(account: &str, alias: &str, value: Option<&str>) -> SaveIdentitySmtpRequest {
    let password = match value {
        Some(secret) => json!({"action":"replace","value":secret}),
        None => json!({"action":"keep"}),
    };
    serde_json::from_value(json!({
        "accountId": account, "identityId": alias, "password":password,
        "smtp":{"host":" Relay.Example.Test. ","port":465,"tls":"implicit","username":" "}
    }))
    .unwrap()
}

fn key(f: &Fixture, alias: &str) -> String {
    f.service
        .storage
        .alias_smtp(alias)
        .unwrap()
        .unwrap()
        .1
        .secret_ref
}

#[test]
fn alias_password_rotation_survives_account_edits_and_removal_reclaims_only_its_secret() {
    let mut f = setup();
    let alias = add_alias(&mut f.service, &f.account.id, "*@team.test");
    let create = save(&f.account.id, &alias, Some("relay-password-1"));
    let identities = f.service.identity_save_smtp(create).unwrap();
    let summary = identities
        .iter()
        .find(|i| i.id.as_ref() == Some(&alias))
        .unwrap()
        .smtp
        .as_ref()
        .unwrap();
    assert_eq!(summary.connection.host, "relay.example.test");
    assert_eq!(summary.connection.username, "*@team.test");
    assert_eq!(summary.trust, CredentialTrust::Trusted);
    assert!(summary.password_configured);
    let first = key(&f, &alias);
    let wire = serde_json::to_string(&identities).unwrap();
    assert!(!wire.contains("relay-password-1") && !wire.contains(&first));
    f.service
        .identity_save_smtp(save(&f.account.id, &alias, None))
        .unwrap();
    assert_eq!(key(&f, &alias), first);
    f.service
        .update_connection(connection_update(
            &f.account.id,
            f.account.revision,
            config(json!({"kind":"inherit"})),
        ))
        .unwrap();
    assert_eq!(key(&f, &alias), first);
    f.service
        .identity_save_smtp(save(&f.account.id, &alias, Some("relay-password-2")))
        .unwrap();
    let second = key(&f, &alias);
    assert_ne!(first, second);
    assert!(f.secrets.get(&first).unwrap().is_none());
    assert_eq!(
        f.secrets.get(&second).unwrap().unwrap().expose_secret(),
        "relay-password-2"
    );
    let target = IdentitySmtpTarget {
        account_id: f.account.id.clone(),
        identity_id: alias,
    };
    for _ in 0..2 {
        f.service.identity_remove_smtp(target.clone()).unwrap();
    }
    assert!(f.secrets.get(&second).unwrap().is_none());
    assert_eq!(f.secrets.0.lock().unwrap().entries.len(), 1);
}

#[test]
fn locked_keychain_does_not_hide_a_committed_removal_when_another_alias_has_a_server() {
    let mut f = setup();
    let remove = add_alias(&mut f.service, &f.account.id, "first@example.test");
    let retain = add_alias(&mut f.service, &f.account.id, "second@example.test");
    for alias in [&remove, &retain] {
        f.service
            .identity_save_smtp(save(&f.account.id, alias, Some("alias-secret")))
            .unwrap();
    }
    f.secrets.0.lock().unwrap().locked = true;
    let identities = f
        .service
        .identity_remove_smtp(IdentitySmtpTarget {
            account_id: f.account.id.clone(),
            identity_id: remove.clone(),
        })
        .unwrap();
    assert!(
        identities
            .iter()
            .find(|i| i.id.as_ref() == Some(&remove))
            .unwrap()
            .smtp
            .is_none()
    );
    assert!(
        identities
            .iter()
            .find(|i| i.id.as_ref() == Some(&retain))
            .unwrap()
            .smtp
            .as_ref()
            .unwrap()
            .password_configured
    );
    assert!(f.service.identities_list().is_err());
    f.secrets.0.lock().unwrap().locked = false;
    assert_eq!(f.service.identities_list().unwrap(), identities);
}

#[test]
fn alias_secret_missing_is_reported_in_summary_and_cannot_be_kept() {
    let mut f = setup();
    let alias = add_alias(&mut f.service, &f.account.id, "sales@example.test");
    f.service
        .identity_save_smtp(save(&f.account.id, &alias, Some("secret")))
        .unwrap();
    f.secrets.delete(&key(&f, &alias)).unwrap();
    assert!(
        !f.service
            .identities_list()
            .unwrap()
            .into_iter()
            .find_map(|i| i.smtp)
            .unwrap()
            .password_configured
    );
    assert_eq!(
        f.service
            .identity_save_smtp(save(&f.account.id, &alias, None))
            .unwrap_err()
            .code,
        ErrorCode::SecretMissing
    );
}

#[test]
fn alias_endpoint_validates_fields_and_keeps_trust_bound_to_the_credential_recipient() {
    use crate::TlsMode;
    let mut f = setup();
    let alias = add_alias(&mut f.service, &f.account.id, "sales@example.test");
    let mut req = save(&f.account.id, &alias, Some("new-credential"));
    let mut invalid = vec![
        (save(&f.account.id, &alias, None), "password"),
        (save(&f.account.id, &alias, Some("****")), "password"),
    ];
    for field in [
        "smtp.host",
        "smtp.port",
        "smtp.username",
        "smtp.trustedCertificate",
        "accountId",
        "identityId",
    ] {
        let mut bad = req.clone();
        match field {
            "smtp.host" => bad.smtp.host = "bad host".into(),
            "smtp.port" => bad.smtp.port = 0,
            "smtp.username" => bad.smtp.username = "a\nb".into(),
            "smtp.trustedCertificate" => bad.smtp.trusted_certificate = Some("bogus".into()),
            "accountId" => bad.account_id = "bogus".into(),
            _ => bad.identity_id = f.account.id.clone(),
        }
        invalid.push((bad, field));
    }
    for (bad, field) in invalid {
        let error = f.service.identity_save_smtp(bad).unwrap_err();
        assert_eq!(error.field.as_deref(), Some(field));
        assert_eq!(error.code, ErrorCode::Validation);
    }
    req.smtp.trusted_certificate = Some("ab".repeat(32));
    let mut plain = req.clone();
    plain.smtp.tls = TlsMode::Plaintext;
    assert_eq!(
        f.service
            .identity_save_smtp(plain)
            .unwrap_err()
            .field
            .as_deref(),
        Some("smtp.trustedCertificate")
    );
    f.service.identity_save_smtp(req.clone()).unwrap();
    for field in ["host", "port", "tls"] {
        let mut stale = req.clone();
        match field {
            "host" => stale.smtp.host = "other.test".into(),
            "port" => stale.smtp.port = 587,
            _ => stale.smtp.tls = TlsMode::StartTls,
        }
        assert_eq!(
            f.service
                .identity_save_smtp(stale)
                .unwrap_err()
                .field
                .as_deref(),
            Some("smtp.trustedCertificate")
        );
    }
    let mut changed = save(&f.account.id, &alias, None);
    changed.smtp.host = "other.test".into();
    let view = f
        .service
        .identity_save_smtp(changed)
        .unwrap()
        .into_iter()
        .find_map(|i| i.smtp)
        .unwrap();
    assert_eq!(view.trust, CredentialTrust::NeedsConfirmation);
    assert!(view.connection.trusted_certificate.is_none());
    let mut account = config(json!({"kind":"direct"}));
    account["emailAddress"] = json!("sales@example.test");
    f.service
        .update_connection(connection_update(
            &f.account.id,
            f.account.revision,
            account,
        ))
        .unwrap();
    assert_eq!(
        f.service.identity_save_smtp(req).unwrap_err().code,
        ErrorCode::NotFound
    );
}

#[test]
fn exchange_and_cross_account_aliases_cannot_configure_smtp() {
    let mut f = setup();
    let mut value = config(json!({"kind":"direct"}));
    let obj = value.as_object_mut().unwrap();
    obj.remove("imap");
    obj.remove("smtp");
    obj.insert("backend".into(), json!("ews"));
    obj.insert(
        "ews".into(),
        json!({"url":"https://example.test/EWS/Exchange.asmx","username":"alice"}),
    );
    let ews = f.service.create(create_request(&id(), value)).unwrap();
    let alias = add_alias(&mut f.service, &ews.id, "ews@example.test");
    assert_eq!(
        f.service
            .identity_save_smtp(save(&ews.id, &alias, Some("secret")))
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        f.service
            .identity_save_smtp(save(&f.account.id, &alias, Some("secret")))
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

#[test]
fn recovery_commits_complete_alias_writes_and_discards_incomplete_rotations() {
    for complete in [true, false] {
        let mut f = setup();
        let alias = add_alias(&mut f.service, &f.account.id, "reply@example.test");
        f.service
            .identity_save_smtp(save(&f.account.id, &alias, Some("old")))
            .unwrap();
        let old = key(&f, &alias);
        f.secrets.0.lock().unwrap().fail_set_after_write = true;
        f.service
            .identity_save_smtp(save(&f.account.id, &alias, Some("rotated")))
            .unwrap_err();
        assert_eq!(key(&f, &alias), old);
        let pending = f.service.storage.journals().unwrap().pop().unwrap();
        assert_eq!(pending.new_refs.len(), 1);
        let new = &pending.new_refs[0];
        if !complete {
            f.secrets.delete(new).unwrap();
        }
        drop(f.service);
        f.service = AccountService::open(f.directory.path(), f.secrets.clone()).unwrap();
        assert_eq!(&key(&f, &alias), if complete { new } else { &old });
        assert_eq!(f.secrets.get(&old).unwrap().is_some(), !complete);
        assert!(f.service.storage.journals().unwrap().is_empty());
        assert_eq!(f.secrets.0.lock().unwrap().entries.len(), 2);
    }
}

#[test]
fn applied_rotation_retries_cleanup_after_a_lost_keychain_delete_response() {
    let mut f = setup();
    let alias = add_alias(&mut f.service, &f.account.id, "reply@example.test");
    f.service
        .identity_save_smtp(save(&f.account.id, &alias, Some("old")))
        .unwrap();
    let old = key(&f, &alias);
    f.secrets.0.lock().unwrap().fail_delete_after_write = true;
    f.service
        .identity_save_smtp(save(&f.account.id, &alias, Some("new")))
        .unwrap();
    let current = key(&f, &alias);
    let journal = f.service.storage.journals().unwrap().pop().unwrap();
    assert!(journal.applied);
    assert_eq!(journal.retired_refs, [old]);
    drop(f.service);
    f.secrets.0.lock().unwrap().fail_delete_after_write = false;
    f.service = AccountService::open(f.directory.path(), f.secrets.clone()).unwrap();
    assert_eq!(key(&f, &alias), current);
    assert_eq!(
        f.secrets.get(&current).unwrap().unwrap().expose_secret(),
        "new"
    );
    assert!(f.service.storage.journals().unwrap().is_empty());
}

#[test]
fn deleting_endpoint_alias_or_account_retires_pending_alias_writes_even_when_keychain_is_locked() {
    for scope in ["endpoint", "alias", "account"] {
        let mut f = setup();
        let alias = add_alias(&mut f.service, &f.account.id, "reply@example.test");
        f.service
            .identity_save_smtp(save(&f.account.id, &alias, Some("old")))
            .unwrap();
        f.secrets.0.lock().unwrap().fail_set_after_write = true;
        f.service
            .identity_save_smtp(save(&f.account.id, &alias, Some("rotated")))
            .unwrap_err();
        f.secrets.0.lock().unwrap().locked = true;
        match scope {
            "endpoint" => {
                f.service
                    .identity_remove_smtp(IdentitySmtpTarget {
                        account_id: f.account.id.clone(),
                        identity_id: alias.clone(),
                    })
                    .unwrap();
            }
            "alias" => {
                f.service.identity_delete(&alias).unwrap();
            }
            _ => {
                assert!(
                    f.service
                        .remove(request(&f.account))
                        .unwrap()
                        .credentials_pending
                );
            }
        }
        assert_eq!(count(&f.service, "credential_journal"), 0);
        assert_eq!(count(&f.service, "identity_smtp"), 0);
        assert_eq!(
            count(&f.service, "secret_gc"),
            if scope == "account" { 3 } else { 2 }
        );
        drop(f.service);
        f.secrets.0.lock().unwrap().locked = false;
        f.service = AccountService::open(f.directory.path(), f.secrets.clone()).unwrap();
        assert_eq!(count(&f.service, "secret_gc"), 0);
        assert_eq!(
            f.secrets.0.lock().unwrap().entries.len(),
            usize::from(scope != "account")
        );
    }
}
