use super::*;
use crate::access::Access;
use crate::auth::{CreatedSession, TEST_OWNER_PASSPHRASE, totp};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

const SITE: &str = "https://workbench.example";
const SECOND_SITE: &str = "https://secondary.example";

fn synthetic_record(
    store: &AuthStore,
    session: &ValidatedSession,
    origin: &str,
    verification_hint: bool,
) -> Record {
    let identity = store.prepare_web_push(session, origin).unwrap();
    let material = Subscription {
        endpoint: format!("https://push.example/{}", Uuid::new_v4()),
        p256dh: push_wire::public_key(&push_wire::generate_key().unwrap()).unwrap(),
        auth: URL_SAFE_NO_PAD.encode(Uuid::new_v4().as_bytes()),
    };
    Record {
        purpose: PURPOSE.into(),
        key_version: identity["keyVersion"].as_str().unwrap().to_owned(),
        subscription: material,
        grant: PushGrant {
            id: String::new(),
            revision: 0,
            session_hash: session.session_hash.clone(),
            origin: origin.into(),
            expires_at: i64::MAX,
            sources: vec![PushSource {
                account_id: "a".into(),
                mailbox_source_id: "current".into(),
                verification_mode: VerificationMode::legacy(verification_hint),
                verification_grant: VerificationMode::legacy(verification_hint),
            }],
        },
    }
}

fn save(
    store: &AuthStore,
    session: &ValidatedSession,
    record: Record,
) -> Result<PushGrant, AuthError> {
    let mut conn = store.lock_conn()?;
    let tx = conn.transaction().map_err(database_error)?;
    let grant = store.register_push_record(&tx, session, record)?;
    store.commit_push_grants(tx, false)?;
    Ok(grant)
}

impl AuthStore {
    pub(crate) fn synthetic_browser(
        &self,
        session: &ValidatedSession,
        origin: &str,
        hint: bool,
        subscription: Subscription,
        source: &Source,
    ) -> PushGrant {
        self.synthetic_browser_mode(
            session,
            origin,
            VerificationMode::legacy(hint),
            subscription,
            source,
        )
    }
    pub(crate) fn synthetic_browser_mode(
        &self,
        session: &ValidatedSession,
        origin: &str,
        mode: VerificationMode,
        subscription: Subscription,
        source: &Source,
    ) -> PushGrant {
        let mut draft = synthetic_record(self, session, origin, false);
        draft.grant.sources[0].verification_mode = mode;
        draft.grant.sources[0].verification_grant = mode;
        draft.grant.sources[0]
            .account_id
            .clone_from(&source.account_id);
        draft.grant.sources[0]
            .mailbox_source_id
            .clone_from(&source.mailbox_source_id);
        draft.subscription = subscription;
        save(self, session, draft).unwrap()
    }

    pub(crate) fn synthetic_push(
        &self,
        session: &ValidatedSession,
        origin: &str,
        verification_hint: bool,
    ) -> PushGrant {
        if let Some(grant) = self
            .push_grants()
            .unwrap()
            .iter()
            .find(|grant| grant.session_hash == session.session_hash && grant.origin == origin)
        {
            return grant.clone();
        }
        save(
            self,
            session,
            synthetic_record(self, session, origin, verification_hint),
        )
        .unwrap()
    }
}

fn source() -> Source {
    Source {
        account_id: "a".into(),
        mailbox_source_id: "current".into(),
    }
}

fn active(store: &AuthStore, grant: &PushGrant) -> bool {
    store
        .with_push_delivery(&grant.id, grant.revision, None, Some(&source()), |_| ())
        .is_ok()
}

fn target(grant: &PushGrant) -> PushRef {
    PushRef {
        id: grant.id.clone(),
        revision: grant.revision,
        proof: None,
    }
}

#[test]
fn preparation_is_idempotent_and_read_only_queries_hide_registration_material() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    assert_eq!(
        store.get_web_push(&owner, SITE).unwrap(),
        json!({"identity":null,"current":null,"others":[]})
    );
    let identity = std::thread::scope(|scope| {
        let other = scope.spawn(|| store.prepare_web_push(&owner, SITE).unwrap());
        let identity = store.prepare_web_push(&owner, SITE).unwrap();
        assert!(identity == other.join().unwrap());
        identity
    });
    assert!(store.push_grants().unwrap().is_empty());
    let draft = synthetic_record(&store, &owner, SITE, true);
    let grant = save(&store, &owner, draft.clone()).unwrap();
    let current = store.get_web_push(&owner, SITE).unwrap();
    let mut binding = grant.view(&store.lock_conn().unwrap(), true).unwrap();
    binding["endpointHash"] = json!(sha256_hex(&draft.subscription.endpoint));
    assert!(current == json!({"identity":identity,"current":binding,"others":[]}));
    let encoded = current.to_string();
    for sensitive in [
        &owner.session_hash,
        &draft.subscription.endpoint,
        &draft.subscription.auth,
        &draft.subscription.p256dh,
    ] {
        assert!(!encoded.contains(sensitive));
    }
    let conn = store.lock_conn().unwrap();
    let sealed: Vec<u8> = conn
        .query_row("SELECT config FROM web_push_subscriptions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains(&draft.subscription.endpoint));
    drop(conn);
    drop(store);
    let reopened = AuthStore::open(dir.path()).unwrap();
    reopened.refresh_push_grants().unwrap();
    assert!(reopened.get_web_push(&owner, SITE).unwrap() == current);
    assert!(active(&reopened, &grant));
}

#[test]
fn re_registration_checks_version_endpoint_source_and_effective_deadline() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    let mut draft = synthetic_record(&store, &owner, SITE, false);
    draft.grant.expires_at = Utc::now().timestamp_millis() - 1;
    assert!(save(&store, &owner, draft.clone()).is_err());
    draft.grant.expires_at = Utc::now().timestamp_millis() + 60_000;
    let grant = save(&store, &owner, draft.clone()).unwrap();
    assert_eq!(grant.expires_at, draft.grant.expires_at);
    assert!(grant == save(&store, &owner, draft.clone()).unwrap());
    let mut other = draft.clone();
    other.grant.origin = SECOND_SITE.into();
    assert!(matches!(
        save(&store, &owner, other),
        Err(AuthError::RevisionConflict)
    ));
    let wrong = Source {
        mailbox_source_id: "old".into(),
        ..source()
    };
    assert!(
        store
            .with_push_delivery(&grant.id, grant.revision, None, Some(&wrong), |_| ())
            .is_err()
    );
    draft.grant.sources[0].verification_mode = VerificationMode::Hint;
    draft.grant.sources[0].verification_grant = VerificationMode::Hint;
    assert!(matches!(
        save(&store, &owner, draft.clone()),
        Err(AuthError::RevisionConflict)
    ));
    draft.grant.id.clone_from(&grant.id);
    draft.grant.revision = grant.revision;
    let next = save(&store, &owner, draft.clone()).unwrap();
    assert_eq!(next.revision, grant.revision + 1);
    assert!(matches!(
        save(&store, &owner, draft),
        Err(AuthError::RevisionConflict)
    ));
    store.expire_web_push(&grant.id, grant.revision).unwrap();
    assert!(active(&store, &next));
    assert!(!active(&store, &grant));
    store.expire_web_push(&next.id, next.revision).unwrap();
    assert!(store.push_grants().unwrap().is_empty());
}

#[test]
fn reauthentication_is_required_for_testing_only_the_current_browser() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    let other = store.issue_session().unwrap().validated();
    let grant = store.synthetic_push(&owner, SITE, false);
    assert_eq!(grant.expires_at, owner.expires_at * 1000);
    let mut reference = target(&grant);
    assert!(
        store
            .test_web_push(&owner, SITE, "127.0.0.1", &reference)
            .is_err()
    );
    reference.proof = Some(LocalProof {
        password: TEST_OWNER_PASSPHRASE.into(),
        totp_code: None,
    });
    assert!(
        store
            .test_web_push(&owner, SITE, "127.0.0.1", &reference)
            .unwrap()
            == grant
    );
    assert!(
        store
            .test_web_push(&owner, SECOND_SITE, "127.0.0.1", &reference)
            .is_err()
    );
    assert!(
        store
            .test_web_push(&other, SITE, "127.0.0.1", &reference)
            .is_err()
    );
    let other_view = store.get_web_push(&other, SITE).unwrap();
    assert!(other_view["current"].is_null());
    assert!(other_view["others"] == json!([grant.binding()]));
    store.revoke_web_push(&other, &target(&grant)).unwrap();
    assert!(!active(&store, &grant));
}

#[test]
fn login_revocation_rolls_back_with_its_grants_and_expiry_does_not_renew() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    let other = store.issue_session().unwrap().validated();
    let first = store.synthetic_push(&owner, SITE, true);
    let second = store.synthetic_push(&other, SITE, true);
    let revoke = "UPDATE sessions SET revoked_at=unixepoch() WHERE session_hash=?1";
    {
        let mut conn = store.lock_conn().unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute(revoke, [&owner.session_hash]).unwrap();
        assert_eq!(storage::ids(&tx).unwrap(), std::slice::from_ref(&second.id));
        tx.rollback().unwrap();
    }
    assert!(active(&store, &first));
    store
        .lock_conn()
        .unwrap()
        .execute(revoke, [&owner.session_hash])
        .unwrap();
    assert!(!active(&store, &first));
    assert!(active(&store, &second));
    store
        .lock_conn()
        .unwrap()
        .execute(
            "UPDATE sessions SET expires_at=unixepoch()-1 WHERE session_hash=?1",
            [&other.session_hash],
        )
        .unwrap();
    assert!(!active(&store, &second));
    store.refresh_push_grants().unwrap();
    assert!(
        storage::ids(&store.lock_conn().unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn preference_repair_revokes_hints_before_restart_and_delivery_repair_revokes_all() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    let original = store.synthetic_push(&owner, SITE, true);
    let ordinary = store.synthetic_push(&owner, SECOND_SITE, false);
    store.revoke_push_hints().unwrap();
    assert!(!active(&store, &original));
    assert!(active(&store, &ordinary));
    drop(store);
    let reopened = AuthStore::open(dir.path()).unwrap();
    reopened.refresh_push_grants().unwrap();
    let grants = reopened.push_grants().unwrap();
    assert_eq!(grants.len(), 2);
    assert!(
        grants
            .iter()
            .all(|grant| grant.sources[0].verification_grant == VerificationMode::Off)
    );
    let changed = grants.iter().find(|grant| grant.id == original.id).unwrap();
    assert_eq!(changed.revision, original.revision + 1);
    reopened
        .prepare_push_grants(NotificationRecovery::Delivery)
        .unwrap();
    assert!(!active(&reopened, changed));
    assert!(reopened.push_grants().unwrap().is_empty());
}

#[test]
fn origin_removal_and_vapid_mismatch_cannot_restore_earlier_bindings() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    let grant = store.synthetic_push(&owner, SITE, false);
    let removed = store.synthetic_push(&owner, SECOND_SITE, true);
    {
        let mut conn = store.lock_conn().unwrap();
        let tx = conn.transaction().unwrap();
        let access = Access {
            public_origin: SITE.into(),
            additional_origins: Vec::new(),
            trusted_proxies: Vec::new(),
        };
        retain_allowed_origins(&tx, &access).unwrap();
        tx.commit().unwrap();
    }
    assert!(!active(&store, &removed));
    assert!(active(&store, &grant));
    let old = store.prepare_web_push(&owner, SITE).unwrap();
    store
        .lock_conn()
        .unwrap()
        .execute("UPDATE web_push_identity SET key_version='mismatch'", [])
        .unwrap();
    assert!(!active(&store, &grant));
    let view = store.get_web_push(&owner, SITE).unwrap();
    assert!(view["identity"].is_null() && view["current"].is_null());
    let new = store.prepare_web_push(&owner, SITE).unwrap();
    assert!(old != new);
    assert!(store.push_grants().unwrap().is_empty());
    let replacement = store.synthetic_push(&owner, SITE, false);
    store
        .lock_conn()
        .unwrap()
        .execute("DELETE FROM web_push_identity", [])
        .unwrap();
    assert!(!active(&store, &replacement));
}

fn configure_external_targets(store: &AuthStore) {
    store.synthetic_target("webhook");
    for destination in [
        json!({"kind":"feishu","url":"https://open.feishu.cn/open-apis/bot/v2/hook/synthetic","signingKey":null}),
        json!({"kind":"wecom","url":"https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=synthetic"}),
        json!({"kind":"telegram","token":"123:synthetic","chatId":"-1024"}),
        json!({"kind":"bark","url":"https://bark.example.test","deviceKey":"sample-device"}),
        json!({"kind":"ntfy","url":"https://ntfy.example.test","topic":"sample-topic","token":null}),
    ] {
        let id = destination["kind"].as_str().unwrap().to_owned();
        store.synthetic_destination(&id, destination);
    }
}

fn assert_external_targets_active(store: &AuthStore) {
    for id in ["webhook", "feishu", "wecom", "telegram", "bark", "ntfy"] {
        store
            .with_delivery(id, 1, None, Some(&source()), |_| ())
            .unwrap();
    }
}

#[test]
fn grant_refresh_only_wakes_waiters_when_the_published_set_changes() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    let mut changes = store.notification_changes.subscribe();
    store.synthetic_target("hook");
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    let external = store.notification_grants().unwrap();
    store
        .prepare_notifications(NotificationRecovery::Intact)
        .unwrap();
    assert!(!changes.has_changed().unwrap());
    assert!(Arc::ptr_eq(
        &external,
        &store.notification_grants().unwrap()
    ));

    let grant = store.synthetic_push(&owner, SITE, false);
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    let push = store.push_grants().unwrap();
    store.refresh_push_grants().unwrap();
    assert!(!changes.has_changed().unwrap());
    assert!(Arc::ptr_eq(&push, &store.push_grants().unwrap()));

    store.expire_web_push(&grant.id, grant.revision).unwrap();
    assert!(changes.has_changed().unwrap());
    assert!(store.push_grants().unwrap().is_empty());
    assert!(push.contains(&grant));
    assert!(!active(&store, &grant));
    changes.borrow_and_update();
    store
        .suspend_notification_target("hook", 1, "credentials")
        .unwrap();
    assert!(changes.has_changed().unwrap());
    assert!(store.notification_grants().unwrap().is_empty());
    assert_eq!(external.len(), 1);
    assert!(
        store
            .with_delivery("hook", 1, None, Some(&source()), |_| ())
            .is_err()
    );
}

#[test]
fn grant_readers_wait_for_snapshot_replacement_instead_of_losing_authorization() {
    use std::sync::{Barrier, mpsc};
    use std::time::Duration;

    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    store.synthetic_target("hook");
    store.synthetic_push(&owner, SITE, false);
    let ready = Barrier::new(3);
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let external = store.notification_grants.write().unwrap();
        let push = store.push_grants.write().unwrap();
        scope.spawn(|| {
            ready.wait();
            tx.send(store.notification_grants().map(|g| g.len()))
                .unwrap();
        });
        scope.spawn(|| {
            ready.wait();
            tx.send(store.push_grants().map(|g| g.len())).unwrap();
        });
        ready.wait();
        let early = rx.recv_timeout(Duration::from_millis(50));
        drop(external);
        drop(push);
        assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
        for _ in 0..2 {
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Some(1));
        }
    });
}

fn check_rotation(
    store: &AuthStore,
    current: &ValidatedSession,
    mut rotate: impl FnMut() -> Result<CreatedSession, AuthError>,
) -> ValidatedSession {
    let other = store.issue_session().unwrap().validated();
    let grants = [
        store.synthetic_push(current, SITE, true),
        store.synthetic_push(&other, SITE, true),
    ];
    let changes = store.subscribe_session_changes();
    // Fail after revocation has already cascaded to the old subscriptions.
    store
        .lock_conn()
        .unwrap()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_rotation BEFORE INSERT ON sessions
         BEGIN SELECT RAISE(ABORT, 'write failed'); END;",
        )
        .unwrap();
    assert!(matches!(rotate(), Err(AuthError::Internal(_))));
    assert!(!changes.has_changed().unwrap());
    for grant in &grants {
        assert!(store.session_is_active(&grant.session_hash).unwrap());
        let persisted = store
            .with_push_delivery(&grant.id, grant.revision, None, Some(&source()), |config| {
                config.grant
            })
            .unwrap();
        assert!(persisted == *grant);
    }
    assert_external_targets_active(store);
    store
        .lock_conn()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_rotation")
        .unwrap();

    let next = rotate().unwrap().validated();
    assert!(changes.has_changed().unwrap());
    assert_eq!(next.expires_at, current.expires_at);
    for grant in &grants {
        assert!(!store.session_is_active(&grant.session_hash).unwrap());
        assert!(!active(store, grant));
    }
    let view = store.get_web_push(&next, SITE).unwrap();
    assert!(view["identity"].is_object() && view["current"].is_null());
    assert_eq!(view["others"], json!([]));
    let sources: i64 = store
        .lock_conn()
        .unwrap()
        .query_row("SELECT count(*) FROM web_push_sources", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(sources, 0);
    store.refresh_push_grants().unwrap();
    assert!(store.push_grants().unwrap().is_empty());
    assert_external_targets_active(store);
    next
}

#[test]
fn password_and_totp_rotations_revoke_browser_grants_only_on_commit() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    configure_external_targets(&store);
    let mut proof = LocalProof {
        password: TEST_OWNER_PASSPHRASE.into(),
        totp_code: None,
    };
    let replacement = "replacement passphrase";
    let changed = check_rotation(&store, &owner, || {
        store.change_password(&owner, &proof, replacement, "test")
    });
    proof.password = replacement.into();
    let prepared = store
        .prepare_enrollment(&changed, &proof, "test", "MailX")
        .unwrap();
    let enabled = check_rotation(&store, &changed, || {
        let code =
            totp::compute_totp_at(&prepared.totp_secret, Utc::now().timestamp() as u64).unwrap();
        let (next, mut codes) =
            store.complete_enrollment(&changed, &prepared.prepare_token, &code)?;
        proof.totp_code = codes.pop();
        Ok(next)
    });
    assert!(enabled.owner.totp_enabled);
    let disabled = check_rotation(&store, &enabled, || {
        store.disable_totp(&enabled, &proof, "test")
    });
    assert!(!disabled.owner.totp_enabled);
    drop(store);
    let reopened = AuthStore::open(dir.path()).unwrap();
    reopened.refresh_push_grants().unwrap();
    assert!(reopened.push_grants().unwrap().is_empty());
    assert_external_targets_active(&reopened);
}

#[test]
fn revoking_selected_and_remaining_sessions_preserves_only_the_current_browser_across_restart() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    let selected = store.issue_session().unwrap().validated();
    let remaining = store.issue_session().unwrap().validated();
    let kept = store.synthetic_push(&owner, SITE, true);
    let first = store.synthetic_push(&selected, SITE, true);
    let second = store.synthetic_push(&remaining, SITE, false);
    let proof = LocalProof {
        password: TEST_OWNER_PASSPHRASE.into(),
        totp_code: None,
    };
    let sessions = json!(store.active_sessions(&selected).unwrap());
    assert_eq!(sessions[0]["current"], true);
    let id = sessions[0]["id"].as_str().unwrap();
    let revoked = store
        .revoke_other_sessions(&owner, &proof, "test", Some(id))
        .unwrap();
    assert_eq!(revoked.len(), 1);
    assert!(revoked.contains(&selected.session_hash));
    assert!(active(&store, &kept) && active(&store, &second));
    assert!(!active(&store, &first));
    let revoked = store
        .revoke_other_sessions(&owner, &proof, "test", None)
        .unwrap();
    assert_eq!(revoked.len(), 1);
    assert!(revoked.contains(&remaining.session_hash));
    assert!(!active(&store, &second));
    drop(store);
    let reopened = AuthStore::open(dir.path()).unwrap();
    reopened.refresh_push_grants().unwrap();
    assert!(reopened.push_grants().unwrap().as_slice() == [kept]);
}

#[test]
fn owner_reset_revokes_push_and_pauses_external_targets_in_the_same_transaction() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    let grant = store.synthetic_push(&owner, SITE, true);
    configure_external_targets(&store);
    store
        .lock_conn()
        .unwrap()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_reset BEFORE INSERT ON audit_log
         WHEN NEW.action='cli_reset_owner' BEGIN SELECT RAISE(ABORT, 'audit failed'); END;",
        )
        .unwrap();
    assert!(store.reset_owner(&owner.owner.email, "MailX").is_err());
    assert!(active(&store, &grant));
    assert_external_targets_active(&store);
    store
        .lock_conn()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_reset")
        .unwrap();
    let (password, _, _, codes) = store.reset_owner(&owner.owner.email, "MailX").unwrap();
    assert!(!active(&store, &grant));
    drop(store);

    let reopened = AuthStore::open(dir.path()).unwrap();
    reopened.refresh_push_grants().unwrap();
    reopened
        .prepare_notifications(NotificationRecovery::Intact)
        .unwrap();
    assert!(reopened.push_grants().unwrap().is_empty());
    assert!(reopened.notification_grants().unwrap().is_empty());
    let next = reopened
        .login_local(&owner.owner.email, &password, Some(&codes[0]), "test", None)
        .unwrap()
        .validated();
    let targets = reopened.notification_targets(&next).unwrap();
    assert_eq!(targets.len(), 6);
    assert!(
        targets
            .iter()
            .all(|target| target["state"] == "paused" && target["pauseReason"] == "reset")
    );
    assert!(reopened.get_web_push(&next, SITE).unwrap()["current"].is_null());
}

#[test]
fn expired_endpoint_rebinds_without_inheriting_hints_or_accepting_old_receipts() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    let other = store.issue_session().unwrap().validated();
    let mut record = synthetic_record(&store, &owner, SITE, true);
    let old = save(&store, &owner, record.clone()).unwrap();
    let mut replacement = synthetic_record(&store, &other, SITE, false);
    replacement.subscription = record.subscription.clone();
    assert!(matches!(
        save(&store, &other, replacement.clone()),
        Err(AuthError::RevisionConflict)
    ));

    // Backdate both copies of the deadline so the stored record is internally consistent.
    record.grant = old.clone();
    let deadline = Utc::now().timestamp_millis() - 1;
    record.grant.expires_at = deadline;
    let sealed = store
        .settings_cipher
        .seal(&serde_json::to_vec(&record).unwrap())
        .unwrap();
    {
        let conn = store.lock_conn().unwrap();
        conn.execute(
            "UPDATE web_push_subscriptions SET expires_at=?1, config=?2 WHERE id=?3",
            params![deadline, sealed, old.id],
        )
        .unwrap();
        let read_at = |now| {
            store
                .push_record(&conn, &old.id, &record.key_version, now)
                .unwrap()
        };
        assert!(read_at(deadline - 1).is_some());
        assert!(read_at(deadline).is_none());
    }
    assert!(!active(&store, &old));
    assert!(store.session_is_active(&owner.session_hash).unwrap());
    let fresh = save(&store, &other, replacement).unwrap();
    assert_ne!(fresh.id, old.id);
    assert!(fresh.sources[0].verification_grant == VerificationMode::Off);
    store.expire_web_push(&old.id, old.revision).unwrap();
    assert!(matches!(
        store.revoke_web_push(&owner, &target(&old)),
        Err(AuthError::RevisionConflict)
    ));
    assert!(active(&store, &fresh));
    let view = store.get_web_push(&owner, SITE).unwrap();
    assert!(view["current"].is_null());
    assert_eq!(view["others"], json!([fresh.binding()]));
}

#[test]
fn unreadable_or_wrong_purpose_vapid_material_requires_new_browser_authorization() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    let grant = store.synthetic_push(&owner, SITE, true);
    configure_external_targets(&store);
    let identity = store.get_web_push(&owner, SITE).unwrap()["identity"].clone();
    let original: Vec<u8> = store
        .lock_conn()
        .unwrap()
        .query_row("SELECT secret FROM web_push_identity", [], |row| row.get(0))
        .unwrap();
    let replace = |bytes: &[u8]| {
        store
            .lock_conn()
            .unwrap()
            .execute("UPDATE web_push_identity SET secret=?1", [bytes])
            .unwrap();
    };
    let wrong_purpose = store.settings_cipher.seal(b"unrelated-setting").unwrap();
    for unusable in [&[0_u8; 3][..], wrong_purpose.as_slice()] {
        replace(unusable);
        assert!(!active(&store, &grant));
        let view = store.get_web_push(&owner, SITE).unwrap();
        assert_eq!(view, json!({"identity":null, "current":null, "others":[]}));
        assert_external_targets_active(&store);
    }
    store.refresh_push_grants().unwrap();
    replace(&original);
    let restored = store.get_web_push(&owner, SITE).unwrap();
    assert_eq!(
        restored,
        json!({"identity":identity, "current":null, "others":[]})
    );
    assert!(!active(&store, &grant));
    assert_external_targets_active(&store);
}

#[test]
fn failed_hint_revocation_must_finish_before_reenabling_preview() {
    let dir = crate::test_support::instance_dir();
    let store = Arc::new(AuthStore::open(dir.path()).unwrap());
    let owner = store.test_owner().validated();
    let grant = store.synthetic_push(&owner, SITE, true);
    let settings = Arc::new(SettingsStore::open(dir.path()).unwrap());
    let service = crate::notifications::Notifications::new(store.clone(), settings.clone());
    let update = |enabled| {
        service.write_settings(&settings, |settings| {
            let mut prefs = settings.get()?.settings;
            prefs.notifications.show_preview = enabled;
            settings.update(prefs)
        })
    };
    store.lock_conn().unwrap().execute_batch("CREATE TRIGGER fail_hint_change BEFORE UPDATE ON web_push_subscriptions BEGIN SELECT RAISE(ABORT,'synthetic'); END;").unwrap();
    let committed = update(false).unwrap();
    assert!(!committed.settings.notifications.show_preview);
    assert!(!settings.get().unwrap().settings.notifications.show_preview);
    assert!(update(true).is_err());
    assert!(!settings.get().unwrap().settings.notifications.show_preview);
    store
        .lock_conn()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_hint_change")
        .unwrap();
    update(true).unwrap();
    assert!(!active(&store, &grant));
    let current = store.get_web_push(&owner, SITE).unwrap();
    assert_eq!(current["current"]["sources"][0]["verificationHint"], false);
}

#[test]
fn subscription_expiry_releases_new_page_events_but_preserves_arrival_snapshots() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let owner = store.test_owner().validated();
    let first = store.synthetic_push(&owner, SITE, true);
    let kept = store.synthetic_push(&owner, SECOND_SITE, false);
    let before = store.push_grants().unwrap();
    let mut stale = before.as_ref().clone();
    stale
        .iter_mut()
        .find(|g| g.id == first.id)
        .unwrap()
        .expires_at = Utc::now().timestamp_millis();
    *store.push_grants.write().unwrap() = Arc::new(stale);
    assert!(store.push_grants().unwrap().as_slice() == [kept]);
    assert!(before.contains(&first));
}

#[test]
fn legacy_sealed_sources_upgrade_idempotently_without_granting_code_display() {
    for hint in [false, true] {
        let dir = crate::test_support::instance_dir();
        let store = AuthStore::open(dir.path()).unwrap();
        let session = store.test_owner().validated();
        let mut record = synthetic_record(&store, &session, SITE, hint);
        record.grant = save(&store, &session, record.clone()).unwrap();
        let mut legacy = serde_json::to_value(&record).unwrap();
        legacy["grant"]["sources"][0] =
            json!({"accountId":"a","mailboxSourceId":"current","verificationHint":hint});
        let sealed = store
            .settings_cipher
            .seal(&serde_json::to_vec(&legacy).unwrap())
            .unwrap();
        {
            let conn = store.lock_conn().unwrap();
            conn.execute("UPDATE web_push_subscriptions SET config=?1", [sealed])
                .unwrap();
            conn.execute_batch(
                "ALTER TABLE web_push_sources DROP COLUMN verification_grant;
                ALTER TABLE web_push_sources DROP COLUMN verification_mode;",
            )
            .unwrap();
        }
        store.initialize_notifications().unwrap();
        store.initialize_notifications().unwrap();
        let view = store.get_web_push(&session, SITE).unwrap();
        let source = &view["current"]["sources"][0];
        assert_eq!(
            source["verificationMode"],
            if hint { "hint" } else { "off" }
        );
        assert_eq!(source["verificationGrant"], source["verificationMode"]);
        assert_eq!(view["current"]["revision"], 1);
        // The index alone cannot create consent.
        store
            .lock_conn()
            .unwrap()
            .execute("UPDATE web_push_sources SET verification_grant=2", [])
            .unwrap();
        assert!(store.get_web_push(&session, SITE).unwrap()["current"].is_null());
    }
}

#[test]
fn hiding_previews_revokes_retained_consent_even_for_disabled_verification() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let session = store.test_owner().validated();
    let mut record = synthetic_record(&store, &session, SITE, false);
    record.grant.sources[0].verification_grant = VerificationMode::Code;
    let old = save(&store, &session, record).unwrap();
    store.revoke_push_hints().unwrap();
    let view = store.get_web_push(&session, SITE).unwrap();
    assert_eq!(view["current"]["revision"], old.revision + 1);
    assert_eq!(view["current"]["sources"][0]["verificationGrant"], "off");
    assert!(!active(&store, &old));
}

#[test]
fn push_contact_prefers_the_published_https_address() {
    let dir = crate::test_support::instance_dir();
    let store = AuthStore::open(dir.path()).unwrap();
    let session = store.test_owner().validated();
    let source = Source {
        account_id: "a".into(),
        mailbox_source_id: "current".into(),
    };
    let contact = |origin: &str| {
        let grant = store.synthetic_push(&session, origin, false);
        store
            .with_push_delivery(&grant.id, grant.revision, None, Some(&source), |c| {
                c.contact
            })
            .unwrap()
    };
    // No published address yet: only an HTTPS entrance can be named.
    assert_eq!(
        contact("https://entrance.example").as_deref(),
        Some("https://entrance.example")
    );
    assert_eq!(contact("http://localhost:8080"), None);
    store.settings.send_modify(|settings| {
        let access = &mut Arc::make_mut(settings).values.access;
        access.public_origin = "https://mail.example".into();
        access.additional_origins = vec!["http://localhost:8080".into()];
    });
    assert_eq!(
        contact("http://localhost:8080").as_deref(),
        Some("https://mail.example")
    );
}
